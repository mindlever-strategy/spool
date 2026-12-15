import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ ask: vi.fn() }));
import { ask } from "@tauri-apps/plugin-dialog";
import { invoke } from "@tauri-apps/api/core";
import type { Item } from "../api";
import LibraryView from "./Library";

const invokeMock = vi.mocked(invoke);

function makeItem(over: Partial<Item> = {}): Item {
  return {
    id: 1,
    content: "# Heading\n\nsome **bold** text",
    note: "",
    kind: "Auto",
    title: "A title",
    summary: "",
    tags: "",
    source_app: "Notepad",
    source_title: "",
    source_url: "",
    origin: "capture",
    prompt: "",
    favorite: false,
    ai_status: "none",
    ai_error: "",
    ai_fields: "",
    created_at: "2026-12-09T10:00:00+00:00",
    updated_at: "2026-12-09T10:00:00+00:00",
    project_id: null,
    images: [],
    ...over,
  };
}

function backend(items: Item[], updateFails = false, extra: Record<string, (args: unknown) => unknown> = {}) {
  const calls: { cmd: string; args: unknown }[] = [];
  invokeMock.mockImplementation(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    switch (cmd) {
      case "list_items":
        return { items, counts: { captured: items.length, imported: 0, ai_pending: 0, inbox: items.length } };
      case "list_projects":
        return [{ id: 5, name: "Alpha", color: "#ff0000", count: 0 }];
      case "get_settings":
        return { ai_enabled: true, key_source: "env", show_bubble: true };
      case "update_item":
        if (updateFails) throw "disk full";
        return undefined;
      case "use_item":
      case "log_debug":
        return undefined;
      default:
        if (extra[cmd]) return extra[cmd](args);
        throw `unexpected command ${cmd}`;
    }
  });
  return calls;
}

async function openItem(item: Item | Item[], updateFails = false, extra: Record<string, (args: unknown) => unknown> = {}) {
  const calls = backend(Array.isArray(item) ? item : [item], updateFails, extra);
  const user = userEvent.setup();
  render(<LibraryView />);
  await user.click(await screen.findByText(Array.isArray(item) ? item[0].title : item.title));
  return { calls, user };
}

beforeEach(() => {
  invokeMock.mockReset();
});

describe("Library item detail", () => {
  it("restores only the confirmed version of this note and keeps the latest revision guard", async () => {
    const { calls, user } = await openItem(makeItem(), false, {
      list_versions: () => [17, 12].map((id) => ({
        id, content: "Old text " + id, title: "Note", edited_by: "Edit " + id, edited_at: "2026-11-01T01:00:00Z",
      })),
      restore_version: () => undefined,
    });
    await user.click(await screen.findByRole("button", { name: "Version history" }));
    await user.click(await screen.findByText(/Before Edit 12/));
    expect(screen.getByText("Old text 12")).toBeVisible();
    const section = screen.getByText("Old text 12").closest("details")!;
    const btn = within(section).getByRole("button", { name: "Restore this version" });
    vi.mocked(ask).mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    await user.click(btn);
    expect(calls.some((c) => c.cmd === "restore_version")).toBe(false);
    await user.click(btn);
    await waitFor(() => expect(calls.find((c) => c.cmd === "restore_version")?.args).toEqual({id: 1, version: 12, latest: 17}));
  });

  it("opens rendered, and Raw shows the stored text exactly", async () => {
    const item = makeItem();
    const { user } = await openItem(item);
    expect(await screen.findByRole("heading", { name: "Heading" })).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Raw" }));
    expect(document.querySelector(".md-raw")?.textContent).toBe(item.content);
  });

  it("saves an edit through update_item and re-renders", async () => {
    const { calls, user } = await openItem(makeItem());
    await user.click(screen.getByRole("button", { name: "Edit" }));
    const box = screen.getByLabelText("Item text");
    await user.clear(box);
    await user.type(box, "## New text");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByRole("heading", { name: "New text" });
    expect(calls.find((c) => c.cmd === "update_item")?.args).toEqual({ id: 1, patch: { content: "## New text" } });
  });

  it("keeps the edit and shows the error when saving fails; Cancel restores the stored text", async () => {
    const { user } = await openItem(makeItem(), true);
    await user.click(screen.getByRole("button", { name: "Edit" }));
    const box = screen.getByLabelText("Item text") as HTMLTextAreaElement;
    await user.type(box, " more");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Couldn't save your edit. Your changes are still here, try again.");
    expect(box.value.endsWith(" more")).toBe(true);
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await screen.findByRole("heading", { name: "Heading" })).toBeTruthy();
  });

  it("Copy text still sends use_item copy", async () => {
    const { calls, user } = await openItem(makeItem());
    await user.click(screen.getByRole("button", { name: "Copy text" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "use_item" && JSON.stringify(c.args).includes("copy"))).toBe(true));
  });

  it("shows No text to tag for a no_text item", async () => {
    await openItem(makeItem({ ai_status: "no_text" }));
    expect(await screen.findByText("No text to tag")).toBeTruthy();
  });

  it("keeps AI failed and Retry for an error item", async () => {
    await openItem(makeItem({ ai_status: "error", ai_error: "boom" }));
    expect(await screen.findByText(/AI tagging failed: boom/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
  });

  it("shows the Image file missing box inside an image item and keeps the note and tags", async () => {
    const name = "b".repeat(32) + ".png";
    await openItem(
      makeItem({ content: `![shot](recall-image:${name})`, note: "my note", tags: "alpha, beta" }),
      false,
      { get_image: () => Promise.reject("gone") },
    );
    const box = await screen.findByText("Image file missing");
    expect(box.closest(".md")).toBeTruthy();
    expect((screen.getByPlaceholderText(/Why this matters/) as HTMLTextAreaElement).value).toBe("my note");
    expect((screen.getByPlaceholderText("tags, comma separated") as HTMLInputElement).value).toBe("alpha, beta");
  });

  it("moves the item to a project and back to the Inbox", async () => {
    const { calls, user } = await openItem(makeItem());
    const select = await screen.findByRole("combobox");
    await user.selectOptions(select, "Alpha");
    await waitFor(() => expect(calls.find((c) => c.cmd === "set_item_project")?.args).toEqual({ id: 1, project: 5 }));
    await user.selectOptions(select, "Inbox");
    await waitFor(() => expect(calls.filter((c) => c.cmd === "set_item_project").pop()?.args).toEqual({ id: 1, project: null }));
  });

  it("edit box starts with the stored text; Enter adds a line and does not save", async () => {
    const item = makeItem();
    const { calls, user } = await openItem(item);
    await user.click(screen.getByRole("button", { name: "Edit" }));
    const box = screen.getByLabelText("Item text") as HTMLTextAreaElement;
    expect(box.value).toBe(item.content);
    await user.type(box, "{Enter}next");
    expect(box.value).toBe(item.content + "\nnext");
    expect(calls.some((c) => c.cmd === "update_item")).toBe(false);
  });

  it("Cancel drops typed changes and Raw still shows the stored text", async () => {
    const item = makeItem();
    const { calls, user } = await openItem(item);
    await user.click(screen.getByRole("button", { name: "Edit" }));
    await user.type(screen.getByLabelText("Item text"), " zzz");
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await user.click(screen.getByRole("button", { name: "Raw" }));
    expect(document.querySelector(".md-raw")?.textContent).toBe(item.content);
    expect(calls.some((c) => c.cmd === "update_item")).toBe(false);
  });

  it("switching to another item opens it Rendered and resets Load remote images", async () => {
    const a = makeItem({ id: 1, title: "First", content: "![a](https://example.com/a.png)" });
    const b = makeItem({ id: 2, title: "Second", content: "# Second heading\n\n![b](https://example.com/b.png)" });
    const remote: string[] = [];
    const { user } = await openItem([a, b], false, {
      load_remote_image: (args) => {
        remote.push((args as { url: string }).url);
        return "data:image/png;base64,AAAA";
      },
    });
    await user.click(screen.getByRole("button", { name: "Load remote images" }));
    await user.click(screen.getByRole("button", { name: "Raw" }));
    await user.click(screen.getByRole("button", { name: /Back/ }));
    await user.click(await screen.findByText("Second"));
    expect(await screen.findByRole("heading", { name: "Second heading" })).toBeTruthy();
    expect(document.querySelector(".md-raw")).toBeNull();
    expect(screen.getByRole("button", { name: "Load remote images" })).toBeTruthy();
    expect(remote).not.toContain("https://example.com/b.png");
  });
});