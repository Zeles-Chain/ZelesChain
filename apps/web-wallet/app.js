// ZELES Web Wallet — no framework, no CDN.
// The seed phrase lives only in this tab's memory and is stored encrypted in
// the user's localStorage. No secret data is sent to a server:
// the RPC only receives locally signed transactions.
import { drawQrToCanvas } from "./qr.js";

const STORAGE_KEY = "zeles.wallet.v1";
const PBKDF2_ITERATIONS = 210_000;
const AUTO_LOCK_MS = 5 * 60 * 1000;
const REFRESH_MS = 5_000;

const $ = (id) => document.getElementById(id);
const query = new URLSearchParams(location.search);

let sdk = null; // ../sdk/index.js module once loaded
let client = null;
let session = null; // { phrase, passphrase, accountIndex, wallet, key, saltB64 }
let refreshTimer = null;
let lockTimer = null;
let pendingCreatePhrase = null;
let confirmPositions = [];

// --- Runtime config: query > localStorage > default ---
function configValue(param, storageKey, fallback) {
  return query.get(param) || localStorage.getItem(storageKey) || fallback;
}
await window.ZELES_ENDPOINTS_READY?.catch(() => {});
const DEPLOY_CONFIG = window.ZELES_CONFIG || {};
function rpcUrl() {
  return query.get("rpc") || DEPLOY_CONFIG.rpcUrl || configValue("rpc", "zeles.rpcUrl",
    DEPLOY_CONFIG.rpcUrl || sdk?.DRAFT_DEFAULT_RPC || "http://127.0.0.1:26657");
}
function explorerUrl() {
  return configValue("explorer", "zeles.explorerUrl", DEPLOY_CONFIG.explorerUrl || "../explorer/");
}
function faucetUrl() {
  return query.get("faucet") || DEPLOY_CONFIG.faucetUrl || configValue("faucet", "zeles.faucetUrl", DEPLOY_CONFIG.faucetUrl || "http://127.0.0.1:18081");
}
document.getElementById("nav-faucet")?.setAttribute("href", faucetUrl() + "/");
function explorerTxLink(txId) {
  let base = explorerUrl().replace(/#.*$/, "");
  if (!base.endsWith("/")) base += "/";
  return `${base}#/tx/${encodeURIComponent(txId)}`;
}
function defaultFee() {
  return sdk?.DRAFT_DEFAULT_FEE_ZEL || "0.001";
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
function setText(id, text) { $(id).textContent = text ?? ""; }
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
function errorMessage(err) {
  return err?.message ? String(err.message) : String(err);
}
async function copyText(text, feedbackId) {
  try {
    await navigator.clipboard.writeText(text);
    if (feedbackId) setText(feedbackId, "Copied.");
  } catch {
    if (feedbackId) setText(feedbackId, "Automatic copy failed. Please copy it manually.");
  }
}

// --- localStorage encryption: PBKDF2-HMAC-SHA256 210k + AES-GCM-256 ---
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
async function deriveKey(password, saltBytes) {
  const material = await crypto.subtle.importKey(
    "raw", new TextEncoder().encode(password), "PBKDF2", false, ["deriveKey"],
  );
  return crypto.subtle.deriveKey(
    { name: "PBKDF2", hash: "SHA-256", salt: saltBytes, iterations: PBKDF2_ITERATIONS },
    material,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
}
async function saveWallet(key, saltB64, plaintextObj) {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ciphertext = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv },
    key,
    new TextEncoder().encode(JSON.stringify(plaintextObj)),
  );
  localStorage.setItem(STORAGE_KEY, JSON.stringify({
    v: 1,
    kdf: "PBKDF2-HMAC-SHA256",
    iterations: PBKDF2_ITERATIONS,
    cipher: "AES-GCM-256",
    salt: saltB64,
    iv: bytesToB64(iv),
    ciphertext: bytesToB64(new Uint8Array(ciphertext)),
  }));
}
async function decryptWithPassword(password) {
  const raw = localStorage.getItem(STORAGE_KEY);
  if (!raw) throw new Error("no stored wallet");
  const blob = JSON.parse(raw);
  const key = await deriveKey(password, b64ToBytes(blob.salt));
  let plain;
  try {
    plain = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: b64ToBytes(blob.iv) },
      key,
      b64ToBytes(blob.ciphertext),
    );
  } catch {
    throw new Error("incorrect password");
  }
  return { data: JSON.parse(new TextDecoder().decode(plain)), key, saltB64: blob.salt };
}
function hasStoredWallet() {
  return Boolean(localStorage.getItem(STORAGE_KEY));
}

// --- Session ---
function startSession({ phrase, passphrase, accountIndex, key, saltB64 }) {
  const wallet = sdk.walletFromMnemonic(phrase, { passphrase, accountIndex });
  session = { phrase, passphrase, accountIndex, wallet, key, saltB64 };
  client = new sdk.ZelesClient(rpcUrl());
  setText("dash-address", wallet.address);
  setText("receive-address", wallet.address);
  setText("dash-account-index", `#${accountIndex}`);
  $("set-account").value = accountIndex;
  $("set-rpc").value = rpcUrl();
  $("set-explorer").value = explorerUrl();
  $("set-faucet").value = faucetUrl();
  for (const id of ["send-fee", "stake-fee"]) $(id).value = defaultFee();
  try {
    drawQrToCanvas($("receive-qr"), wallet.address);
  } catch (err) {
    setText("faucet-error", `Failed to create QR code: ${errorMessage(err)}`);
  }
  show("screen-dashboard");
  switchTab(location.hash === "#swap" ? "swap" : "kirim");
  startAutoLock();
  refreshDashboard();
  loadValidators();
  loadMyStaking();
  loadHistory();
  clearInterval(refreshTimer);
  refreshTimer = setInterval(() => {
    if (session && !document.hidden) refreshDashboard();
  }, REFRESH_MS);
}
function lockWallet(message) {
  session = null;
  pendingCreatePhrase = null;
  clearInterval(refreshTimer);
  clearTimeout(lockTimer);
  $("unlock-password").value = "";
  setText("unlock-error", message || "");
  show(hasStoredWallet() ? "screen-unlock" : "screen-welcome");
}
function startAutoLock() {
  clearTimeout(lockTimer);
  lockTimer = setTimeout(
    () => lockWallet("Wallet auto-locked after 5 minutes of inactivity."),
    AUTO_LOCK_MS,
  );
}
for (const event of ["pointerdown", "keydown", "touchstart"]) {
  document.addEventListener(event, () => { if (session) startAutoLock(); }, { passive: true });
}

async function refreshDashboard() {
  if (!session || !client) return;
  try {
    const [health, balance] = await Promise.all([
      client.health(),
      client.balance(session.wallet.address),
    ]);
    $("rpc-dot").classList.add("on");
    const chainId = health.chain_id ?? health.chainId ?? "?";
    const height = health.latest_height ?? health.height ?? "?";
    setText("rpc-status", `RPC connected · chain ${chainId} · height ${height}`);
    setText("dash-balance", balance.balance_zel ?? fmtBase(balance.balance_base_units));
    setText("dash-bal-zel", balance.balance_zel ?? fmtBase(balance.balance_base_units));
    setText("dash-nonce", balance.nonce ?? "—");
    setText("dash-error", "");
  } catch (err) {
    $("rpc-dot").classList.remove("on");
    setText("rpc-status", "RPC not connected");
    setText("dash-error",
      "Unable to connect to the network. Check your connection, or change the " +
      "RPC URL in Settings.");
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
// Deep link: wallet/#swap opens the Swap tab (after unlock if needed).
window.addEventListener("hashchange", () => {
  if (session && location.hash === "#swap") switchTab("swap");
});

// --- Create wallet ---
function renderSeedGrid(el, phrase) {
  el.innerHTML = phrase.split(/\s+/).map((word, i) =>
    `<div class="word"><span class="num">${i + 1}</span>${escapeHtml(word)}</div>`,
  ).join("");
}
$("btn-goto-create").addEventListener("click", () => {
  try {
    pendingCreatePhrase = sdk.generateMnemonic();
  } catch (err) {
    setText("wasm-error", `Failed to create seed phrase: ${errorMessage(err)}`);
    $("wasm-error").classList.remove("hidden");
    return;
  }
  renderSeedGrid($("seed-grid"), pendingCreatePhrase);
  $("create-noted").checked = false;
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
  setText("create-error", "");
  show("screen-create");
});
$("btn-create-cancel").addEventListener("click", () => {
  pendingCreatePhrase = null;
  show("screen-welcome");
});
$("btn-create-next").addEventListener("click", () => {
  if (!$("create-noted").checked) {
    setText("create-error", "First confirm that you have written down the seed phrase.");
    return;
  }
  const words = pendingCreatePhrase.split(/\s+/);
  for (const pos of confirmPositions) {
    const typed = $(`confirm-word-${pos}`).value.trim().toLowerCase();
    if (typed !== words[pos]) {
      setText("create-error", `Word #${pos + 1} does not match. Check your backup.`);
      return;
    }
  }
  setText("create-error", "");
  $("create-step-seed").classList.add("hidden");
  $("create-step-password").classList.remove("hidden");
});
$("btn-create-back").addEventListener("click", () => {
  $("create-step-password").classList.add("hidden");
  $("create-step-seed").classList.remove("hidden");
});
async function finishCreateOrImport(phrase, passphrase, accountIndex, password, errorId) {
  const salt = crypto.getRandomValues(new Uint8Array(16));
  const saltB64 = bytesToB64(salt);
  const key = await deriveKey(password, salt);
  await saveWallet(key, saltB64, { phrase, passphrase, accountIndex });
  startSession({ phrase, passphrase, accountIndex, key, saltB64 });
}
function checkPasswordPair(pwId, pw2Id, errorId) {
  const pw = $(pwId).value;
  if (pw.length < 8) {
    setText(errorId, "Password must be at least 8 characters.");
    return null;
  }
  if (pw !== $(pw2Id).value) {
    setText(errorId, "Passwords do not match.");
    return null;
  }
  return pw;
}
$("btn-create-finish").addEventListener("click", async () => {
  const password = checkPasswordPair("create-password", "create-password2", "create-password-error");
  if (!password) return;
  const accountIndex = Number.parseInt($("create-account").value, 10) || 0;
  try {
    await finishCreateOrImport(
      pendingCreatePhrase, $("create-passphrase").value, accountIndex,
      password, "create-password-error",
    );
    pendingCreatePhrase = null;
  } catch (err) {
    setText("create-password-error", errorMessage(err));
  }
});

// --- Import ---
$("btn-goto-import").addEventListener("click", () => show("screen-import"));
$("btn-import-cancel").addEventListener("click", () => show("screen-welcome"));
$("import-phrase").addEventListener("input", () => {
  const phrase = $("import-phrase").value.trim().replace(/\s+/g, " ");
  if (!phrase) { setText("import-phrase-status", ""); return; }
  const count = phrase.split(" ").length;
  const valid = sdk.validateMnemonic(phrase);
  setText("import-phrase-status", valid
    ? "Seed phrase is valid (24 words, checksum matches)."
    : `${count} words — seed phrase is not valid yet. ZELES uses 24 words.`);
});
$("btn-import-finish").addEventListener("click", async () => {
  const phrase = $("import-phrase").value.trim().replace(/\s+/g, " ").toLowerCase();
  if (!sdk.validateMnemonic(phrase)) {
    setText("import-error", "Invalid seed phrase. Please check the 24 words again.");
    return;
  }
  const password = checkPasswordPair("import-password", "import-password2", "import-error");
  if (!password) return;
  const accountIndex = Number.parseInt($("import-account").value, 10) || 0;
  try {
    await finishCreateOrImport(
      phrase, $("import-passphrase").value, accountIndex, password, "import-error",
    );
    $("import-phrase").value = "";
  } catch (err) {
    setText("import-error", errorMessage(err));
  }
});

// --- Unlock & remove ---
$("btn-unlock").addEventListener("click", async () => {
  try {
    const { data, key, saltB64 } = await decryptWithPassword($("unlock-password").value);
    $("unlock-password").value = "";
    startSession({
      phrase: data.phrase,
      passphrase: data.passphrase || "",
      accountIndex: data.accountIndex || 0,
      key, saltB64,
    });
  } catch (err) {
    setText("unlock-error", errorMessage(err));
  }
});
$("unlock-password").addEventListener("keydown", (e) => {
  if (e.key === "Enter") $("btn-unlock").click();
});
function deleteWallet(confirmId, errorId) {
  if ($(confirmId).value.trim() !== "DELETE") {
    setText(errorId, "Type DELETE exactly to confirm.");
    return;
  }
  localStorage.removeItem(STORAGE_KEY);
  $(confirmId).value = "";
  lockWallet("");
  show("screen-welcome");
}
$("btn-delete-wallet").addEventListener("click", () => deleteWallet("delete-confirm", "delete-error"));
$("btn-delete-wallet-2").addEventListener("click", () => deleteWallet("delete-confirm-2", "delete-error-2"));
$("btn-lock").addEventListener("click", () => lockWallet(""));
$("btn-refresh").addEventListener("click", refreshDashboard);
$("btn-copy-address").addEventListener("click", () => copyText(session.wallet.address, "copy-feedback"));
$("btn-copy-address-2").addEventListener("click", () => copyText(session.wallet.address, "copy-feedback"));

// --- Send ---
$("send-to").addEventListener("input", () => {
  const to = $("send-to").value.trim();
  if (!to) { setText("send-to-status", ""); return; }
  setText("send-to-status", sdk.isValidAddress(to)
    ? "Address is valid (checksum matches)."
    : "Address is not valid yet — it must be zel + 68 hex with a correct checksum.");
});
function parseAmountOrThrow(text, label) {
  const trimmed = String(text).trim();
  if (!trimmed) throw new Error(`${label} is required`);
  if (sdk.parseZelAmount) sdk.parseZelAmount(trimmed); // validate format/decimals
  return trimmed;
}
function totalZel(amountStr, feeStr) {
  try {
    const total = BigInt(sdk.parseZelAmount(amountStr)) + BigInt(sdk.parseZelAmount(feeStr));
    return `${sdk.formatZelAmount(total)} ZEL`;
  } catch {
    return `${amountStr} + ${feeStr} ZEL`;
  }
}
$("btn-send-review").addEventListener("click", () => {
  try {
    const to = $("send-to").value.trim();
    if (!sdk.isValidAddress(to)) throw new Error("Recipient address is invalid.");
    const amount = parseAmountOrThrow($("send-amount").value, "Amount");
    const fee = parseAmountOrThrow($("send-fee").value, "Fee");
    setText("confirm-from", session.wallet.address);
    setText("confirm-to", to);
    setText("confirm-amount", `${amount} ZEL`);
    setText("confirm-fee", `${fee} ZEL`);
    setText("confirm-total", totalZel(amount, fee));
    setText("send-error", "");
    setText("send-result", "");
    setText("send-confirm-error", "");
    $("send-form").classList.add("hidden");
    $("send-confirm").classList.remove("hidden");
  } catch (err) {
    setText("send-error", errorMessage(err));
  }
});
$("btn-send-cancel").addEventListener("click", () => {
  $("send-confirm").classList.add("hidden");
  $("send-form").classList.remove("hidden");
});
$("btn-send-confirm").addEventListener("click", async () => {
  const btn = $("btn-send-confirm");
  btn.disabled = true;
  try {
    const result = await client.transfer(
      session.wallet,
      $("send-to").value.trim(),
      $("send-amount").value.trim(),
      { feeZelStr: $("send-fee").value.trim() },
    );
    $("send-result").innerHTML =
      `Success! Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `at height ${escapeHtml(result.height ?? "?")}. ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
    setText("send-confirm-error", "");
    refreshDashboard();
    loadHistory();
  } catch (err) {
    setText("send-confirm-error", `Failed to send: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});

// --- Faucet ---
$("btn-claim-faucet").addEventListener("click", async () => {
  const btn = $("btn-claim-faucet");
  btn.disabled = true;
  setText("faucet-result", "");
  setText("faucet-error", "");
  try {
    const base = faucetUrl().replace(/\/$/, "");
    const res = await fetch(`${base}/api/claim`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ address: session.wallet.address }),
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      const retry = data.retry_after_secs
        ? ` Try again in ${Math.ceil(data.retry_after_secs / 60)} minutes.`
        : "";
      throw new Error(`${data.error || "Claim was not successful."}${retry}`);
    }
    $("faucet-result").innerHTML =
      `Success. ${escapeHtml(data.amount_zel ?? "?")} ZEL received. Tx ` +
      `<span class="mono">${escapeHtml(data.tx_id)}</span> ` +
      `<a href="${escapeHtml(explorerTxLink(data.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
    refreshDashboard();
    loadHistory();
  } catch (err) {
    setText("faucet-error",
      "The faucet service is currently unavailable. Please try again shortly.");
  } finally {
    btn.disabled = false;
  }
});

// --- Staking ---
async function loadValidators() {
  if (!session || !client) return;
  try {
    const data = await client.validators();
    const list = data.validators || [];
    $("validators-body").innerHTML = list.length ? list.map((v) => `
      <tr>
        <td class="mono" title="${escapeHtml(v.address)}"><img class="token-icon" src="icons/validator.svg" alt="">${escapeHtml(shortAddr(v.address))}</td>
        <td>${escapeHtml(fmtZelField(v, "total_stake_zel", "total_stake_base_units"))} ZEL</td>
        <td>${v.jailed
          ? '<span class="badge jailed">jailed</span>'
          : '<span class="badge active">active</span>'}</td>
        <td><button type="button" class="secondary small" data-validator="${escapeHtml(v.address)}">Select</button></td>
      </tr>`).join("")
      : '<tr><td colspan="4"><div class="empty-state"><p class="empty-title">No validators yet</p><p>Validators will appear here once the network publishes its set.</p></div></td></tr>';
    for (const btn of document.querySelectorAll("[data-validator]")) {
      btn.addEventListener("click", () => { $("stake-validator").value = btn.dataset.validator; });
    }
  } catch (err) {
    $("validators-body").innerHTML =
      `<tr><td colspan="4" class="error">Failed to load validators: ${escapeHtml(errorMessage(err))}</td></tr>`;
  }
}
async function loadMyStaking() {
  if (!session || !client) return;
  try {
    const info = await client.staking(session.wallet.address);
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
  } catch (err) {
    $("my-staking").innerHTML =
      `<p class="error">Failed to load staking positions: ${escapeHtml(errorMessage(err))}</p>`;
  }
}
async function stakeAction(action) {
  const validator = $("stake-validator").value.trim();
  setText("stake-result", "");
  setText("stake-error", "");
  try {
    if (!sdk.isValidAddress(validator)) throw new Error("Select or enter a valid validator address first.");
    const feeZelStr = parseAmountOrThrow($("stake-fee").value, "Fee");
    let result;
    if (action === "claim") {
      result = await client.claimReward(session.wallet, validator, { feeZelStr });
    } else {
      const amount = parseAmountOrThrow($("stake-amount").value, "Amount");
      result = action === "delegate"
        ? await client.delegate(session.wallet, validator, amount, { feeZelStr })
        : await client.undelegate(session.wallet, validator, amount, { feeZelStr });
    }
    $("stake-result").innerHTML =
      `Success! Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
    refreshDashboard();
    loadValidators();
    loadMyStaking();
    loadHistory();
  } catch (err) {
    setText("stake-error", `Failed: ${errorMessage(err)}`);
  }
}
$("btn-delegate").addEventListener("click", () => stakeAction("delegate"));
$("btn-undelegate").addEventListener("click", () => stakeAction("undelegate"));
$("btn-claim-reward").addEventListener("click", () => stakeAction("claim"));

// --- Contract ---
function parseJsonArgs(id) {
  const text = $(id).value.trim() || "{}";
  try {
    return JSON.parse(text);
  } catch {
    throw new Error("Arguments must be valid JSON, e.g. {\"amount\": 5}.");
  }
}
function outcomeText(result) {
  const outcome = result?.outcome ?? result;
  return JSON.stringify(outcome, null, 2);
}
$("btn-view").addEventListener("click", async () => {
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
    setText("view-error", `View failed: ${errorMessage(err)}`);
  }
});
$("btn-call-review").addEventListener("click", () => {
  try {
    const address = $("call-address").value.trim();
    if (!sdk.isValidAddress(address)) throw new Error("Contract address is invalid.");
    if (!$("call-method").value.trim()) throw new Error("Method is required.");
    parseJsonArgs("call-args");
    setText("call-confirm-text",
      `You are about to call ${$("call-method").value.trim()} at ${address} ` +
      `with ${$("call-attached").value.trim() || "0"} ZEL attached and a gas limit of ` +
      `${$("call-gas").value}. The gas fee is deducted from your balance; unused gas ` +
      "is refunded. Failed contract transactions still charge the gas fee used.");
    setText("call-error", "");
    $("call-confirm").classList.remove("hidden");
  } catch (err) {
    setText("call-error", errorMessage(err));
  }
});
$("btn-call-cancel").addEventListener("click", () => $("call-confirm").classList.add("hidden"));
$("btn-call-confirm").addEventListener("click", async () => {
  const btn = $("btn-call-confirm");
  btn.disabled = true;
  try {
    const result = await client.callContract(
      session.wallet,
      $("call-address").value.trim(),
      $("call-method").value.trim(),
      parseJsonArgs("call-args"),
      {
        attachedZelStr: $("call-attached").value.trim() || "0",
        gasLimit: Number.parseInt($("call-gas").value, 10) || undefined,
      },
    );
    $("call-result").innerHTML =
      `Call submitted! Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `outcome status: ${escapeHtml(result.outcome?.status ?? "?")}. ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
    setText("call-error", "");
    refreshDashboard();
    loadHistory();
  } catch (err) {
    setText("call-error", `Call failed: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});
let deployBytes = null;
let deployFileName = "";
$("btn-deploy-review").addEventListener("click", async () => {
  try {
    const file = $("deploy-file").files?.[0];
    if (!file) throw new Error("Select a .wasm file first.");
    parseJsonArgs("deploy-args");
    deployBytes = new Uint8Array(await file.arrayBuffer());
    deployFileName = file.name;
    setText("deploy-confirm-text",
      `You are about to deploy ${deployFileName} (${deployBytes.length} bytes) with ` +
      `${$("deploy-attached").value.trim() || "0"} ZEL attached and a gas limit of ` +
      `${$("deploy-gas").value}. Contract code is immutable after deployment, ` +
      "and a storage deposit is locked from your balance.");
    setText("deploy-error", "");
    $("deploy-confirm").classList.remove("hidden");
  } catch (err) {
    setText("deploy-error", errorMessage(err));
  }
});
$("btn-deploy-cancel").addEventListener("click", () => $("deploy-confirm").classList.add("hidden"));
$("btn-deploy-confirm").addEventListener("click", async () => {
  const btn = $("btn-deploy-confirm");
  btn.disabled = true;
  try {
    if (!deployBytes) throw new Error("Select a .wasm file and review first.");
    const result = await client.deployContract(
      session.wallet,
      deployBytes,
      parseJsonArgs("deploy-args"),
      {
        attachedZelStr: $("deploy-attached").value.trim() || "0",
        gasLimit: Number.parseInt($("deploy-gas").value, 10) || undefined,
      },
    );
    const contractAddress = result.outcome?.contract_address;
    $("deploy-result").innerHTML =
      `Deployment submitted! Tx <span class="mono">${escapeHtml(result.tx_id)}</span>` +
      (contractAddress
        ? `<br>Contract address: <span class="mono">${escapeHtml(contractAddress)}</span>`
        : ` outcome status: ${escapeHtml(result.outcome?.status ?? "?")}`) +
      ` <a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
    if (contractAddress) {
      $("view-address").value = contractAddress;
      $("call-address").value = contractAddress;
    }
    setText("deploy-error", "");
    refreshDashboard();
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
let swapConfig = null; // { tokens, pools } from ../swap-config.json
let poolState = null; // { pool, reserveA, reserveB, totalLp } BigInt
let swapBalances = {}; // symbol -> formatted balance text (display + Max)

async function loadSwapConfig() {
  if (swapConfig) return swapConfig;
  let fileConfig = {};
  try {
    const res = await fetch("../swap-config.json", { cache: "no-store" });
    if (res.ok) fileConfig = await res.json();
  } catch { /* file config is optional; manual settings still work */ }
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
  swapConfig = { tokens, pools };
  return swapConfig;
}

function currentPool() {
  const id = $("swap-pair").value;
  return swapConfig?.pools.find((pool) => pool.id === id) || swapConfig?.pools[0] || null;
}

function parseUnits(text, decimals, label) {
  const trimmed = String(text).trim();
  if (!trimmed) throw new Error(`${label} is required.`);
  const match = /^(\d+)(?:\.(\d+))?$/.exec(trimmed);
  if (!match) throw new Error(`${label} must be a positive number.`);
  const frac = (match[2] || "").padEnd(decimals, "0");
  if ((match[2] || "").length > decimals) {
    throw new Error(`${label} supports at most ${decimals} decimals.`);
  }
  return BigInt(match[1]) * 10n ** BigInt(decimals) + BigInt(frac || "0");
}

function fmtUnits(value, decimals) {
  const v = BigInt(value ?? "0");
  const base = 10n ** BigInt(decimals);
  const whole = (v / base).toLocaleString("en-US");
  const frac = (v % base).toString().padStart(decimals, "0").replace(/0+$/, "");
  return frac ? `${whole}.${frac}` : whole;
}

function parseBaseUnits(text, label) {
  return parseUnits(text, 9, label);
}

function slippageBps() {
  const pct = Number.parseFloat($("swap-slippage").value);
  if (!Number.isFinite(pct) || pct < 0 || pct > 50) {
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
  fill.style.width = "0%";
  fill.className = "impact-fill";
}

function updateSwapEstimate() {
  const el = $("swap-estimate");
  updateSwapSides();
  if (!poolState) {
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
  if (amountIn <= 0n) {
    el.textContent = "The estimated amount received will appear here.";
    resetQuoteUI("0.0");
    // Still show the live spot rate for the selected pair.
    const reserveIn0 = aIn ? poolState.reserveA : poolState.reserveB;
    const reserveOut0 = aIn ? poolState.reserveB : poolState.reserveA;
    if (reserveIn0 > 0n && reserveOut0 > 0n) {
      const spot0 =
        (Number(reserveOut0) / 10 ** outMeta.decimals) /
        (Number(reserveIn0) / 10 ** inMeta.decimals);
      setText("quote-rate", `1 ${inSymbol} ≈ ${spot0.toPrecision(6)} ${outSymbol}`);
    }
    return;
  }
  const reserveIn = aIn ? poolState.reserveA : poolState.reserveB;
  const reserveOut = aIn ? poolState.reserveB : poolState.reserveA;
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
  // Visual scale: 15% impact fills the bar.
  fill.style.width = `${Math.min(100, (impact / 15) * 100).toFixed(1)}%`;
  fill.className = "impact-fill" + (impact >= 5 ? " high" : impact >= 1 ? " mid" : "");
  try {
    const minOut = (out * (10000n - slippageBps())) / 10000n;
    setText("quote-min-out", `${fmtUnits(minOut, outMeta.decimals)} ${outSymbol}`);
  } catch {
    setText("quote-min-out", "—");
  }
}

async function loadSwap() {
  if (!session || !client) return;
  try {
    const config = await loadSwapConfig();
    const zelPool = config.pools.find((pool) => pool.id === "ZEL/ZUSD");
    $("set-amm").value = zelPool?.amm || "";
    $("set-token").value = config.tokens.ZUSD.address || "";
    // Keep the pair selector in sync with configured pools.
    const pairSelect = $("swap-pair");
    const selected = pairSelect.value;
    pairSelect.innerHTML = config.pools
      .map((pool) => `<option value="${pool.id}">${pool.base} / ${pool.quote}</option>`)
      .join("");
    if (config.pools.some((pool) => pool.id === selected)) pairSelect.value = selected;
    const pool = currentPool();
    if (!pool || !sdk.isValidAddress(pool.amm)) {
      setText("swap-pool-info",
        "Swap pools are not configured on this network. Enter the pool and token contract addresses in Settings.");
      return;
    }
    updatePairLabels();
    const me = session.wallet.address;
    const tokenBalanceOf = (symbol) => {
      const address = config.tokens[symbol]?.address;
      return sdk.isValidAddress(address || "")
        ? client.tokenBalance(address, me)
        : Promise.resolve({ return_json: { balance: "0" } });
    };
    const [poolInfo, zelBalance, wzel, wbtc, zusd, lp] = await Promise.all([
      client.poolInfo(pool.amm),
      client.balance(me),
      tokenBalanceOf("WZEL"),
      tokenBalanceOf("WBTC"),
      tokenBalanceOf("ZUSD"),
      client.viewContract(pool.amm, "lp_balance", { address: me }),
    ]);
    const info = poolInfo.return_json;
    if (!info) throw new Error("pool did not respond");
    poolState = {
      pool,
      reserveA: BigInt(info.reserve_a ?? info.reserve_zel),
      reserveB: BigInt(info.reserve_b ?? info.reserve_token),
      totalLp: BigInt(info.total_lp),
    };
    const baseMeta = config.tokens[pool.base];
    const quoteMeta = config.tokens[pool.quote];
    $("swap-pool-info").innerHTML =
      `${tokenIcon(pool.base)}${tokenIcon(pool.quote)}Pool ${pool.id} ${shortAddr(pool.amm)} · reserves ` +
      `${fmtUnits(poolState.reserveA, baseMeta.decimals)} ${pool.base} / ` +
      `${fmtUnits(poolState.reserveB, quoteMeta.decimals)} ${pool.quote} · swap fee 0.3%`;
    setText("swap-bal-zel", zelBalance.balance_zel ?? fmtBase(zelBalance.balance_base_units));
    setText("swap-bal-wzel", fmtUnits(wzel.return_json?.balance ?? "0", 9));
    setText("swap-bal-wbtc", fmtUnits(wbtc.return_json?.balance ?? "0", 8));
    setText("swap-bal-zusd", fmtUnits(zusd.return_json?.balance ?? "0", 9));
    setText("swap-bal-lp", fmtBase(lp.return_json?.lp_balance ?? "0"));
    setText("dash-bal-zel", zelBalance.balance_zel ?? fmtBase(zelBalance.balance_base_units));
    setText("dash-bal-wzel", fmtUnits(wzel.return_json?.balance ?? "0", 9));
    setText("dash-bal-wbtc", fmtUnits(wbtc.return_json?.balance ?? "0", 8));
    setText("dash-bal-zusd", fmtUnits(zusd.return_json?.balance ?? "0", 9));
    swapBalances = {
      ZEL: zelBalance.balance_zel ?? fmtBase(zelBalance.balance_base_units),
      WZEL: fmtUnits(wzel.return_json?.balance ?? "0", 9),
      WBTC: fmtUnits(wbtc.return_json?.balance ?? "0", 8),
      ZUSD: fmtUnits(zusd.return_json?.balance ?? "0", 9),
    };
    updateSwapSides();
    setText("swap-error", "");
    updateSwapEstimate();
  } catch (err) {
    setText("swap-error", `Failed to load pool: ${errorMessage(err)}`);
  }
}

function ensureOutcomeSuccess(result, label) {
  if (result?.outcome?.status === "failed") {
    throw new Error(`${label} failed on-chain: ${result.outcome.error || "revert"}`);
  }
  return result;
}

async function swapDeadline() {
  const health = await client.health();
  return (health.latest_height ?? 0) + 100;
}

function txSuccessHtml(label, result) {
  return `${label} successful. Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
    `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">View in explorer</a>`;
}

$("btn-swap-refresh").addEventListener("click", loadSwap);
$("swap-pair").addEventListener("change", () => {
  poolState = null;
  updateSwapEstimate();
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
  const balance = swapBalances[inSymbol];
  if (!balance || balance === "—") return;
  $("swap-amount").value = String(balance).replace(/,/g, "");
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
});
$("swap-direction").addEventListener("change", updateSwapEstimate);
$("swap-amount").addEventListener("input", updateSwapEstimate);
$("swap-slippage").addEventListener("input", updateSwapEstimate);
$("btn-swap").addEventListener("click", async () => {
  const btn = $("btn-swap");
  btn.disabled = true;
  setText("swap-result", "");
  setText("swap-error", "");
  try {
    if (!poolState) await loadSwap();
    if (!poolState) throw new Error("Pool not loaded yet.");
    const { pool } = poolState;
    const aIn = $("swap-direction").value === "a-to-b";
    const inSymbol = aIn ? pool.base : pool.quote;
    const inMeta = swapConfig.tokens[inSymbol];
    const amountText = $("swap-amount").value.trim();
    const amountIn = parseUnits(amountText, inMeta.decimals, "Amount");
    if (amountIn <= 0n) throw new Error("Amount must be greater than 0.");
    const reserveIn = aIn ? poolState.reserveA : poolState.reserveB;
    const reserveOut = aIn ? poolState.reserveB : poolState.reserveA;
    const estimated = quoteOut(amountIn, reserveIn, reserveOut);
    if (estimated <= 0n) throw new Error("Amount is too small for this pool.");
    const minOut = (estimated * (10000n - slippageBps())) / 10000n;
    const deadlineHeight = await swapDeadline();
    let result;
    if (inMeta.native) {
      result = await client.swapPool(
        session.wallet, pool.amm, aIn, amountIn, minOut,
        { deadlineHeight, attachedZelStr: amountText },
      );
    } else {
      setText("swap-result", `Approving the pool to pull ${inSymbol}…`);
      ensureOutcomeSuccess(
        await client.approveToken(session.wallet, inMeta.address, pool.amm, amountIn),
        "Approve",
      );
      result = await client.swapPool(
        session.wallet, pool.amm, aIn, amountIn, minOut, { deadlineHeight },
      );
    }
    ensureOutcomeSuccess(result, "Swap");
    $("swap-result").innerHTML = txSuccessHtml("Swap", result);
    refreshDashboard();
    loadHistory();
    await loadSwap();
  } catch (err) {
    setText("swap-error", `Swap failed: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});

async function wrapAction(wrap) {
  const btn = $(wrap ? "btn-wrap" : "btn-unwrap");
  btn.disabled = true;
  setText("wrap-result", "");
  setText("wrap-error", "");
  try {
    await loadSwapConfig();
    const wzelAddress = swapConfig.tokens.WZEL.address;
    if (!sdk.isValidAddress(wzelAddress || "")) {
      throw new Error("WZEL is not configured on this network.");
    }
    const amountText = $("wrap-amount").value.trim();
    const amount = parseUnits(amountText, 9, "Amount");
    if (amount <= 0n) throw new Error("Amount must be greater than 0.");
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
    if (!poolState) await loadSwap();
    if (!poolState) throw new Error("Pool not loaded yet.");
    const { pool } = poolState;
    const baseMeta = swapConfig.tokens[pool.base];
    const quoteMeta = swapConfig.tokens[pool.quote];
    const aText = $("liq-a").value.trim();
    const aIn = parseUnits(aText, baseMeta.decimals, `${pool.base} to add`);
    const bIn = parseUnits($("liq-b").value, quoteMeta.decimals, `${pool.quote} to add`);
    let estimatedLp = 0n;
    if (poolState.totalLp > 0n && poolState.reserveA > 0n && poolState.reserveB > 0n) {
      const byA = (aIn * poolState.totalLp) / poolState.reserveA;
      const byB = (bIn * poolState.totalLp) / poolState.reserveB;
      estimatedLp = byA < byB ? byA : byB;
    }
    const minLp = (estimatedLp * (10000n - slippageBps())) / 10000n;
    setText("liq-result", "Approving the pool to pull tokens…");
    if (!baseMeta.native) {
      ensureOutcomeSuccess(
        await client.approveToken(session.wallet, baseMeta.address, pool.amm, aIn),
        `Approve ${pool.base}`,
      );
    }
    ensureOutcomeSuccess(
      await client.approveToken(session.wallet, quoteMeta.address, pool.amm, bIn),
      `Approve ${pool.quote}`,
    );
    const result = ensureOutcomeSuccess(
      baseMeta.native
        ? await client.addLiquidity(
            session.wallet, pool.amm, aText, bIn, minLp,
            { deadlineHeight: await swapDeadline() },
          )
        : await client.addLiquidityTokens(
            session.wallet, pool.amm, aIn, bIn, minLp,
            { deadlineHeight: await swapDeadline() },
          ),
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
    if (!poolState) await loadSwap();
    if (!poolState || poolState.totalLp <= 0n) throw new Error("Pool not loaded yet.");
    const { pool } = poolState;
    const lpAmount = parseBaseUnits($("liq-remove").value, "LP to withdraw");
    const estA = (lpAmount * poolState.reserveA) / poolState.totalLp;
    const estB = (lpAmount * poolState.reserveB) / poolState.totalLp;
    const keep = 10000n - slippageBps();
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

// --- History ---
const KIND_LABELS = {
  transfer: "Transfer",
  delegate: "Delegate",
  undelegate: "Undelegate",
  claim_reward: "Claim reward",
  deploy_contract: "Deploy contract",
  call_contract: "Call contract",
};
async function loadHistory() {
  if (!session || !client) return;
  try {
    const data = await client.addressTxs(session.wallet.address, { limit: 50, offset: 0 });
    const txs = data.transactions || [];
    const me = session.wallet.address;
    $("history-body").innerHTML = txs.length ? txs.map((record) => {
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
    }).join("")
      : '<tr><td colspan="6"><div class="empty-state"><p class="empty-title">No transactions yet</p><p>Claim Testnet ZEL from the faucet in the Receive tab and your activity will appear here.</p></div></td></tr>';
    setText("history-error", "");
  } catch (err) {
    setText("history-error", `Failed to load history: ${errorMessage(err)}`);
  }
}
$("btn-history-refresh").addEventListener("click", loadHistory);

// --- Settings ---
$("btn-save-settings").addEventListener("click", () => {
  localStorage.setItem("zeles.rpcUrl", $("set-rpc").value.trim());
  localStorage.setItem("zeles.explorerUrl", $("set-explorer").value.trim());
  localStorage.setItem("zeles.faucetUrl", $("set-faucet").value.trim());
  localStorage.setItem("zeles.ammAddress", $("set-amm").value.trim());
  localStorage.setItem("zeles.tokenAddress", $("set-token").value.trim());
  swapConfig = null;
  poolState = null;
  client = new sdk.ZelesClient(rpcUrl());
  setText("settings-feedback", "Settings saved.");
  refreshDashboard();
});
$("btn-switch-account").addEventListener("click", async () => {
  try {
    const accountIndex = Number.parseInt($("set-account").value, 10);
    if (!Number.isInteger(accountIndex) || accountIndex < 0) {
      throw new Error("Account index must be an integer >= 0.");
    }
    session.accountIndex = accountIndex;
    session.wallet = sdk.walletFromMnemonic(session.phrase, {
      passphrase: session.passphrase,
      accountIndex,
    });
    // Save the new index to the encrypted copy (key is already in session memory).
    await saveWallet(session.key, session.saltB64, {
      phrase: session.phrase,
      passphrase: session.passphrase,
      accountIndex,
    });
    setText("dash-address", session.wallet.address);
    setText("receive-address", session.wallet.address);
    setText("dash-account-index", `#${accountIndex}`);
    drawQrToCanvas($("receive-qr"), session.wallet.address);
    setText("account-error", "");
    refreshDashboard();
    loadMyStaking();
    loadHistory();
  } catch (err) {
    setText("account-error", errorMessage(err));
  }
});
$("btn-export").addEventListener("click", async () => {
  try {
    const { data } = await decryptWithPassword($("export-password").value);
    $("export-password").value = "";
    renderSeedGrid($("export-grid"), data.phrase);
    setText("export-passphrase-note", data.passphrase
      ? "This wallet also uses a BIP39 passphrase. The passphrase is not shown here; you must remember it yourself."
      : "This wallet does not use a BIP39 passphrase.");
    $("export-output").classList.remove("hidden");
    setText("export-error", "");
  } catch (err) {
    setText("export-error", errorMessage(err));
  }
});
$("btn-export-hide").addEventListener("click", () => {
  $("export-output").classList.add("hidden");
  $("export-grid").innerHTML = "";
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
    const response = await fetch("../wasm/zeles_wasm_bg.wasm?v=2");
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
    detail.textContent = String(err?.message ?? err ?? "Unknown error");
    const reload = document.createElement("button");
    reload.type = "button";
    reload.className = "btn btn-primary wasm-error-reload";
    reload.textContent = "Reload";
    reload.addEventListener("click", () => location.reload());
    box.append(message, detail, reload);
    box.classList.remove("hidden");
    return;
  }
  show(hasStoredWallet() ? "screen-unlock" : "screen-welcome");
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
