import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import appIcon from "../assets/recallos-icon.png";
import {
  aiFields,
  api,
  Counts,
  displayTitle,
  plainPreview,
  errorText,
  Item,
  ItemPatch,
  NoteVersion,
  logFailure,
  originLabel,
  Project,
  shortDate,
} from "../api";
import { ProjectDot, useProjects } from "../projects";
import { Markdown } from "./Markdown";
import { Snippet } from "./Snippet";
import StatsPanel from "./Stats";
import SettingsPanel from "./Settings";

/** captured (all saved) | inbox | project:<id> | imported | favorites | stats | settings */
type View = string;

interface Row {
  item: Item;
  snippet?: string;
}

function projectIdOf(view: View): number | null {
  return view.startsWith("project:") ? Number(view.slice(8)) : null;
}

/** The app/site an item came from, for an avatar — not the "…history" suffix originLabel adds. */
function originName(item: Item): string {
  return item.source_app || item.origin || "?";
}

/** A recognizable color for a few known sources; a neutral accent for anything else. */
function sourceColor(name: string): string {
  const n = name.toLowerCase();
  if (n.includes("claude")) return "#c96442";
  if (n.includes("chatgpt") || n.includes("openai")) return "#10a37f";
  if (n.includes("gemini")) return "#4285f4";
  return "var(--accent)";
}

/** Search scope for the backend: null = everything, 0 = Inbox, otherwise a project id. */
function scopeOf(view: View): number | null {
  if (view === "inbox") return 0;
  return projectIdOf(view);
}

export default function LibraryView() {
  const [view, setView] = useState<View>("captured");
  const [query, setQuery] = useState("");
  const [rows, setRows] = useState<Row[]>([]);
  const [counts, setCounts] = useState<Counts>({ captured: 0, imported: 0, ai_pending: 0, inbox: 0 });
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [tick, setTick] = useState(0);
  const [adding, setAdding] = useState(false);
  const projects = useProjects();
  // AI tagging only runs when it's switched on and a key is available.
  const [aiReady, setAiReady] = useState(true);
  const [bubbleOn, setBubbleOn] = useState(true);
  const [settingsTick, setSettingsTick] = useState(0);

  const isListView = view !== "stats" && view !== "settings";
  const project = projects.find((p) => p.id === projectIdOf(view)) ?? null;

  useEffect(() => {
    api
      .getSettings()
      .then((s) => {
        setAiReady(s.ai_enabled && s.key_source !== "none");
        setBubbleOn(s.show_bubble);
      })
      .catch(logFailure("library: bubble state"));
  }, [view, tick, settingsTick]);

  useEffect(() => {
    const un = listen("settings-changed", () => setSettingsTick((t) => t + 1));
    return () => {
      un.then((f) => f());
    };
  }, []);

  const toggleBubble = async () => {
    try {
      const s = await api.saveSettings({ show_bubble: !bubbleOn });
      setBubbleOn(s.show_bubble);
      notify(s.show_bubble ? "Bubble is on screen" : "Bubble hidden");
    } catch (e) {
      notify(errorText(e));
    }
  };

  // A project that was deleted elsewhere: fall back to All saved.
  useEffect(() => {
    const id = projectIdOf(view);
    if (id !== null && !projects.some((p) => p.id === id)) {
      api.listProjects().then((ps) => {
        if (!ps.some((p) => p.id === id)) setView("captured");
      });
    }
  }, [view, projects]);

  const notify = useCallback((msg: string) => {
    setToast(msg);
    setTimeout(() => setToast((t) => (t === msg ? null : t)), 3500);
  }, []);

  const load = useCallback(async () => {
    if (!isListView) return;
    try {
      const page = await api.listItems(view, 300);
      setCounts(page.counts);
      if (query.trim()) {
        const hits = await api.search(query, view === "imported", 100, scopeOf(view));
        const filtered = hits.filter(({ item }) => {
          if (view === "imported") return item.origin !== "capture";
          if (view === "favorites") return item.favorite;
          return true;
        });
        setRows(filtered);
      } else {
        setRows(page.items.map((item) => ({ item })));
      }
    } catch (e) {
      notify(errorText(e));
    }
  }, [view, query, isListView, notify]);

  useEffect(() => {
    const t = setTimeout(load, query ? 120 : 0);
    return () => clearTimeout(t);
  }, [load, tick, query]);

  useEffect(() => {
    const un1 = listen("items-changed", () => setTick((t) => t + 1));
    const un2 = listen<number>("library-open-item", async (e) => {
      const it = await api.getItem(e.payload);
      if (!it) return;
      setQuery("");
      setView(it.origin === "capture" ? "captured" : "imported");
      setSelectedId(it.id);
    });
    const un3 = listen("library-new-project", () => setAdding(true));
    return () => {
      un1.then((f) => f());
      un2.then((f) => f());
      un3.then((f) => f());
    };
  }, []);

  const selected = useMemo(() => rows.find((r) => r.item.id === selectedId)?.item ?? null, [rows, selectedId]);

  const go = (v: View) => {
    setView(v);
    setSelectedId(null);
  };

  const navButton = (v: View, label: React.ReactNode, count?: number) => (
    <button key={v} className={"nav" + (view === v ? " on" : "")} onClick={() => go(v)}>
      <span className="nav-label">{label}</span>
      {count !== undefined && <span className="count">{count}</span>}
    </button>
  );

  const emptyText = () => {
    if (query.trim()) return "No matches.";
    if (view === "imported") return "No chat history yet. Import your ChatGPT or Claude export under Settings & import.";
    if (project)
      return `Nothing in ${project.name} yet. Right-click the bubble, pick ${project.name}, then drop text on the bubble.`;
    if (view === "inbox") return "Inbox is empty. Drops land here when no project is picked on the bubble.";
    return "Nothing saved yet. Select text in any app and drag it onto the bubble.";
  };

  return (
    <div className="library">
      <aside className="sidebar">
        <div className="logo">RecallOS</div>
        <nav>
          {navButton("captured", "All saved", counts.captured)}
          {navButton(
            "inbox",
            <>
              <ProjectDot /> Inbox
            </>,
            counts.inbox,
          )}
          <div className="nav-heading">
            <span>Projects</span>
            <button className="icon-btn" title="New project" onClick={() => setAdding(true)}>
              +
            </button>
          </div>
          {projects.map((p) =>
            navButton(
              `project:${p.id}`,
              <>
                <ProjectDot color={p.color} /> {p.name}
              </>,
              p.count,
            ),
          )}
          {adding && (
            <NewProjectInput
              onDone={(p) => {
                setAdding(false);
                if (p) {
                  go(`project:${p.id}`);
                  notify(`${p.name} created. Right-click the bubble to save drops into it.`);
                }
              }}
              notify={notify}
            />
          )}
          {!adding && projects.length === 0 && (
            <button className="nav muted" onClick={() => setAdding(true)}>
              <span>+ New project</span>
            </button>
          )}
          <div className="nav-sep" />
          {navButton("imported", "Chat history", counts.imported)}
          {navButton("favorites", "Favorites")}
          <div className="nav-sep" />
          {navButton("stats", "Trial stats")}
          {navButton("settings", "Settings & import")}
        </nav>
        {counts.ai_pending > 0 && (
          <div className="sidebar-note small">
            {aiReady
              ? `AI is titling ${counts.ai_pending} item(s)…`
              : `${counts.ai_pending} item(s) waiting for AI titles. Add an API key in Settings & import.`}
          </div>
        )}
        <button
          className={"bubble-toggle" + (bubbleOn ? " on" : "")}
          onClick={toggleBubble}
          role="switch"
          aria-checked={bubbleOn}
          title={bubbleOn ? "Hide the floating RecallOS bubble" : "Show the floating RecallOS bubble"}
        >
          <img src={appIcon} alt="" />
          <span className="bubble-toggle-label">Floating bubble</span>
          <span className="switch" aria-hidden="true" />
        </button>
      </aside>

      {view === "stats" && <StatsPanel />}
      {view === "settings" && <SettingsPanel onChanged={() => setTick((t) => t + 1)} notify={notify} />}

      {isListView && (
        <section className="main-col">
          {selected ? (
            <ItemDetail
              key={selected.id}
              item={selected}
              projects={projects}
              aiReady={aiReady}
              notify={notify}
              onBack={() => setSelectedId(null)}
            />
          ) : (
            <>
              {project && <ProjectHeader key={project.id} project={project} notify={notify} />}
              <div className="list-search">
                <input
                  className="input"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={
                    view === "imported" ? "Search chat history…" : project ? `Search ${project.name}…` : "Search…"
                  }
                  spellCheck={false}
                />
              </div>
              <ul className="item-list">
                {rows.map(({ item, snippet }) => {
                  const itemProject = projects.find((p) => p.id === item.project_id);
                  return (
                    <li
                      key={item.id}
                      className="item-row"
                      onClick={() => {
                        setSelectedId(item.id);
                        if (query.trim()) api.useItem(item.id, "open").catch(logFailure("library: log retrieval"));
                      }}
                    >
                      <div className="item-row-head">
                        <span className="item-avatar" style={{ background: sourceColor(originName(item)) }}>
                          {originName(item).trim().charAt(0).toUpperCase() || "?"}
                        </span>
                        <span className="item-title">{displayTitle(item)}</span>
                        {item.favorite && (
                          <span className="star" aria-label="Favorite">
                            ★
                          </span>
                        )}
                      </div>
                      <div className="item-sub">
                        {itemProject && !project && (
                          <span className="project-tag">
                            <ProjectDot color={itemProject.color} />
                            {itemProject.name}
                          </span>
                        )}
                        {item.ai_status === "pending" && aiReady && <span className="kind">titling…</span>}
                        {item.ai_status === "error" && <span className="kind kind-error">AI failed</span>}
                        <span className="muted small">
                          {originLabel(item)} · {shortDate(item.created_at)}
                        </span>
                      </div>
                      <div className="item-preview">
                        {snippet ? <Snippet text={snippet} /> : item.summary || plainPreview(item.content, 200)}
                      </div>
                    </li>
                  );
                })}
                {rows.length === 0 && <li className="empty">{emptyText()}</li>}
              </ul>
            </>
          )}
        </section>
      )}

      {toast && <div className="toast">{toast}</div>}
    </div>
  );
}

function NewProjectInput({ onDone, notify }: { onDone: (p: Project | null) => void; notify: (m: string) => void }) {
  const [name, setName] = useState("");
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => ref.current?.focus(), []);
  const create = async () => {
    if (!name.trim()) return onDone(null);
    try {
      onDone(await api.createProject(name));
    } catch (e) {
      notify(errorText(e));
    }
  };
  return (
    <input
      ref={ref}
      className="input new-project"
      value={name}
      placeholder="Project name, then Enter"
      onChange={(e) => setName(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter") create();
        if (e.key === "Escape") onDone(null);
      }}
      onBlur={() => !name.trim() && onDone(null)}
    />
  );
}

function ProjectHeader({ project, notify }: { project: Project; notify: (m: string) => void }) {
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState(project.name);

  const rename = async () => {
    if (name.trim() && name.trim() !== project.name) {
      try {
        await api.renameProject(project.id, name);
      } catch (e) {
        notify(errorText(e));
        return;
      }
    }
    setRenaming(false);
  };

  const remove = async () => {
    const { ask } = await import("@tauri-apps/plugin-dialog");
    const moved = project.count
      ? ` Its ${project.count} saved item${project.count > 1 ? "s" : ""} will move to the Inbox.`
      : "";
    const ok = await ask(`Delete the project ${project.name}?${moved}`, { title: "RecallOS", kind: "warning" });
    if (ok) await api.deleteProject(project.id).catch((e) => notify(errorText(e)));
  };

  const copy = async () => {
    try {
      const n = await api.copyProject(project.id);
      notify(`Copied ${n} item${n > 1 ? "s" : ""} from ${project.name}. Paste it into ChatGPT or Claude as context.`);
    } catch (e) {
      notify(errorText(e));
    }
  };

  return (
    <div className="project-head">
      {renaming ? (
        <input
          className="input"
          value={name}
          autoFocus
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") rename();
            if (e.key === "Escape") {
              setName(project.name);
              setRenaming(false);
            }
          }}
          onBlur={rename}
        />
      ) : (
        <div className="project-title">
          <ProjectDot color={project.color} />
          <span>{project.name}</span>
        </div>
      )}
      <div className="project-actions">
        <button className="btn primary" onClick={copy} disabled={project.count === 0} title="Copies everything in this project as one block to paste into an AI chat">
          Copy for AI
        </button>
        <button className="btn ghost" onClick={() => setRenaming(true)}>
          Rename
        </button>
        <button className="btn ghost danger" onClick={remove}>
          Delete
        </button>
      </div>
    </div>
  );
}

function VersionHistory({ id, notify, disabled }: { id: number; notify: (message: string) => void; disabled: boolean }) {
  const [versions, setVersions] = useState<NoteVersion[] | null>(null);
  const [busy, setBusy] = useState(false);
  const toggle = async () => {
    if (versions) return setVersions(null);
    setBusy(true);
    try {
      setVersions(await api.listVersions(id));
    } catch (e) {
      notify(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const restore = async (version: number) => {
    if (!versions?.length || disabled || busy) return;
    setBusy(true);
    try {
      const { ask } = await import("@tauri-apps/plugin-dialog");
      if (!await ask("Restore this text and its metadata in the current project? Any clients paired to this project can read the restored note. The current text will be kept in history.", { title: "RecallOS", kind: "warning" })) return;
      await api.restoreVersion(id, version, versions[0].id);
      setVersions(null);
      notify("Version restored");
    } catch (e) {
      notify(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="note-history">
      <button className="pill-btn" disabled={busy} aria-expanded={!!versions} onClick={toggle}>
        {versions ? "Hide history" : "Version history"}
      </button>
      {versions?.length === 0 && <p className="muted small">No previous versions.</p>}
      {versions?.map((v) => (
        <details key={v.id}>
          <summary>Before {v.edited_by} · {new Date(v.edited_at).toLocaleString()}</summary>
          <div className="history-preview">
            <strong>{v.title}</strong>
            <p>{v.content}</p>
            {v.note && <p>Note — {v.note}</p>}
            {v.summary && <p>Summary — {v.summary}</p>}
            {v.tags && <p>Tags — {v.tags}</p>}
          </div>
          <button className="btn" disabled={disabled || busy} onClick={() => restore(v.id)}>Restore this version</button>
        </details>
      ))}
    </section>
  );
}

function ItemDetail({
  item,
  projects,
  aiReady,
  notify,
  onBack,
}: {
  item: Item;
  projects: Project[];
  aiReady: boolean;
  notify: (m: string) => void;
  onBack: () => void;
}) {
  const [draft, setDraft] = useState({
    title: item.title,
    summary: item.summary,
    tags: item.tags,
    note: item.note,
  });
  const [mode, setMode] = useState<"rendered" | "raw">("rendered");
  const [editing, setEditing] = useState(false);
  const [editText, setEditText] = useState(item.content);
  const [editError, setEditError] = useState(false);
  const [saving, setSaving] = useState(false);
  // The text shown. It follows the stored item and updates at once after a save.
  const [shown, setShown] = useState(item.content);
  const [storedSeen, setStoredSeen] = useState(item.content);
  if (storedSeen !== item.content) {
    setStoredSeen(item.content);
    if (!editing) setShown(item.content);
  }
  const ai = aiFields(item);
  const captured = item.origin === "capture";
  const dirty =
    draft.title !== item.title ||
    draft.summary !== item.summary ||
    draft.tags !== item.tags ||
    draft.note !== item.note;

  useEffect(() => {
    setDraft({ title: item.title, summary: item.summary, tags: item.tags, note: item.note });
  }, [item.updated_at, item.title, item.summary, item.tags, item.note]);

  const moveTo = async (value: string) => {
    try {
      await api.setItemProject(item.id, value ? Number(value) : null);
    } catch (e) {
      notify(errorText(e));
    }
  };

  const save = async (patch: ItemPatch) => {
    try {
      await api.updateItem(item.id, patch);
    } catch (e) {
      notify(errorText(e));
    }
  };

  const remove = async () => {
    const { ask } = await import("@tauri-apps/plugin-dialog");
    const ok = await ask("Delete this item? This can't be undone.", { title: "RecallOS", kind: "warning" });
    if (ok) {
      await api.deleteItem(item.id).catch((e) => notify(errorText(e)));
    }
  };

  const startEdit = () => {
    setEditText(shown);
    setEditError(false);
    setEditing(true);
  };

  const saveEdit = async () => {
    setSaving(true);
    try {
      await api.updateItem(item.id, { content: editText });
      setShown(editText);
      setEditing(false);
      setEditError(false);
      setMode("rendered");
    } catch (e) {
      logFailure("library: save edit")(e);
      setEditError(true);
    } finally {
      setSaving(false);
    }
  };

  const cancelEdit = () => {
    setEditing(false);
    setEditError(false);
    setEditText(shown);
  };

  const copy = async () => {
    await api.useItem(item.id, "copy").then(() => notify("Copied")).catch((e) => notify(errorText(e)));
  };

  const openSource = async () => {
    if (!item.source_url) return;
    const { openUrl } = await import("@tauri-apps/plugin-opener");
    await api.useItem(item.id, "source").catch(logFailure("library: log source open"));
    await openUrl(item.source_url);
  };

  const AiTag = ({ field }: { field: string }) =>
    ai.has(field) ? (
      <span className="ai-tag" title="Written by AI. Edit it to make it yours.">
        AI
      </span>
    ) : null;

  const name = originName(item);

  return (
    <article className="chat-detail">
      <header className="chat-head">
        <div className="chat-who">
          <span className="chat-avatar" style={{ background: sourceColor(name) }}>
            {name.trim().charAt(0).toUpperCase() || "?"}
          </span>
          <div className="chat-who-text">
            <div className="chat-origin">
              {originLabel(item)}
              {item.source_title && item.source_title !== item.title ? ` · ${item.source_title}` : ""}
            </div>
            <div className="chat-date muted small">saved {new Date(item.created_at).toLocaleString()}</div>
          </div>
        </div>
        <div className="chat-actions">
          <button className="pill-btn" onClick={onBack}>
            ← Back
          </button>
          <button className="pill-btn primary" onClick={copy}>
            Copy text
          </button>
          {item.source_url && (
            <button className="pill-btn" onClick={openSource}>
              Open original
            </button>
          )}
          <button className="pill-btn" onClick={() => save({ favorite: !item.favorite })}>
            {item.favorite ? "★ Favorite" : "☆ Favorite"}
          </button>
          <button className="pill-btn danger" onClick={remove}>
            Delete
          </button>
        </div>
      </header>

      {captured && <VersionHistory key={item.id} id={item.id} notify={notify} disabled={dirty || editing || saving} />}
      {captured && item.ai_status === "pending" && (
        <div className="hint">
          {aiReady
            ? "AI is writing a title, summary and tags…"
            : "Waiting for AI tagging: add an Anthropic API key under Settings & import, or fill these fields in yourself."}
        </div>
      )}
      {captured && item.ai_status === "error" && (
        <div className="hint error">
          AI tagging failed: {item.ai_error}{" "}
          <button className="link" onClick={() => api.retryAi(item.id).catch((e) => notify(errorText(e)))}>
            Retry
          </button>
        </div>
      )}

      {captured && item.ai_status === "no_text" && <div className="hint">No text to tag</div>}

      <div className="chat-title-row">
        <input
          className="chat-title-input"
          value={draft.title}
          placeholder={displayTitle(item)}
          onChange={(e) => setDraft({ ...draft, title: e.target.value })}
        />
        <AiTag field="title" />
      </div>

      {captured && (
        <textarea
          className="chat-summary-input"
          rows={1}
          value={draft.summary}
          placeholder="One-line summary…"
          onChange={(e) => setDraft({ ...draft, summary: e.target.value })}
        />
      )}

      <div className="chat-meta-row">
        <select className="pill-select" value={item.project_id ?? ""} onChange={(e) => moveTo(e.target.value)}>
          <option value="">Inbox</option>
          {projects.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
        {captured && (
          <>
            <input
              className="pill-input"
              value={draft.tags}
              placeholder="tags, comma separated"
              onChange={(e) => setDraft({ ...draft, tags: e.target.value })}
            />
            <AiTag field="tags" />
          </>
        )}
      </div>

      {dirty && (
        <div className="save-row">
          <button className="pill-btn primary" onClick={() => save(draft)}>
            Save changes
          </button>
          <button
            className="pill-btn"
            onClick={() =>
              setDraft({ title: item.title, summary: item.summary, tags: item.tags, note: item.note })
            }
          >
            Discard
          </button>
        </div>
      )}

      <div className="chat-card">
        {item.prompt && (
          <div className="chat-turn user">
            <span className="chat-turn-label">You asked</span>
            <div className="chat-turn-text">{item.prompt}</div>
          </div>
        )}
        <div className="chat-turn answer">
          <span className="chat-turn-label">
            {item.prompt ? "Answer" : captured ? "What you saved" : "Answer"}
          </span>
          <div className="md-toolbar">
            <button
              className={"pill-btn" + (!editing && mode === "rendered" ? " primary" : "")}
              onClick={() => {
                setEditing(false);
                setMode("rendered");
              }}
            >
              Rendered
            </button>
            <button
              className={"pill-btn" + (!editing && mode === "raw" ? " primary" : "")}
              onClick={() => {
                setEditing(false);
                setMode("raw");
              }}
            >
              Raw
            </button>
            <button className={"pill-btn" + (editing ? " primary" : "")} onClick={startEdit}>
              Edit
            </button>
          </div>
          {editing ? (
            <div className="md-edit">
              <textarea
                className="md-edit-input"
                rows={12}
                value={editText}
                spellCheck={false}
                aria-label="Item text"
                onChange={(e) => setEditText(e.target.value)}
              />
              {editError && (
                <div className="hint error" role="alert">
                  Couldn't save your edit. Your changes are still here, try again.
                </div>
              )}
              <div className="save-row">
                <button className="pill-btn primary" onClick={saveEdit} disabled={saving}>
                  Save
                </button>
                <button className="pill-btn" onClick={cancelEdit} disabled={saving}>
                  Cancel
                </button>
              </div>
            </div>
          ) : (
            <Markdown item={{ id: item.id, content: shown }} mode={mode} />
          )}
        </div>
      </div>

      <div className="chat-note">
        <span className="chat-note-label">Your note</span>
        <textarea
          className="chat-note-input"
          rows={2}
          value={draft.note}
          placeholder="Why this matters, what you decided, what to check…"
          onChange={(e) => setDraft({ ...draft, note: e.target.value })}
        />
      </div>
    </article>
  );
}
