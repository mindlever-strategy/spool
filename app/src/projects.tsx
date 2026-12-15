import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, logFailure, Project } from "./api";

/** The project list, kept current as projects and their item counts change. */
export function useProjects(): Project[] {
  const [projects, setProjects] = useState<Project[]>([]);
  useEffect(() => {
    const load = () => api.listProjects().then(setProjects).catch(logFailure("projects: list"));
    load();
    const uns = [listen("projects-changed", load), listen("items-changed", load)];
    return () => uns.forEach((u) => u.then((f) => f()));
  }, []);
  return projects;
}

/** Where bubble drops (and new saves, by default) go. null = Inbox. */
export function useCurrentProject(): number | null {
  const [current, setCurrent] = useState<number | null>(null);
  useEffect(() => {
    api
      .getSettings()
      .then((s) => setCurrent(s.current_project))
      .catch(logFailure("projects: current project"));
    const un = listen<number | null>("current-project-changed", (e) => setCurrent(e.payload));
    return () => {
      un.then((f) => f());
    };
  }, []);
  return current;
}

/** A coloured dot for a project; grey for the Inbox. */
export function ProjectDot({ color }: { color?: string }) {
  return <span className="project-dot" style={{ background: color ?? "var(--muted)" }} aria-hidden />;
}
