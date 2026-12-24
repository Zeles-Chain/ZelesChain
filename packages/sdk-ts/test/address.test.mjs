import assert from "node:assert/strict";
import test from "node:test";

import {
  ADDRESS_LEN,
  DRAFT_DEFAULT_FEE_ZEL,
  DRAFT_DEFAULT_GAS_LIMIT,
  TOTAL_SUPPLY_ZEL,
  addressFromDigest,
  bytesToHex,
  contractMaxFeeBaseUnits,
  formatZelAmount,
  generateMnemonic,
  hexToBytes,
  isValidAddress,
  isWasmReady,
  parseZelAmount,
  sha3_256,
} from "../src/index.js";

// Alamat test vector dari seed uji publik di crate Rust. TEST ONLY —
// jangan pernah dipakai untuk dana nyata.
const TEST_ONLY_ADDRESS =
  "zel07afb83edaa5ccc8f51d38c9c3f4564cde9dc110d6ab089dfb42d4e3915c1cf6f400";

test("sha3_256 matches known vectors", () => {
  assert.equal(
    bytesToHex(sha3_256(new Uint8Array())),
    "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a",
  );
  assert.equal(
    bytesToHex(sha3_256(new TextEncoder().encode("abc"))),
    "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532",
  );
});

test("accepts the Rust test-vector address with valid checksum", () => {
  assert.equal(TEST_ONLY_ADDRESS.length, ADDRESS_LEN);
  assert.equal(isValidAddress(TEST_ONLY_ADDRESS), true);
});

test("rejects a corrupted checksum", () => {
  const corrupted =
    TEST_ONLY_ADDRESS.slice(0, -1) +
    (TEST_ONLY_ADDRESS.endsWith("0") ? "1" : "0");
  assert.equal(isValidAddress(corrupted), false);
});

test("rejects wrong prefix, length, and non-hex characters", () => {
  assert.equal(isValidAddress(`abc${"0".repeat(68)}`), false);
  assert.equal(isValidAddress("zel1234"), false);
  assert.equal(isValidAddress(`zel${"0".repeat(67)}g`), false);
  assert.equal(isValidAddress(`zel${"A".repeat(68)}`), false);
  assert.equal(isValidAddress(null), false);
  assert.equal(isValidAddress(undefined), false);
});

test("locked supply is one billion ZEL", () => {
  assert.equal(TOTAL_SUPPLY_ZEL, 1_000_000_000);
});

test("addressFromDigest roundtrips and validates", () => {
  const digest = bytesToHex(sha3_256(new TextEncoder().encode("zeles")));
  const address = addressFromDigest(digest);
  assert.equal(isValidAddress(address), true);
  assert.throws(() => addressFromDigest("abcd"), /32 byte/);
});

test("hex helpers roundtrip and reject garbage", () => {
  assert.equal(bytesToHex(hexToBytes("00ff10")), "00ff10");
  assert.equal(bytesToHex(hexToBytes("0x00FF10")), "00ff10");
  assert.throws(() => hexToBytes("xyz"), /hex/);
  assert.throws(() => hexToBytes("abc"), /hex/);
});

test("parseZelAmount mirrors the Rust semantics", () => {
  assert.equal(parseZelAmount("0"), 0n);
  assert.equal(parseZelAmount("1"), 1_000_000_000n);
  assert.equal(parseZelAmount("12.5"), 12_500_000_000n);
  assert.equal(parseZelAmount("0.000000001"), 1n);
  assert.equal(parseZelAmount(DRAFT_DEFAULT_FEE_ZEL), 1_000_000n);
  assert.equal(parseZelAmount(" 2.25 "), 2_250_000_000n);
});

test("parseZelAmount rejects negative, excess decimals, overflow", () => {
  assert.throws(() => parseZelAmount("-1"), /bertanda/);
  assert.throws(() => parseZelAmount("+1"), /bertanda/);
  assert.throws(() => parseZelAmount(""), /kosong/);
  assert.throws(() => parseZelAmount("1.0000000001"), /desimal/);
  assert.throws(() => parseZelAmount("abc"), /tidak valid/);
  assert.throws(() => parseZelAmount("1.2.3"), /tidak valid/);
  assert.throws(
    () => parseZelAmount("999999999999999999999999999999999999999"),
    /overflow/,
  );
});

test("formatZelAmount trims trailing zeros", () => {
  assert.equal(formatZelAmount(12_500_000_000n), "12.5");
  assert.equal(formatZelAmount(1n), "0.000000001");
  assert.equal(formatZelAmount(1_000_000_000n), "1");
  assert.equal(formatZelAmount(0n), "0");
  assert.equal(formatZelAmount(parseZelAmount("123.456")), "123.456");
  assert.throws(() => formatZelAmount(-1n), /negatif/);
});

test("contractMaxFeeBaseUnits is 1000 + gas", () => {
  assert.equal(contractMaxFeeBaseUnits(0), 1000n);
  assert.equal(
    contractMaxFeeBaseUnits(DRAFT_DEFAULT_GAS_LIMIT),
    1000n + BigInt(DRAFT_DEFAULT_GAS_LIMIT),
  );
  assert.throws(() => contractMaxFeeBaseUnits(-1), /negatif/);
});

test("crypto functions throw a clear error before initWasm", () => {
  // File test ini sengaja tidak memanggil initWasm: fungsi non-kripto di
  // atas harus jalan tanpa artefak WASM (mis. di CI), sedangkan fungsi
  // kripto melempar error Bahasa Indonesia yang menyuruh build:wasm.
  assert.equal(isWasmReady(), false);
  assert.throws(() => generateMnemonic(), /initWasm|build:wasm/);
});
