# RecallOS

RecallOS brings useful notes scattered across AI conversations into a single Windows library. Capture selected text or images, organize notes into projects and give local AI clients access to a chosen project.

**Private beta candidate.** This repository contains source for evaluation. No signed public release is available. Use synthetic notes for evaluation until the [release checklist](RELEASE.md) is complete.

## Build on Windows x64

Install Node.js 24 LTS, the Rust MSVC toolchain, Visual Studio C++ Build Tools with a Windows SDK, WebView2 and the Tauri Windows prerequisites. Use a separate Windows account for development. Development builds and installed versions share the same data directory and single-instance lock.

```powershell
Set-Location app
npm ci
npm run typecheck
npm run lint
npm test
cargo test --manifest-path src-tauri/Cargo.toml --locked
npm run installer
```

Use `npm run tauri dev` for local work. Build the installer with the wrapper above so the helper is packaged. Read the [usage guide](app/README.md), [privacy notes](PRIVACY.md) and [release checks](RELEASE.md) before testing.

## Moving from the personal trial

Back up the entire data folder with RecallOS closed before upgrading. Project pairing replaces global MCP access. Remove legacy registrations and follow the setup steps in Settings. A connection without valid pairing credentials cannot read the library. Read and save permits requests for individual changes. AI clients cannot delete notes.
