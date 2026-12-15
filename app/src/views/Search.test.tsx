import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("@tauri-apps/api/window", () => {
  const win = { hide: vi.fn(), onFocusChanged: vi.fn(async () => () => undefined) };
  return { getCurrentWindow: () => win };
});

import { invoke } from "@tauri-apps/api/core";
import type { Item, SearchHit } from "../api";
import SearchView from "./Search";

const invokeMock = vi.mocked(invoke);

function item(id: number, over: Partial<Item> = {}): Item {
  return {
    id,
    content: `content ${id}`,
    note: "",
    kind: "Auto",
    title: `Item ${id}`,
    summary: "",
    tags: "",
    source_app: "",
    source_title: "",
    source_url: "",
    origin: "capture",
    prompt: "",
    favorite: false,
    ai_status: "none",
    ai_error: "",
    ai_fields: "",
    created_at: "2026-01-02T10:00:00Z",
    updated_at: "2026-01-02T10:00:00Z",
    project_id: null,
    images: [],
    ...over,
  };
}

const imageHit: SearchHit = {
  item: item(1, {
    title: "Budget chart",
    content: "![Image](recall-image:0123456789abcdef0123456789abcdef.png)",
    images: [{ id: 1, file_name: "0123456789abcdef0123456789abcdef.png", width: 400, height: 300, position: 0 }],
  }),
  snippet: "budget chart",
};
const textHit: SearchHit = { item: item(2, { title: "Plain note" }), snippet: "plain note" };

type Calls = { cmd: string; args: unknown }[];

function backend(hits: SearchHit[], handlers: Record<string, () => unknown> = {}): Calls {
  const calls: Calls = [];
  invokeMock.mockImplementation(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    if (handlers[cmd]) return handlers[cmd]();
    switch (cmd) {
      case "search":
        return hits;
      case "list_projects":
        return [];
      case "get_image":
        return [137, 80, 78, 71];
      case "use_item":
      case "log_event":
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

describe("search popup", () => {
  it("shows a thumbnail of at most 48 by 48 px for an image hit and none for a text hit", async () => {
    backend([imageHit, textHit]);
    const { container } = render(<SearchView />);
    await screen.findByText("Plain note");
    const thumb = await waitFor(() => {
      const img = container.querySelector("img.result-thumb") as HTMLImageElement | null;
      expect(img).not.toBeNull();
      return img!;
    });
    expect(thumb.getAttribute("src")).toMatch(/^data:image\/png;base64,/);
    expect(thumb.width).toBeGreaterThan(0);
    expect(thumb.width).toBeLessThanOrEqual(48);
    expect(thumb.height).toBeLessThanOrEqual(48);
    expect(container.querySelectorAll(".result-thumb")).toHaveLength(1);
  });

  it("shows the Image placeholder when the thumbnail cannot load and keeps the row", async () => {
    backend([imageHit], {
      get_image: () => {
        throw "missing";
      },
    });
    const { container } = render(<SearchView />);
    expect(await screen.findByText("Image")).toHaveClass("result-thumb-missing");
    expect(screen.getByText("Budget chart")).toBeInTheDocument();
    expect(container.querySelectorAll("li.result")).toHaveLength(1);
  });

  it("copies the active item on Enter", async () => {
    const calls = backend([textHit]);
    render(<SearchView />);
    await screen.findByText("Plain note");
    await userEvent.type(screen.getByPlaceholderText("Search what you've saved…"), "{Enter}");
    await waitFor(() => expect(calls.find((c) => c.cmd === "use_item")?.args).toEqual({ id: 2, how: "copy" }));
    expect(await screen.findByText("Copied. Paste it anywhere.")).toBeInTheDocument();
  });

  it("shows the copy error and leaves the results as they are", async () => {
    backend([imageHit, textHit], {
      use_item: () => {
        throw "clipboard busy";
      },
    });
    const { container } = render(<SearchView />);
    await screen.findByText("Plain note");
    await userEvent.type(screen.getByPlaceholderText("Search what you've saved…"), "{Enter}");
    expect(await screen.findByText("Couldn't copy. Nothing was changed.")).toBeInTheDocument();
    expect(container.querySelectorAll("li.result")).toHaveLength(2);
  });

  it("shows the empty-results line and no rows when nothing matches", async () => {
    backend([]);
    const { container } = render(<SearchView />);
    expect(await screen.findByText("Nothing saved yet. Drag text onto the bubble to save it.")).toBeInTheDocument();
    await userEvent.type(screen.getByPlaceholderText("Search what you've saved…"), "zebra");
    expect(await screen.findByText(/Nothing matches “zebra”\./)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Mark as not found" })).toBeInTheDocument();
    expect(container.querySelectorAll("li.result")).toHaveLength(0);
  });

  describe("by meaning", () => {
    const pricing: SearchHit = { item: item(7, { title: "Pricing note" }), snippet: "399 a month for Pro" };
    const box = () => screen.getByPlaceholderText("Search what you've saved…");

    it("adds notes found by meaning under a divider for a question of three or more words", async () => {
      const calls = backend([textHit], { search_meaning: () => [pricing] });
      const { container } = render(<SearchView />);
      await screen.findByText("Plain note");
      await userEvent.type(box(), "how am I charging customers");
      expect(await screen.findByText("Pricing note")).toBeInTheDocument();
      expect(screen.getByText("Similar in meaning")).toBeInTheDocument();
      const call = calls.filter((c) => c.cmd === "search_meaning").pop();
      expect(call?.args).toEqual({ query: "how am I charging customers", limit: 10, project: null });
      // Rows keep their order: words first, meaning after.
      const titles = [...container.querySelectorAll(".result-title")].map((e) => e.textContent);
      expect(titles[titles.length - 1]).toBe("Pricing note");
    });

    it("does not ask for one or two words, and shows no divider then", async () => {
      const calls = backend([textHit], { search_meaning: () => [pricing] });
      render(<SearchView />);
      await screen.findByText("Plain note");
      await userEvent.type(box(), "pricing plan");
      await screen.findByText("Plain note");
      await new Promise((r) => setTimeout(r, 450));
      expect(calls.some((c) => c.cmd === "search_meaning")).toBe(false);
      expect(screen.queryByText("Similar in meaning")).not.toBeInTheDocument();
    });

    it("does not repeat a note the words already found", async () => {
      backend([textHit], { search_meaning: () => [textHit, pricing] });
      const { container } = render(<SearchView />);
      await screen.findByText("Plain note");
      await userEvent.type(box(), "what is the plain note");
      await screen.findByText("Pricing note");
      expect([...container.querySelectorAll(".result-title")].map((e) => e.textContent)).toEqual(["Plain note", "Pricing note"]);
    });

    it("keeps the word results when searching by meaning fails or finds nothing", async () => {
      backend([textHit], {
        search_meaning: () => {
          throw "model not ready";
        },
      });
      render(<SearchView />);
      await screen.findByText("Plain note");
      await userEvent.type(box(), "what is the plain note");
      await new Promise((r) => setTimeout(r, 450));
      expect(screen.getByText("Plain note")).toBeInTheDocument();
      expect(screen.queryByText("Similar in meaning")).not.toBeInTheDocument();
    });
  });
});
