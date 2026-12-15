import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-autostart", () => ({ isEnabled: vi.fn(async () => false), enable: vi.fn(), disable: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ ask: vi.fn(), open: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { ask } from "@tauri-apps/plugin-dialog";
import type { EmbedStatus, Settings } from "../api";
import SettingsPanel, { embedLine } from "./Settings";

const invokeMock = vi.mocked(invoke);
const askMock = vi.mocked(ask);

const base: Settings = {
  ai_enabled: false,
  ai_notice_seen: false,
  model: "claude-opus-5-5",
  key_source: "none",
  capture_hotkey: "ctrl+alt+k",
  search_hotkey: "ctrl+alt+f",
  data_dir: "C:\\data",
  hotkey_errors: [],
  show_bubble: true,
  current_project: null,
  mcp_access: "off",
  mcp_bridge_path: "C:\\Users\\me\\AppData\\Local\\RecallOS\\recallos-mcp.exe",
  mcp_error: null,
  semantic_search: false,
};

type Handlers = Record<string, (args: Record<string, unknown>) => unknown>;

function backend(settings: Settings, extra: Handlers = {}) {
  const calls: { cmd: string; args: Record<string, unknown> }[] = [];
  invokeMock.mockImplementation(async (cmd: string, args?: unknown) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push({ cmd, args: a });
    if (extra[cmd]) return extra[cmd](a);
    if (cmd === "get_settings") return settings;
    if (cmd === "list_connections" || cmd === "list_projects") return [];
    throw `unexpected command ${cmd}`;
  });
  return calls;
}

function renderPanel() {
  const notify = vi.fn();
  const onChanged = vi.fn();
  render(<SettingsPanel notify={notify} onChanged={onChanged} />);
  return { notify, onChanged };
}

beforeEach(() => {
  invokeMock.mockReset();
  askMock.mockReset();
});

describe("Settings: AI consent", () => {
  it("states what is sent, and shows no first-run banner when AI is off", async () => {
    backend(base);
    renderPanel();
    expect(await screen.findByText(/Nothing is sent until you turn it on/)).toBeInTheDocument();
    expect(screen.queryByText(/AI tagging is on/)).not.toBeInTheDocument();
    expect(screen.getByLabelText(/Tag new captures with AI/)).not.toBeChecked();
  });

  it("shows existing users a one-time notice and remembers it was read", async () => {
    const calls = backend({ ...base, ai_enabled: true }, {
      save_settings: (a) => ({ ...base, ai_enabled: true, ai_notice_seen: (a.update as Settings).ai_notice_seen }),
    });
    renderPanel();
    expect(await screen.findByText(/AI tagging is on/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(screen.queryByText(/AI tagging is on/)).not.toBeInTheDocument());
    expect(calls.find((c) => c.cmd === "save_settings")?.args).toEqual({ update: { ai_notice_seen: true } });
  });
});

describe("Settings: API key", () => {
  it("says the key lives in Windows Credential Manager, not in a file", async () => {
    backend(base);
    renderPanel();
    expect(await screen.findByText(/stored in Windows Credential Manager, not in a file/)).toBeInTheDocument();
    expect(screen.queryByText(/plain text/)).not.toBeInTheDocument();
  });

  it("shows the backend's error when the key cannot be saved, and clears nothing", async () => {
    backend(base, {
      save_settings: () => {
        throw "Could not save the key to Windows Credential Manager: access denied";
      },
    });
    renderPanel();
    const input = await screen.findByPlaceholderText("sk-ant-…");
    await userEvent.type(input, "sk-ant-test");
    await userEvent.click(screen.getByRole("button", { name: "Save key" }));
    expect(await screen.findByText(/Could not save the key to Windows Credential Manager/)).toBeInTheDocument();
  });
});

describe("Settings: hotkeys", () => {
  it("shows the hotkey error returned by the backend", async () => {
    backend({ ...base, hotkey_errors: ["Capture hotkey ctrl+alt+k is in use by another app (x)"] });
    renderPanel();
    expect(await screen.findByText(/is in use by another app/)).toBeInTheDocument();
  });
});

describe("Settings: AI apps (MCP)", () => {
  it("is off by default and shows no connection steps", async () => {
    backend(base);
    renderPanel();
    expect(await screen.findByRole("radio", { name: /Off/ })).toBeChecked();
    expect(screen.queryByText(/Connect Claude Code/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Connect Codex/)).not.toBeInTheDocument();
  });

  it("sends the chosen access level to the backend", async () => {
    const calls = backend(base, { save_settings: (a) => ({ ...base, ...(a.update as object) }) });
    renderPanel();
    await userEvent.click(await screen.findByRole("radio", { name: /Read and save/ }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_settings")).toBe(true));
    expect(calls.find((c) => c.cmd === "save_settings")?.args).toEqual({ update: { mcp_access: "read_write" } });
    expect(await screen.findByRole("radio", { name: /Read and save/ })).toBeChecked();
  });

  it("defaults a new connection to one project and read only", async () => {
    const calls = backend({ ...base, mcp_access: "read_write" }, {
      list_projects: () => [{id: 4, name: "Demo"}],
      list_connections: () => [],
      pair_connection: () => "id",
    });
    renderPanel();
    const pair = await screen.findByRole("button", {name: "Create connection"});
    expect(pair).toBeDisabled();
    await userEvent.selectOptions(screen.getByLabelText("Shared project"), await screen.findByText("Demo"));
    await userEvent.click(pair);
    expect(calls.find((c) => c.cmd === "pair_connection")?.args).toEqual({label: "Codex", project: 4, write: false});
  });

  it.each(["Codex", "Claude Code", "Claude Desktop"])("copies the paired %s command with a quoted path", async (label) => {
    const path = "C:\\Users\\Example User\\RecallOS\\recallos-mcp.exe";
    backend({ ...base, mcp_access: "read_only", mcp_bridge_path: path }, {
      list_connections: () => [{id: "123abc", label, project_name: "Demo", can_write: true}],
    });
    const writeText = vi.fn(async (text: string) => void text);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: /Copy .* (command|config)/ }));
    const output = String(writeText.mock.calls[0]?.[0]);
    if (label === "Claude Desktop") {
      expect(JSON.parse(output).mcpServers.recallos).toEqual({command:path,args:["--connection","123abc"]});
    } else {
      expect(output).toContain('"' + path + '" --connection 123abc');
    }
    expect(screen.getByText(/Awaiting first connection/)).toHaveTextContent(/Read only/);
  });

  it("revokes by connection id even while paused", async () => {
    const calls = backend(base, {
      list_connections: () => [{id:"xyz", label:"Codex", project_name:"Demo"}],
      revoke_connection: () => undefined,
    });
    renderPanel();
    expect(await screen.findByText(/Paused/)).toBeInTheDocument();
    expect(screen.queryByText(/codex mcp add/)).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", {name:"Revoke Codex access"}));
    expect(calls.find((c) => c.cmd === "revoke_connection")?.args).toEqual({id:"xyz"});
  });

  it("tells the user when the copy fails instead of claiming success", async () => {
    backend({ ...base, mcp_access: "read_write" }, {
      list_connections: () => [{id:"xyz", label:"Claude Desktop", project_name:"Demo"}],
    });
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: vi.fn(async () => { throw new Error("denied"); }) },
      configurable: true,
    });
    const { notify } = renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: "Copy Claude Desktop config" }));
    expect(notify).toHaveBeenCalledWith(expect.stringContaining("Couldn't copy"));
    expect(notify).not.toHaveBeenCalledWith(expect.stringContaining("copied"));
  });

  it("shows why the server could not start", async () => {
    backend({ ...base, mcp_access: "read_write", mcp_error: "could not create the pipe (Windows error 5)" });
    renderPanel();
    expect(await screen.findByText(/could not create the pipe/)).toBeInTheDocument();
  });

  it("explains a missing helper program instead of showing a broken command", async () => {
    backend({ ...base, mcp_access: "read_write", mcp_bridge_path: null });
    renderPanel();
    expect(await screen.findByText(/recallos-mcp.exe\) was not found/)).toBeInTheDocument();
    expect(screen.queryByText(/claude mcp add/)).not.toBeInTheDocument();
    expect(screen.queryByText(/codex mcp add/)).not.toBeInTheDocument();
  });
});

describe("Settings: search by meaning", () => {
  const status = (over: Partial<EmbedStatus>): EmbedStatus => ({
    phase: "off",
    bytes_done: 0,
    bytes_total: 36_282_028,
    notes_done: 0,
    notes_total: 0,
    error: null,
    ...over,
  });

  it("is off by default, says what turning it on downloads, and asks the backend for nothing", async () => {
    const calls = backend(base);
    renderPanel();
    const box = await screen.findByLabelText("Search by meaning");
    expect(box).not.toBeChecked();
    expect(screen.getByText(/about 36 MB\) once from huggingface.co/)).toBeInTheDocument();
    expect(screen.getByText(/without internet/)).toBeInTheDocument();
    expect(calls.some((c) => c.cmd === "embed_status")).toBe(false);
  });

  it("turns on with one setting and then shows the download progress", async () => {
    const calls = backend(base, {
      save_settings: () => ({ ...base, semantic_search: true }),
      embed_status: () => status({ phase: "downloading", bytes_done: 12_400_000 }),
    });
    renderPanel();
    await userEvent.click(await screen.findByLabelText("Search by meaning"));
    expect(await screen.findByText(/Downloading the model… 12 of 36 MB/)).toBeInTheDocument();
    expect(calls.find((c) => c.cmd === "save_settings")?.args).toEqual({ update: { semantic_search: true } });
  });

  it("shows how many notes are searchable once it is ready", async () => {
    backend({ ...base, semantic_search: true }, { embed_status: () => status({ phase: "ready", notes_done: 40, notes_total: 40 }) });
    renderPanel();
    expect(await screen.findByText(/40 of 40 saved notes are searchable by meaning/)).toBeInTheDocument();
  });

  it("shows the reason it failed and retries on request", async () => {
    let tries = 0;
    const calls = backend({ ...base, semantic_search: true }, {
      embed_status: () =>
        tries === 0
          ? status({ phase: "error", error: "Could not reach huggingface.co: timed out" })
          : status({ phase: "downloading", bytes_done: 1_000_000 }),
      embed_retry: () => {
        tries += 1;
        return status({ phase: "downloading", bytes_done: 1_000_000 });
      },
    });
    renderPanel();
    expect(await screen.findByText(/Could not reach huggingface.co: timed out/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText(/Downloading the model/)).toBeInTheDocument();
    expect(tries).toBe(1);
    expect(calls.filter((c) => c.cmd === "embed_retry")).toHaveLength(1);
  });

  it("describes each stage in one line", () => {
    expect(embedLine(status({ phase: "starting" }))).toBe("Starting the model…");
    expect(embedLine(status({ phase: "indexing", notes_done: 3, notes_total: 9 }))).toBe("Indexing your notes… 3 of 9");
    expect(embedLine(status({ phase: "off" }))).toBe("");
  });
});

describe("Settings: loading failure", () => {
  it("shows the error instead of staying on Loading", async () => {
    invokeMock.mockRejectedValue("backend not ready");
    renderPanel();
    expect(await screen.findByText("backend not ready")).toBeInTheDocument();
  });
});

describe("Settings: delete library", () => {
  it("does nothing when the user cancels", async () => {
    const calls = backend(base);
    askMock.mockResolvedValue(false);
    renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: /Delete library/ }));
    expect(askMock).toHaveBeenCalledWith(
      "Delete all saved items, projects and stats? A backup copy is kept in the data folder.",
      expect.objectContaining({ kind: "warning" }),
    );
    expect(calls.some((c) => c.cmd === "delete_library")).toBe(false);
  });

  it("deletes after confirmation and tells the app to refresh", async () => {
    const calls = backend(base, { delete_library: () => undefined });
    askMock.mockResolvedValue(true);
    const { notify, onChanged } = renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: /Delete library/ }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "delete_library")).toBe(true));
    await waitFor(() => expect(onChanged).toHaveBeenCalled());
    expect(notify).toHaveBeenCalledWith(expect.stringContaining("backup copy"));
  });

  it("shows the error if deleting fails", async () => {
    backend(base, {
      delete_library: () => {
        throw "Could not back up the library before upgrading it: disk full";
      },
    });
    askMock.mockResolvedValue(true);
    renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: /Delete library/ }));
    expect(await screen.findByText(/disk full/)).toBeInTheDocument();
  });
});
