const START = "\u0002";
const END = "\u0003";
// Match markers that may sit in front of line-leading syntax.
const M = "[\u0002\u0003]*";

/** Keeps markers balanced: a stray end marker is dropped, a nested start is dropped,
 *  and an unclosed start is closed at the end. */
function balanceMarkers(text: string): string {
  let open = false;
  let out = "";
  for (const ch of text) {
    if (ch === START) {
      if (!open) out += ch;
      open = true;
    } else if (ch === END) {
      if (open) out += ch;
      open = false;
    } else out += ch;
  }
  return open ? out + END : out;
}

/**
 * Removes Markdown syntax from an FTS snippet for display. Link text stays, image
 * references disappear completely, and the \u0002 / \u0003 match markers and the
 * text between them are kept.
 */
export function stripMarkdownForSnippet(text: string): string {
  const lines = text.split(/\r?\n/);
  const out: string[] = [];
  for (let line of lines) {
    // Code fence lines (three backticks or tildes) are removed.
    if (new RegExp(`^${M}\\s*(\`{3,}|~{3,})`).test(line)) continue;
    // Heading, blockquote and list markers at the start of the line (repeatable).
    const lead = new RegExp(`^(${M})\\s*(?:(?:#{1,6}|>|[-*+]|\\d+[.)])(?:\\s+|$)${M}\\s*)+`);
    line = line.replace(lead, "$1");
    // Horizontal rules.
    if (new RegExp(`^${M}\\s*([-*_])(\\s*\\1){2,}\\s*${M}$`).test(line)) continue;
    // Table delimiter rows such as | --- | :---: |.
    if (/^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?\s*$/.test(line.split("\u0002").join("").split("\u0003").join(""))) continue;
    out.push(line);
  }
  let s = out.join("\n");
  // Images vanish completely, then links keep their text.
  s = s.replace(/!\[[^\]]*\]\([^)]*\)/g, " ");
  s = s.replace(/\[([^\]]*)\]\([^)]*\)/g, "$1");
  // Emphasis, strikethrough and code backticks.
  s = s.replace(/(\*\*|__|~~)/g, "");
  s = s.replace(/\*([^*\n]+)\*/g, "$1");
  s = s.replace(/(^|[^\w])_([^_\n]+)_(?=[^\w]|$)/g, "$1$2");
  s = s.replace(/`+/g, "");
  // Table cell separators (an escaped \| is a literal pipe and stays).
  s = s.replace(/(?<!\\)\|/g, " ");
  // Delimiter cells left over when a table arrives flattened onto one line.
  s = s.replace(/(^|\s):?-{3,}:?(?=\s|$)/g, "$1");
  // Backslash escapes keep only the escaped character: "1\." shows as "1.".
  s = s.replace(/\\([!-/:-@[-`{-~])/g, "$1");
  return balanceMarkers(s);
}

/** Renders an FTS snippet whose matches are wrapped in \u0002 … \u0003. */
export function Snippet({ text }: { text: string }) {
  const parts: React.ReactNode[] = [];
  let rest = stripMarkdownForSnippet(text).replace(/\s+/g, " ");
  let key = 0;
  while (rest.length) {
    const start = rest.indexOf("\u0002");
    if (start === -1) {
      parts.push(rest);
      break;
    }
    const end = rest.indexOf("\u0003", start);
    parts.push(rest.slice(0, start));
    const match = end === -1 ? rest.slice(start + 1) : rest.slice(start + 1, end);
    parts.push(<mark key={key++}>{match}</mark>);
    rest = end === -1 ? "" : rest.slice(end + 1);
  }
  return <>{parts}</>;
}
