import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, displayTitle, errorText, logFailure, originLabel, SearchHit, shortDate } from "../api";
import { Snippet } from "./Snippet";
import { ProjectDot, useProjects } from "../projects";

/** Small picture of an item's first image, 48 by 48 px at most. Shows the
 *  approved "Image" box when the file cannot be loaded. */
function Thumb({ fileName }: { fileName: string }) {
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let cancelled = false;
    setSrc(null);
    setFailed(false);
    api
      .getImage(fileName)
      .then((bytes) => {
        if (cancelled) return;
        const data = Uint8Array.from(bytes);
        let binary = "";
        for (let i = 0; i < data.length; i += 0x8000) binary += String.fromCharCode(...data.subarray(i, i + 0x8000));
        setSrc(`data:image/png;base64,${btoa(binary)}`);
      })
      .catch(() => !cancelled && setFailed(true));
    return () => {
      cancelled = true;
    };
  }, [fileName]);
  if (failed) return <span className="result-thumb result-thumb-missing">Image</span>;
  if (!src) return <span className="result-thumb" aria-hidden="true" />;
  return <img className="result-thumb" src={src} alt="" width={48} height={48} onError={() => setFailed(true)} />;
}

export default function SearchView() {
  const [query, setQuery] = useState("");
  const [includeImported, setIncludeImported] = useState(true);
  // "" = everything, "0" = Inbox, otherwise a project id.
  const [scope, setScope] = useState("");
  const projects = useProjects();
  const [wordHits, setHits] = useState<SearchHit[]>([]);
  // Notes found by meaning rather than by words, for questions of three or more words.
  const [meaningHits, setMeaningHits] = useState<SearchHit[]>([]);
  const [active, setActive] = useState(0);
  const [picked, setPicked] = useState<number[]>([]);
  const [flash, setFlash] = useState<string | null>(null);
  // Bumped each time the popup opens, so results reflect items saved since last time.
  const [openCount, setOpenCount] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  // One "search" event per popup session that had a query, so stats count searches, not keystrokes.
  const loggedRef = useRef(false);
  const queryRef = useRef("");
  queryRef.current = query;

  const hits = useMemo(() => {
    const seen = new Set(wordHits.map((h) => h.item.id));
    return [...wordHits, ...meaningHits.filter((h) => !seen.has(h.item.id))];
  }, [wordHits, meaningHits]);
  /** Index of the first result that was found by meaning (equals hits.length when there is none). */
  const firstMeaning = wordHits.length;

  const logSearchOnce = useCallback(() => {
    if (!loggedRef.current && queryRef.current.trim()) {
      loggedRef.current = true;
      api.logEvent("search", "").catch(logFailure("search: log search"));
    }
  }, []);

  const hide = useCallback(() => {
    logSearchOnce();
    getCurrentWindow().hide();
  }, [logSearchOnce]);

  const open = useCallback(() => {
    loggedRef.current = false;
    setOpenCount((n) => n + 1);
    setScope("");
    setPicked([]);
    setFlash(null);
    setActive(0);
    // Selecting on a delayed timer can replace the first characters typed after opening.
    inputRef.current?.focus();
    inputRef.current?.select();
  }, []);

  useEffect(() => {
    open();
    const un1 = listen("search-open", open);
    const un2 = getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (!focused) hide();
    });
    return () => {
      un1.then((f) => f());
      un2.then((f) => f());
    };
  }, [open, hide]);

  useEffect(() => {
    let cancelled = false;
    const t = setTimeout(() => {
      api
        .search(query, includeImported, 40, scope === "" ? null : Number(scope))
        .then((r) => {
          if (!cancelled) {
            setHits(r);
            setActive(0);
          }
        })
        .catch((e) => !cancelled && setFlash(errorText(e)));
    }, 110);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [query, includeImported, scope, openCount]);

  // A question of three or more words is also searched by meaning, a little later than the words.
  useEffect(() => {
    let cancelled = false;
    if (query.trim().split(/\s+/).length < 3) {
      setMeaningHits([]);
      return;
    }
    const t = setTimeout(() => {
      api
        .searchMeaning(query.trim(), 10, scope === "" ? null : Number(scope))
        .then((r) => !cancelled && setMeaningHits(r))
        .catch(() => !cancelled && setMeaningHits([]));
    }, 300);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [query, scope, openCount]);

  useEffect(() => {
    listRef.current?.querySelector(`[data-idx="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);

  const copyActive = useCallback(async () => {
    const hit = hits[active];
    if (!hit) return;
    logSearchOnce();
    try {
      await api.useItem(hit.item.id, "copy");
      setFlash("Copied. Paste it anywhere.");
      setTimeout(hide, 500);
    } catch {
      setFlash("Couldn't copy. Nothing was changed.");
    }
  }, [hits, active, hide, logSearchOnce]);

  const openActive = useCallback(async () => {
    const hit = hits[active];
    if (!hit) return;
    logSearchOnce();
    await api.useItem(hit.item.id, "open").catch(logFailure("search: log retrieval"));
    await api.openInLibrary(hit.item.id);
    hide();
  }, [hits, active, hide, logSearchOnce]);

  const togglePick = useCallback(() => {
    const hit = hits[active];
    if (!hit) return;
    setPicked((p) => (p.includes(hit.item.id) ? p.filter((x) => x !== hit.item.id) : [...p, hit.item.id]));
  }, [hits, active]);

  const copyPack = useCallback(async () => {
    const ids = picked.length ? picked : hits[active] ? [hits[active].item.id] : [];
    if (!ids.length) return;
    logSearchOnce();
    try {
      await api.contextPack(ids);
      setFlash(`Context pack with ${ids.length} item${ids.length > 1 ? "s" : ""} copied. Paste it into any AI chat.`);
      setTimeout(hide, 900);
    } catch (e) {
      setFlash(errorText(e));
    }
  }, [picked, hits, active, hide, logSearchOnce]);

  const markMiss = useCallback(async () => {
    const q = query.trim();
    await api.logEvent("miss", q || "(no query)").catch(logFailure("search: log miss"));
    loggedRef.current = true;
    if (q) await api.logEvent("search", "").catch(logFailure("search: log search"));
    setFlash("Noted as not found. It shows up in your trial stats.");
    setTimeout(hide, 800);
  }, [query, hide]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActive((a) => Math.min(a + 1, hits.length - 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActive((a) => Math.max(a - 1, 0));
    } else if (e.key === "Enter" && e.ctrlKey) {
      e.preventDefault();
      openActive();
    } else if (e.key === "Enter") {
      e.preventDefault();
      copyActive();
    } else if (e.key === "Tab") {
      e.preventDefault();
      togglePick();
    } else if (e.key.toLowerCase() === "p" && e.ctrlKey) {
      e.preventDefault();
      copyPack();
    } else if (e.key.toLowerCase() === "i" && e.ctrlKey) {
      e.preventDefault();
      setIncludeImported((v) => !v);
    } else if (e.key.toLowerCase() === "m" && e.ctrlKey) {
      e.preventDefault();
      markMiss();
    } else if (e.key === "Escape") {
      e.preventDefault();
      hide();
    }
  };

  return (
    <div className="popup" onKeyDown={onKeyDown}>
      <div className="search-bar" data-tauri-drag-region>
        <input
          ref={inputRef}
          className="search-input"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search what you've saved…"
          spellCheck={false}
          autoFocus
        />
        <label className="toggle small" title="Ctrl+I">
          <input type="checkbox" checked={includeImported} onChange={(e) => setIncludeImported(e.target.checked)} />
          Chat history
        </label>
      </div>

      {projects.length > 0 && (
        <div className="scope-chips" role="radiogroup" aria-label="Search in">
          {[
            { value: "", label: "All", color: undefined as string | undefined },
            { value: "0", label: "Inbox", color: undefined },
            ...projects.map((p) => ({ value: String(p.id), label: p.name, color: p.color })),
          ].map((o) => (
            <button
              key={o.value}
              role="radio"
              aria-checked={scope === o.value}
              className={"chip" + (scope === o.value ? " on" : "")}
              onMouseDown={(e) => e.preventDefault()} // keep focus in the search box
              onClick={() => setScope(o.value)}
            >
              {o.value !== "" && <ProjectDot color={o.color} />}
              {o.label}
            </button>
          ))}
        </div>
      )}

      <ul className="results" ref={listRef}>
        {hits.map((h, i) => (
          <Fragment key={h.item.id}>
            {i === firstMeaning && (
              <li className="results-divider" aria-hidden="true">
                Similar in meaning
              </li>
            )}
            <li
              data-idx={i}
              className={"result" + (i === active ? " active" : "") + (picked.includes(h.item.id) ? " picked" : "")}
              onMouseEnter={() => setActive(i)}
              onClick={() => setActive(i)}
              onDoubleClick={copyActive}
            >
              <div className="result-head">
                {picked.includes(h.item.id) && <span className="pick-dot" aria-label="In context pack" />}
                <span className="result-title">{displayTitle(h.item)}</span>
                {h.item.project_id !== null && (
                  <span className="project-tag">
                    <ProjectDot color={projects.find((p) => p.id === h.item.project_id)?.color} />
                    {projects.find((p) => p.id === h.item.project_id)?.name}
                  </span>
                )}
                <span className="muted small nowrap">
                  {originLabel(h.item)} · {shortDate(h.item.created_at)}
                </span>
              </div>
              <div className={h.item.images?.length ? "result-body with-thumb" : "result-body"}>
                {h.item.images?.length > 0 && <Thumb fileName={h.item.images[0].file_name} />}
                <div className="result-snippet">
                  <Snippet text={h.snippet} />
                </div>
              </div>
            </li>
          </Fragment>
        ))}
        {hits.length === 0 && (
          <li className="empty">
            {query.trim() ? (
              <>
                Nothing matches “{query.trim()}”.{" "}
                <button className="link" onClick={markMiss}>
                  Mark as not found
                </button>
              </>
            ) : (
              scope === ""
                ? "Nothing saved yet. Drag text onto the bubble to save it."
                : "Nothing saved here yet."
            )}
          </li>
        )}
      </ul>

      <footer className="popup-foot">
        <span className="status">{flash}</span>
        <span className="keys">
          <kbd>Enter</kbd> copy · <kbd>Ctrl</kbd>+<kbd>Enter</kbd> open in library
          {picked.length > 0 && (
            <>
              {" "}
              · <kbd>Ctrl</kbd>+<kbd>P</kbd> copy {picked.length} picked
            </>
          )}
        </span>
      </footer>
    </div>
  );
}
