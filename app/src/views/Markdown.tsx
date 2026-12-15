import { useEffect, useMemo, useState } from "react";
import type { ComponentProps } from "react";
import ReactMarkdown, { defaultUrlTransform } from "react-markdown";
import type { Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api } from "../api";
import type { Item } from "../api";

export type MarkdownMode = "rendered" | "raw";

const LOCAL_IMAGE = /^recall-image:([0-9a-f]{32}\.png)$/;
const REMOTE_IMAGE = /^https?:\/\//i;
const INLINE_DATA_IMAGE = /^data:image\/(png|jpeg|gif|webp|bmp);base64,[A-Za-z0-9+/=]+$/i;

// Image bytes by stored file name, loaded once and kept as data: URLs.
const imageCache = new Map<string, Promise<string>>();

function bytesToDataUrl(bytes: number[]): string {
  const data = Uint8Array.from(bytes);
  let binary = "";
  for (let i = 0; i < data.length; i += 0x8000) {
    binary += String.fromCharCode(...data.subarray(i, i + 0x8000));
  }
  return `data:image/png;base64,${btoa(binary)}`;
}

function loadLocalImage(name: string): Promise<string> {
  let p = imageCache.get(name);
  if (!p) {
    p = api.getImage(name).then(bytesToDataUrl);
    imageCache.set(name, p);
    // A failed load is not cached, so a later view can try again.
    p.catch(() => imageCache.delete(name));
  }
  return p;
}

/** Keeps the library's default URL safety, but leaves image sources alone so the
 *  renderer can show the original reference. Image sources are never fetched
 *  except through the checked paths below. */
function urlTransform(url: string, key: string): string {
  if (key === "src") return url;
  return defaultUrlTransform(url);
}

interface MdNode {
  type: string;
  value?: string;
  children?: MdNode[];
}

/** Turns each single line break inside text into a visible line break. */
function remarkKeepLineBreaks() {
  const walk = (node: MdNode) => {
    if (!node.children || node.type === "code" || node.type === "inlineCode") return;
    const out: MdNode[] = [];
    for (const child of node.children) {
      if (child.type === "text" && child.value && child.value.includes("\n")) {
        child.value.split("\n").forEach((part, i) => {
          if (i > 0) out.push({ type: "break" });
          if (part) out.push({ type: "text", value: part });
        });
      } else {
        walk(child);
        out.push(child);
      }
    }
    node.children = out;
  };
  return (tree: MdNode) => walk(tree);
}

function reference(alt: string, src: string): string {
  return `![${alt}](${src})`;
}

function LocalImage({ name, alt, original }: { name: string; alt: string; original: string }) {
  const [result, setResult] = useState<{ name: string; url?: string; failed?: boolean } | null>(null);
  useEffect(() => {
    let live = true;
    loadLocalImage(name).then(
      (url) => live && setResult({ name, url }),
      () => live && setResult({ name, failed: true }),
    );
    return () => {
      live = false;
    };
  }, [name]);
  if (!result || result.name !== name) return <span className="md-img-pending" aria-label={original} />;
  if (result.failed || !result.url) return <span className="md-img-missing">Image file missing</span>;
  return <img className="md-img" src={result.url} alt={alt} />;
}

function RemoteImage(props: {
  src: string;
  alt: string;
  enabled: boolean;
  onEnable: () => void;
}) {
  const { src, alt, enabled, onEnable } = props;
  const [result, setResult] = useState<{ src: string; url?: string } | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    api.loadRemoteImage(src).then(
      (url) => live && setResult({ src, url: INLINE_DATA_IMAGE.test(url) ? url : undefined }),
      () => live && setResult({ src }),
    );
    return () => {
      live = false;
    };
  }, [enabled, src]);
  if (enabled && result && result.src === src && result.url) {
    return <img className="md-img" src={result.url} alt={alt} />;
  }
  return (
    <span className="md-img-remote">
      <span className="md-link-text">Remote image not loaded</span>
      {!enabled && (
        <button type="button" className="md-load-remote" onClick={onEnable}>
          Load remote images
        </button>
      )}
    </span>
  );
}

function MarkdownBody({ content }: { content: string }) {
  const [remoteOn, setRemoteOn] = useState(false);
  const components = useMemo<Components>(
    () => ({
      a({ href, children }: ComponentProps<"a">) {
        return (
          <a
            href={href}
            onClick={(e) => {
              e.preventDefault();
              if (href) void openUrl(href).catch(() => undefined);
            }}
          >
            {children}
          </a>
        );
      },
      img({ src, alt }: ComponentProps<"img">) {
        const source = typeof src === "string" ? src : "";
        const altText = alt ?? "";
        const original = reference(altText, source);
        const local = LOCAL_IMAGE.exec(source);
        if (local) return <LocalImage name={local[1]} alt={altText} original={original} />;
        if (REMOTE_IMAGE.test(source)) {
          return <RemoteImage src={source} alt={altText} enabled={remoteOn} onEnable={() => setRemoteOn(true)} />;
        }
        if (INLINE_DATA_IMAGE.test(source)) return <img className="md-img" src={source} alt={altText} />;
        return <span className="md-img-ref">{original}</span>;
      },
    }),
    [remoteOn],
  );
  return (
    <ReactMarkdown
      remarkPlugins={[remarkGfm, remarkKeepLineBreaks]}
      urlTransform={urlTransform}
      components={components}
    >
      {content}
    </ReactMarkdown>
  );
}

/** Shows an item's stored Markdown. Every item goes through the same path. */
export function Markdown({ item, mode = "rendered" }: { item: Pick<Item, "id" | "content">; mode?: MarkdownMode }) {
  if (mode === "raw") return <pre className="md-raw">{item.content}</pre>;
  return (
    <div className="md">
      {/* Keyed by item so the per-item "Load remote images" state resets. */}
      <MarkdownBody key={item.id} content={item.content} />
    </div>
  );
}

export default Markdown;
