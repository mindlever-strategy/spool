import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => undefined) }));

import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Markdown } from "./Markdown";

const invokeMock = vi.mocked(invoke);
const NAME = "0123456789abcdef0123456789abcdef.png";

beforeEach(() => {
  invokeMock.mockReset();
  vi.mocked(openUrl).mockClear();
});

describe("Markdown renderer", () => {
  it("renders GFM elements and keeps code whitespace", () => {
    const content = "# Title\n\n**b** and *i*\n\n- a\n- b\n\n| x | y |\n|---|---|\n| 1 | 2 |\n\n```\n  indented\n```";
    const { container } = render(<Markdown item={{ id: 1, content }} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Title");
    expect(screen.getByRole("table")).toBeTruthy();
    expect(container.querySelector("pre code")?.textContent).toBe("  indented\n");
  });

  it("keeps single line breaks visible", () => {
    const { container } = render(<Markdown item={{ id: 1, content: "one\ntwo" }} />);
    expect(container.querySelectorAll("p br").length).toBe(1);
  });

  it("opens a link only on click, through openUrl", async () => {
    render(<Markdown item={{ id: 1, content: "[site](https://example.com)" }} />);
    expect(openUrl).not.toHaveBeenCalled();
    await userEvent.click(screen.getByText("site"));
    expect(openUrl).toHaveBeenCalledTimes(1);
    expect(openUrl).toHaveBeenCalledWith("https://example.com");
  });

  it("shows raw HTML as text", () => {
    const { container } = render(<Markdown item={{ id: 1, content: "<script>alert(1)</script>\n\n<img src=x onerror=alert(1)>" }} />);
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("<script>");
  });

  it("shows a placeholder for remote images and loads them only on request", async () => {
    invokeMock.mockResolvedValue("data:image/png;base64,AAAA");
    const item = { id: 1, content: "![a](https://example.com/a.png)" };
    const { unmount } = render(<Markdown item={item} />);
    expect(screen.getByText("Remote image not loaded")).toBeTruthy();
    expect(invokeMock).not.toHaveBeenCalled();
    await userEvent.click(screen.getByText("Load remote images"));
    await waitFor(() => expect(screen.getByRole("img")).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith("load_remote_image", { url: "https://example.com/a.png" });
    unmount();
    render(<Markdown item={item} />);
    expect(screen.getByText("Remote image not loaded")).toBeTruthy();
  });

  it("shows 'Image file missing' and keeps the rest", async () => {
    invokeMock.mockRejectedValue("missing");
    render(<Markdown item={{ id: 2, content: `before\n\n![Image](recall-image:${NAME})\n\nafter` }} />);
    await waitFor(() => expect(screen.getByText("Image file missing")).toBeTruthy());
    expect(screen.getByText("before")).toBeTruthy();
    expect(screen.getByText("after")).toBeTruthy();
  });

  it("loads a stored image through get_image", async () => {
    invokeMock.mockResolvedValue([137, 80, 78, 71]);
    render(<Markdown item={{ id: 3, content: `![Image](recall-image:${NAME})` }} />);
    const img = await screen.findByRole("img");
    expect(img.getAttribute("src")).toMatch(/^data:image\/png;base64,/);
    expect(invokeMock).toHaveBeenCalledWith("get_image", { fileName: NAME });
  });

  it.each(["images/x.png", "file:///x.png"])("shows reference text for %s with no backend call", (src) => {
    render(<Markdown item={{ id: 4, content: `![alt](${src})` }} />);
    expect(screen.getByText(`![alt](${src})`)).toBeTruthy();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("raw mode shows stored text unchanged", () => {
    const content = "# x\n  **y**\n";
    const { container } = render(<Markdown item={{ id: 1, content }} mode="raw" />);
    expect(container.querySelector("pre")?.textContent).toBe(content);
  });
});
