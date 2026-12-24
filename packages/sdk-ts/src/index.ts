/**
 * SDK TypeScript ZELES CHAIN.
 *
 * Fase 1: konstanta protokol dan validasi alamat termasuk checksum yang
 * identik dengan implementasi Rust. Klien RPC dan signing ML-DSA-44 (core
 * Rust yang dikompilasi ke WASM) menyusul pada fase berikutnya.
 */

/** Nama chain. Terkunci. */
export const CHAIN_NAME = "ZELES CHAIN" as const;

/** Nama token native. Terkunci. */
export const TOKEN_NAME = "ZELES" as const;

/** Ticker token native. Terkunci. */
export const TOKEN_TICKER = "ZEL" as const;

/** Total supply ZEL. Terkunci: dibuat sekali di genesis, tanpa mint lagi. */
export const TOTAL_SUPPLY_ZEL = 1_000_000_000 as const;

/** Awalan alamat akun ZELES. Terkunci. */
export const ADDRESS_PREFIX = "zel" as const;

/** Jumlah karakter hex setelah awalan alamat. Terkunci. */
export const ADDRESS_HEX_LEN = 68 as const;

/** Panjang total alamat ZELES dalam karakter. */
export const ADDRESS_LEN = ADDRESS_PREFIX.length + ADDRESS_HEX_LEN;

/** DRAFT: chain ID testnet publik pertama. */
export const DRAFT_TESTNET_CHAIN_ID = "zeles-testnet-1" as const;

/** DRAFT: jumlah desimal token. */
export const DRAFT_TOKEN_DECIMALS = 9 as const;

/** DRAFT: target waktu block dalam detik. */
export const DRAFT_BLOCK_TIME_SECS = 2 as const;

// --- SHA3-256 murni (Keccak-f[1600]) -------------------------------------
// Dibutuhkan untuk checksum alamat tanpa dependensi eksternal, agar hasil
// validasi TypeScript identik dengan Rust.

const MASK64 = (1n << 64n) - 1n;

const ROUND_CONSTANTS = [
  0x0000000000000001n, 0x0000000000008082n, 0x800000000000808an,
  0x8000000080008000n, 0x000000000000808bn, 0x0000000080000001n,
  0x8000000080008081n, 0x8000000000008009n, 0x000000000000008an,
  0x0000000000000088n, 0x0000000080008009n, 0x000000008000000an,
  0x000000008000808bn, 0x800000000000008bn, 0x8000000000008089n,
  0x8000000000008003n, 0x8000000000008002n, 0x8000000000000080n,
  0x000000000000800an, 0x800000008000000an, 0x8000000080008081n,
  0x8000000000008080n, 0x0000000080000001n, 0x8000000080008008n,
];

// Offset rotasi r[x][y], diindeks [x + 5*y].
const ROTATION = [
  0, 1, 62, 28, 27,
  36, 44, 6, 55, 20,
  3, 10, 43, 25, 39,
  41, 45, 15, 21, 8,
  18, 2, 61, 56, 14,
];

function rotateLeft(value: bigint, shift: number): bigint {
  if (shift === 0) return value & MASK64;
  const s = BigInt(shift);
  return ((value << s) | (value >> (64n - s))) & MASK64;
}

function keccakF1600(state: bigint[]): void {
  for (let round = 0; round < 24; round++) {
    // Theta
    const c: bigint[] = [];
    for (let x = 0; x < 5; x++) {
      c[x] =
        state[x] ^ state[x + 5] ^ state[x + 10] ^ state[x + 15] ^ state[x + 20];
    }
    for (let x = 0; x < 5; x++) {
      const d = c[(x + 4) % 5] ^ rotateLeft(c[(x + 1) % 5], 1);
      for (let y = 0; y < 5; y++) {
        state[x + 5 * y] = (state[x + 5 * y] ^ d) & MASK64;
      }
    }
    // Rho dan Pi
    const b: bigint[] = new Array(25).fill(0n);
    for (let x = 0; x < 5; x++) {
      for (let y = 0; y < 5; y++) {
        const newX = y;
        const newY = (2 * x + 3 * y) % 5;
        b[newX + 5 * newY] = rotateLeft(
          state[x + 5 * y],
          ROTATION[x + 5 * y],
        );
      }
    }
    // Chi
    for (let y = 0; y < 5; y++) {
      for (let x = 0; x < 5; x++) {
        state[x + 5 * y] =
          (b[x + 5 * y] ^
            (~b[((x + 1) % 5) + 5 * y] & b[((x + 2) % 5) + 5 * y])) &
          MASK64;
      }
    }
    // Iota
    state[0] = (state[0] ^ ROUND_CONSTANTS[round]) & MASK64;
  }
}

/** SHA3-256 dari byte masukan, mengembalikan 32 byte. */
export function sha3_256(data: Uint8Array): Uint8Array {
  const rate = 136; // byte, untuk SHA3-256
  const state: bigint[] = new Array(25).fill(0n);
  // Padding pad10*1 dengan suffix domain SHA3 0x06.
  const padded = new Uint8Array(
    Math.ceil((data.length + 1) / rate) * rate,
  );
  padded.set(data);
  padded[data.length] = 0x06;
  padded[padded.length - 1] |= 0x80;
  for (let offset = 0; offset < padded.length; offset += rate) {
    for (let i = 0; i < rate; i++) {
      const lane = Math.floor(i / 8);
      state[lane] ^= BigInt(padded[offset + i]) << BigInt((i % 8) * 8);
    }
    keccakF1600(state);
  }
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i++) {
    out[i] = Number((state[Math.floor(i / 8)] >> BigInt((i % 8) * 8)) & 0xffn);
  }
  return out;
}

function bytesToHex(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join(
    "",
  );
}

function hexToBytes(hex: string): Uint8Array | null {
  if (hex.length % 2 !== 0 || !/^[0-9a-f]*$/.test(hex)) return null;
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

const ADDRESS_CHECKSUM_DOMAIN = new TextEncoder().encode(
  "ZELES-ADDRESS-CHECKSUM-v1",
);

function addressChecksum(digest: Uint8Array): Uint8Array {
  const input = new Uint8Array(ADDRESS_CHECKSUM_DOMAIN.length + digest.length);
  input.set(ADDRESS_CHECKSUM_DOMAIN);
  input.set(digest, ADDRESS_CHECKSUM_DOMAIN.length);
  return sha3_256(input).slice(0, 2);
}

/** Membentuk alamat `zel...` dari digest 32 byte (hex). */
export function addressFromDigest(digestHex: string): string {
  const digest = hexToBytes(digestHex);
  if (!digest || digest.length !== 32) {
    throw new Error("digest alamat harus 32 byte hex");
  }
  const bytes = new Uint8Array(34);
  bytes.set(digest);
  bytes.set(addressChecksum(digest), 32);
  return ADDRESS_PREFIX + bytesToHex(bytes);
}

/**
 * Memeriksa alamat ZELES: prefix `zel`, 68 hex kecil, dan checksum 2 byte
 * yang sama dengan implementasi Rust. Ini tidak membuktikan saldo atau
 * kepemilikan kunci.
 */
export function isValidAddress(address: string): boolean {
  if (!address.startsWith(ADDRESS_PREFIX)) return false;
  const hex = address.slice(ADDRESS_PREFIX.length);
  if (hex.length !== ADDRESS_HEX_LEN) return false;
  const bytes = hexToBytes(hex);
  if (!bytes || bytes.length !== 34) return false;
  const checksum = addressChecksum(bytes.slice(0, 32));
  return bytes[32] === checksum[0] && bytes[33] === checksum[1];
}
