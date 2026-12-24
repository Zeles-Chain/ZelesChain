import assert from "node:assert/strict";
import test from "node:test";

import {
  ADDRESS_LEN,
  TOTAL_SUPPLY_ZEL,
  isValidAddress,
  sha3_256,
} from "../src/index.ts";

// Alamat test vector dari seed uji publik di crate Rust. TEST ONLY —
// jangan pernah dipakai untuk dana nyata.
const TEST_ONLY_ADDRESS =
  "zel07afb83edaa5ccc8f51d38c9c3f4564cde9dc110d6ab089dfb42d4e3915c1cf6f400";

function hex(bytes) {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join(
    "",
  );
}

test("sha3_256 matches known vectors", () => {
  assert.equal(
    hex(sha3_256(new Uint8Array())),
    "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a",
  );
  assert.equal(
    hex(sha3_256(new TextEncoder().encode("abc"))),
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
});

test("locked supply is one billion ZEL", () => {
  assert.equal(TOTAL_SUPPLY_ZEL, 1_000_000_000);
});
