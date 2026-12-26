#!/usr/bin/env node
// Assemble the ZELES static frontend (Home + Docs, Wallet, Explorer,
// Faucet page) into one output directory. Used by scripts/devnet.sh for
// the local network and by the Vercel build for production.
//
//   node scripts/build-frontend.mjs [outDir]     (default: dist)
//
// Runtime endpoints are baked into <outDir>/config.js from the
// environment, so the same build can point at any RPC/faucet:
//   ZELES_RPC_URL       default "" (endpoint discovery fills it in;
//                       scripts/devnet.sh passes its local RPC explicitly)
//   ZELES_FAUCET_URL    default "" (same discovery; faucetUrl is the
//                       faucet API origin only, never a page link)
//   ZELES_EXPLORER_URL  default ../explorer/ (relative, same site)
//   ZELES_CHAIN_ID      default zeles-testnet-1
//   ZELES_SWAP_CONFIG   path to swap-config.json to include (optional)
//
// The faucet backend and the RPC node are NOT part of this static
// build; they run separately (see README, "Deploy the frontend").

import {
  cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = path.resolve(root, process.argv[2] || "dist");

function copy(from, to) {
  const src = path.join(root, from);
  if (!existsSync(src)) {
    console.warn(`skip (missing): ${from}`);
    return false;
  }
  mkdirSync(path.dirname(path.join(outDir, to)), { recursive: true });
  cpSync(src, path.join(outDir, to), { recursive: true });
  return true;
}

// Safety guard: this script rmSync()s the output directory, so refuse
// anything that could wipe the repo, the home directory, or a system
// path. Allowed: a non-source subdirectory of the repo (dist/,
// .devnet/www, ...), a subdirectory of the OS temp dir (tests), or the
// devnet data directory's www/ folder (scripts/devnet.sh with an
// external ZELES_DEVNET_DATA; identified by the genesis.json beside it).
{
  const rel = path.relative(root, outDir);
  const inRepo = rel !== "" && !rel.startsWith("..") && !path.isAbsolute(rel);
  const tmpRel = path.relative(path.resolve(tmpdir()), outDir);
  const inTmp = tmpRel !== "" && !tmpRel.startsWith("..") && !path.isAbsolute(tmpRel);
  const isDevnetWww = path.basename(outDir) === "www" &&
    existsSync(path.join(path.dirname(outDir), "genesis.json"));
  const protectedTop = new Set([".git", ".github", "apps", "assets", "crates",
    "docs", "examples", "node_modules", "packages", "scripts", "target"]);
  const top = inRepo ? rel.split(path.sep)[0] : null;
  if (outDir === path.parse(outDir).root || outDir === root ||
      outDir === homedir() || root.startsWith(outDir + path.sep) ||
      (!inRepo && !inTmp && !isDevnetWww) || (inRepo && protectedTop.has(top))) {
    console.error(`refusing to build into unsafe output directory: ${outDir}`);
    process.exit(1);
  }
}

// Required assets: a missing wallet/explorer/home/logo/SDK/WASM/faucet
// file fails the build (before anything is deleted) instead of
// silently shipping a broken site.
const REQUIRED = [
  "scripts/devnet-home.html",
  "apps/shared/endpoints.js",
  "endpoints.json",
  "apps/web-wallet/index.html",
  "apps/web-wallet/app.js",
  "apps/web-wallet/style.css",
  "apps/web-wallet/qr.js",
  "apps/web-wallet/endpoint-selection.js",
  "apps/web-wallet/wallet-store.js",
  "apps/web-wallet/icons",
  "apps/explorer/index.html",
  "apps/explorer/app.js",
  "apps/explorer/style.css",
  "apps/explorer/icons",
  "apps/faucet/public/index.html",
  "apps/faucet/public/icons",
  "packages/sdk-ts/src/index.js",
  "packages/sdk-ts/wasm/zeles_wasm.js",
  "packages/sdk-ts/wasm/zeles_wasm_bg.wasm",
  "assets/branding/zeles-logo.png",
];
const missing = REQUIRED.filter((f) => !existsSync(path.join(root, f)));
if (missing.length) {
  console.error("build failed, required frontend assets missing:");
  for (const f of missing) console.error(`  - ${f}`);
  console.error("For the SDK WASM: cd packages/sdk-ts && npm run build:wasm");
  process.exit(1);
}

rmSync(outDir, { recursive: true, force: true });
mkdirSync(outDir, { recursive: true });

// Home + Docs (single page, hash-routed docs).
copy("scripts/devnet-home.html", "index.html");
copy("apps/shared/endpoints.js", "endpoints.js");
copy("endpoints.json", "endpoints.json");

// Wallet / Explorer.
for (const [src, dest] of [
  ["apps/web-wallet/index.html", "wallet/index.html"],
  ["apps/web-wallet/app.js", "wallet/app.js"],
  ["apps/web-wallet/style.css", "wallet/style.css"],
  ["apps/web-wallet/qr.js", "wallet/qr.js"],
  ["apps/web-wallet/endpoint-selection.js", "wallet/endpoint-selection.js"],
  ["apps/web-wallet/wallet-store.js", "wallet/wallet-store.js"],
  ["apps/web-wallet/icons", "wallet/icons"],
  ["apps/explorer/index.html", "explorer/index.html"],
  ["apps/explorer/app.js", "explorer/app.js"],
  ["apps/explorer/style.css", "explorer/style.css"],
  ["apps/explorer/icons", "explorer/icons"],
  ["packages/sdk-ts/src/index.js", "sdk/index.js"],
  ["assets/branding/zeles-logo.png", "assets/zeles-logo.png"],
]) copy(src, dest);

// SDK crypto WASM (built from Rust; see packages/sdk-ts/scripts/build-wasm.mjs).
// Presence of the glue + binary is enforced by the REQUIRED check above.
copy("packages/sdk-ts/wasm", "wasm");

// Faucet page. The same file is served by the faucet service at its own
// origin; in the static site it lives under /faucet/, so asset paths
// that were relative to the faucet root are rewritten one level up.
{
  const faucetHtml = readFileSync(
    path.join(root, "apps/faucet/public/index.html"), "utf8")
    .replaceAll('src="assets/zeles-logo.png"', 'src="../assets/zeles-logo.png"')
    .replaceAll('href="assets/zeles-logo.png"', 'href="../assets/zeles-logo.png"')
    .replaceAll('src="icons/', 'src="icons/');
  mkdirSync(path.join(outDir, "faucet"), { recursive: true });
  writeFileSync(path.join(outDir, "faucet/index.html"), faucetHtml);
  copy("apps/faucet/public/icons", "faucet/icons");
}

// Example contracts, when built.
for (const [example, file, name] of [
  ["hello-counter", "hello_counter.wasm", "hello-counter.wasm"],
  ["zrc20-token", "zrc20_token.wasm", "zrc20-token.wasm"],
  ["amm-swap", "amm_swap.wasm", "amm-swap.wasm"],
  ["zrc721-nft", "zrc721_nft.wasm", "zrc721-nft.wasm"],
  ["wzel", "wzel.wasm", "wzel.wasm"],
  ["faucet", "faucet.wasm", "faucet.wasm"],
]) {
  copy(`examples/${example}/target/wasm32-unknown-unknown/release/${file}`,
    `examples/${name}`);
}

// Swap pool/token addresses for the wallet, when the operator provides
// them (scripts/seed-swap.mjs writes this file against a live network).
const swapConfig = process.env.ZELES_SWAP_CONFIG
  || path.join(root, "swap-config.json");
if (existsSync(swapConfig)) {
  cpSync(swapConfig, path.join(outDir, "swap-config.json"));
  console.log(`swap config: ${swapConfig}`);
} else {
  console.log("swap config: none (wallet Swap tab will ask for addresses in Settings)");
}

// Runtime endpoint config. Env values are cleaned defensively: people
// often paste the whole "NAME=value" line into a hosting dashboard's
// value field, or wrap the value in quotes. Strip a leading "NAME=",
// surrounding quotes, and whitespace; drop trailing slashes on URLs so
// the frontend can safely append paths.
function cleanEnv(name, fallback, { url = false } = {}) {
  let value = process.env[name];
  if (value == null) return fallback;
  value = value.trim();
  if (value.startsWith(`${name}=`)) value = value.slice(name.length + 1).trim();
  if (value.length >= 2 &&
      ((value.startsWith('"') && value.endsWith('"')) ||
       (value.startsWith("'") && value.endsWith("'")))) {
    value = value.slice(1, -1).trim();
  }
  if (url) value = value.replace(/\/+$/, "");
  return value || fallback;
}

const config = {
  chainId: cleanEnv("ZELES_CHAIN_ID", "zeles-testnet-1"),
  // Empty by default: never bake a localhost endpoint into a production
  // build. Endpoint discovery (endpoints.js) fills these in at runtime;
  // the local devnet passes both URLs explicitly via the environment.
  rpcUrl: cleanEnv("ZELES_RPC_URL", "", { url: true }),
  faucetUrl: cleanEnv("ZELES_FAUCET_URL", "", { url: true }),
  explorerUrl: cleanEnv("ZELES_EXPLORER_URL", "../explorer/"),
};
writeFileSync(path.join(outDir, "config.js"),
  `// Generated by scripts/build-frontend.mjs — endpoint config for this deployment.\n` +
  `window.ZELES_CONFIG = ${JSON.stringify(config, null, 2)};\n`);

console.log(`frontend assembled in ${path.relative(root, outDir) || "."}/`);
console.log(`  rpc=${config.rpcUrl || "(discovery)"} faucet=${config.faucetUrl || "(discovery)"} chain=${config.chainId}`);
