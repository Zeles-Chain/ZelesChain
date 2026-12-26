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
  ["faucet statis", `${STATIC}/faucet/`, "ZELES"],
  ["config", `${STATIC}/config.js`, "ZELES_CONFIG"],
  ["sdk js", `${STATIC}/sdk/index.js`, "ZelesClient"],
  ["ikon WBTC", `${STATIC}/wallet/icons/wbtc.svg`, "<svg"],
  ["ikon validator", `${STATIC}/explorer/icons/validator.svg`, "<svg"],
]) {
  const response = await fetch(url);
  assert.equal(response.status, 200, `${name} HTTP ${response.status}`);
  const text = await response.text();
  assert.ok(text.includes(marker), `${name} tidak mengandung ${marker}`);
  console.log(`frontend ${name}: HTTP 200 (${text.length} byte)`);
}
// Explorer: transaksi terbaru seluruh chain lewat GET /txs.
const txsResponse = await fetch(`${RPC}/txs?limit=5&offset=0`);
assert.equal(txsResponse.status, 200);
const txsData = await txsResponse.json();
assert.ok(Array.isArray(txsData.transactions));
console.log(`rpc /txs: ${txsData.transactions.length} transaksi terbaru, has_more=${txsData.has_more}`);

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

// On-chain faucet contract: a fresh zero-balance wallet gets fee dust
// from the relayer, signs `claim` itself, receives 10 ZEL, and a second
// claim inside the cooldown reverts on-chain with a clear message.
{
  const swapCfg = await (await fetch(`${STATIC}/swap-config.json`)).json();
  assert.ok(swapCfg.faucet, "swap-config.json harus berisi alamat faucet contract");
  const fresh = walletFromMnemonic(generateMnemonic());
  const before = await client.balance(fresh.address);
  assert.equal(BigInt(before.balance_base_units), 0n);
  const statusBefore = await client.faucetStatus(swapCfg.faucet, fresh.address);
  assert.equal(statusBefore.return_json.can_claim, true, JSON.stringify(statusBefore));
  assert.equal(statusBefore.return_json.claim_amount, parseZelAmount("10").toString());
  const dustResponse = await fetch(`${FAUCET}/api/claim-fee`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ address: fresh.address }),
  });
  const dust = await dustResponse.json();
  assert.equal(dustResponse.status, 200, JSON.stringify(dust));
  assert.equal(dust.needed, true, JSON.stringify(dust));
  console.log(`faucet fee dust: ${dust.amount_zel} ZEL tx=${dust.tx_id} untuk wallet saldo 0 ${fresh.address}`);
  const claimTx = await client.claimFaucet(fresh, swapCfg.faucet);
  assert.equal(claimTx.outcome?.status, "success", JSON.stringify(claimTx));
  const after = await client.balance(fresh.address);
  assert.ok(
    BigInt(after.balance_base_units) > parseZelAmount("10"),
    `saldo setelah claim kontrak ${after.balance_zel} ZEL`,
  );
  console.log(`faucet contract claim: tx=${claimTx.tx_id} height=${claimTx.height} saldo=${after.balance_zel} ZEL fee_charged=${claimTx.outcome.fee_charged} gas_used=${claimTx.outcome.gas_used}`);
  const statusAfter = await client.faucetStatus(swapCfg.faucet, fresh.address);
  assert.equal(statusAfter.return_json.can_claim, false);
  assert.ok(statusAfter.return_json.remaining_blocks > 0);
  const second = await client.claimFaucet(fresh, swapCfg.faucet);
  assert.equal(second.outcome?.status, "failed", JSON.stringify(second));
  assert.match(second.outcome.error, /Cooldown active/);
  console.log(`faucet contract claim kedua ditolak cooldown: "${second.outcome.error}"`);
}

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
const swapBack = await client.swapTokenForZelWithAllowance(
  wallet, swapConfig.amm, swapConfig.token, halfZusd, "0",
);
assert.equal(swapBack.outcome?.status, "success", JSON.stringify(swapBack));
assert.equal(
  await client.tokenAllowance(swapConfig.token, wallet.address, swapConfig.amm),
  0n,
  "sisa allowance setelah swap harus 0",
);
console.log(`swap balik ${halfZusd} base ZUSD -> ZEL final: tx=${swapBack.tx_id}`);

// Token WZEL/WBTC + pool dalam (ZEL/ZUSD, WZEL/ZUSD, WBTC/ZUSD).
assert.ok(swapConfig.tokens?.WZEL?.address && swapConfig.tokens?.WBTC?.address,
  JSON.stringify(swapConfig.tokens));
assert.equal(swapConfig.pools?.length, 3, JSON.stringify(swapConfig.pools));
const poolById = Object.fromEntries(swapConfig.pools.map((pool) => [pool.id, pool]));
for (const [id, minA, minB] of [
  ["ZEL/ZUSD", 999_000n * 10n ** 9n, 999_000n * 10n ** 9n],
  ["WZEL/ZUSD", 499_000n * 10n ** 9n, 499_000n * 10n ** 9n],
  ["WBTC/ZUSD", 9n * 10n ** 8n, 999_000n * 10n ** 9n],
]) {
  const info = await client.poolInfo(poolById[id].amm);
  assert.ok(BigInt(info.return_json.reserve_a) >= minA, `${id} reserve_a ${info.return_json.reserve_a}`);
  assert.ok(BigInt(info.return_json.reserve_b) >= minB, `${id} reserve_b ${info.return_json.reserve_b}`);
  console.log(`pool dalam ${id}: reserve ${info.return_json.reserve_a} / ${info.return_json.reserve_b} base`);
}
// Price impact swap 1,000 ZUSD di pool WBTC/ZUSD < 0.5% di luar fee 0.3%.
const wbtcQuote = await client.quotePool(poolById["WBTC/ZUSD"].amm, false, 1_000n * 10n ** 9n);
const wbtcOut = BigInt(wbtcQuote.return_json.amount_out);
assert.ok(wbtcOut > 992_000n && wbtcOut <= 997_000n, `quote WBTC ${wbtcOut}`);
console.log(`quote 1,000 ZUSD -> ${wbtcOut} base WBTC (price impact kecil)`);
// Wrap 2 ZEL -> WZEL, invariant cadangan == supply, unwrap 1 WZEL.
const wzelAddress = swapConfig.tokens.WZEL.address;
const wrap = await client.wrapZel(wallet, wzelAddress, "2");
assert.equal(wrap.outcome?.status, "success", JSON.stringify(wrap));
const wzelBalance = await client.tokenBalance(wzelAddress, wallet.address);
assert.equal(BigInt(wzelBalance.return_json.balance), 2n * 10n ** 9n);
const reserve = await client.viewContract(wzelAddress, "reserve", {});
assert.equal(reserve.return_json.reserve_zel, reserve.return_json.total_supply,
  JSON.stringify(reserve.return_json));
console.log(`wrap 2 ZEL -> WZEL final; cadangan WZEL ${reserve.return_json.reserve_zel} == supply`);
const unwrap = await client.unwrapZel(wallet, wzelAddress, 10n ** 9n);
assert.equal(unwrap.outcome?.status, "success", JSON.stringify(unwrap));
const wzelAfter = await client.tokenBalance(wzelAddress, wallet.address);
assert.equal(BigInt(wzelAfter.return_json.balance), 10n ** 9n);
console.log("unwrap 1 WZEL -> ZEL final");
// Swap WZEL -> ZUSD dan ZUSD -> WBTC lewat pool token-token.
const wzelSwap = await client.swapPoolWithAllowance(
  wallet, poolById["WZEL/ZUSD"].amm, true, 10n ** 9n, "0",
  { tokenInAddress: wzelAddress },
);
assert.equal(wzelSwap.outcome?.status, "success", JSON.stringify(wzelSwap));
console.log(`swap 1 WZEL -> ZUSD final: tx=${wzelSwap.tx_id}`);
const zusdNow = await client.tokenBalance(swapConfig.token, wallet.address);
const zusdForWbtc = BigInt(zusdNow.return_json.balance) / 2n;
const wbtcSwap = await client.swapPoolWithAllowance(
  wallet, poolById["WBTC/ZUSD"].amm, false, zusdForWbtc, "0",
  { tokenInAddress: swapConfig.token },
);
assert.equal(
  await client.tokenAllowance(swapConfig.token, wallet.address, poolById["WBTC/ZUSD"].amm),
  0n,
  "sisa allowance setelah swap token-token harus 0",
);
assert.equal(wbtcSwap.outcome?.status, "success", JSON.stringify(wbtcSwap));
const wbtcBalance = await client.tokenBalance(swapConfig.tokens.WBTC.address, wallet.address);
assert.ok(BigInt(wbtcBalance.return_json.balance) > 0n, JSON.stringify(wbtcBalance));
console.log(`swap ZUSD -> WBTC final: saldo WBTC ${wbtcBalance.return_json.balance} base`);

console.log("E2E FASE 4+5 LULUS");
