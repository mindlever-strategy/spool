# RecallOS (Windows beta candidate)

A Windows tray app for saving what you learn from AI chats and finding it again.

## Run it

For daily use, run the release build. It needs no terminal and lives in the tray:

```powershell
.\src-tauri\target\release\recallos.exe
```

The installer at `src-tauri/target/release/bundle/nsis/` adds a Start menu entry instead. Turn on *Start RecallOS when Windows starts* in Settings if you want it running all the time.

To work on the code, with hot reload:

```powershell
npm install
npm run tauri dev
```

To rebuild the release app and installer (this also builds `recallos-mcp.exe`, the helper AI apps launch, and puts it next to `recallos.exe`):

```powershell
npm run installer
```

Use the installer command to enforce the Cargo lockfile. Check the installer contents and signatures as described in the [release checklist](../RELEASE.md).

The dev build and the release build share the same data folder, so close one before starting the other.

## Use it

| Action | How |
|---|---|
| Save by dragging | Select text in any app and drag it onto the floating bubble (right edge of the screen). It turns green when saved, into the bubble's current project. Hold **Shift** as you drop to open the save popup and add a note first. |
| Save with the hotkey | Select text and press **Ctrl+Alt+K**. Add a note, check the project, then **Ctrl+Enter**. |
| Projects | Create them in the library sidebar (**+** next to *Projects*). Right-click the bubble to choose which project drops go into; the bubble shows that project's first letter. Unsorted items go to the *Inbox*. Move an item with the *Project* picker in the library. Deleting a project moves its items to the Inbox. |
| Copy a project for AI | Open a project in the library and press **Copy for AI**: everything in it is copied as one block to paste into ChatGPT or Claude as background. |
| Find something | Click the bubble or press **Ctrl+Alt+F**, type, **Enter** copies the text, **Ctrl+Enter** opens it in the library. The chips under the search box narrow it to one project. |
| Bubble | Drag it to move it (it remembers where). Right-click for the project picker, *Undo last drop*, *Search*, *Open library* and *Hide bubble*. Turn it back on from the tray menu or *Settings & import*. |
| Import chat history | Library, *Settings & import*, then choose your ChatGPT or Claude export `.zip`. Imported chats are searchable under *Chat history*. |

Still there but out of the way: in search, **Tab** marks results and **Ctrl+P** copies the marked ones; **Ctrl+M** logs "I couldn't find this" for the trial stats.

Closing a window hides it. The app keeps running in the tray; quit from the tray menu.

## Recovering an edit

Open the captured note and choose **Version history**. Expand an earlier version, review the text and metadata, and confirm **Restore this version**. Restore preserves the current project and creates a reversible edit. Review who has access to the current project first. Permanent desktop deletion removes the note and its history.

## Project connections

1. Create a project from the library sidebar. Add only notes that the paired client may read.
2. In Settings & import, choose Read only or Read and save. This is the maximum for every connection. Leave it off to pause access.
3. Select the client and project. Leave edit requests unchecked for a read-only connection. Create a separate connection per client. Revoke old connections before replacing them.
4. Copy the generated command into PowerShell for Codex or Claude Code. For Claude Desktop, merge the generated entry under mcpServers using the client's config editor. Preserve existing entries. For a previous CLI registration, first run `codex mcp remove recallos` or `claude mcp remove recallos -s user` as applicable.
5. Keep RecallOS running. Restart the client. Refresh status and ask the AI to list its RecallOS projects. The last authentication time shows that the helper authenticated. Check an actual read separately.

The tools are `recall`, `get_memory`, `list_recent`, `list_projects` and, with both write permissions, `save_memory` and `update_memory`. A local dialog requires approval for each change. Use the desktop library for large edits. Deletion is unavailable through MCP. Imported history and Inbox are private. A revoked connection must be paired again.

Connections are local to the Windows account. The client can send results to its AI provider. Software running as the same user can access that user's data. See [privacy notes](../PRIVACY.md).

## Search by meaning

*Settings & import, Search by meaning* is off until you turn it on. Turning it on downloads about 36 MB once from huggingface.co and files.pythonhosted.org: a small model (`all-MiniLM-L6-v2`, int8) and ONNX Runtime, the library that runs it. Every file is pinned to an exact revision and checked against a SHA-256 hash in the source before it is used. After that it works offline and your notes are never sent anywhere to make it work. Turning it off deletes the model and the index (`models\` and the vector tables).

Captured notes (not imported chats) are cut into passages of about 130 words, up to 20 per note, and embedded in the background. `recall` from an AI app then merges word matches and meaning matches (reciprocal rank fusion), the search popup adds a *Similar in meaning* section for questions of three or more words, and `save_memory` reports a near-duplicate (cosine 0.88 or more) instead of saving it twice unless `force` is set. Without the model, everything works on words alone and `recall` says so.

Measured here (debug build): one question embeds in about 5 ms, a 150-word passage in about 45 ms, and a search over 10,000 notes (20,000 passages) takes under 1 s.

## AI tagging

AI tagging is **off until you turn it on** in *Settings & import*. When it is on, each capture you save (its text, your note and its source) is sent to Claude (default `claude-opus-5-5`, effort `low`) to get a title, summary and tags. Imported chat history is never sent. Turn it on and set the key in *Settings & import*, or set the `ANTHROPIC_API_KEY` environment variable before starting the app. Without a key, captures still save and stay queued until a key is added.

The key you save in the app is kept in Windows Credential Manager (entry `com.recallos.app`), not in a file. A key that an older version left in `config.json` is moved there the first time the new version starts. The `ANTHROPIC_API_KEY` environment variable is read only when no saved key exists. The app does not read `.env` files.

Requests use the server-side refusal fallback (`fallbacks: "default"`), so a declined snippet is retried on another model inside the same call. Anything AI writes is labelled **AI** until you edit it, and AI never overwrites what you typed.

## How capture works

There is no browser extension. The capture hotkey waits for you to release the modifier keys, sends Ctrl+C to the window in front, reads the clipboard (text, HTML and image), then puts your previous clipboard back: its text, HTML and image. Formatted text (headings, lists, code blocks, tables) is saved as Markdown and shown formatted in the library and in search. When the source gives only plain text, it is saved exactly as it is and the popup says "Saved as plain text". A copied image with no text is saved as a PNG file in the `images` folder of the data folder. The window title and process name are recorded as the source. If nothing was selected, the popup offers what was already on the clipboard, including an image.

Known limit: only text, HTML and images are put back on the clipboard. Other formats, such as copied files, are lost when you capture.

A drop on the bubble doesn't touch the clipboard. The source is the window that was in front when you dropped (usually the one you dragged from). A dragged link is saved with its address as the source link. Dropped formatted text is saved as Markdown. A dropped image is saved as an image (JPEG, GIF and WebP are converted to PNG first). Other files aren't saved.

## Data

Everything lives in `%APPDATA%\com.recallos.app\`:

- `recallos.db` is SQLite with an FTS5 index (items, plus an `events` table that drives the trial stats). The schema is versioned (`PRAGMA user_version`). Before an upgrade the app copies the file to `recallos.db.bak-v<N>-<time>` and keeps the newest three backups. If the file fails its integrity check, the app shows an error and leaves it untouched.
- `config.json` holds settings. It is written atomically. If it cannot be parsed, it is renamed to `config.json.bad-<time>` and the app starts with defaults.
- `models\` holds the search model and ONNX Runtime while *Search by meaning* is on.
- `debug.log` records start-up notes, errors and crashes (it rotates at 1 MB to `debug.log.1`). The app does not write your API key or the text of your captures to it.

Saving text that is already saved (ignoring extra spaces and line breaks) does not create a second item. The save popup says so and opens the existing item, and a note you typed is added to it.

*Export* in settings writes every captured item to Markdown and JSON in a folder you pick. It never overwrites an earlier export.

*Delete library* (Settings, *Danger zone*) removes every item, project and stat after you confirm. It first saves `recallos.db.bak-before-delete-<time>` in the data folder. Delete that file too if you want the data gone for good.

Importing accepts a ChatGPT or Claude `.zip` or `.json`, including exports split into `conversations-000.json`, `conversations-001.json`, and so on. Imports above 600 MB of JSON are refused.

## Code map

| Path | What it does |
|---|---|
| `src-tauri/src/lib.rs` | Tray, hotkeys, windows, Tauri commands, AI worker |
| `src-tauri/src/capture.rs` | Foreground window + selected-text grab (Win32) |
| `src-tauri/src/db.rs` | Schema and migration, projects, FTS search, edits, usage log, weekly stats |
| `src-tauri/src/ai.rs` | Claude Messages API call with structured JSON output |
| `src-tauri/src/importer.rs` | ChatGPT / Claude export parsing |
| `src-tauri/src/config.rs` | Settings file: atomic save, corrupt-file recovery |
| `src-tauri/src/secrets.rs` | API key in Windows Credential Manager, and the move out of `config.json` |
| `src-tauri/src/util.rs` | Poison-safe locks, panic log, log rotation, AI worker gate |
| `src-tauri/src/mcp/` | The MCP server: JSON-RPC protocol, the tools, the named pipe and its access rules |
| `src-tauri/src/bin/recallos-mcp.rs` | The stdio helper AI apps launch; relays to the pipe |
| `src-tauri/src/embed/` | Search by meaning: model download and loading, passages, vector storage, ranking, the indexing worker |
| `scripts/build-installer.mjs` | Builds the installer together with the helper |
| `src/views/` | Capture popup, search popup, floating bubble, library, stats, settings |
| `src/projects.tsx` | Shared project list, current-project hook, project dot |

## Checks

Run these before a release:

```powershell
cd src-tauri; cargo test; cd ..   # Rust unit tests
npm run typecheck                 # TypeScript
npm run lint                      # ESLint
npm test                          # Vitest (helpers, Settings, save popup)
```

`cargo test -- --ignored` also runs one test against the real Windows Credential Manager, using a throwaway entry it deletes afterwards.

`cargo test --lib real_model -- --ignored --nocapture` downloads the search model and ONNX Runtime (about 36 MB) and runs paraphrase and speed checks against them. Set `RECALLOS_MODEL_DIR` to keep the download between runs.

The AI call itself has only been unit-tested (request body and response parsing). It has not been run against the live Anthropic API.
