// ZELES Explorer — fetch langsung ke RPC node, tanpa SDK/WASM,
// supaya tetap jalan walau modul kripto belum dibangun. Semua data dari RPC
// di-escape sebelum masuk HTML (anti-XSS).

const query = new URLSearchParams(location.search);
const RPC_URL = (query.get("rpc") || localStorage.getItem("zeles.rpcUrl")
  || "http://127.0.0.1:26657").replace(/\/$/, "");
const REFRESH_MS = 5_000;
const PAGE_SIZE = 20;

const app = document.getElementById("app");
document.getElementById("rpc-url-label").textContent = RPC_URL;
const faucetNav = document.getElementById("nav-faucet");
if (faucetNav && location.hostname) faucetNav.href = `${location.protocol}//${location.hostname}:18081/`;

let refreshTimer = null;
let sdkIsValidAddress = null;
// Validasi checksum alamat memakai util non-kripto SDK bila tersedia;
// bila SDK belum disajikan, explorer tetap jalan dengan cek format saja
// dan RPC yang memutuskan.
import("../sdk/index.js")
  .then((sdk) => { if (typeof sdk.isValidAddress === "function") sdkIsValidAddress = sdk.isValidAddress; })
  .catch(() => { /* fetch mandiri tetap jalan */ });

function esc(value) {
  return String(value ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[c]));
}
function short(value, head = 10, tail = 6) {
  const s = String(value ?? "");
  return s.length > head + tail + 1 ? `${s.slice(0, head)}…${s.slice(-tail)}` : s;
}
function copyBtn(value) {
  return `<button type="button" class="secondary small" data-copy="${esc(value)}">Salin</button>`;
}
function addrLink(address) {
  if (!address) return "—";
  return `<a href="#/address/${esc(address)}" class="mono" title="${esc(address)}">${esc(short(address))}</a>${copyBtn(address)}`;
}
function txLink(txId) {
  if (!txId) return "—";
  return `<a href="#/tx/${esc(txId)}" class="mono" title="${esc(txId)}">${esc(short(txId))}</a>${copyBtn(txId)}`;
}
function fmtBase(value) {
  if (value === undefined || value === null || value === "") return "—";
  try {
    const v = BigInt(value);
    const whole = v / 1_000_000_000n;
    const frac = (v % 1_000_000_000n).toString().padStart(9, "0").replace(/0+$/, "");
    return frac ? `${whole}.${frac}` : whole.toString();
  } catch {
    return String(value);
  }
}
function fmtZel(obj, zelKey, baseKey) {
  if (obj && obj[zelKey] !== undefined && obj[zelKey] !== null) return String(obj[zelKey]);
  return fmtBase(obj?.[baseKey]);
}
function fmtTime(unixSecs) {
  if (!unixSecs) return "—";
  const d = new Date(Number(unixSecs) * 1000);
  return Number.isNaN(d.getTime()) ? String(unixSecs) : d.toLocaleString("id-ID");
}
const KIND_LABELS = {
  transfer: "Transfer",
  delegate: "Delegate",
  undelegate: "Undelegate",
  claim_reward: "Klaim reward",
  deploy_contract: "Deploy contract",
  call_contract: "Call contract",
};

async function rpcGet(path) {
  let res;
  try {
    res = await fetch(`${RPC_URL}${path}`);
  } catch {
    throw new Error("Tidak dapat terhubung ke jaringan. Coba lagi sebentar.");
  }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    throw new Error(data.error || "Permintaan ke jaringan gagal. Coba lagi sebentar.");
  }
  return data;
}
async function rpcGetOptional(path) {
  try {
    return await rpcGet(path);
  } catch {
    return null;
  }
}

function errorCard(title, err) {
  return `<section class="card"><h1>${esc(title)}</h1>
    <p class="error">${esc(err.message || err)}</p>
    <p><a href="#/">Kembali ke beranda</a></p></section>`;
}
function outcomeBadge(outcome) {
  if (!outcome) return '<span class="badge">final</span>';
  return outcome.status === "failed"
    ? '<span class="badge jailed">gagal</span>'
    : '<span class="badge active">sukses</span>';
}
function txRows(records) {
  if (!records.length) return '<tr><td colspan="7">Tidak ada transaksi.</td></tr>';
  return records.map((record) => {
    const tx = record.tx || {};
    const outcome = record.outcome;
    return `<tr>
      <td>${txLink(record.tx_id)}</td>
      <td>${esc(KIND_LABELS[tx.kind] || tx.kind || "transfer")}</td>
      <td>${addrLink(tx.from)}</td>
      <td>${addrLink(tx.to)}</td>
      <td>${esc(fmtBase(tx.amount))} ZEL</td>
      <td>${esc(fmtBase(outcome?.fee_charged ?? tx.fee))} ZEL</td>
      <td>${outcomeBadge(outcome)}${outcome?.gas_used !== undefined
        ? `<br><span class="hint">gas ${esc(outcome.gas_used)}</span>` : ""}</td>
    </tr>`;
  }).join("");
}
function txTable(records) {
  return `<div class="table-scroll"><table>
    <thead><tr><th>Tx</th><th>Jenis</th><th>Dari</th><th>Ke</th><th>Jumlah</th><th>Fee</th><th>Outcome</th></tr></thead>
    <tbody>${txRows(records)}</tbody></table></div>`;
}
function validatorsTable(validators) {
  if (!validators.length) return '<p class="hint">Belum ada validator.</p>';
  return `<div class="table-scroll"><table>
    <thead><tr><th>Validator</th><th>Total stake</th><th>Self-stake</th><th>Pending reward</th><th>Status</th></tr></thead>
    <tbody>${validators.map((v) => `<tr>
      <td>${addrLink(v.address)}</td>
      <td>${esc(fmtZel(v, "total_stake_zel", "total_stake_base_units"))} ZEL</td>
      <td>${esc(fmtBase(v.self_stake_base_units))} ZEL</td>
      <td>${esc(fmtBase(v.pending_reward_base_units))} ZEL</td>
      <td>${v.jailed ? '<span class="badge jailed">jailed</span>' : '<span class="badge active">aktif</span>'}</td>
    </tr>`).join("")}</tbody></table></div>`;
}

// --- Beranda ---
async function loadNetwork() {
  const network = await rpcGetOptional("/network");
  if (network) return network;
  // Fallback endpoint lama bila /network belum ada di node.
  const [health, validators] = await Promise.all([
    rpcGet("/health"),
    rpcGetOptional("/validators"),
  ]);
  return { ...health, validators: validators?.validators };
}
async function renderHome() {
  try {
    const [network, blocksData, validatorsData] = await Promise.all([
      loadNetwork(),
      rpcGetOptional("/blocks?limit=20"),
      rpcGetOptional("/validators"),
    ]);
    const validators = validatorsData?.validators || network.validators || [];
    const active = validators.filter((v) => !v.jailed).length;
    let totalStake = network.total_stake_zel
      ?? (network.total_stake_base_units !== undefined
        ? fmtBase(network.total_stake_base_units) : null);
    if (totalStake === null && validators.length) {
      let sum = 0n;
      for (const v of validators) {
        try { sum += BigInt(v.total_stake_base_units ?? 0); } catch { /* abaikan */ }
      }
      totalStake = fmtBase(sum);
    }
    const blocks = Array.isArray(blocksData) ? blocksData : blocksData?.blocks || [];
    const height = network.latest_height ?? network.height ?? blocks[0]?.height ?? "—";
    app.innerHTML = `
    <section class="card">
      <h1>Status jaringan</h1>
      <div class="stat-grid">
        <div class="stat"><div class="value">${esc(network.chain_id ?? "—")}</div><div class="label">Chain ID</div></div>
        <div class="stat"><div class="value">${esc(height)}</div><div class="label">Height terakhir</div></div>
        <div class="stat"><div class="value">${validators.length ? `${active}/${validators.length}` : "—"}</div><div class="label">Validator aktif / total</div></div>
        <div class="stat"><div class="value">${esc(totalStake ?? "—")} ZEL</div><div class="label">Total stake</div></div>
        <div class="stat"><div class="value">≥ 2/3</div><div class="label">Finality (stake prevote + precommit)</div></div>
      </div>
      <p class="hint">Halaman ini refresh otomatis tiap 5 detik (jeda saat tab tersembunyi).</p>
    </section>
    <section class="card">
      <h2>Block terakhir</h2>
      ${blocks.length ? `<div class="table-scroll"><table>
        <thead><tr><th>Height</th><th>Waktu</th><th>Proposer</th><th>Tx</th><th>Hash</th></tr></thead>
        <tbody>${blocks.map((b) => `<tr>
          <td><a href="#/block/${esc(b.height)}">${esc(b.height)}</a></td>
          <td>${esc(fmtTime(b.timestamp_unix ?? b.timestamp))}</td>
          <td>${b.proposer ? addrLink(b.proposer) : "—"}</td>
          <td>${esc(b.tx_count ?? b.tx_ids?.length ?? b.transactions?.length ?? 0)}</td>
          <td><span class="mono" title="${esc(b.hash)}">${esc(short(b.hash))}</span>${b.hash ? copyBtn(b.hash) : ""}</td>
        </tr>`).join("")}</tbody></table></div>`
      : '<p class="hint">Data block belum tersedia.</p>'}
    </section>
    <section class="card">
      <h2>Validator</h2>
      ${validatorsTable(validators)}
      <p><a href="#/validators">Lihat semua validator</a> · <a href="../wallet/">Buka wallet</a></p>
    </section>`;
  } catch (err) {
    app.innerHTML = errorCard("Gagal memuat jaringan", err);
  }
}

// --- Block ---
async function renderBlock(height) {
  try {
    const block = await rpcGet(`/block/${encodeURIComponent(height)}`);
    let records = block.tx_records || [];
    if (!records.length && Array.isArray(block.transactions)) {
      records = block.transactions.map((tx, i) => ({
        tx_id: block.tx_ids?.[i], height: block.height, tx, outcome: null,
      }));
    }
    app.innerHTML = `
    <section class="card">
      <h1>Block ${esc(block.height)}</h1>
      <div class="table-scroll"><table class="kv">
        <tr><th>Hash</th><td class="mono">${esc(block.hash)} ${block.hash ? copyBtn(block.hash) : ""}</td></tr>
        <tr><th>Hash sebelumnya</th><td class="mono">${esc(block.prev_hash ?? "—")}</td></tr>
        <tr><th>Waktu</th><td>${esc(fmtTime(block.timestamp_unix ?? block.timestamp))}</td></tr>
        <tr><th>Proposer</th><td>${block.proposer ? addrLink(block.proposer) : "—"}</td></tr>
        <tr><th>Round</th><td>${esc(block.round ?? "—")}</td></tr>
        <tr><th>State root</th><td class="mono">${esc(block.state_root ?? "—")}</td></tr>
        <tr><th>Jumlah tx</th><td>${esc(block.tx_ids?.length ?? records.length)}</td></tr>
        <tr><th>Precommit</th><td>${esc(block.precommits?.length ?? "—")} vote</td></tr>
      </table></div>
      <p>
        ${Number(block.height) > 0 ? `<a href="#/block/${Number(block.height) - 1}">← Block sebelumnya</a> ·` : ""}
        <a href="#/block/${Number(block.height) + 1}">Block berikutnya →</a>
      </p>
    </section>
    <section class="card">
      <h2>Transaksi di block ini</h2>
      ${txTable(records)}
    </section>`;
  } catch (err) {
    app.innerHTML = errorCard(`Block ${height} tidak ditemukan`, err);
  }
}

// --- Transaksi ---
function hexToTextMaybe(hex) {
  if (!hex || typeof hex !== "string" || hex.length % 2 !== 0) return null;
  try {
    const bytes = new Uint8Array(hex.length / 2);
    for (let i = 0; i < bytes.length; i++) {
      bytes[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
    }
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    return /^[\x20-\x7e\s]*$/.test(text) ? text : null;
  } catch {
    return null;
  }
}
async function renderTx(txId) {
  try {
    const record = await rpcGet(`/tx/${encodeURIComponent(txId)}`);
    const tx = record.tx || {};
    const outcome = record.outcome || null;
    const returnText = outcome?.return_value ? hexToTextMaybe(outcome.return_value) : null;
    app.innerHTML = `
    <section class="card">
      <h1>Transaksi</h1>
      <p class="mono">${esc(record.tx_id || txId)} ${copyBtn(record.tx_id || txId)}</p>
      <div class="table-scroll"><table class="kv">
        <tr><th>Status</th><td>${outcomeBadge(outcome)}</td></tr>
        <tr><th>Block</th><td>${record.height !== undefined
          ? `<a href="#/block/${esc(record.height)}">${esc(record.height)}</a>` : "—"}</td></tr>
        <tr><th>Block hash</th><td class="mono">${esc(record.block_hash ?? "—")}</td></tr>
        <tr><th>Chain ID</th><td>${esc(tx.chain_id ?? "—")}</td></tr>
        <tr><th>Jenis</th><td>${esc(KIND_LABELS[tx.kind] || tx.kind || "transfer")}</td></tr>
        <tr><th>Dari</th><td>${addrLink(tx.from)}</td></tr>
        <tr><th>Ke</th><td>${addrLink(tx.to)}</td></tr>
        <tr><th>Jumlah / lampiran</th><td>${esc(fmtBase(tx.amount))} ZEL</td></tr>
        <tr><th>Fee (batas)</th><td>${esc(fmtBase(tx.fee))} ZEL</td></tr>
        <tr><th>Nonce</th><td>${esc(tx.nonce ?? "—")}</td></tr>
        ${tx.method ? `<tr><th>Method contract</th><td class="mono">${esc(tx.method)}</td></tr>` : ""}
        ${tx.gas_limit ? `<tr><th>Gas limit</th><td>${esc(tx.gas_limit)}</td></tr>` : ""}
      </table></div>
      <details>
        <summary>Public key &amp; signature (ML-DSA-44, panjang)</summary>
        <p class="hint">Public key</p><pre class="out">${esc(tx.public_key ?? "—")}</pre>
        <p class="hint">Signature</p><pre class="out">${esc(tx.signature ?? "—")}</pre>
        ${tx.contract_code ? `<p class="hint">Kode contract (hex, ${esc(tx.contract_code.length / 2)} byte)</p><pre class="out">${esc(short(tx.contract_code, 256, 0))}…</pre>` : ""}
        ${tx.contract_args ? `<p class="hint">Argumen contract (hex)</p><pre class="out">${esc(tx.contract_args)}</pre>` : ""}
      </details>
    </section>
    ${outcome ? `<section class="card">
      <h2>Outcome</h2>
      <div class="table-scroll"><table class="kv">
        <tr><th>Status</th><td>${outcomeBadge(outcome)} ${esc(outcome.status ?? "")}</td></tr>
        <tr><th>Gas terpakai</th><td>${esc(outcome.gas_used ?? "—")}</td></tr>
        <tr><th>Fee terpotong</th><td>${esc(fmtBase(outcome.fee_charged))} ZEL</td></tr>
        ${outcome.contract_address ? `<tr><th>Alamat contract</th><td>${addrLink(outcome.contract_address)}</td></tr>` : ""}
        ${outcome.error ? `<tr><th>Error</th><td class="error">${esc(outcome.error)}</td></tr>` : ""}
      </table></div>
      ${outcome.return_value ? `<h3>Return value</h3>
        ${returnText ? `<pre class="out">${esc(returnText)}</pre>` : ""}
        <details><summary>Return value (hex)</summary><pre class="out">${esc(outcome.return_value)}</pre></details>` : ""}
      ${outcome.logs?.length ? `<h3>Logs</h3><pre class="out">${esc(outcome.logs.join("\n"))}</pre>` : ""}
      ${outcome.events?.length ? `<h3>Events</h3><pre class="out">${esc(outcome.events.join("\n"))}</pre>` : ""}
    </section>` : ""}`;
  } catch (err) {
    app.innerHTML = errorCard("Transaksi tidak ditemukan", err);
  }
}

// --- Alamat ---
async function renderAddress(address, offset) {
  try {
    const [info, staking, contract, txsData] = await Promise.all([
      rpcGetOptional(`/address/${encodeURIComponent(address)}`),
      rpcGetOptional(`/staking/${encodeURIComponent(address)}`),
      rpcGetOptional(`/contract/${encodeURIComponent(address)}`),
      rpcGetOptional(`/address/${encodeURIComponent(address)}/txs?limit=${PAGE_SIZE}&offset=${offset}`),
    ]);
    if (!info && !staking && !contract && !txsData) {
      throw new Error("Alamat tidak ditemukan.");
    }
    const balance = info ? fmtZel(info, "balance_zel", "balance_base_units") : "—";
    const isContract = Boolean(info?.is_contract || contract);
    const contractInfo = contract || info?.contract || info?.contract_info || null;
    const stakingInfo = staking || info?.staking || null;
    const records = txsData?.transactions || [];
    const total = txsData?.total ?? records.length;
    app.innerHTML = `
    <section class="card">
      <h1>${isContract ? "Contract" : "Alamat"}</h1>
      <p class="mono">${esc(address)} ${copyBtn(address)}</p>
      <div class="balance-big">${esc(balance)} ZEL</div>
      <div class="table-scroll"><table class="kv">
        <tr><th>Nonce</th><td>${esc(info?.nonce ?? "—")}</td></tr>
        <tr><th>Contract?</th><td>${isContract ? "ya" : "tidak"}</td></tr>
        ${stakingInfo?.is_validator ? `<tr><th>Validator?</th><td>ya${stakingInfo.jailed ? ' <span class="badge jailed">jailed</span>' : ' <span class="badge active">aktif</span>'}
          · self-stake ${esc(fmtBase(stakingInfo.self_stake_base_units))} ZEL</td></tr>` : ""}
      </table></div>
      <p><a href="../wallet/">Buka wallet</a></p>
    </section>
    ${contractInfo ? `<section class="card">
      <h2>Info contract</h2>
      <div class="table-scroll"><table class="kv">
        <tr><th>Code hash</th><td class="mono">${esc(contractInfo.code_hash ?? "—")}</td></tr>
        <tr><th>Ukuran kode</th><td>${esc(contractInfo.code_size_bytes ?? "—")} byte</td></tr>
        <tr><th>Deployer</th><td>${addrLink(contractInfo.deployer)}</td></tr>
        <tr><th>Dibuat di height</th><td>${contractInfo.created_height !== undefined
          ? `<a href="#/block/${esc(contractInfo.created_height)}">${esc(contractInfo.created_height)}</a>` : "—"}</td></tr>
        <tr><th>Storage deposit</th><td>${esc(fmtBase(contractInfo.storage_deposit_base_units))} ZEL</td></tr>
        <tr><th>Storage</th><td>${esc(contractInfo.storage_entries ?? "—")} entri · ${esc(contractInfo.storage_bytes ?? "—")} byte</td></tr>
        <tr><th>Immutable</th><td>${contractInfo.immutable ? "ya" : "—"}</td></tr>
      </table></div>
    </section>` : ""}
    ${stakingInfo ? `<section class="card">
      <h2>Staking</h2>
      <p>Pending reward: <strong>${esc(fmtZel(stakingInfo, "pending_reward_zel", "pending_reward_base_units"))} ZEL</strong></p>
      ${stakingInfo.delegations?.length ? `<h3>Delegasi keluar</h3>
        <div class="table-scroll"><table><thead><tr><th>Validator</th><th>Jumlah</th><th>Pending reward</th></tr></thead>
        <tbody>${stakingInfo.delegations.map((d) => `<tr>
          <td>${addrLink(d.validator)}</td>
          <td>${esc(fmtZel(d, "amount_zel", "amount"))} ZEL</td>
          <td>${esc(fmtZel(d, "pending_reward_zel", "pending_reward"))} ZEL</td>
        </tr>`).join("")}</tbody></table></div>` : '<p class="hint">Tidak ada delegasi keluar.</p>'}
      ${stakingInfo.unbonding?.length ? `<h3>Unbonding</h3>
        <div class="table-scroll"><table><thead><tr><th>Validator</th><th>Jumlah</th><th>Lepas pada</th></tr></thead>
        <tbody>${stakingInfo.unbonding.map((u) => `<tr>
          <td>${addrLink(u.validator)}</td>
          <td>${esc(fmtZel(u, "amount_zel", "amount"))} ZEL</td>
          <td>${esc(fmtTime(u.release_unix))}</td>
        </tr>`).join("")}</tbody></table></div>` : ""}
    </section>` : ""}
    <section class="card">
      <h2>Riwayat transaksi (${esc(total)})</h2>
      ${records.length ? `<div class="table-scroll"><table>
        <thead><tr><th>Height</th><th>Tx</th><th>Jenis</th><th>Dari</th><th>Ke</th><th>Jumlah</th><th>Fee</th><th>Outcome</th></tr></thead>
        <tbody>${records.map((record) => {
          const tx = record.tx || {};
          return `<tr>
            <td><a href="#/block/${esc(record.height)}">${esc(record.height ?? "—")}</a></td>
            <td>${txLink(record.tx_id)}</td>
            <td>${esc(KIND_LABELS[tx.kind] || tx.kind || "transfer")}</td>
            <td>${addrLink(tx.from)}</td>
            <td>${addrLink(tx.to)}</td>
            <td>${esc(fmtBase(tx.amount))} ZEL</td>
            <td>${esc(fmtBase(record.outcome?.fee_charged ?? tx.fee))} ZEL</td>
            <td>${outcomeBadge(record.outcome)}</td>
          </tr>`;
        }).join("")}</tbody></table></div>`
      : '<p class="hint">Belum ada transaksi untuk alamat ini.</p>'}
      <p>
        ${offset > 0 ? `<a href="#/address/${esc(address)}?offset=${Math.max(0, offset - PAGE_SIZE)}">← Lebih baru</a>` : ""}
        ${offset + PAGE_SIZE < total ? ` <a href="#/address/${esc(address)}?offset=${offset + PAGE_SIZE}">Lebih lama →</a>` : ""}
      </p>
    </section>`;
  } catch (err) {
    app.innerHTML = errorCard("Alamat tidak ditemukan", err);
  }
}

// --- Validator ---
async function renderValidators() {
  try {
    const data = await rpcGet("/validators");
    const validators = data.validators || [];
    app.innerHTML = `
    <section class="card">
      <h1>Validator</h1>
      <p class="hint">Chain ${esc(data.chain_id ?? "—")} · height ${esc(data.latest_height ?? "—")} ·
        finality butuh ≥2/3 stake prevote + precommit. Validator jailed tidak ikut consensus
        sampai masa jail selesai.</p>
      ${validatorsTable(validators)}
    </section>`;
  } catch (err) {
    app.innerHTML = errorCard("Gagal memuat validator", err);
  }
}

// --- Routing & pencarian ---
function stopRefresh() {
  clearInterval(refreshTimer);
  refreshTimer = null;
}
function route() {
  stopRefresh();
  const hash = location.hash.replace(/^#/, "") || "/";
  const [path, queryString] = hash.split("?");
  const parts = path.split("/").filter(Boolean);
  const params = new URLSearchParams(queryString || "");
  if (parts.length === 0) {
    renderHome();
    refreshTimer = setInterval(() => {
      if (!document.hidden && (location.hash === "" || location.hash === "#/")) {
        renderHome();
      }
    }, REFRESH_MS);
  } else if (parts[0] === "block" && parts[1] !== undefined) {
    renderBlock(parts[1]);
  } else if (parts[0] === "tx" && parts[1]) {
    renderTx(parts[1]);
  } else if (parts[0] === "address" && parts[1]) {
    renderAddress(decodeURIComponent(parts[1]),
      Math.max(0, Number.parseInt(params.get("offset"), 10) || 0));
  } else if (parts[0] === "validators") {
    renderValidators();
  } else {
    app.innerHTML = errorCard("Halaman tidak dikenal",
      new Error("Periksa kembali tautan yang Anda buka."));
  }
  window.scrollTo(0, 0);
}
window.addEventListener("hashchange", route);

document.getElementById("search-form").addEventListener("submit", (event) => {
  event.preventDefault();
  const input = document.getElementById("search-input").value.trim();
  const errorEl = document.getElementById("search-error");
  errorEl.textContent = "";
  if (/^\d+$/.test(input)) {
    location.hash = `#/block/${input}`;
  } else if (/^[0-9a-fA-F]{64}$/.test(input)) {
    location.hash = `#/tx/${input.toLowerCase()}`;
  } else if (input.startsWith("zel")) {
    const formatOk = /^zel[0-9a-f]{68}$/.test(input);
    const checksumOk = sdkIsValidAddress ? sdkIsValidAddress(input) : null;
    if (!formatOk) {
      errorEl.textContent = "Alamat ZELES harus zel + 68 karakter hex kecil.";
    } else if (checksumOk === false) {
      errorEl.textContent = "Checksum alamat tidak cocok — periksa lagi alamatnya.";
    } else {
      location.hash = `#/address/${input}`;
    }
  } else {
    errorEl.textContent =
      "Tidak dikenali. Masukkan height block (angka), tx id (64 hex), atau alamat zel…";
  }
});

document.addEventListener("click", async (event) => {
  const btn = event.target.closest("[data-copy]");
  if (!btn) return;
  try {
    await navigator.clipboard.writeText(btn.dataset.copy);
    const old = btn.textContent;
    btn.textContent = "Tersalin";
    setTimeout(() => { btn.textContent = old; }, 1200);
  } catch {
    btn.textContent = "Gagal menyalin";
  }
});

route();
