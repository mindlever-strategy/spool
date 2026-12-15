import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, errorText, EventRow, WeekStats } from "../api";

export default function StatsPanel() {
  const [weeks, setWeeks] = useState<WeekStats[]>([]);
  const [misses, setMisses] = useState<EventRow[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const load = () =>
      api
        .stats()
        .then((s) => {
          setWeeks(s.weeks);
          setMisses(s.misses);
        })
        .catch((e) => setError(errorText(e)));
    load();
    const un = listen("items-changed", load);
    return () => {
      un.then((f) => f());
    };
  }, []);

  const oldestFirst = [...weeks].reverse();
  const week1 = oldestFirst[0];
  const week3 = oldestFirst[2];
  const latest = weeks[0];

  return (
    <section className="panel">
      <h1>Trial stats</h1>
      <p className="muted">
        The trial question is whether you keep saving things and keep coming back to find them. Check at the end of
        week 3: are captures still at least half of week 1, and are you at 3 or more useful retrievals a week?
      </p>
      {error && <div className="hint error">{error}</div>}

      <div className="checks">
        <Check
          label="Capture habit holds"
          detail={
            week1 && week3
              ? `Week 3: ${week3.captures} captures vs ${week1.captures} in week 1`
              : `Needs 3 weeks of data (${oldestFirst.length} so far)`
          }
          state={week1 && week3 ? (week3.captures * 2 >= week1.captures ? "pass" : "fail") : "pending"}
        />
        <Check
          label="3+ useful retrievals this week"
          detail={latest ? `${latest.retrievals + latest.context_packs} this week` : "No activity yet"}
          state={latest ? (latest.retrievals + latest.context_packs >= 3 ? "pass" : "pending") : "pending"}
        />
      </div>

      <table className="stats">
        <thead>
          <tr>
            <th>Week of</th>
            <th>Captures</th>
            <th>Searches</th>
            <th title="Copied, opened or followed a saved item">Useful retrievals</th>
            <th>Context packs</th>
            <th>Not found</th>
            <th title="Looked up or saved by AI apps such as Claude Desktop and Claude Code. Already counted in the columns before.">
              Through AI apps
            </th>
          </tr>
        </thead>
        <tbody>
          {weeks.map((w) => (
            <tr key={w.week_start}>
              <td>{new Date(w.week_start + "T00:00:00").toLocaleDateString(undefined, { day: "numeric", month: "short" })}</td>
              <td>{w.captures}</td>
              <td>{w.searches}</td>
              <td>{w.retrievals}</td>
              <td>{w.context_packs}</td>
              <td>{w.misses}</td>
              <td>{w.ai_reads + w.ai_saves === 0 ? "–" : `${w.ai_reads} read, ${w.ai_saves} saved`}</td>
            </tr>
          ))}
          {weeks.length === 0 && (
            <tr>
              <td colSpan={7} className="muted">
                No activity yet.
              </td>
            </tr>
          )}
        </tbody>
      </table>

      <h2>Things you couldn't find</h2>
      <p className="muted small">
        Logged with <kbd>Ctrl</kbd>+<kbd>M</kbd> in the search popup. Each one is a test case: would the chat-history
        import have had it?
      </p>
      <ul className="miss-list">
        {misses.map((m, i) => (
          <li key={i}>
            <span>{m.detail}</span>
            <span className="muted small">{new Date(m.ts).toLocaleString()}</span>
          </li>
        ))}
        {misses.length === 0 && <li className="muted">None yet.</li>}
      </ul>
    </section>
  );
}

function Check({ label, detail, state }: { label: string; detail: string; state: "pass" | "fail" | "pending" }) {
  return (
    <div className={"check " + state}>
      <span className="check-mark">{state === "pass" ? "✓" : state === "fail" ? "✕" : "…"}</span>
      <div>
        <div>{label}</div>
        <div className="muted small">{detail}</div>
      </div>
    </div>
  );
}
