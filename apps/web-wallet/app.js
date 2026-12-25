// ZELES Web Wallet — tanpa framework, tanpa CDN.
// Seed phrase hanya hidup di memori tab ini dan tersimpan terenkripsi di
// localStorage perangkat pengguna. Tidak ada data rahasia yang dikirim ke
// server: RPC hanya menerima transaksi yang sudah ditandatangani lokal.
import { drawQrToCanvas } from "./qr.js";

const STORAGE_KEY = "zeles.wallet.v1";
const PBKDF2_ITERATIONS = 210_000;
const AUTO_LOCK_MS = 5 * 60 * 1000;
const REFRESH_MS = 5_000;

const $ = (id) => document.getElementById(id);
const query = new URLSearchParams(location.search);

let sdk = null; // modul ../sdk/index.js setelah dimuat
let client = null;
let session = null; // { phrase, passphrase, accountIndex, wallet, key, saltB64 }
let refreshTimer = null;
let lockTimer = null;
let pendingCreatePhrase = null;
let confirmPositions = [];

// --- Konfigurasi runtime: query > localStorage > default ---
function configValue(param, storageKey, fallback) {
  return query.get(param) || localStorage.getItem(storageKey) || fallback;
}
function rpcUrl() {
  return configValue("rpc", "zeles.rpcUrl", sdk?.DRAFT_DEFAULT_RPC || "http://127.0.0.1:26657");
}
function explorerUrl() {
  return configValue("explorer", "zeles.explorerUrl", "../explorer/");
}
function faucetUrl() {
  return configValue("faucet", "zeles.faucetUrl", "http://127.0.0.1:18081");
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

// --- Util tampilan ---
function show(id) {
  for (const el of document.querySelectorAll("main > section, #screen-loading")) {
    el.classList.add("hidden");
  }
  $(id).classList.remove("hidden");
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
// Format base unit (string/bigint) ke ZEL; pakai SDK bila bisa, fallback manual 9 desimal.
function fmtBase(value) {
  if (value === undefined || value === null || value === "") return "—";
  try {
    if (sdk?.formatZelAmount) return sdk.formatZelAmount(BigInt(value));
  } catch { /* lanjut fallback */ }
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
    if (feedbackId) setText(feedbackId, "Tersalin.");
  } catch {
    if (feedbackId) setText(feedbackId, "Gagal menyalin otomatis. Silakan salin manual.");
  }
}

// --- Enkripsi localStorage: PBKDF2-HMAC-SHA256 210k + AES-GCM-256 ---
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
  if (!raw) throw new Error("tidak ada wallet tersimpan");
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
    throw new Error("password salah");
  }
  return { data: JSON.parse(new TextDecoder().decode(plain)), key, saltB64: blob.salt };
}
function hasStoredWallet() {
  return Boolean(localStorage.getItem(STORAGE_KEY));
}

// --- Sesi ---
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
    setText("faucet-error", `QR gagal dibuat: ${errorMessage(err)}`);
  }
  show("screen-dashboard");
  switchTab("kirim");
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
    () => lockWallet("Wallet dikunci otomatis setelah 5 menit tanpa aktivitas."),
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
    setText("rpc-status", `RPC terhubung · chain ${chainId} · height ${height}`);
    setText("dash-balance", balance.balance_zel ?? fmtBase(balance.balance_base_units));
    setText("dash-nonce", balance.nonce ?? "—");
    setText("dash-error", "");
  } catch (err) {
    $("rpc-dot").classList.remove("on");
    setText("rpc-status", "RPC tidak terhubung");
    setText("dash-error",
      "Tidak dapat terhubung ke jaringan. Periksa koneksi Anda, atau ubah " +
      "URL RPC di Pengaturan.");
  }
}

// --- Tab ---
function switchTab(name) {
  for (const btn of document.querySelectorAll("nav.tabs button")) {
    btn.setAttribute("aria-selected", btn.dataset.tab === name ? "true" : "false");
  }
  for (const tab of ["kirim", "terima", "swap", "staking", "contract", "riwayat", "pengaturan"]) {
    $(`tab-${tab}`).classList.toggle("hidden", tab !== name);
  }
  if (name === "swap") loadSwap();
  if (name === "staking") { loadValidators(); loadMyStaking(); }
  if (name === "riwayat") loadHistory();
}
for (const btn of document.querySelectorAll("nav.tabs button")) {
  btn.addEventListener("click", () => switchTab(btn.dataset.tab));
}

// --- Buat wallet ---
function renderSeedGrid(el, phrase) {
  el.innerHTML = phrase.split(/\s+/).map((word, i) =>
    `<div class="word"><span class="num">${i + 1}</span>${escapeHtml(word)}</div>`,
  ).join("");
}
$("btn-goto-create").addEventListener("click", () => {
  try {
    pendingCreatePhrase = sdk.generateMnemonic();
  } catch (err) {
    setText("wasm-error", `Gagal membuat seed phrase: ${errorMessage(err)}`);
    $("wasm-error").classList.remove("hidden");
    return;
  }
  renderSeedGrid($("seed-grid"), pendingCreatePhrase);
  $("create-noted").checked = false;
  // 3 posisi acak berbeda untuk konfirmasi
  const positions = new Set();
  while (positions.size < 3) positions.add(Math.floor(Math.random() * 24));
  confirmPositions = [...positions].sort((a, b) => a - b);
  $("create-confirm-words").innerHTML = confirmPositions.map((pos) => `
    <label for="confirm-word-${pos}">Kata ke-${pos + 1}</label>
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
    setText("create-error", "Centang dulu bahwa seed phrase sudah Anda catat.");
    return;
  }
  const words = pendingCreatePhrase.split(/\s+/);
  for (const pos of confirmPositions) {
    const typed = $(`confirm-word-${pos}`).value.trim().toLowerCase();
    if (typed !== words[pos]) {
      setText("create-error", `Kata ke-${pos + 1} tidak cocok. Periksa catatan Anda.`);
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
    setText(errorId, "Password minimal 8 karakter.");
    return null;
  }
  if (pw !== $(pw2Id).value) {
    setText(errorId, "Password dan ulangannya tidak sama.");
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

// --- Impor ---
$("btn-goto-import").addEventListener("click", () => show("screen-import"));
$("btn-import-cancel").addEventListener("click", () => show("screen-welcome"));
$("import-phrase").addEventListener("input", () => {
  const phrase = $("import-phrase").value.trim().replace(/\s+/g, " ");
  if (!phrase) { setText("import-phrase-status", ""); return; }
  const count = phrase.split(" ").length;
  const valid = sdk.validateMnemonic(phrase);
  setText("import-phrase-status", valid
    ? "Seed phrase valid (24 kata, checksum cocok)."
    : `${count} kata — seed phrase belum valid. ZELES memakai 24 kata.`);
});
$("btn-import-finish").addEventListener("click", async () => {
  const phrase = $("import-phrase").value.trim().replace(/\s+/g, " ").toLowerCase();
  if (!sdk.validateMnemonic(phrase)) {
    setText("import-error", "Seed phrase tidak valid. Periksa lagi 24 katanya.");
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

// --- Unlock & hapus ---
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
  if ($(confirmId).value.trim() !== "HAPUS") {
    setText(errorId, "Ketik HAPUS persis untuk konfirmasi.");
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

// --- Kirim ---
$("send-to").addEventListener("input", () => {
  const to = $("send-to").value.trim();
  if (!to) { setText("send-to-status", ""); return; }
  setText("send-to-status", sdk.isValidAddress(to)
    ? "Alamat valid (checksum cocok)."
    : "Alamat belum valid — harus zel + 68 hex dengan checksum benar.");
});
function parseAmountOrThrow(text, label) {
  const trimmed = String(text).trim();
  if (!trimmed) throw new Error(`${label} wajib diisi`);
  if (sdk.parseZelAmount) sdk.parseZelAmount(trimmed); // validasi format/desimal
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
    if (!sdk.isValidAddress(to)) throw new Error("Alamat tujuan tidak valid.");
    const amount = parseAmountOrThrow($("send-amount").value, "Jumlah");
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
      `Berhasil! Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `di height ${escapeHtml(result.height ?? "?")}. ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">Lihat di explorer</a>`;
    setText("send-confirm-error", "");
    refreshDashboard();
    loadHistory();
  } catch (err) {
    setText("send-confirm-error", `Gagal mengirim: ${errorMessage(err)}`);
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
        ? ` Coba lagi dalam ${Math.ceil(data.retry_after_secs / 60)} menit.`
        : "";
      throw new Error(`${data.error || "Klaim belum berhasil."}${retry}`);
    }
    $("faucet-result").innerHTML =
      `Berhasil. ${escapeHtml(data.amount_zel ?? "?")} ZEL diterima. Tx ` +
      `<span class="mono">${escapeHtml(data.tx_id)}</span> ` +
      `<a href="${escapeHtml(explorerTxLink(data.tx_id))}" target="_blank" rel="noopener">Lihat di explorer</a>`;
    refreshDashboard();
    loadHistory();
  } catch (err) {
    setText("faucet-error",
      "Layanan faucet sedang tidak tersedia. Coba lagi sebentar.");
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
        <td class="mono" title="${escapeHtml(v.address)}">${escapeHtml(shortAddr(v.address))}</td>
        <td>${escapeHtml(fmtZelField(v, "total_stake_zel", "total_stake_base_units"))} ZEL</td>
        <td>${v.jailed
          ? '<span class="badge jailed">jailed</span>'
          : '<span class="badge active">aktif</span>'}</td>
        <td><button type="button" class="secondary small" data-validator="${escapeHtml(v.address)}">Pilih</button></td>
      </tr>`).join("")
      : '<tr><td colspan="4">Belum ada validator.</td></tr>';
    for (const btn of document.querySelectorAll("[data-validator]")) {
      btn.addEventListener("click", () => { $("stake-validator").value = btn.dataset.validator; });
    }
  } catch (err) {
    $("validators-body").innerHTML =
      `<tr><td colspan="4" class="error">Gagal memuat validator: ${escapeHtml(errorMessage(err))}</td></tr>`;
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
      html += ` · Kamu validator (self-stake ${escapeHtml(fmtBase(info.self_stake_base_units))} ZEL${info.jailed ? ", sedang jailed" : ""})`;
    }
    html += "</p>";
    html += delegations.length
      ? `<div class="table-scroll"><table><thead><tr><th>Validator</th><th>Delegasi</th><th>Pending reward</th></tr></thead><tbody>${
          delegations.map((d) => `<tr>
            <td class="mono" title="${escapeHtml(d.validator)}">${escapeHtml(shortAddr(d.validator))}</td>
            <td>${escapeHtml(fmtZelField(d, "amount_zel", "amount"))} ZEL</td>
            <td>${escapeHtml(fmtZelField(d, "pending_reward_zel", "pending_reward"))} ZEL</td>
          </tr>`).join("")}</tbody></table></div>`
      : '<p class="hint">Belum ada delegasi.</p>';
    if (unbonding.length) {
      html += `<h3>Unbonding</h3><div class="table-scroll"><table>
        <thead><tr><th>Validator</th><th>Jumlah</th><th>Lepas pada</th></tr></thead><tbody>${
        unbonding.map((u) => `<tr>
          <td class="mono" title="${escapeHtml(u.validator)}">${escapeHtml(shortAddr(u.validator))}</td>
          <td>${escapeHtml(fmtZelField(u, "amount_zel", "amount"))} ZEL</td>
          <td>${u.release_unix ? escapeHtml(new Date(u.release_unix * 1000).toLocaleString("id-ID")) : "—"}</td>
        </tr>`).join("")}</tbody></table></div>`;
    }
    $("my-staking").innerHTML = html;
  } catch (err) {
    $("my-staking").innerHTML =
      `<p class="error">Gagal memuat posisi staking: ${escapeHtml(errorMessage(err))}</p>`;
  }
}
async function stakeAction(action) {
  const validator = $("stake-validator").value.trim();
  setText("stake-result", "");
  setText("stake-error", "");
  try {
    if (!sdk.isValidAddress(validator)) throw new Error("Pilih/isi alamat validator yang valid dulu.");
    const feeZelStr = parseAmountOrThrow($("stake-fee").value, "Fee");
    let result;
    if (action === "claim") {
      result = await client.claimReward(session.wallet, validator, { feeZelStr });
    } else {
      const amount = parseAmountOrThrow($("stake-amount").value, "Jumlah");
      result = action === "delegate"
        ? await client.delegate(session.wallet, validator, amount, { feeZelStr })
        : await client.undelegate(session.wallet, validator, amount, { feeZelStr });
    }
    $("stake-result").innerHTML =
      `Berhasil! Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">Lihat di explorer</a>`;
    refreshDashboard();
    loadValidators();
    loadMyStaking();
    loadHistory();
  } catch (err) {
    setText("stake-error", `Gagal: ${errorMessage(err)}`);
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
    throw new Error("Argumen harus JSON yang valid, contoh {\"amount\": 5}.");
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
    if (!sdk.isValidAddress(address)) throw new Error("Alamat contract tidak valid.");
    const method = $("view-method").value.trim();
    if (!method) throw new Error("Method wajib diisi.");
    const result = await client.viewContract(address, method, parseJsonArgs("view-args"));
    const out = $("view-output");
    out.textContent = result.return_json !== undefined
      ? JSON.stringify(result.return_json, null, 2)
      : outcomeText(result);
    out.classList.remove("hidden");
  } catch (err) {
    setText("view-error", `View gagal: ${errorMessage(err)}`);
  }
});
$("btn-call-review").addEventListener("click", () => {
  try {
    const address = $("call-address").value.trim();
    if (!sdk.isValidAddress(address)) throw new Error("Alamat contract tidak valid.");
    if (!$("call-method").value.trim()) throw new Error("Method wajib diisi.");
    parseJsonArgs("call-args");
    setText("call-confirm-text",
      `Kamu akan memanggil ${$("call-method").value.trim()} di ${address} ` +
      `dengan lampiran ${$("call-attached").value.trim() || "0"} ZEL dan gas limit ` +
      `${$("call-gas").value}. Fee gas dipotong dari saldo; sisa gas yang ` +
      "tidak terpakai kembali. Transaksi contract yang gagal tetap memotong fee gas terpakai.");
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
      `Call terkirim! Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `status outcome: ${escapeHtml(result.outcome?.status ?? "?")}. ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">Lihat di explorer</a>`;
    setText("call-error", "");
    refreshDashboard();
    loadHistory();
  } catch (err) {
    setText("call-error", `Call gagal: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});
let deployBytes = null;
let deployFileName = "";
$("btn-deploy-review").addEventListener("click", async () => {
  try {
    const file = $("deploy-file").files?.[0];
    if (!file) throw new Error("Pilih file .wasm dulu.");
    parseJsonArgs("deploy-args");
    deployBytes = new Uint8Array(await file.arrayBuffer());
    deployFileName = file.name;
    setText("deploy-confirm-text",
      `Kamu akan deploy ${deployFileName} (${deployBytes.length} byte) dengan ` +
      `lampiran ${$("deploy-attached").value.trim() || "0"} ZEL dan gas limit ` +
      `${$("deploy-gas").value}. Kode contract bersifat immutable setelah deploy, ` +
      "dan ada storage deposit yang terkunci dari saldo.");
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
    if (!deployBytes) throw new Error("Pilih file .wasm dan periksa dulu.");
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
      `Deploy terkirim! Tx <span class="mono">${escapeHtml(result.tx_id)}</span>` +
      (contractAddress
        ? `<br>Alamat contract: <span class="mono">${escapeHtml(contractAddress)}</span>`
        : ` status outcome: ${escapeHtml(result.outcome?.status ?? "?")}`) +
      ` <a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">Lihat di explorer</a>`;
    if (contractAddress) {
      $("view-address").value = contractAddress;
      $("call-address").value = contractAddress;
    }
    setText("deploy-error", "");
    refreshDashboard();
    loadHistory();
  } catch (err) {
    setText("deploy-error", `Deploy gagal: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});

// --- Swap (AMM ZEL ⇄ ZUSD) ---
let swapConfig = null; // { amm, token, symbol } dari ../swap-config.json
let poolState = null; // { reserveZel, reserveToken, totalLp, symbol } BigInt

async function loadSwapConfig() {
  if (swapConfig) return swapConfig;
  let fileConfig = {};
  try {
    const res = await fetch("../swap-config.json", { cache: "no-store" });
    if (res.ok) fileConfig = await res.json();
  } catch { /* konfigurasi file opsional; pengaturan manual tetap bisa */ }
  swapConfig = {
    amm: configValue("amm", "zeles.ammAddress", fileConfig.amm || ""),
    token: configValue("token", "zeles.tokenAddress", fileConfig.token || ""),
    symbol: fileConfig.symbol || "ZUSD",
  };
  return swapConfig;
}

function parseBaseUnits(text, label) {
  const trimmed = String(text).trim();
  if (!trimmed) throw new Error(`${label} wajib diisi.`);
  return BigInt(sdk.parseZelAmount(trimmed)); // 9 desimal untuk ZEL dan ZUSD
}

function slippageBps() {
  const pct = Number.parseFloat($("swap-slippage").value);
  if (!Number.isFinite(pct) || pct < 0 || pct > 50) {
    throw new Error("Toleransi slippage harus 0–50%.");
  }
  return BigInt(Math.round(pct * 100));
}

function quoteOut(amountIn, reserveIn, reserveOut) {
  if (amountIn <= 0n || reserveIn <= 0n || reserveOut <= 0n) return 0n;
  const inWithFee = amountIn * 9970n;
  return (inWithFee * reserveOut) / (reserveIn * 10000n + inWithFee);
}

function updateSwapEstimate() {
  const el = $("swap-estimate");
  if (!poolState) {
    el.textContent = "Pool belum termuat.";
    return;
  }
  let amountIn;
  try {
    amountIn = parseBaseUnits($("swap-amount").value || "0", "Jumlah");
  } catch {
    el.textContent = "Isi jumlah yang valid untuk melihat estimasi.";
    return;
  }
  if (amountIn <= 0n) {
    el.textContent = "Estimasi terima akan tampil di sini.";
    return;
  }
  const zelIn = $("swap-direction").value === "zel-to-token";
  const reserveIn = zelIn ? poolState.reserveZel : poolState.reserveToken;
  const reserveOut = zelIn ? poolState.reserveToken : poolState.reserveZel;
  const out = quoteOut(amountIn, reserveIn, reserveOut);
  const spot = Number(reserveOut) / Number(reserveIn);
  const effective = Number(out) / Number(amountIn);
  const impact = spot > 0 ? Math.max(0, (1 - effective / spot) * 100) : 0;
  const inSymbol = zelIn ? "ZEL" : poolState.symbol;
  const outSymbol = zelIn ? poolState.symbol : "ZEL";
  el.textContent =
    `Estimasi terima: ${fmtBase(out)} ${outSymbol} · ` +
    `harga 1 ${inSymbol} ≈ ${spot.toPrecision(6)} ${outSymbol} · ` +
    `price impact ${impact.toFixed(2)}% · fee pool 0,3%`;
}

async function loadSwap() {
  if (!session || !client) return;
  try {
    const config = await loadSwapConfig();
    $("set-amm").value = config.amm;
    $("set-token").value = config.token;
    if (!sdk.isValidAddress(config.amm) || !sdk.isValidAddress(config.token)) {
      setText("swap-pool-info",
        "Pool Swap belum terkonfigurasi di jaringan ini. Isi alamat contract pool dan token di Pengaturan.");
      return;
    }
    const [pool, zelBalance, tokenBalance, lp] = await Promise.all([
      client.poolInfo(config.amm),
      client.balance(session.wallet.address),
      client.tokenBalance(config.token, session.wallet.address),
      client.viewContract(config.amm, "lp_balance", { address: session.wallet.address }),
    ]);
    const info = pool.return_json;
    if (!info) throw new Error("pool tidak menjawab");
    poolState = {
      reserveZel: BigInt(info.reserve_zel),
      reserveToken: BigInt(info.reserve_token),
      totalLp: BigInt(info.total_lp),
      symbol: info.token_symbol || config.symbol,
    };
    setText("swap-token-symbol", poolState.symbol);
    setText("swap-pool-info",
      `Pool ${shortAddr(config.amm)} · reserve ${fmtBase(poolState.reserveZel)} ZEL / ` +
      `${fmtBase(poolState.reserveToken)} ${poolState.symbol} · fee swap 0,3%`);
    setText("swap-bal-zel", zelBalance.balance_zel ?? fmtBase(zelBalance.balance_base_units));
    setText("swap-bal-token", fmtBase(tokenBalance.return_json?.balance ?? "0"));
    setText("swap-bal-lp", fmtBase(lp.return_json?.lp_balance ?? "0"));
    setText("swap-error", "");
    updateSwapEstimate();
  } catch (err) {
    setText("swap-error", `Gagal memuat pool: ${errorMessage(err)}`);
  }
}

function ensureOutcomeSuccess(result, label) {
  if (result?.outcome?.status === "failed") {
    throw new Error(`${label} gagal di chain: ${result.outcome.error || "revert"}`);
  }
  return result;
}

async function swapDeadline() {
  const health = await client.health();
  return (health.latest_height ?? 0) + 100;
}

$("btn-swap-refresh").addEventListener("click", loadSwap);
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
    if (!poolState) throw new Error("Pool belum termuat.");
    const config = await loadSwapConfig();
    const zelIn = $("swap-direction").value === "zel-to-token";
    const amountIn = parseBaseUnits($("swap-amount").value, "Jumlah");
    if (amountIn <= 0n) throw new Error("Jumlah harus lebih dari 0.");
    const reserveIn = zelIn ? poolState.reserveZel : poolState.reserveToken;
    const reserveOut = zelIn ? poolState.reserveToken : poolState.reserveZel;
    const estimated = quoteOut(amountIn, reserveIn, reserveOut);
    if (estimated <= 0n) throw new Error("Jumlah terlalu kecil untuk pool ini.");
    const minOut = (estimated * (10000n - slippageBps())) / 10000n;
    const deadlineHeight = await swapDeadline();
    let result;
    if (zelIn) {
      result = await client.swapZelForToken(
        session.wallet, config.amm, $("swap-amount").value.trim(), minOut,
        { deadlineHeight },
      );
    } else {
      setText("swap-result", "Menyetujui pool menarik token…");
      ensureOutcomeSuccess(
        await client.approveToken(session.wallet, config.token, config.amm, amountIn),
        "Approve",
      );
      result = await client.swapTokenForZel(
        session.wallet, config.amm, amountIn, minOut, { deadlineHeight },
      );
    }
    ensureOutcomeSuccess(result, "Swap");
    $("swap-result").innerHTML =
      `Swap berhasil. Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">Lihat di explorer</a>`;
    refreshDashboard();
    loadHistory();
    await loadSwap();
  } catch (err) {
    setText("swap-error", `Swap gagal: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});
$("btn-add-liquidity").addEventListener("click", async () => {
  const btn = $("btn-add-liquidity");
  btn.disabled = true;
  setText("liq-result", "");
  setText("liq-error", "");
  try {
    if (!poolState) await loadSwap();
    if (!poolState) throw new Error("Pool belum termuat.");
    const config = await loadSwapConfig();
    const zelIn = parseBaseUnits($("liq-zel").value, "ZEL ditambahkan");
    const tokenIn = parseBaseUnits($("liq-token").value, "Token ditambahkan");
    let estimatedLp = 0n;
    if (poolState.totalLp > 0n && poolState.reserveZel > 0n && poolState.reserveToken > 0n) {
      const byZel = (zelIn * poolState.totalLp) / poolState.reserveZel;
      const byToken = (tokenIn * poolState.totalLp) / poolState.reserveToken;
      estimatedLp = byZel < byToken ? byZel : byToken;
    }
    const minLp = (estimatedLp * (10000n - slippageBps())) / 10000n;
    setText("liq-result", "Menyetujui pool menarik token…");
    ensureOutcomeSuccess(
      await client.approveToken(session.wallet, config.token, config.amm, tokenIn),
      "Approve",
    );
    const result = ensureOutcomeSuccess(
      await client.addLiquidity(
        session.wallet, config.amm, $("liq-zel").value.trim(), tokenIn, minLp,
        { deadlineHeight: await swapDeadline() },
      ),
      "Tambah likuiditas",
    );
    $("liq-result").innerHTML =
      `Likuiditas ditambahkan. Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">Lihat di explorer</a>`;
    refreshDashboard();
    loadHistory();
    await loadSwap();
  } catch (err) {
    setText("liq-error", `Tambah likuiditas gagal: ${errorMessage(err)}`);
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
    if (!poolState || poolState.totalLp <= 0n) throw new Error("Pool belum termuat.");
    const config = await loadSwapConfig();
    const lpAmount = parseBaseUnits($("liq-remove").value, "LP ditarik");
    const estZel = (lpAmount * poolState.reserveZel) / poolState.totalLp;
    const estToken = (lpAmount * poolState.reserveToken) / poolState.totalLp;
    const keep = 10000n - slippageBps();
    const result = ensureOutcomeSuccess(
      await client.removeLiquidity(
        session.wallet, config.amm, lpAmount,
        (estZel * keep) / 10000n, (estToken * keep) / 10000n,
        { deadlineHeight: await swapDeadline() },
      ),
      "Tarik likuiditas",
    );
    $("liq-result").innerHTML =
      `Likuiditas ditarik. Tx <span class="mono">${escapeHtml(result.tx_id)}</span> ` +
      `<a href="${escapeHtml(explorerTxLink(result.tx_id))}" target="_blank" rel="noopener">Lihat di explorer</a>`;
    refreshDashboard();
    loadHistory();
    await loadSwap();
  } catch (err) {
    setText("liq-error", `Tarik likuiditas gagal: ${errorMessage(err)}`);
  } finally {
    btn.disabled = false;
  }
});

// --- Riwayat ---
const KIND_LABELS = {
  transfer: "Transfer",
  delegate: "Delegate",
  undelegate: "Undelegate",
  claim_reward: "Klaim reward",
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
      const direction = tx.from === me && tx.to === me ? "sendiri"
        : tx.from === me ? "keluar" : "masuk";
      const failed = record.outcome && record.outcome.status === "failed";
      return `<tr>
        <td>${escapeHtml(record.height ?? "?")}</td>
        <td>${escapeHtml(kind)}${failed ? ' <span class="badge jailed">gagal</span>' : ""}</td>
        <td>${direction}</td>
        <td>${escapeHtml(fmtBase(tx.amount))} ZEL</td>
        <td>${escapeHtml(fmtBase(record.outcome?.fee_charged ?? tx.fee))} ZEL</td>
        <td><a href="${escapeHtml(explorerTxLink(record.tx_id))}" target="_blank" rel="noopener"
          class="mono" title="${escapeHtml(record.tx_id)}">${escapeHtml(shortAddr(record.tx_id))}</a></td>
      </tr>`;
    }).join("")
      : '<tr><td colspan="6">Belum ada transaksi. Klaim faucet dulu di tab Terima.</td></tr>';
    setText("history-error", "");
  } catch (err) {
    setText("history-error", `Gagal memuat riwayat: ${errorMessage(err)}`);
  }
}
$("btn-history-refresh").addEventListener("click", loadHistory);

// --- Pengaturan ---
$("btn-save-settings").addEventListener("click", () => {
  localStorage.setItem("zeles.rpcUrl", $("set-rpc").value.trim());
  localStorage.setItem("zeles.explorerUrl", $("set-explorer").value.trim());
  localStorage.setItem("zeles.faucetUrl", $("set-faucet").value.trim());
  localStorage.setItem("zeles.ammAddress", $("set-amm").value.trim());
  localStorage.setItem("zeles.tokenAddress", $("set-token").value.trim());
  swapConfig = null;
  poolState = null;
  client = new sdk.ZelesClient(rpcUrl());
  setText("settings-feedback", "Pengaturan tersimpan.");
  refreshDashboard();
});
$("btn-switch-account").addEventListener("click", async () => {
  try {
    const accountIndex = Number.parseInt($("set-account").value, 10);
    if (!Number.isInteger(accountIndex) || accountIndex < 0) {
      throw new Error("Indeks akun harus bilangan bulat >= 0.");
    }
    session.accountIndex = accountIndex;
    session.wallet = sdk.walletFromMnemonic(session.phrase, {
      passphrase: session.passphrase,
      accountIndex,
    });
    // Simpan indeks baru ke salinan terenkripsi (kunci sudah di memori sesi).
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
      ? "Wallet ini juga memakai passphrase BIP39. Passphrase tidak ditampilkan di sini; Anda harus mengingatnya sendiri."
      : "Wallet ini tidak memakai passphrase BIP39.");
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

// --- Boot: muat SDK + WASM ---
(async function boot() {
  try {
    sdk = await import("../sdk/index.js");
    await sdk.initWasm();
  } catch (err) {
    $("screen-loading").classList.add("hidden");
    const box = $("wasm-error");
    box.textContent = "Wallet tidak dapat dimuat. Muat ulang halaman ini.";
    box.classList.remove("hidden");
    return;
  }
  show(hasStoredWallet() ? "screen-unlock" : "screen-welcome");
})();
