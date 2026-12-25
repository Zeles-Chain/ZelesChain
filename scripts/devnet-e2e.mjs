#!/usr/bin/env node
// Bukti end-to-end Fase 4+5 terhadap devnet lokal yang sedang berjalan
// (./scripts/devnet.sh). Memakai SDK TypeScript + core WASM yang sama
// dengan web wallet: buat wallet dari seed phrase, klaim faucet,
// transfer final, riwayat, deploy/call/view counter, cek frontend.
//
// Env: ZELES_RPC (default http://127.0.0.1:26657),
//      ZELES_FAUCET (default http://127.0.0.1:18081),
//      ZELES_STATIC (default http://127.0.0.1:18080)
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const sdk = await import(path.join(root, "packages/sdk-ts/src/index.js"));
const {
  ZelesClient,
  initWasm,
  generateMnemonic,
  validateMnemonic,
  walletFromMnemonic,
  parseZelAmount,
} = sdk;

const RPC = process.env.ZELES_RPC || "http://127.0.0.1:26657";
const FAUCET = process.env.ZELES_FAUCET || "http://127.0.0.1:18081";
const STATIC = process.env.ZELES_STATIC || "http://127.0.0.1:18080";

await initWasm();
const client = new ZelesClient(RPC);

const network = await client.network();
console.log(`network: ${network.chain_id} height=${network.latest_height} validator aktif=${network.validators_active}/${network.validators_total}`);
assert.equal(network.chain_id, "zeles-testnet-1");
assert.ok(network.validators_active >= 3);

for (const [name, url, marker] of [
  ["halaman awal", `${STATIC}/`, "ZELES"],
  ["wallet", `${STATIC}/wallet/`, "ZELES"],
  ["explorer", `${STATIC}/explorer/`, "ZELES"],
  ["faucet", `${FAUCET}/`, "ZELES"],
  ["sdk js", `${STATIC}/sdk/index.js`, "ZelesClient"],
]) {
  const response = await fetch(url);
  assert.equal(response.status, 200, `${name} HTTP ${response.status}`);
  const text = await response.text();
  assert.ok(text.includes(marker), `${name} tidak mengandung ${marker}`);
  console.log(`frontend ${name}: HTTP 200 (${text.length} byte)`);
}
const wasmResponse = await fetch(`${STATIC}/wasm/zeles_wasm_bg.wasm`);
assert.equal(wasmResponse.status, 200);
console.log(`frontend wasm core: HTTP 200 (${(await wasmResponse.arrayBuffer()).byteLength} byte)`);

// Wallet baru dari seed phrase 24 kata (acak, hanya untuk e2e lokal).
const phrase = generateMnemonic();
assert.equal(phrase.split(" ").length, 24);
assert.equal(validateMnemonic(phrase), true);
const wallet = walletFromMnemonic(phrase);
const restored = walletFromMnemonic(phrase);
assert.equal(restored.address, wallet.address);
console.log(`wallet e2e: ${wallet.address} (restore seed phrase alamat sama)`);

const claimResponse = await fetch(`${FAUCET}/api/claim`, {
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify({ address: wallet.address }),
});
const claim = await claimResponse.json();
assert.equal(claimResponse.status, 200, JSON.stringify(claim));
console.log(`faucet klaim: ${claim.amount_zel} ZEL tx=${claim.tx_id} height=${claim.height}`);

const balance = await client.balance(wallet.address);
console.log(`saldo setelah faucet: ${balance.balance_zel} ZEL nonce=${balance.nonce}`);
assert.ok(BigInt(balance.balance_base_units) >= parseZelAmount("10"));

const recipient = walletFromMnemonic(generateMnemonic());
const transfer = await client.transfer(wallet, recipient.address, "1.25");
console.log(`transfer SDK TS final: tx=${transfer.tx_id} height=${transfer.height}`);
const recipientBalance = await client.balance(recipient.address);
assert.equal(recipientBalance.balance_zel, "1.25");

const history = await client.addressTxs(wallet.address, { limit: 10 });
assert.ok(history.total >= 2, `riwayat ${history.total}`);
console.log(`riwayat alamat: ${history.total} transaksi`);

const blocks = await client.blocks({ limit: 5 });
assert.ok(blocks.blocks.length >= 1);
console.log(`blocks terbaru: height ${blocks.blocks[0].height}, tx_count=${blocks.blocks[0].tx_count}`);

const counterPath = path.join(
  root,
  "examples/hello-counter/target/wasm32-unknown-unknown/release/hello_counter.wasm",
);
const code = await readFile(counterPath);
const deploy = await client.deployContract(wallet, code, { initial: 41 });
const contractAddress = deploy.outcome?.contract_address;
assert.ok(contractAddress, JSON.stringify(deploy));
console.log(`deploy counter: ${contractAddress} height=${deploy.height}`);
const call = await client.callContract(wallet, contractAddress, "increment", {});
assert.equal(call.outcome?.status, "success", JSON.stringify(call));
const view = await client.viewContract(contractAddress, "get", {});
assert.equal(view.return_json?.value, 42, JSON.stringify(view));
console.log("call increment + view get: counter = 42");

const validators = await client.validators();
const validator = validators.validators.find((v) => !v.jailed);
const delegate = await client.delegate(wallet, validator.address, "2");
console.log(`delegate 2 ZEL final: tx=${delegate.tx_id} height=${delegate.height}`);
const staking = await client.staking(wallet.address);
assert.ok(staking.delegations.length >= 1);
console.log(`staking tercatat: ${staking.delegations.length} delegasi, pending reward ${staking.pending_reward_zel} ZEL`);

// Swap ZEL ⇄ ZUSD lewat pool yang di-seed devnet.sh.
const swapConfigResponse = await fetch(`${STATIC}/swap-config.json`);
assert.equal(swapConfigResponse.status, 200, "swap-config.json harus tersaji");
const swapConfig = await swapConfigResponse.json();
assert.ok(swapConfig.amm && swapConfig.token, JSON.stringify(swapConfig));
const pool = await client.poolInfo(swapConfig.amm);
assert.ok(BigInt(pool.return_json.reserve_zel) > 0n, JSON.stringify(pool));
console.log(`pool Swap: AMM ${swapConfig.amm} reserve ${pool.return_json.reserve_zel} ZEL base / ${pool.return_json.reserve_token} ZUSD base`);
const quote = await client.quoteSwap(swapConfig.amm, true, parseZelAmount("1"));
assert.ok(BigInt(quote.return_json.amount_out) > 0n, JSON.stringify(quote));
console.log(`quote 1 ZEL -> ${quote.return_json.amount_out} base ZUSD`);
const swap = await client.swapZelForToken(wallet, swapConfig.amm, "1", "0");
assert.equal(swap.outcome?.status, "success", JSON.stringify(swap));
const zusd = await client.tokenBalance(swapConfig.token, wallet.address);
assert.ok(BigInt(zusd.return_json.balance) > 0n, JSON.stringify(zusd));
console.log(`swap 1 ZEL final: saldo ZUSD ${zusd.return_json.balance} base`);
const halfZusd = BigInt(zusd.return_json.balance) / 2n;
const approve = await client.approveToken(wallet, swapConfig.token, swapConfig.amm, halfZusd);
assert.equal(approve.outcome?.status, "success", JSON.stringify(approve));
const swapBack = await client.swapTokenForZel(wallet, swapConfig.amm, halfZusd, "0");
assert.equal(swapBack.outcome?.status, "success", JSON.stringify(swapBack));
console.log(`swap balik ${halfZusd} base ZUSD -> ZEL final: tx=${swapBack.tx_id}`);

console.log("E2E FASE 4+5 LULUS");
