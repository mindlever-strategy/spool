import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("@tauri-apps/api/dpi", () => ({
  LogicalSize: class {
    constructor(
      public width: number,
      public height: number,
    ) {}
  },
  PhysicalPosition: class {
    constructor(
      public x: number,
      public y: number,
    ) {}
  },
}));
vi.mock("@tauri-apps/api/window", () => {
  const win = {
    onMoved: vi.fn(async () => () => undefined),
    setSize: vi.fn(async () => undefined),
    setPosition: vi.fn(async () => undefined),
    show: vi.fn(async () => undefined),
    isVisible: vi.fn(async () => true),
    scaleFactor: vi.fn(async () => 1),
    outerPosition: vi.fn(async () => ({ x: 0, y: 0 })),
    startDragging: vi.fn(async () => undefined),
  };
  const monitor = { position: { x: 0, y: 0 }, size: { width: 1920, height: 1080 }, scaleFactor: 1 };
  return {
    getCurrentWindow: () => win,
    availableMonitors: vi.fn(async () => [monitor]),
    currentMonitor: vi.fn(async () => monitor),
    primaryMonitor: vi.fn(async () => monitor),
  };
});

import { invoke } from "@tauri-apps/api/core";
import BubbleView from "./Bubble";

const invokeMock = vi.mocked(invoke);

type Calls = { cmd: string; args: Record<string, unknown> }[];

function backend(handlers: Record<string, (args: Record<string, unknown>) => unknown> = {}): Calls {
  const calls: Calls = [];
  invokeMock.mockImplementation(async (cmd: string, args?: unknown) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push({ cmd, args: a });
    if (handlers[cmd]) return handlers[cmd](a);
    switch (cmd) {
      case "list_projects":
        return [{ id: 2, name: "Work", color: "#123456", count: 0 }];
      case "get_settings":
        return { show_bubble: true, current_project: 2 };
      case "save_dropped":
      case "save_dropped_image":
        return { id: 1, duplicate: false };
      case "open_capture_with":
      case "open_capture_with_image":
      case "log_debug":
        return undefined;
      default:
        throw `unexpected command ${cmd}`;
    }
  });
  return calls;
}

/** Fires a drop with the given drag data; jsdom has no DragEvent, so build one by hand. */
function drop(el: Element, data: Record<string, string>, files: File[] = [], shiftKey = false) {
  const event = new Event("drop", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "shiftKey", { value: shiftKey });
  Object.defineProperty(event, "dataTransfer", {
    value: { getData: (type: string) => data[type] ?? "", files, dropEffect: "none" },
  });
  fireEvent(el, event);
}

async function renderBubble() {
  const { container } = render(<BubbleView />);
  const bubble = container.querySelector(".bubble")!;
  // Wait until the current project is known, so drops target it.
  await waitFor(() => expect(screen.getByLabelText("Saving to Work")).toBeInTheDocument());
  return bubble;
}

const SAVE_CMDS = ["save_dropped", "save_dropped_image", "open_capture_with", "open_capture_with_image"];

beforeEach(() => {
  invokeMock.mockReset();
});

describe("bubble drops", () => {
  it("saves a dropped PNG with its bytes and the project", async () => {
    const calls = backend();
    const bubble = await renderBubble();
    const file = new File([new Uint8Array([137, 80, 78, 71, 1, 2])], "pic.png", { type: "image/png" });
    drop(bubble, { "text/uri-list": "https://example.com/pic.png" }, [file]);
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_dropped_image")).toBe(true));
    const args = calls.find((c) => c.cmd === "save_dropped_image")!.args;
    expect(args).toEqual({ bytes: [137, 80, 78, 71, 1, 2], html: null, project: 2 });
    expect(calls.some((c) => c.cmd === "save_dropped")).toBe(false);
    await waitFor(() => expect(bubble.getAttribute("title")).toBe("Saved to Work"));
  });

  it("sends the original bytes when a JPEG cannot be converted", async () => {
    const calls = backend();
    const bubble = await renderBubble();
    const file = new File([new Uint8Array([0xff, 0xd8, 0xff])], "photo.jpg", { type: "image/jpeg" });
    drop(bubble, {}, [file]);
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_dropped_image")).toBe(true));
    expect(calls.find((c) => c.cmd === "save_dropped_image")!.args.bytes).toEqual([0xff, 0xd8, 0xff]);
  });

  it("passes dropped HTML along with the text", async () => {
    const calls = backend();
    const bubble = await renderBubble();
    drop(bubble, { "text/plain": "Hello world", "text/html": "<p><b>Hello</b> world</p>" });
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_dropped")).toBe(true));
    expect(calls.find((c) => c.cmd === "save_dropped")!.args).toEqual({
      text: "Hello world",
      url: null,
      project: 2,
      html: "<p><b>Hello</b> world</p>",
    });
  });

  it("refuses a non-image file and saves nothing", async () => {
    const calls = backend();
    const bubble = await renderBubble();
    const file = new File(["%PDF"], "doc.pdf", { type: "application/pdf" });
    drop(bubble, {}, [file]);
    await waitFor(() => expect(bubble.getAttribute("title")).toBe("Only text and images for now"));
    expect(calls.some((c) => SAVE_CMDS.includes(c.cmd))).toBe(false);
  });

  it("refuses an image drag that carries no image data and saves nothing", async () => {
    const calls = backend();
    const bubble = await renderBubble();
    // What dragging a rendered image gives: alt text, the address and an <img>, but no file.
    drop(bubble, {
      "text/plain": "Image",
      "text/uri-list": "https://example.com/chart.png",
      "text/html": '<!--StartFragment--><img alt="Image" src="https://example.com/chart.png"><!--EndFragment-->',
    });
    await waitFor(() =>
      expect(bubble.getAttribute("title")).toBe("This image could not be read, so it wasn't saved."),
    );
    expect(calls.some((c) => SAVE_CMDS.includes(c.cmd))).toBe(false);
  });

  it("still saves dropped HTML that has text around an image", async () => {
    const calls = backend();
    const bubble = await renderBubble();
    const html = '<p>Revenue is up</p><img alt="chart" src="https://example.com/c.png">';
    drop(bubble, { "text/plain": "Revenue is up", "text/html": html });
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_dropped")).toBe(true));
    expect(calls.find((c) => c.cmd === "save_dropped")!.args.html).toBe(html);
  });

  it("still saves a dragged link as its address", async () => {
    const calls = backend();
    const bubble = await renderBubble();
    drop(bubble, {
      "text/uri-list": "https://example.com/page",
      "text/html": '<a href="https://example.com/page">Example page</a>',
    });
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_dropped")).toBe(true));
    expect(calls.find((c) => c.cmd === "save_dropped")!.args.url).toBe("https://example.com/page");
  });

  it("still says Nothing to save for an empty drop", async () => {
    backend();
    const bubble = await renderBubble();
    drop(bubble, {});
    await waitFor(() => expect(bubble.getAttribute("title")).toBe("Nothing to save"));
  });

  it("opens the save popup for a Shift+drop of an image", async () => {
    const calls = backend();
    const bubble = await renderBubble();
    const file = new File([new Uint8Array([1, 2, 3])], "pic.png", { type: "image/png" });
    drop(bubble, { "text/html": '<img src="x">' }, [file], true);
    await waitFor(() => expect(calls.some((c) => c.cmd === "open_capture_with_image")).toBe(true));
    expect(calls.find((c) => c.cmd === "open_capture_with_image")!.args).toEqual({
      bytes: [1, 2, 3],
      html: '<img src="x">',
      project: 2,
      hasOverride: false,
    });
    expect(calls.some((c) => c.cmd === "save_dropped_image")).toBe(false);
  });

  it("says Already saved for a duplicate image", async () => {
    backend({ save_dropped_image: () => ({ id: 4, duplicate: true }) });
    const bubble = await renderBubble();
    const file = new File([new Uint8Array([1])], "pic.png", { type: "image/png" });
    drop(bubble, {}, [file]);
    await waitFor(() => expect(bubble.getAttribute("title")).toBe("Already saved"));
  });

  it("shows the error text when saving an image fails", async () => {
    const msg = "This image is over the 10 MB limit, so it wasn't saved.";
    backend({
      save_dropped_image: () => {
        throw msg;
      },
    });
    const bubble = await renderBubble();
    const file = new File([new Uint8Array([1])], "pic.png", { type: "image/png" });
    drop(bubble, {}, [file]);
    await waitFor(() => expect(bubble.getAttribute("title")).toBe(msg));
    expect(bubble.className).toContain("error");
  });
});
