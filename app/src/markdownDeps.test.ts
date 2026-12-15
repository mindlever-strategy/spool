import { describe, expect, it } from "vitest";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";

describe("markdown dependencies", () => {
  it("imports react-markdown and remark-gfm", () => {
    expect(typeof ReactMarkdown).toBe("function");
    expect(typeof remarkGfm).toBe("function");
  });
});
