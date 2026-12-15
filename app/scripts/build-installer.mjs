// The pinned Tauri CLI builds --bins, including both explicit Cargo targets.
// Use the same locked dependencies and production features for both.
// The Windows workflow also checks the NSIS script for the helper.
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

const cli = createRequire(import.meta.url).resolve("@tauri-apps/cli/tauri.js");
run(process.execPath, [cli, "build", ...process.argv.slice(2), "--", "--locked"], app);
