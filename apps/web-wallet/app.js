// ZELES Web Wallet — no framework, no CDN.
// The seed phrase lives only in this tab's memory and is stored encrypted in
// the user's localStorage. No secret data is sent to a server:
// the RPC only receives locally signed transactions.
import { drawQrToCanvas } from "./qr.js?v=20261226-endpoint-recovery";
import {
  connectState,
  faucetCandidates,
  initialRpcCandidate,
  pickRpcCandidate,
  rpcCandidates,
  signingBlockReason,
} from "./endpoint-selection.js?v=20261226-endpoint-recovery";
import {
  createWalletStore,
  PBKDF2_ITERATIONS,
} from "./wallet-store.js?v=20261226-multi-wallet";

// Multi-wallet storage: several wallets, each encrypted under its own
// password (PBKDF2-HMAC-SHA256 310k + AES-GCM-256). A pre-multi-wallet
// single wallet is migrated to the first wallet on first load; see
// wallet-store.js for the non-destructive migration rules.
const walletStore = createWalletStore(localStorage);
// Tab-scoped unlock session: the seed payload is AES-GCM encrypted with
// a random session key, both kept only in sessionStorage. It survives
// navigation/reload in the same tab, dies when the tab closes, and is
// wiped on manual lock, auto-lock, and wallet deletion. Locking locks
// every wallet: only the one unlocked wallet ever has a session.
const SESSION_STORAGE_KEY = "zeles.session.v1";
const DEFAULT_AUTO_LOCK_MINUTES = 5;
const REFRESH_MS = 15_000;
const EXPORT_HIDE_MS = 60_000;
const MAX_ACCOUNT_INDEX = 4_294_967_295;
const MAX_WASM_BYTES = 512 * 1024;
const HISTORY_PAGE_SIZE = 50;

const $ = (id) => document.getElementById(id);
const query = new URLSearchParams(location.search);
// Native fetch must run with globalThis as its receiver; calling an
// extracted reference throws "Illegal invocation" in browsers. Route
// every wallet fetch through this wrapper so the receiver is explicit.
function boundFetch(...args) {
  return globalThis.fetch(...args);
}

let sdk = null; // ../sdk/index.js module once loaded
let client = null;
let session = null; // { walletId, walletLabel, phrase, passphrase, accountIndex, wallet, key, saltB64 }
// Wallet-picker UI state (ids only, never secrets).
let switchTargetId = null; // wallet awaiting its password to switch to
let renameTargetId = null; // wallet being renamed inline
let forgetTargetId = null; // wallet awaiting DELETE confirmation
let walletPickerBusy = false;
// RPC connection state. "connected" is set only after the endpoint
// actually answers a health check; signing additionally requires a
// balance loaded for the active account on the active endpoint.
let activeRpcUrl = null;
let activeRpcSource = null; // query | settings | discovery | default
let rpcStatus = "unknown"; // unknown | checking | connected | disconnected | wrong-network
let rpcStatusUrl = null;
let rpcHealth = null;
let rpcSettingsUnreachable = false;
let balanceKnownFor = null; // address whose balance loaded successfully
let balanceKnownUrl = null; // endpoint that balance came from
let knownBalanceBase = null; // BigInt base units, when known
let rpcResolveGen = 0;
let rpcResolveActive = 0;
let lastRpcResolveAt = 0;
let rpcFailStreak = 0; // consecutive dashboard health failures
let dashboardRefreshActive = false;
let refreshTimer = null;
let lockTimer = null;
let exportHideTimer = null;
let pendingCreatePhrase = null;
let exportedPhrase = null;
let confirmPositions = [];
// Where the user was headed before a wallet existed (e.g. the Swap tab).
let pendingIntent = location.hash === "#swap" ? "swap" : null;
// Review snapshots: exactly what was reviewed is exactly what gets signed.
let pendingSend = null;
let pendingCall = null;
let pendingDeploy = null;
let deployBytes = null;
let deployFileName = "";
let validatorsByAddress = new Map();
let historyState = { loaded: 0, total: null };

// Generation tokens: stale async responses must never overwrite newer state.
let sessionEpoch = 0;
const loadGen = { dashboard: 0, tokens: 0, swap: 0, history: 0, staking: 0, validators: 0 };
function captureLoad(kind) {
  return { gen: ++loadGen[kind], epoch: sessionEpoch, address: session?.wallet.address };
}
function loadCurrent(kind, token) {
  return token.gen === loadGen[kind] && token.epoch === sessionEpoch &&
    Boolean(session) && session.wallet.address === token.address;
}
function invalidateLoads() {
  sessionEpoch += 1;
  for (const kind of Object.keys(loadGen)) loadGen[kind] += 1;
}

// --- Runtime config & endpoint failover ---
// Priority: ?rpc= query pin > saved Settings endpoint (only while it
// passes a health check) > discovery candidates (first healthy) >
// built-in default. A stale saved tunnel URL therefore cannot lock
// the wallet onto a dead host: when the Settings endpoint stops
// answering, the healthy discovery candidate takes over and the
// client is recreated. Every candidate is scheme-validated first.
await window.ZELES_ENDPOINTS_READY?.catch(() => {});
const DEPLOY_CONFIG = window.ZELES_CONFIG || {};

function storedValue(key) {
  try { return localStorage.getItem(key); } catch { return null; }
}
function isLocalHostname(hostname) {
  const host = String(hostname || "").toLowerCase().replace(/^\[|\]$/g, "");
  return host === "localhost" || host === "::1" ||
    /^127(?:\.\d{1,3}){3}$/.test(host) || host.endsWith(".local");
}
// Returns a normalized URL string, or null when the value is not acceptable.
// HTTPS everywhere; plain HTTP only for localhost. javascript:/data:/etc.
// are always rejected. The explorer may also be a relative path.
function validateEndpoint(raw, { allowRelative = false } = {}) {
  if (typeof raw !== "string") return null;
  const value = raw.trim();
  if (!value || /[\s\\]/.test(value)) return null;
  if (allowRelative &&
      (/^\.\.?\//.test(value) || /^\/(?!\/)/.test(value) ||
       (/^[A-Za-z0-9._~%-][A-Za-z0-9._~%/-]*(?:[?#].*)?$/.test(value) && !value.includes(":")))) {
    return value;
  }
  let url;
  try { url = new URL(value); } catch { return null; }
  if (url.username || url.password) return null;
  if (url.protocol === "https:") return value.replace(/\/+$/, "");
  if (url.protocol === "http:" && isLocalHostname(url.hostname)) {
    return value.replace(/\/+$/, "");
  }
  return null;
}
function firstValidEndpoint(candidates, options) {
  for (const candidate of candidates) {
    const valid = validateEndpoint(candidate, options);
    if (valid) return valid;
  }
  return null;
}
function validatedList(values) {
  const out = [];
  for (const value of Array.isArray(values) ? values : []) {
    const valid = validateEndpoint(value);
    if (valid && !out.includes(valid)) out.push(valid);
  }
  return out;
}
function rpcCandidateInputs() {
  return {
    queryUrl: validateEndpoint(query.get("rpc")),
    settingsUrl: validateEndpoint(storedValue("zeles.rpcUrl")),
    discoveryUrls: validatedList(DEPLOY_CONFIG.rpcUrls),
    discoveryUrl: validateEndpoint(DEPLOY_CONFIG.rpcUrl),
    defaultUrl: validateEndpoint(sdk?.DRAFT_DEFAULT_RPC) ||
      "http://127.0.0.1:26657",
  };
}
function rpcUrl() {
  return activeRpcUrl ||
    initialRpcCandidate(rpcCandidateInputs())?.url ||
    "http://127.0.0.1:26657";
}
function explorerUrl() {
  return firstValidEndpoint([
    query.get("explorer"), storedValue("zeles.explorerUrl"),
    DEPLOY_CONFIG.explorerUrl,
  ], { allowRelative: true }) || "../explorer/";
}
// The faucet URL is an API base only; the nav link always points at the
// static faucet page (../faucet/) and is never rewritten to the API host.
function faucetCandidateInputs() {
  return {
    queryUrl: validateEndpoint(query.get("faucet")),
    settingsUrl: validateEndpoint(storedValue("zeles.faucetUrl")),
    discoveryUrls: validatedList(DEPLOY_CONFIG.faucetUrls),
    discoveryUrl: validateEndpoint(DEPLOY_CONFIG.faucetUrl),
    defaultUrl: "http://127.0.0.1:18081",
  };
}
function faucetUrl() {
  return faucetCandidates(faucetCandidateInputs())[0] ||
    "http://127.0.0.1:18081";
}
function configValue(param, storageKey, fallback) {
  return query.get(param) || storedValue(storageKey) || fallback;
}
function expectedChainId() {
  const chainId = query.get("chainId") || DEPLOY_CONFIG.chainId;
  return typeof chainId === "string" && chainId ? chainId : null;
}
function explorerTxLink(txId) {
  let base = explorerUrl().replace(/#.*$/, "");
  if (!base.endsWith("/")) base += "/";
  return `${base}#/tx/${encodeURIComponent(txId)}`;
}
function defaultFee() {
  return sdk?.DRAFT_DEFAULT_FEE_ZEL || "0.001";
}

const RPC_PROBE_TIMEOUT_MS = 8_000;
// Health-check one RPC candidate. Healthy means GET /health answers
// with a recognisable payload on the expected chain (when known).
async function probeRpc(url) {
  try {
    const init = { cache: "no-store", headers: { Accept: "application/json" } };
    if (typeof AbortSignal !== "undefined" && AbortSignal.timeout) {
      init.signal = AbortSignal.timeout(RPC_PROBE_TIMEOUT_MS);
    }
    const res = await boundFetch(`${url}/health`, init);
    if (!res.ok) return { ok: false, error: new Error(`HTTP ${res.status}`) };
    const health = await res.json().catch(() => null);
    if (!health || typeof health !== "object" ||
        (health.status !== "ok" && health.chain_id == null &&
         health.latest_height == null)) {
      return { ok: false, error: new Error("unexpected /health response") };
    }
    const expected = expectedChainId();
    const actual = health.chain_id ?? health.chainId ?? null;
    if (expected && actual !== expected) {
      return { ok: false, wrongChain: true, health };
    }
    return { ok: true, health };
  } catch (error) {
    return { ok: false, error };
  }
}
function renderRpcStatusLine() {
  const dot = $("rpc-dot");
  if (!session) {
    dot?.classList.remove("on");
    setText("rpc-status", "Not connected");
    return;
  }
  dot?.classList.toggle("on", rpcStatus === "connected");
  if (rpcStatus === "connected") {
    const chainId = rpcHealth?.chain_id ?? rpcHealth?.chainId ??
      expectedChainId() ?? "?";
    const height = rpcHealth?.latest_height ?? rpcHealth?.height ?? "?";
    setText("rpc-status",
      `RPC connected · chain ${chainId} · height ${height}` +
      (rpcSettingsUnreachable
        ? " · saved RPC unreachable, using discovered endpoint"
        : ""));
  } else if (rpcStatus === "wrong-network") {
    const actual = rpcHealth?.chain_id ?? rpcHealth?.chainId ?? "unknown";
    setText("rpc-status",
      `RPC on wrong network · chain ${actual} (expected ${expectedChainId()})`);
  } else if (rpcStatus === "disconnected") {
    setText("rpc-status", "RPC not connected · reconnecting automatically");
  } else {
    setText("rpc-status", "Connecting to RPC…");
  }
}
function setRpcStatus(status, url = activeRpcUrl, health = null) {
  rpcStatus = status;
  rpcStatusUrl = url;
  if (health) rpcHealth = health;
  if (status !== "connected") {
    // A balance from a previous endpoint/account state must not be
    // trusted for signing once connectivity is in doubt.
    balanceKnownFor = null;
    balanceKnownUrl = null;
    knownBalanceBase = null;
  }
  updateConnectState();
  renderRpcStatusLine();
}
function balanceIsKnown() {
  return Boolean(session && client) &&
    balanceKnownFor === session.wallet.address &&
    balanceKnownUrl === client.baseUrl;
}
function currentSigningBlockReason() {
  return signingBlockReason({
    hasSession: Boolean(session),
    rpcStatus: client && rpcStatusUrl === client.baseUrl
      ? rpcStatus : "disconnected",
    balanceKnown: balanceIsKnown(),
  });
}
function reloadNetworkData() {
  if (!session || !client) return;
  refreshDashboard();
  loadTokenBalances();
  loadValidators();
  loadMyStaking();
  loadHistory();
  void renderCustomTokens();
  if (!$("tab-swap")?.classList.contains("hidden")) loadSwap();
}
const SETTINGS_FALLBACK_NOTE =
  "Saved RPC endpoint did not answer, so the wallet is using the " +
  "discovered endpoint instead. Update the RPC URL in Settings if " +
  "you meant to use a different node.";
// Apply a selection result: recreate the client when the endpoint
// changed and reload every network-backed panel (dashboard balance,
// Send, Staking, History, Swap) against the new endpoint.
function applyRpcSelection(picked, healthByUrl) {
  const settingsUrl = validateEndpoint(storedValue("zeles.rpcUrl"));
  rpcSettingsUnreachable = Boolean(
    picked.healthy && settingsUrl && settingsUrl !== picked.url &&
    healthByUrl[settingsUrl] && !healthByUrl[settingsUrl].ok,
  );
  const urlChanged = picked.url !== activeRpcUrl;
  activeRpcUrl = picked.url;
  activeRpcSource = picked.source;
  if (sdk && session &&
      (urlChanged || !client || client.baseUrl !== picked.url)) {
    client = new sdk.ZelesClient(picked.url);
    // Responses still in flight from the old endpoint must not apply.
    invalidateLoads();
    balanceKnownFor = null;
    balanceKnownUrl = null;
    knownBalanceBase = null;
    if (urlChanged) cancelConfirmations();
  }
  setRpcStatus(
    picked.healthy ? "connected"
      : picked.wrongChain ? "wrong-network" : "disconnected",
    picked.url,
    picked.health,
  );
  const rpcField = $("set-rpc");
  if (rpcField && !settingsUrl && document.activeElement !== rpcField) {
    rpcField.value = picked.url;
  }
  if (rpcSettingsUnreachable) {
    // Replace the dead stored tunnel so the next visit/profile load
    // starts from the healthy endpoint, not the stale Settings value.
    try { localStorage.setItem("zeles.rpcUrl", picked.url); } catch {}
    const field = $("set-rpc");
    if (field && document.activeElement !== field) field.value = picked.url;
    setText("settings-feedback", SETTINGS_FALLBACK_NOTE);
  } else if ($("settings-feedback")?.textContent === SETTINGS_FALLBACK_NOTE) {
    setText("settings-feedback", "");
  }
  if (urlChanged && session && client) reloadNetworkData();
  return { urlChanged };
}
// Probe every candidate (Settings + discovery + default) in parallel
// and select per the failover rules. Safe to call repeatedly; a newer
// round supersedes an older one still in flight.
async function resolveRpcEndpoint(reason = "") {
  const candidates = rpcCandidates(rpcCandidateInputs());
  if (!candidates.length) return null;
  const gen = ++rpcResolveGen;
  rpcResolveActive = gen;
  if (rpcStatus !== "connected") {
    setRpcStatus("checking", activeRpcUrl || candidates[0].url);
  }
  try {
    const entries = await Promise.all(candidates.map(async (candidate) => [
      candidate.url,
      await probeRpc(candidate.url),
    ]));
    if (gen !== rpcResolveGen) return null; // superseded by a newer round
    const healthByUrl = Object.fromEntries(entries);
    // Sticky: a healthy active endpoint is kept even if an earlier
    // candidate also answers, so discovery rounds do not bounce the
    // wallet between tunnels (each bounce wipes known balance and
    // reloads every panel).
    const activeCandidate = candidates.find((c) => c.url === activeRpcUrl);
    const picked = activeCandidate && healthByUrl[activeRpcUrl]?.ok
      ? { ...activeCandidate, healthy: true, wrongChain: false,
          health: healthByUrl[activeRpcUrl].health }
      : pickRpcCandidate(candidates, healthByUrl);
    if (!picked) return null;
    const { urlChanged } = applyRpcSelection(picked, healthByUrl);
    if (!picked.healthy) requestEndpointRediscovery();
    return { ...picked, urlChanged, healthByUrl, reason };
  } finally {
    if (rpcResolveActive === gen) rpcResolveActive = 0;
    lastRpcResolveAt = Date.now();
  }
}
let lastRediscoverAt = 0;
function requestEndpointRediscovery(force = false) {
  const now = Date.now();
  if (!force && now - lastRediscoverAt < 20_000) return;
  lastRediscoverAt = now;
  window.ZELES_REDISCOVER_ENDPOINTS?.(force);
}
// A network-backed load failed: ask discovery for fresh endpoints and
// re-run selection (throttled), so a dead endpoint heals without a
// reload instead of leaving panels stuck on errors.
function noteRpcFailure() {
  requestEndpointRediscovery();
  if (rpcResolveActive) return;
  const now = Date.now();
  if (now - lastRpcResolveAt < 10_000) return;
  lastRpcResolveAt = now;
  void resolveRpcEndpoint("failure");
}
window.addEventListener("zeles:endpoints", (event) => {
  // Discovery published fresh endpoints. Merge the payload (in case
  // the config object was replaced) and always re-resolve: even with
  // a saved Settings endpoint, health decides — a dead saved tunnel
  // falls back to the fresh discovery candidate, and the client is
  // recreated whenever the active endpoint changes.
  const detail = event?.detail;
  if (detail && typeof detail === "object") {
    if (detail.rpcUrl) DEPLOY_CONFIG.rpcUrl = detail.rpcUrl;
    if (Array.isArray(detail.rpcUrls)) DEPLOY_CONFIG.rpcUrls = detail.rpcUrls;
    if (detail.faucetUrl) DEPLOY_CONFIG.faucetUrl = detail.faucetUrl;
    if (Array.isArray(detail.faucetUrls)) {
      DEPLOY_CONFIG.faucetUrls = detail.faucetUrls;
    }
    if (detail.chainId) DEPLOY_CONFIG.chainId = detail.chainId;
  }
  const faucetField = $("set-faucet");
  if (faucetField && !query.get("faucet") &&
      !storedValue("zeles.faucetUrl") &&
      document.activeElement !== faucetField) {
    faucetField.value = faucetUrl();
  }
  void resolveRpcEndpoint("discovery");
});
// Gate every signing path: the RPC must be answering *and* the active
// account's balance must have loaded on this endpoint. One recovery
// round (failover + dashboard reload) is attempted first; if the
// wallet still cannot verify balance/nonce, signing is refused with
// a clear warning instead of signing blind.
async function assertCanSign() {
  if (!session) throw new Error("Wallet is locked. Unlock it and try again.");
  if (!client || !sdk) {
    throw new Error(signingBlockReason({
      hasSession: true, rpcStatus: "disconnected", balanceKnown: false,
    }));
  }
  if (rpcStatus !== "connected" || rpcStatusUrl !== client.baseUrl ||
      !balanceIsKnown()) {
    await resolveRpcEndpoint("signing-check");
    if (session && client) await refreshDashboard();
  }
  if (!session) throw new Error("Wallet is locked. Unlock it and try again.");
  const reason = currentSigningBlockReason();
  if (reason) throw new Error(reason);
  // Fresh health + chain check immediately before signing.
  let health;
  try {
    health = await client.health();
  } catch (err) {
    setRpcStatus("disconnected", client.baseUrl);
    noteRpcFailure();
    throw new Error(
      "RPC connection lost before signing, so the transaction was " +
      `not signed. Reconnecting automatically. (${errorMessage(err)})`,
    );
  }
  const expected = expectedChainId();
  const actual = health.chain_id ?? health.chainId ?? null;
  if (expected && actual !== expected) {
    setRpcStatus("wrong-network", client.baseUrl, health);
    throw new Error(
      `Wrong network: the RPC node reports chain "${actual ?? "unknown"}", ` +
      `but this wallet is configured for "${expected}". Signing was ` +
      "cancelled. Check the RPC URL in Settings.",
    );
  }
  setRpcStatus("connected", client.baseUrl, health);
}

// --- Display utils ---
function show(id) {
  for (const el of document.querySelectorAll("main > section, #screen-loading")) {
    el.classList.add("hidden");
  }
  const el = $(id);
  el.classList.remove("hidden");
  el.classList.remove("reveal");
  void el.offsetWidth; // restart the reveal animation
  el.classList.add("reveal");
}
function setText(id, text) { const el = $(id); if (el) el.textContent = text ?? ""; }
function escapeHtml(text) {
  return String(text ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[c]));
}
function shortAddr(addr) {
  const a = String(addr ?? "");
  return a.length > 20 ? `${a.slice(0, 10)}…${a.slice(-6)}` : a;
}
// Format base units (string/bigint) as ZEL; use the SDK if possible, else manual 9 decimals.
function fmtBase(value) {
  if (value === undefined || value === null || value === "") return "—";
  try {
    if (sdk?.formatZelAmount) return sdk.formatZelAmount(BigInt(value));
  } catch { /* continue with fallback */ }
  try {
    const v = BigInt(value);
    const whole = v / 1_000_000_000n;
    const frac = (v % 1_000_000_000n).toString().padStart(9, "0").replace(/0+$/, "");
    return frac ? `${whole}.${frac}` : whole.toString();
  } catch {
    return String(value);
  }
}
function fmtZelField(obj, zelKey, baseKey) {
  if (obj && obj[zelKey] !== undefined && obj[zelKey] !== null) return String(obj[zelKey]);
  return fmtBase(obj?.[baseKey]);
}
// The SDK and node report some errors in Indonesian; the UI is English, so
// translate known messages here instead of editing the SDK.
const ERROR_TRANSLATIONS = [
  [/^accountIndex harus bilangan bulat 0\.\.4294967295$/,
    "Account index must be an integer between 0 and 4294967295."],
  [/jumlah harus berupa string desimal.*/,
    'Amount must be a decimal string, e.g. "12.5".'],
  [/^jumlah kosong$/, "Amount is required."],
  [/^jumlah tidak boleh bertanda$/, "Amount must not have a + or - sign."],
  [/^jumlah tidak valid(?::\s*(.*))?$/,
    (_m, v) => `Invalid amount${v ? `: ${v}` : ""}.`],
  [/terlalu banyak desimal, maksimum (\d+)/,
    "Too many decimal places (maximum $1)."],
  [/^jumlah overflow$/, "Amount is too large."],
  [/^alamat (from|to|validator|contract) tidak valid:\s*(.*)$/,
    (_m, kind, addr) => `Invalid ${{ from: "sender", to: "recipient" }[kind] || kind} address: ${addr}`],
  [/^alamat tidak valid:\s*(.*)$/, "Invalid address: $1"],
  [/^gagal terhubung ke RPC (\S+):\s*(.*)$/s,
    "Could not connect to the RPC node ($1): $2"],
  [/^respons RPC bukan JSON:\s*(.*)$/s,
    "The RPC node returned a non-JSON response: $1"],
  [/^transaksi (\S+) belum final sebelum timeout:\s*(.*)$/s,
    "Transaction $1 was not final before the timeout: $2"],
  [/^transaksi masih pending$/, "Transaction is still pending."],
  [/^gagal mengirim transaksi$/, "Failed to submit the transaction."],
  [/^chainId wajib diisi$/, "Chain ID is required."],
  [/^kind transaksi tidak dikenal:\s*(.*)$/, "Unknown transaction kind: $1"],
  [/^nonce terlalu besar$/, "Nonce is too large."],
  [/^method harus string tidak kosong$/, "Method must be a non-empty string."],
  [/^gasLimit terlalu besar$/, "Gas limit is too large."],
  [/^baseUrl RPC wajib diisi$/, "RPC URL is required."],
  [/^fetch tidak tersedia di lingkungan ini$/,
    "Network requests are not available in this environment."],
  [/wallet tidak valid: seedHex tidak ditemukan/,
    "Invalid wallet: signing key not found."],
  [/wallet tidak valid: address tidak ditemukan/,
    "Invalid wallet: address not found."],
  [/public key harus 1312 byte ML-DSA-44, diterima (\d+) byte/,
    "Public key must be a 1312-byte ML-DSA-44 key (received $1 bytes)."],
  [/digest alamat harus 32 byte hex/, "Address digest must be 32 bytes of hex."],
  [/^(\w+) harus berupa Uint8Array$/, "$1 must be a Uint8Array."],
  [/^(\w+) harus berupa string hex$/, "$1 must be a hex string."],
  [/^(\w+) bukan hex yang valid$/, "$1 is not valid hex."],
  [/^(\w+) tidak boleh negatif$/, "$1 must not be negative."],
  [/^(\w+) harus berupa bilangan bulat non-negatif$/,
    "$1 must be a non-negative integer."],
  [/Artefak WASM ZELES tidak ditemukan.*/s,
    "The ZELES WASM module was not found. Please reload the page."],
  [/Gagal memuat modul WASM ZELES.*/s,
    "Failed to load the ZELES WASM module. Please reload the page."],
  [/Modul kripto WASM ZELES belum dimuat.*/s,
    "The ZELES crypto module is not loaded yet. Please reload the page."],
  [/saldo tidak (?:cukup|mencukupi)/i, "Insufficient balance."],
  [/nonce tidak valid/i, "Invalid nonce. Please refresh and try again."],
  [/tanda tangan tidak valid/i, "Invalid signature."],
  [/validator tidak ditemukan/i, "Validator not found."],
  [/di-jail permanen karena double-sign/,
    "This validator is permanently jailed for double-signing and cannot be unjailed."],
  [/masa jail validator \S+ belum selesai: unjail paling awal pada height (\d+), block ini (\d+)/,
    "The jail period is not over yet: unjail is possible from block height $1 (current block $2)."],
  [/self-stake validator .* di bawah minimum unjail/,
    "Validator self-stake is below the minimum required to unjail."],
  [/tidak sedang di-jail/, "This validator is not currently jailed."],
  [/bukan validator/, "This address is not a validator."],
  [/status transaksi (\S+) tidak pasti setelah timeout submit.*/s,
    "The status of transaction $1 is uncertain after a submit timeout. Do not resubmit; check the transaction status first."],
  [/cleanup allowance gagal: (.*)/s,
    "The operation completed but allowance cleanup failed: $1"],
  [/(?:contract|kontrak) tidak ditemukan/i, "Contract not found."],
  [/^tidak dikenal$/, "Unknown error."],
];
function errorMessage(err) {
  let message = err?.message ? String(err.message) : String(err ?? "Unknown error");
  for (const [pattern, replacement] of ERROR_TRANSLATIONS) {
    if (pattern.test(message)) {
      message = message.replace(pattern, replacement);
      break;
    }
  }
  return message;
}
// Prominent fixed toast so copy feedback is unmissable wherever the
// button sits on the page (the small inline "Copied." next to the
// seed-phrase button was easy to overlook, leaving users unsure
// whether the phrase was actually copied).
let copyToastTimer = null;
function showCopyToast(message, ok) {
  let toast = document.getElementById("copy-toast");
  if (!toast) {
    toast = document.createElement("div");
    toast.id = "copy-toast";
    toast.className = "copy-toast";
    toast.setAttribute("role", "status");
    toast.setAttribute("aria-live", "polite");
    document.body.appendChild(toast);
  }
  toast.textContent = message;
  toast.classList.toggle("is-error", !ok);
  // Restart the entrance animation even on rapid repeat clicks.
  toast.classList.remove("show");
  void toast.offsetWidth;
  toast.classList.add("show");
  clearTimeout(copyToastTimer);
  copyToastTimer = setTimeout(() => toast.classList.remove("show"), 2600);
}
async function copyText(text, feedbackId) {
  let copied = false;
  try {
    await navigator.clipboard.writeText(text);
    copied = true;
  } catch {
    // Fallback for browsers/contexts without the async clipboard API.
    try {
      const area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      area.style.position = "fixed";
      area.style.opacity = "0";
      document.body.appendChild(area);
      area.select();
      area.setSelectionRange(0, text.length);
      copied = document.execCommand("copy");
      area.remove();
    } catch { copied = false; }
  }
  showCopyToast(copied
    ? "Copied to clipboard"
    : "Copy failed — please copy it manually", copied);
  if (feedbackId) {
    setText(feedbackId, copied
      ? "Copied."
      : "Automatic copy failed. Please copy it manually.");
  }
  if (feedbackId) {
    setTimeout(() => {
      const el = $(feedbackId);
      if (el && el.textContent.startsWith("Copied")) el.textContent = "";
    }, 3000);
  }
}
function setBusy(ids, busy) {
  for (const id of ids) { const el = $(id); if (el) el.disabled = busy; }
}
// Show a form error and bring it into view (it may sit below the fold).
function showFormError(id, message) {
  const el = $(id);
  if (!el) return;
  el.textContent = message;
  el.scrollIntoView({ behavior: "smooth", block: "center" });
  el.focus?.({ preventScroll: true });
}
function parseAccountIndex(raw) {
  const value = String(raw ?? "").trim();
  if (!/^\d+$/.test(value) || Number(value) > MAX_ACCOUNT_INDEX) {
    throw new Error("Account index must be an integer between 0 and 4294967295.");
  }
  return Number(value);
}
function parseZelChecked(text, label, { allowZero = false } = {}) {
  const trimmed = String(text ?? "").trim();
  if (!trimmed) throw new Error(`${label} is required.`);
  let base;
  try {
    base = BigInt(sdk.parseZelAmount(trimmed));
  } catch (err) {
    throw new Error(`${label}: ${errorMessage(err)}`);
  }
  if (allowZero ? base < 0n : base <= 0n) {
    throw new Error(`${label} must be greater than 0.`);
  }
  return { text: trimmed, base };
}
function ensureOutcomeSuccess(result, label) {
  if (result?.outcome?.status === "failed") {
    throw new Error(
      `${label} failed on-chain: ${errorMessage(result.outcome.error || "revert")}`,
    );
  }
  return result;
}
function txSuccessHtml(label, result) {
  return `${label} successful. Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
    `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
}

// --- Encrypted multi-wallet storage (see wallet-store.js) ---
// Ciphertext lives in localStorage, one independently encrypted blob
// per wallet. (IndexedDB migration was assessed and deferred: boot/auth
// checks are synchronous today, and a storage migration that risks
// locking a user out of their only encrypted copy needs its own
// carefully tested change with a localStorage fallback.)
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
// Stored-data problems (unrecognized/corrupt record) must surface as a
// locked wallet with an error, never as "no wallet" — the create flow
// must not be offered over data we could not read.
let walletStoreError = null;
function walletList() {
  try {
    const list = walletStore.list();
    walletStoreError = null;
    return list;
  } catch (err) {
    walletStoreError = err;
    return { wallets: [], activeWalletId: null };
  }
}
function hasStoredWallet() {
  return walletList().wallets.length > 0 || Boolean(walletStoreError);
}
function activeWalletMeta() {
  const { wallets, activeWalletId } = walletList();
  return wallets.find((w) => w.id === activeWalletId) || wallets[0] || null;
}
// Decrypt the unlocked wallet with a re-entered password (signing
// confirmation, seed reveal). Bound to the session wallet: another
// wallet's password never satisfies it.
async function decryptActiveWithPassword(password) {
  if (!session) throw new Error("Wallet is locked. Unlock it and try again.");
  return walletStore.decrypt(session.walletId, password);
}

// --- Swap state (declared early; loaders live further down) ---
let swapConfig = null; // { tokens, pools, failed } from ../swap-config.json
let poolState = null; // { pool, reserveA, reserveB, totalLp } BigInt
let swapBalances = {}; // symbol -> formatted balance text (display + Max)
let swapBalancesBase = {}; // symbol -> BigInt base units

// --- Sensitive-state hygiene ---
function hideExport() {
  exportedPhrase = null;
  setText("copy-export-feedback", "");
  clearTimeout(exportHideTimer);
  exportHideTimer = null;
  $("export-output")?.classList.add("hidden");
  const grid = $("export-grid");
  if (grid) grid.innerHTML = "";
  setText("export-passphrase-note", "");
  const pw = $("export-password");
  if (pw) pw.value = "";
}
function cancelConfirmations() {
  pendingSend = null;
  pendingCall = null;
  pendingDeploy = null;
  deployBytes = null;
  deployFileName = "";
  $("send-confirm")?.classList.add("hidden");
  $("send-form")?.classList.remove("hidden");
  $("call-confirm")?.classList.add("hidden");
  $("deploy-confirm")?.classList.add("hidden");
  const file = $("deploy-file");
  if (file) file.value = "";
}
// Wipe every secret or per-account trace from the DOM and memory. Runs on
// lock, auto-lock, delete, after create/import, and on account switch.
function clearSensitiveState() {
  invalidateLoads();
  // Balance/connection trust never carries across lock, account
  // switch, or a fresh session: signing stays blocked until the
  // dashboard reloads the balance on a healthy endpoint.
  balanceKnownFor = null;
  balanceKnownUrl = null;
  knownBalanceBase = null;
  rpcSettingsUnreachable = false;
  rpcStatus = session ? "checking" : "unknown";
  rpcStatusUrl = session ? activeRpcUrl : null;
  pendingCreatePhrase = null;
  confirmPositions = [];
  // Wallet-picker inline forms (switch password, rename, forget
  // confirmation) never survive a lock/switch/session change.
  switchTargetId = null;
  renameTargetId = null;
  forgetTargetId = null;
  $("wallet-forget-confirm")?.classList.add("hidden");
  cancelConfirmations();
  hideExport();
  const seedGrid = $("seed-grid");
  if (seedGrid) seedGrid.innerHTML = "";
  const confirmWords = $("create-confirm-words");
  if (confirmWords) confirmWords.innerHTML = "";
  const noted = $("create-noted");
  if (noted) noted.checked = false;
  // Passwords, passphrases, seed phrases, delete confirmations.
  for (const id of [
    "create-password", "create-password2", "create-passphrase",
    "create-wallet-name", "import-wallet-name",
    "import-phrase", "import-passphrase", "import-password", "import-password2",
    "unlock-password", "delete-confirm", "wallet-forget-input",
    "send-confirm-password",
  ]) {
    const el = $(id);
    if (el) el.value = "";
  }
  setText("import-phrase-status", "");
  // QR + identity + balances.
  const canvas = $("receive-qr");
  canvas?.getContext("2d")?.clearRect(0, 0, canvas.width, canvas.height);
  setText("receive-address", "");
  setText("dash-address", "");
  setText("dash-account-index", "");
  setText("dash-balance", "—");
  setText("dash-nonce", "—");
  setText("rpc-status", "Not connected");
  $("rpc-dot")?.classList.remove("on");
  for (const id of [
    "dash-bal-zel", "dash-bal-wzel", "dash-bal-wbtc", "dash-bal-zusd",
    "swap-bal-zel", "swap-bal-wzel", "swap-bal-wbtc", "swap-bal-zusd",
    "swap-bal-lp",
  ]) setText(id, "—");
  swapBalances = {};
  swapBalancesBase = {};
  poolState = null;
  validatorsByAddress = new Map();
  updateStakeWarning();
  resetQuoteUI("0.0");
  setText("swap-pool-info", "Loading pool…");
  // Dashboard-adjacent panels back to skeletons / empty.
  $("validators-body").innerHTML =
    '<tr><td colspan="4"><span class="skeleton w60"></span><span class="skeleton w40"></span></td></tr>';
  $("my-staking").innerHTML =
    '<span class="skeleton w60"></span><span class="skeleton w40"></span>';
  $("unjail-panel")?.classList.add("hidden");
  $("history-body").innerHTML =
    '<tr><td colspan="6"><span class="skeleton w80"></span><span class="skeleton w60"></span><span class="skeleton w40"></span></td></tr>';
  historyState = { loaded: 0, total: null };
  setText("history-count", "");
  $("btn-history-more")?.classList.add("hidden");
  const viewOutput = $("view-output");
  if (viewOutput) { viewOutput.textContent = ""; viewOutput.classList.add("hidden"); }
  // Transaction forms back to defaults.
  const formValues = {
    "send-to": "", "send-amount": "", "send-fee": defaultFee(),
    "stake-validator": "", "stake-amount": "", "stake-fee": defaultFee(),
    "view-address": "", "view-method": "", "view-args": "{}",
    "call-address": "", "call-method": "", "call-args": "{}",
    "call-attached": "0", "call-gas": "1000000",
    "deploy-args": "{}", "deploy-attached": "0", "deploy-gas": "5000000",
    "swap-amount": "", "wrap-amount": "",
    "liq-a": "", "liq-b": "", "liq-remove": "",
  };
  for (const [id, value] of Object.entries(formValues)) {
    const el = $(id);
    if (el) el.value = value;
  }
  setText("send-to-status", "");
  for (const id of [
    "create-error", "create-password-error", "import-error", "unlock-error",
    "delete-error", "wallet-picker-error", "wallet-picker-feedback",
    "dash-error", "copy-feedback",
    "copy-seed-feedback", "copy-export-feedback",
    "copy-feedback-2", "send-error", "send-result", "send-confirm-error",
    "faucet-result", "faucet-error", "swap-result", "swap-error",
    "wrap-result", "wrap-error", "liq-result", "liq-error",
    "stake-result", "stake-error", "view-error", "call-result",
    "call-error", "deploy-result", "deploy-error", "history-error",
    "account-error", "export-error", "settings-error",
  ]) setText(id, "");
  // Re-render the pickers so inline switch-password / rename inputs
  // (which have no ids) are removed from the DOM, not just hidden.
  renderWalletPickers();
  updateConnectState();
}

// --- Auth context: Swap requested without a wallet ---
function updateAuthContext() {
  const visible = pendingIntent === "swap" && !session;
  const message = hasStoredWallet()
    ? "Unlock your wallet to use Swap — you will go straight to the Swap tab."
    : "Create or import a wallet to use Swap — you will go straight to the Swap tab.";
  for (const el of document.querySelectorAll(".auth-context")) {
    el.textContent = visible ? message : "";
    el.classList.toggle("hidden", !visible);
  }
}
function showAuthScreen() {
  show(hasStoredWallet() ? "screen-unlock" : "screen-welcome");
  renderWalletPickers();
  if (walletStoreError) {
    setText("unlock-error", errorMessage(walletStoreError));
  }
  updateAuthContext();
  updateConnectState();
  setText("unlock-autolock", `${autoLockMinutes()} minutes idle`);
}
function requestSwap() {
  if (session) { switchTab("swap"); return; }
  pendingIntent = "swap";
  if (location.hash !== "#swap") history.pushState(null, "", "#swap");
  showAuthScreen();
  window.scrollTo({ top: 0, behavior: "smooth" });
}
$("nav-swap")?.addEventListener("click", (event) => {
  event.preventDefault();
  requestSwap();
});

// --- Connect state (header) ---
function shortAddress(address) {
  return address && address.length > 14
    ? `${address.slice(0, 7)}…${address.slice(-4)}`
    : address || "";
}
function updateConnectState() {
  const dot = $("connect-dot");
  const text = $("connect-text");
  const lockBtn = $("btn-lock-header");
  if (!dot || !text || !lockBtn) return;
  // "Connected" only when the RPC actually answered a health check;
  // an unlocked wallet on a dead endpoint reads "RPC offline".
  const state = connectState({
    hasSession: Boolean(session),
    hasStoredWallet: hasStoredWallet(),
    rpcStatus,
  });
  // The header always names the active wallet, unlocked or locked.
  const activeLabel = session?.walletLabel || activeWalletMeta()?.label;
  const identity = session
    ? `${activeLabel} · ${shortAddress(session.wallet.address)}`
    : activeLabel;
  if (state === "connected") {
    dot.className = "connect-dot on";
    text.textContent = `Connected · ${identity}`;
    lockBtn.classList.remove("hidden");
  } else if (state === "connecting") {
    dot.className = "connect-dot locked";
    text.textContent = `Connecting… · ${identity}`;
    lockBtn.classList.remove("hidden");
  } else if (state === "offline") {
    dot.className = "connect-dot";
    text.textContent = `RPC offline · ${identity}`;
    lockBtn.classList.remove("hidden");
  } else if (state === "locked") {
    dot.className = "connect-dot locked";
    text.textContent = identity ? `Locked · ${identity}` : "Locked";
    lockBtn.classList.add("hidden");
  } else {
    dot.className = "connect-dot";
    text.textContent = "No wallet";
    lockBtn.classList.add("hidden");
  }
}
// Best-effort secret wipe on lock/delete. JS strings cannot be zeroed
// in place, so secret fields are overwritten and every reference is
// dropped; the non-extractable CryptoKey is released with the session.
function wipeSessionSecrets(target = session) {
  if (!target) return;
  if (target.wallet && typeof target.wallet.seedHex === "string") {
    target.wallet.seedHex = "0".repeat(target.wallet.seedHex.length);
  }
  target.phrase = "";
  target.passphrase = "";
  target.wallet = null;
  target.key = null;
  target.saltB64 = "";
}

// --- Multi-wallet picker (unlock screen + Settings) ---
// One renderer for both surfaces. On the unlock screen, choosing a
// wallet selects it for unlocking (persisted as the active wallet);
// its own password is still required. In Settings, switching to
// another wallet asks for that wallet's password inline, and only a
// successful decrypt replaces the current session — a wrong password
// leaves the unlocked wallet untouched.
function walletRowHtml(wallet, mode, activeWalletId) {
  const isActive = mode === "settings"
    ? wallet.id === session?.walletId
    : wallet.id === activeWalletId;
  const addressLine = wallet.address
    ? `${shortAddress(wallet.address)}${Number.isInteger(wallet.accountIndex) ? ` · Account #${wallet.accountIndex}` : ""}`
    : "Address shown after first unlock";
  const actions = [];
  if (isActive) {
    actions.push('<span class="badge active">Active</span>');
  } else if (mode === "unlock") {
    actions.push(`<button type="button" class="secondary small" data-wallet-select="${escapeHtml(wallet.id)}">Use this wallet</button>`);
  } else {
    actions.push(`<button type="button" class="secondary small" data-wallet-switch="${escapeHtml(wallet.id)}">Switch</button>`);
  }
  actions.push(`<button type="button" class="secondary small" data-wallet-rename="${escapeHtml(wallet.id)}">Rename</button>`);
  if (mode === "settings") {
    actions.push(`<button type="button" class="danger small" data-wallet-forget="${escapeHtml(wallet.id)}">Forget</button>`);
  }
  let inline = "";
  if (renameTargetId === wallet.id) {
    inline = `<div class="wallet-inline-form">
      <input type="text" maxlength="40" autocomplete="off"
        data-wallet-rename-input="${escapeHtml(wallet.id)}"
        value="${escapeHtml(wallet.label)}" aria-label="Wallet name">
      <button type="button" class="secondary small" data-wallet-rename-save="${escapeHtml(wallet.id)}">Save name</button>
      <button type="button" class="secondary small" data-wallet-rename-cancel="1">Cancel</button>
    </div>`;
  } else if (mode === "settings" && switchTargetId === wallet.id) {
    inline = `<div class="wallet-inline-form">
      <input type="password" autocomplete="current-password"
        data-wallet-switch-password="${escapeHtml(wallet.id)}"
        placeholder="Password for ${escapeHtml(wallet.label)}"
        aria-label="Password for ${escapeHtml(wallet.label)}">
      <button type="button" class="small" data-wallet-switch-confirm="${escapeHtml(wallet.id)}">Switch wallet</button>
      <button type="button" class="secondary small" data-wallet-switch-cancel="1">Cancel</button>
    </div>`;
  }
  return `<div class="wallet-row${isActive ? " selected" : ""}"
      ${isActive ? 'aria-current="true"' : ""}>
    <div class="wallet-row-main">
      <div class="wallet-row-info">
        <div class="wallet-row-name">${escapeHtml(wallet.label)}</div>
        <div class="wallet-row-addr mono">${escapeHtml(addressLine)}</div>
      </div>
      <div class="wallet-row-actions">${actions.join("")}</div>
    </div>
    ${inline}
  </div>`;
}
function renderWalletPickers() {
  const { wallets, activeWalletId } = walletList();
  for (const [containerId, mode] of [
    ["unlock-wallet-picker", "unlock"],
    ["wallet-picker", "settings"],
  ]) {
    const el = $(containerId);
    if (!el) continue;
    el.innerHTML = wallets.map((w) => walletRowHtml(w, mode, activeWalletId)).join("");
    bindWalletPicker(el, mode);
  }
  const active = wallets.find((w) => w.id === activeWalletId) || wallets[0];
  if (active) {
    setText("unlock-password-label", `Password for ${active.label}`);
    setText("btn-unlock", `Unlock ${active.label}`);
    setText("delete-confirm-label",
      `Type DELETE to forget ${active.label} on this device`);
  }
  if (session) {
    setText("export-title", `Export seed phrase — ${session.walletLabel}`);
  }
}
function pickerError(mode, message) {
  if (mode === "unlock") showFormError("unlock-error", message);
  else showFormError("wallet-picker-error", message);
}
function bindWalletPicker(el, mode) {
  const on = (selector, handler) => {
    for (const btn of el.querySelectorAll(selector)) {
      btn.addEventListener("click", () => handler(btn));
    }
  };
  on("[data-wallet-select]", (btn) => {
    try {
      walletStore.setActive(btn.dataset.walletSelect);
    } catch (err) {
      pickerError(mode, errorMessage(err));
      return;
    }
    const pw = $("unlock-password");
    if (pw) pw.value = "";
    const del = $("delete-confirm");
    if (del) del.value = "";
    setText("unlock-error", "");
    setText("delete-error", "");
    renderWalletPickers();
    updateConnectState();
    $("unlock-password")?.focus();
  });
  on("[data-wallet-rename]", (btn) => {
    renameTargetId = btn.dataset.walletRename;
    switchTargetId = null;
    renderWalletPickers();
    el.querySelector("[data-wallet-rename-input]")?.focus();
    el.querySelector("[data-wallet-rename-input]")?.select();
  });
  on("[data-wallet-rename-cancel]", () => {
    renameTargetId = null;
    renderWalletPickers();
  });
  on("[data-wallet-rename-save]", (btn) => {
    const id = btn.dataset.walletRenameSave;
    const input = el.querySelector("[data-wallet-rename-input]");
    try {
      const renamed = walletStore.rename(id, input?.value || "");
      if (session?.walletId === id) {
        session.walletLabel = renamed.label;
        setText("dash-wallet-label", renamed.label);
      }
      renameTargetId = null;
      renderWalletPickers();
      updateConnectState();
    } catch (err) {
      pickerError(mode, errorMessage(err));
    }
  });
  for (const input of el.querySelectorAll("[data-wallet-rename-input]")) {
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        el.querySelector("[data-wallet-rename-save]")?.click();
      }
      if (event.key === "Escape") {
        renameTargetId = null;
        renderWalletPickers();
      }
    });
  }
  on("[data-wallet-switch]", (btn) => {
    switchTargetId = btn.dataset.walletSwitch;
    renameTargetId = null;
    setText("wallet-picker-error", "");
    setText("wallet-picker-feedback", "");
    renderWalletPickers();
    $("wallet-picker")
      ?.querySelector("[data-wallet-switch-password]")?.focus();
  });
  on("[data-wallet-switch-cancel]", () => {
    switchTargetId = null;
    renderWalletPickers();
  });
  on("[data-wallet-switch-confirm]", async (btn) => {
    if (walletPickerBusy) return;
    const id = btn.dataset.walletSwitchConfirm;
    const input = el.querySelector("[data-wallet-switch-password]");
    walletPickerBusy = true;
    btn.disabled = true;
    try {
      await unlockWalletById(id, input?.value || "");
    } catch (err) {
      // The current session is untouched: only a successful decrypt
      // of the target wallet replaces it.
      showFormError("wallet-picker-error", errorMessage(err));
      if (input) input.value = "";
      input?.focus();
    } finally {
      walletPickerBusy = false;
      btn.disabled = false;
    }
  });
  for (const input of el.querySelectorAll("[data-wallet-switch-password]")) {
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        el.querySelector("[data-wallet-switch-confirm]")?.click();
      }
      if (event.key === "Escape") {
        switchTargetId = null;
        renderWalletPickers();
      }
    });
  }
  on("[data-wallet-forget]", (btn) => {
    const wallet = walletList().wallets
      .find((w) => w.id === btn.dataset.walletForget);
    if (!wallet) return;
    forgetTargetId = wallet.id;
    setText("wallet-forget-text",
      `Forget ${wallet.label} on this device? This removes its encrypted ` +
      "copy from this browser only; the wallet can still be recovered " +
      "from its seed phrase. Other wallets are not affected." +
      (session?.walletId === wallet.id
        ? " This is the unlocked wallet, so you will be locked out of it here."
        : ""));
    const input = $("wallet-forget-input");
    if (input) input.value = "";
    $("wallet-forget-confirm")?.classList.remove("hidden");
    setText("wallet-picker-error", "");
    setText("wallet-picker-feedback", "");
    input?.focus();
  });
}
// Unlock or switch to a wallet with its own password. The previous
// session (if any) is wiped by startSession only after the target
// wallet has decrypted successfully.
async function unlockWalletById(walletId, password) {
  const { data, key, saltB64, iterations, wallet } =
    await walletStore.unlock(walletId, password);
  startSession({
    walletId,
    walletLabel: wallet.label,
    phrase: data.phrase,
    passphrase: data.passphrase || "",
    accountIndex: data.accountIndex || 0,
    key, saltB64, keyIterations: iterations,
  });
}
// Forget one wallet. Forgetting the unlocked wallet locks the tab;
// forgetting any other wallet leaves the session alone.
function forgetWalletById(walletId) {
  const wasUnlocked = session?.walletId === walletId;
  const result = walletStore.remove(walletId);
  forgetTargetId = null;
  $("wallet-forget-confirm")?.classList.add("hidden");
  const input = $("wallet-forget-input");
  if (input) input.value = "";
  if (wasUnlocked) {
    // lockWallet wipes the session and shows the unlock screen for
    // the next wallet (or the welcome screen when none remain).
    lockWallet("");
  } else {
    renderWalletPickers();
    updateConnectState();
    if (session) {
      setText("wallet-picker-feedback",
        `${result.removed.label} forgotten on this device.`);
    }
  }
  return result;
}
$("btn-wallet-forget-cancel")?.addEventListener("click", () => {
  forgetTargetId = null;
  $("wallet-forget-confirm")?.classList.add("hidden");
  const input = $("wallet-forget-input");
  if (input) input.value = "";
});
$("btn-wallet-forget")?.addEventListener("click", () => {
  if (!forgetTargetId) return;
  if ($("wallet-forget-input").value.trim() !== "DELETE") {
    showFormError("wallet-picker-error", "Type DELETE exactly to confirm.");
    return;
  }
  try {
    forgetWalletById(forgetTargetId);
  } catch (err) {
    showFormError("wallet-picker-error", errorMessage(err));
  }
});

// --- Session ---
function renderSessionIdentity() {
  setText("dash-wallet-label", session.walletLabel || "Wallet");
  setText("dash-address", session.wallet.address);
  setText("receive-address", session.wallet.address);
  setText("dash-account-index", `#${session.accountIndex}`);
  try {
    drawQrToCanvas($("receive-qr"), session.wallet.address);
  } catch (err) {
    setText("faucet-error", `Failed to create QR code: ${errorMessage(err)}`);
  }
}
async function persistSession() {
  if (!session) return;
  try {
    const rawKey = crypto.getRandomValues(new Uint8Array(32));
    const sessionKey = await crypto.subtle.importKey(
      "raw", rawKey, "AES-GCM", false, ["encrypt"],
    );
    const iv = crypto.getRandomValues(new Uint8Array(12));
    const ciphertext = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv },
      sessionKey,
      new TextEncoder().encode(JSON.stringify({
        walletId: session.walletId,
        phrase: session.phrase,
        passphrase: session.passphrase,
        accountIndex: session.accountIndex,
      })),
    );
    sessionStorage.setItem(SESSION_STORAGE_KEY, JSON.stringify({
      v: 1,
      key: bytesToB64(rawKey),
      iv: bytesToB64(iv),
      ciphertext: bytesToB64(new Uint8Array(ciphertext)),
      lastActivityAt: Date.now(),
    }));
  } catch { /* session persistence is best-effort */ }
}
function clearPersistedSession() {
  try { sessionStorage.removeItem(SESSION_STORAGE_KEY); } catch { /* ignore */ }
}
let lastSessionTouchAt = 0;
function touchPersistedSession() {
  const now = Date.now();
  if (now - lastSessionTouchAt < 5000) return;
  lastSessionTouchAt = now;
  try {
    const raw = sessionStorage.getItem(SESSION_STORAGE_KEY);
    if (!raw) return;
    const blob = JSON.parse(raw);
    blob.lastActivityAt = now;
    sessionStorage.setItem(SESSION_STORAGE_KEY, JSON.stringify(blob));
  } catch { /* ignore */ }
}
async function restoreSession() {
  let raw;
  try { raw = sessionStorage.getItem(SESSION_STORAGE_KEY); } catch { return false; }
  if (!raw || !hasStoredWallet()) { clearPersistedSession(); return false; }
  try {
    const blob = JSON.parse(raw);
    const idleMs = Date.now() - Number(blob.lastActivityAt || 0);
    if (!Number.isFinite(idleMs) || idleMs > autoLockMinutes() * 60 * 1000) {
      clearPersistedSession();
      return false;
    }
    const sessionKey = await crypto.subtle.importKey(
      "raw", b64ToBytes(blob.key), "AES-GCM", false, ["decrypt"],
    );
    const plain = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: b64ToBytes(blob.iv) },
      sessionKey,
      b64ToBytes(blob.ciphertext),
    );
    const data = JSON.parse(new TextDecoder().decode(plain));
    if (!sdk.validateMnemonic(data.phrase)) throw new Error("bad session");
    // Sessions persisted before multi-wallet have no walletId; they
    // belong to the (migrated) active wallet. A session naming a
    // wallet that no longer exists is dropped, never resurrected.
    const { wallets, activeWalletId } = walletList();
    const meta = data.walletId
      ? wallets.find((w) => w.id === data.walletId)
      : wallets.find((w) => w.id === activeWalletId) || wallets[0];
    if (!meta) throw new Error("bad session");
    startSession({
      walletId: meta.id,
      walletLabel: meta.label,
      phrase: data.phrase,
      passphrase: data.passphrase || "",
      accountIndex: data.accountIndex || 0,
      key: null, saltB64: "",
      autoLockRemainingMs: autoLockMinutes() * 60 * 1000 - idleMs,
    });
    return true;
  } catch {
    clearPersistedSession();
    return false;
  }
}
// Account labels are per wallet: renaming an account in one wallet
// must not rename the same index in another.
function accountLabels() {
  if (!session) return {};
  const wallet = walletList().wallets.find((w) => w.id === session.walletId);
  return wallet?.accountLabels || {};
}
function renderAccountPicker() {
  const el = $("account-picker");
  if (!el || !session || !sdk) return;
  const labels = accountLabels();
  const indices = [...new Set([0, 1, 2, 3, 4, session.accountIndex])].sort((x, y) => x - y);
  el.innerHTML = indices.map((index) => {
    let address = "";
    try {
      address = sdk.walletFromMnemonic(session.phrase, {
        passphrase: session.passphrase, accountIndex: index,
      }).address;
    } catch { address = ""; }
    const label = labels[index] || `Account ${index}`;
    const active = index === session.accountIndex;
    return `<div class="account-row${active ? " active" : ""}">
      <button type="button" class="secondary small" data-pick-account="${index}" ${active ? "disabled aria-current=\"true\"" : ""}>${escapeHtml(label)}${active ? " · active" : ""}</button>
      <span class="mono">${escapeHtml(shortAddress(address))}</span>
      <button type="button" class="secondary small" data-rename-account="${index}">Rename</button>
    </div>`;
  }).join("");
  for (const btn of el.querySelectorAll("[data-pick-account]")) {
    btn.addEventListener("click", () => {
      $("set-account").value = btn.dataset.pickAccount;
      $("btn-switch-account").click();
    });
  }
  for (const btn of el.querySelectorAll("[data-rename-account]")) {
    btn.addEventListener("click", () => {
      const index = btn.dataset.renameAccount;
      const name = prompt("Account name", accountLabels()[index] || `Account ${index}`);
      if (name === null) return;
      const labelsNow = { ...accountLabels() };
      if (name.trim()) labelsNow[index] = name.trim().slice(0, 32);
      else delete labelsNow[index];
      try {
        walletStore.updateMeta(session.walletId, { accountLabels: labelsNow });
      } catch { /* ignore */ }
      renderAccountPicker();
    });
  }
}
function customTokens() {
  try { return JSON.parse(localStorage.getItem("zeles.customTokens") || "[]"); }
  catch { return []; }
}
async function renderCustomTokens() {
  const el = $("custom-token-list");
  if (!el) return;
  const tokens = customTokens();
  el.innerHTML = tokens.map((t, i) => `<div class="token-row">
    <span><span class="sym">${escapeHtml(t.symbol)}</span><span class="name mono">${escapeHtml(shortAddress(t.address))}</span></span>
    <span class="amt" id="custom-bal-${i}">—</span>
    <button type="button" class="secondary small" data-remove-token="${i}">Remove</button>
  </div>`).join("");
  for (const btn of el.querySelectorAll("[data-remove-token]")) {
    btn.addEventListener("click", () => {
      const list = customTokens();
      list.splice(Number(btn.dataset.removeToken), 1);
      try { localStorage.setItem("zeles.customTokens", JSON.stringify(list)); } catch { /* ignore */ }
      renderCustomTokens();
    });
  }
  if (!session || !client) return;
  const address = session.wallet.address;
  await Promise.allSettled(tokens.map(async (t, i) => {
    const result = await client.tokenBalance(t.address, address);
    const raw = result?.return_json?.balance ?? result?.balance ?? "0";
    setText(`custom-bal-${i}`, fmtUnits(BigInt(raw), t.decimals));
  }));
}
function startSession({ walletId, walletLabel, phrase, passphrase, accountIndex, key, saltB64, wallet, keyIterations, autoLockRemainingMs }) {
  // Derive first: a bad phrase/index must not leave a half-open session.
  const derived = wallet || sdk.walletFromMnemonic(phrase, { passphrase, accountIndex });
  const previous = session;
  clearSensitiveState();
  // Switching wallets (or adding one) wipes the previous session's
  // secrets; only the newly unlocked wallet stays in memory.
  if (previous && previous.wallet !== derived) wipeSessionSecrets(previous);
  session = {
    walletId, walletLabel: walletLabel || "Wallet",
    phrase, passphrase, accountIndex, wallet: derived, key, saltB64,
    keyIterations: keyIterations || PBKDF2_ITERATIONS,
  };
  // Keep the picker's public metadata (label/address/account) current,
  // including for a migrated wallet whose address was unknown until
  // this first unlock.
  try {
    const meta = walletStore.updateMeta(walletId, {
      address: derived.address, accountIndex,
    });
    if (meta) session.walletLabel = meta.label;
  } catch { /* metadata refresh is best-effort */ }
  // Start on the health-checked discovery endpoint (or query pin) so
  // the dashboard loads immediately; resolveRpcEndpoint below then
  // health-validates the saved Settings endpoint and switches to it
  // only if it actually answers.
  const initial = initialRpcCandidate(rpcCandidateInputs());
  activeRpcUrl = initial?.url || rpcUrl();
  activeRpcSource = initial?.source || null;
  client = new sdk.ZelesClient(activeRpcUrl);
  setRpcStatus("checking", activeRpcUrl);
  renderSessionIdentity();
  renderWalletPickers();
  renderAccountPicker();
  void renderCustomTokens();
  $("set-account").value = accountIndex;
  $("set-rpc").value =
    validateEndpoint(storedValue("zeles.rpcUrl")) || activeRpcUrl;
  $("set-explorer").value = explorerUrl();
  $("set-faucet").value =
    validateEndpoint(storedValue("zeles.faucetUrl")) || faucetUrl();
  show("screen-dashboard");
  const target = pendingIntent === "swap" || location.hash === "#swap" ? "swap" : "kirim";
  pendingIntent = null;
  updateAuthContext();
  switchTab(target);
  if (autoLockRemainingMs) {
    lockRemainingMs = null;
    scheduleAutoLock(autoLockRemainingMs);
  } else {
    startAutoLock();
  }
  void persistSession();
  refreshDashboard();
  loadTokenBalances();
  loadValidators();
  loadMyStaking();
  loadHistory();
  void resolveRpcEndpoint("session-start");
  clearInterval(refreshTimer);
  refreshTimer = setInterval(() => {
    if (session && !document.hidden) refreshDashboard();
  }, REFRESH_MS);
}
function lockWallet(message) {
  clearPersistedSession();
  if (location.hash === "#swap") pendingIntent = "swap";
  wipeSessionSecrets();
  session = null;
  client = null;
  clearInterval(refreshTimer);
  stopAutoLock();
  clearSensitiveState();
  updateConnectState();
  showAuthScreen();
  if (message) setText("unlock-error", message);
}
// Idle auto-lock: resets on real activity (throttled), pauses while
// the tab is hidden, resumes with the remaining time when visible.
let lockDeadline = 0;
let lockRemainingMs = null;
let lastActivityResetAt = 0;
function autoLockMinutes() {
  const stored = Number(storedValue("zeles.autoLockMinutes"));
  return [1, 5, 15, 30].includes(stored) ? stored : DEFAULT_AUTO_LOCK_MINUTES;
}
function scheduleAutoLock(ms) {
  clearTimeout(lockTimer);
  lockDeadline = Date.now() + ms;
  lockTimer = setTimeout(() => {
    lockTimer = null;
    lockRemainingMs = null;
    lockWallet(
      `Wallet auto-locked after ${autoLockMinutes()} minute(s) of inactivity.`,
    );
  }, ms);
}
function startAutoLock() {
  lockRemainingMs = null;
  scheduleAutoLock(autoLockMinutes() * 60 * 1000);
}
function stopAutoLock() {
  clearTimeout(lockTimer);
  lockTimer = null;
  lockRemainingMs = null;
  lockDeadline = 0;
}
function noteActivity() {
  if (!session || document.hidden) return;
  const now = Date.now();
  if (now - lastActivityResetAt < 15_000) return; // reference pattern throttle
  lastActivityResetAt = now;
  touchPersistedSession();
  scheduleAutoLock(autoLockMinutes() * 60 * 1000);
}
for (const event of ["pointerdown", "keydown", "wheel", "touchstart"]) {
  document.addEventListener(event, noteActivity, { passive: true });
}
window.addEventListener("focus", noteActivity);
document.addEventListener("visibilitychange", () => {
  if (!session) return;
  if (document.hidden) {
    if (lockTimer) {
      lockRemainingMs = Math.max(0, lockDeadline - Date.now());
      clearTimeout(lockTimer);
      lockTimer = null;
    }
  } else {
    // Reference pattern: pause while hidden, restart with a full
    // idle interval when the page becomes visible again.
    lockRemainingMs = null;
    touchPersistedSession();
    scheduleAutoLock(autoLockMinutes() * 60 * 1000);
  }
});

function applyZelBalance(balance) {
  const text = balance.balance_zel ?? fmtBase(balance.balance_base_units);
  setText("dash-balance", text);
  setText("dash-bal-zel", text);
  setText("swap-bal-zel", text);
  swapBalances.ZEL = text;
  try {
    knownBalanceBase = BigInt(balance.balance_base_units);
    swapBalancesBase.ZEL = knownBalanceBase;
  } catch {
    knownBalanceBase = null;
    delete swapBalancesBase.ZEL;
  }
  setText("dash-nonce", balance.nonce ?? "—");
  updateSwapSides();
}
async function refreshDashboard() {
  if (!session || !client || dashboardRefreshActive) return;
  dashboardRefreshActive = true;
  try {
    await refreshDashboardInner();
  } finally {
    dashboardRefreshActive = false;
  }
}
async function refreshDashboardInner() {
  if (!session || !client) return;
  const token = captureLoad("dashboard");
  const address = session.wallet.address;
  const currentClient = client;
  const previousStatus = rpcStatus;
  const [healthResult, balanceResult] = await Promise.allSettled([
    currentClient.health(),
    currentClient.balance(address),
  ]);
  if (!loadCurrent("dashboard", token) || client !== currentClient) return;
  const healthOk = healthResult.status === "fulfilled";
  const balanceOk = balanceResult.status === "fulfilled";
  // Hysteresis: one slow tunnel round must not flip a connected
  // wallet to "offline" (and wipe the known balance). Only two
  // consecutive health failures declare disconnection.
  if (healthOk) rpcFailStreak = 0;
  else rpcFailStreak += 1;
  const tolerateFailure = !healthOk && rpcFailStreak < 2 &&
    previousStatus === "connected";
  if (balanceOk) applyZelBalance(balanceResult.value);
  if (healthOk) {
    const health = healthResult.value;
    const chainId = health.chain_id ?? health.chainId ?? "?";
    const expected = expectedChainId();
    if (expected && chainId !== expected) {
      setRpcStatus("wrong-network", currentClient.baseUrl, health);
      setText("dash-error",
        `Wrong network: this RPC node reports chain "${chainId}", but the ` +
        `wallet is configured for "${expected}". Signing is disabled until ` +
        "the RPC URL in Settings points at the right network.");
      noteRpcFailure();
      return;
    }
    setRpcStatus("connected", currentClient.baseUrl, health);
    if (balanceOk && knownBalanceBase !== null) {
      balanceKnownFor = address;
      balanceKnownUrl = currentClient.baseUrl;
    } else {
      balanceKnownFor = null;
      balanceKnownUrl = null;
      if (!balanceOk) knownBalanceBase = null;
    }
  } else if (!tolerateFailure) {
    setRpcStatus("disconnected", currentClient.baseUrl);
  }
  if (healthOk && balanceOk && knownBalanceBase !== null) {
    setText("dash-error", "");
    if (previousStatus === "disconnected" ||
        previousStatus === "wrong-network") {
      // Reconnected after an outage: panels that failed while offline
      // (staking, history, token balances) reload now.
      loadTokenBalances();
      loadValidators();
      loadMyStaking();
      loadHistory();
    }
  } else if (healthOk) {
    setText("dash-error",
      "Connected to the RPC node, but your balance could not be " +
      "loaded. Signing is disabled until it loads. Retrying " +
      "automatically…");
    noteRpcFailure();
  } else if (tolerateFailure) {
    // Keep the connected banner and known balance; next refresh
    // decides. No error banner for a single slow round.
  } else {
    setText("dash-error",
      "Unable to connect to the network. Signing is disabled until " +
      "the wallet reconnects. Reconnecting automatically — check " +
      "your connection, or change the RPC URL in Settings.");
    noteRpcFailure();
  }
}

// --- Tab ---
function switchTab(name) {
  for (const btn of document.querySelectorAll("nav.tabs button")) {
    btn.setAttribute("aria-selected", btn.dataset.tab === name ? "true" : "false");
  }
  for (const tab of ["kirim", "terima", "swap", "staking", "contract", "riwayat", "pengaturan"]) {
    const panel = $(`tab-${tab}`);
    panel.classList.toggle("hidden", tab !== name);
    if (tab === name) {
      panel.classList.remove("tab-panel");
      void panel.offsetWidth; // restart the panel transition
      panel.classList.add("tab-panel");
    }
  }
  // Keep the #swap deep link in sync without triggering hashchange.
  if (name === "swap" && location.hash !== "#swap") {
    history.replaceState(null, "", "#swap");
  } else if (name !== "swap" && location.hash === "#swap") {
    history.replaceState(null, "", location.pathname + location.search);
  }
  if (!session) return;
  if (name === "swap") loadSwap();
  if (name === "staking") { loadValidators(); loadMyStaking(); }
  if (name === "riwayat") loadHistory();
}
for (const btn of document.querySelectorAll("nav.tabs button")) {
  btn.addEventListener("click", () => switchTab(btn.dataset.tab));
}
for (const btn of document.querySelectorAll("[data-goto-tab]")) {
  btn.addEventListener("click", () => switchTab(btn.dataset.gotoTab));
}
// Deep link: wallet/#swap opens the Swap tab, or explains that a wallet is
// needed first and remembers the intent through create/import/unlock.
window.addEventListener("hashchange", () => {
  if (location.hash === "#swap") {
    if (session) switchTab("swap");
    else { pendingIntent = "swap"; showAuthScreen(); }
  } else if (!session && pendingIntent === "swap") {
    pendingIntent = null;
    updateAuthContext();
  }
});

// --- Create wallet ---
function renderSeedGrid(el, phrase) {
  el.innerHTML = phrase.split(/\s+/).map((word, i) =>
    `<div class="word"><span class="num">${i + 1}</span>${escapeHtml(word)}</div>`,
  ).join("");
}
// Create/import always add a new wallet; existing wallets on this
// device are never overwritten. Cancelling returns to wherever the
// flow was started from (dashboard, unlock, or welcome).
function cancelAuthFlow() {
  clearSensitiveState();
  if (session) {
    show("screen-dashboard");
    renderSessionIdentity();
    renderWalletPickers();
    renderAccountPicker();
    updateConnectState();
    refreshDashboard();
    loadTokenBalances();
  } else {
    showAuthScreen();
  }
  updateAuthContext();
}
function startCreateWallet() {
  try {
    pendingCreatePhrase = sdk.generateMnemonic();
  } catch (err) {
    setText("wasm-error", `Failed to create seed phrase: ${errorMessage(err)}`);
    $("wasm-error").classList.remove("hidden");
    return;
  }
  renderSeedGrid($("seed-grid"), pendingCreatePhrase);
  $("create-noted").checked = false;
  for (const id of ["create-password", "create-password2", "create-passphrase", "create-wallet-name"]) {
    $(id).value = "";
  }
  $("create-account").value = "0";
  // 3 distinct random positions for confirmation
  const positions = new Set();
  while (positions.size < 3) positions.add(Math.floor(Math.random() * 24));
  confirmPositions = [...positions].sort((a, b) => a - b);
  $("create-confirm-words").innerHTML = confirmPositions.map((pos) => `
    <label for="confirm-word-${pos}">Word #${pos + 1}</label>
    <input id="confirm-word-${pos}" type="text" autocomplete="off" spellcheck="false">`,
  ).join("");
  $("create-step-seed").classList.remove("hidden");
  $("create-step-password").classList.add("hidden");
  setCreateStep("seed");
  updateCreateNextState();
  setText("create-error", "");
  setText("create-password-error", "");
  show("screen-create");
  updateAuthContext();
}
$("btn-goto-create").addEventListener("click", startCreateWallet);
$("btn-unlock-create")?.addEventListener("click", startCreateWallet);
$("btn-add-wallet-create")?.addEventListener("click", startCreateWallet);
function setCreateStep(step) {
  for (const li of document.querySelectorAll("#create-steps li")) {
    const isCurrent = li.dataset.step === step;
    if (isCurrent) li.setAttribute("aria-current", "step");
    else li.removeAttribute("aria-current");
    li.classList.toggle("done", step === "password" && li.dataset.step === "seed");
  }
}
// Continue stays disabled until the backup acknowledgement is checked
// and all 3 confirmation words are filled in (values are verified on
// click, exactly as before).
function updateCreateNextState() {
  const noted = $("create-noted")?.checked;
  const filled = confirmPositions.every(
    (pos) => $(`confirm-word-${pos}`)?.value.trim(),
  );
  const btn = $("btn-create-next");
  if (btn) btn.disabled = !(noted && filled);
}
$("create-noted")?.addEventListener("change", updateCreateNextState);
$("create-confirm-words")?.addEventListener("input", updateCreateNextState);
$("btn-copy-seed")?.addEventListener("click", () => {
  if (pendingCreatePhrase) {
    copyText(pendingCreatePhrase.trim().replace(/\s+/g, " "), "copy-seed-feedback");
  }
});
$("btn-create-cancel").addEventListener("click", cancelAuthFlow);
$("btn-create-next").addEventListener("click", () => {
  if (!$("create-noted").checked) {
    showFormError("create-error", "First confirm that you have written down the seed phrase.");
    return;
  }
  const words = pendingCreatePhrase.split(/\s+/);
  for (const pos of confirmPositions) {
    const typed = $(`confirm-word-${pos}`).value.trim().toLowerCase();
    if (typed !== words[pos]) {
      showFormError("create-error", `Word #${pos + 1} does not match. Check your backup.`);
      return;
    }
  }
  setText("create-error", "");
  $("create-step-seed").classList.add("hidden");
  $("create-step-password").classList.remove("hidden");
  setCreateStep("password");
  $("create-password")?.focus();
});
$("btn-create-back").addEventListener("click", () => {
  $("create-step-password").classList.add("hidden");
  $("create-step-seed").classList.remove("hidden");
  setCreateStep("seed");
  updateCreateNextState();
});
async function finishCreateOrImport(phrase, passphrase, accountIndex, password, label) {
  // Derive the wallet BEFORE saving anything: an invalid account index or
  // phrase must never touch the stored wallets.
  const wallet = sdk.walletFromMnemonic(phrase, { passphrase, accountIndex });
  const added = await walletStore.addWallet({
    label,
    password,
    data: { phrase, passphrase, accountIndex },
    address: wallet.address,
  });
  startSession({
    walletId: added.wallet.id,
    walletLabel: added.wallet.label,
    phrase, passphrase, accountIndex,
    key: added.key, saltB64: added.saltB64, wallet,
    keyIterations: added.iterations,
  });
}
// Local, advisory strength estimate (length + character classes).
// The hard rule stays "at least 8 characters" in checkPasswordPair.
function passwordStrength(password) {
  if (!password) return { score: 0, label: "" };
  let score = 0;
  if (password.length >= 8) score += 1;
  if (password.length >= 12) score += 1;
  if (password.length >= 16) score += 1;
  const classes = [/[a-z]/, /[A-Z]/, /\d/, /[^A-Za-z0-9]/]
    .filter((re) => re.test(password)).length;
  if (classes >= 3) score += 1;
  if (classes === 4 && password.length >= 12) score += 1;
  score = Math.min(4, score);
  const labels = [
    "Too short — use at least 8 characters.",
    "Weak — longer is stronger; 12+ characters is a good target.",
    "Fair — add length or mix letters, numbers, and symbols.",
    "Good password strength.",
    "Strong password.",
  ];
  return { score, label: labels[score] };
}
function wirePasswordMeter(inputId, fillId, labelId) {
  const input = $(inputId);
  if (!input) return;
  const update = () => {
    const { score, label } = passwordStrength(input.value);
    const fill = $(fillId);
    if (fill) {
      fill.style.width = `${score * 25}%`;
      fill.dataset.score = String(score);
    }
    setText(labelId, label);
  };
  input.addEventListener("input", update);
  update();
}
wirePasswordMeter("create-password", "create-pw-fill", "create-password-strength");
wirePasswordMeter("import-password", "import-pw-fill", "import-password-strength");
function checkPasswordPair(pwId, pw2Id, errorId) {
  const pw = $(pwId).value;
  if (pw.length < 8) {
    showFormError(errorId, "Password must be at least 8 characters.");
    return null;
  }
  if (pw !== $(pw2Id).value) {
    showFormError(errorId, "Passwords do not match.");
    return null;
  }
  return pw;
}
$("btn-create-finish").addEventListener("click", async () => {
  const password = checkPasswordPair("create-password", "create-password2", "create-password-error");
  if (!password) return;
  let accountIndex;
  try {
    accountIndex = parseAccountIndex($("create-account").value);
  } catch (err) {
    showFormError("create-password-error", errorMessage(err));
    return;
  }
  setBusy(["btn-create-finish", "btn-create-back"], true);
  try {
    await finishCreateOrImport(
      pendingCreatePhrase, $("create-passphrase").value, accountIndex, password,
      $("create-wallet-name").value,
    );
  } catch (err) {
    showFormError("create-password-error", errorMessage(err));
  } finally {
    setBusy(["btn-create-finish", "btn-create-back"], false);
  }
});

// --- Import ---
function normalizePhrase(text) {
  return String(text ?? "").trim().toLowerCase().replace(/\s+/g, " ");
}
function startImportWallet() {
  for (const id of [
    "import-phrase", "import-passphrase", "import-password",
    "import-password2", "import-wallet-name",
  ]) {
    const el = $(id);
    if (el) el.value = "";
  }
  $("import-account").value = "0";
  setText("import-phrase-status", "");
  setText("import-error", "");
  show("screen-import");
  updateAuthContext();
}
$("btn-goto-import").addEventListener("click", startImportWallet);
$("btn-unlock-import")?.addEventListener("click", startImportWallet);
$("btn-add-wallet-import")?.addEventListener("click", startImportWallet);
$("btn-import-cancel").addEventListener("click", cancelAuthFlow);
$("import-phrase").addEventListener("input", () => {
  const phrase = normalizePhrase($("import-phrase").value);
  if (!phrase) { setText("import-phrase-status", ""); return; }
  const count = phrase.split(" ").length;
  const valid = sdk.validateMnemonic(phrase);
  setText("import-phrase-status", valid
    ? "Seed phrase is valid (24 words, checksum matches)."
    : `${count} words — seed phrase is not valid yet. ZELES uses 24 words.`);
});
$("btn-import-finish").addEventListener("click", async () => {
  const phrase = normalizePhrase($("import-phrase").value);
  if (!sdk.validateMnemonic(phrase)) {
    showFormError("import-error", "Invalid seed phrase. Please check the 24 words again.");
    return;
  }
  const password = checkPasswordPair("import-password", "import-password2", "import-error");
  if (!password) return;
  let accountIndex;
  try {
    accountIndex = parseAccountIndex($("import-account").value);
  } catch (err) {
    showFormError("import-error", errorMessage(err));
    return;
  }
  setBusy(["btn-import-finish", "btn-import-cancel"], true);
  try {
    await finishCreateOrImport(
      phrase, $("import-passphrase").value, accountIndex, password,
      $("import-wallet-name").value,
    );
  } catch (err) {
    showFormError("import-error", errorMessage(err));
  } finally {
    setBusy(["btn-import-finish", "btn-import-cancel"], false);
  }
});

// --- Unlock the selected wallet & forget it ---
$("btn-unlock").addEventListener("click", async () => {
  setBusy(["btn-unlock", "btn-delete-wallet"], true);
  try {
    const active = activeWalletMeta();
    if (!active) {
      throw new Error(walletStoreError
        ? errorMessage(walletStoreError)
        : "No stored wallet found on this device.");
    }
    // Each wallet unlocks with its own password; a legacy iteration
    // count is upgraded for that wallet inside the store.
    await unlockWalletById(active.id, $("unlock-password").value);
  } catch (err) {
    showFormError("unlock-error", errorMessage(err));
  } finally {
    setBusy(["btn-unlock", "btn-delete-wallet"], false);
  }
});
$("unlock-password").addEventListener("keydown", (e) => {
  if (e.key === "Enter") $("btn-unlock").click();
});
$("btn-delete-wallet").addEventListener("click", () => {
  if ($("delete-confirm").value.trim() !== "DELETE") {
    showFormError("delete-error", "Type DELETE exactly to confirm.");
    return;
  }
  const active = activeWalletMeta();
  if (!active) {
    showFormError("delete-error", "No stored wallet found on this device.");
    return;
  }
  try {
    // Forget only the selected wallet; the picker then shows the
    // remaining wallets (or the welcome screen when none are left).
    forgetWalletById(active.id);
    if (!session) showAuthScreen();
  } catch (err) {
    showFormError("delete-error", errorMessage(err));
  }
});
$("btn-lock").addEventListener("click", () => lockWallet(""));
$("btn-lock-header")?.addEventListener("click", () => lockWallet(""));
$("btn-refresh").addEventListener("click", () => {
  // Manual refresh also re-runs endpoint selection, so a dead
  // endpoint fails over immediately instead of being retried.
  requestEndpointRediscovery(true);
  void resolveRpcEndpoint("manual-refresh");
  reloadNetworkData();
});
$("btn-copy-address").addEventListener("click", () => {
  if (session) copyText(session.wallet.address, "copy-feedback");
});
$("btn-copy-address-2").addEventListener("click", () => {
  if (session) copyText(session.wallet.address, "copy-feedback-2");
});

// --- Send (review snapshot = signed data) ---
$("send-to").addEventListener("input", () => {
  const to = $("send-to").value.trim();
  if (!to) { setText("send-to-status", ""); return; }
  setText("send-to-status", sdk.isValidAddress(to)
    ? "Address is valid (checksum matches)."
    : "Address is not valid yet — it must be zel + 68 hex with a correct checksum.");
});
function totalZel(amountStr, feeStr) {
  try {
    const total = BigInt(sdk.parseZelAmount(amountStr)) + BigInt(sdk.parseZelAmount(feeStr));
    return `${sdk.formatZelAmount(total)} ZEL`;
  } catch {
    return `${amountStr} + ${feeStr} ZEL`;
  }
}
function cancelSendReview(notice) {
  if (!pendingSend) return;
  pendingSend = null;
  $("send-confirm").classList.add("hidden");
  $("send-form").classList.remove("hidden");
  if (notice) setText("send-error", notice);
}
for (const id of ["send-to", "send-amount", "send-fee"]) {
  $(id).addEventListener("input", () =>
    cancelSendReview("Transaction details changed. Please review again before sending."));
}
$("btn-send-review").addEventListener("click", () => {
  try {
    // Never review/sign blind: RPC must be answering and the balance
    // must be loaded. Kick off failover so recovery starts now.
    const blockReason = currentSigningBlockReason();
    if (blockReason) {
      void resolveRpcEndpoint("send-review");
      throw new Error(blockReason);
    }
    const to = $("send-to").value.trim();
    if (!sdk.isValidAddress(to)) throw new Error("Recipient address is invalid.");
    const amount = parseZelChecked($("send-amount").value, "Amount");
    const fee = parseZelChecked($("send-fee").value, "Fee");
    if (knownBalanceBase !== null &&
        amount.base + fee.base > knownBalanceBase) {
      throw new Error(
        `Insufficient balance: this send needs ${fmtBase(amount.base + fee.base)} ` +
        `ZEL including the fee, but your balance is ` +
        `${fmtBase(knownBalanceBase)} ZEL.`,
      );
    }
    pendingSend = {
      from: session.wallet.address, to,
      amount: amount.text, fee: fee.text,
      accountIndex: session.accountIndex,
    };
    setText("confirm-action", "Send ZEL");
    setText("confirm-network",
      `ZELES Testnet${expectedChainId() ? ` (${expectedChainId()})` : ""}`);
    setText("confirm-from", pendingSend.from);
    setText("confirm-to", pendingSend.to);
    setText("confirm-amount", `${pendingSend.amount} ZEL`);
    setText("confirm-fee", `${pendingSend.fee} ZEL`);
    setText("confirm-total", totalZel(pendingSend.amount, pendingSend.fee));
    setText("send-error", "");
    setText("send-result", "");
    setText("send-confirm-error", "");
    $("send-confirm-password").value = "";
    $("send-form").classList.add("hidden");
    $("send-confirm").classList.remove("hidden");
    $("send-confirm-password").focus();
  } catch (err) {
    setText("send-error", errorMessage(err));
  }
});
$("btn-send-cancel").addEventListener("click", () => cancelSendReview(""));
$("btn-send-confirm").addEventListener("click", async () => {
  const btn = $("btn-send-confirm");
  btn.disabled = true;
  try {
    if (!pendingSend) throw new Error("Please review the transaction before sending.");
    const snapshot = pendingSend;
    if (!session || session.wallet.address !== snapshot.from) {
      cancelSendReview("");
      throw new Error("The active account changed. Please review the transaction again.");
    }
    // RPC/balance gate first: do not ask for the password when the
    // transaction cannot be verified or signed right now.
    await assertCanSign();
    if (knownBalanceBase !== null) {
      const needed = BigInt(sdk.parseZelAmount(snapshot.amount)) +
        BigInt(sdk.parseZelAmount(snapshot.fee));
      if (needed > knownBalanceBase) {
        throw new Error(
          `Insufficient balance: this send needs ${fmtBase(needed)} ZEL ` +
          `including the fee, but your balance is ` +
          `${fmtBase(knownBalanceBase)} ZEL.`,
        );
      }
    }
    // Re-entered device password must decrypt this wallet before any
    // signing happens. The field is cleared either way.
    const confirmPassword = $("send-confirm-password").value;
    $("send-confirm-password").value = "";
    if (!confirmPassword) {
      throw new Error("Re-enter your wallet password to sign this transaction.");
    }
    const { data } = await decryptActiveWithPassword(confirmPassword);
    if (data.phrase !== session.phrase) {
      throw new Error("Incorrect password.");
    }
    const result = ensureOutcomeSuccess(
      await client.transfer(session.wallet, snapshot.to, snapshot.amount, {
        feeZelStr: snapshot.fee,
      }),
      "Transfer",
    );
    pendingSend = null;
    $("send-confirm").classList.add("hidden");
    $("send-form").classList.remove("hidden");
    $("send-amount").value = "";
    $("send-result").innerHTML =
      `Success! Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `at height ${escapeHtml(result.height ?? "?")}. ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
    setText("send-confirm-error", "");
    refreshDashboard();
    loadTokenBalances();
    loadHistory();
  } catch (err) {
    setText("send-confirm-error", `Failed to send: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});

// --- Faucet ---
function formatRetryAfter(secs) {
  const total = Math.ceil(Number(secs));
  if (!Number.isFinite(total) || total <= 0) return "";
  if (total < 60) return ` Try again in ${total} seconds.`;
  if (total < 3600) return ` Try again in ${Math.ceil(total / 60)} minutes.`;
  return ` Try again in ${Math.ceil(total / 3600)} hours.`;
}
// POST to the faucet service, walking endpoint candidates like the
// legacy claim below. Returns { res, data } or null when unreachable.
async function postFaucetApi(path) {
  const candidates = faucetCandidates(faucetCandidateInputs());
  for (const base of candidates) {
    try {
      const attempt = await boundFetch(`${base.replace(/\/$/, "")}${path}`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ address: session.wallet.address }),
      });
      const data = await attempt.clone().json().catch(() => null);
      const definitive = data && typeof data === "object" && attempt.status < 500;
      if (!definitive && base !== candidates[candidates.length - 1]) continue;
      return { res: attempt, data: data || {} };
    } catch { /* network failure: try the next candidate */ }
  }
  return null;
}

// On-chain faucet claim, signed by this wallet. The contract enforces
// the per-address cooldown. A zero-balance wallet first asks the
// faucet service for fee dust only (POST /api/claim-fee); the service
// cannot grant or deny the claim itself. Returns true when the claim
// completed, false when the legacy server claim should be used as a
// fallback (no contract configured, contract/RPC unreachable, or the
// fee relayer is unavailable). Cooldown and empty-faucet states are
// definitive and throw instead of falling back.
async function claimFromFaucetContract() {
  const config = await loadSwapConfig().catch(() => null);
  const faucet = config?.faucet;
  if (!faucet || !client?.claimFaucet || !client?.faucetStatus) return false;
  try {
    await assertCanSign();
  } catch {
    return false;
  }
  let info;
  try {
    const view = await client.faucetStatus(faucet, session.wallet.address);
    info = view?.return_json;
  } catch {
    return false;
  }
  if (!info) return false;
  if (!info.can_claim) {
    const remaining = Number(info.remaining_blocks) || 0;
    throw new Error(
      `Cooldown active: this address can claim again in ${remaining} blocks` +
      ` (about ${remaining} seconds).`,
    );
  }
  if (BigInt(info.balance) < BigInt(info.claim_amount)) {
    throw new Error(
      "The faucet is empty right now. Please try again after it is refilled.",
    );
  }
  const balance = await client.balance(session.wallet.address);
  const balanceBase = BigInt(balance.balance_base_units ?? "0");
  const maxFeeBase = sdk.contractMaxFeeBaseUnits(
    sdk.FAUCET_CLAIM_GAS_LIMIT || 1_000_000,
  );
  if (balanceBase < maxFeeBase) {
    setText("faucet-result", "Preparing your claim…");
    const dust = await postFaucetApi("/api/claim-fee");
    if (!dust || !dust.res.ok) {
      setText("faucet-result", "");
      if (dust?.res.status === 429 && dust.data.remaining_blocks) {
        throw new Error(
          `Cooldown active: this address can claim again in ` +
          `${dust.data.remaining_blocks} blocks (about ` +
          `${dust.data.remaining_blocks} seconds).`,
        );
      }
      return false; // relayer unavailable: legacy server claim fallback
    }
    await refreshDashboard();
  }
  const result = ensureOutcomeSuccess(
    await client.claimFaucet(session.wallet, faucet),
    "Faucet claim",
  );
  $("faucet-result").innerHTML =
    `Success. ${escapeHtml(fmtBase(info.claim_amount))} ZEL received.` +
    (result.tx_id
      ? ` Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
        `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`
      : "");
  refreshDashboard();
  loadTokenBalances();
  loadHistory();
  return true;
}
$("btn-claim-faucet").addEventListener("click", async () => {
  const btn = $("btn-claim-faucet");
  btn.disabled = true;
  setText("faucet-result", "");
  setText("faucet-error", "");
  try {
    if (await claimFromFaucetContract()) return;
    // Fallback: legacy server-paid claim (no contract configured or
    // the contract/relayer path is unavailable).
    // Saved Settings faucet first, but a dead saved tunnel no longer
    // locks the claim: network failures walk on to discovery
    // candidates (only an explicit ?faucet= parameter pins).
    const candidates = faucetCandidates(faucetCandidateInputs());
    let res = null;
    let usedBase = null;
    for (const base of candidates) {
      try {
        const attempt = await boundFetch(`${base.replace(/\/$/, "")}/api/claim`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ address: session.wallet.address }),
        });
        const peek = await attempt.clone().json().catch(() => null);
        const definitive = peek && typeof peek === "object" &&
          attempt.status < 500;
        if (!definitive && base !== candidates[candidates.length - 1]) {
          continue; // dead tunnel / 5xx / non-JSON: try next candidate
        }
        res = attempt;
        usedBase = base;
        break;
      } catch { /* network failure: try the next candidate */ }
    }
    if (res && usedBase) {
      const storedFaucet = validateEndpoint(storedValue("zeles.faucetUrl"));
      if (storedFaucet && storedFaucet !== usedBase && !query.get("faucet")) {
        try { localStorage.setItem("zeles.faucetUrl", usedBase); } catch {}
        const field = $("set-faucet");
        if (field && document.activeElement !== field) field.value = usedBase;
      }
    }
    if (!res) {
      requestEndpointRediscovery(true);
      throw new Error(
        "Could not reach the faucet service. Check your connection, or " +
        "verify the Faucet URL in Settings.",
      );
    }
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      // Surface the faucet's specific reason (cooldown, budget, balance cap…)
      throw new Error(
        `${errorMessage(data.error || `Claim was not successful (HTTP ${res.status}).`)}` +
        formatRetryAfter(data.retry_after_secs),
      );
    }
    $("faucet-result").innerHTML =
      `Success. ${escapeHtml(data.amount_zel ?? "?")} ZEL received.` +
      (data.tx_id
        ? ` Tx <span class="mono">${escapeHtml(data.tx_id)}</span> ` +
          `<a href="${escapeHtml(explorerTxLink(data.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`
        : "");
    refreshDashboard();
    loadTokenBalances();
    loadHistory();
  } catch (err) {
    setText("faucet-error", errorMessage(err));
  } finally {
    btn.disabled = false;
  }
});

// --- Staking ---
function updateStakeWarning() {
  const el = $("stake-warning");
  if (!el) return;
  const validator = $("stake-validator")?.value.trim();
  const info = validator ? validatorsByAddress.get(validator) : null;
  if (info?.jailed) {
    el.textContent =
      "Warning: this validator is currently jailed. New delegations may " +
      "not earn rewards until the validator is unjailed. Undelegating and " +
      "claiming rewards are still available.";
    el.classList.remove("hidden");
  } else {
    el.textContent = "";
    el.classList.add("hidden");
  }
}
$("stake-validator").addEventListener("input", updateStakeWarning);
async function loadValidators() {
  if (!session || !client) return;
  const token = captureLoad("validators");
  try {
    const data = await client.validators();
    if (!loadCurrent("validators", token)) return;
    const list = data.validators || [];
    validatorsByAddress = new Map(list.map((v) => [v.address, v]));
    $("validators-body").innerHTML = list.length ? list.map((v) => `
      <tr>
        <td class="mono" title="${escapeHtml(v.address)}"><img class="token-icon" src="icons/validator.svg" alt="">${escapeHtml(shortAddr(v.address))}</td>
        <td>${escapeHtml(fmtZelField(v, "total_stake_zel", "total_stake_base_units"))} ZEL</td>
        <td>${v.jailed
          ? `<span class="badge jailed">jailed${v.jail_permanent
              ? " · permanent"
              : v.jailed_until_height
                ? ` · until #${escapeHtml(String(v.jailed_until_height))}`
                : ""}</span>`
          : '<span class="badge active">active</span>'}</td>
        <td><button type="button" class="secondary small" data-validator="${escapeHtml(v.address)}">Select</button></td>
      </tr>`).join("")
      : '<tr><td colspan="4"><div class="empty-state"><p class="empty-title">No validators yet</p><p>Validators will appear here once the network publishes its set.</p></div></td></tr>';
    for (const btn of document.querySelectorAll("[data-validator]")) {
      btn.addEventListener("click", () => {
        $("stake-validator").value = btn.dataset.validator;
        updateStakeWarning();
      });
    }
    updateStakeWarning();
  } catch (err) {
    if (!loadCurrent("validators", token)) return;
    noteRpcFailure();
    $("validators-body").innerHTML =
      `<tr><td colspan="4" class="error">Failed to load validators: ${escapeHtml(errorMessage(err))}</td></tr>`;
  }
}
async function loadMyStaking() {
  if (!session || !client) return;
  const token = captureLoad("staking");
  try {
    const info = await client.staking(session.wallet.address);
    if (!loadCurrent("staking", token)) return;
    const delegations = info.delegations || [];
    const unbonding = info.unbonding || [];
    const pending = fmtZelField(info, "pending_reward_zel", "pending_reward_base_units");
    let html = `<p>Pending reward: <strong>${escapeHtml(pending)} ZEL</strong>`;
    if (info.is_validator) {
      html += ` · You are a validator (self-stake ${escapeHtml(fmtBase(info.self_stake_base_units))} ZEL${info.jailed ? ", currently jailed" : ""})`;
    }
    html += "</p>";
    html += delegations.length
      ? `<div class="table-scroll"><table><thead><tr><th>Validator</th><th>Delegation</th><th>Pending reward</th></tr></thead><tbody>${
          delegations.map((d) => `<tr>
            <td class="mono" title="${escapeHtml(d.validator)}">${escapeHtml(shortAddr(d.validator))}</td>
            <td>${escapeHtml(fmtZelField(d, "amount_zel", "amount"))} ZEL</td>
            <td>${escapeHtml(fmtZelField(d, "pending_reward_zel", "pending_reward"))} ZEL</td>
          </tr>`).join("")}</tbody></table></div>`
      : '<div class="empty-state"><p class="empty-title">No delegations yet</p><p>Select a validator above and delegate ZEL to start earning a share of fees.</p></div>';
    if (unbonding.length) {
      html += `<h3>Unbonding</h3><div class="table-scroll"><table>
        <thead><tr><th>Validator</th><th>Amount</th><th>Releases at</th></tr></thead><tbody>${
        unbonding.map((u) => `<tr>
          <td class="mono" title="${escapeHtml(u.validator)}">${escapeHtml(shortAddr(u.validator))}</td>
          <td>${escapeHtml(fmtZelField(u, "amount_zel", "amount"))} ZEL</td>
          <td>${u.release_unix ? escapeHtml(new Date(u.release_unix * 1000).toLocaleString("en-US")) : "—"}</td>
        </tr>`).join("")}</tbody></table></div>`;
    }
    $("my-staking").innerHTML = html;
    updateUnjailPanel(info);
  } catch (err) {
    if (!loadCurrent("staking", token)) return;
    noteRpcFailure();
    $("my-staking").innerHTML =
      `<p class="error">Failed to load staking positions: ${escapeHtml(errorMessage(err))}</p>`;
  }
}
function updateUnjailPanel(info) {
  const panel = $("unjail-panel");
  if (!panel) return;
  const show = Boolean(info?.is_validator && info?.jailed);
  panel.classList.toggle("hidden", !show);
  if (!show) return;
  const btn = $("btn-unjail");
  if (info.jail_permanent) {
    setText("unjail-text",
      "Your validator is permanently jailed for double-signing and cannot rejoin the active set.");
    btn.disabled = true;
  } else if (info.unjail_eligible) {
    setText("unjail-text",
      "Your validator is jailed for downtime and the jail period is over. " +
      "Unjail to rejoin the active set (the fee above applies).");
    btn.disabled = false;
  } else {
    setText("unjail-text",
      `Your validator is jailed for downtime. Unjail becomes available at block height ` +
      `${info.jailed_until_height ?? "—"} once the minimum jail period ends and self-stake is sufficient.`);
    btn.disabled = true;
  }
}
$("btn-unjail")?.addEventListener("click", async () => {
  const btn = $("btn-unjail");
  btn.disabled = true;
  setText("stake-result", "");
  setText("stake-error", "");
  try {
    const fee = parseZelChecked($("stake-fee").value, "Fee");
    await assertCanSign();
    const result = await client.unjail(session.wallet, { feeZelStr: fee.text });
    ensureOutcomeSuccess(result, "Unjail");
    $("stake-result").innerHTML = txSuccessHtml("Unjail", result);
    refreshDashboard();
    loadValidators();
    loadMyStaking();
    loadHistory();
  } catch (err) {
    setText("stake-error", `Unjail failed: ${errorMessage(err)}`);
    loadMyStaking();
  }
});
async function stakeAction(action) {
  const buttons = ["btn-delegate", "btn-undelegate", "btn-claim-reward"];
  setBusy(buttons, true);
  setText("stake-result", "");
  setText("stake-error", "");
  try {
    const validator = $("stake-validator").value.trim();
    if (!sdk.isValidAddress(validator)) {
      throw new Error("Select or enter a valid validator address first.");
    }
    updateStakeWarning();
    const fee = parseZelChecked($("stake-fee").value, "Fee");
    await assertCanSign();
    let result;
    if (action === "claim") {
      result = await client.claimReward(session.wallet, validator, { feeZelStr: fee.text });
    } else {
      const amount = parseZelChecked($("stake-amount").value, "Amount");
      if (action === "delegate" && knownBalanceBase !== null &&
          amount.base + fee.base > knownBalanceBase) {
        throw new Error(
          `Insufficient balance: delegating needs ` +
          `${fmtBase(amount.base + fee.base)} ZEL including the fee, ` +
          `but your balance is ${fmtBase(knownBalanceBase)} ZEL.`,
        );
      }
      result = action === "delegate"
        ? await client.delegate(session.wallet, validator, amount.text, { feeZelStr: fee.text })
        : await client.undelegate(session.wallet, validator, amount.text, { feeZelStr: fee.text });
    }
    ensureOutcomeSuccess(result, {
      delegate: "Delegate", undelegate: "Undelegate", claim: "Claim reward",
    }[action]);
    $("stake-result").innerHTML = txSuccessHtml("Staking transaction", result);
    refreshDashboard();
    loadTokenBalances();
    loadValidators();
    loadMyStaking();
    loadHistory();
  } catch (err) {
    setText("stake-error", `Failed: ${errorMessage(err)}`);
  } finally {
    setBusy(buttons, false);
  }
}
$("btn-delegate").addEventListener("click", () => stakeAction("delegate"));
$("btn-undelegate").addEventListener("click", () => stakeAction("undelegate"));
$("btn-claim-reward").addEventListener("click", () => stakeAction("claim"));

// --- Contract ---
function parseJsonArgs(id) {
  const text = $(id).value.trim() || "{}";
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new Error('Arguments must be a valid JSON object, e.g. {"amount": 5}.');
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error('Arguments must be a JSON object, e.g. {"amount": 5}.');
  }
  return parsed;
}
function parseGasLimit(id) {
  const raw = $(id).value.trim();
  if (!/^\d+$/.test(raw) || Number(raw) <= 0 ||
      Number(raw) > Number.MAX_SAFE_INTEGER) {
    throw new Error("Gas limit must be a positive integer.");
  }
  return Number(raw);
}
function outcomeText(result) {
  const outcome = result?.outcome ?? result;
  return JSON.stringify(outcome, null, 2);
}
$("btn-view").addEventListener("click", async () => {
  const btn = $("btn-view");
  btn.disabled = true;
  setText("view-error", "");
  try {
    const address = $("view-address").value.trim();
    if (!sdk.isValidAddress(address)) throw new Error("Contract address is invalid.");
    const method = $("view-method").value.trim();
    if (!method) throw new Error("Method is required.");
    const result = await client.viewContract(address, method, parseJsonArgs("view-args"));
    const out = $("view-output");
    out.textContent = result.return_json !== undefined
      ? JSON.stringify(result.return_json, null, 2)
      : outcomeText(result);
    out.classList.remove("hidden");
  } catch (err) {
    const out = $("view-output");
    out.textContent = "";
    out.classList.add("hidden");
    noteRpcFailure();
    setText("view-error", `View failed: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});
function cancelCallReview(notice) {
  if (!pendingCall) return;
  pendingCall = null;
  $("call-confirm").classList.add("hidden");
  if (notice) setText("call-error", notice);
}
for (const id of ["call-address", "call-method", "call-args", "call-attached", "call-gas"]) {
  $(id).addEventListener("input", () =>
    cancelCallReview("Call details changed. Please review again before signing."));
}
$("btn-call-review").addEventListener("click", () => {
  try {
    const blockReason = currentSigningBlockReason();
    if (blockReason) {
      void resolveRpcEndpoint("call-review");
      throw new Error(blockReason);
    }
    const address = $("call-address").value.trim();
    if (!sdk.isValidAddress(address)) throw new Error("Contract address is invalid.");
    const method = $("call-method").value.trim();
    if (!method) throw new Error("Method is required.");
    const args = parseJsonArgs("call-args");
    const attached = parseZelChecked($("call-attached").value, "ZEL attached", { allowZero: true });
    const gasLimit = parseGasLimit("call-gas");
    pendingCall = {
      from: session.wallet.address, address, method, args,
      attached: attached.text, gasLimit,
    };
    setText("call-confirm-text",
      `You are about to call ${method} at ${address} with arguments ` +
      `${JSON.stringify(args)}, ${attached.text} ZEL attached and a gas limit of ` +
      `${gasLimit}. The gas fee is deducted from your balance; unused gas ` +
      "is refunded. Failed contract transactions still charge the gas fee used.");
    setText("call-error", "");
    setText("call-result", "");
    $("call-confirm").classList.remove("hidden");
  } catch (err) {
    setText("call-error", errorMessage(err));
  }
});
$("btn-call-cancel").addEventListener("click", () => cancelCallReview(""));
$("btn-call-confirm").addEventListener("click", async () => {
  const btn = $("btn-call-confirm");
  btn.disabled = true;
  try {
    if (!pendingCall) throw new Error("Please review the call before signing.");
    const snapshot = pendingCall;
    if (!session || session.wallet.address !== snapshot.from) {
      cancelCallReview("");
      throw new Error("The active account changed. Please review the call again.");
    }
    await assertCanSign();
    const result = ensureOutcomeSuccess(
      await client.callContract(session.wallet, snapshot.address, snapshot.method, snapshot.args, {
        attachedZelStr: snapshot.attached,
        gasLimit: snapshot.gasLimit,
      }),
      "Contract call",
    );
    pendingCall = null;
    $("call-confirm").classList.add("hidden");
    $("call-result").innerHTML =
      `Call successful! Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
    setText("call-error", "");
    refreshDashboard();
    loadTokenBalances();
    loadHistory();
  } catch (err) {
    setText("call-error", `Call failed: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});
function cancelDeployReview(notice) {
  if (!pendingDeploy) return;
  pendingDeploy = null;
  deployBytes = null;
  deployFileName = "";
  $("deploy-confirm").classList.add("hidden");
  if (notice) setText("deploy-error", notice);
}
for (const id of ["deploy-file", "deploy-args", "deploy-attached", "deploy-gas"]) {
  $(id).addEventListener("input", () =>
    cancelDeployReview("Deployment details changed. Please review again before signing."));
  $(id).addEventListener("change", () =>
    cancelDeployReview("Deployment details changed. Please review again before signing."));
}
$("btn-deploy-review").addEventListener("click", async () => {
  try {
    const blockReason = currentSigningBlockReason();
    if (blockReason) {
      void resolveRpcEndpoint("deploy-review");
      throw new Error(blockReason);
    }
    const file = $("deploy-file").files?.[0];
    if (!file) throw new Error("Select a .wasm file first.");
    if (file.size > MAX_WASM_BYTES) {
      throw new Error(
        `Contract code is too large: ${file.size} bytes (maximum ${MAX_WASM_BYTES} bytes).`,
      );
    }
    const args = parseJsonArgs("deploy-args");
    const attached = parseZelChecked($("deploy-attached").value, "ZEL attached", { allowZero: true });
    const gasLimit = parseGasLimit("deploy-gas");
    const bytes = new Uint8Array(await file.arrayBuffer());
    const isWasm = bytes.length >= 4 &&
      bytes[0] === 0x00 && bytes[1] === 0x61 && bytes[2] === 0x73 && bytes[3] === 0x6d;
    if (!isWasm) {
      throw new Error("Selected file is not a WebAssembly module (missing WASM magic bytes).");
    }
    deployBytes = bytes;
    deployFileName = file.name;
    pendingDeploy = {
      from: session.wallet.address, fileName: file.name, bytes,
      args, attached: attached.text, gasLimit,
    };
    setText("deploy-confirm-text",
      `You are about to deploy ${file.name} (${bytes.length} bytes) with init ` +
      `arguments ${JSON.stringify(args)}, ${attached.text} ZEL attached and a gas ` +
      `limit of ${gasLimit}. Contract code is immutable after deployment, ` +
      "and a storage deposit is locked from your balance.");
    setText("deploy-error", "");
    setText("deploy-result", "");
    $("deploy-confirm").classList.remove("hidden");
  } catch (err) {
    setText("deploy-error", errorMessage(err));
  }
});
$("btn-deploy-cancel").addEventListener("click", () => cancelDeployReview(""));
$("btn-deploy-confirm").addEventListener("click", async () => {
  const btn = $("btn-deploy-confirm");
  btn.disabled = true;
  try {
    if (!pendingDeploy) throw new Error("Select a .wasm file and review first.");
    const snapshot = pendingDeploy;
    if (!session || session.wallet.address !== snapshot.from) {
      cancelDeployReview("");
      throw new Error("The active account changed. Please review the deployment again.");
    }
    await assertCanSign();
    const result = ensureOutcomeSuccess(
      await client.deployContract(session.wallet, snapshot.bytes, snapshot.args, {
        attachedZelStr: snapshot.attached,
        gasLimit: snapshot.gasLimit,
      }),
      "Deployment",
    );
    const contractAddress = result.outcome?.contract_address;
    $("deploy-result").innerHTML =
      `Deployment successful! Tx <span class="mono">${escapeHtml(result.tx_id)}</span>` +
      (contractAddress
        ? `<br>Contract address: <span class="mono">${escapeHtml(contractAddress)}</span>`
        : "") +
      ` <a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
    if (contractAddress) {
      $("view-address").value = contractAddress;
      $("call-address").value = contractAddress;
    }
    // Reset the deploy form completely after success.
    pendingDeploy = null;
    deployBytes = null;
    deployFileName = "";
    $("deploy-confirm").classList.add("hidden");
    $("deploy-file").value = "";
    $("deploy-args").value = "{}";
    $("deploy-attached").value = "0";
    $("deploy-gas").value = "5000000";
    setText("deploy-error", "");
    refreshDashboard();
    loadTokenBalances();
    loadHistory();
  } catch (err) {
    setText("deploy-error", `Deployment failed: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});

// --- Swap (AMM pools ZEL/ZUSD, WZEL/ZUSD, WBTC/ZUSD) ---
const TOKEN_META = {
  ZEL: { symbol: "ZEL", decimals: 9, icon: "icons/zel.svg", native: true },
  WZEL: { symbol: "WZEL", decimals: 9, icon: "icons/wzel.svg" },
  WBTC: { symbol: "WBTC", decimals: 8, icon: "icons/wbtc.svg" },
  ZUSD: { symbol: "ZUSD", decimals: 9, icon: "icons/zusd.svg" },
};

async function loadSwapConfig(force = false) {
  if (swapConfig && !force && !swapConfig.failed) return swapConfig;
  let fileConfig = {};
  let fetchOk = false;
  try {
    const res = await boundFetch("../swap-config.json", { cache: "no-store" });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    fileConfig = await res.json();
    fetchOk = true;
  } catch { /* manual settings still work; a failed config is not cached forever */ }
  const tokens = { ...TOKEN_META };
  for (const [symbol, meta] of Object.entries(fileConfig.tokens || {})) {
    tokens[symbol] = { ...tokens[symbol], ...meta, symbol };
  }
  let pools = Array.isArray(fileConfig.pools) ? fileConfig.pools : [];
  // Manual settings override the ZEL/ZUSD pool and ZUSD token.
  const manualAmm = configValue("amm", "zeles.ammAddress", "");
  const manualToken = configValue("token", "zeles.tokenAddress", "");
  if (sdk.isValidAddress(manualToken)) tokens.ZUSD.address = manualToken;
  else if (fileConfig.token) tokens.ZUSD.address = fileConfig.token;
  if (sdk.isValidAddress(manualAmm)) {
    pools = pools.filter((pool) => pool.id !== "ZEL/ZUSD");
    pools.unshift({ id: "ZEL/ZUSD", amm: manualAmm, base: "ZEL", quote: "ZUSD" });
  } else if (!pools.length && fileConfig.amm) {
    pools = [{ id: "ZEL/ZUSD", amm: fileConfig.amm, base: "ZEL", quote: "ZUSD" }];
  }
  swapConfig = {
    tokens,
    pools,
    failed: !fetchOk,
    faucet: sdk.isValidAddress(fileConfig.faucet) ? fileConfig.faucet : null,
  };
  // Settings must show the configured pool/token even before the Swap
  // tab is opened (config also loads for dashboard token balances).
  const zelPool = pools.find((pool) => pool.id === "ZEL/ZUSD");
  const ammField = $("set-amm");
  const tokenField = $("set-token");
  if (ammField && document.activeElement !== ammField) {
    ammField.value = zelPool?.amm || "";
  }
  if (tokenField && document.activeElement !== tokenField) {
    tokenField.value = tokens.ZUSD.address || "";
  }
  return swapConfig;
}

function currentPool() {
  const id = $("swap-pair").value;
  return swapConfig?.pools.find((pool) => pool.id === id) || swapConfig?.pools[0] || null;
}

function parseUnits(text, decimals, label) {
  const trimmed = String(text ?? "").trim();
  if (!trimmed) throw new Error(`${label} is required.`);
  const match = /^(\d+)(?:\.(\d+))?$/.exec(trimmed);
  if (!match) throw new Error(`${label} must be a positive number.`);
  if ((match[2] || "").length > decimals) {
    throw new Error(`${label} supports at most ${decimals} decimals.`);
  }
  const frac = (match[2] || "").padEnd(decimals, "0");
  return BigInt(match[1]) * 10n ** BigInt(decimals) + BigInt(frac || "0");
}
function parsePositiveUnits(text, decimals, label) {
  const value = parseUnits(text, decimals, label);
  if (value <= 0n) throw new Error(`${label} must be greater than 0.`);
  return value;
}

function fmtUnits(value, decimals) {
  const v = BigInt(value ?? "0");
  const base = 10n ** BigInt(decimals);
  const whole = (v / base).toLocaleString("en-US");
  const frac = (v % base).toString().padStart(decimals, "0").replace(/0+$/, "");
  return frac ? `${whole}.${frac}` : whole;
}

function slippageBps() {
  const raw = $("swap-slippage").value.trim();
  // Strict parse: plain decimal, at most 2 decimal places (basis points).
  if (!/^(?:\d+(?:\.\d{1,2})?|\.\d{1,2})$/.test(raw)) {
    throw new Error("Slippage tolerance must be a number between 0 and 50 (max 2 decimals).");
  }
  const pct = Number(raw);
  if (pct < 0 || pct > 50) {
    throw new Error("Slippage tolerance must be 0–50%.");
  }
  return BigInt(Math.round(pct * 100));
}

function quoteOut(amountIn, reserveIn, reserveOut) {
  if (amountIn <= 0n || reserveIn <= 0n || reserveOut <= 0n) return 0n;
  const inWithFee = amountIn * 9970n;
  return (inWithFee * reserveOut) / (reserveIn * 10000n + inWithFee);
}

function tokenIcon(symbol) {
  const meta = TOKEN_META[symbol];
  return meta ? `<img class="token-icon" src="${meta.icon}" alt="${symbol}">` : "";
}

// Presentation: mirror pair + direction into the two swap panels.
function swapSymbols() {
  const pool = currentPool();
  const base = pool?.base || "ZEL";
  const quote = pool?.quote || "ZUSD";
  return $("swap-direction").value === "a-to-b"
    ? { inSymbol: base, outSymbol: quote }
    : { inSymbol: quote, outSymbol: base };
}
function updateSwapSides() {
  const { inSymbol, outSymbol } = swapSymbols();
  setText("swap-in-symbol", inSymbol);
  setText("swap-out-symbol", outSymbol);
  $("swap-in-icon").src = TOKEN_META[inSymbol]?.icon || "icons/zel.svg";
  $("swap-out-icon").src = TOKEN_META[outSymbol]?.icon || "icons/zusd.svg";
  setText("swap-in-balance",
    swapBalances[inSymbol] ? `${swapBalances[inSymbol]} ${inSymbol}` : "—");
  setText("swap-out-balance",
    swapBalances[outSymbol] ? `${swapBalances[outSymbol]} ${outSymbol}` : "—");
}

function updatePairLabels() {
  const pool = currentPool();
  if (!pool) return;
  const direction = $("swap-direction");
  const previous = direction.value;
  direction.innerHTML =
    `<option value="a-to-b">${pool.base} → ${pool.quote}</option>` +
    `<option value="b-to-a">${pool.quote} → ${pool.base}</option>`;
  direction.value = previous === "b-to-a" ? "b-to-a" : "a-to-b";
  $("liq-a-label").innerHTML = `${tokenIcon(pool.base)}${pool.base} to add`;
  $("liq-b-label").innerHTML = `${tokenIcon(pool.quote)}${pool.quote} to add`;
  $("liq-hint").textContent =
    `Add ${pool.base} and ${pool.quote} to the ${pool.id} pool to receive LP tokens, ` +
    "or withdraw your share. The 0.3% swap fee stays in the pool.";
  updateSwapSides();
}

function resetQuoteUI(receiveText) {
  setText("swap-receive-amount", receiveText);
  setText("quote-rate", "—");
  setText("quote-impact", "—");
  setText("quote-min-out", "—");
  const fill = $("quote-impact-fill");
  if (fill) {
    fill.style.width = "0%";
    fill.className = "impact-fill";
  }
}

function updateSwapEstimate() {
  const el = $("swap-estimate");
  updateSwapSides();
  if (!poolState || !swapConfig) {
    el.textContent = "Pool not loaded yet.";
    resetQuoteUI("0.0");
    return;
  }
  const { pool } = poolState;
  const aIn = $("swap-direction").value === "a-to-b";
  const inSymbol = aIn ? pool.base : pool.quote;
  const outSymbol = aIn ? pool.quote : pool.base;
  const inMeta = swapConfig.tokens[inSymbol];
  const outMeta = swapConfig.tokens[outSymbol];
  let amountIn;
  try {
    amountIn = parseUnits($("swap-amount").value || "0", inMeta.decimals, "Amount");
  } catch {
    el.textContent = "Enter a valid amount to see the estimate.";
    resetQuoteUI("0.0");
    return;
  }
  const reserveIn = aIn ? poolState.reserveA : poolState.reserveB;
  const reserveOut = aIn ? poolState.reserveB : poolState.reserveA;
  if (amountIn <= 0n) {
    el.textContent = "The estimated amount received will appear here.";
    resetQuoteUI("0.0");
    if (reserveIn > 0n && reserveOut > 0n) {
      const spot0 =
        (Number(reserveOut) / 10 ** outMeta.decimals) /
        (Number(reserveIn) / 10 ** inMeta.decimals);
      setText("quote-rate", `1 ${inSymbol} ≈ ${spot0.toPrecision(6)} ${outSymbol}`);
    }
    return;
  }
  const out = quoteOut(amountIn, reserveIn, reserveOut);
  const spot =
    (Number(reserveOut) / 10 ** outMeta.decimals) /
    (Number(reserveIn) / 10 ** inMeta.decimals);
  const effective =
    (Number(out) / 10 ** outMeta.decimals) /
    (Number(amountIn) / 10 ** inMeta.decimals);
  const impact = spot > 0 ? Math.max(0, (1 - effective / spot) * 100) : 0;
  el.innerHTML =
    `Estimated received: ${tokenIcon(outSymbol)}${fmtUnits(out, outMeta.decimals)} ${outSymbol} · ` +
    `price 1 ${inSymbol} ≈ ${spot.toPrecision(6)} ${outSymbol} · ` +
    `price impact ${impact.toFixed(2)}% · pool fee 0.3%`;
  setText("swap-receive-amount", fmtUnits(out, outMeta.decimals));
  setText("quote-rate", `1 ${inSymbol} ≈ ${spot.toPrecision(6)} ${outSymbol}`);
  setText("quote-impact", `${impact.toFixed(2)}%`);
  const fill = $("quote-impact-fill");
  fill.style.width = `${Math.min(100, (impact / 15) * 100).toFixed(1)}%`;
  fill.className = "impact-fill" + (impact >= 5 ? " high" : impact >= 1 ? " mid" : "");
  try {
    const minOut = (out * (10000n - slippageBps())) / 10000n;
    setText("quote-min-out", `${fmtUnits(minOut, outMeta.decimals)} ${outSymbol}`);
  } catch {
    setText("quote-min-out", "—");
  }
}

function tokenBalanceRequest(config, symbol, address) {
  const meta = config.tokens[symbol];
  if (!meta?.address || !sdk.isValidAddress(meta.address)) {
    return Promise.reject(new Error(`${symbol} token is not configured on this network.`));
  }
  return client.tokenBalance(meta.address, address);
}
function applyTokenBalance(symbol, result) {
  const meta = swapConfig?.tokens[symbol] || TOKEN_META[symbol];
  const raw = result?.return_json?.balance ?? result?.balance ?? "0";
  const base = BigInt(raw);
  const text = fmtUnits(base, meta.decimals);
  swapBalances[symbol] = text;
  swapBalancesBase[symbol] = base;
  setText(`dash-bal-${symbol.toLowerCase()}`, text);
  setText(`swap-bal-${symbol.toLowerCase()}`, text);
  updateSwapSides();
}
function clearTokenBalance(symbol) {
  delete swapBalances[symbol];
  delete swapBalancesBase[symbol];
  setText(`dash-bal-${symbol.toLowerCase()}`, "—");
  setText(`swap-bal-${symbol.toLowerCase()}`, "—");
  updateSwapSides();
}
// Dashboard token balances load on start / refresh / account switch,
// independently of the Swap tab. One failing token never blanks the rest.
async function loadTokenBalances() {
  if (!session || !client) return;
  const token = captureLoad("tokens");
  const address = session.wallet.address;
  const config = await loadSwapConfig();
  if (!loadCurrent("tokens", token)) return;
  const symbols = ["WZEL", "WBTC", "ZUSD"];
  const results = await Promise.allSettled(
    symbols.map((symbol) => tokenBalanceRequest(config, symbol, address)),
  );
  if (!loadCurrent("tokens", token)) return;
  results.forEach((result, i) => {
    if (result.status === "fulfilled") applyTokenBalance(symbols[i], result.value);
    else clearTokenBalance(symbols[i]);
  });
  if (results.every((result) => result.status === "rejected")) {
    noteRpcFailure();
  }
}

function renderPoolInfo() {
  if (!poolState || !swapConfig) return;
  const { pool } = poolState;
  const baseMeta = swapConfig.tokens[pool.base];
  const quoteMeta = swapConfig.tokens[pool.quote];
  $("swap-pool-info").innerHTML =
    `${tokenIcon(pool.base)}${tokenIcon(pool.quote)}Pool ${pool.id} ${shortAddr(pool.amm)} · reserves ` +
    `${fmtUnits(poolState.reserveA, baseMeta.decimals)} ${pool.base} / ` +
    `${fmtUnits(poolState.reserveB, quoteMeta.decimals)} ${pool.quote} · swap fee 0.3%`;
}
// Re-read reserves right before signing so the quote/min-out are fresh.
async function refreshPoolState(retried = false) {
  const pool = currentPool();
  if (!pool || !sdk.isValidAddress(pool.amm)) throw new Error("Pool not loaded yet.");
  let poolInfo;
  try {
    poolInfo = await client.poolInfo(pool.amm);
  } catch (err) {
    // A candidate can pass GET health checks yet fail POST view calls
    // through a tunnel. Rediscover, fail over, and retry once.
    if (retried) throw err;
    await resolveRpcEndpoint("swap-pool-failure");
    return refreshPoolState(true);
  }
  const info = poolInfo.return_json;
  if (!info) throw new Error("Pool did not respond. Please refresh and try again.");
  poolState = {
    pool,
    reserveA: BigInt(info.reserve_a ?? info.reserve_zel),
    reserveB: BigInt(info.reserve_b ?? info.reserve_token),
    totalLp: BigInt(info.total_lp),
  };
  renderPoolInfo();
  updateSwapEstimate();
  return poolState;
}

async function loadSwap(force = false, retried = false) {
  if (!session || !client) return;
  const token = captureLoad("swap");
  const address = session.wallet.address;
  const config = await loadSwapConfig(force);
  if (!loadCurrent("swap", token)) return;
  const zelPool = config.pools.find((pool) => pool.id === "ZEL/ZUSD");
  if (document.activeElement !== $("set-amm")) $("set-amm").value = zelPool?.amm || "";
  if (document.activeElement !== $("set-token")) {
    $("set-token").value = config.tokens.ZUSD.address || "";
  }
  const pairSelect = $("swap-pair");
  const selected = pairSelect.value;
  pairSelect.innerHTML = config.pools
    .map((pool) => `<option value="${pool.id}">${pool.base} / ${pool.quote}</option>`)
    .join("");
  if (config.pools.some((pool) => pool.id === selected)) pairSelect.value = selected;
  const pool = currentPool();
  if (!pool || !sdk.isValidAddress(pool.amm)) {
    poolState = null;
    setText("swap-pool-info",
      "Swap pools are not configured on this network. Enter the pool and token contract addresses in Settings.");
    resetQuoteUI("0.0");
    loadTokenBalances();
    return;
  }
  updatePairLabels();
  const [poolResult, zelResult, wzelResult, wbtcResult, zusdResult, lpResult] =
    await Promise.allSettled([
      client.poolInfo(pool.amm),
      client.balance(address),
      tokenBalanceRequest(config, "WZEL", address),
      tokenBalanceRequest(config, "WBTC", address),
      tokenBalanceRequest(config, "ZUSD", address),
      client.viewContract(pool.amm, "lp_balance", { address }),
    ]);
  if (!loadCurrent("swap", token)) return;
  const errors = [];
  if (poolResult.status === "fulfilled" && poolResult.value.return_json) {
    const info = poolResult.value.return_json;
    poolState = {
      pool,
      reserveA: BigInt(info.reserve_a ?? info.reserve_zel),
      reserveB: BigInt(info.reserve_b ?? info.reserve_token),
      totalLp: BigInt(info.total_lp),
    };
    renderPoolInfo();
  } else if (!retried && poolResult.status === "rejected") {
    await resolveRpcEndpoint("swap-pool-failure");
    return loadSwap(force, true);
  } else {
    poolState = null;
    setText("swap-pool-info", "Pool could not be loaded. Balances below may still be current.");
    errors.push(poolResult.status === "rejected"
      ? errorMessage(poolResult.reason) : "Pool did not respond.");
  }
  if (zelResult.status === "fulfilled") applyZelBalance(zelResult.value);
  else errors.push(errorMessage(zelResult.reason));
  for (const [symbol, result] of [
    ["WZEL", wzelResult], ["WBTC", wbtcResult], ["ZUSD", zusdResult],
  ]) {
    if (result.status === "fulfilled") applyTokenBalance(symbol, result.value);
    else { clearTokenBalance(symbol); errors.push(errorMessage(result.reason)); }
  }
  if (lpResult.status === "fulfilled") {
    setText("swap-bal-lp", fmtBase(lpResult.value.return_json?.lp_balance ?? "0"));
  } else {
    setText("swap-bal-lp", "—");
    errors.push(errorMessage(lpResult.reason));
  }
  updateSwapSides();
  setText("swap-error", errors.length ? `Some swap data failed to load: ${errors[0]}` : "");
  updateSwapEstimate();
}

async function swapDeadline() {
  const health = await client.health();
  return (health.latest_height ?? 0) + 100;
}

$("btn-swap-refresh").addEventListener("click", () => loadSwap(true));
$("swap-pair").addEventListener("change", () => {
  poolState = null;
  resetQuoteUI("0.0");
  updatePairLabels();
  loadSwap();
});
$("btn-swap-flip").addEventListener("click", () => {
  const direction = $("swap-direction");
  direction.value = direction.value === "a-to-b" ? "b-to-a" : "a-to-b";
  $("btn-swap-flip").classList.toggle("flipped", direction.value === "b-to-a");
  updateSwapEstimate();
});
$("btn-swap-max").addEventListener("click", () => {
  const { inSymbol } = swapSymbols();
  const base = swapBalancesBase[inSymbol];
  if (base === undefined) {
    setText("swap-error", `${inSymbol} balance is not loaded yet. Refresh and try again.`);
    return;
  }
  let usable = base;
  if (inSymbol === "ZEL") {
    // Keep enough ZEL aside for the network fee.
    let feeReserve = 1_000_000n;
    try { feeReserve = BigInt(sdk.parseZelAmount(defaultFee())); } catch { /* keep default */ }
    usable = base - feeReserve;
    if (usable <= 0n) {
      setText("swap-error", "Balance is too low to swap after reserving the network fee.");
      return;
    }
  }
  const meta = swapConfig?.tokens[inSymbol] || TOKEN_META[inSymbol];
  $("swap-amount").value = fmtUnits(usable, meta.decimals).replace(/,/g, "");
  setText("swap-error", "");
  updateSwapEstimate();
});
for (const btn of document.querySelectorAll("[data-slippage]")) {
  btn.addEventListener("click", () => {
    $("swap-slippage").value = btn.dataset.slippage;
    for (const other of document.querySelectorAll("[data-slippage]")) {
      other.classList.toggle("active", other === btn);
    }
    updateSwapEstimate();
  });
}
$("swap-slippage").addEventListener("input", () => {
  for (const btn of document.querySelectorAll("[data-slippage]")) {
    btn.classList.toggle("active", btn.dataset.slippage === $("swap-slippage").value.trim());
  }
  updateSwapEstimate();
});
$("swap-direction").addEventListener("change", updateSwapEstimate);
$("swap-amount").addEventListener("input", updateSwapEstimate);
// A submit must never spin forever: bound the wait and say clearly
// that the outcome is unknown (check History) instead of locking
// the form. The underlying tx may still land.
function withSubmitTimeout(promise, ms, label) {
  return Promise.race([
    promise,
    new Promise((_, reject) => setTimeout(() => reject(new Error(
      `${label} did not confirm within ${Math.round(ms / 1000)}s. ` +
      "It may still land — check History before retrying.",
    )), ms)),
  ]);
}
$("btn-swap").addEventListener("click", async () => {
  const swapControls = ["btn-swap", "btn-swap-flip", "btn-swap-max",
    "swap-pair", "swap-amount", "swap-slippage"];
  setBusy(swapControls, true);
  setText("swap-result", "");
  setText("swap-error", "");
  try {
    await assertCanSign();
    if (!poolState) await loadSwap();
    if (!poolState) throw new Error("Pool not loaded yet.");
    // Validate inputs, then re-quote against fresh reserves before signing.
    const amountText = $("swap-amount").value.trim();
    const bps = slippageBps();
    await refreshPoolState();
    const { pool } = poolState;
    const aIn = $("swap-direction").value === "a-to-b";
    const inSymbol = aIn ? pool.base : pool.quote;
    const inMeta = swapConfig.tokens[inSymbol];
    const amountIn = parsePositiveUnits(amountText, inMeta.decimals, "Amount");
    // Pre-check the input balance locally: submitting with
    // insufficient balance used to spin >60s with no error.
    if (swapBalancesBase[inSymbol] === undefined) {
      await loadTokenBalances();
    }
    const inBalance = swapBalancesBase[inSymbol];
    if (inBalance === undefined) {
      throw new Error(
        `Your ${inSymbol} balance has not loaded yet. ` +
        "Wait for it to load, then try again.");
    }
    const feeReserve = inMeta.native ? 1_000_000n : 0n; // 0.001 ZEL fee
    if (amountIn + feeReserve > inBalance) {
      throw new Error(
        `Insufficient ${inSymbol}: you have ` +
        `${fmtUnits(inBalance, inMeta.decimals)} ${inSymbol}` +
        (inMeta.native ? " (0.001 ZEL is needed for the fee)" : "") +
        `, but tried to swap ${amountText} ${inSymbol}.`);
    }
    const reserveIn = aIn ? poolState.reserveA : poolState.reserveB;
    const reserveOut = aIn ? poolState.reserveB : poolState.reserveA;
    const estimated = quoteOut(amountIn, reserveIn, reserveOut);
    if (estimated <= 0n) throw new Error("Amount is too small for this pool.");
    const minOut = (estimated * (10000n - bps)) / 10000n;
    if (minOut <= 0n) throw new Error("Amount is too small for this pool after slippage.");
    await assertCanSign();
    const deadlineHeight = await swapDeadline();
    let result;
    if (inMeta.native) {
      result = await withSubmitTimeout(client.swapPool(
        session.wallet, pool.amm, aIn, amountIn, minOut,
        { deadlineHeight, attachedZelStr: amountText },
      ), 50_000, "Swap");
    } else {
      if (!sdk.isValidAddress(inMeta.address || "")) {
        throw new Error(`${inSymbol} token is not configured on this network.`);
      }
      setText("swap-result", `Approving the pool to pull exactly ${inSymbol}…`);
      // Exact-amount approve; any residual allowance is reset to 0
      // afterwards, including when the swap itself fails.
      result = await withSubmitTimeout(client.swapPoolWithAllowance(
        session.wallet, pool.amm, aIn, amountIn, minOut,
        { deadlineHeight, tokenInAddress: inMeta.address },
      ), 50_000, "Swap");
    }
    ensureOutcomeSuccess(result, "Swap");
    $("swap-result").innerHTML = txSuccessHtml("Swap", result);
    refreshDashboard();
    loadHistory();
    await loadSwap();
  } catch (err) {
    setText("swap-error", `Swap failed: ${errorMessage(err)}`);
  } finally {
    setBusy(swapControls, false);
  }
});

async function wrapAction(wrap) {
  const btn = $(wrap ? "btn-wrap" : "btn-unwrap");
  btn.disabled = true;
  setText("wrap-result", "");
  setText("wrap-error", "");
  try {
    await assertCanSign();
    await loadSwapConfig();
    const wzelAddress = swapConfig.tokens.WZEL.address;
    if (!sdk.isValidAddress(wzelAddress || "")) {
      throw new Error("WZEL is not configured on this network.");
    }
    const amountText = $("wrap-amount").value.trim();
    const amount = parsePositiveUnits(amountText, 9, "Amount");
    await assertCanSign();
    const result = ensureOutcomeSuccess(
      wrap
        ? await client.wrapZel(session.wallet, wzelAddress, amountText)
        : await client.unwrapZel(session.wallet, wzelAddress, amount),
      wrap ? "Wrap" : "Unwrap",
    );
    $("wrap-result").innerHTML = txSuccessHtml(wrap ? "Wrap" : "Unwrap", result);
    refreshDashboard();
    loadHistory();
    await loadSwap();
  } catch (err) {
    setText("wrap-error", `${wrap ? "Wrap" : "Unwrap"} failed: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
}
$("btn-wrap").addEventListener("click", () => wrapAction(true));
$("btn-unwrap").addEventListener("click", () => wrapAction(false));

$("btn-add-liquidity").addEventListener("click", async () => {
  const btn = $("btn-add-liquidity");
  btn.disabled = true;
  setText("liq-result", "");
  setText("liq-error", "");
  try {
    await assertCanSign();
    if (!poolState) await loadSwap();
    if (!poolState) throw new Error("Pool not loaded yet.");
    const bps = slippageBps();
    await refreshPoolState();
    const { pool } = poolState;
    const baseMeta = swapConfig.tokens[pool.base];
    const quoteMeta = swapConfig.tokens[pool.quote];
    const aText = $("liq-a").value.trim();
    const aIn = parsePositiveUnits(aText, baseMeta.decimals, `${pool.base} to add`);
    const bIn = parsePositiveUnits($("liq-b").value, quoteMeta.decimals, `${pool.quote} to add`);
    let estimatedLp = 0n;
    if (poolState.totalLp > 0n && poolState.reserveA > 0n && poolState.reserveB > 0n) {
      const byA = (aIn * poolState.totalLp) / poolState.reserveA;
      const byB = (bIn * poolState.totalLp) / poolState.reserveB;
      estimatedLp = byA < byB ? byA : byB;
      if (estimatedLp <= 0n) throw new Error("Amounts are too small for this pool.");
    }
    const minLp = (estimatedLp * (10000n - bps)) / 10000n;
    await assertCanSign();
    setText("liq-result", "Approving the pool to pull exactly the tokens added…");
    if (!sdk.isValidAddress(quoteMeta.address || "")) {
      throw new Error(`${pool.quote} token is not configured on this network.`);
    }
    // Exact-amount approvals; residual allowance is reset to 0 afterwards,
    // including when adding liquidity fails.
    const result = ensureOutcomeSuccess(
      baseMeta.native
        ? await client.addLiquidityWithAllowance(
            session.wallet, pool.amm, quoteMeta.address, aText, bIn, minLp,
            { deadlineHeight: await swapDeadline() },
          )
        : await (async () => {
            if (!sdk.isValidAddress(baseMeta.address || "")) {
              throw new Error(`${pool.base} token is not configured on this network.`);
            }
            return client.addLiquidityTokensWithAllowance(
              session.wallet, pool.amm, baseMeta.address, quoteMeta.address,
              aIn, bIn, minLp,
              { deadlineHeight: await swapDeadline() },
            );
          })(),
      "Add liquidity",
    );
    $("liq-result").innerHTML = txSuccessHtml("Liquidity added", result);
    refreshDashboard();
    loadHistory();
    await loadSwap();
  } catch (err) {
    setText("liq-error", `Failed to add liquidity: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});
$("btn-remove-liquidity").addEventListener("click", async () => {
  const btn = $("btn-remove-liquidity");
  btn.disabled = true;
  setText("liq-result", "");
  setText("liq-error", "");
  try {
    await assertCanSign();
    if (!poolState) await loadSwap();
    if (!poolState) throw new Error("Pool not loaded yet.");
    const bps = slippageBps();
    await refreshPoolState();
    if (poolState.totalLp <= 0n) throw new Error("Pool has no liquidity yet.");
    const { pool } = poolState;
    const lpAmount = parsePositiveUnits($("liq-remove").value, 9, "LP to withdraw");
    const estA = (lpAmount * poolState.reserveA) / poolState.totalLp;
    const estB = (lpAmount * poolState.reserveB) / poolState.totalLp;
    if (estA <= 0n && estB <= 0n) throw new Error("LP amount is too small for this pool.");
    const keep = 10000n - bps;
    await assertCanSign();
    const result = ensureOutcomeSuccess(
      await client.removeLiquidity(
        session.wallet, pool.amm, lpAmount,
        (estA * keep) / 10000n, (estB * keep) / 10000n,
        { deadlineHeight: await swapDeadline() },
      ),
      "Remove liquidity",
    );
    $("liq-result").innerHTML = txSuccessHtml("Liquidity withdrawn", result);
    refreshDashboard();
    loadHistory();
    await loadSwap();
  } catch (err) {
    setText("liq-error", `Failed to remove liquidity: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});

// --- History (paginated; skeleton always cleared on error) ---
const KIND_LABELS = {
  transfer: "Transfer",
  delegate: "Delegate",
  undelegate: "Undelegate",
  claim_reward: "Claim reward",
  unjail: "Unjail",
  deploy_contract: "Deploy contract",
  call_contract: "Call contract",
};
function historyRowHtml(record, me) {
  const tx = record.tx || {};
  const kind = KIND_LABELS[tx.kind] || tx.kind || "transfer";
  const direction = tx.from === me && tx.to === me ? "self"
    : tx.from === me ? "out" : "in";
  const failed = record.outcome && record.outcome.status === "failed";
  return `<tr>
    <td class="num">${escapeHtml(record.height ?? "?")}</td>
    <td><span class="type-tag">${escapeHtml(kind)}</span>${failed ? ' <span class="badge jailed">failed</span>' : ""}</td>
    <td><span class="badge dir-${direction}">${direction}</span></td>
    <td class="num">${escapeHtml(fmtBase(tx.amount))} ZEL</td>
    <td class="num">${escapeHtml(fmtBase(record.outcome?.fee_charged ?? tx.fee))} ZEL</td>
    <td><a href="${escapeHtml(explorerTxLink(record.tx_id))}" target="_blank" rel="noopener"
      class="mono" title="${escapeHtml(record.tx_id)}">${escapeHtml(shortAddr(record.tx_id))}</a></td>
  </tr>`;
}
function updateHistoryFoot() {
  const { loaded, total } = historyState;
  setText("history-count",
    total === null ? "" : `Showing ${loaded} of ${total} transactions`);
  const more = $("btn-history-more");
  const hasMore = total !== null && loaded < total;
  more.classList.toggle("hidden", !hasMore);
  if (hasMore) more.textContent = `Load more (${loaded} of ${total})`;
}
async function loadHistory({ append = false } = {}) {
  if (!session || !client) return;
  const token = captureLoad("history");
  const me = session.wallet.address;
  const offset = append ? historyState.loaded : 0;
  if (!append) {
    $("history-body").innerHTML =
      '<tr><td colspan="6"><span class="skeleton w80"></span><span class="skeleton w60"></span><span class="skeleton w40"></span></td></tr>';
  }
  const moreBtn = $("btn-history-more");
  moreBtn.disabled = true;
  try {
    const data = await client.addressTxs(me, { limit: HISTORY_PAGE_SIZE, offset });
    if (!loadCurrent("history", token)) return;
    const txs = data.transactions || [];
    const rows = txs.map((record) => historyRowHtml(record, me)).join("");
    if (append) {
      $("history-body").insertAdjacentHTML("beforeend", rows);
      historyState.loaded += txs.length;
    } else {
      $("history-body").innerHTML = txs.length ? rows
        : '<tr><td colspan="6"><div class="empty-state"><p class="empty-title">No transactions yet</p><p>Claim Testnet ZEL from the faucet in the Receive tab and your activity will appear here.</p></div></td></tr>';
      historyState.loaded = txs.length;
    }
    historyState.total = typeof data.total === "number"
      ? data.total : historyState.loaded;
    setText("history-error", "");
  } catch (err) {
    if (!loadCurrent("history", token)) return;
    if (!append) {
      $("history-body").innerHTML =
        '<tr><td colspan="6"><div class="empty-state"><p class="empty-title">History unavailable</p><p>Your transactions could not be loaded right now.</p></div></td></tr>';
      historyState = { loaded: 0, total: null };
    }
    noteRpcFailure();
    setText("history-error", `Failed to load history: ${errorMessage(err)}`);
  } finally {
    if (loadCurrent("history", token)) {
      moreBtn.disabled = false;
      updateHistoryFoot();
    }
  }
}
$("btn-history-refresh").addEventListener("click", () => {
  requestEndpointRediscovery(true);
  void resolveRpcEndpoint("history-refresh");
  loadHistory();
});
$("btn-history-more").addEventListener("click", () => loadHistory({ append: true }));

// --- Settings ---
$("btn-save-settings").addEventListener("click", async () => {
  const rpc = validateEndpoint($("set-rpc").value);
  const explorer = validateEndpoint($("set-explorer").value, { allowRelative: true });
  const faucet = validateEndpoint($("set-faucet").value);
  const amm = $("set-amm").value.trim();
  const token = $("set-token").value.trim();
  const fail = (message, fieldId) => {
    setText("settings-feedback", "");
    showFormError("settings-error", message);
    $(fieldId)?.focus({ preventScroll: true });
  };
  if (!rpc) {
    fail("RPC URL must be an HTTPS URL (HTTP is allowed only for localhost).", "set-rpc");
    return;
  }
  if (!explorer) {
    fail("Explorer URL must be an HTTPS URL or a relative path such as ../explorer/.", "set-explorer");
    return;
  }
  if (!faucet) {
    fail("Faucet URL must be an HTTPS URL (HTTP is allowed only for localhost).", "set-faucet");
    return;
  }
  if (amm && !sdk.isValidAddress(amm)) {
    fail("Swap pool contract address is invalid.", "set-amm");
    return;
  }
  if (token && !sdk.isValidAddress(token)) {
    fail("ZUSD token contract address is invalid.", "set-token");
    return;
  }
  // Saving the currently discovered endpoint must not pin it as a
  // Settings override: tunnel URLs change, and a pinned copy is
  // exactly how stale endpoints used to lock the wallet. Only a URL
  // the user actually changed (or previously saved) is persisted;
  // even then it is health-validated on every selection round and
  // falls back to discovery when it stops answering.
  const previousRpc = validateEndpoint(storedValue("zeles.rpcUrl"));
  const previousFaucet = validateEndpoint(storedValue("zeles.faucetUrl"));
  const rpcIsDiscoveryDefault =
    rpc === validateEndpoint(DEPLOY_CONFIG.rpcUrl) && rpc !== previousRpc;
  const faucetIsDiscoveryDefault =
    faucet === validateEndpoint(DEPLOY_CONFIG.faucetUrl) &&
    faucet !== previousFaucet;
  if (rpcIsDiscoveryDefault) localStorage.removeItem("zeles.rpcUrl");
  else localStorage.setItem("zeles.rpcUrl", rpc);
  localStorage.setItem("zeles.explorerUrl", explorer);
  if (faucetIsDiscoveryDefault) localStorage.removeItem("zeles.faucetUrl");
  else localStorage.setItem("zeles.faucetUrl", faucet);
  localStorage.setItem("zeles.ammAddress", amm);
  localStorage.setItem("zeles.tokenAddress", token);
  $("set-rpc").value = rpc;
  $("set-explorer").value = explorer;
  $("set-faucet").value = faucet;
  // The nav Faucet link stays on the static faucet page; the saved faucet
  // URL is only the claim API base.
  swapConfig = null;
  poolState = null;
  cancelConfirmations();
  invalidateLoads();
  setText("settings-error", "");
  setText("settings-feedback", "Settings saved. Checking RPC endpoint…");
  const picked = await resolveRpcEndpoint("settings-save");
  // Endpoint switch already reloaded network data; when the endpoint
  // stayed the same, reload here so AMM/token changes take effect.
  if (session && client && !picked?.urlChanged) reloadNetworkData();
  if (session && client && !$("tab-swap").classList.contains("hidden")) {
    loadSwap(true);
  }
  const overridden = ["rpc", "explorer", "faucet"].some((param) => query.get(param));
  let message;
  if (picked?.healthy && picked.source === "settings") {
    message = "Settings saved. RPC connected via your saved endpoint.";
  } else if (picked?.healthy && rpcIsDiscoveryDefault) {
    message = "Settings saved. Using the auto-discovered RPC endpoint, " +
      "which updates automatically if the tunnel changes.";
  } else if (picked?.healthy) {
    message = "Settings saved. The saved RPC endpoint did not answer, " +
      "so the wallet is using the discovered endpoint instead. " +
      "Signing stays enabled on the healthy endpoint.";
  } else {
    message = "Settings saved, but no RPC endpoint answered. Signing " +
      "is disabled until the wallet reconnects; reconnecting " +
      "automatically.";
  }
  setText("settings-feedback", message + (overridden
    ? " Note: URL parameters currently override the saved endpoints."
    : ""));
});
{
  const select = $("set-autolock");
  if (select) {
    select.value = String(autoLockMinutes());
    select.addEventListener("change", () => {
      try { localStorage.setItem("zeles.autoLockMinutes", select.value); } catch { /* private mode */ }
      setText("autolock-feedback",
        `Auto-lock set to ${select.value} minute(s) of inactivity.`);
      if (session && !document.hidden) startAutoLock();
    });
  }
}
$("btn-switch-account").addEventListener("click", async () => {
  const btn = $("btn-switch-account");
  btn.disabled = true;
  try {
    if (!session) throw new Error("Unlock the wallet first.");
    const accountIndex = parseAccountIndex($("set-account").value);
    // Atomic switch: derive and persist first, commit to the session last.
    const newWallet = sdk.walletFromMnemonic(session.phrase, {
      passphrase: session.passphrase,
      accountIndex,
    });
    if (session.key) {
      await walletStore.savePayload(
        session.walletId, session.key, session.saltB64, {
          phrase: session.phrase,
          passphrase: session.passphrase,
          accountIndex,
        }, session.keyIterations);
    }
    try {
      walletStore.updateMeta(session.walletId, {
        address: newWallet.address, accountIndex,
      });
    } catch { /* picker metadata refresh is best-effort */ }
    if (session.wallet && typeof session.wallet.seedHex === "string") {
      session.wallet.seedHex = "0".repeat(session.wallet.seedHex.length);
    }
    session = { ...session, accountIndex, wallet: newWallet };
    void persistSession();
    updateConnectState();
    clearSensitiveState();
    renderSessionIdentity();
    renderWalletPickers();
    // Re-render the picker so the "· active" label (and the disabled
    // state) moves to the account just switched to; without this the
    // previously active account stayed labelled active.
    renderAccountPicker();
    void renderCustomTokens();
    $("set-account").value = accountIndex;
    setText("account-error", "");
    refreshDashboard();
    loadTokenBalances();
    loadValidators();
    loadMyStaking();
    loadHistory();
  } catch (err) {
    setText("account-error", errorMessage(err));
  } finally {
    btn.disabled = false;
  }
});
$("btn-add-token-toggle")?.addEventListener("click", () => {
  $("add-token-form")?.classList.toggle("hidden");
});
$("btn-add-token")?.addEventListener("click", () => {
  const address = $("custom-token-address").value.trim();
  const symbol = $("custom-token-symbol").value.trim().toUpperCase();
  const decimals = Number($("custom-token-decimals").value);
  if (!sdk?.isValidAddress(address)) {
    setText("add-token-error", "Enter a valid zel… token contract address.");
    return;
  }
  if (!symbol || !Number.isInteger(decimals) || decimals < 0 || decimals > 18) {
    setText("add-token-error", "Enter a symbol and decimals between 0 and 18.");
    return;
  }
  const list = customTokens().filter((t) => t.address !== address);
  list.push({ address, symbol, decimals });
  try { localStorage.setItem("zeles.customTokens", JSON.stringify(list)); } catch { /* ignore */ }
  setText("add-token-error", "");
  $("add-token-form")?.classList.add("hidden");
  void renderCustomTokens();
});
$("btn-export").addEventListener("click", async () => {
  const btn = $("btn-export");
  btn.disabled = true;
  try {
    // Reveal only the unlocked wallet, and only with its password.
    const { data } = await decryptActiveWithPassword($("export-password").value);
    $("export-password").value = "";
    if (!session || data.phrase !== session.phrase) {
      throw new Error("Incorrect password.");
    }
    exportedPhrase = data.phrase;
    renderSeedGrid($("export-grid"), data.phrase);
    setText("export-passphrase-note", data.passphrase
      ? "This wallet also uses a BIP39 passphrase. The passphrase is not shown here; you must remember it yourself."
      : "This wallet does not use a BIP39 passphrase.");
    $("export-output").classList.remove("hidden");
    setText("export-error", "");
    clearTimeout(exportHideTimer);
    exportHideTimer = setTimeout(hideExport, EXPORT_HIDE_MS);
  } catch (err) {
    hideExport();
    setText("export-error", errorMessage(err));
  } finally {
    btn.disabled = false;
  }
});
$("btn-export-hide").addEventListener("click", hideExport);
$("btn-copy-export-seed")?.addEventListener("click", () => {
  if (exportedPhrase) {
    copyText(exportedPhrase.trim().replace(/\s+/g, " "), "copy-export-feedback");
  }
});

// --- Boot: load SDK + WASM (with retries and a bytes fallback) ---
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function loadWalletCore() {
  let lastError = null;
  for (let attempt = 0; attempt < 3; attempt += 1) {
    try {
      // Cache-bust on retries so a stale module response cannot repeat.
      const suffix = attempt === 0 ? "" : `?retry=${attempt}`;
      sdk = await import(`../sdk/index.js${suffix}`);
      await sdk.initWasm();
      return;
    } catch (err) {
      lastError = err;
      await sleep(400 * (attempt + 1));
    }
  }
  // Fallback: fetch the WASM bytes ourselves and hand them to the SDK,
  // bypassing streaming instantiation entirely.
  try {
    if (!sdk) sdk = await import("../sdk/index.js?retry=bytes");
    const response = await boundFetch("../wasm/zeles_wasm_bg.wasm?v=2");
    if (!response.ok) throw new Error(`WASM download failed (${response.status})`);
    await sdk.initWasm(await response.arrayBuffer());
    return;
  } catch (err) {
    lastError = err;
  }
  throw lastError ?? new Error("Wallet core failed to load");
}

(async function boot() {
  try {
    await loadWalletCore();
  } catch (err) {
    $("screen-loading").classList.add("hidden");
    const box = $("wasm-error");
    box.innerHTML = "";
    const message = document.createElement("span");
    message.textContent = "The wallet could not be loaded. Please reload this page.";
    const detail = document.createElement("small");
    detail.className = "wasm-error-detail";
    detail.textContent = errorMessage(err);
    const reload = document.createElement("button");
    reload.type = "button";
    reload.className = "btn btn-primary wasm-error-reload";
    reload.textContent = "Reload";
    reload.addEventListener("click", () => location.reload());
    box.append(message, detail, reload);
    box.classList.remove("hidden");
    return;
  }
  if (!(await restoreSession())) showAuthScreen();
})();

// --- Status micro-interactions: pending pulse, final settle ---
// Presentation only: observes result/error text the handlers already set.
for (const el of document.querySelectorAll(".ok-msg, .error")) {
  new MutationObserver(() => {
    const text = el.textContent.trim();
    el.classList.remove("is-pending", "is-final");
    if (!text) return;
    if (/…$|approving|submitting|pending/i.test(text)) {
      el.classList.add("is-pending");
    } else {
      void el.offsetWidth;
      el.classList.add("is-final");
    }
  }).observe(el, { childList: true, characterData: true, subtree: true });
}

// --- Theme toggle (shared preference with Home/Docs) ---
document.getElementById("theme-btn")?.addEventListener("click", () => {
  const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
  document.documentElement.dataset.theme = next;
  try { localStorage.setItem("zeles.theme", next); } catch { /* private mode */ }
});
