import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, CapturePayload, errorText, logFailure } from "../api";
import { useCurrentProject, useProjects } from "../projects";

const NOTE_LIMIT = 5000;
const NOTE_TOO_LONG = "Note is too long. The limit is 5,000 characters.";
const FALLBACK_NOTICE = "Saved as plain text — formatting from the source wasn't available.";

function bytesToDataUrl(bytes: number[]): string {
  const data = Uint8Array.from(bytes);
  let binary = "";
  for (let i = 0; i < data.length; i += 0x8000) {
    binary += String.fromCharCode(...data.subarray(i, i + 0x8000));
  }
  return `data:image/png;base64,${btoa(binary)}`;
}

/** The title an image without text gets: "Image YYYY-MM-DD HH:mm" in local time. */
function imageTitle(d: Date): string {
  const two = (n: number) => String(n).padStart(2, "0");
  return `Image ${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}:${two(d.getMinutes())}`;
}

const EMPTY: CapturePayload = {
  selected: "",
  clipboard: "",
  source_app: "",
  source_title: "",
  project_id: null,
  has_project_override: false,
};

export default function CaptureView() {
  const [payload, setPayload] = useState<CapturePayload>(EMPTY);
  const [content, setContent] = useState("");
  const [note, setNote] = useState("");
  const projects = useProjects();
  const currentProject = useCurrentProject();
  // "" = Inbox; otherwise a project id. Starts at the bubble's current project.
  const [project, setProject] = useState<string>("");
  const [status, setStatus] = useState<{ kind: "ok" | "error"; text: string } | null>(null);
  const [saving, setSaving] = useState(false);
  // The text the plain-text notice belongs to; the notice hides once the field differs from it.
  const [fallbackText, setFallbackText] = useState<string | null>(null);
  // Set while an image is offered: its preview (null until loaded) and the title it would get.
  const [image, setImage] = useState<{ src: string | null; title: string } | null>(null);
  const imageLoad = useRef(0);
  const textRef = useRef<HTMLTextAreaElement>(null);
  const noteRef = useRef<HTMLInputElement>(null);

  // Shows the image the backend staged for this popup.
  const showPendingImage = useCallback(() => {
    const load = ++imageLoad.current;
    setImage({ src: null, title: imageTitle(new Date()) });
    api
      .getPendingImage()
      .then((bytes) => {
        if (load === imageLoad.current && bytes) {
          setImage((img) => img && { ...img, src: bytesToDataUrl(bytes) });
        }
      })
      .catch(logFailure("capture: pending image"));
  }, []);

  const reset = useCallback(
    (p: CapturePayload) => {
      setPayload(p);
      setContent(p.selected);
      setNote("");
      setFallbackText(p.plain_text_fallback && p.selected ? p.selected : null);
      setStatus(p.image_error ? { kind: "error", text: p.image_error } : null);
      setSaving(false);
      imageLoad.current += 1;
      if (p.pending_image) showPendingImage();
      else setImage(null);
    },
    [showPendingImage],
  );

  // Each time the popup opens, start from the current project — unless it was opened
  // with a one-off project override (a drop on a bubble chip).
  const [opened, setOpened] = useState(0);
  // Focus once the fields are mounted. A delayed focus can redirect the user's first keystrokes.
  useLayoutEffect(() => {
    (payload.selected || payload.pending_image ? noteRef.current : textRef.current)?.focus();
  }, [opened, payload]);

  useEffect(() => {
    if (payload.has_project_override) {
      setProject(payload.project_id === null ? "" : String(payload.project_id));
    } else {
      setProject(currentProject === null ? "" : String(currentProject));
    }
  }, [currentProject, opened, payload]);

  useEffect(() => {
    api.pendingCapture().then(reset).catch((e) => {
      logFailure("capture: pending payload")(e);
      reset(EMPTY);
    });
    const un = listen<CapturePayload>("capture-open", (e) => {
      reset(e.payload);
      setOpened((n) => n + 1);
    });
    return () => {
      un.then((f) => f());
    };
  }, [reset]);

  const close = useCallback(() => {
    getCurrentWindow().hide();
  }, []);

  const noteTooLong = image !== null && note.length > NOTE_LIMIT;
  const canSave = !saving && (image ? !noteTooLong : content.trim().length > 0);

  const save = useCallback(async () => {
    if (!canSave) return;
    setSaving(true);
    const projectId = project ? Number(project) : null;
    try {
      const saved = image
        ? await api.savePendingImage(note, projectId)
        : await api.saveCapture({
            content,
            note,
            source_app: payload.source_app,
            source_title: payload.source_title,
            source_url: "",
            project_id: projectId,
          });
      if (saved.duplicate) {
        setStatus({ kind: "ok", text: "Already saved. Opened the existing item." });
        api.openInLibrary(saved.id).catch(logFailure("capture: open existing item"));
      } else {
        setStatus({ kind: "ok", text: "Saved" });
      }
      setTimeout(close, saved.duplicate ? 900 : 450);
    } catch (e) {
      setStatus({ kind: "error", text: errorText(e) });
      setSaving(false);
    }
  }, [canSave, image, content, note, project, payload, close]);

  const takeClipboardText = () => {
    setContent(payload.clipboard);
    setFallbackText(payload.clipboard_plain_text_fallback ? payload.clipboard : null);
  };

  const takeClipboardImage = async () => {
    try {
      const staged = await api.useClipboardImage();
      if (!staged) return;
      setStatus(null);
      showPendingImage();
      noteRef.current?.focus();
    } catch (e) {
      setStatus({ kind: "error", text: errorText(e) });
    }
  };

  const changeNote = (value: string) => {
    if (image && value.length > NOTE_LIMIT) {
      // The note box stops accepting text at the limit.
      setNote(value.slice(0, NOTE_LIMIT));
      setStatus({ kind: "error", text: NOTE_TOO_LONG });
      return;
    }
    setNote(value);
    setStatus((s) => (s?.text === NOTE_TOO_LONG ? null : s));
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        close();
      } else if (e.key === "Enter" && e.ctrlKey) {
        e.preventDefault();
        save();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [close, save]);

  const source = [payload.source_app, payload.source_title].filter(Boolean).join(" · ");
  const canUseClipboard = !content && payload.clipboard.trim().length > 0;
  const canUseClipboardImage = !image && !content && !!payload.clipboard_image;
  const showNotice = !image && fallbackText !== null && content !== "" && content === fallbackText;

  return (
    <div className="popup">
      <header className="popup-head" data-tauri-drag-region>
        <span className="brand" data-tauri-drag-region>
          Save to RecallOS
        </span>
        <span className="muted small truncate" data-tauri-drag-region title={source}>
          {source ? `from ${source}` : "no source detected"}
        </span>
      </header>

      <div className="popup-body">
        {!payload.selected && !image && (
          <div className="hint">
            No selected text was found.{" "}
            {canUseClipboard ? (
              <button className="link" onClick={takeClipboardText}>
                Use what's on the clipboard ({payload.clipboard.length} characters)
              </button>
            ) : (
              "Type or paste it below."
            )}
            {canUseClipboardImage && (
              <>
                {" "}
                <button className="link" onClick={takeClipboardImage}>
                  Use the image on the clipboard
                </button>
              </>
            )}
          </div>
        )}
        {image ? (
          <>
            <div className="capture-image">
              {image.src && <img src={image.src} alt="Image to save" />}
            </div>
            <div className="muted small">{image.title}</div>
          </>
        ) : (
          <>
            <textarea
              ref={textRef}
              className="capture-text"
              value={content}
              onChange={(e) => setContent(e.target.value)}
              placeholder="The text to keep"
              spellCheck={false}
            />
            {showNotice && <div className="muted small">{FALLBACK_NOTICE}</div>}
          </>
        )}
        <input
          ref={noteRef}
          className="input"
          value={note}
          onChange={(e) => changeNote(e.target.value)}
          placeholder="Your note: why this matters, what you decided… (optional)"
        />
        <label className="project-pick">
          <span className="muted small">Project</span>
          <select className="input" value={project} onChange={(e) => setProject(e.target.value)}>
            <option value="">Inbox</option>
            {projects.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </label>
      </div>

      <footer className="popup-foot">
        <span className={"status " + (status?.kind ?? "")}>{status?.text}</span>
        <span className="keys">
          <kbd>Ctrl</kbd>+<kbd>Enter</kbd> save · <kbd>Esc</kbd> cancel
        </span>
        <button className="btn primary" disabled={!canSave} onClick={save}>
          Save
        </button>
      </footer>
    </div>
  );
}
