// Builds the NSIS installer together with recallos-mcp.exe, the small helper AI apps launch.
//
// `tauri build` compiles only the app itself. It does put every other program of the package
// into the installer, but only if it is already built, so build the helper first.
//
//   npm run installer                           builds into src-tauri/target
//   CARGO_TARGET_DIR=... npm run installer     builds elsewhere (the helper follows)
import { spawnSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const app = resolve(dirname(fileURLToPath(import.meta.url)), "..");

function run(cmd, args, cwd) {
  const r = spawnSync(cmd, args, { cwd, stdio: "inherit", shell: false });
  if (r.status !== 0) {
    console.error(`\n${cmd} ${args.join(" ")} failed (exit ${r.status}).`);
    process.exit(r.status ?? 1);
  }
}

run("cargo", ["build", "--locked", "--release", "--bin", "recallos-mcp"], join(app, "src-tauri"));
const cli = createRequire(import.meta.url).resolve("@tauri-apps/cli/tauri.js");
run(process.execPath, [cli, "build", ...process.argv.slice(2), "--", "--locked"], app);
