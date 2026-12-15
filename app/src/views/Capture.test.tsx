import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ hide: vi.fn() }) }));

import { invoke } from "@tauri-apps/api/core";
import CaptureView from "./Capture";

const invokeMock = vi.mocked(invoke);

const payload = {
  selected: "Use Tauri for the tray app",
  clipboard: "",
  source_app: "Notepad",
  source_title: "notes.txt",
  project_id: null,
  has_project_override: false,
};

function backend(saveResult: unknown) {
  const calls: { cmd: string; args: unknown }[] = [];
  invokeMock.mockImplementation(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    switch (cmd) {
      case "get_pending_capture":
        return payload;
      case "list_projects":
        return [];
      case "get_settings":
        return { current_project: null };
      case "save_capture":
        if (saveResult instanceof Error) throw saveResult.message;
        return saveResult;
      case "open_in_library":
      case "log_debug":
        return undefined;
      default:
        throw `unexpected command ${cmd}`;
    }
  });
  return calls;
}

beforeEach(() => {
  invokeMock.mockReset();
});

describe("save popup", () => {
  it("says Saved for a new item and does not open the library", async () => {
    const calls = backend({ id: 7, duplicate: false });
    render(<CaptureView />);
    await userEvent.click(await screen.findByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved")).toBeInTheDocument();
    expect(calls.some((c) => c.cmd === "open_in_library")).toBe(false);
  });

  it("says Already saved for a duplicate and opens the existing item", async () => {
    const calls = backend({ id: 5, duplicate: true });
    render(<CaptureView />);
    await userEvent.click(await screen.findByRole("button", { name: "Save" }));
    expect(await screen.findByText("Already saved. Opened the existing item.")).toBeInTheDocument();
    await waitFor(() => expect(calls.find((c) => c.cmd === "open_in_library")?.args).toEqual({ id: 5 }));
  });

  it("shows the error and lets the user try again when saving fails", async () => {
    backend(new Error("Nothing to save"));
    render(<CaptureView />);
    await userEvent.click(await screen.findByRole("button", { name: "Save" }));
    expect(await screen.findByText("Nothing to save")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
  });
});

// ----- rich capture: plain-text notice, image preview, image errors, note limit -----

const NOTICE = "Saved as plain text — formatting from the source wasn't available.";

function richBackend(p: Record<string, unknown>, extra: Record<string, (args: unknown) => unknown> = {}) {
  const calls: { cmd: string; args: unknown }[] = [];
  invokeMock.mockImplementation(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    if (extra[cmd]) return extra[cmd](args);
    switch (cmd) {
      case "get_pending_capture":
        return { ...payload, ...p };
      case "list_projects":
        return [];
      case "get_settings":
        return { current_project: null };
      case "get_pending_image":
        return [137, 80, 78, 71];
      case "save_capture":
      case "save_pending_image":
        return { id: 9, duplicate: false };
      case "open_in_library":
      case "log_debug":
        return undefined;
      default:
        throw `unexpected command ${cmd}`;
    }
  });
  return calls;
}

const pendingImage = { temp_path: "x", width: 10, height: 10 };

describe("save popup: plain-text notice", () => {
  it("shows the notice for a plain-text fallback", async () => {
    richBackend({ plain_text_fallback: true });
    render(<CaptureView />);
    expect(await screen.findByText(NOTICE)).toBeInTheDocument();
  });

  it("shows no notice when the text kept its formatting", async () => {
    richBackend({ plain_text_fallback: false });
    render(<CaptureView />);
    await screen.findByDisplayValue(payload.selected);
    expect(screen.queryByText(NOTICE)).not.toBeInTheDocument();
  });

  it("shows no notice for an empty payload", async () => {
    richBackend({ selected: "", plain_text_fallback: true });
    render(<CaptureView />);
    await screen.findByText(/No selected text was found/);
    expect(screen.queryByText(NOTICE)).not.toBeInTheDocument();
  });

  it("hides the notice once the text is edited or cleared", async () => {
    richBackend({ plain_text_fallback: true });
    render(<CaptureView />);
    await screen.findByText(NOTICE);
    const box = screen.getByPlaceholderText("The text to keep");
    await userEvent.type(box, "!");
    expect(screen.queryByText(NOTICE)).not.toBeInTheDocument();
    await userEvent.clear(box);
    expect(screen.queryByText(NOTICE)).not.toBeInTheDocument();
  });

  it("shows the notice for clipboard text that fell back to plain text", async () => {
    richBackend({ selected: "", clipboard: "from the clipboard", clipboard_plain_text_fallback: true });
    render(<CaptureView />);
    await userEvent.click(await screen.findByRole("button", { name: /Use what's on the clipboard/ }));
    expect(await screen.findByText(NOTICE)).toBeInTheDocument();
  });
});

describe("save popup: images", () => {
  it("shows the preview instead of the text box and saves the image with note and project", async () => {
    const calls = richBackend({
      selected: "",
      pending_image: pendingImage,
      project_id: 4,
      has_project_override: true,
    });
    render(<CaptureView />);
    const img = await screen.findByRole("img", { name: "Image to save" });
    expect(img.getAttribute("src")).toMatch(/^data:image\/png;base64,/);
    expect(screen.queryByPlaceholderText("The text to keep")).not.toBeInTheDocument();
    expect(screen.queryByText(/No selected text was found/)).not.toBeInTheDocument();
    expect(screen.getByText(/^Image \d{4}-\d{2}-\d{2} \d{2}:\d{2}$/)).toBeInTheDocument();

    const save = screen.getByRole("button", { name: "Save" });
    expect(save).toBeEnabled(); // the note is optional for images
    await userEvent.type(screen.getByPlaceholderText(/Your note/), "chart");
    await userEvent.click(save);
    expect(await screen.findByText("Saved")).toBeInTheDocument();
    expect(calls.find((c) => c.cmd === "save_pending_image")?.args).toEqual({ note: "chart", project: 4 });
    expect(calls.some((c) => c.cmd === "save_capture")).toBe(false);
  });

  it("says Already saved for a duplicate image and opens the existing item", async () => {
    const calls = richBackend(
      { selected: "", pending_image: pendingImage },
      { save_pending_image: () => ({ id: 3, duplicate: true }) },
    );
    render(<CaptureView />);
    await screen.findByRole("img", { name: "Image to save" });
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Already saved. Opened the existing item.")).toBeInTheDocument();
    await waitFor(() => expect(calls.find((c) => c.cmd === "open_in_library")?.args).toEqual({ id: 3 }));
  });

  it("shows the image error and still offers text entry", async () => {
    const msg = "This image is over the 10 MB limit, so it wasn't saved.";
    richBackend({ selected: "", image_error: msg });
    render(<CaptureView />);
    expect(await screen.findByText(msg)).toBeInTheDocument();
    expect(screen.getByPlaceholderText("The text to keep")).toBeInTheDocument();
  });

  it("uses the image on the clipboard when asked", async () => {
    const calls = richBackend(
      { selected: "", clipboard_image: pendingImage },
      { use_clipboard_image: () => pendingImage },
    );
    render(<CaptureView />);
    await userEvent.click(await screen.findByRole("button", { name: "Use the image on the clipboard" }));
    expect(await screen.findByRole("img", { name: "Image to save" })).toBeInTheDocument();
    expect(calls.some((c) => c.cmd === "use_clipboard_image")).toBe(true);
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_pending_image")).toBe(true));
  });

  it("does not submit a note over 5,000 characters", async () => {
    const calls = richBackend({ selected: "", pending_image: pendingImage });
    render(<CaptureView />);
    await screen.findByRole("img", { name: "Image to save" });
    const noteBox = screen.getByPlaceholderText(/Your note/) as HTMLInputElement;
    fireEvent.change(noteBox, { target: { value: "x".repeat(5001) } });
    expect(screen.getByText("Note is too long. The limit is 5,000 characters.")).toBeInTheDocument();
    expect(noteBox.value).toHaveLength(5000);
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_pending_image")).toBe(true));
    const sent = calls.find((c) => c.cmd === "save_pending_image")?.args as { note: string };
    expect(sent.note.length).toBeLessThanOrEqual(5000);
  });
});
