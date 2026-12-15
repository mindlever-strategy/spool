import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { type Project, api, EmbedStatus, errorText, ImportReport, McpAccess, Settings } from "../api";

const ACCESS_CHOICES: { value: McpAccess; label: string; detail: string }[] = [
  { value: "off", label: "Off", detail: "No AI app can reach your notes." },
  { value: "read_only", label: "Read only", detail: "They can search and read your notes." },
  { value: "read_write", label: "Read and save", detail: "Clients can request saves and edits. You approve each change." },
];

/** Client setup instructions, as text to copy. The path is JSON-escaped for Claude Desktop's config file. */
export function connectSnippets(bridgePath: string, id: string) {
  return {
    codex: `codex mcp add recallos -- "${bridgePath}" --connection ${id}`,
    claudeCode: `claude mcp add --scope user recallos -- "${bridgePath}" --connection ${id}`,
    claudeDesktop: JSON.stringify({ mcpServers: { recallos: { command: bridgePath, args: ["--connection", id] } } }, null, 2),
  };
}

function megabytes(bytes: number) {
  return Math.round(bytes / 1_000_000);
}

/** One line on how far search by meaning has got. */
export function embedLine(e: EmbedStatus): string {
  switch (e.phase) {
    case "downloading":
      return `Downloading the model… ${megabytes(e.bytes_done)} of ${megabytes(e.bytes_total)} MB`;
    case "starting":
      return "Starting the model…";
    case "indexing":
      return `Indexing your notes… ${e.notes_done} of ${e.notes_total}`;
    case "ready":
      return `Ready. ${e.notes_done} of ${e.notes_total} saved notes are searchable by meaning. Imported chats are searched by words only.`;
    case "error":
      return `Search by meaning could not start: ${e.error ?? "unknown error"}`;
    default:
      return "";
  }
}

function CopyBlock({ text, label, notify }: { text: string; label: string; notify: (m: string) => void }) {
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      notify(`${label} copied`);
    } catch {
      notify("Couldn't copy. Select the text and copy it by hand.");
    }
  };
  return (
    <div className="codeblock">
      <pre>{text}</pre>
      <button className="btn" onClick={copy} aria-label={`Copy ${label}`}>
        Copy
      </button>
    </div>
  );
}

type Connection = {
  id: string;
  label: string;
  project_name: string;
  can_write: boolean;
  last_seen: string | null;
};

function Connections({ settings, notify }: { settings: Settings; notify: (m: string) => void }) {
  const [clients, setClients] = useState<Connection[]>([]);
  const [projects, setProjects] = useState<Project[]>([]);
  const [project, setProject] = useState("");
  const [label, setLabel] = useState("Codex");
  const [write, setWrite] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const enabled = settings.mcp_access !== "off";
  const editing = settings.mcp_access === "read_write";
  const path = settings.mcp_bridge_path;
  const refresh = async () => {
    const [rows, choices] = await Promise.all([invoke<Connection[]>("list_connections"), api.listProjects()]);
    setClients(rows);
    setProjects(choices);
  };
  useEffect(() => {
    refresh().catch((e) => setFailure(errorText(e)));
  }, []);
  const run = async (op: () => Promise<unknown>) => {
    setBusy(true);
    setFailure("");
    try {
      await op();
      await refresh();
    } catch (e) {
      setFailure(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="connections">
      <h3>Project connections</h3>
      <p className="muted small">Pair each client separately. Clients only see captured notes in the selected project.
        Inbox and imported chats stay private. Switching access off pauses all connections. Revoke one to remove it.</p>
      {enabled && path && !settings.mcp_error && (
        <>
          <div className="pair-controls">
            <label>AI client
              <select value={label} onChange={(e) => setLabel(e.target.value)}>
                {["Codex", "Claude Code", "Claude Desktop"].map((name) => <option key={name}>{name}</option>)}
              </select>
            </label>
            <label>Shared project
              <select value={project} onChange={(e) => setProject(e.target.value)}>
                <option value="">Choose a project</option>
                {projects.map((p) => <option value={p.id} key={p.id}>{p.name}</option>)}
              </select>
            </label>
          </div>
          {!projects.length && <p className="muted small">Create a project in the library sidebar, then refresh.</p>}
          {editing && <label className="toggle">
            <input type="checkbox" checked={write} onChange={(e) => setWrite(e.target.checked)} />
            Allow saves and edits after my approval
          </label>}
          <button className="btn primary" disabled={busy || !project}
            onClick={() => run(() => invoke("pair_connection", { label, project: Number(project), write: editing && write }))}>
            Create connection
          </button>
        </>
      )}
      <button className="btn" disabled={busy} onClick={() => run(() => Promise.resolve())}>Refresh status</button>
      {failure && <div className="hint error">{failure}</div>}
      {clients.map((c) => {
        const snippets = path && connectSnippets(path, c.id);
        const desktop = c.label === "Claude Desktop";
        return (
          <div className="connection-row" key={c.id}>
            <strong>{c.label} · {c.project_name}</strong>
            <p className="muted small">
              {!enabled ? "Paused" : c.can_write && editing ? "Read and request changes" : "Read only"}
              {" · "}{c.last_seen ? "Helper last authenticated " + new Date(c.last_seen).toLocaleString() : "Awaiting first connection"}
            </p>
            {enabled && snippets && !settings.mcp_error && (
              <>
                <p className="muted small">
                  {desktop ? "Merge the recallos entry into mcpServers in Claude Desktop settings. Quit and reopen Claude."
                    : "Run once in PowerShell. Replace any previous recallos registration first, then start a fresh session."}
                  {" "}Keep this setup private. Test by asking the client to list its RecallOS projects.
                </p>
                <CopyBlock label={desktop ? "Claude Desktop config" : c.label + " command"}
                  text={desktop ? snippets.claudeDesktop : c.label === "Codex" ? snippets.codex : snippets.claudeCode} notify={notify} />
              </>
            )}
            <button className="btn danger" disabled={busy} onClick={() => run(() => invoke("revoke_connection", { id: c.id }))}>
              Revoke {c.label} access
            </button>
          </div>
        );
      })}
    </section>
  );
}

export default function SettingsPanel({ onChanged, notify }: { onChanged: () => void; notify: (m: string) => void }) {
  const [s, setS] = useState<Settings | null>(null);
  const [model, setModel] = useState("");
  const [key, setKey] = useState("");
  const [captureKey, setCaptureKey] = useState("");
  const [searchKey, setSearchKey] = useState("");
  const [autostart, setAutostart] = useState<boolean | null>(null);
  const [importing, setImporting] = useState(false);
  const [report, setReport] = useState<ImportReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [embed, setEmbed] = useState<EmbedStatus | null>(null);
  const [tries, setTries] = useState(0);
  const semantic = s?.semantic_search ?? false;

  // While search by meaning is on, follow its progress until it settles.
  useEffect(() => {
    if (!semantic) {
      setEmbed(null);
      return;
    }
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        const e = await api.embedStatus();
        if (!live) return;
        setEmbed(e);
        if (e.phase !== "ready" && e.phase !== "error") timer = setTimeout(poll, 1500);
      } catch {
        /* the next change of settings starts polling again */
      }
    };
    poll();
    return () => {
      live = false;
      if (timer) clearTimeout(timer);
    };
  }, [semantic, tries]);

  const apply = (next: Settings) => {
    setS(next);
    setModel(next.model);
    setCaptureKey(next.capture_hotkey);
    setSearchKey(next.search_hotkey);
  };

  useEffect(() => {
    api.getSettings().then(apply).catch((e) => setError(errorText(e)));
    import("@tauri-apps/plugin-autostart")
      .then((m) => m.isEnabled())
      .then(setAutostart)
      .catch(() => setAutostart(null));
  }, []);

  const save = async (update: Parameters<typeof api.saveSettings>[0], msg = "Saved") => {
    setError(null);
    try {
      apply(await api.saveSettings(update));
      notify(msg);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const toggleAutostart = async () => {
    const m = await import("@tauri-apps/plugin-autostart");
    try {
      if (autostart) await m.disable();
      else await m.enable();
      setAutostart(await m.isEnabled());
    } catch (e) {
      setError(errorText(e));
    }
  };

  const doImport = async () => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const path = await open({
      multiple: false,
      directory: false,
      filters: [{ name: "ChatGPT or Claude export", extensions: ["zip", "json"] }],
    });
    if (!path || Array.isArray(path)) return;
    setImporting(true);
    setReport(null);
    setError(null);
    try {
      setReport(await api.importFile(path));
      onChanged();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setImporting(false);
    }
  };

  const doExport = async () => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const dir = await open({ directory: true, multiple: false, title: "Export captured items to…" });
    if (!dir || Array.isArray(dir)) return;
    try {
      const files = await api.exportLibrary(dir);
      notify("Exported: " + files.split("\n").map((f) => f.split(/[\\/]/).pop()).join(", "));
    } catch (e) {
      setError(errorText(e));
    }
  };

  const doDeleteLibrary = async () => {
    const { ask } = await import("@tauri-apps/plugin-dialog");
    const ok = await ask("Delete all saved items, projects and stats? A backup copy is kept in the data folder.", {
      title: "RecallOS",
      kind: "warning",
    });
    if (!ok) return;
    setError(null);
    try {
      await api.deleteLibrary();
      onChanged();
      notify("Library deleted. A backup copy is in the data folder.");
    } catch (e) {
      setError(errorText(e));
    }
  };

  if (!s) return <section className="panel">{error ? <div className="hint error">{error}</div> : "Loading…"}</section>;

  return (
    <section className="panel">
      <h1>Settings & import</h1>
      {error && <div className="hint error">{error}</div>}

      <h2>Import chat history</h2>
      <p className="muted">
        Request your data export from ChatGPT (Settings → Data controls → Export data) or Claude (Settings → Privacy →
        Export data). When the email arrives, pick the downloaded .zip here. Every answer becomes searchable; importing
        the same file twice adds nothing new.
      </p>
      <div className="row">
        <button className="btn primary" onClick={doImport} disabled={importing}>
          {importing ? "Importing…" : "Choose export file…"}
        </button>
      </div>
      {report && (
        <div className="hint">
          {report.format}: {report.conversations} conversations, {report.messages} answers found, {report.added} new.
        </div>
      )}

      <h2>AI tagging</h2>
      <p className="muted">
        After you save something, Claude writes a title, summary and tags in the background. Only captures you
        save are sent; imported chat history is not. Anything AI writes is marked AI until you edit it.
      </p>
      {s.ai_enabled && !s.ai_notice_seen && (
        <div className="hint">
          AI tagging is on. It sends the text of each capture you save, plus your note and its source, to Anthropic.
          You can turn it off below.{" "}
          <button className="link" onClick={() => save({ ai_notice_seen: true }, "Noted")}>
            Got it
          </button>
        </div>
      )}
      <label className="toggle">
        <input type="checkbox" checked={s.ai_enabled} onChange={(e) => save({ ai_enabled: e.target.checked })} />
        Tag new captures with AI
      </label>
      <p className="muted small">
        Turning this on sends the text of each capture you save, plus your note and its source, to Anthropic to
        write a title, summary and tags. Nothing is sent until you turn it on.
      </p>
      <div className="row">
        <label className="field grow">
          <span>Model</span>
          <input className="input" value={model} onChange={(e) => setModel(e.target.value)} />
        </label>
        <button className="btn" disabled={model === s.model} onClick={() => save({ model })}>
          Save model
        </button>
      </div>
      <p className="muted small">
        Default is claude-opus-5-5. For a cheaper pass, set claude-haiku-5-5.
      </p>
      <div className="row">
        <label className="field grow">
          <span>
            Anthropic API key{" "}
            <span className="muted small">
              (
              {s.key_source === "saved"
                ? "saved in RecallOS"
                : s.key_source === "env"
                  ? "using ANTHROPIC_API_KEY"
                  : "not set: AI tagging is paused"}
              )
            </span>
          </span>
          <input
            className="input"
            type="password"
            value={key}
            placeholder={s.key_source === "saved" ? "•••••••• (saved)" : "sk-ant-…"}
            onChange={(e) => setKey(e.target.value)}
            autoComplete="off"
          />
        </label>
        <button
          className="btn"
          disabled={!key.trim()}
          onClick={async () => {
            await save({ api_key: key }, "API key saved");
            setKey("");
          }}
        >
          Save key
        </button>
        {s.key_source === "saved" && (
          <button className="btn ghost" onClick={() => save({ api_key: "" }, "Saved key removed")}>
            Remove
          </button>
        )}
      </div>
      <p className="muted small">
        The key is stored in Windows Credential Manager, not in a file. Setting the ANTHROPIC_API_KEY environment
        variable instead keeps it out of RecallOS entirely.
      </p>
      <button
        className="btn ghost"
        onClick={() =>
          api
            .retryAi(null)
            .then((n) => notify(n ? `Retrying ${n} item(s)` : "Nothing to retry"))
            .catch((e) => setError(errorText(e)))
        }
      >
        Retry failed or untagged items
      </button>

      <h2>AI apps (Claude Desktop, Claude Code, Codex)</h2>
      <p className="muted">
        Let AI apps on this PC search your saved notes, and save new ones when you ask them to. They reach RecallOS
        through a small helper program, so keep RecallOS running. This sets the maximum for all connections. Pair each app below. Notes a client reads can go to its AI provider.
      </p>
      {ACCESS_CHOICES.map((c) => (
        <div key={c.value}>
          <label className="toggle">
            <input
              type="radio"
              name="mcp-access"
              checked={s.mcp_access === c.value}
              onChange={() => save({ mcp_access: c.value }, `AI apps: ${c.label.toLowerCase()}`)}
            />
            <strong>{c.label}</strong>
            <span className="muted"> — {c.detail}</span>
          </label>
        </div>
      ))}
      {s.mcp_access !== "off" && s.mcp_error && (
        <div className="hint error">AI app access could not start: {s.mcp_error}</div>
      )}
      {s.mcp_access !== "off" && !s.mcp_bridge_path && (
        <div className="hint">
          The helper program (recallos-mcp.exe) was not found next to RecallOS. Reinstall RecallOS, or build it with
          cargo build --bins.
        </div>
      )}
      <Connections settings={s} notify={notify} />

      <h2>Search by meaning</h2>
      <p className="muted">
        Find notes by what they mean, not only by the words in them. A search for "how am I charging customers" can
        then find a note about pricing. This also improves what AI apps find when they search your notes.
      </p>
      <label className="toggle">
        <input
          type="checkbox"
          checked={s.semantic_search}
          onChange={(e) =>
            save(
              { semantic_search: e.target.checked },
              e.target.checked ? "Search by meaning: on" : "Search by meaning: off",
            )
          }
        />
        <strong>Search by meaning</strong>
      </label>
      <p className="muted small">
        Turning this on downloads a small search model (about 36 MB) once from huggingface.co. After that it runs on
        this PC without internet, and your notes are never sent anywhere to make it work. Turning it off deletes the
        model and the index.
      </p>
      {s.semantic_search && embed && embedLine(embed) && (
        <div className={embed.phase === "error" ? "hint error" : "hint"}>
          {embedLine(embed)}
          {embed.phase === "error" && (
            <>
              {" "}
              <button
                className="btn"
                onClick={() =>
                  api
                    .embedRetry()
                    .then((e) => {
                      setEmbed(e);
                      setTries((t) => t + 1);
                    })
                    .catch((e) => setError(errorText(e)))
                }
              >
                Try again
              </button>
            </>
          )}
        </div>
      )}

      <h2>Hotkeys</h2>
      {s.hotkey_errors.map((e) => (
        <div key={e} className="hint error">
          {e}. Pick another combination below, or press Save hotkeys to try again.
        </div>
      ))}
      <div className="row">
        <label className="field">
          <span>Capture</span>
          <input className="input" value={captureKey} onChange={(e) => setCaptureKey(e.target.value)} />
        </label>
        <label className="field">
          <span>Search</span>
          <input className="input" value={searchKey} onChange={(e) => setSearchKey(e.target.value)} />
        </label>
        <button
          className="btn"
          disabled={captureKey === s.capture_hotkey && searchKey === s.search_hotkey && s.hotkey_errors.length === 0}
          onClick={() => save({ capture_hotkey: captureKey, search_hotkey: searchKey }, "Hotkeys updated")}
        >
          Save hotkeys
        </button>
      </div>
      <p className="muted small">Format: ctrl+alt+s, ctrl+shift+space, alt+f2…</p>

      <h2>App</h2>
      <label className="toggle">
        <input
          type="checkbox"
          checked={s.show_bubble}
          onChange={(e) => save({ show_bubble: e.target.checked }, e.target.checked ? "Bubble shown" : "Bubble hidden")}
        />
        Show the floating bubble (drag text onto it to save; click it to search)
      </label>
      <br />
      <label className="toggle">
        <input type="checkbox" checked={!!autostart} disabled={autostart === null} onChange={toggleAutostart} />
        Start RecallOS when Windows starts (in the tray)
      </label>
      <div className="row">
        <button className="btn" onClick={doExport}>
          Export captured items (Markdown + JSON)…
        </button>
      </div>
      <p className="muted small">Data folder: {s.data_dir}</p>

      <h2>Danger zone</h2>
      <div className="row">
        <button className="btn danger" onClick={doDeleteLibrary}>
          Delete library…
        </button>
      </div>
      <p className="muted small">
        Removes every saved item, project and stat. Your settings and API key stay. A backup copy of the library is
        kept in the data folder.
      </p>
    </section>
  );
}
