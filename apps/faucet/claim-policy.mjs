// Kebijakan klaim faucet ZELES (murni, dapat dites tanpa server).
//
// Dua tingkat klaim:
// - publik: jumlah kecil untuk semua orang (captcha bila aktif).
// - developer: jumlah lebih besar untuk alamat di allowlist operator
//   atau pemegang kode undangan. Cocok lingkaran kecil; dapat diganti
//   OAuth nanti tanpa mengubah bentuk API klaim.
import { createHash, timingSafeEqual } from "node:crypto";

/** Memecah env daftar dipisah koma menjadi array bersih. */
export function parseList(raw) {
  if (!raw) return [];
  return String(raw)
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);
}

function sha256(text) {
  return createHash("sha256").update(String(text)).digest();
}

/** Perbandingan kode undangan tahan timing (hash dulu, lalu banding). */
export function inviteCodeValid(code, inviteCodes) {
  if (!code || !inviteCodes?.length) return false;
  const candidate = sha256(code);
  return inviteCodes.some((known) => timingSafeEqual(candidate, sha256(known)));
}

/**
 * Menentukan tingkat klaim.
 * @returns {{tier: "public"|"developer", amountZel: string, maxBalanceZel: string}}
 */
export function claimTier({ address, inviteCode, devAddresses, inviteCodes, amountZel, devAmountZel, maxBalanceZel, devMaxBalanceZel }) {
  const isDev =
    (devAddresses || []).includes(address) ||
    inviteCodeValid(inviteCode, inviteCodes || []);
  if (isDev) {
    return { tier: "developer", amountZel: devAmountZel, maxBalanceZel: devMaxBalanceZel };
  }
  return { tier: "public", amountZel, maxBalanceZel };
}

/**
 * Fee-dust relayer policy for on-chain faucet claims. A zero-balance
 * wallet cannot pay the claim transaction fee upfront, so the service
 * may send a tiny dust amount — but only when the faucet contract view
 * says the address can claim now, the contract can pay the claim, and
 * the address does not already hold enough ZEL for the max claim fee.
 * The contract remains the only authority on claim eligibility.
 *
 * All amounts are BigInt base units.
 * @returns {{action: "send"|"not_needed"|"cooldown"|"empty", remainingBlocks?: number}}
 */
export function feeDustDecision({ canClaim, remainingBlocks, contractBalanceBase, claimAmountBase, recipientBalanceBase, maxFeeBase }) {
  if (!canClaim) {
    return { action: "cooldown", remainingBlocks: Number(remainingBlocks) || 0 };
  }
  if (contractBalanceBase < claimAmountBase) {
    return { action: "empty" };
  }
  if (recipientBalanceBase >= maxFeeBase) {
    return { action: "not_needed" };
  }
  return { action: "send" };
}

/** Mode developer aktif bila operator mengisi allowlist atau kode. */
export function devModeEnabled({ devAddresses, inviteCodes }) {
  return Boolean(devAddresses?.length || inviteCodes?.length);
}
