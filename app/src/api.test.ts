import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import {
  aiFields,
  displayTitle,
  errorText,
  isImageOnly,
  Item,
  logFailure,
  originLabel,
  plainPreview,
  projectName,
  shortDate,
} from "./api";

function item(over: Partial<Item> = {}): Item {
  return {
    id: 1,
    content: "body text",
    note: "",
    kind: "Auto",
    title: "",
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
    created_at: "2026-12-09T10:00:00+00:00",
    updated_at: "2026-12-09T10:00:00+00:00",
    project_id: null,
    images: [],
    ...over,
  };
}

describe("displayTitle", () => {
  it("prefers the title", () => {
    expect(displayTitle(item({ title: "My title" }))).toBe("My title");
  });
  it("falls back to the first line of the content", () => {
    expect(displayTitle(item({ content: "\n  first line\nsecond" }))).toBe("first line");
  });
  it("cuts long first lines at 80 characters", () => {
    const t = displayTitle(item({ content: "x".repeat(200) }));
    expect(t).toBe("x".repeat(80) + "…");
  });
  it("says Untitled for empty content", () => {
    expect(displayTitle(item({ content: "   " }))).toBe("Untitled");
  });
  it("drops Markdown syntax from the fallback title", () => {
    expect(displayTitle(item({ content: "## Deploy **checklist**\n\nbody" }))).toBe("Deploy checklist");
    expect(displayTitle(item({ content: "```bash\nnpm test\n```" }))).toBe("npm test");
  });
  it("never shows an image reference or file name as the title", () => {
    const t = displayTitle(item({ content: "![Image](recall-image:0123456789abcdef0123456789abcdef.png)\nchart" }));
    expect(t).toBe("chart");
  });
});

describe("plainPreview", () => {
  it("removes Markdown syntax and image references", () => {
    const md = "## Plan\n\nRun **in order**:\n\n1. Build\n   - check\n\n![Image](recall-image:0123456789abcdef0123456789abcdef.png)\n\n`cargo test`";
    expect(plainPreview(md, 200)).toBe("Plan Run in order: Build check cargo test");
  });
  it("drops an image reference cut off at the read limit", () => {
    const md = "a".repeat(15) + " ![Image](recall-image:0123456789abcdef0123456789abcdef.png)";
    const p = plainPreview(md, 2);
    expect(p).not.toContain("recall-image");
    expect(p).not.toContain("0123");
  });
  it("cuts at the limit", () => {
    expect(plainPreview("word ".repeat(100), 20)).toBe("word word word word…");
  });
});

describe("errorText", () => {
  it("handles strings, errors and other values", () => {
    expect(errorText("plain")).toBe("plain");
    expect(errorText(new Error("boom"))).toBe("boom");
    expect(errorText({ a: 1 })).toBe('{"a":1}');
  });
});

describe("projectName", () => {
  const projects = [{ id: 3, name: "SampleCo", color: "#fff", count: 0, created_at: "" }];
  it("finds a project and names the Inbox for null or unknown ids", () => {
    expect(projectName(projects, 3)).toBe("SampleCo");
    expect(projectName(projects, null)).toBe("Inbox");
    expect(projectName(projects, 99)).toBe("Inbox");
  });
});

describe("shortDate", () => {
  it("returns the first ten characters of something that is not a date", () => {
    expect(shortDate("not-a-date-at-all")).toBe("not-a-date");
  });
  it("formats a real date without throwing", () => {
    expect(shortDate("2026-12-09T10:00:00+00:00")).toMatch(/\d/);
  });
});

describe("originLabel and aiFields", () => {
  it("labels captures by source and imports by history", () => {
    expect(originLabel(item({ source_app: "Notepad" }))).toBe("Notepad");
    expect(originLabel(item())).toBe("Captured");
    expect(originLabel(item({ origin: "chatgpt", source_app: "ChatGPT" }))).toBe("ChatGPT history");
  });
  it("splits the AI field list", () => {
    expect([...aiFields(item({ ai_fields: "title,tags" }))]).toEqual(["title", "tags"]);
    expect(aiFields(item()).size).toBe(0);
  });
});

describe("logFailure", () => {
  it("writes the failure to the debug log instead of dropping it", async () => {
    const invokeMock = vi.mocked(invoke);
    invokeMock.mockResolvedValue(undefined);
    logFailure("thing")(new Error("it broke"));
    await Promise.resolve();
    expect(invokeMock).toHaveBeenCalledWith("log_debug", { msg: "thing: it broke" });
  });
});

describe("isImageOnly", () => {
  it("is true only when no text remains after removing image references", () => {
    expect(isImageOnly(item({ content: "![Image](recall-image:aa.png)" }))).toBe(true);
    expect(isImageOnly(item({ content: "![a](x)\n\n![b](y)" }))).toBe(true);
    expect(isImageOnly(item({ content: "hello ![a](x)" }))).toBe(false);
    expect(isImageOnly(item({ content: "" }))).toBe(true);
  });
});
