import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => undefined) }));

import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Markdown } from "./Markdown";

const invokeMock = vi.mocked(invoke);
const CACHED = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png";

beforeEach(() => {
  invokeMock.mockReset();
  vi.mocked(openUrl).mockClear();
});

describe("Markdown renderer (more)", () => {
  it("renders headings 1 to 6, emphasis, lists, quote, inline code, fenced code", () => {
    const content = [
      "# h1", "## h2", "### h3", "#### h4", "##### h5", "###### h6", "",
      "*em* **strong** ~~gone~~ `code`", "",
      "1. one", "2. two", "", "- a", "- b", "", "> quoted", "", "```js", "  x  =  1", "```",
    ].join("\n");
    const { container } = render(<Markdown item={{ id: 1, content }} />);
    for (let level = 1; level <= 6; level++) {
      expect(screen.getByRole("heading", { level: level as 1 }).textContent).toBe(`h${level}`);
    }
    expect(container.querySelector("em")?.textContent).toBe("em");
    expect(container.querySelector("strong")?.textContent).toBe("strong");
    expect(container.querySelector("del")?.textContent).toBe("gone");
    expect(container.querySelector("p code")?.textContent).toBe("code");
    expect(container.querySelector("ol li")).toBeTruthy();
    expect(container.querySelector("ul li")).toBeTruthy();
    expect(container.querySelector("blockquote")?.textContent).toContain("quoted");
    expect(container.querySelector("pre code")?.textContent).toBe("  x  =  1\n");
  });

  it("renders an image element for an inline data image", () => {
    render(<Markdown item={{ id: 1, content: "![pic](data:image/png;base64,AAAA)" }} />);
    expect(screen.getByRole("img").getAttribute("src")).toBe("data:image/png;base64,AAAA");
  });

  it("link click does not navigate", () => {
    render(<Markdown item={{ id: 1, content: "[site](https://example.com)" }} />);
    const notPrevented = fireEvent.click(screen.getByText("site"));
    expect(notPrevented).toBe(false);
    expect(openUrl).toHaveBeenCalledTimes(1);
  });

  it("raw HTML with handlers never executes or creates elements", () => {
    const w = window as unknown as { __x?: number };
    const content = "<script>window.__x=1</script>\n\n<img src=x onerror=\"window.__x=2\">\n\n<b onclick=\"1\">hi</b>";
    const { container } = render(<Markdown item={{ id: 1, content }} />);
    expect(w.__x).toBeUndefined();
    expect(container.querySelector("script, img, b")).toBeNull();
    expect(container.textContent).toContain("onerror");
  });

  it("loads a stored image once and serves repeats from the cache", async () => {
    invokeMock.mockResolvedValue([137, 80, 78, 71]);
    const content = `![a](recall-image:${CACHED})`;
    const first = render(<Markdown item={{ id: 10, content }} />);
    await first.findByRole("img");
    first.unmount();
    render(<Markdown item={{ id: 11, content: `${content}\n\n${content}` }} />);
    await waitFor(() => expect(screen.getAllByRole("img").length).toBe(2));
    expect(invokeMock.mock.calls.filter((c) => c[0] === "get_image").length).toBe(1);
  });

  it("Load button loads only its own item's images", async () => {
    invokeMock.mockResolvedValue("data:image/png;base64,AAAA");
    render(
      <>
        <Markdown item={{ id: 20, content: "![a](https://example.com/a.png)" }} />
        <Markdown item={{ id: 21, content: "![b](https://example.com/b.png)" }} />
      </>,
    );
    expect(invokeMock).not.toHaveBeenCalled();
    fireEvent.click(screen.getAllByText("Load remote images")[0]);
    await waitFor(() => expect(screen.getAllByRole("img").length).toBe(1));
    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("load_remote_image", { url: "https://example.com/a.png" });
    expect(screen.getAllByText("Remote image not loaded").length).toBe(1);
  });

  it("switching to another item resets the Load state", async () => {
    invokeMock.mockResolvedValue("data:image/png;base64,AAAA");
    const { rerender } = render(<Markdown item={{ id: 30, content: "![a](https://example.com/a.png)" }} />);
    fireEvent.click(screen.getByText("Load remote images"));
    await screen.findByRole("img");
    rerender(<Markdown item={{ id: 31, content: "![a](https://example.com/a.png)" }} />);
    expect(screen.getByText("Remote image not loaded")).toBeTruthy();
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("a rejected remote load keeps the placeholder", async () => {
    invokeMock.mockRejectedValue("bad");
    render(<Markdown item={{ id: 40, content: "![a](https://example.com/a.png)" }} />);
    fireEvent.click(screen.getByText("Load remote images"));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledTimes(1));
    expect(screen.getByText("Remote image not loaded")).toBeTruthy();
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("imported and captured items with the same text render identically", () => {
    const content = "# T\n\n- a\n- b\n\n[l](https://example.com)\n\n`c`";
    const a = render(<Markdown item={{ id: 50, content }} />);
    const htmlA = a.container.innerHTML;
    a.unmount();
    const b = render(<Markdown item={{ id: 51, content }} />);
    expect(b.container.innerHTML).toBe(htmlA);
  });

  it("raw mode shows stored text byte for byte", () => {
    const content = "<b>x</b>\r\n\t[l](u)  \n\n\n";
    const { container } = render(<Markdown item={{ id: 1, content }} mode="raw" />);
    expect(container.querySelector("pre")?.textContent).toBe(content);
  });

  it("renders 100,000 characters of mixed Markdown with a recorded time", () => {
    const block = "# Heading\n\nSome *text* with **bold** and `code` and [a link](https://example.com).\n\n- item one\n- item two\n\n> quote\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n";
    const content = block.repeat(Math.ceil(100_000 / block.length)).slice(0, 100_000);
    const start = performance.now();
    render(<Markdown item={{ id: 60, content }} />);
    const elapsed = performance.now() - start;
    // jsdom builds every DOM node in JS, so the 500 ms target is not measurable here
    // (about 2.5 s on the dev machine). Record the number and only guard against a blow-up.
    console.info(`100,000 char render: ${elapsed.toFixed(0)} ms`);
    expect(elapsed).toBeLessThan(15_000);
  }, 20_000);
});
