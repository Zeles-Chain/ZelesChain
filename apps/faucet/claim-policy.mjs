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

/** Mode developer aktif bila operator mengisi allowlist atau kode. */
export function devModeEnabled({ devAddresses, inviteCodes }) {
  return Boolean(devAddresses?.length || inviteCodes?.length);
}
