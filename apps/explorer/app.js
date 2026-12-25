// ZELES Explorer — reads directly from the RPC node. All RPC data is
// escaped before entering HTML.

const query = new URLSearchParams(location.search);
const DEPLOY_CONFIG = window.ZELES_CONFIG || {};
const RPC_URL = (query.get("rpc") || localStorage.getItem("zeles.rpcUrl")
  || DEPLOY_CONFIG.rpcUrl || "http://127.0.0.1:26657").replace(/\/$/, "");
const REFRESH_MS = 5_000;
const PAGE_SIZE = 20;

const app = document.getElementById("app");
const faucetNav = document.getElementById("nav-faucet");
if (faucetNav) {
  faucetNav.href = DEPLOY_CONFIG.faucetUrl
    ? `${DEPLOY_CONFIG.faucetUrl.replace(/\/$/, "")}/`
    : (location.hostname ? `${location.protocol}//${location.hostname}:18081/` : faucetNav.href);
}
document.getElementById("theme-btn")?.addEventListener("click", () => {
  const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
  document.documentElement.dataset.theme = next;
  try { localStorage.setItem("zeles.theme", next); } catch { /* private mode */ }
});

let refreshTimer = null;
let sdkIsValidAddress = null;
import("../sdk/index.js")
  .then((sdk) => { if (typeof sdk.isValidAddress === "function") sdkIsValidAddress = sdk.isValidAddress; })
  .catch(() => { /* format check still works without the SDK */ });

// ---------- formatting ----------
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
  return `<button type="button" class="copy-btn" data-copy="${esc(value)}" title="Copy">Copy</button>`;
}
function addrLink(address, full = false) {
  if (!address) return "—";
  const label = full ? address : short(address);
  return `<a href="#/address/${esc(address)}" class="mono" title="${esc(address)}">${esc(label)}</a>${copyBtn(address)}`;
}
function txLink(txId) {
  if (!txId) return "—";
  return `<a href="#/tx/${esc(txId)}" class="mono" title="${esc(txId)}">${esc(short(txId))}</a>${copyBtn(txId)}`;
}
function groupThousands(intPart) {
  return intPart.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}
function fmtBase(value) {
  if (value === undefined || value === null || value === "") return "—";
  try {
    const v = BigInt(value);
    const whole = groupThousands((v / 1_000_000_000n).toString());
    const frac = (v % 1_000_000_000n).toString().padStart(9, "0").replace(/0+$/, "");
    return frac ? `${whole}.${frac}` : whole;
  } catch {
    return String(value);
  }
}
function fmtZel(obj, zelKey, baseKey) {
  if (obj && obj[zelKey] !== undefined && obj[zelKey] !== null) {
    const [whole, frac] = String(obj[zelKey]).split(".");
    return frac ? `${groupThousands(whole)}.${frac}` : groupThousands(whole);
  }
  return fmtBase(obj?.[baseKey]);
}
function fmtInt(value) {
  const n = Number(value);
  return Number.isFinite(n) ? n.toLocaleString("en-US") : String(value ?? "—");
}
function fmtTime(unixSecs) {
  if (!unixSecs) return "—";
  const d = new Date(Number(unixSecs) * 1000);
  return Number.isNaN(d.getTime()) ? String(unixSecs)
    : d.toLocaleString("en-US", { dateStyle: "medium", timeStyle: "medium" });
}
function relTime(unixSecs) {
  if (!unixSecs) return "—";
  const secs = Math.max(0, Math.floor(Date.now() / 1000) - Number(unixSecs));
  if (secs < 5) return "just now";
  if (secs < 60) return `${secs}s ago`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m ago`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h ago`;
  return `${Math.floor(secs / 86400)}d ago`;
}
const KIND_LABELS = {
  transfer: "Transfer",
  delegate: "Delegate",
  undelegate: "Undelegate",
  claim_reward: "Claim reward",
  deploy_contract: "Deploy contract",
  call_contract: "Call contract",
};
function kindLabel(tx) {
  return KIND_LABELS[tx?.kind] || tx?.kind || "Transfer";
}

// ---------- RPC ----------
async function rpcGet(path) {
  let res;
  try {
    res = await fetch(`${RPC_URL}${path}`);
  } catch {
    throw new Error("Unable to connect to the network. Please try again shortly.");
  }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || "Network request failed. Please try again shortly.");
  return data;
}
async function rpcGetOptional(path) {
  try { return await rpcGet(path); } catch { return null; }
}

// ---------- shared fragments ----------
function errorCard(title, err) {
  return `<section class="card"><h1>${esc(title)}</h1>
    <p class="error">${esc(err.message || err)}</p>
    <p style="margin-top:14px"><a href="#/">Back to explorer home</a></p></section>`;
}
function outcomeBadge(outcome) {
  if (!outcome) return '<span class="badge success">Final</span>';
  return outcome.status === "failed"
    ? '<span class="badge failed">Failed</span>'
    : '<span class="badge success">Success</span>';
}
function txTable(records, { showHeight = true } = {}) {
  if (!records.length) return '<div class="empty">No transactions yet.</div>';
  return `<div class="table-scroll"><table>
    <thead><tr><th>Transaction</th><th>Type</th>${showHeight ? "<th>Block</th>" : ""}
      <th>From</th><th>To</th><th class="r">Amount</th><th class="r">Fee</th><th>Status</th></tr></thead>
    <tbody>${records.map((record) => {
      const tx = record.tx || {};
      const outcome = record.outcome;
      return `<tr>
        <td>${txLink(record.tx_id)}</td>
        <td><span class="type-tag">${esc(kindLabel(tx))}</span></td>
        ${showHeight ? `<td><a class="num" href="#/block/${esc(record.height)}">${esc(fmtInt(record.height))}</a></td>` : ""}
        <td>${addrLink(tx.from)}</td>
        <td>${addrLink(tx.to)}</td>
        <td class="r num">${esc(fmtBase(tx.amount))} ZEL</td>
        <td class="r num">${esc(fmtBase(outcome?.fee_charged ?? tx.fee))} ZEL</td>
        <td>${outcomeBadge(outcome)}</td>
      </tr>`;
    }).join("")}</tbody></table></div>`;
}
function blockTable(blocks) {
  if (!blocks.length) return '<div class="empty">No blocks yet.</div>';
  return `<div class="table-scroll"><table>
    <thead><tr><th>Block</th><th>Age</th><th>Proposer</th><th class="r">Txs</th><th>Hash</th><th>Status</th></tr></thead>
    <tbody>${blocks.map((b) => `<tr>
      <td><a class="num" href="#/block/${esc(b.height)}">${esc(fmtInt(b.height))}</a></td>
      <td title="${esc(fmtTime(b.timestamp_unix ?? b.timestamp))}">${esc(relTime(b.timestamp_unix ?? b.timestamp))}</td>
      <td>${b.proposer ? addrLink(b.proposer) : "—"}</td>
      <td class="r num">${esc(b.tx_count ?? b.tx_ids?.length ?? b.transactions?.length ?? 0)}</td>
      <td><span class="mono" title="${esc(b.hash)}">${esc(short(b.hash))}</span>${b.hash ? copyBtn(b.hash) : ""}</td>
      <td><span class="badge success">Final</span></td>
    </tr>`).join("")}</tbody></table></div>`;
}
function validatorsTable(validators) {
  if (!validators.length) return '<div class="empty">No validators yet.</div>';
  let total = 0n;
  for (const v of validators) {
    try { total += BigInt(v.total_stake_base_units ?? 0); } catch { /* ignore */ }
  }
  const sorted = [...validators].sort((a, b) => {
    const x = BigInt(a.total_stake_base_units ?? 0);
    const y = BigInt(b.total_stake_base_units ?? 0);
    return x === y ? 0 : x > y ? -1 : 1;
  });
  return `<div class="table-scroll"><table>
    <thead><tr><th>#</th><th>Validator</th><th class="r">Total stake</th><th class="r">Voting power</th>
      <th class="r">Self-stake</th><th class="r">Pending reward</th><th class="r">Missed</th><th>Status</th></tr></thead>
    <tbody>${sorted.map((v, i) => {
      let power = "—";
      try {
        if (total > 0n) power = `${(Number(BigInt(v.total_stake_base_units ?? 0) * 10000n / total) / 100).toFixed(2)}%`;
      } catch { /* ignore */ }
      return `<tr>
        <td class="num">${i + 1}</td>
        <td>${addrLink(v.address)}</td>
        <td class="r num">${esc(fmtZel(v, "total_stake_zel", "total_stake_base_units"))} ZEL</td>
        <td class="r num">${esc(power)}</td>
        <td class="r num">${esc(fmtBase(v.self_stake_base_units))} ZEL</td>
        <td class="r num">${esc(fmtBase(v.pending_reward_base_units))} ZEL</td>
        <td class="r num">${esc(fmtInt(v.missed_blocks ?? 0))}</td>
        <td>${v.jailed ? '<span class="badge jailed">Jailed</span>' : '<span class="badge active">Active</span>'}</td>
      </tr>`;
    }).join("")}</tbody></table></div>`;
}
function pager({ offset, hasMore, base, total = null }) {
  const from = offset + 1;
  return `<div class="pager">
    <span class="hint" style="margin:0">${total !== null
      ? `Showing from ${fmtInt(from)} of ${fmtInt(total)}`
      : `Page starting at ${fmtInt(from)}`}</span>
    <span class="spacer"></span>
    ${offset > 0 ? `<a href="${base}?offset=${Math.max(0, offset - PAGE_SIZE)}">← Newer</a>` : ""}
    ${hasMore ? `<a href="${base}?offset=${offset + PAGE_SIZE}">Older →</a>` : ""}
  </div>`;
}

// ---------- home ----------
async function loadNetwork() {
  const network = await rpcGetOptional("/network");
  if (network) return network;
  const [health, validators] = await Promise.all([
    rpcGet("/health"),
    rpcGetOptional("/validators"),
  ]);
  return { ...health, validators: validators?.validators };
}
async function renderHome() {
  try {
    const [network, blocksData, txsData, validatorsData] = await Promise.all([
      loadNetwork(),
      rpcGetOptional(`/blocks?limit=${PAGE_SIZE}`),
      rpcGetOptional(`/txs?limit=${PAGE_SIZE}`),
      rpcGetOptional("/validators"),
    ]);
    const validators = validatorsData?.validators || network.validators || [];
    const active = network.validators_active
      ?? validators.filter((v) => !v.jailed).length;
    const totalValidators = network.validators_total ?? validators.length;
    const blocks = Array.isArray(blocksData) ? blocksData : blocksData?.blocks || [];
    const txs = txsData?.transactions || [];
    const height = network.latest_height ?? network.height ?? blocks[0]?.height ?? "—";
    const chainLabel = document.getElementById("chain-id-label");
    if (chainLabel && network.chain_id) chainLabel.textContent = network.chain_id;
    app.innerHTML = `
    <div class="stat-strip" aria-label="Network statistics">
      <div class="stat"><div class="value">${esc(fmtInt(height))}</div><div class="label">Block height</div></div>
      <div class="stat"><div class="value">${esc(active)}/${esc(totalValidators)}</div><div class="label">Active validators</div></div>
      <div class="stat"><div class="value">${esc(fmtZel(network, "total_stake_zel", "total_stake_base_units"))} ZEL</div><div class="label">Total stake</div></div>
      <div class="stat"><div class="value">1,000,000,000 ZEL</div><div class="label">Total supply</div></div>
      <div class="stat"><div class="value">≥ 2/3 stake</div><div class="label">Finality</div></div>
    </div>
    <p class="hint" style="margin:-6px 0 16px"><span class="live-dot" aria-hidden="true"></span>Live · updates every 5 seconds</p>
    <div class="two-col">
      <section class="card flush">
        <div class="card-head"><h2>Latest blocks</h2><a href="#/blocks">View all →</a></div>
        <div style="height:14px"></div>
        ${blockTable(blocks.slice(0, 10))}
      </section>
      <section class="card flush">
        <div class="card-head"><h2>Latest transactions</h2><a href="#/txs">View all →</a></div>
        <div style="height:14px"></div>
        ${txs.length ? txTable(txs.slice(0, 10)) : '<div class="empty">No transactions yet. Claim from the faucet to create the first one.</div>'}
      </section>
    </div>
    <section class="card flush" style="margin-top:16px">
      <div class="card-head"><h2>Validators</h2><a href="#/validators">View all →</a></div>
      <div style="height:14px"></div>
      ${validatorsTable(validators)}
    </section>`;
  } catch (err) {
    app.innerHTML = errorCard("Failed to load network", err);
  }
}

// ---------- list pages ----------
async function renderBlocks(offset) {
  try {
    const network = await loadNetwork();
    const latest = Number(network.latest_height ?? network.height ?? 0);
    const before = offset > 0 ? Math.max(0, latest - offset + 1) : null;
    const data = await rpcGet(`/blocks?limit=${PAGE_SIZE}${before !== null ? `&before=${before}` : ""}`);
    const blocks = data.blocks || [];
    const hasMore = blocks.length === PAGE_SIZE
      && Number(blocks[blocks.length - 1]?.height ?? 0) > 0;
    app.innerHTML = `
    <div class="page-head"><p class="crumb"><a href="#/">Explorer</a> / Blocks</p>
      <h1>Blocks</h1><p class="hint">Latest height ${esc(fmtInt(latest))} · finality at ≥ 2/3 of stake</p></div>
    <section class="card flush">${blockTable(blocks)}
      ${pager({ offset, hasMore, base: "#/blocks" })}</section>`;
  } catch (err) {
    app.innerHTML = errorCard("Failed to load blocks", err);
  }
}
async function renderTxs(offset) {
  try {
    const data = await rpcGet(`/txs?limit=${PAGE_SIZE}&offset=${offset}`);
    const txs = data.transactions || [];
    app.innerHTML = `
    <div class="page-head"><p class="crumb"><a href="#/">Explorer</a> / Transactions</p>
      <h1>Transactions</h1><p class="hint">Latest height ${esc(fmtInt(data.latest_height))}</p></div>
    <section class="card flush">${txTable(txs)}
      ${pager({ offset, hasMore: Boolean(data.has_more), base: "#/txs" })}</section>`;
  } catch (err) {
    app.innerHTML = errorCard("Failed to load transactions", err);
  }
}

// ---------- block detail ----------
async function renderBlock(height) {
  try {
    const block = await rpcGet(`/block/${encodeURIComponent(height)}`);
    let records = block.tx_records || [];
    if (!records.length && Array.isArray(block.transactions)) {
      records = block.transactions.map((tx, i) => ({
        tx_id: block.tx_ids?.[i], height: block.height, tx, outcome: null,
      }));
    }
    const ts = block.timestamp_unix ?? block.timestamp;
    app.innerHTML = `
    <div class="page-head"><p class="crumb"><a href="#/">Explorer</a> / <a href="#/blocks">Blocks</a> / ${esc(fmtInt(block.height))}</p>
      <h1>Block ${esc(fmtInt(block.height))} <span class="badge success">Final</span></h1>
      <p class="id">${esc(block.hash ?? "")} ${block.hash ? copyBtn(block.hash) : ""}</p></div>
    <section class="card flush"><div class="table-scroll"><table class="kv">
      <tr><th>Height</th><td class="num">${esc(fmtInt(block.height))}</td></tr>
      <tr><th>Timestamp</th><td>${esc(fmtTime(ts))} <span class="hint">(${esc(relTime(ts))})</span></td></tr>
      <tr><th>Proposer</th><td>${block.proposer ? addrLink(block.proposer, true) : "—"}</td></tr>
      <tr><th>Transactions</th><td class="num">${esc(block.tx_ids?.length ?? records.length)}</td></tr>
      <tr><th>Round</th><td class="num">${esc(block.round ?? "—")}</td></tr>
      <tr><th>Precommit votes</th><td class="num">${esc(block.precommits?.length ?? block.precommit_count ?? "—")}</td></tr>
      <tr><th>Previous hash</th><td class="mono">${Number(block.height) > 0
        ? `<a href="#/block/${Number(block.height) - 1}">${esc(block.prev_hash ?? "—")}</a>` : esc(block.prev_hash ?? "—")}
        ${block.prev_hash ? copyBtn(block.prev_hash) : ""}</td></tr>
      <tr><th>State root</th><td class="mono">${esc(block.state_root ?? "—")} ${block.state_root ? copyBtn(block.state_root) : ""}</td></tr>
    </table></div>
    <div class="pager">
      ${Number(block.height) > 0 ? `<a href="#/block/${Number(block.height) - 1}">← Previous block</a>` : "<span></span>"}
      <span class="spacer"></span>
      <a href="#/block/${Number(block.height) + 1}">Next block →</a>
    </div></section>
    <section class="card flush" style="margin-top:16px">
      <div class="card-head"><h2>Transactions</h2><span class="hint">${esc(records.length)} in this block</span></div>
      <div style="height:14px"></div>
      ${txTable(records, { showHeight: false })}
    </section>`;
  } catch (err) {
    app.innerHTML = errorCard(`Block ${height} not found`, err);
  }
}

// ---------- transaction detail ----------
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
    <div class="page-head"><p class="crumb"><a href="#/">Explorer</a> / <a href="#/txs">Transactions</a></p>
      <h1>Transaction ${outcomeBadge(outcome)}</h1>
      <p class="id">${esc(record.tx_id || txId)} ${copyBtn(record.tx_id || txId)}</p></div>
    <section class="card flush"><div class="table-scroll"><table class="kv">
      <tr><th>Status</th><td>${outcomeBadge(outcome)}${outcome?.status ? ` <span class="hint">${esc(outcome.status)}</span>` : ""}</td></tr>
      <tr><th>Block</th><td>${record.height !== undefined
        ? `<a class="num" href="#/block/${esc(record.height)}">${esc(fmtInt(record.height))}</a>` : "—"}</td></tr>
      <tr><th>Block hash</th><td class="mono">${esc(record.block_hash ?? "—")} ${record.block_hash ? copyBtn(record.block_hash) : ""}</td></tr>
      <tr><th>Type</th><td><span class="type-tag">${esc(kindLabel(tx))}</span></td></tr>
      <tr><th>From</th><td>${addrLink(tx.from, true)}</td></tr>
      <tr><th>To</th><td>${addrLink(tx.to, true)}</td></tr>
      <tr><th>Amount</th><td class="num">${esc(fmtBase(tx.amount))} ZEL</td></tr>
      <tr><th>Fee charged</th><td class="num">${esc(fmtBase(outcome?.fee_charged ?? tx.fee))} ZEL</td></tr>
      <tr><th>Fee limit</th><td class="num">${esc(fmtBase(tx.fee))} ZEL</td></tr>
      <tr><th>Nonce</th><td class="num">${esc(tx.nonce ?? "—")}</td></tr>
      <tr><th>Chain ID</th><td class="mono">${esc(tx.chain_id ?? "—")}</td></tr>
      ${tx.method ? `<tr><th>Contract method</th><td class="mono">${esc(tx.method)}</td></tr>` : ""}
      ${tx.gas_limit ? `<tr><th>Gas limit</th><td class="num">${esc(fmtInt(tx.gas_limit))}</td></tr>` : ""}
      ${outcome?.gas_used !== undefined ? `<tr><th>Gas used</th><td class="num">${esc(fmtInt(outcome.gas_used))}</td></tr>` : ""}
      ${outcome?.contract_address ? `<tr><th>Contract created</th><td>${addrLink(outcome.contract_address, true)}</td></tr>` : ""}
      ${outcome?.error ? `<tr><th>Error</th><td class="error" style="margin:0">${esc(outcome.error)}</td></tr>` : ""}
    </table></div></section>
    ${outcome?.return_value || outcome?.logs?.length || outcome?.events?.length ? `
    <section class="card" style="margin-top:16px">
      <h2>Contract outcome</h2>
      ${outcome.return_value ? `<h3>Return value</h3>
        ${returnText ? `<pre class="out">${esc(returnText)}</pre>` : ""}
        <details><summary>Return value (hex)</summary><pre class="out">${esc(outcome.return_value)}</pre></details>` : ""}
      ${outcome.logs?.length ? `<h3>Logs</h3><pre class="out">${esc(outcome.logs.join("\n"))}</pre>` : ""}
      ${outcome.events?.length ? `<h3>Events</h3><pre class="out">${esc(outcome.events.join("\n"))}</pre>` : ""}
    </section>` : ""}
    <section class="card" style="margin-top:16px">
      <h2>Signature</h2>
      <p class="hint">ML-DSA-44 post-quantum signature, verified by every validator.</p>
      <details><summary>Public key and signature</summary>
        <p class="hint">Public key</p><pre class="out">${esc(tx.public_key ?? "—")}</pre>
        <p class="hint">Signature</p><pre class="out">${esc(tx.signature ?? "—")}</pre>
        ${tx.contract_code ? `<p class="hint">Contract code (hex, ${esc(fmtInt(tx.contract_code.length / 2))} bytes)</p><pre class="out">${esc(short(tx.contract_code, 256, 0))}…</pre>` : ""}
        ${tx.contract_args ? `<p class="hint">Contract arguments (hex)</p><pre class="out">${esc(tx.contract_args)}</pre>` : ""}
      </details>
    </section>`;
  } catch (err) {
    app.innerHTML = errorCard("Transaction not found", err);
  }
}

// ---------- address detail ----------
async function renderAddress(address, offset) {
  try {
    const [info, staking, contract, txsData] = await Promise.all([
      rpcGetOptional(`/address/${encodeURIComponent(address)}`),
      rpcGetOptional(`/staking/${encodeURIComponent(address)}`),
      rpcGetOptional(`/contract/${encodeURIComponent(address)}`),
      rpcGetOptional(`/address/${encodeURIComponent(address)}/txs?limit=${PAGE_SIZE}&offset=${offset}`),
    ]);
    if (!info && !staking && !contract && !txsData) throw new Error("Address not found.");
    const balance = info ? fmtZel(info, "balance_zel", "balance_base_units") : "—";
    const isContract = Boolean(info?.is_contract || contract);
    const contractInfo = contract || info?.contract || null;
    const stakingInfo = staking || null;
    const records = txsData?.transactions || [];
    const total = txsData?.total ?? records.length;
    const hasMore = offset + records.length < total;
    app.innerHTML = `
    <div class="page-head"><p class="crumb"><a href="#/">Explorer</a> / ${isContract ? "Contract" : "Address"}</p>
      <h1>${isContract ? "Contract" : "Address"}</h1>
      <p class="id">${esc(address)} ${copyBtn(address)}</p>
      <div class="balance-line">${esc(balance)} <small>ZEL</small></div>
      <p class="hint">Nonce ${esc(info?.nonce ?? "—")} · ${esc(fmtInt(total))} transactions
        ${stakingInfo?.is_validator ? ` · Validator ${stakingInfo.jailed
          ? '<span class="badge jailed">Jailed</span>' : '<span class="badge active">Active</span>'}` : ""}</p>
    </div>
    ${contractInfo ? `<section class="card flush">
      <div class="card-head"><h2>Contract</h2></div><div style="height:14px"></div>
      <div class="table-scroll"><table class="kv">
        <tr><th>Code hash</th><td class="mono">${esc(contractInfo.code_hash ?? "—")} ${contractInfo.code_hash ? copyBtn(contractInfo.code_hash) : ""}</td></tr>
        <tr><th>Code size</th><td class="num">${esc(fmtInt(contractInfo.code_size_bytes))} bytes</td></tr>
        <tr><th>Deployer</th><td>${addrLink(contractInfo.deployer, true)}</td></tr>
        <tr><th>Created at block</th><td>${contractInfo.created_height !== undefined
          ? `<a class="num" href="#/block/${esc(contractInfo.created_height)}">${esc(fmtInt(contractInfo.created_height))}</a>` : "—"}</td></tr>
        <tr><th>Storage deposit</th><td class="num">${esc(fmtBase(contractInfo.storage_deposit_base_units))} ZEL</td></tr>
        <tr><th>Storage</th><td class="num">${esc(fmtInt(contractInfo.storage_entries))} entries · ${esc(fmtInt(contractInfo.storage_bytes))} bytes</td></tr>
        <tr><th>Immutable</th><td>${contractInfo.immutable ? "Yes" : "—"}</td></tr>
      </table></div></section>` : ""}
    ${stakingInfo && (stakingInfo.is_validator || stakingInfo.delegations?.length
      || stakingInfo.unbonding?.length || Number(stakingInfo.pending_reward_base_units || 0) > 0) ? `
    <section class="card flush" style="margin-top:16px">
      <div class="card-head"><h2>Staking</h2>
        <span class="hint">Pending reward <strong class="num">${esc(fmtZel(stakingInfo, "pending_reward_zel", "pending_reward_base_units"))} ZEL</strong></span></div>
      <div style="height:14px"></div>
      ${stakingInfo.delegations?.length ? `<div class="table-scroll"><table>
        <thead><tr><th>Delegated to</th><th class="r">Amount</th><th class="r">Pending reward</th></tr></thead>
        <tbody>${stakingInfo.delegations.map((d) => `<tr>
          <td>${addrLink(d.validator)}</td>
          <td class="r num">${esc(fmtZel(d, "amount_zel", "amount"))} ZEL</td>
          <td class="r num">${esc(fmtZel(d, "pending_reward_zel", "pending_reward"))} ZEL</td>
        </tr>`).join("")}</tbody></table></div>` : '<div class="empty">No outgoing delegations.</div>'}
      ${stakingInfo.unbonding?.length ? `<div class="table-scroll"><table>
        <thead><tr><th>Unbonding from</th><th class="r">Amount</th><th>Releases</th></tr></thead>
        <tbody>${stakingInfo.unbonding.map((u) => `<tr>
          <td>${addrLink(u.validator)}</td>
          <td class="r num">${esc(fmtZel(u, "amount_zel", "amount"))} ZEL</td>
          <td>${esc(fmtTime(u.release_unix))} <span class="hint">(${esc(relTime(u.release_unix))})</span></td>
        </tr>`).join("")}</tbody></table></div>` : ""}
    </section>` : ""}
    <section class="card flush" style="margin-top:16px">
      <div class="card-head"><h2>Transactions</h2><span class="hint">${esc(fmtInt(total))} total</span></div>
      <div style="height:14px"></div>
      ${txTable(records)}
      ${pager({ offset, hasMore, base: `#/address/${address}`, total })}
    </section>`;
  } catch (err) {
    app.innerHTML = errorCard("Address not found", err);
  }
}

// ---------- validators ----------
async function renderValidators() {
  try {
    const data = await rpcGet("/validators");
    const validators = data.validators || [];
    const active = validators.filter((v) => !v.jailed).length;
    app.innerHTML = `
    <div class="page-head"><p class="crumb"><a href="#/">Explorer</a> / Validators</p>
      <h1>Validators</h1>
      <p class="hint">${esc(active)} of ${esc(validators.length)} active · height ${esc(fmtInt(data.latest_height))}
        · finality requires ≥ 2/3 of stake in prevote and precommit</p></div>
    <section class="card flush">${validatorsTable(validators)}</section>`;
  } catch (err) {
    app.innerHTML = errorCard("Failed to load validators", err);
  }
}

// ---------- routing & search ----------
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
  const offset = Math.max(0, Number.parseInt(params.get("offset"), 10) || 0);
  if (parts.length === 0) {
    renderHome();
    refreshTimer = setInterval(() => {
      if (!document.hidden && (location.hash === "" || location.hash === "#/")) renderHome();
    }, REFRESH_MS);
  } else if (parts[0] === "blocks") {
    renderBlocks(offset);
  } else if (parts[0] === "txs") {
    renderTxs(offset);
  } else if (parts[0] === "block" && parts[1] !== undefined) {
    renderBlock(parts[1]);
  } else if (parts[0] === "tx" && parts[1]) {
    renderTx(parts[1]);
  } else if (parts[0] === "address" && parts[1]) {
    renderAddress(decodeURIComponent(parts[1]), offset);
  } else if (parts[0] === "validators") {
    renderValidators();
  } else {
    app.innerHTML = errorCard("Page not recognized", new Error("Please check the link you opened."));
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
    if (!/^zel[0-9a-f]{68}$/.test(input)) {
      errorEl.textContent = "A ZELES address must be zel + 68 lowercase hex characters.";
    } else if (sdkIsValidAddress && !sdkIsValidAddress(input)) {
      errorEl.textContent = "Address checksum does not match — please check the address again.";
    } else {
      location.hash = `#/address/${input}`;
    }
  } else {
    errorEl.textContent = "Not recognized. Enter a block height, transaction hash (64 hex), or zel… address.";
  }
});

document.addEventListener("click", async (event) => {
  const btn = event.target.closest("[data-copy]");
  if (!btn) return;
  try {
    await navigator.clipboard.writeText(btn.dataset.copy);
    const old = btn.textContent;
    btn.textContent = "Copied";
    setTimeout(() => { btn.textContent = old; }, 1200);
  } catch {
    btn.textContent = "Copy failed";
  }
});

route();
