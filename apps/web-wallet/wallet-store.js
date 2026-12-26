// Multi-wallet encrypted storage for the ZELES web wallet.
//
// Split out of app.js (no DOM) so the storage, migration, and switching
// rules are unit-testable in Node. The pattern follows the usual
// built-in-wallet shape: non-secret wallet metadata (id, label, last
// known address) sits beside one independently encrypted payload per
// wallet, each with its own password, salt, and iteration count. Only
// one wallet is ever unlocked in a tab; switching decrypts the target
// wallet with that wallet's password.
//
// Storage layout (localStorage):
//   zeles.wallets.v2  { v: 2, activeWalletId, wallets: [
//     { id, label, createdAt, address, accountIndex, accountLabels,
//       blob: { v, kdf, iterations, cipher, salt, iv, ciphertext } } ] }
//   zeles.wallet.v1   legacy single-wallet blob (pre-multi-wallet).
//
// Migration is non-destructive: a legacy blob becomes the first wallet
// with its ciphertext copied verbatim (same salt/IV/password), the v2
// record is written and re-read for verification, and only then is the
// legacy key removed. If the v2 write fails, the legacy key stays put
// and the migrated wallet is still usable from memory, so a user can
// never be locked out of their only encrypted copy by the migration.
// If both keys exist with different ciphertext (e.g. an older build
// wrote a wallet after migration), the legacy wallet is appended
// instead of being dropped.

export const LEGACY_STORAGE_KEY = "zeles.wallet.v1";
export const WALLETS_STORAGE_KEY = "zeles.wallets.v2";
export const LEGACY_ACCOUNT_LABELS_KEY = "zeles.accountLabels";
// New wallets (and re-encryption after a successful unlock) use
// PBKDF2-HMAC-SHA256 at 310k iterations. Stored blobs carry their own
// iteration count, so wallets created at the older 210k still unlock.
export const PBKDF2_ITERATIONS = 310_000;
export const LEGACY_PBKDF2_ITERATIONS = 210_000;
const MIN_ITERATIONS = 100_000;
const MAX_ITERATIONS = 2_000_000;
export const MAX_WALLET_LABEL = 40;

function bytesToB64(bytes) {
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin);
}
function b64ToBytes(b64) {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export function cleanWalletLabel(label, fallback) {
  const clean = String(label ?? "").trim().slice(0, MAX_WALLET_LABEL);
  return clean || fallback;
}

function isValidBlob(blob) {
  return Boolean(blob) && typeof blob === "object" &&
    typeof blob.salt === "string" && blob.salt.length > 0 &&
    typeof blob.iv === "string" && blob.iv.length > 0 &&
    typeof blob.ciphertext === "string" && blob.ciphertext.length > 0;
}

function blobIterations(blob) {
  const iterations = Number.isInteger(blob?.iterations)
    ? blob.iterations
    : LEGACY_PBKDF2_ITERATIONS;
  if (iterations < MIN_ITERATIONS || iterations > MAX_ITERATIONS) {
    throw new Error("Stored wallet data is not recognized.");
  }
  return iterations;
}

function publicMeta(wallet) {
  return {
    id: wallet.id,
    label: wallet.label,
    createdAt: wallet.createdAt ?? null,
    address: wallet.address ?? null,
    accountIndex: Number.isInteger(wallet.accountIndex)
      ? wallet.accountIndex
      : null,
    accountLabels: { ...(wallet.accountLabels || {}) },
  };
}

export function createWalletStore(storage, {
  cryptoImpl = globalThis.crypto,
  iterations = PBKDF2_ITERATIONS,
  now = () => Date.now(),
  randomId = null,
} = {}) {
  if (!storage) throw new Error("Wallet storage is unavailable.");
  let cache = null; // parsed v2 record (with blobs), after migration

  function nextId() {
    if (randomId) return randomId();
    const rand = cryptoImpl.getRandomValues(new Uint8Array(6));
    return `wallet-${now().toString(36)}-${bytesToB64(rand)
      .replace(/[^a-zA-Z0-9]/g, "").slice(0, 8).toLowerCase()}`;
  }

  function parseRecord(raw, what) {
    try {
      return JSON.parse(raw);
    } catch {
      // Never overwrite or delete data we cannot parse: it may be the
      // user's only encrypted copy.
      throw new Error(
        `Stored ${what} data is not recognized. It has been left untouched.`,
      );
    }
  }

  function normalizeRecord(record) {
    if (!record || record.v !== 2 || !Array.isArray(record.wallets)) {
      throw new Error(
        "Stored wallet data is not recognized. It has been left untouched.",
      );
    }
    const wallets = [];
    const seen = new Set();
    for (const wallet of record.wallets) {
      if (!wallet || typeof wallet.id !== "string" || !wallet.id ||
          seen.has(wallet.id) || !isValidBlob(wallet.blob)) {
        throw new Error(
          "Stored wallet data is not recognized. It has been left untouched.",
        );
      }
      seen.add(wallet.id);
      wallets.push({
        id: wallet.id,
        label: cleanWalletLabel(wallet.label, `Wallet ${wallets.length + 1}`),
        createdAt: wallet.createdAt ?? null,
        address: typeof wallet.address === "string" ? wallet.address : null,
        accountIndex: Number.isInteger(wallet.accountIndex)
          ? wallet.accountIndex
          : null,
        accountLabels: wallet.accountLabels &&
            typeof wallet.accountLabels === "object"
          ? { ...wallet.accountLabels }
          : {},
        blob: wallet.blob,
      });
    }
    const activeWalletId = wallets.some((w) => w.id === record.activeWalletId)
      ? record.activeWalletId
      : (wallets[0]?.id ?? null);
    return { v: 2, activeWalletId, wallets };
  }

  function persist(record) {
    storage.setItem(WALLETS_STORAGE_KEY, JSON.stringify(record));
    // Re-read and re-validate so a torn write is detected before any
    // legacy copy is removed.
    const reread = storage.getItem(WALLETS_STORAGE_KEY);
    normalizeRecord(parseRecord(reread, "wallet"));
  }

  function legacyAccountLabels() {
    try {
      const parsed = JSON.parse(
        storage.getItem(LEGACY_ACCOUNT_LABELS_KEY) || "{}",
      );
      return parsed && typeof parsed === "object" ? parsed : {};
    } catch {
      return {};
    }
  }

  // Load (and, when needed, migrate) the wallet record. Throws only
  // when stored data is present but unrecognized; in that case nothing
  // has been modified.
  function load() {
    if (cache) return cache;
    const rawV2 = storage.getItem(WALLETS_STORAGE_KEY);
    const rawLegacy = storage.getItem(LEGACY_STORAGE_KEY);
    let record = rawV2
      ? normalizeRecord(parseRecord(rawV2, "wallet"))
      : { v: 2, activeWalletId: null, wallets: [] };

    if (rawLegacy) {
      const legacyBlob = parseRecord(rawLegacy, "wallet");
      if (!isValidBlob(legacyBlob)) {
        throw new Error(
          "Stored wallet data is not recognized. It has been left untouched.",
        );
      }
      const alreadyMigrated = record.wallets.some(
        (w) => w.blob.ciphertext === legacyBlob.ciphertext &&
          w.blob.salt === legacyBlob.salt,
      );
      if (!alreadyMigrated) {
        // The pre-multi-wallet wallet becomes a regular wallet, first
        // in the list when it is the only one. Its blob is copied
        // verbatim, so the existing password keeps working unchanged.
        let id = "wallet-legacy-1";
        let suffix = 2;
        while (record.wallets.some((w) => w.id === id)) {
          id = `wallet-legacy-${suffix++}`;
        }
        const migrated = {
          id,
          label: `Wallet ${record.wallets.length + 1}`,
          createdAt: null,
          address: null,
          accountIndex: null,
          accountLabels: record.wallets.length === 0
            ? legacyAccountLabels()
            : {},
          blob: legacyBlob,
        };
        record = {
          v: 2,
          activeWalletId: record.activeWalletId ?? id,
          wallets: [...record.wallets, migrated],
        };
      }
      try {
        persist(record);
        // The v2 copy is verified on disk; the legacy key (and the
        // now-embedded legacy account labels) can go.
        storage.removeItem(LEGACY_STORAGE_KEY);
        if (record.wallets.length === 1) {
          try { storage.removeItem(LEGACY_ACCOUNT_LABELS_KEY); } catch {}
        }
      } catch {
        // Keep the legacy key as the durable copy and serve the
        // migrated record from memory; the next successful write
        // completes the migration. Unlocking still works either way.
      }
    }
    cache = record;
    return cache;
  }

  function save(record) {
    persist(record);
    cache = record;
    // A successful v2 write also completes any pending migration.
    try {
      if (storage.getItem(LEGACY_STORAGE_KEY)) {
        storage.removeItem(LEGACY_STORAGE_KEY);
      }
    } catch { /* legacy cleanup is best-effort once v2 is durable */ }
  }

  function findWallet(record, walletId) {
    const wallet = record.wallets.find((w) => w.id === walletId);
    if (!wallet) throw new Error("That wallet was not found on this device.");
    return wallet;
  }

  async function deriveKey(password, saltBytes, kdfIterations) {
    const material = await cryptoImpl.subtle.importKey(
      "raw", new TextEncoder().encode(password), "PBKDF2", false,
      ["deriveKey"],
    );
    return cryptoImpl.subtle.deriveKey(
      { name: "PBKDF2", hash: "SHA-256", salt: saltBytes, iterations: kdfIterations },
      material,
      { name: "AES-GCM", length: 256 },
      false,
      ["encrypt", "decrypt"],
    );
  }

  async function encryptBlob(key, saltB64, data, kdfIterations) {
    const iv = cryptoImpl.getRandomValues(new Uint8Array(12));
    const ciphertext = await cryptoImpl.subtle.encrypt(
      { name: "AES-GCM", iv },
      key,
      new TextEncoder().encode(JSON.stringify(data)),
    );
    return {
      v: 1,
      kdf: "PBKDF2-HMAC-SHA256",
      iterations: kdfIterations,
      cipher: "AES-GCM-256",
      salt: saltB64,
      iv: bytesToB64(iv),
      ciphertext: bytesToB64(new Uint8Array(ciphertext)),
    };
  }

  async function decryptBlob(blob, password) {
    const kdfIterations = blobIterations(blob);
    const key = await deriveKey(password, b64ToBytes(blob.salt), kdfIterations);
    let plain;
    try {
      plain = await cryptoImpl.subtle.decrypt(
        { name: "AES-GCM", iv: b64ToBytes(blob.iv) },
        key,
        b64ToBytes(blob.ciphertext),
      );
    } catch {
      throw new Error("Incorrect password.");
    }
    return {
      data: JSON.parse(new TextDecoder().decode(plain)),
      key,
      saltB64: blob.salt,
      iterations: kdfIterations,
    };
  }

  return {
    // Public metadata only; blobs never leave this module except
    // through decrypt/unlock of a specific wallet.
    list() {
      const record = load();
      return {
        wallets: record.wallets.map(publicMeta),
        activeWalletId: record.activeWalletId,
      };
    },
    hasWallets() {
      return load().wallets.length > 0;
    },
    activeWallet() {
      const record = load();
      const wallet = record.wallets.find(
        (w) => w.id === record.activeWalletId,
      );
      return wallet ? publicMeta(wallet) : null;
    },
    getWallet(walletId) {
      const wallet = load().wallets.find((w) => w.id === walletId);
      return wallet ? publicMeta(wallet) : null;
    },
    setActive(walletId) {
      const record = load();
      findWallet(record, walletId);
      if (record.activeWalletId !== walletId) {
        save({ ...record, activeWalletId: walletId });
      }
      return publicMeta(findWallet(load(), walletId));
    },
    rename(walletId, label) {
      const record = load();
      const clean = cleanWalletLabel(label, "");
      if (!clean) throw new Error("Enter a name for this wallet.");
      findWallet(record, walletId);
      save({
        ...record,
        wallets: record.wallets.map((w) =>
          w.id === walletId ? { ...w, label: clean } : w),
      });
      return publicMeta(findWallet(load(), walletId));
    },
    updateMeta(walletId, patch) {
      const record = load();
      if (!record.wallets.some((w) => w.id === walletId)) return null;
      save({
        ...record,
        wallets: record.wallets.map((w) => {
          if (w.id !== walletId) return w;
          return {
            ...w,
            address: typeof patch.address === "string"
              ? patch.address
              : w.address,
            accountIndex: Number.isInteger(patch.accountIndex)
              ? patch.accountIndex
              : w.accountIndex,
            accountLabels: patch.accountLabels &&
                typeof patch.accountLabels === "object"
              ? { ...patch.accountLabels }
              : w.accountLabels,
          };
        }),
      });
      return publicMeta(findWallet(load(), walletId));
    },
    // Forget one wallet. Other wallets, and the active selection
    // (falling back to the first remaining wallet), are untouched.
    remove(walletId) {
      const record = load();
      const removed = findWallet(record, walletId);
      const wallets = record.wallets.filter((w) => w.id !== walletId);
      const activeWalletId = record.activeWalletId === walletId
        ? (wallets[0]?.id ?? null)
        : record.activeWalletId;
      save({ v: 2, activeWalletId, wallets });
      return {
        removed: publicMeta(removed),
        wasActive: record.activeWalletId === walletId,
        activeWalletId,
        remaining: wallets.length,
      };
    },
    // Encrypt a brand-new wallet under its own password and make it
    // the active wallet. Existing wallets are never overwritten.
    async addWallet({ label, password, data, address = null }) {
      const record = load();
      const salt = cryptoImpl.getRandomValues(new Uint8Array(16));
      const saltB64 = bytesToB64(salt);
      const key = await deriveKey(password, salt, iterations);
      const blob = await encryptBlob(key, saltB64, data, iterations);
      const wallet = {
        id: nextId(),
        label: cleanWalletLabel(label, `Wallet ${record.wallets.length + 1}`),
        createdAt: now(),
        address,
        accountIndex: Number.isInteger(data?.accountIndex)
          ? data.accountIndex
          : null,
        accountLabels: {},
        blob,
      };
      save({
        v: 2,
        activeWalletId: wallet.id,
        wallets: [...record.wallets, wallet],
      });
      return { wallet: publicMeta(wallet), key, saltB64, iterations };
    },
    // Decrypt one wallet with its password. Used to verify the
    // password before signing and to reveal the seed phrase; it does
    // not change which wallet is active.
    async decrypt(walletId, password) {
      const wallet = findWallet(load(), walletId);
      const result = await decryptBlob(wallet.blob, password);
      return { ...result, wallet: publicMeta(wallet) };
    },
    // Unlock (or switch to) a wallet: decrypt with its password, mark
    // it active, and transparently upgrade a legacy iteration count
    // for that wallet only. A wrong password changes nothing, so the
    // previously active wallet stays active.
    async unlock(walletId, password) {
      const record = load();
      const wallet = findWallet(record, walletId);
      let { data, key, saltB64, iterations: blobKdf } =
        await decryptBlob(wallet.blob, password);
      let upgradedBlob = null;
      if (blobKdf < iterations) {
        try {
          const salt = cryptoImpl.getRandomValues(new Uint8Array(16));
          const upgradedKey = await deriveKey(password, salt, iterations);
          upgradedBlob = await encryptBlob(
            upgradedKey, bytesToB64(salt), data, iterations,
          );
          key = upgradedKey;
          saltB64 = bytesToB64(salt);
          blobKdf = iterations;
        } catch {
          upgradedBlob = null; // the old blob still works
        }
      }
      try {
        save({
          v: 2,
          activeWalletId: walletId,
          wallets: record.wallets.map((w) =>
            w.id === walletId && upgradedBlob
              ? { ...w, blob: upgradedBlob }
              : w),
        });
      } catch {
        // Unlock proceeds even if persisting the active selection (or
        // the KDF upgrade) fails; the stored blob remains valid.
        cache = { ...record, activeWalletId: walletId };
      }
      return {
        data, key, saltB64, iterations: blobKdf,
        wallet: publicMeta(findWallet(load(), walletId)),
      };
    },
    // Re-encrypt an existing wallet's payload with the session key
    // (e.g. after switching the account index within that wallet).
    async savePayload(walletId, key, saltB64, data, kdfIterations) {
      const record = load();
      findWallet(record, walletId);
      const blob = await encryptBlob(
        key, saltB64, data, kdfIterations || iterations,
      );
      save({
        ...record,
        wallets: record.wallets.map((w) =>
          w.id === walletId ? { ...w, blob } : w),
      });
    },
  };
}
