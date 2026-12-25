// Seed pool Swap ZELES Testnet lokal: deploy token ZUSD (ZRC-20) dan
// AMM ZEL⇄ZUSD, lalu isi likuiditas awal dari akun genesis.
// Idempotent: bila config lama masih menunjuk pool yang hidup di chain
// ini, tidak deploy ulang.
//
// Env: ZELES_RPC, SEED_KEY_FILE (file .sk akun genesis),
// TOKEN_WASM, AMM_WASM, SWAP_CONFIG_OUT.
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import * as sdk from "../packages/sdk-ts/src/index.js";

const RPC = process.env.ZELES_RPC || "http://127.0.0.1:26657";
const KEY_FILE = process.env.SEED_KEY_FILE;
const TOKEN_WASM = process.env.TOKEN_WASM || "examples/zrc20-token/target/wasm32-unknown-unknown/release/zrc20_token.wasm";
const AMM_WASM = process.env.AMM_WASM || "examples/amm-swap/target/wasm32-unknown-unknown/release/amm_swap.wasm";
const CONFIG_OUT = process.env.SWAP_CONFIG_OUT || ".devnet/swap-config.json";
const ZUSD_SUPPLY = (10_000_000n * 1_000_000_000n).toString(); // 10 juta ZUSD
const SEED_ZEL = "100000";
const SEED_TOKEN = (100_000n * 1_000_000_000n).toString(); // 100 ribu ZUSD

if (!KEY_FILE) {
  console.error("SEED_KEY_FILE wajib diisi");
  process.exit(1);
}

await sdk.initWasm();
const seedHex = readFileSync(KEY_FILE, "utf8").trim().replace(/^0x/, "");
const wallet = sdk.walletFromSeedHex(seedHex);
const client = new sdk.ZelesClient(RPC);

function ensureSuccess(result, label) {
  if (result?.outcome?.status === "failed") {
    throw new Error(`${label} gagal: ${result.outcome.error || "revert"}`);
  }
  return result;
}

// Pakai ulang pool lama bila masih hidup.
if (existsSync(CONFIG_OUT)) {
  try {
    const existing = JSON.parse(readFileSync(CONFIG_OUT, "utf8"));
    if (existing.amm && existing.token) {
      const pool = await client.poolInfo(existing.amm);
      if (pool.return_json?.token === existing.token) {
        console.log(`Pool Swap sudah ada: AMM ${existing.amm} token ${existing.token} ` +
          `reserve ${pool.return_json.reserve_zel} / ${pool.return_json.reserve_token} base unit`);
        process.exit(0);
      }
    }
  } catch {
    console.log("Config pool lama tidak valid di chain ini; deploy pool baru.");
  }
}

console.log("Deploy token ZUSD (ZRC-20)…");
const tokenDeploy = ensureSuccess(
  await client.deployContract(
    wallet,
    new Uint8Array(readFileSync(TOKEN_WASM)),
    { name: "ZELES USD", symbol: "ZUSD", decimals: 9, total_supply: ZUSD_SUPPLY },
    { gasLimit: 5_000_000 },
  ),
  "Deploy ZUSD",
);
const token = tokenDeploy.outcome.contract_address;
console.log(`ZUSD: ${token}`);

console.log("Deploy AMM ZEL/ZUSD…");
const ammDeploy = ensureSuccess(
  await client.deployContract(
    wallet,
    new Uint8Array(readFileSync(AMM_WASM)),
    { token },
    { gasLimit: 5_000_000 },
  ),
  "Deploy AMM",
);
const amm = ammDeploy.outcome.contract_address;
console.log(`AMM: ${amm}`);

console.log(`Approve + likuiditas awal ${SEED_ZEL} ZEL / 100000 ZUSD…`);
ensureSuccess(await client.approveToken(wallet, token, amm, SEED_TOKEN), "Approve");
ensureSuccess(
  await client.addLiquidity(wallet, amm, SEED_ZEL, SEED_TOKEN, "0"),
  "Likuiditas awal",
);

const pool = await client.poolInfo(amm);
console.log(`Pool siap: reserve ${pool.return_json.reserve_zel} ZEL base / ` +
  `${pool.return_json.reserve_token} ZUSD base, LP ${pool.return_json.total_lp}`);
writeFileSync(CONFIG_OUT, JSON.stringify({ amm, token, symbol: "ZUSD" }, null, 2));
console.log(`Config Swap tertulis di ${CONFIG_OUT}`);
