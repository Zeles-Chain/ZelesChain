// Deploy the on-chain ZELES faucet contract and fund it, without
// touching genesis. Idempotent: if the config already names a faucet
// contract that answers `status` on this chain, it is reused (and
// topped up only when FAUCET_FUND_ZEL is set and the balance is below
// the claim amount). The faucet address is merged into the config JSON
// as `faucet` so the wallet, faucet page, and fee relayer share it.
//
// Env:
//   ZELES_RPC          default http://127.0.0.1:26657
//   FAUCET_KEY_FILE    .sk file of the funding/owner account (required)
//   FAUCET_WASM        default examples/faucet/target/.../faucet.wasm
//   FAUCET_FUND_ZEL    initial funding attached to deploy (default 100000)
//   FAUCET_CLAIM_ZEL   claim amount (default 10)
//   FAUCET_COOLDOWN_BLOCKS  cooldown in blocks (default 60, ~60 seconds)
//   SWAP_CONFIG_OUT    config JSON to merge `faucet` into
//                      (default swap-config.json)
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import * as sdk from "../packages/sdk-ts/src/index.js";

const RPC = process.env.ZELES_RPC || "http://127.0.0.1:26657";
const KEY_FILE = process.env.FAUCET_KEY_FILE;
const FAUCET_WASM = process.env.FAUCET_WASM
  || "examples/faucet/target/wasm32-unknown-unknown/release/faucet.wasm";
const FUND_ZEL = process.env.FAUCET_FUND_ZEL || "100000";
const CLAIM_ZEL = process.env.FAUCET_CLAIM_ZEL || "10";
const COOLDOWN_BLOCKS = Number(process.env.FAUCET_COOLDOWN_BLOCKS || 60);
const CONFIG_OUT = process.env.SWAP_CONFIG_OUT || "swap-config.json";

if (!KEY_FILE) {
  console.error("FAUCET_KEY_FILE wajib diisi");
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

async function liveStatus(address) {
  if (!address || !sdk.isValidAddress(address)) return null;
  try {
    const info = await client.faucetStatus(address);
    return info?.return_json ?? null;
  } catch {
    return null;
  }
}

let config = {};
if (existsSync(CONFIG_OUT)) {
  try {
    config = JSON.parse(readFileSync(CONFIG_OUT, "utf8"));
  } catch {
    console.log(`Config ${CONFIG_OUT} tidak valid; mulai dari config kosong.`);
  }
}

let faucet = config.faucet;
let status = await liveStatus(faucet);
if (status) {
  console.log(`Faucet contract sudah ada: ${faucet}`);
} else {
  const claimBase = sdk.parseZelAmount(CLAIM_ZEL).toString();
  console.log(
    `Deploy faucet contract (claim ${CLAIM_ZEL} ZEL, cooldown ` +
    `${COOLDOWN_BLOCKS} blocks, fund ${FUND_ZEL} ZEL) dari ${wallet.address}…`,
  );
  const result = ensureSuccess(
    await client.deployContract(
      wallet,
      new Uint8Array(readFileSync(FAUCET_WASM)),
      { claim_amount: claimBase, cooldown_blocks: COOLDOWN_BLOCKS },
      { attachedZelStr: FUND_ZEL, gasLimit: 5_000_000 },
    ),
    "Deploy faucet",
  );
  faucet = result.outcome.contract_address;
  console.log(`Faucet contract: ${faucet} (tx ${result.tx_id}, height ${result.height})`);
  status = await liveStatus(faucet);
}

// Top up an existing-but-empty faucet so a drained contract recovers by
// re-running this script; a healthy balance is left untouched.
if (status && BigInt(status.balance) < BigInt(status.claim_amount)) {
  console.log(`Saldo faucet ${status.balance} base unit di bawah claim amount; top up ${FUND_ZEL} ZEL…`);
  ensureSuccess(
    await client.callContract(wallet, faucet, "fund", {}, {
      attachedZelStr: FUND_ZEL,
      gasLimit: 1_000_000,
    }),
    "Fund faucet",
  );
  status = await liveStatus(faucet);
}

config.faucet = faucet;
writeFileSync(CONFIG_OUT, `${JSON.stringify(config, null, 2)}\n`);
console.log(`Config tertulis di ${CONFIG_OUT} (faucet: ${faucet})`);
if (status) {
  console.log(
    `Status: balance ${sdk.formatZelAmount(BigInt(status.balance))} ZEL, ` +
    `claim ${sdk.formatZelAmount(BigInt(status.claim_amount))} ZEL, ` +
    `cooldown ${status.cooldown_blocks} blocks, height ${status.block_height}`,
  );
}
