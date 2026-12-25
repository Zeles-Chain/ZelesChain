// Seed ZELES Testnet lokal: token ZUSD, WZEL (wrapped ZEL 1:1), WBTC,
// dan pool likuiditas dalam agar swap stabil (price impact kecil):
//   ZEL/ZUSD   1,000,000 / 1,000,000   (harga awal 1 ZEL = 1 ZUSD)
//   WZEL/ZUSD    500,000 /   500,000   (1 WZEL = 1 ZUSD)
//   WBTC/ZUSD         10 / 1,000,000   (1 WBTC = 100,000 ZUSD)
// Semua dari akun genesis; tidak ada ZEL baru dicetak (WZEL hanya dari
// ZEL genesis yang dikunci). Idempotent: config lama yang masih hidup
// di chain ini dipakai ulang.
//
// Env: ZELES_RPC, SEED_KEY_FILE, TOKEN_WASM, AMM_WASM, WZEL_WASM,
// SWAP_CONFIG_OUT.
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import * as sdk from "../packages/sdk-ts/src/index.js";

const RPC = process.env.ZELES_RPC || "http://127.0.0.1:26657";
const KEY_FILE = process.env.SEED_KEY_FILE;
const TOKEN_WASM = process.env.TOKEN_WASM || "examples/zrc20-token/target/wasm32-unknown-unknown/release/zrc20_token.wasm";
const AMM_WASM = process.env.AMM_WASM || "examples/amm-swap/target/wasm32-unknown-unknown/release/amm_swap.wasm";
const WZEL_WASM = process.env.WZEL_WASM || "examples/wzel/target/wasm32-unknown-unknown/release/wzel.wasm";
const CONFIG_OUT = process.env.SWAP_CONFIG_OUT || ".devnet/swap-config.json";

const E9 = 1_000_000_000n; // base unit ZEL/ZUSD/WZEL
const E8 = 100_000_000n; // base unit WBTC
const ZUSD_SUPPLY = (100_000_000n * E9).toString(); // 100 juta ZUSD
const WBTC_SUPPLY = (21_000n * E8).toString(); // 21 ribu WBTC
const POOL_ZEL = 1_000_000n * E9;
const POOL_ZUSD_MAIN = 1_000_000n * E9;
const POOL_WZEL = 500_000n * E9;
const POOL_ZUSD_WZEL = 500_000n * E9;
const POOL_WBTC = 10n * E8;
const POOL_ZUSD_WBTC = 1_000_000n * E9;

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

async function deploy(wasmPath, initArgs, label) {
  console.log(`Deploy ${label}…`);
  const result = ensureSuccess(
    await client.deployContract(wallet, new Uint8Array(readFileSync(wasmPath)), initArgs, {
      gasLimit: 5_000_000,
    }),
    `Deploy ${label}`,
  );
  const address = result.outcome.contract_address;
  console.log(`${label}: ${address}`);
  return address;
}

// Pakai ulang config lama bila semua pool masih hidup di chain ini.
if (existsSync(CONFIG_OUT)) {
  try {
    const existing = JSON.parse(readFileSync(CONFIG_OUT, "utf8"));
    if (Array.isArray(existing.pools) && existing.pools.length >= 3 && existing.tokens?.WZEL) {
      let alive = true;
      for (const pool of existing.pools) {
        const info = await client.poolInfo(pool.amm);
        if (!info.return_json || BigInt(info.return_json.reserve_a) === 0n) alive = false;
      }
      if (alive) {
        console.log("Pool Swap sudah ada dan berlikuiditas; config dipakai ulang.");
        for (const pool of existing.pools) console.log(`  ${pool.id}: ${pool.amm}`);
        process.exit(0);
      }
    }
  } catch {
    console.log("Config pool lama tidak valid di chain ini; deploy pool baru.");
  }
}

const zusd = await deploy(TOKEN_WASM, {
  name: "ZELES USD", symbol: "ZUSD", decimals: 9, total_supply: ZUSD_SUPPLY,
}, "ZUSD");
const wzel = await deploy(WZEL_WASM, { name: "Wrapped ZEL", symbol: "WZEL" }, "WZEL");
const wbtc = await deploy(TOKEN_WASM, {
  name: "Wrapped BTC", symbol: "WBTC", decimals: 8, total_supply: WBTC_SUPPLY,
}, "WBTC");

// Wrap ZEL genesis untuk pool WZEL/ZUSD (1:1, ZEL terkunci di contract).
console.log("Wrap 500,000 ZEL -> WZEL…");
ensureSuccess(await client.wrapZel(wallet, wzel, "500000"), "Wrap ZEL");

// Pool 1: ZEL/ZUSD (native) 1,000,000 / 1,000,000.
const ammZel = await deploy(AMM_WASM, { token: zusd }, "AMM ZEL/ZUSD");
ensureSuccess(await client.approveToken(wallet, zusd, ammZel, POOL_ZUSD_MAIN), "Approve ZUSD pool ZEL");
ensureSuccess(
  await client.addLiquidity(wallet, ammZel, "1000000", POOL_ZUSD_MAIN, "0"),
  "Likuiditas ZEL/ZUSD",
);

// Pool 2: WZEL/ZUSD (token-token) 500,000 / 500,000.
const ammWzel = await deploy(AMM_WASM, { token_a: wzel, token_b: zusd }, "AMM WZEL/ZUSD");
ensureSuccess(await client.approveToken(wallet, wzel, ammWzel, POOL_WZEL), "Approve WZEL");
ensureSuccess(await client.approveToken(wallet, zusd, ammWzel, POOL_ZUSD_WZEL), "Approve ZUSD pool WZEL");
ensureSuccess(
  await client.addLiquidityTokens(wallet, ammWzel, POOL_WZEL, POOL_ZUSD_WZEL, "0"),
  "Likuiditas WZEL/ZUSD",
);

// Pool 3: WBTC/ZUSD (token-token) 10 / 1,000,000 (1 WBTC = 100,000 ZUSD).
const ammWbtc = await deploy(AMM_WASM, { token_a: wbtc, token_b: zusd }, "AMM WBTC/ZUSD");
ensureSuccess(await client.approveToken(wallet, wbtc, ammWbtc, POOL_WBTC), "Approve WBTC");
ensureSuccess(await client.approveToken(wallet, zusd, ammWbtc, POOL_ZUSD_WBTC), "Approve ZUSD pool WBTC");
ensureSuccess(
  await client.addLiquidityTokens(wallet, ammWbtc, POOL_WBTC, POOL_ZUSD_WBTC, "0"),
  "Likuiditas WBTC/ZUSD",
);

const config = {
  // Field lama untuk kompatibilitas wallet/settings lama.
  amm: ammZel,
  token: zusd,
  symbol: "ZUSD",
  tokens: {
    ZEL: { symbol: "ZEL", decimals: 9, native: true, logo: "wallet/icons/zel.svg" },
    ZUSD: { symbol: "ZUSD", decimals: 9, address: zusd, logo: "wallet/icons/zusd.svg" },
    WZEL: { symbol: "WZEL", decimals: 9, address: wzel, logo: "wallet/icons/wzel.svg" },
    WBTC: { symbol: "WBTC", decimals: 8, address: wbtc, logo: "wallet/icons/wbtc.svg" },
  },
  pools: [
    { id: "ZEL/ZUSD", amm: ammZel, base: "ZEL", quote: "ZUSD" },
    { id: "WZEL/ZUSD", amm: ammWzel, base: "WZEL", quote: "ZUSD" },
    { id: "WBTC/ZUSD", amm: ammWbtc, base: "WBTC", quote: "ZUSD" },
  ],
};
for (const pool of config.pools) {
  const info = await client.poolInfo(pool.amm);
  console.log(
    `Pool ${pool.id} siap: reserve ${info.return_json.reserve_a} / ` +
    `${info.return_json.reserve_b} base unit, LP ${info.return_json.total_lp}`,
  );
}
writeFileSync(CONFIG_OUT, JSON.stringify(config, null, 2));
console.log(`Config Swap tertulis di ${CONFIG_OUT}`);
