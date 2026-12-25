// ZELES Explorer — reads directly from the RPC node. All RPC data is
// escaped before entering HTML.

const query = new URLSearchParams(location.search);
await window.ZELES_ENDPOINTS_READY?.catch(() => {});
const DEPLOY_CONFIG = window.ZELES_CONFIG || {};
const LOCAL_HOST = /^(localhost|127\.|192\.168\.|10\.|172\.(1[6-9]|2\d|3[01])\.)/
  .test(location.hostname) || location.hostname === "";
function storageGet(key) {
  try { return localStorage.getItem(key); } catch { return null; }
}
function usableRpcUrl(value) {
  if (!value || typeof value !== "string") return null;
  let url;
  try { url = new URL(value); } catch { return null; }
  if (url.protocol !== "http:" && url.protocol !== "https:") return null;
  // A localhost RPC baked into a public deployment can never answer.
  if (!LOCAL_HOST && /^(localhost|127\.|192\.168\.|10\.)/.test(url.hostname)) return null;
  return value.replace(/\/+$/, "");
}
// The RPC endpoint is NOT frozen at load: tunnels rotate, so every
// request walks the ordered candidate list endpoint discovery
// publishes (window.ZELES_CONFIG.rpcUrls, active first) and fails
// over to the next candidate instead of hammering a stale URL.
// An explicit ?rpc= override stays first; the last candidate that
// answered is tried first on the next request.
const RPC_OVERRIDE = usableRpcUrl(query.get("rpc"));
let activeRpc = "";
let lastRpcFailed = false;
function rpcCandidates() {
  const cfg = window.ZELES_CONFIG || {};
  const raw = [
    RPC_OVERRIDE,
    activeRpc,
    ...(Array.isArray(cfg.rpcUrls) ? cfg.rpcUrls : []),
    cfg.rpcUrl,
    DEPLOY_CONFIG.rpcUrl,
    storageGet("zeles.rpcUrl"),
    LOCAL_HOST ? "http://127.0.0.1:26657" : "",
  ];
  const out = [];
  for (const value of raw) {
    const usable = usableRpcUrl(value);
    if (usable && !out.includes(usable)) out.push(usable);
  }
  return out;
}
const REFRESH_MS = 5_000;
const PAGE_SIZE = 20;

const app = document.getElementById("app");
// The Faucet nav always points at the static faucet page on this site.
// DEPLOY_CONFIG.faucetUrl is the faucet API origin (a tunnel) and must
// never be used as a page link.
const faucetNav = document.getElementById("nav-faucet");
if (faucetNav) faucetNav.href = "../faucet/";
document.getElementById("theme-btn")?.addEventListener("click", () => {
  const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
  document.documentElement.dataset.theme = next;
  try { localStorage.setItem("zeles.theme", next); } catch { /* private mode */ }
});

let refreshTimer = null;
let routeToken = 0;
let homeInFlight = false;
let homeQueuedToken = null;
const isCurrent = (token) => token === routeToken;
let sdkIsValidAddress = null;
import("../sdk/index.js")
  .then((sdk) => { if (typeof sdk.isValidAddress === "function") sdkIsValidAddress = sdk.isValidAddress; })
  .catch(() => { /* format check still works without the SDK */ });

// Live state for home auto-refresh: highlight only genuinely new rows and
// pulse the height stat only when the height actually moves.
const seenBlockHeights = new Set();
const seenTxIds = new Set();
let prevHeight = null;
let homeSignature = null;
let homeMounted = false;
let swapConfigPromise = null;
let validatorCache = null;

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
  return `<button type="button" class="copy-btn" data-copy="${esc(value)}" title="Copy" aria-label="Copy value">Copy</button>`;
}
function addrLink(address, full = false) {
  if (!address) return "—";
  const label = full ? address : short(address);
  return `<a href="#/address/${esc(address)}" class="mono" title="${esc(address)}">${esc(label)}</a>${copyBtn(address)}`;
}
function validatorLink(address) {
  if (!address) return "—";
  return `<a href="#/validator/${esc(address)}" class="mono" title="${esc(address)}">${esc(short(address))}</a>${copyBtn(address)}`;
}
function txLink(txId) {
  if (!txId) return "—";
  return `<a href="#/tx/${esc(txId)}" class="mono" title="${esc(txId)}">${esc(short(txId))}</a>${copyBtn(txId)}`;
}
function groupThousands(intPart) {
  const sign = String(intPart).startsWith("-") ? "-" : "";
  const digits = String(intPart).replace(/^-/, "");
  return sign + digits.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}
function bigIntOr0(value) {
  try { return BigInt(value ?? 0); } catch { return 0n; }
}
function fmtBase(value) {
  if (value === undefined || value === null || value === "") return "—";
  try {
    const v = BigInt(value);
    const sign = v < 0n ? "-" : "";
    const abs = v < 0n ? -v : v;
    const whole = groupThousands((abs / 1_000_000_000n).toString());
    const frac = (abs % 1_000_000_000n).toString().padStart(9, "0").replace(/0+$/, "");
    return sign + (frac ? `${whole}.${frac}` : whole);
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
  const diff = Math.floor(Date.now() / 1000) - Number(unixSecs);
  if (!Number.isFinite(diff)) return "—";
  if (diff < 0) {
    // Future timestamp (e.g. unbonding release): say when, not "just now".
    const secs = -diff;
    if (secs < 60) return `in ${secs}s`;
    if (secs < 3600) return `in ${Math.ceil(secs / 60)}m`;
    if (secs < 86400) return `in ${Math.ceil(secs / 3600)}h`;
    return `in ${Math.ceil(secs / 86400)}d`;
  }
  if (diff < 5) return "just now";
  if (diff < 60) return `${diff}s ago`;
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86400)}d ago`;
}
function ageCell(unixSecs) {
  if (!unixSecs) return "—";
  return `<span class="age" data-rel="${esc(unixSecs)}" title="${esc(fmtTime(unixSecs))}">${esc(relTime(unixSecs))}</span>`;
}
// Keep relative times alive without re-rendering the page.
setInterval(() => {
  if (document.hidden) return;
  document.querySelectorAll("[data-rel]").forEach((el) => {
    el.textContent = relTime(Number(el.dataset.rel));
  });
}, 1_000);
const KIND_LABELS = {
  transfer: "Transfer",
  delegate: "Delegate",
  undelegate: "Undelegate",
  claim_reward: "Claim reward",
  unjail: "Unjail",
  deploy_contract: "Deploy contract",
  call_contract: "Call contract",
};
function kindLabel(tx) {
  return KIND_LABELS[tx?.kind] || tx?.kind || "Transfer";
}
const ICONS = {
  block: '<svg class="head-ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" aria-hidden="true"><path d="M21 8 12 3 3 8v8l9 5 9-5V8Z"/><path d="M3 8l9 5 9-5M12 13v8"/></svg>',
  tx: '<svg class="head-ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M17 3l4 4-4 4"/><path d="M21 7H8a4 4 0 0 0-4 4"/><path d="M7 21l-4-4 4-4"/><path d="M3 17h13a4 4 0 0 0 4-4"/></svg>',
  validator: '<svg class="head-ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1v7Z"/><path d="m9 12 2 2 4-4"/></svg>',
  pool: '<svg class="head-ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M2 12c2.5-3 5-3 7.5 0s5 3 7.5 0 3.5-2.4 5-1"/><path d="M2 17c2.5-3 5-3 7.5 0s5 3 7.5 0 3.5-2.4 5-1"/><path d="M2 7c2.5-3 5-3 7.5 0s5 3 7.5 0 3.5-2.4 5-1"/></svg>',
  empty: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/></svg>',
  alert: '<svg class="err-ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z"/><path d="M12 9v4M12 17h.01"/></svg>',
};

// ---------- RPC ----------
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
// One GET against the candidate list. A candidate fails over to the
// next on network error/timeout, 429, 5xx, or a non-JSON body (dead
// tunnels serve HTML error pages, sometimes with a 200/404). A JSON
// 4xx from the node itself (unknown tx, invalid address) is a
// definitive answer and is thrown immediately. When every candidate
// fails, one forced discovery round runs and any newly published
// candidate is tried before giving up — that is what unwedges the
// explorer after a tunnel rotation without a page reload.
async function rpcGet(path, { attempts = 3, timeoutMs = 10_000 } = {}) {
  let candidates = rpcCandidates();
  if (!candidates.length) {
    // Discovery may still be running; give it one forced round.
    await window.ZELES_REDISCOVER_ENDPOINTS?.(true)?.catch(() => {});
    candidates = rpcCandidates();
  }
  if (!candidates.length) {
    lastRpcFailed = true;
    throw new Error("Network endpoint is unavailable right now. Please retry in a moment.");
  }
  let lastError = null;
  const tried = new Set();
  for (let round = 0; round < 2; round++) {
    for (const base of candidates) {
      if (tried.has(base)) continue;
      tried.add(base);
      // Retry the same candidate only while it is the sole option;
      // with alternatives available, failing over beats waiting.
      const triesHere = candidates.length === 1 ? Math.max(1, attempts) : 1;
      for (let attempt = 0; attempt < triesHere; attempt++) {
        if (attempt > 0) await sleep(attempt === 1 ? 700 : 1600);
        let res;
        const ctl = new AbortController();
        const timer = setTimeout(() => ctl.abort(), timeoutMs);
        try {
          res = await fetch(`${base}${path}`, { signal: ctl.signal });
        } catch {
          lastError = new Error("Unable to connect to the network. Please try again shortly.");
          continue;
        } finally {
          clearTimeout(timer);
        }
        const data = await res.json().catch(() => null);
        if (res.ok && data && typeof data === "object") {
          activeRpc = base;
          lastRpcFailed = false;
          const stored = usableRpcUrl(storageGet("zeles.rpcUrl"));
          if (stored && stored !== base && !RPC_OVERRIDE) {
            try { localStorage.setItem("zeles.rpcUrl", base); } catch {}
          }
          return data;
        }
        if (data && typeof data === "object" && res.status < 500 && res.status !== 429) {
          // The node answered: this candidate is alive and the
          // answer (e.g. not found) is definitive.
          activeRpc = base;
          lastRpcFailed = false;
          throw new Error(data.error || "Network request failed. Please try again shortly.");
        }
        lastError = new Error(
          (data && data.error) || "Network request failed. Please try again shortly.");
      }
    }
    if (round === 0 && window.ZELES_REDISCOVER_ENDPOINTS) {
      await window.ZELES_REDISCOVER_ENDPOINTS().catch(() => {});
      const fresh = rpcCandidates().filter((c) => !tried.has(c));
      if (!fresh.length) break;
      candidates = fresh;
    }
  }
  lastRpcFailed = true;
  // Kick off recovery for the next request / the endpoints event.
  window.ZELES_REDISCOVER_ENDPOINTS?.();
  throw lastError || new Error("Network request failed. Please try again shortly.");
}
async function rpcGetOptional(path, opts) {
  try { return await rpcGet(path, opts); } catch { return null; }
}
function loadSwapConfig() {
  if (!swapConfigPromise) {
    swapConfigPromise = fetch("../swap-config.json")
      .then((res) => (res.ok ? res.json() : null))
      .catch(() => null);
  }
  return swapConfigPromise;
}

// ---------- shared fragments ----------
function crumbs(items) {
  const parts = items.map((item, i) => {
    const last = i === items.length - 1;
    const label = last || !item.href
      ? `<span class="crumb-cur" aria-current="page">${esc(item.label)}</span>`
      : `<a href="${esc(item.href)}">${esc(item.label)}</a>`;
    return (i ? '<span class="crumb-sep" aria-hidden="true">/</span>' : "") + label;
  });
  return `<nav class="crumb" aria-label="Breadcrumb">${parts.join("")}</nav>`;
}
function skeleton(rows = 5) {
  const lines = Array.from({ length: rows }, (_, i) =>
    `<div class="sk sk-line ${["w40", "w80", "w65", "w80", "w65"][i % 5]}"></div>`).join("");
  app.innerHTML = `<section class="card skeleton-card" aria-label="Loading">${lines}</section>`;
}
function errorCard(title, err) {
  return `<section class="card error-card reveal">${ICONS.alert}
    <h1 style="font-size:24px">${esc(title)}</h1>
    <p class="error" style="margin:0">${esc(err.message || err)}</p>
    <p style="margin-top:18px;display:flex;gap:14px;align-items:center;flex-wrap:wrap">
      <button type="button" class="retry-btn" data-retry>Retry</button>
      <a class="view-all" href="#/">Back to explorer home <span class="arr">→</span></a></p></section>`;
}
function emptyState(title, note = "") {
  return `<div class="empty">${ICONS.empty}<div class="empty-title">${esc(title)}</div>
    ${note ? `<div>${esc(note)}</div>` : ""}</div>`;
}
function outcomeBadge(outcome, { inBlock = false } = {}) {
  if (!outcome) {
    return inBlock
      ? '<span class="badge pending">Unknown</span>'
      : '<span class="badge pending">Pending</span>';
  }
  if (outcome.status === "failed") return '<span class="badge failed">Failed</span>';
  if (outcome.status === "pending") return '<span class="badge pending">Pending</span>';
  return '<span class="badge success">Success</span>';
}
function txTable(records, { showHeight = true, highlightNew = false } = {}) {
  if (!records.length) return emptyState("No transactions yet.");
  return `<div class="table-scroll"><table>
    <thead><tr><th>Transaction</th><th>Type</th>${showHeight ? "<th>Block</th>" : ""}
      <th>From</th><th>To</th><th class="r">Amount</th><th class="r">Fee</th><th>Status</th></tr></thead>
    <tbody>${records.map((record) => {
      const tx = record.tx || {};
      const outcome = record.outcome;
      const isNew = highlightNew && record.tx_id && !seenTxIds.has(record.tx_id);
      return `<tr${isNew ? ' class="row-new"' : ""}>
        <td>${txLink(record.tx_id)}</td>
        <td><span class="type-tag">${esc(kindLabel(tx))}</span></td>
        ${showHeight ? `<td><a class="num" href="#/block/${esc(record.height)}">${esc(fmtInt(record.height))}</a></td>` : ""}
        <td>${addrLink(tx.from)}</td>
        <td>${addrLink(tx.to)}</td>
        <td class="r num">${esc(fmtBase(tx.amount))} ZEL</td>
        <td class="r num">${esc(fmtBase(outcome?.fee_charged ?? tx.fee))} ZEL</td>
        <td>${outcomeBadge(outcome, { inBlock: record.height !== undefined && record.height !== null })}</td>
      </tr>`;
    }).join("")}</tbody></table></div>`;
}
function blockTable(blocks, { highlightNew = false } = {}) {
  if (!blocks.length) return emptyState("No blocks yet.");
  return `<div class="table-scroll"><table>
    <thead><tr><th>Block</th><th>Age</th><th>Proposer</th><th class="r">Txs</th><th>Hash</th><th>Status</th></tr></thead>
    <tbody>${blocks.map((b) => {
      const isNew = highlightNew && !seenBlockHeights.has(Number(b.height));
      return `<tr${isNew ? ' class="row-new"' : ""}>
      <td><a class="num block-height-link" href="#/block/${esc(b.height)}">${esc(fmtInt(b.height))}</a></td>
      <td>${ageCell(b.timestamp_unix ?? b.timestamp)}</td>
      <td>${b.proposer ? validatorLink(b.proposer) : "—"}</td>
      <td class="r num">${esc(b.tx_count ?? b.tx_ids?.length ?? b.transactions?.length ?? 0)}</td>
      <td><span class="mono" title="${esc(b.hash)}">${esc(short(b.hash))}</span>${b.hash ? copyBtn(b.hash) : ""}</td>
      <td><span class="badge success">Final</span></td>
    </tr>`;
    }).join("")}</tbody></table></div>`;
}
function validatorsTable(validators) {
  if (!validators.length) return emptyState("No validators yet.");
  let total = 0n;
  for (const v of validators) {
    try { total += BigInt(v.total_stake_base_units ?? 0); } catch { /* ignore */ }
  }
  const sorted = [...validators].sort((a, b) => {
    const x = bigIntOr0(a.total_stake_base_units);
    const y = bigIntOr0(b.total_stake_base_units);
    return x === y ? 0 : x > y ? -1 : 1;
  });
  return `<div class="table-scroll"><table>
    <thead><tr><th>#</th><th>Validator</th><th class="r">Total stake</th><th class="r">Voting power</th>
      <th class="r">Self-stake</th><th class="r">Pending reward</th><th class="r">Missed</th><th>Status</th></tr></thead>
    <tbody>${sorted.map((v, i) => {
      let power = null;
      try {
        if (total > 0n) power = Number(BigInt(v.total_stake_base_units ?? 0) * 10000n / total) / 100;
      } catch { /* ignore */ }
      return `<tr>
        <td><span class="rank num">${i + 1}</span></td>
        <td>${validatorLink(v.address)}</td>
        <td class="r num">${esc(fmtZel(v, "total_stake_zel", "total_stake_base_units"))} ZEL</td>
        <td class="r power-cell">
          <span class="power-top num">${power === null ? "—" : `${power.toFixed(2)}%`}</span>
          <span class="power-bar" role="img" aria-label="Voting power ${power === null ? "unknown" : `${power.toFixed(2)} percent`}">
            <span class="power-fill" style="display:block;width:${power === null ? 0 : Math.min(100, power)}%"></span>
          </span></td>
        <td class="r num">${esc(fmtBase(v.self_stake_base_units))} ZEL</td>
        <td class="r num">${esc(fmtBase(v.pending_reward_base_units))} ZEL</td>
        <td class="r num">${esc(fmtInt(v.missed_blocks ?? 0))}</td>
        <td>${v.jailed ? '<span class="badge jailed">Jailed</span>' : '<span class="badge active">Active</span>'}</td>
      </tr>`;
    }).join("")}</tbody></table></div>`;
}
function pager({ offset, hasMore, base, total = null, count = PAGE_SIZE }) {
  const from = offset + 1;
  const to = offset + count;
  const range = count === 0
    ? (total !== null ? `Showing 0 of ${fmtInt(total)}` : "Showing 0")
    : total !== null
      ? `Showing ${fmtInt(from)}–${fmtInt(Math.min(to, total))} of ${fmtInt(total)}`
      : `Showing ${fmtInt(from)}–${fmtInt(to)}`;
  return `<div class="pager">
    <span class="hint num" style="margin:0">${esc(range)}</span>
    <span class="spacer"></span>
    ${offset > 0
      ? `<a href="${base}?offset=${Math.max(0, offset - PAGE_SIZE)}">← Newer</a>`
      : '<span class="pager-off" aria-disabled="true">← Newer</span>'}
    ${hasMore
      ? `<a href="${base}?offset=${offset + PAGE_SIZE}">Older →</a>`
      : '<span class="pager-off" aria-disabled="true">Older →</span>'}
  </div>`;
}
function tokensPoolsPanel(config) {
  const tokens = config?.tokens ? Object.values(config.tokens) : [];
  const pools = Array.isArray(config?.pools) ? config.pools : [];
  if (!tokens.length && !pools.length) return "";
  const iconFor = (symbol) => `icons/${String(symbol).toLowerCase()}.svg`;
  return `<section class="card flush reveal reveal-3" style="margin-top:18px">
    <div class="card-head"><h2>${ICONS.pool}Tokens &amp; pools</h2>
      <a class="view-all" href="../wallet/#swap">Open Swap <span class="arr">→</span></a></div>
    ${tokens.length ? `<div class="token-grid">${tokens.map((t) => `
      <div class="token-cell">
        <div class="t-name"><img class="token-icon" src="${esc(iconFor(t.symbol))}" alt=""
          onerror="this.remove()">${esc(t.symbol)}</div>
        <div class="t-sub">${t.native ? "Native token" : "ZRC-20 token"} · ${esc(t.decimals ?? 9)} decimals</div>
        ${t.address ? `<div class="t-addr">${addrLink(t.address)}</div>` : ""}
      </div>`).join("")}</div>` : ""}
    ${pools.length ? `<div class="table-scroll"><table>
      <thead><tr><th>Pool</th><th>Pair</th><th>AMM contract</th><th></th></tr></thead>
      <tbody>${pools.map((p) => `<tr>
        <td><strong>${esc(p.id)}</strong></td>
        <td><img class="token-icon" src="${esc(iconFor(p.base))}" alt="" onerror="this.remove()">${esc(p.base)}
          <span class="hint" style="margin:0">/</span>
          <img class="token-icon" src="${esc(iconFor(p.quote))}" alt="" onerror="this.remove()">${esc(p.quote)}</td>
        <td>${addrLink(p.amm)}</td>
        <td class="r"><a class="view-all" href="../wallet/#swap">Swap <span class="arr">→</span></a></td>
      </tr>`).join("")}</tbody></table></div>` : ""}
  </section>`;
}

// ---------- home ----------
async function loadNetwork() {
  const network = await rpcGetOptional("/network", { attempts: 2, timeoutMs: 8_000 });
  if (network) return network;
  const [health, validators] = await Promise.all([
    rpcGet("/health", { attempts: 2, timeoutMs: 8_000 }),
    rpcGetOptional("/validators", { attempts: 1, timeoutMs: 8_000 }),
  ]);
  return { ...health, validators: validators?.validators };
}
async function renderHome(token = routeToken) {
  if (homeInFlight) { homeQueuedToken = token; return; }
  homeInFlight = true;
  const FAST = { attempts: 2, timeoutMs: 8_000 };
  try {
    // Render the shell immediately and fill each section as its data
    // arrives: the tunnel RPC can take seconds per request, so waiting
    // for every request before painting left a skeleton for a minute.
    if (!homeMounted && isCurrent(token)) {
      app.innerHTML = `
      <div class="stat-strip reveal" id="home-stats" aria-label="Network statistics">
        <div class="stat"><div class="value num">…</div><div class="label">Block height</div></div>
        <div class="stat"><div class="value num">…</div><div class="label">Active validators</div></div>
        <div class="stat"><div class="value num">…</div><div class="label">Total stake</div></div>
        <div class="stat"><div class="value num"><img class="token-icon" src="icons/zel.svg" alt="" onerror="this.remove()">1,000,000,000<small>ZEL</small></div><div class="label">Total supply</div></div>
        <div class="stat"><div class="value num">≥ 2/3<small>of stake</small></div><div class="label">Finality</div></div>
      </div>
      <p class="live-line"><span class="live-dot" aria-hidden="true"></span>
        <span>Live</span><span class="sep">·</span><span>updates every 5 seconds</span>
        <span id="home-latest-age"></span></p>
      <div class="two-col">
        <section class="card flush reveal reveal-1">
          <div class="card-head"><h2>${ICONS.block}Latest blocks</h2>
            <a class="view-all" href="#/blocks">View all <span class="arr">→</span></a></div>
          <div id="home-blocks">${emptyState("Loading blocks…")}</div>
        </section>
        <section class="card flush reveal reveal-2">
          <div class="card-head"><h2>${ICONS.tx}Latest transactions</h2>
            <a class="view-all" href="#/txs">View all <span class="arr">→</span></a></div>
          <div id="home-txs">${emptyState("Loading transactions…")}</div>
        </section>
      </div>
      <section class="card flush reveal reveal-3" style="margin-top:18px">
        <div class="card-head"><h2>${ICONS.validator}Validators</h2>
          <a class="view-all" href="#/validators">View all <span class="arr">→</span></a></div>
        <div id="home-validators">${emptyState("Loading validators…")}</div>
      </section>
      <div id="home-pools"></div>`;
      homeMounted = true;
    }
    const setHtml = (id, html) => {
      if (!isCurrent(token)) return;
      const el = document.getElementById(id);
      if (el) el.innerHTML = html;
    };
    const sectionError = (label) => `<div class="empty"><div class="empty-title">${label} unavailable right now.</div>
      <div><button type="button" class="retry-btn" data-retry>Retry</button></div></div>`;

    const networkP = loadNetwork().catch(() => null);
    const blocksP = rpcGetOptional(`/blocks?limit=${PAGE_SIZE}`, FAST);
    const txsP = rpcGetOptional(`/txs?limit=${PAGE_SIZE}`, FAST);
    const validatorsP = rpcGetOptional("/validators", FAST);
    const swapP = loadSwapConfig();

    const [network, blocksData, txsData, validatorsData, swapConfig] =
      await Promise.all([
        networkP.then((network) => {
          if (network && isCurrent(token)) {
            const active = network.validators_active ?? "—";
            const total = network.validators_total ?? "—";
            const height = network.latest_height ?? network.height ?? "—";
            const chainLabel = document.getElementById("chain-id-label");
            if (chainLabel && network.chain_id) chainLabel.textContent = network.chain_id;
            const moved = prevHeight !== null && Number(height) !== Number(prevHeight);
            setHtml("home-stats", `
              <div class="stat${moved ? " pulse" : ""}"><div class="value num">${esc(fmtInt(height))}</div><div class="label">Block height</div></div>
              <div class="stat"><div class="value num">${esc(active)}<small>/ ${esc(total)}</small></div><div class="label">Active validators</div></div>
              <div class="stat"><div class="value num">${esc(fmtZel(network, "total_stake_zel", "total_stake_base_units"))}<small>ZEL</small></div><div class="label">Total stake</div></div>
              <div class="stat"><div class="value num"><img class="token-icon" src="icons/zel.svg" alt="" onerror="this.remove()">1,000,000,000<small>ZEL</small></div><div class="label">Total supply</div></div>
              <div class="stat"><div class="value num">≥ 2/3<small>of stake</small></div><div class="label">Finality</div></div>`);
            prevHeight = height;
          }
          return network;
        }),
        blocksP.then((data) => {
          const blocks = Array.isArray(data) ? data : data?.blocks || null;
          if (blocks) {
            setHtml("home-blocks", blockTable(blocks.slice(0, 10),
              { highlightNew: seenBlockHeights.size > 0 }));
            if (blocks[0]) setHtml("home-latest-age",
              `<span class="sep">·</span><span>latest block ${ageCell(blocks[0].timestamp_unix ?? blocks[0].timestamp)}</span>`);
            blocks.forEach((b) => seenBlockHeights.add(Number(b.height)));
          } else if (!seenBlockHeights.size) {
            setHtml("home-blocks", sectionError("Blocks"));
          }
          return data;
        }),
        txsP.then((data) => {
          const txs = data?.transactions || null;
          if (txs) {
            setHtml("home-txs", txs.length
              ? txTable(txs.slice(0, 10), { highlightNew: seenTxIds.size > 0 })
              : emptyState("No transactions yet.", "Claim from the faucet to create the first one."));
            txs.forEach((t) => { if (t.tx_id) seenTxIds.add(t.tx_id); });
          } else if (!seenTxIds.size) {
            setHtml("home-txs", sectionError("Transactions"));
          }
          return data;
        }),
        validatorsP.then((data) => {
          const validators = data?.validators || null;
          if (validators) {
            validatorCache = validators;
            setHtml("home-validators", validatorsTable(validators));
          } else if (!validatorCache) {
            setHtml("home-validators", sectionError("Validators"));
          }
          return data;
        }),
        swapP.then((config) => {
          setHtml("home-pools", tokensPoolsPanel(config));
          return config;
        }),
      ]);
    if (!isCurrent(token)) return;
    if (!network && !blocksData && !txsData && !validatorsData) {
      homeMounted = false;
      app.innerHTML = errorCard("Failed to load network",
        new Error("Unable to connect to the network. Please try again shortly."));
    }
  } finally {
    homeInFlight = false;
    if (homeQueuedToken !== null && isCurrent(homeQueuedToken)) {
      const queued = homeQueuedToken;
      homeQueuedToken = null;
      renderHome(queued);
    } else {
      homeQueuedToken = null;
    }
  }
}

// ---------- list pages ----------
async function renderBlocks(offset, token = routeToken) {
  try {
    const network = await loadNetwork();
    const latest = Number(network.latest_height ?? network.height ?? 0);
    if (Number.isFinite(latest) && latest >= 0) {
      offset = Math.min(offset, Math.floor(latest / PAGE_SIZE) * PAGE_SIZE);
    }
    const before = offset > 0 ? Math.max(0, latest - offset + 1) : null;
    const data = await rpcGet(`/blocks?limit=${PAGE_SIZE}${before !== null ? `&before=${before}` : ""}`);
    const blocks = data.blocks || [];
    const hasMore = blocks.length === PAGE_SIZE
      && Number(blocks[blocks.length - 1]?.height ?? 0) > 0;
    if (!isCurrent(token)) return;
    app.innerHTML = `
    <div class="page-head reveal">${crumbs([{ label: "Explorer", href: "#/" }, { label: "Blocks" }])}
      <h1>Blocks</h1>
      <div class="meta-row">
        <span class="meta-chip">Latest height <strong class="num">${esc(fmtInt(latest))}</strong></span>
        <span class="meta-chip">Finality <strong>≥ 2/3 of stake</strong></span>
        <span class="badge success">Final</span>
      </div></div>
    <section class="card flush reveal reveal-1">${blockTable(blocks)}
      ${pager({ offset, hasMore, base: "#/blocks", count: blocks.length })}</section>`;
  } catch (err) {
    if (isCurrent(token)) app.innerHTML = errorCard("Failed to load blocks", err);
  }
}
async function renderTxs(offset, token = routeToken) {
  try {
    const data = await rpcGet(`/txs?limit=${PAGE_SIZE}&offset=${offset}`);
    const txs = data.transactions || [];
    if (!isCurrent(token)) return;
    app.innerHTML = `
    <div class="page-head reveal">${crumbs([{ label: "Explorer", href: "#/" }, { label: "Transactions" }])}
      <h1>Transactions</h1>
      <div class="meta-row">
        <span class="meta-chip">Latest height <strong class="num">${esc(fmtInt(data.latest_height))}</strong></span>
      </div></div>
    <section class="card flush reveal reveal-1">${txTable(txs)}
      ${pager({ offset, hasMore: Boolean(data.has_more), base: "#/txs", count: txs.length })}</section>`;
  } catch (err) {
    if (isCurrent(token)) app.innerHTML = errorCard("Failed to load transactions", err);
  }
}

// ---------- block detail ----------
async function renderBlock(height, token = routeToken) {
  try {
    const [block, network] = await Promise.all([
      rpcGet(`/block/${encodeURIComponent(height)}`),
      rpcGetOptional("/network"),
    ]);
    const latestHeight = Number(network?.latest_height ?? network?.height);
    const hasNext = Number.isFinite(latestHeight)
      ? Number(block.height) < latestHeight
      : true;
    let records = block.tx_records || [];
    if (!records.length && Array.isArray(block.transactions)) {
      records = block.transactions.map((tx, i) => ({
        tx_id: block.tx_ids?.[i], height: block.height, tx, outcome: null,
      }));
    }
    const ts = block.timestamp_unix ?? block.timestamp;
    if (!isCurrent(token)) return;
    app.innerHTML = `
    <div class="page-head reveal">
      ${crumbs([{ label: "Explorer", href: "#/" }, { label: "Blocks", href: "#/blocks" },
        { label: `Block ${fmtInt(block.height)}` }])}
      <h1>Block <span class="num">${esc(fmtInt(block.height))}</span>
        <span class="badge success">Final</span></h1>
      <p class="id">${esc(block.hash ?? "")} ${block.hash ? copyBtn(block.hash) : ""}</p>
      <div class="meta-row">
        <span class="meta-chip">Age <strong>${ageCell(ts)}</strong></span>
        <span class="meta-chip">Transactions <strong class="num">${esc(block.tx_ids?.length ?? records.length)}</strong></span>
        ${block.proposer ? `<span class="meta-chip">Proposer <a href="#/validator/${esc(block.proposer)}" class="mono">${esc(short(block.proposer))}</a></span>` : ""}
      </div></div>
    <section class="card flush reveal reveal-1"><div class="table-scroll"><table class="kv">
      <tr><th>Height</th><td class="num">${esc(fmtInt(block.height))}</td></tr>
      <tr><th>Timestamp</th><td>${esc(fmtTime(ts))} <span class="hint">(${ageCell(ts)})</span></td></tr>
      <tr><th>Proposer</th><td>${block.proposer
        ? `${addrLink(block.proposer, true)} <a class="view-all" href="#/validator/${esc(block.proposer)}">Validator profile <span class="arr">→</span></a>` : "—"}</td></tr>
      <tr><th>Transactions</th><td class="num">${esc(block.tx_ids?.length ?? records.length)}</td></tr>
      <tr><th>Round</th><td class="num">${esc(block.round ?? "—")}</td></tr>
      <tr><th>Precommit votes</th><td class="num">${esc(block.precommits?.length ?? block.precommit_count ?? "—")}</td></tr>
      <tr><th>Previous hash</th><td class="mono">${Number(block.height) > 0
        ? `<a href="#/block/${Number(block.height) - 1}">${esc(block.prev_hash ?? "—")}</a>` : esc(block.prev_hash ?? "—")}
        ${block.prev_hash ? copyBtn(block.prev_hash) : ""}</td></tr>
      <tr><th>State root</th><td class="mono">${esc(block.state_root ?? "—")} ${block.state_root ? copyBtn(block.state_root) : ""}</td></tr>
    </table></div>
    <div class="pager">
      ${Number(block.height) > 0
        ? `<a href="#/block/${Number(block.height) - 1}">← Block ${esc(fmtInt(Number(block.height) - 1))}</a>`
        : '<span class="pager-off" aria-disabled="true">← Previous block</span>'}
      <span class="spacer"></span>
      ${hasNext
        ? `<a href="#/block/${Number(block.height) + 1}">Block ${esc(fmtInt(Number(block.height) + 1))} →</a>`
        : ""}
    </div></section>
    <section class="card flush reveal reveal-2" style="margin-top:18px">
      <div class="card-head"><h2>${ICONS.tx}Transactions</h2>
        <span class="hint num">${esc(records.length)} in this block</span></div>
      ${records.length ? txTable(records, { showHeight: false })
        : emptyState("No transactions in this block.")}
    </section>`;
  } catch (err) {
    if (isCurrent(token)) app.innerHTML = errorCard(`Block ${height} not found`, err);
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
async function renderTx(txId, token = routeToken) {
  try {
    const record = await rpcGet(`/tx/${encodeURIComponent(txId)}`);
    const tx = record.tx || {};
    const outcome = record.outcome || null;
    const returnText = outcome?.return_value ? hexToTextMaybe(outcome.return_value) : null;
    if (!isCurrent(token)) return;
    app.innerHTML = `
    <div class="page-head reveal">
      ${crumbs([{ label: "Explorer", href: "#/" }, { label: "Transactions", href: "#/txs" },
        { label: "Transaction" }])}
      <h1>Transaction ${outcomeBadge(outcome, { inBlock: record.height !== undefined && record.height !== null })}</h1>
      <p class="id">${esc(record.tx_id || txId)} ${copyBtn(record.tx_id || txId)}</p>
      <div class="meta-row">
        <span class="meta-chip">Type <strong>${esc(kindLabel(tx))}</strong></span>
        ${record.height !== undefined
          ? `<span class="meta-chip">Block <a class="num" href="#/block/${esc(record.height)}"><strong>${esc(fmtInt(record.height))}</strong></a></span>` : ""}
        <span class="meta-chip">Amount <strong class="num">${esc(fmtBase(tx.amount))} ZEL</strong></span>
      </div></div>
    <section class="card flush reveal reveal-1"><div class="table-scroll"><table class="kv">
      <tr><th>Status</th><td>${outcomeBadge(outcome, { inBlock: record.height !== undefined && record.height !== null })}${outcome?.status ? ` <span class="hint">${esc(outcome.status)}</span>` : ""}</td></tr>
      <tr><th>Block</th><td>${record.height !== undefined
        ? `<a class="num" href="#/block/${esc(record.height)}">${esc(fmtInt(record.height))}</a>` : "—"}</td></tr>
      <tr><th>Block hash</th><td class="mono">${record.height !== undefined && record.block_hash
        ? `<a href="#/block/${esc(record.height)}">${esc(record.block_hash)}</a>` : esc(record.block_hash ?? "—")}
        ${record.block_hash ? copyBtn(record.block_hash) : ""}</td></tr>
      <tr><th>Type</th><td><span class="type-tag">${esc(kindLabel(tx))}</span></td></tr>
      <tr><th>From</th><td>${addrLink(tx.from, true)}</td></tr>
      <tr><th>To</th><td>${addrLink(tx.to, true)}</td></tr>
      <tr><th>Amount</th><td class="num"><img class="token-icon" src="icons/zel.svg" alt="" onerror="this.remove()">${esc(fmtBase(tx.amount))} ZEL</td></tr>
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
    <section class="card reveal reveal-2" style="margin-top:18px">
      <h2>Contract outcome</h2>
      ${outcome.return_value ? `<h3>Return value</h3>
        ${returnText ? `<pre class="out">${esc(returnText)}</pre>` : ""}
        <details><summary>Return value (hex)</summary><pre class="out">${esc(outcome.return_value)}</pre></details>` : ""}
      ${outcome.logs?.length ? `<h3>Logs</h3><pre class="out">${esc(outcome.logs.join("\n"))}</pre>` : ""}
      ${outcome.events?.length ? `<h3>Events</h3><pre class="out">${esc(outcome.events.join("\n"))}</pre>` : ""}
    </section>` : ""}
    <section class="card reveal reveal-2" style="margin-top:18px">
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
    if (isCurrent(token)) app.innerHTML = errorCard("Transaction not found", err);
  }
}

// ---------- address detail ----------
function stakingSection(stakingInfo) {
  if (!stakingInfo || !(stakingInfo.is_validator || stakingInfo.delegations?.length
    || stakingInfo.unbonding?.length || Number(stakingInfo.pending_reward_base_units || 0) > 0)) return "";
  return `<section class="card flush reveal reveal-2" style="margin-top:18px">
    <div class="card-head"><h2>${ICONS.validator}Staking</h2>
      <span class="hint">Pending reward <strong class="num">${esc(fmtZel(stakingInfo, "pending_reward_zel", "pending_reward_base_units"))} ZEL</strong></span></div>
    ${stakingInfo.delegations?.length ? `<div class="table-scroll"><table>
      <thead><tr><th>Delegated to</th><th class="r">Amount</th><th class="r">Pending reward</th></tr></thead>
      <tbody>${stakingInfo.delegations.map((d) => `<tr>
        <td>${validatorLink(d.validator)}</td>
        <td class="r num">${esc(fmtZel(d, "amount_zel", "amount"))} ZEL</td>
        <td class="r num">${esc(fmtZel(d, "pending_reward_zel", "pending_reward"))} ZEL</td>
      </tr>`).join("")}</tbody></table></div>` : emptyState("No outgoing delegations.")}
    ${stakingInfo.unbonding?.length ? `<div class="table-scroll"><table>
      <thead><tr><th>Unbonding from</th><th class="r">Amount</th><th>Releases</th></tr></thead>
      <tbody>${stakingInfo.unbonding.map((u) => `<tr>
        <td>${validatorLink(u.validator)}</td>
        <td class="r num">${esc(fmtZel(u, "amount_zel", "amount"))} ZEL</td>
        <td>${esc(fmtTime(u.release_unix))} <span class="hint">(${ageCell(u.release_unix)})</span></td>
      </tr>`).join("")}</tbody></table></div>` : ""}
  </section>`;
}
async function renderAddress(address, offset, token = routeToken) {
  if (!/^zel[0-9a-f]{68}$/.test(address)) {
    if (isCurrent(token)) {
      app.innerHTML = errorCard("Invalid address",
        new Error("A ZELES address must be zel + 68 lowercase hex characters."));
    }
    return;
  }
  try {
    const [info, staking, contract, txsData] = await Promise.all([
      rpcGetOptional(`/address/${encodeURIComponent(address)}`),
      rpcGetOptional(`/staking/${encodeURIComponent(address)}`),
      rpcGetOptional(`/contract/${encodeURIComponent(address)}`),
      rpcGetOptional(`/address/${encodeURIComponent(address)}/txs?limit=${PAGE_SIZE}&offset=${offset}`),
    ]);
    // A well-formed address always has a page: an account that never
    // received anything has balance 0 and an empty history (the node
    // answers exactly that). If /address itself failed but staking
    // or history answered, the endpoint is alive, so show the zero
    // page rather than "not found". Only when nothing answered at
    // all is this a connection problem — never claim the address
    // does not exist just because the RPC was unreachable.
    if (!info && !staking && !contract && !txsData) {
      throw new Error("Unable to connect to the network. Please try again shortly.");
    }
    const balance = info ? fmtZel(info, "balance_zel", "balance_base_units") : "0";
    const isContract = Boolean(info?.is_contract || contract);
    const contractInfo = contract || info?.contract || null;
    const stakingInfo = staking || null;
    const records = txsData?.transactions || [];
    const total = txsData?.total ?? records.length;
    const hasMore = offset + records.length < total;
    if (!isCurrent(token)) return;
    app.innerHTML = `
    <div class="page-head reveal">
      ${crumbs([{ label: "Explorer", href: "#/" }, { label: isContract ? "Contract" : "Address" }])}
      <h1>${isContract ? "Contract" : "Address"}
        ${stakingInfo?.is_validator ? (stakingInfo.jailed
          ? '<span class="badge jailed">Validator · Jailed</span>'
          : '<span class="badge active">Validator · Active</span>') : ""}</h1>
      <p class="id">${esc(address)} ${copyBtn(address)}</p>
      <div class="balance-line num"><img class="token-icon lg" src="icons/zel.svg" alt=""
        onerror="this.remove()">${esc(balance)}<small>ZEL</small></div>
      <div class="meta-row">
        <span class="meta-chip">Nonce <strong class="num">${esc(info?.nonce ?? 0)}</strong></span>
        <span class="meta-chip">Transactions <strong class="num">${esc(fmtInt(total))}</strong></span>
        ${stakingInfo?.is_validator
          ? `<span class="meta-chip"><a href="#/validator/${esc(address)}">Validator profile →</a></span>` : ""}
      </div></div>
    ${contractInfo ? `<section class="card flush reveal reveal-1">
      <div class="card-head"><h2>Contract</h2></div>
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
    ${stakingSection(stakingInfo)}
    <section class="card flush reveal reveal-2" style="margin-top:18px">
      <div class="card-head"><h2>${ICONS.tx}Transactions</h2>
        <span class="hint num">${esc(fmtInt(total))} total</span></div>
      ${records.length ? txTable(records) : emptyState("No transactions for this address yet.")}
      ${pager({ offset, hasMore, base: `#/address/${address}`, total, count: records.length })}
    </section>`;
  } catch (err) {
    if (isCurrent(token)) app.innerHTML = errorCard("Couldn't load address", err);
  }
}

// ---------- validators ----------
async function renderValidators(token = routeToken) {
  try {
    const data = await rpcGet("/validators");
    const validators = data.validators || [];
    if (Array.isArray(data.validators)) validatorCache = validators;
    const active = validators.filter((v) => !v.jailed).length;
    if (!isCurrent(token)) return;
    let totalStake = 0n;
    for (const v of validators) {
      try { totalStake += BigInt(v.total_stake_base_units ?? 0); } catch { /* ignore */ }
    }
    app.innerHTML = `
    <div class="page-head reveal">
      ${crumbs([{ label: "Explorer", href: "#/" }, { label: "Validators" }])}
      <h1>Validators</h1>
      <div class="meta-row">
        <span class="meta-chip">Active <strong class="num">${esc(active)} / ${esc(validators.length)}</strong></span>
        <span class="meta-chip">Total stake <strong class="num">${esc(fmtBase(totalStake.toString()))} ZEL</strong></span>
        <span class="meta-chip">Height <strong class="num">${esc(fmtInt(data.latest_height))}</strong></span>
        <span class="meta-chip">Finality <strong>≥ 2/3 of stake</strong></span>
      </div></div>
    <section class="card flush reveal reveal-1">${validatorsTable(validators)}</section>`;
  } catch (err) {
    if (isCurrent(token)) app.innerHTML = errorCard("Failed to load validators", err);
  }
}
async function renderValidator(address, token = routeToken) {
  try {
    const [data, detail, staking, info, txsData] = await Promise.all([
      rpcGetOptional("/validators"),
      rpcGetOptional(`/validator/${encodeURIComponent(address)}`),
      rpcGetOptional(`/staking/${encodeURIComponent(address)}`),
      rpcGetOptional(`/address/${encodeURIComponent(address)}`),
      rpcGetOptional(`/address/${encodeURIComponent(address)}/txs?limit=${PAGE_SIZE}&offset=0`),
    ]);
    const validators = data?.validators || [];
    if (Array.isArray(data?.validators)) validatorCache = validators;
    const v = detail?.address === address
      ? detail
      : validators.find((item) => item.address === address);
    if (!v && !staking?.is_validator) throw new Error("Validator not found.");
    let total = 0n;
    for (const item of validators) {
      try { total += BigInt(item.total_stake_base_units ?? 0); } catch { /* ignore */ }
    }
    let power = null;
    try {
      if (total > 0n && v) power = Number(BigInt(v.total_stake_base_units ?? 0) * 10000n / total) / 100;
    } catch { /* ignore */ }
    const jailed = v?.jailed ?? staking?.jailed;
    const records = txsData?.transactions || [];
    if (!isCurrent(token)) return;
    app.innerHTML = `
    <div class="page-head reveal">
      ${crumbs([{ label: "Explorer", href: "#/" }, { label: "Validators", href: "#/validators" },
        { label: "Validator" }])}
      <h1>Validator ${jailed
        ? '<span class="badge jailed">Jailed</span>'
        : '<span class="badge active">Active</span>'}</h1>
      <p class="id">${esc(address)} ${copyBtn(address)}</p>
      <div class="meta-row">
        ${power !== null ? `<span class="meta-chip">Voting power <strong class="num">${power.toFixed(2)}%</strong></span>` : ""}
        <span class="meta-chip">Total stake <strong class="num">${esc(v ? fmtZel(v, "total_stake_zel", "total_stake_base_units") : fmtBase(staking?.total_stake_as_validator_base_units))} ZEL</strong></span>
        <span class="meta-chip">Missed blocks <strong class="num">${esc(fmtInt(v?.missed_blocks ?? 0))}</strong></span>
        <span class="meta-chip"><a href="#/address/${esc(address)}">Address page →</a></span>
      </div></div>
    <section class="card flush reveal reveal-1"><div class="table-scroll"><table class="kv">
      <tr><th>Status</th><td>${jailed ? '<span class="badge jailed">Jailed</span>' : '<span class="badge active">Active</span>'}</td></tr>
      <tr><th>Total stake</th><td class="num">${esc(v ? fmtZel(v, "total_stake_zel", "total_stake_base_units") : fmtBase(staking?.total_stake_as_validator_base_units))} ZEL</td></tr>
      <tr><th>Voting power</th><td class="power-cell" style="max-width:340px">
        <span class="num">${power === null ? "—" : `${power.toFixed(2)}%`}</span>
        <span class="power-bar" role="img" aria-label="Voting power ${power === null ? "unknown" : `${power.toFixed(2)} percent`}">
          <span class="power-fill" style="display:block;width:${power === null ? 0 : Math.min(100, power)}%"></span></span></td></tr>
      <tr><th>Self-stake</th><td class="num">${esc(fmtBase(v?.self_stake_base_units ?? staking?.self_stake_base_units))} ZEL</td></tr>
      <tr><th>Pending reward</th><td class="num">${esc(fmtBase(v?.pending_reward_base_units ?? staking?.pending_reward_base_units))} ZEL</td></tr>
      <tr><th>Missed blocks</th><td class="num">${esc(fmtInt(v?.missed_blocks ?? 0))}</td></tr>
      ${v?.slashed_total_base_units !== undefined
        ? `<tr><th>Slashed total</th><td class="num">${esc(fmtBase(v.slashed_total_base_units))} ZEL</td></tr>` : ""}
      ${info ? `<tr><th>Balance</th><td class="num">${esc(fmtZel(info, "balance_zel", "balance_base_units"))} ZEL</td></tr>` : ""}
      ${v?.public_key ? `<tr><th>Public key</th><td class="mono">${esc(short(v.public_key, 24, 12))} ${copyBtn(v.public_key)}
        <span class="sub-note">ML-DSA-44 post-quantum key</span></td></tr>` : ""}
    </table></div></section>
    ${stakingSection(staking)}
    <section class="card flush reveal reveal-2" style="margin-top:18px">
      <div class="card-head"><h2>${ICONS.tx}Recent transactions</h2>
        <a class="view-all" href="#/address/${esc(address)}">All transactions <span class="arr">→</span></a></div>
      ${records.length ? txTable(records) : emptyState("No transactions for this validator yet.")}
    </section>`;
  } catch (err) {
    if (isCurrent(token)) app.innerHTML = errorCard("Validator not found", err);
  }
}

// ---------- routing & search ----------
function stopRefresh() {
  clearInterval(refreshTimer);
  refreshTimer = null;
}
function markNav(parts) {
  // Exactly one highlighted item: Validators on validator routes,
  // Explorer everywhere else in the explorer.
  const want = (parts[0] === "validators" || parts[0] === "validator")
    ? "#/validators" : "#/";
  document.querySelectorAll(".app-nav a").forEach((a) => {
    if (a.getAttribute("href") === want) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  });
}
function safeDecode(value) {
  try { return decodeURIComponent(value); } catch { return value; }
}
function parseOffset(raw) {
  const n = Number.parseInt(raw, 10);
  if (!Number.isFinite(n) || n <= 0) return 0;
  // Snap to a page boundary and clamp to a sane bound.
  return Math.min(Math.floor(n / PAGE_SIZE) * PAGE_SIZE, 1_000_000);
}
function route() {
  stopRefresh();
  const token = ++routeToken;
  const hash = location.hash.replace(/^#/, "") || "/";
  const [path, queryString] = hash.split("?");
  const parts = path.split("/").filter(Boolean).map(safeDecode);
  const params = new URLSearchParams(queryString || "");
  const offset = parseOffset(params.get("offset"));
  markNav(parts);
  if (parts.length === 0) {
    if (!homeMounted) skeleton(4);
    renderHome(token);
    refreshTimer = setInterval(() => {
      if (!document.hidden && (location.hash === "" || location.hash === "#/")) {
        renderHome(token);
      }
    }, REFRESH_MS);
  } else {
    homeMounted = false;
    homeSignature = null;
    skeleton();
    if (parts[0] === "blocks") {
      renderBlocks(offset, token);
    } else if (parts[0] === "txs") {
      renderTxs(offset, token);
    } else if (parts[0] === "block" && parts[1] !== undefined) {
      renderBlock(parts[1], token);
    } else if (parts[0] === "tx" && parts[1]) {
      renderTx(parts[1], token);
    } else if (parts[0] === "address" && parts[1]) {
      renderAddress(parts[1], offset, token);
    } else if (parts[0] === "validators") {
      renderValidators(token);
    } else if (parts[0] === "validator" && parts[1]) {
      renderValidator(parts[1], token);
    } else {
      app.innerHTML = errorCard("Page not recognized", new Error("Please check the link you opened."));
    }
  }
  window.scrollTo(0, 0);
}
window.addEventListener("hashchange", route);

const searchForm = document.getElementById("search-form");
const searchInput = document.getElementById("search-input");
const searchError = document.getElementById("search-error");
searchInput.addEventListener("input", () => { searchError.textContent = ""; });
function searchFail(message) {
  searchError.textContent = message;
  searchForm.classList.remove("shake");
  void searchForm.offsetWidth; // restart the shake animation
  searchForm.classList.add("shake");
  searchInput.focus();
}
// Search must navigate immediately for every input kind. The address
// branch used to await a /validators fetch before navigating; on a
// slow or dead RPC that took up to ~30s with zero feedback, so the
// Search button looked dead for addresses (Enter only appeared to
// work once the cache was warm). Validators are routed from the
// cache when known; otherwise the address page itself shows the
// validator badge and profile link.
searchForm.addEventListener("submit", (event) => {
  event.preventDefault();
  const raw = searchInput.value.trim();
  searchError.textContent = "";
  if (!raw) {
    searchFail("Enter a block height, transaction hash, or zel\u2026 address.");
  } else if (/^\d+$/.test(raw)) {
    location.hash = `#/block/${raw}`;
  } else if (/^[0-9a-fA-F]{64}$/.test(raw)) {
    location.hash = `#/tx/${raw.toLowerCase()}`;
  } else if (/^zel/i.test(raw)) {
    const input = raw.toLowerCase();
    if (!/^zel[0-9a-f]{68}$/.test(input)) {
      searchFail("A ZELES address must be zel + 68 lowercase hex characters.");
    } else if (sdkIsValidAddress && !sdkIsValidAddress(input)) {
      searchFail("Address checksum does not match \u2014 please check the address again.");
    } else {
      location.hash = (validatorCache || []).some((v) => v.address === input)
        ? `#/validator/${input}` : `#/address/${input}`;
    }
  } else {
    searchFail("Not recognized. Enter a block height, transaction hash (64 hex), or zel\u2026 address.");
  }
});

document.addEventListener("click", async (event) => {
  if (event.target.closest("[data-retry]")) {
    // Force a fresh discovery round first so Retry picks up rotated
    // endpoints and re-probes candidates instead of re-trying the
    // same stale URL, then re-render the current route.
    Promise.resolve(window.ZELES_REDISCOVER_ENDPOINTS?.(true))
      .catch(() => {})
      .then(() => route());
    return;
  }
  const btn = event.target.closest("[data-copy]");
  if (!btn) return;
  if (!btn.dataset.label) btn.dataset.label = btn.textContent;
  clearTimeout(btn._copyTimer);
  const reset = () => {
    btn.textContent = btn.dataset.label;
    btn.classList.remove("copied");
  };
  try {
    await navigator.clipboard.writeText(btn.dataset.copy);
    btn.textContent = "Copied";
    btn.classList.add("copied");
  } catch {
    btn.textContent = "Copy failed";
    btn.classList.remove("copied");
  }
  btn._copyTimer = setTimeout(reset, 1200);
});

// Discovery found a healthy endpoint after a rotation (or after our
// last fetch failed): adopt it and re-render so the page recovers on
// its own instead of staying on an error / stale data until reload.
window.addEventListener("zeles:endpoints", (event) => {
  const next = usableRpcUrl(event.detail?.rpcUrl);
  if (!next || RPC_OVERRIDE) return;
  if (next !== activeRpc || lastRpcFailed) {
    activeRpc = next;
    route();
  }
});

route();
