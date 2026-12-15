import { invoke } from "@tauri-apps/api/core";
import { stripMarkdownForSnippet } from "./views/Snippet";


export interface Item {
  id: number;
  content: string;
  note: string;
  kind: string;
  title: string;
  summary: string;
  tags: string;
  source_app: string;
  source_title: string;
  source_url: string;
  origin: string; // capture | chatgpt | claude
  prompt: string;
  favorite: boolean;
  ai_status: string; // none | pending | done | error | off | no_text
  ai_error: string;
  ai_fields: string;
  created_at: string;
  updated_at: string;
  project_id: number | null; // null = Inbox
  images: ItemImage[];
}

/** One stored image of an item. file_name is the opaque 32-hex name, never a path. */
export interface ItemImage {
  id: number;
  file_name: string;
  width: number;
  height: number;
  position: number;
}

/** An image staged by the backend for the save popup. */
export interface PendingImage {
  temp_path: string;
  width: number;
  height: number;
}

export interface Project {
  id: number;
  name: string;
  color: string;
  count: number;
}

export interface SearchHit {
  item: Item;
  snippet: string;
}

export interface CapturePayload {
  selected: string;
  clipboard: string;
  source_app: string;
  source_title: string;
  project_id: number | null;
  has_project_override: boolean;
  plain_text_fallback?: boolean;
  pending_image?: PendingImage | null;
  image_error?: string | null;
  clipboard_plain_text_fallback?: boolean;
  clipboard_image?: PendingImage | null;
}

export interface Counts {
  captured: number;
  imported: number;
  ai_pending: number;
  inbox: number;
}

export interface WeekStats {
  week_start: string;
  captures: number;
  searches: number;
  retrievals: number;
  context_packs: number;
  misses: number;
  /** Searches and full reads done by AI apps (Claude Desktop, Claude Code). */
  ai_reads: number;
  /** Memories AI apps saved. */
  ai_saves: number;
}

export interface EventRow {
  ts: string;
  kind: string;
  item_id: number | null;
  detail: string;
}

export interface Settings {
  ai_enabled: boolean;
  ai_notice_seen: boolean;
  model: string;
  key_source: "saved" | "env" | "none";
  capture_hotkey: string;
  search_hotkey: string;
  data_dir: string;
  hotkey_errors: string[];
  show_bubble: boolean;
  current_project: number | null;
  /** What AI apps may do through the local MCP server. */
  mcp_access: McpAccess;
  /** Full path of recallos-mcp.exe when it sits next to the app, else null. */
  mcp_bridge_path: string | null;
  /** Why the MCP server could not start, when access is on. */
  mcp_error: string | null;
  /** Search by meaning is on: a small model was downloaded once and runs on this PC. */
  semantic_search: boolean;
}

export type McpAccess = "off" | "read_only" | "read_write";

/** Progress of search by meaning. */
export interface EmbedStatus {
  phase: "off" | "downloading" | "starting" | "indexing" | "ready" | "error";
  bytes_done: number;
  bytes_total: number;
  notes_done: number;
  notes_total: number;
  error: string | null;
}

/** What saving a capture did. duplicate: the same text was already saved, id is that item. */
export interface SaveResult {
  id: number;
  duplicate: boolean;
}

export interface ImportReport {
  format: string;
  conversations: number;
  messages: number;
  added: number;
}

export type ItemPatch = Partial<Pick<Item, "content" | "title" | "summary" | "tags" | "note" | "favorite">>;

export interface NoteVersion {
  id: number;
  content: string;
  note: string;
  title: string;
  summary: string;
  tags: string;
  edited_at: string;
  edited_by: string;
}

export const api = {
  listVersions: (id: number) => invoke<NoteVersion[]>("list_versions", { id }),
  restoreVersion: (id: number, version: number, latest: number) => invoke<void>("restore_version", { id, version, latest }),
  pendingCapture: () => invoke<CapturePayload>("get_pending_capture"),
  saveCapture: (capture: {
    content: string;
    note: string;
    source_app: string;
    source_title: string;
    source_url: string;
    project_id: number | null;
  }) => invoke<SaveResult>("save_capture", { capture: { ...capture, kind: "Auto" } }),
  /** project: null searches everything, 0 the Inbox, otherwise that project. */
  search: (query: string, includeImported: boolean, limit = 30, project: number | null = null) =>
    invoke<SearchHit[]>("search", { query, includeImported, limit, project }),
  useItem: (id: number, how: "copy" | "open" | "source") => invoke<void>("use_item", { id, how }),
  logEvent: (kind: "search" | "miss" | "note", detail = "", itemId: number | null = null) =>
    invoke<void>("log_event", { kind, itemId, detail }),
  /** Notes close in meaning to a question. Empty when search by meaning is off or not ready. */
  searchMeaning: (query: string, limit = 10, project: number | null = null) =>
    invoke<SearchHit[]>("search_meaning", { query, limit, project }),
  contextPack: (ids: number[]) => invoke<string>("context_pack", { ids }),
  listItems: (view: string, limit = 300, offset = 0) =>
    invoke<{ items: Item[]; counts: Counts }>("list_items", { view, limit, offset }),
  getItem: (id: number) => invoke<Item | null>("get_item", { id }),
  updateItem: (id: number, patch: ItemPatch) => invoke<void>("update_item", { id, patch }),
  deleteItem: (id: number) => invoke<void>("delete_item", { id }),
  deleteLibrary: () => invoke<void>("delete_library"),
  retryAi: (id: number | null) => invoke<number>("retry_ai", { id }),
  openInLibrary: (id: number) => invoke<void>("open_in_library", { id }),
  stats: () => invoke<{ weeks: WeekStats[]; misses: EventRow[] }>("stats"),
  importFile: (path: string) => invoke<ImportReport>("import_export_file", { path }),
  exportLibrary: (dir: string) => invoke<string>("export_library", { dir }),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (update: {
    ai_enabled?: boolean;
    ai_notice_seen?: boolean;
    model?: string;
    api_key?: string;
    capture_hotkey?: string;
    search_hotkey?: string;
    show_bubble?: boolean;
    mcp_access?: McpAccess;
    semantic_search?: boolean;
  }) => invoke<Settings>("save_settings", { update }),
  embedStatus: () => invoke<EmbedStatus>("embed_status"),
  embedRetry: () => invoke<EmbedStatus>("embed_retry"),
  saveDropped: (text: string, url: string | null, project: number | null, html: string | null = null) =>
    invoke<SaveResult>("save_dropped", { text, url, project, html }),
  openCaptureWith: (text: string, project: number | null, hasOverride: boolean, html: string | null = null) =>
    invoke<void>("open_capture_with", { text, project, hasOverride, html }),
  /** PNG bytes of a stored image, by its opaque file name. */
  getImage: (fileName: string) => invoke<number[]>("get_image", { fileName }),
  /** Fetches one remote http(s) image and returns a data: URL. Nothing is stored. */
  loadRemoteImage: (url: string) => invoke<string>("load_remote_image", { url }),
  /** PNG bytes of the image staged for the save popup. */
  getPendingImage: () => invoke<number[] | null>("get_pending_image"),
  useClipboardImage: () => invoke<PendingImage | null>("use_clipboard_image"),
  savePendingImage: (note: string, project: number | null) =>
    invoke<SaveResult>("save_pending_image", { note, project }),
  saveDroppedImage: (bytes: Uint8Array, html: string | null, project: number | null) =>
    invoke<SaveResult>("save_dropped_image", { bytes: Array.from(bytes), html, project }),
  openCaptureWithImage: (bytes: Uint8Array, html: string | null, project: number | null, hasOverride: boolean) =>
    invoke<void>("open_capture_with_image", { bytes: Array.from(bytes), html, project, hasOverride }),
  openSearchPopup: () => invoke<void>("open_search_popup"),
  bubbleMenu: () => invoke<void>("bubble_menu"),
  logDebug: (msg: string) => invoke<void>("log_debug", { msg }).catch((e) => console.error("log_debug failed", e)),
  listProjects: () => invoke<Project[]>("list_projects"),
  createProject: (name: string) => invoke<Project>("create_project", { name }),
  renameProject: (id: number, name: string) => invoke<void>("rename_project", { id, name }),
  deleteProject: (id: number) => invoke<void>("delete_project", { id }),
  setCurrentProject: (project: number | null) => invoke<void>("set_current_project", { project }),
  setItemProject: (id: number, project: number | null) => invoke<void>("set_item_project", { id, project }),
  copyProject: (project: number) => invoke<number>("copy_project", { project }),
};

/** Name to show for an item's project; null is the Inbox. */
export function projectName(projects: Project[], id: number | null): string {
  return (id !== null && projects.find((p) => p.id === id)?.name) || "Inbox";
}

/** True when removing every ![alt](target) reference leaves no text. */
export function isImageOnly(it: Pick<Item, "content">): boolean {
  return it.content.replace(/!\[[^\]]*\]\([^)]*\)/g, " ").trim() === "";
}

/**
 * Plain text for list previews and fallback titles: Markdown syntax and image references
 * removed, whitespace collapsed, cut at `max` characters. Only the start of long content is
 * read; an image reference cut off at that edge is dropped too, so no file name shows.
 */
export function plainPreview(content: string, max: number): string {
  const head = content.slice(0, max * 10).replace(/!\[[^\]]*(\]\([^)]*)?$/, "");
  const text = stripMarkdownForSnippet(head).replace(/\s+/g, " ").trim();
  return text.length > max ? text.slice(0, max).trimEnd() + "…" : text;
}

export function displayTitle(it: Item): string {
  if (it.title.trim()) return it.title;
  // The first line that still has text once Markdown syntax is removed.
  for (const line of it.content.split("\n").slice(0, 50)) {
    const plain = plainPreview(line, 80);
    if (plain) return plain;
  }
  return "Untitled";
}

export function shortDate(iso: string): string {
  const d = new Date(iso);
  if (isNaN(d.getTime())) return iso.slice(0, 10);
  const now = new Date();
  const sameYear = d.getFullYear() === now.getFullYear();
  return d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: sameYear ? undefined : "numeric" });
}

export function originLabel(it: Item): string {
  if (it.origin === "capture") return it.source_app || "Captured";
  return `${it.source_app || it.origin} history`;
}

export function aiFields(it: Item): Set<string> {
  return new Set(it.ai_fields.split(",").filter(Boolean));
}

/** For fire-and-forget calls: a failure goes to debug.log instead of being dropped silently. */
export function logFailure(what: string): (e: unknown) => void {
  return (e) => void api.logDebug(`${what}: ${errorText(e)}`);
}

export function errorText(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
}
