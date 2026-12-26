import assert from "node:assert/strict";
import test from "node:test";

import {
  createWalletStore,
  LEGACY_ACCOUNT_LABELS_KEY,
  LEGACY_STORAGE_KEY,
  PBKDF2_ITERATIONS,
  WALLETS_STORAGE_KEY,
} from "./wallet-store.js";

// In-memory localStorage stand-in.
function fakeStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (key) => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => { map.set(key, String(value)); },
    removeItem: (key) => { map.delete(key); },
    dump: () => Object.fromEntries(map),
  };
}

const PHRASE_A = Array(24).fill("alpha").join(" ");
const PHRASE_B = Array(24).fill("bravo").join(" ");
const DATA_A = { phrase: PHRASE_A, passphrase: "", accountIndex: 2 };
const DATA_B = { phrase: PHRASE_B, passphrase: "extra", accountIndex: 0 };

// Build a blob exactly the way the pre-multi-wallet build did:
// PBKDF2-HMAC-SHA256 (legacy 210k) + AES-GCM-256, base64 fields.
async function legacyBlob(password, data, iterations = 210_000) {
  const salt = crypto.getRandomValues(new Uint8Array(16));
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const material = await crypto.subtle.importKey(
    "raw", new TextEncoder().encode(password), "PBKDF2", false,
    ["deriveKey"],
  );
  const key = await crypto.subtle.deriveKey(
    { name: "PBKDF2", hash: "SHA-256", salt, iterations },
    material, { name: "AES-GCM", length: 256 }, false, ["encrypt"],
  );
  const ciphertext = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv }, key,
    new TextEncoder().encode(JSON.stringify(data)),
  );
  const b64 = (bytes) => Buffer.from(bytes).toString("base64");
  return {
    v: 1,
    kdf: "PBKDF2-HMAC-SHA256",
    iterations,
    cipher: "AES-GCM-256",
    salt: b64(salt),
    iv: b64(iv),
    ciphertext: b64(new Uint8Array(ciphertext)),
  };
}

function store(storage, extra = {}) {
  let n = 0;
  return createWalletStore(storage, {
    // Keep the suite fast; production uses PBKDF2_ITERATIONS (310k).
    iterations: 100_000,
    randomId: () => `wallet-test-${++n}`,
    now: () => 1_700_000_000_000,
    ...extra,
  });
}

test("legacy single wallet migrates to first wallet and still unlocks", async () => {
  const blob = await legacyBlob("correct horse", DATA_A);
  const storage = fakeStorage({
    [LEGACY_STORAGE_KEY]: JSON.stringify(blob),
    [LEGACY_ACCOUNT_LABELS_KEY]: JSON.stringify({ 0: "Main", 2: "Savings" }),
  });
  const wallets = store(storage);

  const { wallets: list, activeWalletId } = wallets.list();
  assert.equal(list.length, 1);
  assert.equal(list[0].label, "Wallet 1");
  assert.equal(activeWalletId, list[0].id);
  assert.deepEqual(list[0].accountLabels, { 0: "Main", 2: "Savings" });

  // Migration is durable: v2 written, legacy keys removed, and the
  // ciphertext was copied verbatim (same salt/IV/password).
  const dump = storage.dump();
  assert.equal(dump[LEGACY_STORAGE_KEY], undefined);
  assert.equal(dump[LEGACY_ACCOUNT_LABELS_KEY], undefined);
  const record = JSON.parse(dump[WALLETS_STORAGE_KEY]);
  assert.equal(record.wallets[0].blob.ciphertext, blob.ciphertext);
  assert.equal(record.wallets[0].blob.salt, blob.salt);

  // The old password unlocks the migrated wallet; a wrong one does not.
  await assert.rejects(
    wallets.unlock(list[0].id, "wrong password"),
    /Incorrect password/,
  );
  const unlocked = await wallets.unlock(list[0].id, "correct horse");
  assert.deepEqual(unlocked.data, DATA_A);
});

test("migration survives a storage write failure without losing the wallet", async () => {
  const blob = await legacyBlob("correct horse", DATA_A);
  const storage = fakeStorage({
    [LEGACY_STORAGE_KEY]: JSON.stringify(blob),
  });
  const realSet = storage.setItem;
  let failWrites = true;
  storage.setItem = (key, value) => {
    if (failWrites && key === WALLETS_STORAGE_KEY) {
      throw new Error("QuotaExceededError");
    }
    realSet(key, value);
  };
  const wallets = store(storage);

  // The migrated wallet is listed and unlockable from memory, and the
  // legacy copy is still on disk.
  const { wallets: list } = wallets.list();
  assert.equal(list.length, 1);
  assert.notEqual(storage.dump()[LEGACY_STORAGE_KEY], undefined);
  const unlocked = await wallets.unlock(list[0].id, "correct horse");
  assert.deepEqual(unlocked.data, DATA_A);

  // Once writes work again, the next save completes the migration.
  failWrites = false;
  wallets.rename(list[0].id, "Main wallet");
  assert.equal(storage.dump()[LEGACY_STORAGE_KEY], undefined);
  assert.equal(wallets.list().wallets[0].label, "Main wallet");
});

test("legacy wallet beside an existing v2 record is appended, not dropped", async () => {
  const storage = fakeStorage();
  const wallets = store(storage);
  const added = await wallets.addWallet({
    label: "First", password: "password-a", data: DATA_A,
  });
  // Simulate an older build writing a different single wallet later.
  const blob = await legacyBlob("password-b", DATA_B);
  storage.setItem(LEGACY_STORAGE_KEY, JSON.stringify(blob));

  const reopened = store(storage);
  const { wallets: list, activeWalletId } = reopened.list();
  assert.equal(list.length, 2);
  assert.equal(activeWalletId, added.wallet.id);
  assert.equal(storage.dump()[LEGACY_STORAGE_KEY], undefined);
  const migrated = list.find((w) => w.id !== added.wallet.id);
  const unlocked = await reopened.unlock(migrated.id, "password-b");
  assert.deepEqual(unlocked.data, DATA_B);
});

test("multiple wallets keep separate passwords; switching needs the target password", async () => {
  const storage = fakeStorage();
  const wallets = store(storage);
  const a = await wallets.addWallet({
    label: "Alpha", password: "password-a", data: DATA_A,
    address: "zel-aaa",
  });
  const b = await wallets.addWallet({
    password: "password-b", data: DATA_B, address: "zel-bbb",
  });
  assert.equal(b.wallet.label, "Wallet 2"); // default label
  assert.equal(wallets.activeWallet().id, b.wallet.id);

  // Wallet A's password must not open wallet B and vice versa, and a
  // failed switch leaves the active wallet unchanged.
  await assert.rejects(wallets.unlock(a.wallet.id, "password-b"),
    /Incorrect password/);
  assert.equal(wallets.activeWallet().id, b.wallet.id);
  await assert.rejects(wallets.decrypt(b.wallet.id, "password-a"),
    /Incorrect password/);

  const switched = await wallets.unlock(a.wallet.id, "password-a");
  assert.deepEqual(switched.data, DATA_A);
  assert.equal(wallets.activeWallet().id, a.wallet.id);

  // Active selection persists across a fresh store instance (reload).
  const reopened = store(storage);
  assert.equal(reopened.activeWallet().id, a.wallet.id);
  assert.deepEqual(
    reopened.list().wallets.map((w) => [w.label, w.address]),
    [["Alpha", "zel-aaa"], ["Wallet 2", "zel-bbb"]],
  );
});

test("rename trims, caps length, and rejects empty names", async () => {
  const storage = fakeStorage();
  const wallets = store(storage);
  const a = await wallets.addWallet({
    password: "password-a", data: DATA_A,
  });
  const renamed = wallets.rename(a.wallet.id, "  Savings  ");
  assert.equal(renamed.label, "Savings");
  assert.equal(
    wallets.rename(a.wallet.id, "x".repeat(80)).label.length, 40);
  assert.throws(() => wallets.rename(a.wallet.id, "   "), /Enter a name/);
  assert.throws(() => wallets.rename("nope", "Name"), /not found/);
});

test("forget removes only that wallet and falls back for the active one", async () => {
  const storage = fakeStorage();
  const wallets = store(storage);
  const a = await wallets.addWallet({
    label: "Alpha", password: "password-a", data: DATA_A,
  });
  const b = await wallets.addWallet({
    label: "Bravo", password: "password-b", data: DATA_B,
  });
  const c = await wallets.addWallet({
    label: "Charlie", password: "password-c", data: DATA_A,
  });
  wallets.setActive(b.wallet.id);

  // Forgetting a non-active wallet keeps the active selection.
  let result = wallets.remove(a.wallet.id);
  assert.equal(result.wasActive, false);
  assert.equal(result.remaining, 2);
  assert.equal(wallets.activeWallet().id, b.wallet.id);

  // Forgetting the active wallet falls back to the first remaining.
  result = wallets.remove(b.wallet.id);
  assert.equal(result.wasActive, true);
  assert.equal(wallets.activeWallet().id, c.wallet.id);

  // The surviving wallet still unlocks with its own password.
  const unlocked = await wallets.unlock(c.wallet.id, "password-c");
  assert.deepEqual(unlocked.data, DATA_A);

  // Forgetting the last wallet leaves an empty store.
  result = wallets.remove(c.wallet.id);
  assert.equal(result.remaining, 0);
  assert.equal(wallets.hasWallets(), false);
  assert.equal(wallets.activeWallet(), null);
  assert.throws(() => wallets.remove(c.wallet.id), /not found/);
});

test("unlock upgrades a legacy iteration count for that wallet only", async () => {
  const blobA = await legacyBlob("password-a", DATA_A);
  const storage = fakeStorage({
    [LEGACY_STORAGE_KEY]: JSON.stringify(blobA),
  });
  // Production-strength store: the 210k legacy blob must upgrade to 310k.
  const wallets = createWalletStore(storage, {
    randomId: () => "wallet-test-upgrade",
  });
  const [migrated] = wallets.list().wallets;
  const other = await wallets.addWallet({
    label: "Other", password: "password-b", data: DATA_B,
  });
  assert.equal(other.iterations, PBKDF2_ITERATIONS);

  const unlocked = await wallets.unlock(migrated.id, "password-a");
  assert.equal(unlocked.iterations, PBKDF2_ITERATIONS);
  assert.deepEqual(unlocked.data, DATA_A);

  const record = JSON.parse(storage.dump()[WALLETS_STORAGE_KEY]);
  const byId = Object.fromEntries(record.wallets.map((w) => [w.id, w]));
  assert.equal(byId[migrated.id].blob.iterations, PBKDF2_ITERATIONS);
  assert.notEqual(byId[migrated.id].blob.salt, blobA.salt);
  assert.equal(byId[other.wallet.id].blob.iterations, PBKDF2_ITERATIONS);

  // And it still unlocks afterwards with the same password.
  const again = await store(storage).unlock(migrated.id, "password-a");
  assert.deepEqual(again.data, DATA_A);
});

test("savePayload re-encrypts one wallet without touching the others", async () => {
  const storage = fakeStorage();
  const wallets = store(storage);
  const a = await wallets.addWallet({
    password: "password-a", data: DATA_A,
  });
  const b = await wallets.addWallet({
    password: "password-b", data: DATA_B,
  });
  const before = JSON.parse(storage.dump()[WALLETS_STORAGE_KEY]);

  const moved = { ...DATA_A, accountIndex: 4 };
  await wallets.savePayload(
    a.wallet.id, a.key, a.saltB64, moved, a.iterations);

  const after = JSON.parse(storage.dump()[WALLETS_STORAGE_KEY]);
  const blobOf = (record, id) =>
    record.wallets.find((w) => w.id === id).blob.ciphertext;
  assert.notEqual(blobOf(after, a.wallet.id), blobOf(before, a.wallet.id));
  assert.equal(blobOf(after, b.wallet.id), blobOf(before, b.wallet.id));
  const unlocked = await wallets.unlock(a.wallet.id, "password-a");
  assert.deepEqual(unlocked.data, moved);
});

test("corrupt stored data is reported and left untouched", async () => {
  const storage = fakeStorage({ [WALLETS_STORAGE_KEY]: "{not json" });
  const wallets = store(storage);
  assert.throws(() => wallets.list(), /not recognized/);
  assert.equal(storage.dump()[WALLETS_STORAGE_KEY], "{not json");

  const legacyStorage = fakeStorage({
    [LEGACY_STORAGE_KEY]: JSON.stringify({ v: 1, salt: "x" }),
  });
  assert.throws(() => store(legacyStorage).list(), /not recognized/);
  assert.notEqual(legacyStorage.dump()[LEGACY_STORAGE_KEY], undefined);
});

test("empty storage lists no wallets", () => {
  const wallets = store(fakeStorage());
  assert.deepEqual(wallets.list(), { wallets: [], activeWalletId: null });
  assert.equal(wallets.hasWallets(), false);
});
