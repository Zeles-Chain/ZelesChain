#!/usr/bin/env node
/**
 * Membangun artefak WASM SDK ZELES dari source Rust:
 *
 *   1. `cargo build -p zeles-wasm --target wasm32-unknown-unknown --release`
 *   2. `wasm-bindgen --target web` menghasilkan glue JS + .wasm di
 *      `packages/sdk-ts/wasm/` (di-.gitignore; biner tidak di-commit).
 *
 * wasm-bindgen CLI harus persis seversi dengan crate `wasm-bindgen` di
 * Cargo.lock workspace. Bila CLI belum ada atau versinya beda, script ini
 * memasangnya sekali dengan `cargo install wasm-bindgen-cli --version <x>
 * --locked` (butuh beberapa menit pada pemasangan pertama).
 *
 * Prasyarat: Rust stable + target wasm32-unknown-unknown
 * (`rustup target add wasm32-unknown-unknown`).
 */
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const sdkDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(sdkDir, "..", "..");
const outDir = path.join(sdkDir, "wasm");

// Lingkungan pengembangan ZELES memasang toolchain di ~/workspace/.tools;
// pakai bila ada dan env belum diatur, agar `npm run build:wasm` langsung
// jalan. Di mesin lain cargo/rustup dari PATH biasa tetap dipakai.
const env = { ...process.env };
const toolsCargoBin = path.join(homedir(), "workspace", ".tools", "cargo", "bin");
if (existsSync(toolsCargoBin)) {
  env.PATH = `${toolsCargoBin}${path.delimiter}${env.PATH ?? ""}`;
  env.RUSTUP_HOME ??= path.join(homedir(), "workspace", ".tools", "rustup");
  env.CARGO_HOME ??= path.join(homedir(), "workspace", ".tools", "cargo");
}

function run(command, args, options = {}) {
  console.log(`$ ${command} ${args.join(" ")}`);
  const result = spawnSync(command, args, {
    cwd: repoRoot,
    env,
    stdio: "inherit",
    ...options,
  });
  if (result.error) {
    throw new Error(
      `gagal menjalankan ${command}: ${result.error.message}. ` +
        "Pastikan Rust (cargo) terpasang dan ada di PATH.",
    );
  }
  if (result.status !== 0) {
    throw new Error(`${command} ${args.join(" ")} gagal (exit ${result.status})`);
  }
  return result;
}

function capture(command, args) {
  const result = spawnSync(command, args, { cwd: repoRoot, env, encoding: "utf8" });
  if (result.error || result.status !== 0) return null;
  return result.stdout.trim();
}

/** Versi crate wasm-bindgen yang terkunci di Cargo.lock workspace. */
function lockedWasmBindgenVersion() {
  const lock = readFileSync(path.join(repoRoot, "Cargo.lock"), "utf8");
  const match = lock.match(
    /\[\[package\]\]\s*\nname = "wasm-bindgen"\s*\nversion = "([^"]+)"/,
  );
  if (!match) {
    throw new Error(
      "crate wasm-bindgen tidak ditemukan di Cargo.lock; " +
        "jalankan `cargo build -p zeles-wasm` sekali untuk memperbarui lockfile",
    );
  }
  return match[1];
}

function ensureWasmBindgenCli(version) {
  const installed = capture("wasm-bindgen", ["--version"]);
  if (installed === `wasm-bindgen ${version}`) {
    console.log(`wasm-bindgen CLI ${version} sudah terpasang`);
    return;
  }
  console.log(
    installed
      ? `wasm-bindgen CLI terpasang (${installed}) tidak cocok dengan crate ${version}; memasang versi yang cocok...`
      : `wasm-bindgen CLI belum ada; memasang versi ${version} (sekali saja, bisa beberapa menit)...`,
  );
  run("cargo", ["install", "wasm-bindgen-cli", "--version", version, "--locked"]);
}

function main() {
  const version = lockedWasmBindgenVersion();
  ensureWasmBindgenCli(version);

  run("cargo", [
    "build",
    "-p",
    "zeles-wasm",
    "--target",
    "wasm32-unknown-unknown",
    "--release",
  ]);

  const wasmInput = path.join(
    repoRoot,
    "target",
    "wasm32-unknown-unknown",
    "release",
    "zeles_wasm.wasm",
  );
  run("wasm-bindgen", [
    "--target",
    "web",
    "--out-dir",
    outDir,
    "--out-name",
    "zeles_wasm",
    wasmInput,
  ]);

  const wasmOut = path.join(outDir, "zeles_wasm_bg.wasm");
  const sizeKb = (statSync(wasmOut).size / 1024).toFixed(1);
  console.log(`\nSelesai: ${path.relative(repoRoot, wasmOut)} (${sizeKb} KiB)`);
  console.log("SDK siap dipakai: await initWasm() lalu fungsi kripto tersedia.");
}

try {
  main();
} catch (error) {
  console.error(`\nbuild:wasm gagal: ${error.message}`);
  process.exit(1);
}
