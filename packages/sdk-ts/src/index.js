/**
 * SDK ZELES CHAIN untuk web wallet, faucet, explorer, dan dApp.
 *
 * Ditulis sebagai ESM JavaScript polos (dengan deklarasi tipe di
 * `index.d.ts`) agar browser statis dapat mengimpornya tanpa build step:
 *
 * ```js
 * import { initWasm, generateMnemonic, walletFromMnemonic, ZelesClient }
 *   from "./sdk/src/index.js";
 * await initWasm();
 * ```
 *
 * Kriptografi (ML-DSA-44, seed phrase BIP39, signing transaksi) TIDAK
 * diimplementasikan ulang di JavaScript: SDK memuat core Rust yang sama
 * dengan node, dikompilasi ke WASM (`crates/zeles-wasm`). Artefaknya ada di
 * `packages/sdk-ts/wasm/` dan dibangun dari source dengan satu perintah:
 *
 * ```bash
 * cd packages/sdk-ts && npm run build:wasm
 * ```
 *
 * Fungsi non-kripto (validasi alamat, parse/format amount, baca RPC) jalan
 * tanpa WASM. Fungsi kripto melempar error bila `initWasm()` belum dipanggil
 * atau artefak WASM belum dibangun.
 *
 * PERINGATAN KEAMANAN: objek Wallet berisi `seedHex`, material kunci
 * rahasia. Siapa pun yang memilikinya menguasai akun. `seedHex` diekspos
 * hanya untuk kebutuhan backend lokal (mis. faucet testnet yang menandatangani
 * transaksi dari akun faucet-nya sendiri). Jangan pernah mengirim `seedHex`
 * atau seed phrase ke server pihak ketiga, mencatatnya di log, atau
 * menyimpannya tanpa enkripsi.
 */

/** Nama chain. Terkunci. */
export const CHAIN_NAME = "ZELES CHAIN";

/** Nama token native. Terkunci. */
export const TOKEN_NAME = "ZELES";

/** Ticker token native. Terkunci. */
export const TOKEN_TICKER = "ZEL";

/** Total supply ZEL. Terkunci: dibuat sekali di genesis, tanpa mint lagi. */
export const TOTAL_SUPPLY_ZEL = 1_000_000_000;

/** Awalan alamat akun ZELES. Terkunci. */
export const ADDRESS_PREFIX = "zel";

/** Jumlah karakter hex setelah awalan alamat. Terkunci. */
export const ADDRESS_HEX_LEN = 68;

/** Panjang total alamat ZELES dalam karakter. */
export const ADDRESS_LEN = ADDRESS_PREFIX.length + ADDRESS_HEX_LEN;

/** DRAFT: chain ID testnet publik pertama. */
export const DRAFT_TESTNET_CHAIN_ID = "zeles-testnet-1";

/** DRAFT: jumlah desimal token. */
export const DRAFT_TOKEN_DECIMALS = 9;

/** DRAFT: target waktu block dalam detik. */
export const DRAFT_BLOCK_TIME_SECS = 2;

/** DRAFT: URL RPC lokal default. */
export const DRAFT_DEFAULT_RPC = "http://127.0.0.1:26657";

/**
 * DRAFT: fee default transfer/staking dalam ZEL. Fee ZELES predictable:
 * jumlah ini persis yang dipotong, tidak ada lelang gas.
 */
export const DRAFT_DEFAULT_FEE_ZEL = "0.001";

/** DRAFT: gas limit default deploy/call contract. */
export const DRAFT_DEFAULT_GAS_LIMIT = 2_000_000;

/**
 * Gas limit for a faucet `claim` call. The sender must hold the max fee
 * (base fee + gas limit, in base units) upfront, so this also bounds the
 * fee dust a zero-balance wallet needs before claiming:
 * contractMaxFeeBaseUnits(FAUCET_CLAIM_GAS_LIMIT) = 1_001_000 base units
 * (0.001001 ZEL); unused gas is refunded by the chain.
 */
export const FAUCET_CLAIM_GAS_LIMIT = 1_000_000;

/**
 * DRAFT: fee maksimum contract dalam base unit untuk gas limit tertentu:
 * base fee 1000 + gas_limit * harga gas 1. Sisa gas yang tidak terpakai
 * dikembalikan chain ke pengirim.
 *
 * @param {number|bigint} gasLimit
 * @returns {bigint}
 */
export function contractMaxFeeBaseUnits(gasLimit) {
  const gas = toNonNegativeBigInt(gasLimit, "gasLimit");
  return 1000n + gas;
}

// --- SHA3-256 murni (Keccak-f[1600]) ---------------------------------------
// Dibutuhkan untuk checksum alamat dan derivasi alamat dari public key
// tanpa dependensi eksternal dan tanpa WASM, identik dengan Rust.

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

function rotateLeft(value, shift) {
  if (shift === 0) return value & MASK64;
  const s = BigInt(shift);
  return ((value << s) | (value >> (64n - s))) & MASK64;
}

function keccakF1600(state) {
  for (let round = 0; round < 24; round++) {
    // Theta
    const c = [];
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
    const b = new Array(25).fill(0n);
    for (let x = 0; x < 5; x++) {
      for (let y = 0; y < 5; y++) {
        const newX = y;
        const newY = (2 * x + 3 * y) % 5;
        b[newX + 5 * newY] = rotateLeft(state[x + 5 * y], ROTATION[x + 5 * y]);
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

/**
 * SHA3-256 dari byte masukan, mengembalikan 32 byte.
 *
 * @param {Uint8Array} data
 * @returns {Uint8Array}
 */
export function sha3_256(data) {
  const bytes = toBytes(data, "data");
  const rate = 136; // byte, untuk SHA3-256
  const state = new Array(25).fill(0n);
  // Padding pad10*1 dengan suffix domain SHA3 0x06.
  const padded = new Uint8Array(Math.ceil((bytes.length + 1) / rate) * rate);
  padded.set(bytes);
  padded[bytes.length] = 0x06;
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

// --- Util byte/hex -----------------------------------------------------------

function toBytes(input, what) {
  if (input instanceof Uint8Array) return input;
  if (input instanceof ArrayBuffer) return new Uint8Array(input);
  if (typeof input === "string") return new TextEncoder().encode(input);
  throw new Error(`${what} harus berupa Uint8Array`);
}

/**
 * Encode byte sebagai hex kecil.
 *
 * @param {Uint8Array} bytes
 * @returns {string}
 */
export function bytesToHex(bytes) {
  return Array.from(toBytes(bytes, "bytes"), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
}

/**
 * Normalisasi hex masukan: awalan `0x` dan huruf besar diterima, hasil
 * selalu hex kecil kanonis seperti yang dipakai protokol.
 */
function normalizeHex(hex, what) {
  if (typeof hex !== "string") {
    throw new Error(`${what} harus berupa string hex`);
  }
  const text = hex.trim().replace(/^0[xX]/, "").toLowerCase();
  if (text.length % 2 !== 0 || !/^[0-9a-f]*$/.test(text)) {
    throw new Error(`${what} bukan hex yang valid`);
  }
  return text;
}

/**
 * Decode hex (awalan `0x` dan huruf besar diterima) menjadi byte.
 *
 * @param {string} hex
 * @returns {Uint8Array}
 */
export function hexToBytes(hex) {
  const text = normalizeHex(hex, "hex");
  const out = new Uint8Array(text.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(text.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function toNonNegativeBigInt(value, what) {
  if (typeof value === "bigint") {
    if (value < 0n) throw new Error(`${what} tidak boleh negatif`);
    return value;
  }
  if (typeof value === "number" && Number.isSafeInteger(value) && value >= 0) {
    return BigInt(value);
  }
  if (typeof value === "string" && /^[0-9]+$/.test(value.trim())) {
    return BigInt(value.trim());
  }
  throw new Error(`${what} harus berupa bilangan bulat non-negatif`);
}

// --- Alamat ------------------------------------------------------------------

const ADDRESS_CHECKSUM_DOMAIN = new TextEncoder().encode(
  "ZELES-ADDRESS-CHECKSUM-v1",
);
const ADDRESS_DOMAIN = new TextEncoder().encode("ZELES-ADDRESS-v1");

function addressChecksum(digest) {
  const input = new Uint8Array(ADDRESS_CHECKSUM_DOMAIN.length + digest.length);
  input.set(ADDRESS_CHECKSUM_DOMAIN);
  input.set(digest, ADDRESS_CHECKSUM_DOMAIN.length);
  return sha3_256(input).slice(0, 2);
}

/**
 * Membentuk alamat `zel...` dari digest 32 byte (hex).
 *
 * @param {string} digestHex
 * @returns {string}
 */
export function addressFromDigest(digestHex) {
  const digest = hexToBytes(digestHex);
  if (digest.length !== 32) {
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
 *
 * @param {unknown} address
 * @returns {boolean}
 */
export function isValidAddress(address) {
  if (typeof address !== "string") return false;
  if (!address.startsWith(ADDRESS_PREFIX)) return false;
  const hex = address.slice(ADDRESS_PREFIX.length);
  if (hex.length !== ADDRESS_HEX_LEN) return false;
  if (!/^[0-9a-f]+$/.test(hex)) return false;
  const bytes = hexToBytes(hex);
  const checksum = addressChecksum(bytes.slice(0, 32));
  return bytes[32] === checksum[0] && bytes[33] === checksum[1];
}

/**
 * Derivasi alamat `zel...` dari public key ML-DSA-44 (hex, 1.312 byte):
 * digest = SHA3-256("ZELES-ADDRESS-v1" || public_key). Ini hash murni,
 * jadi jalan tanpa WASM; hasilnya identik dengan core Rust (diuji silang
 * di test SDK).
 *
 * @param {string} publicKeyHex
 * @returns {string}
 */
export function addressFromPublicKeyHex(publicKeyHex) {
  const publicKey = hexToBytes(publicKeyHex);
  if (publicKey.length !== 1312) {
    throw new Error(
      `public key harus 1312 byte ML-DSA-44, diterima ${publicKey.length} byte`,
    );
  }
  const input = new Uint8Array(ADDRESS_DOMAIN.length + publicKey.length);
  input.set(ADDRESS_DOMAIN);
  input.set(publicKey, ADDRESS_DOMAIN.length);
  return addressFromDigest(bytesToHex(sha3_256(input)));
}

// --- Jumlah ZEL --------------------------------------------------------------

const MAX_U128 = (1n << 128n) - 1n;

/**
 * Parse jumlah ZEL desimal (mis. "12.5") ke base unit (bigint).
 * Menolak negatif/bertanda, format kosong, desimal melebihi 9, dan
 * overflow u128. Semantik identik `zeles_types::parse_zel_amount`.
 *
 * @param {string} text
 * @returns {bigint}
 */
export function parseZelAmount(text) {
  if (typeof text !== "string") {
    throw new Error("jumlah harus berupa string desimal, mis. \"12.5\"");
  }
  const trimmed = text.trim();
  if (trimmed === "") throw new Error("jumlah kosong");
  if (trimmed.startsWith("-") || trimmed.startsWith("+")) {
    throw new Error("jumlah tidak boleh bertanda");
  }
  const dot = trimmed.indexOf(".");
  const whole = dot === -1 ? trimmed : trimmed.slice(0, dot);
  const fraction = dot === -1 ? "" : trimmed.slice(dot + 1);
  if (whole === "" && fraction === "") {
    throw new Error("jumlah tidak valid");
  }
  if (!/^[0-9]*$/.test(whole) || !/^[0-9]*$/.test(fraction)) {
    throw new Error(`jumlah tidak valid: ${trimmed}`);
  }
  if (fraction.length > DRAFT_TOKEN_DECIMALS) {
    throw new Error(
      `terlalu banyak desimal, maksimum ${DRAFT_TOKEN_DECIMALS}`,
    );
  }
  const scale = 10n ** BigInt(DRAFT_TOKEN_DECIMALS);
  const wholeValue = whole === "" ? 0n : BigInt(whole);
  const fractionValue =
    fraction === ""
      ? 0n
      : BigInt(fraction) *
        10n ** BigInt(DRAFT_TOKEN_DECIMALS - fraction.length);
  const value = wholeValue * scale + fractionValue;
  if (value > MAX_U128) throw new Error("jumlah overflow");
  return value;
}

/**
 * Format base unit sebagai jumlah ZEL desimal tanpa nol berlebih.
 *
 * @param {bigint} baseUnits
 * @returns {string}
 */
export function formatZelAmount(baseUnits) {
  const value = toNonNegativeBigInt(baseUnits, "baseUnits");
  const scale = 10n ** BigInt(DRAFT_TOKEN_DECIMALS);
  const whole = value / scale;
  const fraction = value % scale;
  if (fraction === 0n) return whole.toString();
  const fractionText = fraction
    .toString()
    .padStart(DRAFT_TOKEN_DECIMALS, "0")
    .replace(/0+$/, "");
  return `${whole}.${fractionText}`;
}

// --- Modul WASM (core kripto Rust) ------------------------------------------

let wasmModule = null;
let wasmInitPromise = null;

const WASM_NOT_READY_MESSAGE =
  "Modul kripto WASM ZELES belum dimuat. Panggil `await initWasm()` " +
  "terlebih dahulu; bila artefak WASM belum dibangun, jalankan " +
  "`npm run build:wasm` di packages/sdk-ts.";

function requireWasm() {
  if (!wasmModule) throw new Error(WASM_NOT_READY_MESSAGE);
  return wasmModule;
}

/** Apakah modul kripto WASM sudah dimuat lewat `initWasm()`. */
export function isWasmReady() {
  return wasmModule !== null;
}

/**
 * Memuat modul kripto WASM (core Rust `zeles-wasm`).
 *
 * Tanpa argumen: di browser mengambil `../wasm/zeles_wasm_bg.wasm` relatif
 * terhadap modul SDK ini (yaitu `packages/sdk-ts/wasm/`); di Node membaca
 * file yang sama dari disk. Argumen opsional `input` dapat berupa byte
 * WASM (Uint8Array/ArrayBuffer), URL, atau string URL untuk hosting khusus.
 *
 * Bila artefak belum dibangun, melempar error Bahasa Indonesia yang
 * menyuruh menjalankan `npm run build:wasm`.
 *
 * @param {Uint8Array|ArrayBuffer|URL|string} [input]
 * @returns {Promise<void>}
 */
export async function initWasm(input) {
  if (wasmModule) return;
  if (wasmInitPromise) return wasmInitPromise;
  wasmInitPromise = (async () => {
    const glueUrl = new URL("../wasm/zeles_wasm.js", import.meta.url);
    const wasmUrl = new URL("../wasm/zeles_wasm_bg.wasm", import.meta.url);
    // Cache-bust over HTTP(S): a stale cached glue/binary pair (or one
    // served with a wrong Content-Type) must never wedge wallet startup.
    if (glueUrl.protocol === "http:" || glueUrl.protocol === "https:") {
      glueUrl.searchParams.set("v", "2");
      wasmUrl.searchParams.set("v", "2");
    }
    let glue;
    try {
      glue = await import(glueUrl.href);
    } catch (error) {
      throw new Error(
        "Artefak WASM ZELES tidak ditemukan di packages/sdk-ts/wasm/. " +
          "Bangun dulu dari source dengan `npm run build:wasm` " +
          `di packages/sdk-ts. (detail: ${error.message})`,
      );
    }
    try {
      let initInput = input;
      if (initInput === undefined) {
        const isNode =
          typeof process !== "undefined" && Boolean(process.versions?.node);
        if (isNode && wasmUrl.protocol === "file:") {
          const { readFile } = await import("node:fs/promises");
          const { fileURLToPath } = await import("node:url");
          initInput = await readFile(fileURLToPath(wasmUrl));
        } else {
          initInput = wasmUrl;
        }
      }
      await glue.default({ module_or_path: initInput });
    } catch (error) {
      throw new Error(
        "Gagal memuat modul WASM ZELES dari packages/sdk-ts/wasm/. " +
          "Bangun ulang dengan `npm run build:wasm` di packages/sdk-ts. " +
          `(detail: ${error.message})`,
      );
    }
    wasmModule = glue;
  })();
  try {
    await wasmInitPromise;
  } catch (error) {
    wasmInitPromise = null;
    throw error;
  }
}

// --- Wallet dan seed phrase --------------------------------------------------

/**
 * @typedef {object} Wallet
 * @property {string} address Alamat `zel...`.
 * @property {string} publicKeyHex Public key ML-DSA-44 (hex, 1.312 byte).
 * @property {string} seedHex RAHASIA: seed akun 32 byte (hex). Siapa pun
 *   yang memilikinya menguasai akun; hanya untuk backend lokal.
 * @property {number|null} accountIndex Index akun dari seed phrase, atau
 *   null bila wallet dibuat langsung dari seed hex.
 */

function walletFromWasmJson(json, accountIndex) {
  const parsed = JSON.parse(json);
  return {
    address: parsed.address,
    publicKeyHex: parsed.public_key_hex,
    seedHex: parsed.seed_hex,
    accountIndex,
  };
}

/**
 * Membuat seed phrase BIP39 English baru (24 kata, entropy 256-bit dari
 * `crypto.getRandomValues`). Butuh `initWasm()`.
 *
 * @returns {string} phrase 24 kata dipisah spasi
 */
export function generateMnemonic() {
  const wasm = requireWasm();
  const entropy = new Uint8Array(32);
  globalThis.crypto.getRandomValues(entropy);
  return wasm.mnemonic_from_entropy(entropy);
}

/**
 * Memeriksa seed phrase BIP39 24 kata (kata dikenal + checksum).
 * Butuh `initWasm()`.
 *
 * @param {string} phrase
 * @returns {boolean}
 */
export function validateMnemonic(phrase) {
  const wasm = requireWasm();
  if (typeof phrase !== "string") return false;
  return wasm.validate_mnemonic(phrase);
}

/**
 * Menurunkan wallet dari seed phrase BIP39. Derivasi persis core Rust:
 * seed BIP39 PBKDF2-HMAC-SHA512 2048 iterasi (salt "mnemonic"+passphrase),
 * lalu seed akun = SHA3-256("ZELES-SEED-PHRASE-v1" || seed BIP39 ||
 * account_index u32 LE). Butuh `initWasm()`.
 *
 * @param {string} phrase
 * @param {{passphrase?: string, accountIndex?: number}} [options]
 * @returns {Wallet}
 */
export function walletFromMnemonic(phrase, options = {}) {
  const wasm = requireWasm();
  const { passphrase = "", accountIndex = 0 } = options ?? {};
  if (!Number.isSafeInteger(accountIndex) || accountIndex < 0 || accountIndex > 0xffffffff) {
    throw new Error("accountIndex harus bilangan bulat 0..4294967295");
  }
  const json = wasm.wallet_from_mnemonic(phrase, passphrase, accountIndex);
  return walletFromWasmJson(json, accountIndex);
}

/**
 * Menurunkan wallet langsung dari seed akun hex 32 byte. Butuh `initWasm()`.
 *
 * @param {string} seedHex
 * @returns {Wallet}
 */
export function walletFromSeedHex(seedHex) {
  const wasm = requireWasm();
  const json = wasm.wallet_from_seed(normalizeHex(seedHex, "seedHex"));
  return walletFromWasmJson(json, null);
}

function seedHexOf(wallet) {
  if (typeof wallet === "string") return normalizeHex(wallet, "seedHex");
  if (wallet && typeof wallet.seedHex === "string") {
    return normalizeHex(wallet.seedHex, "seedHex");
  }
  throw new Error("wallet tidak valid: seedHex tidak ditemukan");
}

/**
 * Menandatangani pesan (byte, atau string yang di-encode UTF-8) dengan
 * kunci wallet. Hasil signature ML-DSA-44 hex (2.420 byte).
 * Butuh `initWasm()`.
 *
 * @param {Wallet} wallet
 * @param {Uint8Array|string} bytes
 * @returns {string} signature hex
 */
export function signMessage(wallet, bytes) {
  const wasm = requireWasm();
  return wasm.sign_message(seedHexOf(wallet), toBytes(bytes, "bytes"));
}

/**
 * Memverifikasi signature ML-DSA-44 ZELES atas pesan. Butuh `initWasm()`.
 *
 * @param {string} publicKeyHex
 * @param {Uint8Array|string} bytes
 * @param {string} signatureHex
 * @returns {boolean}
 */
export function verifySignature(publicKeyHex, bytes, signatureHex) {
  const wasm = requireWasm();
  return wasm.verify_signature(
    normalizeHex(publicKeyHex, "publicKeyHex"),
    toBytes(bytes, "bytes"),
    normalizeHex(signatureHex, "signatureHex"),
  );
}

// --- Transaksi ---------------------------------------------------------------

const TX_KINDS = new Set([
  "transfer",
  "delegate",
  "undelegate",
  "claim_reward",
  "unjail",
  "deploy_contract",
  "call_contract",
]);

function signTx(wallet, tx) {
  const wasm = requireWasm();
  const result = JSON.parse(
    wasm.sign_transaction(seedHexOf(wallet), JSON.stringify(tx)),
  );
  return result; // { tx, tx_id }
}

/**
 * Membangun dan menandatangani transaksi JSON persis format RPC node.
 * Signing payload identik core Rust (`zeles-types`) karena penandatanganan
 * dilakukan di WASM, bukan di JavaScript. Butuh `initWasm()`.
 *
 * `amountBaseUnits`/`feeBaseUnits` menerima bigint, number bulat aman,
 * atau string desimal; di JSON keduanya selalu string. Field contract
 * hanya disertakan bila diberikan; `gas_limit` hanya bila > 0. Untuk
 * `deploy_contract`, `to` default alamat pengirim sendiri.
 *
 * @param {Wallet} wallet
 * @param {object} params
 * @param {string} params.chainId
 * @param {string} [params.kind] default "transfer"
 * @param {string} [params.to]
 * @param {bigint|number|string} params.amountBaseUnits
 * @param {bigint|number|string} params.feeBaseUnits
 * @param {number|bigint} params.nonce
 * @param {string} [params.contractCodeHex]
 * @param {string} [params.contractArgsHex]
 * @param {string} [params.method]
 * @param {number|bigint} [params.gasLimit]
 * @returns {object} objek tx JSON siap POST /tx
 */
export function buildSignedTx(wallet, params) {
  requireWasm();
  if (!wallet || typeof wallet.address !== "string") {
    throw new Error("wallet tidak valid: address tidak ditemukan");
  }
  const {
    chainId,
    kind = "transfer",
    to,
    amountBaseUnits,
    feeBaseUnits,
    nonce,
    contractCodeHex,
    contractArgsHex,
    method,
    gasLimit,
  } = params ?? {};
  if (typeof chainId !== "string" || chainId === "") {
    throw new Error("chainId wajib diisi");
  }
  if (!TX_KINDS.has(kind)) {
    throw new Error(`kind transaksi tidak dikenal: ${kind}`);
  }
  const recipient = to ?? (kind === "deploy_contract" ? wallet.address : undefined);
  if (!isValidAddress(wallet.address)) {
    throw new Error(`alamat from tidak valid: ${wallet.address}`);
  }
  if (!isValidAddress(recipient)) {
    throw new Error(`alamat to tidak valid: ${recipient}`);
  }
  const nonceValue = toNonNegativeBigInt(nonce, "nonce");
  if (nonceValue > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw new Error("nonce terlalu besar");
  }
  const tx = {
    chain_id: chainId,
    kind,
    from: wallet.address,
    to: recipient,
    amount: toNonNegativeBigInt(amountBaseUnits, "amountBaseUnits").toString(),
    fee: toNonNegativeBigInt(feeBaseUnits, "feeBaseUnits").toString(),
    nonce: Number(nonceValue),
    public_key: "",
    signature: "",
  };
  if (contractCodeHex !== undefined && contractCodeHex !== null) {
    tx.contract_code = normalizeHex(contractCodeHex, "contractCodeHex");
  }
  if (contractArgsHex !== undefined && contractArgsHex !== null) {
    tx.contract_args = normalizeHex(contractArgsHex, "contractArgsHex");
  }
  if (method !== undefined && method !== null) {
    if (typeof method !== "string" || method === "") {
      throw new Error("method harus string tidak kosong");
    }
    tx.method = method;
  }
  if (gasLimit !== undefined && gasLimit !== null) {
    const gas = toNonNegativeBigInt(gasLimit, "gasLimit");
    if (gas > 0n) {
      if (gas > BigInt(Number.MAX_SAFE_INTEGER)) {
        throw new Error("gasLimit terlalu besar");
      }
      tx.gas_limit = Number(gas);
    }
  }
  return signTx(wallet, tx).tx;
}

/**
 * Menghitung tx_id (hex) dari transaksi yang sudah ditandatangani.
 * Butuh `initWasm()`.
 *
 * @param {object|string} tx objek tx JSON atau string JSON-nya
 * @returns {string}
 */
export function txId(tx) {
  const wasm = requireWasm();
  return wasm.tx_id(typeof tx === "string" ? tx : JSON.stringify(tx));
}

// --- Klien RPC ---------------------------------------------------------------

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function queryString(params) {
  const entries = Object.entries(params).filter(
    ([, value]) => value !== undefined && value !== null,
  );
  if (entries.length === 0) return "";
  const search = new URLSearchParams();
  for (const [key, value] of entries) search.set(key, String(value));
  return `?${search.toString()}`;
}

function normalizeSubmitResult(result, fallbackTxId) {
  return {
    tx_id: result?.tx_id ?? fallbackTxId ?? null,
    status: result?.status ?? "final",
    height: result?.height ?? null,
    block_hash: result?.block_hash ?? null,
    outcome: result?.outcome ?? null,
  };
}

function encodeContractArgs(argsObj) {
  if (argsObj === undefined || argsObj === null) {
    return new TextEncoder().encode("{}");
  }
  if (argsObj instanceof Uint8Array) return argsObj;
  if (typeof argsObj === "string") return new TextEncoder().encode(argsObj);
  return new TextEncoder().encode(JSON.stringify(argsObj));
}

/**
 * Error RPC dengan penanda ambigu: `ambiguous === true` berarti status
 * transaksi tidak pasti (timeout/transport setelah submit mungkin sudah
 * diterima node) dan `tx_id` mengidentifikasi transaksi yang harus dicek
 * statusnya sebelum mengirim ulang apa pun. Jangan retry operasi dengan
 * nonce baru atas error ambigu (risiko double-submit/double-spend).
 */
function rpcError(message, { status = null, ambiguous = false, txId = null } = {}) {
  const error = new Error(message);
  error.status = status;
  error.ambiguous = ambiguous;
  if (txId) error.tx_id = txId;
  return error;
}

function ensureContractSuccess(result, label) {
  if (result?.outcome?.status === "failed") {
    throw new Error(
      `${label} gagal on-chain (tx_id ${result.tx_id}): ${result.outcome.error || "revert"}`,
    );
  }
  return result;
}

/**
 * Klien RPC HTTP JSON ZELES. Metode baca jalan tanpa WASM; metode kirim
 * (transfer/staking/contract) menandatangani lokal lewat WASM sehingga
 * kunci tidak pernah meninggalkan perangkat.
 *
 * Semua metode kirim: ambil `chain_id` dari GET /health dan nonce dari
 * GET /balance, tanda tangani, POST /tx, lalu tunggu final (poll GET /tx
 * bila node membalas `pending`). Bila node menolak karena nonce (node RPC
 * tertinggal dari node tempat transaksi sebelumnya final), kiriman diulang
 * sampai dua kali dengan nonce segar, sama seperti SDK Rust. Hasilnya
 * `{tx_id, status, height, block_hash, outcome}`; untuk contract,
 * `outcome.status` adalah "success"/"failed" dan alamat contract hasil
 * deploy ada di `outcome.contract_address`.
 */
export class ZelesClient {
  /**
   * @param {string} [baseUrl] default DRAFT_DEFAULT_RPC
   * @param {{fetch?: Function, timeoutMs?: number,
   *   submitConfirmTimeoutMs?: number, waitFinalTimeoutMs?: number,
   *   pollIntervalMs?: number}} [options]
   */
  constructor(baseUrl = DRAFT_DEFAULT_RPC, options = {}) {
    if (typeof baseUrl !== "string" || baseUrl === "") {
      throw new Error("baseUrl RPC wajib diisi");
    }
    this.baseUrl = baseUrl.replace(/\/+$/, "");
    // Native browser fetch must run with the global object as `this`:
    // extracting it (`const f = window.fetch`) and calling it as a
    // method of this client (`this.fetchImpl(...)`) throws
    // "Illegal invocation" in browsers. Bind whatever fetch we were
    // given — the platform default or a caller-supplied one — to
    // globalThis so the receiver is always correct. Arrow-function
    // mocks ignore the receiver, so tests are unaffected.
    const fetchImpl = options.fetch ?? globalThis.fetch;
    this.fetchImpl = typeof fetchImpl === "function"
      ? fetchImpl.bind(globalThis)
      : fetchImpl;
    this.timeoutMs = options.timeoutMs ?? 15_000;
    // Jendela cek status tx setelah submit ambigu sebelum kiriman identik.
    this.submitConfirmTimeoutMs = options.submitConfirmTimeoutMs ?? 10_000;
    this.waitFinalTimeoutMs = options.waitFinalTimeoutMs ?? 60_000;
    this.pollIntervalMs = options.pollIntervalMs ?? 300;
  }

  async request(method, path, body) {
    if (typeof this.fetchImpl !== "function") {
      throw new Error("fetch tidak tersedia di lingkungan ini");
    }
    let response;
    try {
      const init = { method, headers: { "Content-Type": "application/json" } };
      if (body !== undefined) init.body = JSON.stringify(body);
      if (typeof AbortSignal !== "undefined" && AbortSignal.timeout) {
        init.signal = AbortSignal.timeout(this.timeoutMs);
      }
      response = await this.fetchImpl(`${this.baseUrl}${path}`, init);
    } catch (error) {
      // Timeout/transport: request mungkin sudah sampai ke node.
      throw rpcError(`gagal terhubung ke RPC ${this.baseUrl}: ${error.message}`, {
        ambiguous: true,
      });
    }
    let value = null;
    const text = await response.text();
    if (text) {
      try {
        value = JSON.parse(text);
      } catch {
        throw rpcError(`respons RPC bukan JSON: ${text.slice(0, 200)}`, {
          ambiguous: true,
        });
      }
    }
    if (!response.ok) {
      const message =
        value && typeof value.error === "string"
          ? value.error
          : `RPC error ${response.status}`;
      // 5xx dapat terjadi setelah node menerima transaksi (ambigu);
      // 4xx adalah penolakan definitif sebelum diterima.
      throw rpcError(message, {
        status: response.status,
        ambiguous: response.status >= 500,
      });
    }
    return value;
  }

  /** GET /health */
  health() {
    return this.request("GET", "/health");
  }

  /** GET /network */
  network() {
    return this.request("GET", "/network");
  }

  /** GET /balance/{address} */
  balance(address) {
    return this.request("GET", `/balance/${encodeURIComponent(address)}`);
  }

  /** GET /address/{address} (info akun untuk explorer/wallet). */
  account(address) {
    return this.request("GET", `/address/${encodeURIComponent(address)}`);
  }

  /** GET /address/{address}/txs?limit=&offset= */
  addressTxs(address, options = {}) {
    const { limit, offset } = options ?? {};
    return this.request(
      "GET",
      `/address/${encodeURIComponent(address)}/txs${queryString({ limit, offset })}`,
    );
  }

  /** GET /validators */
  validators() {
    return this.request("GET", "/validators");
  }

  /** GET /staking/{address} */
  staking(address) {
    return this.request("GET", `/staking/${encodeURIComponent(address)}`);
  }

  /** GET /block/latest */
  latestBlock() {
    return this.request("GET", "/block/latest");
  }

  /** GET /block/{height} */
  block(height) {
    return this.request("GET", `/block/${encodeURIComponent(height)}`);
  }

  /** GET /blocks?limit=&before= */
  blocks(options = {}) {
    const { limit, before } = options ?? {};
    return this.request("GET", `/blocks${queryString({ limit, before })}`);
  }

  /** GET /tx/{txId} */
  tx(txIdValue) {
    return this.request("GET", `/tx/${encodeURIComponent(txIdValue)}`);
  }

  /**
   * POST /tx untuk transaksi yang sudah ditandatangani.
   * Error ambigu (timeout/transport) membawa `tx_id` dan `ambiguous: true`:
   * cek status tx_id itu sebelum mengirim ulang apa pun.
   */
  async submitTx(tx) {
    let id = null;
    try {
      id = txId(tx);
    } catch {
      // WASM belum dimuat: tx_id tidak dapat dihitung lokal.
    }
    try {
      return await this.request("POST", "/tx", tx);
    } catch (error) {
      if (id && !error.tx_id) error.tx_id = id;
      throw error;
    }
  }

  /** GET /contract/{address} */
  contractInfo(address) {
    return this.request("GET", `/contract/${encodeURIComponent(address)}`);
  }

  /**
   * POST /contract/{address}/view — view call read-only.
   * `argsObj` dikirim sebagai JSON apa adanya (Uint8Array dikirim sebagai
   * args_hex). Mengembalikan respons node termasuk `outcome` dan
   * `return_json`.
   */
  viewContract(address, method, argsObj = {}, options = {}) {
    const { caller, gasLimit } = options ?? {};
    const body = { method, gas_limit: gasLimit ?? DRAFT_DEFAULT_GAS_LIMIT };
    if (argsObj instanceof Uint8Array) {
      body.args_hex = bytesToHex(argsObj);
    } else {
      body.args = argsObj ?? {};
    }
    if (caller !== undefined && caller !== null) body.caller = caller;
    return this.request(
      "POST",
      `/contract/${encodeURIComponent(address)}/view`,
      body,
    );
  }

  /**
   * Menunggu transaksi final dengan polling GET /tx/{txId}.
   * Mengembalikan `{tx_id, status:"final", height, block_hash, outcome}`.
   */
  async waitFinal(txIdValue, options = {}) {
    const {
      timeoutMs = this.waitFinalTimeoutMs,
      intervalMs = this.pollIntervalMs,
    } = options ?? {};
    const deadline = Date.now() + timeoutMs;
    let lastError = null;
    for (;;) {
      try {
        const record = await this.tx(txIdValue);
        if (record && record.status !== "pending") {
          return normalizeSubmitResult(
            { ...record, status: "final" },
            txIdValue,
          );
        }
        lastError = new Error("transaksi masih pending");
      } catch (error) {
        lastError = error;
      }
      if (Date.now() >= deadline) {
        throw rpcError(
          `transaksi ${txIdValue} belum final sebelum timeout: ${lastError?.message ?? "tidak dikenal"}; ` +
            `statusnya tidak pasti, cek GET /tx/${txIdValue} sebelum mengirim ulang apa pun`,
          { ambiguous: true, txId: txIdValue },
        );
      }
      await sleep(intervalMs);
    }
  }

  /**
   * Jalur kirim bersama: chain_id + nonce segar per percobaan, retry
   * hanya untuk penolakan nonce definitif, tunggu final.
   *
   * Timeout submit yang ambigu TIDAK pernah di-retry sebagai operasi
   * baru: tx_id dihitung lokal sebelum submit, statusnya dicek
   * (`GET /tx/{tx_id}`), dan bila belum final transaksi yang sama persis
   * dikirim ulang sekali (mempool node mendedup tx_id identik dan
   * menolak tx yang sudah final, jadi tidak dapat double-submit).
   * Bila tetap tidak pasti, error ambigu membawa tx_id.
   */
  async send(wallet, makeParams) {
    requireWasm();
    let lastNonceError = null;
    for (let attempt = 0; attempt < 3; attempt++) {
      const health = await this.health();
      const account = await this.balance(wallet.address);
      const tx = buildSignedTx(wallet, {
        chainId: health.chain_id,
        nonce: account.nonce,
        ...makeParams(),
      });
      const id = txId(tx);
      let submitted;
      try {
        submitted = await this.submitTx(tx);
      } catch (error) {
        if (error.ambiguous) {
          return this.recoverAmbiguousSubmit(tx, id, error);
        }
        if (attempt < 2 && /nonce/i.test(error.message)) {
          // Penolakan definitif: pastikan tx ini memang belum final
          // sebelum memakai nonce segar untuk percobaan berikutnya.
          const existing = await this.tx(id).catch(() => null);
          if (existing && existing.status !== "pending") {
            return normalizeSubmitResult({ ...existing, status: "final" }, id);
          }
          lastNonceError = error;
          await sleep(500);
          continue;
        }
        throw error;
      }
      if (submitted?.status === "pending") {
        return this.waitFinal(submitted.tx_id);
      }
      return normalizeSubmitResult(submitted, submitted?.tx_id);
    }
    throw lastNonceError ?? new Error("gagal mengirim transaksi");
  }

  /** Pemulihan submit ambigu: cek status tx_id, lalu kiriman identik. */
  async recoverAmbiguousSubmit(tx, id, cause) {
    try {
      return await this.waitFinal(id, { timeoutMs: this.submitConfirmTimeoutMs });
    } catch {
      // Belum final/terkonfirmasi: lanjut ke kiriman identik.
    }
    try {
      const submitted = await this.submitTx(tx);
      if (submitted?.status === "pending") {
        return this.waitFinal(submitted.tx_id);
      }
      return normalizeSubmitResult(submitted, submitted?.tx_id);
    } catch (error) {
      // Kiriman identik ditolak definitif (mis. sudah final/nonce lewat)
      // atau gagal ambigu lagi: cek status tx_id sekali lagi.
      try {
        return await this.waitFinal(id, {
          timeoutMs: error.ambiguous
            ? this.waitFinalTimeoutMs
            : this.submitConfirmTimeoutMs,
        });
      } catch {
        throw rpcError(
          `status transaksi ${id} tidak pasti setelah timeout submit (${cause.message}); ` +
            `kiriman identik juga tidak terkonfirmasi (${error.message}). ` +
            `Jangan kirim ulang operasi dengan nonce baru; cek GET /tx/${id} terlebih dahulu`,
          { ambiguous: true, txId: id },
        );
      }
    }
  }

  /**
   * Transfer ZEL. `amountZelStr`/`feeZelStr` string desimal ZEL;
   * fee default DRAFT_DEFAULT_FEE_ZEL (predictable).
   */
  transfer(wallet, to, amountZelStr, options = {}) {
    const { feeZelStr = DRAFT_DEFAULT_FEE_ZEL } = options ?? {};
    if (!isValidAddress(to)) {
      throw new Error(`alamat to tidak valid: ${to}`);
    }
    const amountBaseUnits = parseZelAmount(amountZelStr);
    const feeBaseUnits = parseZelAmount(feeZelStr);
    return this.send(wallet, () => ({
      kind: "transfer",
      to,
      amountBaseUnits,
      feeBaseUnits,
    }));
  }

  /** Delegate stake ZEL ke validator. */
  delegate(wallet, validator, amountZelStr, options = {}) {
    return this.stakingTx(wallet, "delegate", validator, amountZelStr, options);
  }

  /** Undelegate stake ZEL dari validator (masuk masa unbonding). */
  undelegate(wallet, validator, amountZelStr, options = {}) {
    return this.stakingTx(wallet, "undelegate", validator, amountZelStr, options);
  }

  stakingTx(wallet, kind, validator, amountZelStr, options) {
    const { feeZelStr = DRAFT_DEFAULT_FEE_ZEL } = options ?? {};
    if (!isValidAddress(validator)) {
      throw new Error(`alamat validator tidak valid: ${validator}`);
    }
    const amountBaseUnits = parseZelAmount(amountZelStr);
    const feeBaseUnits = parseZelAmount(feeZelStr);
    return this.send(wallet, () => ({
      kind,
      to: validator,
      amountBaseUnits,
      feeBaseUnits,
    }));
  }

  /** Claim reward delegasi (dan self-reward bila pengirim validator). */
  claimReward(wallet, validator, options = {}) {
    const { feeZelStr = DRAFT_DEFAULT_FEE_ZEL } = options ?? {};
    if (!isValidAddress(validator)) {
      throw new Error(`alamat validator tidak valid: ${validator}`);
    }
    const feeBaseUnits = parseZelAmount(feeZelStr);
    return this.send(wallet, () => ({
      kind: "claim_reward",
      to: validator,
      amountBaseUnits: 0n,
      feeBaseUnits,
    }));
  }

  /**
   * Unjail validator sendiri setelah masa jail downtime selesai.
   * Hanya validator jailed itu sendiri; jail double-sign permanen.
   */
  unjail(wallet, options = {}) {
    const { feeZelStr = DRAFT_DEFAULT_FEE_ZEL } = options ?? {};
    const feeBaseUnits = parseZelAmount(feeZelStr);
    return this.send(wallet, () => ({
      kind: "unjail",
      to: wallet.address,
      amountBaseUnits: 0n,
      feeBaseUnits,
    }));
  }

  /**
   * Deploy contract WASM. `codeBytes` Uint8Array (atau hex string),
   * `initArgsObj` objek JSON argumen init (konvensi contoh resmi).
   * Fee default contractMaxFeeBaseUnits(gasLimit); `feeZelStr` menimpa.
   * Alamat contract ada di `outcome.contract_address` setelah final.
   */
  deployContract(wallet, codeBytes, initArgsObj = {}, options = {}) {
    const {
      attachedZelStr = "0",
      gasLimit = DRAFT_DEFAULT_GAS_LIMIT,
      feeZelStr,
    } = options ?? {};
    const contractCodeHex =
      typeof codeBytes === "string"
        ? normalizeHex(codeBytes, "codeBytes")
        : bytesToHex(toBytes(codeBytes, "codeBytes"));
    const contractArgsHex = bytesToHex(encodeContractArgs(initArgsObj));
    const amountBaseUnits = parseZelAmount(attachedZelStr);
    const feeBaseUnits =
      feeZelStr !== undefined && feeZelStr !== null
        ? parseZelAmount(feeZelStr)
        : contractMaxFeeBaseUnits(gasLimit);
    return this.send(wallet, () => ({
      kind: "deploy_contract",
      to: wallet.address,
      amountBaseUnits,
      feeBaseUnits,
      contractCodeHex,
      contractArgsHex,
      gasLimit,
    }));
  }

  /**
   * Call method contract dengan argumen objek JSON. Fee default
   * contractMaxFeeBaseUnits(gasLimit); `feeZelStr` menimpa.
   */
  callContract(wallet, contract, method, argsObj = {}, options = {}) {
    const {
      attachedZelStr = "0",
      gasLimit = DRAFT_DEFAULT_GAS_LIMIT,
      feeZelStr,
    } = options ?? {};
    if (!isValidAddress(contract)) {
      throw new Error(`alamat contract tidak valid: ${contract}`);
    }
    const contractArgsHex = bytesToHex(encodeContractArgs(argsObj));
    const amountBaseUnits = parseZelAmount(attachedZelStr);
    const feeBaseUnits =
      feeZelStr !== undefined && feeZelStr !== null
        ? parseZelAmount(feeZelStr)
        : contractMaxFeeBaseUnits(gasLimit);
    return this.send(wallet, () => ({
      kind: "call_contract",
      to: contract,
      amountBaseUnits,
      feeBaseUnits,
      contractArgsHex,
      method,
      gasLimit,
    }));
  }
  // ---- Faucet contract ----

  /**
   * Faucet contract status (view): contract balance, claim amount,
   * cooldown blocks, and — when `address` is given — that address's
   * last/next claim height, remaining cooldown blocks, and can_claim.
   * Amounts in `return_json` are base-unit strings.
   */
  faucetStatus(faucet, address) {
    return this.viewContract(
      faucet,
      "status",
      address ? { address } : {},
      address ? { caller: address } : {},
    );
  }

  /**
   * Claim from the on-chain faucet contract, signed by `wallet`. The
   * contract enforces the per-address cooldown; a claim inside the
   * cooldown finalizes with `outcome.status === "failed"` and the
   * cooldown message in `outcome.error`. The wallet must already hold
   * the max fee (see FAUCET_CLAIM_GAS_LIMIT) — a zero-balance wallet
   * first needs fee dust, e.g. from the faucet service's relayer
   * endpoint `POST /api/claim-fee`.
   */
  claimFaucet(wallet, faucet, options = {}) {
    const { gasLimit = FAUCET_CLAIM_GAS_LIMIT, ...rest } = options ?? {};
    return this.callContract(wallet, faucet, "claim", {}, { ...rest, gasLimit });
  }

  // ---- Swap AMM (Fase 5) ----

  /** Info pool AMM: reserve ZEL/token, total LP, alamat token. */
  poolInfo(amm) {
    return this.viewContract(amm, "pool_info", {});
  }

  /** Quote swap; amountBaseUnits string/BigInt base unit. */
  quoteSwap(amm, zelIn, amountBaseUnits) {
    return this.viewContract(amm, zelIn ? "quote_zel_in" : "quote_token_in", {
      amount: String(amountBaseUnits),
    });
  }

  /** Saldo token ZRC-20 satu alamat. */
  tokenBalance(token, address) {
    return this.viewContract(token, "balance_of", { address });
  }

  /**
   * Approve spender (mis. pool AMM) menarik token ZRC-20 sebesar persis
   * amountBaseUnits (menimpa allowance lama). Bila operasi sesudah
   * approve gagal, allowance tetap ada: pakai withExactAllowance /
   * varian *WithAllowance agar sisa otomatis di-reset ke 0.
   */
  approveToken(wallet, token, spender, amountBaseUnits, options = {}) {
    return this.callContract(
      wallet,
      token,
      "approve",
      { spender, amount: String(amountBaseUnits) },
      { gasLimit: 2_000_000, ...options },
    );
  }

  /** Allowance ZRC-20 saat ini (bigint base unit) owner→spender. */
  async tokenAllowance(token, owner, spender) {
    const result = await this.viewContract(token, "allowance", { owner, spender });
    const allowance = result?.return_json?.allowance;
    if (typeof allowance !== "string" || !/^[0-9]+$/.test(allowance)) {
      throw new Error("respons allowance token tidak valid");
    }
    return BigInt(allowance);
  }

  /** Reset allowance spender ke 0 agar tidak ada sisa yang dapat ditarik. */
  resetAllowance(wallet, token, spender, options = {}) {
    return this.approveToken(wallet, token, spender, 0n, options);
  }

  /**
   * Jalankan operasi dengan allowance persis kebutuhan + jaminan tidak
   * ada sisa allowance berbahaya sesudahnya:
   * approve persis tiap {token, spender, amountBaseUnits}, jalankan
   * execute(), lalu apa pun hasilnya allowance dicek dan sisa > 0
   * di-reset ke 0. Menutup kasus swap gagal setelah approve berhasil.
   * Bila reset gagal padahal operasi sukses, error menyebut tx_id.
   */
  async withExactAllowance(wallet, approvals, execute, options = {}) {
    const approved = [];
    let outcome;
    let failure = null;
    try {
      for (const { token, spender, amountBaseUnits } of approvals) {
        ensureContractSuccess(
          await this.approveToken(wallet, token, spender, amountBaseUnits, options),
          "Approve",
        );
        approved.push({ token, spender });
      }
      outcome = ensureContractSuccess(await execute(), "Operasi");
    } catch (error) {
      failure = error;
    }
    const cleanupErrors = [];
    for (const { token, spender } of approved) {
      try {
        const residual = await this.tokenAllowance(token, wallet.address, spender);
        if (residual > 0n) {
          ensureContractSuccess(
            await this.resetAllowance(wallet, token, spender, options),
            "Reset allowance",
          );
        }
      } catch (error) {
        cleanupErrors.push(
          `sisa allowance untuk spender ${spender} gagal di-reset: ${error.message}`,
        );
      }
    }
    if (cleanupErrors.length) {
      const cleanup = cleanupErrors.join("; ");
      if (!failure) {
        throw new Error(
          `operasi final (tx_id ${outcome.tx_id}) tetapi cleanup allowance gagal: ${cleanup}. ` +
            "Reset allowance manual ke 0 sebelum memakai spender ini lagi",
        );
      }
      throw new Error(`${failure.message}; cleanup allowance juga gagal: ${cleanup}`);
    }
    if (failure) throw failure;
    return outcome;
  }

  /** Swap ZEL menjadi token pool. minOutBaseUnits = proteksi slippage. */
  swapZelForToken(wallet, amm, zelInStr, minOutBaseUnits, options = {}) {
    const { deadlineHeight = 0, ...rest } = options ?? {};
    return this.callContract(
      wallet,
      amm,
      "swap_zel_for_token",
      { min_out: String(minOutBaseUnits), deadline_height: deadlineHeight },
      { attachedZelStr: zelInStr, gasLimit: 5_000_000, ...rest },
    );
  }

  /** Swap token menjadi ZEL. Wajib approveToken ke pool lebih dulu. */
  swapTokenForZel(wallet, amm, tokenInBaseUnits, minOutBaseUnits, options = {}) {
    const { deadlineHeight = 0, ...rest } = options ?? {};
    return this.callContract(
      wallet,
      amm,
      "swap_token_for_zel",
      {
        token_amount: String(tokenInBaseUnits),
        min_out: String(minOutBaseUnits),
        deadline_height: deadlineHeight,
      },
      { gasLimit: 5_000_000, ...rest },
    );
  }

  /** Tambah likuiditas ZEL + token (wajib approveToken dulu). */
  addLiquidity(wallet, amm, zelInStr, tokenInBaseUnits, minLpBaseUnits, options = {}) {
    const { deadlineHeight = 0, ...rest } = options ?? {};
    return this.callContract(
      wallet,
      amm,
      "add_liquidity",
      {
        token_amount: String(tokenInBaseUnits),
        min_lp: String(minLpBaseUnits),
        deadline_height: deadlineHeight,
      },
      { attachedZelStr: zelInStr, gasLimit: 5_000_000, ...rest },
    );
  }

  /** Wrap ZEL menjadi WZEL 1:1 (deposit ke contract WZEL). */
  wrapZel(wallet, wzel, zelInStr, options = {}) {
    return this.callContract(wallet, wzel, "deposit", {}, {
      attachedZelStr: zelInStr,
      gasLimit: 2_000_000,
      ...options,
    });
  }

  /** Unwrap WZEL menjadi ZEL 1:1 (withdraw dari contract WZEL). */
  unwrapZel(wallet, wzel, amountBaseUnits, options = {}) {
    return this.callContract(
      wallet,
      wzel,
      "withdraw",
      { amount: String(amountBaseUnits) },
      { gasLimit: 2_000_000, ...options },
    );
  }

  /** Quote pool generik; aIn true = sisi A masuk, false = sisi B. */
  quotePool(amm, aIn, amountBaseUnits) {
    return this.viewContract(amm, aIn ? "quote_a_in" : "quote_b_in", {
      amount: String(amountBaseUnits),
    });
  }

  /**
   * Swap pool generik (native atau token-token). Sisi token wajib
   * approveToken ke pool lebih dulu; sisi native lampirkan lewat
   * options.attachedZelStr.
   */
  swapPool(wallet, amm, aIn, amountBaseUnits, minOutBaseUnits, options = {}) {
    const { deadlineHeight = 0, ...rest } = options ?? {};
    return this.callContract(
      wallet,
      amm,
      aIn ? "swap_a_for_b" : "swap_b_for_a",
      {
        amount: String(amountBaseUnits),
        min_out: String(minOutBaseUnits),
        deadline_height: deadlineHeight,
      },
      { gasLimit: 5_000_000, ...rest },
    );
  }

  /** Tambah likuiditas pool token-token (approve kedua token dulu). */
  addLiquidityTokens(wallet, amm, amountABaseUnits, amountBBaseUnits, minLpBaseUnits, options = {}) {
    const { deadlineHeight = 0, ...rest } = options ?? {};
    return this.callContract(
      wallet,
      amm,
      "add_liquidity_tokens",
      {
        amount_a: String(amountABaseUnits),
        amount_b: String(amountBBaseUnits),
        min_lp: String(minLpBaseUnits),
        deadline_height: deadlineHeight,
      },
      { gasLimit: 5_000_000, ...rest },
    );
  }

  /** Swap token→ZEL dengan approve persis + reset sisa allowance. */
  swapTokenForZelWithAllowance(wallet, amm, token, tokenInBaseUnits, minOutBaseUnits, options = {}) {
    return this.withExactAllowance(
      wallet,
      [{ token, spender: amm, amountBaseUnits: tokenInBaseUnits }],
      () => this.swapTokenForZel(wallet, amm, tokenInBaseUnits, minOutBaseUnits, options),
    );
  }

  /**
   * Swap pool generik dengan approve persis + reset sisa allowance.
   * options.tokenInAddress: alamat token sisi masuk; kosongkan bila sisi
   * masuk native ZEL (options.attachedZelStr).
   */
  swapPoolWithAllowance(wallet, amm, aIn, amountBaseUnits, minOutBaseUnits, options = {}) {
    const { tokenInAddress, ...rest } = options ?? {};
    const approvals = tokenInAddress
      ? [{ token: tokenInAddress, spender: amm, amountBaseUnits }]
      : [];
    return this.withExactAllowance(wallet, approvals, () =>
      this.swapPool(wallet, amm, aIn, amountBaseUnits, minOutBaseUnits, rest),
    );
  }

  /** Tambah likuiditas ZEL+token dengan approve persis + reset sisa. */
  addLiquidityWithAllowance(wallet, amm, token, zelInStr, tokenInBaseUnits, minLpBaseUnits, options = {}) {
    return this.withExactAllowance(
      wallet,
      [{ token, spender: amm, amountBaseUnits: tokenInBaseUnits }],
      () => this.addLiquidity(wallet, amm, zelInStr, tokenInBaseUnits, minLpBaseUnits, options),
    );
  }

  /** Tambah likuiditas token-token: approve persis kedua token + reset sisa. */
  addLiquidityTokensWithAllowance(wallet, amm, tokenA, tokenB, amountABaseUnits, amountBBaseUnits, minLpBaseUnits, options = {}) {
    return this.withExactAllowance(
      wallet,
      [
        { token: tokenA, spender: amm, amountBaseUnits: amountABaseUnits },
        { token: tokenB, spender: amm, amountBaseUnits: amountBBaseUnits },
      ],
      () =>
        this.addLiquidityTokens(
          wallet, amm, amountABaseUnits, amountBBaseUnits, minLpBaseUnits, options,
        ),
    );
  }

  /** Tarik likuiditas sebesar LP yang dimiliki. */
  removeLiquidity(wallet, amm, lpBaseUnits, minZelBaseUnits, minTokenBaseUnits, options = {}) {
    const { deadlineHeight = 0, ...rest } = options ?? {};
    return this.callContract(
      wallet,
      amm,
      "remove_liquidity",
      {
        lp_amount: String(lpBaseUnits),
        min_zel: String(minZelBaseUnits),
        min_token: String(minTokenBaseUnits),
        deadline_height: deadlineHeight,
      },
      { gasLimit: 5_000_000, ...rest },
    );
  }
}
