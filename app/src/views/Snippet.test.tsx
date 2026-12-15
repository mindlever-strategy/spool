import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Snippet, stripMarkdownForSnippet as strip } from "./Snippet";

const s = "\u0002";
const e = "\u0003";

describe("stripMarkdownForSnippet", () => {
  const cases: [string, string][] = [
    [`## Q3 ${s}budget${e} plan`, `Q3 ${s}budget${e} plan`],
    [`The **${s}budget${e}** is due`, `The ${s}budget${e} is due`],
    [`- review the ${s}budget${e}`, `review the ${s}budget${e}`],
    [`see [${s}budget${e} sheet](https://example.com/b)`, `see ${s}budget${e} sheet`],
    [`open \`${s}budget${e}.csv\``, `open ${s}budget${e}.csv`],
    [`> the ${s}budget${e} is final`, `the ${s}budget${e} is final`],
    [`${s}## budget${e}`, `${s}budget${e}`],
  ];
  it.each(cases)("strips %j", (input, expected) => {
    expect(strip(input)).toBe(expected);
  });

  it("removes an image reference completely", () => {
    const out = strip(`![Image](recall-image:0123456789abcdef0123456789abcdef.png) ${s}budget${e} chart`);
    expect(out.trim()).toBe(`${s}budget${e} chart`);
    expect(out).not.toMatch(/recall-image|0123/);
  });

  it("drops table pipes and delimiter rows", () => {
    const out = strip("| Step | Owner |\n| --- | :---: |\n| Build | CI |").replace(/\s+/g, " ").trim();
    expect(out).toBe("Step Owner Build CI");
  });

  it("drops delimiter cells from a table flattened onto one line", () => {
    expect(strip("| Step | Owner | | --- | --- | | Build | CI |").replace(/\s+/g, " ").trim()).toBe("Step Owner Build CI");
  });

  it("keeps an escaped pipe and unescapes backslash escapes", () => {
    expect(strip("1\\. First item").trim()).toBe("1. First item");
    expect(strip("a \\| b").trim()).toBe("a | b");
  });

  it("removes code fences", () => {
    expect(strip("```ts\nlet x = 1\n```").trim()).toBe("let x = 1");
  });
});

describe("Snippet", () => {
  it("highlights each match", () => {
    const { container } = render(<Snippet text={`**${s}a${e}** and ${s}b${e}`} />);
    expect(container.querySelectorAll("mark")).toHaveLength(2);
    expect(container.textContent).toBe("a and b");
  });
});
