#!/usr/bin/env node
// Vercel build entry point (see vercel.json and README "Deploy the
// frontend"). Ensures the SDK crypto WASM exists — building it from the
// Rust source when needed — then assembles the static site into dist/.
//
// On a fresh clone the WASM artifact is absent (it is gitignored), so
// this script installs a minimal Rust toolchain when cargo is missing.
// That first build takes a few minutes; later builds reuse the cache
// only if the platform keeps it, otherwise it repeats. To avoid the
// Rust build entirely, commit/prebuild packages/sdk-ts/wasm/ and this
// script will use it as-is.

import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const wasmOut = path.join(root, "packages/sdk-ts/wasm/zeles_wasm_bg.wasm");

function run(command, args, options = {}) {
  console.log(`$ ${command} ${args.join(" ")}`);
  const result = spawnSync(command, args, {
    cwd: root, stdio: "inherit", shell: options.shell || false,
    env: { ...process.env, ...(options.env || {}) },
  });
  if (result.error || result.status !== 0) {
    throw new Error(`${command} ${args.join(" ")} failed` +
      (result.error ? `: ${result.error.message}` : ` (exit ${result.status})`));
  }
}
function has(command) {
  return spawnSync(command, ["--version"], { stdio: "ignore" }).status === 0;
}

if (!existsSync(wasmOut)) {
  const cargoBin = path.join(homedir(), ".cargo/bin");
  const env = { PATH: `${cargoBin}${path.delimiter}${process.env.PATH || ""}` };
  if (!has("cargo")) {
    console.log("cargo not found — installing minimal Rust toolchain (rustup)…");
    run("curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | " +
      "sh -s -- -y --profile minimal --target wasm32-unknown-unknown",
      [], { shell: true, env });
  } else if (has("rustup")) {
    run("rustup", ["target", "add", "wasm32-unknown-unknown"], { env });
  }
  run("node", ["packages/sdk-ts/scripts/build-wasm.mjs"], { env });
  if (!existsSync(wasmOut)) {
    throw new Error("SDK WASM build did not produce packages/sdk-ts/wasm/zeles_wasm_bg.wasm");
  }
} else {
  console.log("SDK WASM already built — reusing packages/sdk-ts/wasm/");
}

run("node", ["scripts/build-frontend.mjs", "dist"]);
