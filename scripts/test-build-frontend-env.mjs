#!/usr/bin/env node
// Verify build-frontend.mjs cleans env values pasted as "NAME=value",
// wrapped in quotes, padded with whitespace, or carrying trailing
// slashes, so config.js always holds bare values.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const out = mkdtempSync(path.join(tmpdir(), "zeles-frontend-env-"));
try {
  const result = spawnSync("node", ["scripts/build-frontend.mjs", out], {
    cwd: root,
    encoding: "utf8",
    env: {
      ...process.env,
      ZELES_RPC_URL: "ZELES_RPC_URL=https://rpc.example.com/",
      ZELES_FAUCET_URL: '  "https://faucet.example.com///"  ',
      ZELES_CHAIN_ID: "ZELES_CHAIN_ID='zeles-testnet-1'",
    },
  });
  if (result.status !== 0) throw new Error(result.stderr || "build failed");
  const configJs = readFileSync(path.join(out, "config.js"), "utf8");
  const config = JSON.parse(configJs.match(/= (\{[\s\S]*\});/)[1]);
  const expected = {
    chainId: "zeles-testnet-1",
    rpcUrl: "https://rpc.example.com",
    faucetUrl: "https://faucet.example.com",
  };
  for (const [key, value] of Object.entries(expected)) {
    if (config[key] !== value) {
      throw new Error(`${key}: got ${JSON.stringify(config[key])}, want ${value}`);
    }
  }
  console.log("build-frontend env cleaning: ok", config);
} finally {
  rmSync(out, { recursive: true, force: true });
}
