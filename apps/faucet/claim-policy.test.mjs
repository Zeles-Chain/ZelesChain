import { test } from "node:test";
import assert from "node:assert/strict";
import { parseList, inviteCodeValid, claimTier, devModeEnabled, feeDustDecision } from "./claim-policy.mjs";

const base = {
  amountZel: "10",
  devAmountZel: "100",
  maxBalanceZel: "50",
  devMaxBalanceZel: "500",
  devAddresses: ["zeldev"],
  inviteCodes: ["kode-rahasia"],
};

test("parseList membersihkan daftar env", () => {
  assert.deepEqual(parseList(" a, b ,,c "), ["a", "b", "c"]);
  assert.deepEqual(parseList(""), []);
  assert.deepEqual(parseList(undefined), []);
});

test("klaim publik untuk alamat biasa", () => {
  const tier = claimTier({ ...base, address: "zelbiasa" });
  assert.equal(tier.tier, "public");
  assert.equal(tier.amountZel, "10");
  assert.equal(tier.maxBalanceZel, "50");
});

test("allowlist alamat mendapat tingkat developer", () => {
  const tier = claimTier({ ...base, address: "zeldev" });
  assert.equal(tier.tier, "developer");
  assert.equal(tier.amountZel, "100");
});

test("kode undangan valid mendapat tingkat developer, yang salah tidak", () => {
  assert.equal(claimTier({ ...base, address: "zelx", inviteCode: "kode-rahasia" }).tier, "developer");
  assert.equal(claimTier({ ...base, address: "zelx", inviteCode: "salah" }).tier, "public");
  assert.equal(inviteCodeValid("", ["kode-rahasia"]), false);
  assert.equal(inviteCodeValid("kode-rahasia", []), false);
});

test("devModeEnabled mengikuti konfigurasi operator", () => {
  assert.equal(devModeEnabled({ devAddresses: [], inviteCodes: [] }), false);
  assert.equal(devModeEnabled({ devAddresses: ["zeldev"], inviteCodes: [] }), true);
  assert.equal(devModeEnabled({ devAddresses: [], inviteCodes: ["x"] }), true);
});

test("feeDustDecision: zero-balance wallet that can claim gets dust", () => {
  const base = {
    canClaim: true,
    remainingBlocks: 0,
    contractBalanceBase: 100_000n * 1_000_000_000n,
    claimAmountBase: 10n * 1_000_000_000n,
    recipientBalanceBase: 0n,
    maxFeeBase: 1_001_000n,
  };
  assert.equal(feeDustDecision(base).action, "send");
  assert.equal(
    feeDustDecision({ ...base, recipientBalanceBase: 1_001_000n }).action,
    "not_needed",
  );
  assert.deepEqual(
    feeDustDecision({ ...base, canClaim: false, remainingBlocks: 42 }),
    { action: "cooldown", remainingBlocks: 42 },
  );
  assert.equal(
    feeDustDecision({ ...base, contractBalanceBase: 1n }).action,
    "empty",
  );
});
