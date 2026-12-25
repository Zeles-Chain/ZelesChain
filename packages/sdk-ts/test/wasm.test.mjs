import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import test from "node:test";

import {
  DRAFT_TESTNET_CHAIN_ID,
  ZelesClient,
  addressFromPublicKeyHex,
  buildSignedTx,
  generateMnemonic,
  initWasm,
  isValidAddress,
  isWasmReady,
  signMessage,
  txId,
  validateMnemonic,
  verifySignature,
  walletFromMnemonic,
  walletFromSeedHex,
} from "../src/index.js";

// Test kripto WASM. CI menjalankan `npm test` TANPA build WASM, jadi bila
// artefak absen test ini skip dengan pesan jelas. Bila artefak ada (lokal,
// setelah `npm run build:wasm`), semua test di bawah wajib jalan.
const wasmArtifact = new URL("../wasm/zeles_wasm_bg.wasm", import.meta.url);
const glueArtifact = new URL("../wasm/zeles_wasm.js", import.meta.url);
const hasWasm = existsSync(wasmArtifact) && existsSync(glueArtifact);
const skip = hasWasm
  ? false
  : "artefak WASM belum dibangun; jalankan `npm run build:wasm` di packages/sdk-ts";

// TEST ONLY: vektor publik BIP39 entropy nol dan seed uji Rust. Jangan
// pernah dipakai untuk dana nyata.
const TEST_ONLY_PHRASE = `${"abandon ".repeat(23)}art`;
const TEST_ONLY_SEED_HEX = "07".repeat(32);
const TEST_ONLY_ADDRESS =
  "zel07afb83edaa5ccc8f51d38c9c3f4564cde9dc110d6ab089dfb42d4e3915c1cf6f400";

test("initWasm loads the Rust core", { skip }, async () => {
  await initWasm();
  assert.equal(isWasmReady(), true);
  await initWasm(); // idempoten
});

test("seed phrase test vector (entropy nol) is deterministic", { skip }, async () => {
  await initWasm();
  assert.equal(validateMnemonic(TEST_ONLY_PHRASE), true);
  assert.equal(validateMnemonic("abandon ".repeat(24).trim()), false);
  assert.equal(validateMnemonic("kata tidak ada di wordlist"), false);

  const wallet = walletFromMnemonic(TEST_ONLY_PHRASE);
  const restored = walletFromMnemonic(TEST_ONLY_PHRASE, { accountIndex: 0 });
  assert.equal(wallet.address, restored.address);
  assert.equal(wallet.seedHex, restored.seedHex);
  assert.equal(wallet.accountIndex, 0);
  assert.equal(isValidAddress(wallet.address), true);
  // Alamat vektor ini dilaporkan ke koordinator untuk verifikasi silang
  // dengan Rust.
  console.log(`alamat test vector seed phrase akun 0: ${wallet.address}`);

  const otherIndex = walletFromMnemonic(TEST_ONLY_PHRASE, { accountIndex: 1 });
  assert.notEqual(otherIndex.address, wallet.address);
  const otherPassphrase = walletFromMnemonic(TEST_ONLY_PHRASE, {
    passphrase: "rahasia-uji",
  });
  assert.notEqual(otherPassphrase.address, wallet.address);

  // Wallet dari seed hex hasil derivasi harus akun yang sama.
  const fromSeed = walletFromSeedHex(wallet.seedHex);
  assert.equal(fromSeed.address, wallet.address);
  assert.equal(fromSeed.publicKeyHex, wallet.publicKeyHex);
});

test("generateMnemonic makes a valid 24-word phrase", { skip }, async () => {
  await initWasm();
  const phrase = generateMnemonic();
  assert.equal(phrase.split(" ").length, 24);
  assert.equal(validateMnemonic(phrase), true);
  const wallet = walletFromMnemonic(phrase);
  assert.equal(isValidAddress(wallet.address), true);
});

test("walletFromSeedHex matches the Rust test vector", { skip }, async () => {
  await initWasm();
  const wallet = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  assert.equal(wallet.address, TEST_ONLY_ADDRESS);
  assert.equal(wallet.publicKeyHex.length, 1312 * 2);
  assert.equal(wallet.accountIndex, null);
  // Derivasi alamat JS murni harus identik dengan core Rust/WASM.
  assert.equal(addressFromPublicKeyHex(wallet.publicKeyHex), wallet.address);
});

test("signMessage / verifySignature roundtrip", { skip }, async () => {
  await initWasm();
  const wallet = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const message = new TextEncoder().encode("halo zeles");
  const signature = signMessage(wallet, message);
  assert.equal(signature.length, 2420 * 2);
  assert.equal(verifySignature(wallet.publicKeyHex, message, signature), true);
  assert.equal(
    verifySignature(wallet.publicKeyHex, "pesan lain", signature),
    false,
  );
  const tampered =
    signature.slice(0, 200) +
    (signature[200] === "0" ? "1" : "0") +
    signature.slice(201);
  assert.equal(verifySignature(wallet.publicKeyHex, message, tampered), false);
});

test("buildSignedTx is deterministic and matches RPC format", { skip }, async () => {
  await initWasm();
  const sender = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const recipient = walletFromSeedHex("09".repeat(32)); // TEST ONLY
  const params = {
    chainId: DRAFT_TESTNET_CHAIN_ID,
    kind: "transfer",
    to: recipient.address,
    amountBaseUnits: 1000n,
    feeBaseUnits: 10n,
    nonce: 0,
  };
  const txA = buildSignedTx(sender, params);
  const txB = buildSignedTx(sender, params);
  assert.deepEqual(txA, txB, "signing ML-DSA-44 deterministik");
  assert.equal(txA.chain_id, DRAFT_TESTNET_CHAIN_ID);
  assert.equal(txA.kind, "transfer");
  assert.equal(txA.from, TEST_ONLY_ADDRESS);
  assert.equal(txA.to, recipient.address);
  assert.equal(txA.amount, "1000");
  assert.equal(txA.fee, "10");
  assert.equal(txA.nonce, 0);
  assert.equal(txA.public_key, sender.publicKeyHex);
  assert.equal(txA.signature.length, 2420 * 2);
  assert.equal("contract_code" in txA, false);
  assert.equal("gas_limit" in txA, false);

  const id = txId(txA);
  assert.match(id, /^[0-9a-f]{64}$/);
  assert.equal(txId(txB), id);
  console.log(`tx_id test vector transfer: ${id}`);

  // Mengubah amount setelah sign mengubah tx_id (payload ikut amount).
  assert.notEqual(txId({ ...txA, amount: "2000" }), id);
});

test("buildSignedTx contract fields only when provided", { skip }, async () => {
  await initWasm();
  const sender = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const deploy = buildSignedTx(sender, {
    chainId: DRAFT_TESTNET_CHAIN_ID,
    kind: "deploy_contract",
    amountBaseUnits: 0n,
    feeBaseUnits: 2_001_000n,
    nonce: 1,
    contractCodeHex: "0061736d01000000", // header WASM kosong, TEST ONLY
    contractArgsHex: "7b7d", // "{}"
    gasLimit: 2_000_000,
  });
  assert.equal(deploy.to, sender.address);
  assert.equal(deploy.contract_code, "0061736d01000000");
  assert.equal(deploy.contract_args, "7b7d");
  assert.equal(deploy.gas_limit, 2_000_000);
  assert.equal("method" in deploy, false);
  assert.match(txId(deploy), /^[0-9a-f]{64}$/);
});

test("client transfer signs locally, retries nonce, waits final", { skip }, async () => {
  await initWasm();
  const sender = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const recipient = walletFromSeedHex("09".repeat(32)); // TEST ONLY
  const submitted = [];
  let submitAttempts = 0;
  let acceptedTxId = null;
  const fetchImpl = async (url, init) => {
    const path = url.replace("http://node.test", "");
    const reply = (status, body) => ({
      ok: status >= 200 && status < 300,
      status,
      text: async () => JSON.stringify(body),
    });
    if (path === "/health") {
      return reply(200, { status: "ok", chain_id: DRAFT_TESTNET_CHAIN_ID });
    }
    if (path === `/balance/${sender.address}`) {
      return reply(200, { address: sender.address, nonce: 4 });
    }
    if (path === "/tx" && init.method === "POST") {
      submitAttempts += 1;
      const tx = JSON.parse(init.body);
      submitted.push(tx);
      if (submitAttempts === 1) {
        return reply(400, { error: "nonce tidak cocok: diharapkan 5" });
      }
      acceptedTxId = txId(tx);
      return reply(202, { tx_id: acceptedTxId, status: "pending" });
    }
    if (path.startsWith("/tx/")) {
      if (path.slice(4) !== acceptedTxId) {
        return reply(404, { error: "transaksi tidak ditemukan" });
      }
      return reply(200, {
        tx_id: path.slice(4),
        height: 9,
        block_hash: "beef",
        tx: submitted.at(-1),
        outcome: null,
      });
    }
    return reply(404, { error: `endpoint tidak ditemukan: ${path}` });
  };
  const client = new ZelesClient("http://node.test", { fetch: fetchImpl });
  const result = await client.transfer(sender, recipient.address, "1.5");
  assert.equal(submitAttempts, 2, "retry sekali karena error nonce");
  const tx = submitted.at(-1);
  assert.equal(tx.kind, "transfer");
  assert.equal(tx.chain_id, DRAFT_TESTNET_CHAIN_ID);
  assert.equal(tx.amount, "1500000000");
  assert.equal(tx.fee, "1000000", "fee default 0.001 ZEL");
  assert.equal(tx.nonce, 4);
  assert.equal(tx.signature.length, 2420 * 2);
  assert.deepEqual(result, {
    tx_id: txId(tx),
    status: "final",
    height: 9,
    block_hash: "beef",
    outcome: null,
  });
});

// --- Timeout submit ambigu & allowance residual ---

function ambiguousFetchMock(sender, behavior) {
  const state = { posts: [], balanceCalls: 0, accepted: false };
  const fetchImpl = async (url, init) => {
    const path = url.replace("http://node.test", "");
    const reply = (status, body) => ({
      ok: status >= 200 && status < 300,
      status,
      text: async () => JSON.stringify(body),
    });
    if (path === "/health") {
      return reply(200, { status: "ok", chain_id: DRAFT_TESTNET_CHAIN_ID });
    }
    if (path === `/balance/${sender.address}`) {
      state.balanceCalls += 1;
      return reply(200, { address: sender.address, nonce: 4 });
    }
    if (path === "/tx" && init.method === "POST") {
      state.posts.push(init.body);
      return behavior.onPost(state, reply);
    }
    if (path.startsWith("/tx/")) {
      if (behavior.isFinal(state)) {
        return reply(200, {
          tx_id: path.slice(4),
          height: 11,
          block_hash: "beef",
          tx: JSON.parse(state.posts[0]),
          outcome: null,
        });
      }
      return reply(404, { error: "transaksi tidak ditemukan" });
    }
    return reply(404, { error: `endpoint tidak ditemukan: ${path}` });
  };
  return { state, fetchImpl };
}

const fastClient = (fetchImpl) =>
  new ZelesClient("http://node.test", {
    fetch: fetchImpl,
    submitConfirmTimeoutMs: 40,
    waitFinalTimeoutMs: 200,
    pollIntervalMs: 5,
  });

test("ambiguous submit timeout: status checked, no resubmit when final", { skip }, async () => {
  await initWasm();
  const sender = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const recipient = walletFromSeedHex("09".repeat(32)); // TEST ONLY
  const { state, fetchImpl } = ambiguousFetchMock(sender, {
    // Respons submit hilang (timeout) padahal tx diterima & final.
    onPost: () => { throw new Error("The operation was aborted due to timeout"); },
    isFinal: () => true,
  });
  const result = await fastClient(fetchImpl).transfer(sender, recipient.address, "1");
  assert.equal(result.status, "final");
  assert.equal(result.height, 11);
  assert.equal(state.posts.length, 1, "tidak ada kiriman kedua");
  assert.equal(state.balanceCalls, 1, "nonce tidak diambil ulang");
});

test("ambiguous submit timeout: identical tx resubmitted, never rebuilt", { skip }, async () => {
  await initWasm();
  const sender = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const recipient = walletFromSeedHex("09".repeat(32)); // TEST ONLY
  const { state, fetchImpl } = ambiguousFetchMock(sender, {
    onPost: (st, reply) => {
      if (st.posts.length === 1) throw new Error("network timeout");
      st.accepted = true;
      return reply(202, { tx_id: txId(JSON.parse(st.posts[0])), status: "pending" });
    },
    isFinal: (st) => st.accepted,
  });
  const result = await fastClient(fetchImpl).transfer(sender, recipient.address, "1");
  assert.equal(result.status, "final");
  assert.equal(state.posts.length, 2);
  assert.equal(state.posts[0], state.posts[1], "kiriman kedua identik persis (tx_id/nonce sama)");
  assert.equal(state.balanceCalls, 1, "tidak membangun ulang dengan nonce baru");
});

test("ambiguous submit never confirmed: error carries tx_id, no nonce rebuild", { skip }, async () => {
  await initWasm();
  const sender = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const recipient = walletFromSeedHex("09".repeat(32)); // TEST ONLY
  const { state, fetchImpl } = ambiguousFetchMock(sender, {
    onPost: () => { throw new Error("network timeout"); },
    isFinal: () => false,
  });
  await assert.rejects(
    () => fastClient(fetchImpl).transfer(sender, recipient.address, "1"),
    (error) => {
      assert.equal(error.ambiguous, true);
      assert.equal(error.tx_id, txId(JSON.parse(state.posts[0])));
      assert.match(error.message, /tidak pasti/);
      return true;
    },
  );
  assert.equal(state.posts.length, 2, "hanya kiriman asli + identik");
  assert.equal(state.posts[0], state.posts[1]);
  assert.equal(state.balanceCalls, 1);
});

test("unjail signs kind unjail to self with zero amount", { skip }, async () => {
  await initWasm();
  const validator = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const { state, fetchImpl } = ambiguousFetchMock(validator, {
    onPost: (st, reply) => {
      st.accepted = true;
      return reply(202, { tx_id: txId(JSON.parse(st.posts[0])), status: "pending" });
    },
    isFinal: (st) => st.accepted,
  });
  const result = await fastClient(fetchImpl).unjail(validator);
  assert.equal(result.status, "final");
  const tx = JSON.parse(state.posts[0]);
  assert.equal(tx.kind, "unjail");
  assert.equal(tx.from, validator.address);
  assert.equal(tx.to, validator.address);
  assert.equal(tx.amount, "0");
});

test("withExactAllowance resets residual allowance when operation fails", { skip }, async () => {
  await initWasm();
  const wallet = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const client = new ZelesClient("http://node.test", {
    fetch: async () => { throw new Error("fetch tidak boleh dipakai di test ini"); },
  });
  const calls = [];
  client.approveToken = async (_w, token, spender, amount) => {
    calls.push(["approve", token, spender, String(amount)]);
    return { tx_id: "a", status: "final", outcome: { status: "success" } };
  };
  client.tokenAllowance = async () => 500n; // sisa penuh: swap gagal menarik
  client.resetAllowance = async (_w, token, spender) => {
    calls.push(["reset", token, spender]);
    return { tx_id: "b", status: "final", outcome: { status: "success" } };
  };
  await assert.rejects(
    () =>
      client.withExactAllowance(
        wallet,
        [{ token: "zel-token", spender: "zel-pool", amountBaseUnits: 500n }],
        async () => { throw new Error("swap gagal: slippage"); },
      ),
    /swap gagal: slippage/,
  );
  assert.deepEqual(calls, [
    ["approve", "zel-token", "zel-pool", "500"],
    ["reset", "zel-token", "zel-pool"],
  ]);
});

test("withExactAllowance leaves zero residual untouched on success", { skip }, async () => {
  await initWasm();
  const wallet = walletFromSeedHex(TEST_ONLY_SEED_HEX);
  const client = new ZelesClient("http://node.test", {
    fetch: async () => { throw new Error("fetch tidak boleh dipakai di test ini"); },
  });
  let resets = 0;
  client.approveToken = async () => ({
    tx_id: "a", status: "final", outcome: { status: "success" },
  });
  client.tokenAllowance = async () => 0n; // pool menarik persis amount
  client.resetAllowance = async () => { resets += 1; };
  const result = await client.withExactAllowance(
    wallet,
    [{ token: "zel-token", spender: "zel-pool", amountBaseUnits: 500n }],
    async () => ({ tx_id: "swap", status: "final", outcome: { status: "success" } }),
  );
  assert.equal(result.tx_id, "swap");
  assert.equal(resets, 0);
});
