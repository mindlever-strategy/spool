import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { availableMonitors, currentMonitor, getCurrentWindow, primaryMonitor } from "@tauri-apps/api/window";
import { LogicalSize, PhysicalPosition } from "@tauri-apps/api/dpi";
import { api, errorText, logFailure, Project, projectName } from "../api";
import appIcon from "../assets/recallos-icon.png";
import { useCurrentProject, useProjects } from "../projects";

const SIZE = 64; // window size in logical pixels; must match tauri.conf.json
const CHIP_MAX = 128; // a chip pill's max width (must match the CSS)
const GAP = 8; // gap between bubble/chips, and the wrap's own padding
const EXPAND_DELAY = 180; // ms a drag must linger before the chip row appears
const POS_KEY = "recallos.bubble.position.px"; // physical pixels; the old key held logical ones

/** A rough width estimate for a chip pill sized to its label; CSS truncates if it's off. */
function chipWidth(label: string): number {
  return Math.min(CHIP_MAX, 24 + label.length * 7);
}

type Mode = "idle" | "over" | "saved" | "undone" | "error";
/** What a drop targets: the bubble's own "current project", the Inbox, or a project id. */
type DropTarget = "current" | "inbox" | number;

function readSavedPosition(): { x: number; y: number } | null {
  try {
    const raw = localStorage.getItem(POS_KEY);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

function savePosition(pos: { x: number; y: number }) {
  try {
    localStorage.setItem(POS_KEY, JSON.stringify(pos));
  } catch {
    /* position just won't be remembered */
  }
}

/**
 * Puts the bubble where the user left it, or at the right edge of the main screen.
 * Positions are physical pixels: with screens at different scaling (e.g. 125% + 100%),
 * a logical position converts differently depending on which screen the window starts on,
 * which used to throw the bubble off the edge of the desktop.
 */
async function placeBubble(): Promise<{ x: number; y: number } | null> {
  const win = getCurrentWindow();
  let pos = readSavedPosition();
  api.logDebug(`bubble: saved pos ${JSON.stringify(pos)}`);
  const monitors = await availableMonitors();
  api.logDebug(
    `bubble: monitors ${JSON.stringify(monitors.map((m) => [m.position.x, m.position.y, m.size.width, m.size.height, m.scaleFactor]))}`,
  );
  const onScreen =
    pos !== null &&
    monitors.some((m) => {
      const side = SIZE * m.scaleFactor;
      return (
        pos!.x >= m.position.x &&
        pos!.y >= m.position.y &&
        pos!.x + side <= m.position.x + m.size.width &&
        pos!.y + side <= m.position.y + m.size.height
      );
    });
  if (!onScreen) {
    const m = (await primaryMonitor()) ?? monitors[0];
    if (m) {
      const sf = m.scaleFactor;
      pos = {
        x: Math.round(m.position.x + m.size.width - (SIZE + 12) * sf),
        y: Math.round(m.position.y + m.size.height * 0.6),
      };
    }
  }
  api.logDebug(`bubble: onScreen=${onScreen} placing at ${JSON.stringify(pos)}`);
  // Move first, then size, so the size is scaled for the screen it ends up on. Windows gives
  // borderless windows a minimum width (~136px) unless a smaller minimum is set
  // (tauri.conf.json); force the square size again here.
  if (pos) await win.setPosition(new PhysicalPosition(pos.x, pos.y));
  await win.setSize(new LogicalSize(SIZE, SIZE));
  api.logDebug(`bubble: placed, outer=${JSON.stringify(await win.outerPosition())}`);
  return pos;
}

/** Types the backend decodes as they are; anything else is converted to PNG first. */
const BACKEND_IMAGE_TYPES = new Set(["image/png", "image/bmp", "image/x-ms-bmp"]);

/**
 * The bytes to send for a dropped image. JPEG, GIF, WebP and other types the backend cannot
 * decode are converted to PNG here; if that fails the original bytes go as they are, so the
 * backend reports the unsupported-format error.
 */
async function dropImageBytes(file: File): Promise<Uint8Array> {
  const original = new Uint8Array(await file.arrayBuffer());
  if (BACKEND_IMAGE_TYPES.has(file.type)) return original;
  try {
    if (typeof createImageBitmap !== "function") throw new Error("createImageBitmap unavailable");
    const bitmap = await createImageBitmap(file);
    try {
      const canvas = document.createElement("canvas");
      canvas.width = bitmap.width;
      canvas.height = bitmap.height;
      const ctx = canvas.getContext("2d");
      if (!ctx) throw new Error("no 2d context");
      ctx.drawImage(bitmap, 0, 0);
      const png = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
      if (!png) throw new Error("toBlob returned nothing");
      return new Uint8Array(await png.arrayBuffer());
    } finally {
      bitmap.close();
    }
  } catch {
    api.logDebug("bubble: image conversion to PNG failed, sending original bytes");
    return original;
  }
}

/** Approved bubble error for image data that cannot be read (ui-approvals/bubble.md). */
const IMAGE_UNREADABLE = "This image could not be read, so it wasn't saved.";

/**
 * True when dropped HTML is only images: at least one <img> and no text of its own. A drag
 * of an image that carries no file gives this, with the alt text or the image address as its
 * plain text. Saving that text would make an item that looks like an image but is not one.
 */
function isImageOnlyHtml(html: string | null): boolean {
  if (!html) return false;
  const doc = new DOMParser().parseFromString(html, "text/html");
  return doc.querySelector("img") !== null && (doc.body.textContent ?? "").trim() === "";
}

/** Shows the window and confirms it stuck; a startup show can occasionally lose a race. */
async function ensureShown(win: ReturnType<typeof getCurrentWindow>) {
  for (let attempt = 0; attempt < 5; attempt++) {
    try {
      await win.show();
      const visible = await win.isVisible();
      api.logDebug(`bubble: show attempt ${attempt} -> visible=${visible}`);
      if (visible) return;
    } catch (e) {
      api.logDebug(`bubble: show attempt ${attempt} threw ${errorText(e)}`);
    }
    await new Promise((r) => setTimeout(r, 200));
  }
}

/** Which side has room for the chip row; all values are physical pixels. */
async function pickExpandDirection(x: number, side: number, extra: number): Promise<"left" | "right"> {
  const monitor = (await currentMonitor()) ?? (await primaryMonitor());
  if (!monitor) return "left";
  const spaceLeft = x - monitor.position.x;
  const spaceRight = monitor.position.x + monitor.size.width - (x + side);
  return spaceLeft >= extra || spaceLeft >= spaceRight ? "left" : "right";
}

export default function BubbleView() {
  const [mode, setMode] = useState<Mode>("idle");
  const [tip, setTip] = useState("");
  const [expanded, setExpanded] = useState(false);
  const [expandDir, setExpandDir] = useState<"left" | "right">("left");
  const [hoverTarget, setHoverTarget] = useState<DropTarget | null>(null);
  const dragDepth = useRef(0);
  const press = useRef<{ x: number; y: number; dragging: boolean } | null>(null);
  const resetTimer = useRef<number | undefined>(undefined);
  const expandTimer = useRef<number | undefined>(undefined);
  const posRef = useRef<{ x: number; y: number }>({ x: 0, y: 0 });
  const suppressMove = useRef(false);
  const projects = useProjects();
  const currentId = useCurrentProject();
  const current = projects.find((p) => p.id === currentId) ?? null;
  const target = projectName(projects, currentId);

  function flash(m: Mode, text = "", ms = 1600) {
    setMode(m);
    setTip(text);
    window.clearTimeout(resetTimer.current);
    resetTimer.current = window.setTimeout(() => {
      setMode("idle");
      setTip("");
    }, ms);
  }

  useEffect(() => {
    const win = getCurrentWindow();
    api.logDebug("bubble: mounted");
    (async () => {
      try {
        const pos = await placeBubble();
        if (pos) posRef.current = pos;
        const s = await api.getSettings();
        api.logDebug(`bubble: settings show_bubble=${s.show_bubble}`);
        if (s.show_bubble) await ensureShown(win);
      } catch (e) {
        api.logDebug(`bubble: startup threw ${errorText(e)}`);
        await ensureShown(win);
      }
    })();
    const unMoved = win.onMoved(async ({ payload }) => {
      // Ignore moves we triggered ourselves (expanding/collapsing the chip row).
      if (suppressMove.current) return;
      const pos = { x: payload.x, y: payload.y };
      posRef.current = pos;
      savePosition(pos);
    });
    const unUndo = listen("bubble-undone", () => flash("undone", "Removed"));
    return () => {
      unMoved.then((f) => f());
      unUndo.then((f) => f());
      window.clearTimeout(expandTimer.current);
    };
  }, []);

  // ----- expand into a row of project chips while a drag lingers, collapse after -----
  async function expand() {
    if (projects.length === 0) return; // nothing to pick beyond the Inbox
    const labels = ["Inbox", ...projects.map((p) => p.name)];
    const extra = labels.reduce((sum, l) => sum + chipWidth(l) + GAP, 0);
    const win = getCurrentWindow();
    const sf = await win.scaleFactor();
    const dir = await pickExpandDirection(posRef.current.x, SIZE * sf, extra * sf);
    const newX = dir === "left" ? Math.round(posRef.current.x - extra * sf) : posRef.current.x;
    suppressMove.current = true;
    try {
      await win.setSize(new LogicalSize(SIZE + extra, SIZE));
      await win.setPosition(new PhysicalPosition(newX, posRef.current.y));
    } finally {
      suppressMove.current = false;
    }
    setExpandDir(dir);
    setExpanded(true);
  }

  async function collapse() {
    setExpanded(false);
    setHoverTarget(null);
    const win = getCurrentWindow();
    suppressMove.current = true;
    try {
      await win.setSize(new LogicalSize(SIZE, SIZE));
      await win.setPosition(new PhysicalPosition(posRef.current.x, posRef.current.y));
    } finally {
      suppressMove.current = false;
    }
  }

  // ----- drag the bubble around / click it -----
  const onMouseDown = (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    press.current = { x: e.screenX, y: e.screenY, dragging: false };
  };
  const onMouseMove = (e: React.MouseEvent) => {
    const p = press.current;
    if (!p || p.dragging || !(e.buttons & 1)) return;
    if (Math.abs(e.screenX - p.x) + Math.abs(e.screenY - p.y) > 4) {
      p.dragging = true;
      getCurrentWindow().startDragging();
    }
  };
  const onMouseUp = (e: React.MouseEvent) => {
    const p = press.current;
    press.current = null;
    if (e.button === 0 && p && !p.dragging) api.openSearchPopup();
  };
  const onContextMenu = (e: React.MouseEvent) => {
    e.preventDefault();
    api.bubbleMenu().catch(logFailure("bubble: menu"));
  };

  // ----- drag text over the whole bubble window: decide whether to expand/collapse -----
  const onWrapEnter = (e: React.DragEvent) => {
    e.preventDefault();
    dragDepth.current += 1;
    setMode("over");
    if (!expanded) {
      window.clearTimeout(expandTimer.current);
      expandTimer.current = window.setTimeout(() => {
        expand().catch(logFailure("bubble: expand"));
      }, EXPAND_DELAY);
    }
  };
  const onWrapOver = (e: React.DragEvent) => {
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
  };
  const onWrapLeave = () => {
    dragDepth.current = Math.max(0, dragDepth.current - 1);
    if (dragDepth.current === 0) {
      window.clearTimeout(expandTimer.current);
      setMode((m) => (m === "over" ? "idle" : m));
      setHoverTarget(null);
      if (expanded) collapse().catch(logFailure("bubble: collapse"));
    }
  };
  // A drop that lands in a gap between chips rather than on one: treat as "current".
  const onWrapDrop = (e: React.DragEvent) => dropOn("current", e);

  // ----- which specific target (bubble or a chip) the cursor is over -----
  const enterTarget = (t: DropTarget) => (e: React.DragEvent) => {
    e.preventDefault();
    setHoverTarget(t);
  };
  const leaveTarget = (t: DropTarget) => () => setHoverTarget((prev) => (prev === t ? null : prev));

  // ----- drop text onto the bubble itself or a project chip -----
  async function dropOn(t: DropTarget, e: React.DragEvent) {
    e.preventDefault();
    e.stopPropagation();
    window.clearTimeout(expandTimer.current);
    dragDepth.current = 0;
    setHoverTarget(null);
    if (expanded) collapse().catch(logFailure("bubble: collapse"));

    // Read everything from the drag data now: it is unreadable once this handler awaits.
    const dt = e.dataTransfer;
    const shift = e.shiftKey;
    let text = dt.getData("text/plain");
    const html = dt.getData("text/html") || null;
    const files = Array.from(dt.files ?? []);
    const imageFile = files.find((f) => f.type.startsWith("image/"));
    const link = dt
      .getData("text/uri-list")
      .split(/\r?\n/)
      .map((s) => s.trim())
      .find((s) => s && !s.startsWith("#"));

    const projectId = t === "current" ? currentId : t === "inbox" ? null : t;
    const label = t === "current" ? target : t === "inbox" ? "Inbox" : projectName(projects, t);

    // An image goes first: one dragged from a browser also carries its address as text.
    // The backend keeps it as text instead when the dropped HTML has text of its own.
    if (imageFile) {
      try {
        const bytes = await dropImageBytes(imageFile);
        if (shift) {
          setMode("idle");
          await api.openCaptureWithImage(bytes, html, projectId, t !== "current");
          return;
        }
        const saved = await api.saveDroppedImage(bytes, html, projectId);
        flash("saved", saved.duplicate ? "Already saved" : `Saved to ${label}`);
      } catch (err) {
        flash("error", errorText(err), 2500);
      }
      return;
    }

    // An image dragged without its image data: refuse it rather than save its alt text or address.
    if (isImageOnlyHtml(html)) {
      api.logDebug("bubble: image drop without image data");
      flash("error", IMAGE_UNREADABLE, 2500);
      return;
    }

    if (!text.trim() && link) text = link;
    if (!text.trim()) {
      flash("error", files.length ? "Only text and images for now" : "Nothing to save");
      return;
    }

    if (shift) {
      setMode("idle");
      await api.openCaptureWith(text, projectId, t !== "current", html);
      return;
    }
    try {
      // A dropped link keeps its address as the source link.
      const saved = await api.saveDropped(text, link && text.trim() === link ? link : null, projectId, html);
      flash("saved", saved.duplicate ? "Already saved" : `Saved to ${label}`);
    } catch (err) {
      flash("error", errorText(err), 2500);
    }
  }

  return (
    <div
      className="bubble-wrap"
      style={{ flexDirection: expandDir === "left" ? "row-reverse" : "row" }}
      onDragEnter={onWrapEnter}
      onDragOver={onWrapOver}
      onDragLeave={onWrapLeave}
      onDrop={onWrapDrop}
    >
      <div
        className={"bubble " + mode}
        title={
          tip ||
          `Drop text here to save it to ${target} (hold Shift to add a note)\n` +
            "Drag onto a project chip to save it there instead\n" +
            "Click to search · Right-click to change project"
        }
        onMouseDown={onMouseDown}
        onMouseMove={onMouseMove}
        onMouseUp={onMouseUp}
        onContextMenu={onContextMenu}
        onDragEnter={enterTarget("current")}
        onDragLeave={leaveTarget("current")}
        onDrop={(e) => dropOn("current", e)}
      >
        <BubbleIcon mode={mode} />
        {current && (
          <span className="bubble-badge" style={{ background: current.color }} aria-label={`Saving to ${current.name}`}>
            {current.name.trim().charAt(0).toUpperCase()}
          </span>
        )}
      </div>
      {expanded && (
        <>
          <Chip
            label="Inbox"
            active={hoverTarget === "inbox"}
            onDragEnter={enterTarget("inbox")}
            onDragLeave={leaveTarget("inbox")}
            onDrop={(e) => dropOn("inbox", e)}
          />
          {projects.map((p) => (
            <Chip
              key={p.id}
              label={p.name}
              color={p.color}
              active={hoverTarget === p.id}
              onDragEnter={enterTarget(p.id)}
              onDragLeave={leaveTarget(p.id)}
              onDrop={(e) => dropOn(p.id, e)}
            />
          ))}
        </>
      )}
    </div>
  );
}

function Chip({
  label,
  color,
  active,
  onDragEnter,
  onDragLeave,
  onDrop,
}: {
  label: string;
  color?: Project["color"];
  active: boolean;
  onDragEnter: (e: React.DragEvent) => void;
  onDragLeave: (e: React.DragEvent) => void;
  onDrop: (e: React.DragEvent) => void;
}) {
  return (
    <div
      className={"bubble-chip" + (active ? " over" : "")}
      title={`Save to ${label}`}
      style={{ background: color ?? "var(--muted)" }}
      onDragEnter={onDragEnter}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
    >
      <span>{label}</span>
    </div>
  );
}

function BubbleIcon({ mode }: { mode: Mode }) {
  const common = {
    width: 26,
    height: 26,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 2.2,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
  };
  if (mode === "saved")
    return (
      <svg {...common}>
        <path d="M5 12.5l4.5 4.5L19 7.5" />
      </svg>
    );
  if (mode === "over")
    return (
      <svg {...common}>
        <path d="M12 5v14M5 12h14" />
      </svg>
    );
  if (mode === "error")
    return (
      <svg {...common}>
        <path d="M12 7v6M12 17h.01" />
      </svg>
    );
  if (mode === "undone")
    return (
      <svg {...common}>
        <path d="M9 14L4 9l5-5" />
        <path d="M4 9h10a6 6 0 010 12h-3" />
      </svg>
    );
  return <img className="bubble-logo" src={appIcon} alt="" draggable={false} />;
}
