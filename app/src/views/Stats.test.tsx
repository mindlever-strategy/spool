import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));

import { invoke } from "@tauri-apps/api/core";
import type { WeekStats } from "../api";
import StatsPanel from "./Stats";

const invokeMock = vi.mocked(invoke);

const week = (over: Partial<WeekStats>): WeekStats => ({
  week_start: "2026-12-07",
  captures: 4,
  searches: 5,
  retrievals: 3,
  context_packs: 0,
  misses: 1,
  ai_reads: 0,
  ai_saves: 0,
  ...over,
});

function backend(weeks: WeekStats[]) {
  invokeMock.mockImplementation(async (cmd: string) => {
    if (cmd === "stats") return { weeks, misses: [] };
    throw `unexpected command ${cmd}`;
  });
}

beforeEach(() => {
  invokeMock.mockReset();
});

describe("Trial stats", () => {
  it("shows what AI apps read and saved in a week", async () => {
    backend([week({ ai_reads: 6, ai_saves: 2 })]);
    render(<StatsPanel />);
    expect(await screen.findByText("6 read, 2 saved")).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: "Through AI apps" })).toBeInTheDocument();
  });

  it("shows a dash for a week without AI app use, and keeps the other numbers", async () => {
    backend([week({})]);
    render(<StatsPanel />);
    expect(await screen.findByText("–")).toBeInTheDocument();
    expect(screen.getByText("3")).toBeInTheDocument();
  });

  it("spans the whole table in the empty row", async () => {
    backend([]);
    const { container } = render(<StatsPanel />);
    await screen.findByText("No activity yet.");
    expect(container.querySelector("td[colspan='7']")).not.toBeNull();
  });
});
