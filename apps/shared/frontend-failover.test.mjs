// Regression tests for the frontend endpoint-failover fixes:
// faucet stuck on "service unavailable", explorer search/address on a
// stale RPC, copy-seed toast, and the account-picker active label.
//
// Run: node --test apps/shared/frontend-failover.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const read = (rel) => readFileSync(path.join(root, rel), "utf8");
const slice = (src, from, to) => {
  const a = src.indexOf(from);
  const b = src.indexOf(to, a);
  assert.ok(a !== -1 && b !== -1, `markers not found: ${from} .. ${to}`);
  return src.slice(a, b);
};
const jsonRes = (status, data) => ({
  ok: status >= 200 && status < 300,
  status,
  json: async () => data,
});
const htmlRes = (status) => ({
  ok: status >= 200 && status < 300,
  status,
  json: async () => { throw new Error("not json"); },
});

// ---------- endpoint discovery (apps/shared/endpoints.js) ----------
function loadEndpoints(fetchImpl, config = {}, seed = {}) {
  const store = new Map(Object.entries(seed));
  const window = {
    ZELES_CONFIG: { chainId: "zeles-testnet-1", ...config },
    dispatchEvent: () => true,
    addEventListener: () => {},
  };
  const sandbox = {
    window,
    location: { hostname: "zeleschain.vercel.app", origin: "https://zeleschain.vercel.app" },
    document: {
      currentScript: { src: "https://zeleschain.vercel.app/endpoints.js" },
      hidden: false,
      addEventListener: () => {},
    },
    localStorage: {
      getItem: (k) => store.get(k) ?? null,
      setItem: (k, v) => store.set(k, v),
      removeItem: (k) => store.delete(k),
    },
    fetch: fetchImpl,
    AbortController,
    CustomEvent: class { constructor(type, opts) { this.type = type; this.detail = opts?.detail; } },
    setInterval: () => 0,
    setTimeout,
    clearTimeout,
    console,
  };
  vm.createContext(sandbox);
  vm.runInContext(read("apps/shared/endpoints.js"), sandbox);
  window.__store = store;
  return window;
}

test("endpoints: fixed same-origin proxy, legacy stored tunnels dropped", async () => {
  const window = loadEndpoints(async () => { throw new Error("no fetch expected"); },
    {}, { "zeles.rpcUrl": "https://dead-tunnel.example", "zeles.faucetUrl": "https://dead.example" });
  await window.ZELES_ENDPOINTS_READY;
  assert.equal(window.ZELES_CONFIG.rpcUrl, "https://zeleschain.vercel.app/api/rpc");
  assert.equal(window.ZELES_CONFIG.faucetUrl, "https://zeleschain.vercel.app/api/faucet");
  assert.equal(window.ZELES_CONFIG.rpcUrls.join(","), "https://zeleschain.vercel.app/api/rpc");
  assert.equal(window.__store.has("zeles.rpcUrl"), false);
  assert.equal(window.__store.has("zeles.faucetUrl"), false);
});

test("pages: cache-busted endpoint scripts and no-store deployment headers", () => {
  for (const file of [
    "apps/web-wallet/index.html",
    "apps/explorer/index.html",
    "apps/faucet/public/index.html",
    "scripts/devnet-home.html",
  ]) {
    assert.match(read(file), /endpoints\.js\?v=/, file);
    assert.match(read(file), /config\.js\?v=/, file);
  }
  const vercel = JSON.parse(read("vercel.json"));
  const sources = vercel.headers.map((h) => h.source);
  for (const source of ["/", "/wallet/(.*)", "/explorer/(.*)", "/faucet/(.*)"]) {
    assert.ok(sources.includes(source), source);
  }
  const home = read("scripts/devnet-home.html");
  assert.ok(home.includes("function rpcCandidates()"));
  assert.ok(home.includes('window.addEventListener("zeles:endpoints"'));
});

// ---------- explorer RPC failover + search ----------
function loadExplorerRpc(fetchImpl, rpcUrls) {
  const src = read("apps/explorer/app.js");
  const code = `
    const query = { get: () => null };
    const DEPLOY_CONFIG = {};
    const LOCAL_HOST = false;
    const storageGet = () => null;
    function usableRpcUrl(v) {
      if (!v || typeof v !== "string") return null;
      try { const u = new URL(v); if (u.protocol !== "https:") return null; }
      catch { return null; }
      return v.replace(/\\/+$/, "");
    }
    ${slice(src, "// The RPC endpoint is NOT frozen", "const REFRESH_MS")}
    ${slice(src, "const sleep = (ms)", "function loadSwapConfig()")}
    globalThis.__api = { rpcGet, rpcCandidates, get activeRpc() { return activeRpc; } };
  `;
  const sandbox = {
    window: { ZELES_CONFIG: { rpcUrls }, ZELES_REDISCOVER_ENDPOINTS: async () => {} },
    fetch: fetchImpl,
    AbortController,
    URL,
    setTimeout,
    clearTimeout,
    console,
  };
  vm.createContext(sandbox);
  vm.runInContext(code, sandbox);
  return sandbox.__api;
}

test("explorer: fetch fails over past a dead-tunnel candidate to the healthy one", async () => {
  const calls = [];
  const api = loadExplorerRpc(async (url) => {
    calls.push(url);
    if (url.startsWith("https://rpc-stale.example")) return htmlRes(404);
    return jsonRes(200, { balance_zel: "0", balance_base_units: "0", nonce: 0 });
  }, ["https://rpc-stale.example", "https://rpc-good.example"]);
  const info = await api.rpcGet("/address/zel" + "0".repeat(68));
  assert.equal(info.balance_zel, "0");
  assert.equal(api.activeRpc, "https://rpc-good.example");
  assert.equal(calls.length, 2);
});

test("explorer: a definitive JSON 404 from the node is not retried elsewhere", async () => {
  const calls = [];
  const api = loadExplorerRpc(async (url) => {
    calls.push(url);
    return jsonRes(404, { error: "tx not found" });
  }, ["https://rpc-a.example", "https://rpc-b.example"]);
  await assert.rejects(api.rpcGet("/tx/abc"), /tx not found/);
  assert.equal(calls.length, 1);
});

test("explorer: Search navigates to an address synchronously (button works)", () => {
  const src = read("apps/explorer/app.js");
  let handler = null;
  const address = "zel" + "a".repeat(68);
  const sandbox = {
    searchForm: { addEventListener: (ev, fn) => { handler = fn; }, classList: { add() {}, remove() {} } },
    searchInput: { value: address, focus() {} },
    searchError: { textContent: "" },
    location: { hash: "" },
    validatorCache: null,
    sdkIsValidAddress: () => true,
    searchFail: (m) => { throw new Error(`searchFail: ${m}`); },
    console,
  };
  vm.createContext(sandbox);
  vm.runInContext(
    slice(src, "// Search must navigate immediately", 'document.addEventListener("click"'),
    sandbox,
  );
  assert.ok(handler, "submit handler registered");
  handler({ preventDefault() {} });
  // No await, no fetch: the hash is already set when the handler returns.
  assert.equal(sandbox.location.hash, `#/address/${address}`);
});

test("explorer: zero-balance address renders balance 0, not 'Address not found'", () => {
  const src = read("apps/explorer/app.js");
  assert.ok(!src.includes('"Address not found"'), "no Address not found path");
  assert.ok(src.includes('const balance = info ? fmtZel(info, "balance_zel", "balance_base_units") : "0";'));
  assert.ok(src.includes('errorCard("Couldn\'t load address"'));
});

// ---------- faucet status failover / retry / claim enable ----------
function loadFaucet(statusImpl) {
  const html = read("apps/faucet/public/index.html");
  const elements = new Map();
  const el = (id) => {
    if (!elements.has(id)) {
      elements.set(id, {
        id, textContent: "", innerHTML: "", hidden: false, disabled: true,
        value: "", classList: { add() {}, remove() {}, toggle() {} },
        listeners: {},
        addEventListener(ev, fn) { this.listeners[ev] = fn; },
      });
    }
    return elements.get(id);
  };
  const fetchCalls = [];
  const rediscoverCalls = [];
  const address = "zel" + "b".repeat(68);
  el("address").value = address;
  const prelude = `
    var serviceState = "loading";
    var statusData = null;
    var captchaEnabled = false;
    var cooldownSecs = 0;
    var claiming = false;
    var cooldownEndsAt = 0;
    var statusRetryTimer = null;
    var apiBase = "https://faucet-a.example";
    var onStaticSite = true;
    var statusEl = document.getElementById("status");
    var addressEl = document.getElementById("address");
    var btn = document.getElementById("claim-btn");
    function usableApiUrl(u) { return u || ""; }
    function apiCandidates() {
      return ["https://faucet-a.example", "https://faucet-b.example"];
    }
    function hasField(v) { return v !== undefined && v !== null && v !== ""; }
    function fmtAmount(v) { return String(v); }
    function fmtCooldown(s) { return s + " seconds"; }
    function fmtClock(s) { return String(Math.ceil(s)); }
    function esc(s) { return String(s ?? ""); }
    function sanitizeMsg(s) { return String(s ?? ""); }
    function loadTurnstile() {}
  `;
  const code = prelude
    + slice(html, "// One place decides the claim button", "// Presentation:")
    + slice(html, "var statusLoading = false;", 'addressEl.addEventListener("input"')
    + `globalThis.__api = {
         loadStatus, updateClaimButton,
         get serviceState() { return serviceState; },
         get apiBase() { return apiBase; },
       };`;
  const sandbox = {
    document: { getElementById: el },
    window: {
      addEventListener: () => {},
      ZELES_REDISCOVER_ENDPOINTS: (force) => {
        rediscoverCalls.push(force === true);
        return Promise.resolve();
      },
    },
    // fetchWithTimeout is a free variable in the page script; the vm
    // sandbox properties become its globals.
    fetchWithTimeout: (url) => {
      fetchCalls.push(url);
      return statusImpl(url);
    },
    // Long auto-refresh timers must not keep the test process alive.
    setTimeout: (fn, ms, ...args) => (ms >= 1000 ? 0 : setTimeout(fn, ms, ...args)),
    clearTimeout, setInterval: () => 0, clearInterval, console, Promise,
  };
  vm.createContext(sandbox);
  vm.runInContext(code, sandbox);
  return { api: sandbox.__api, el, fetchCalls, rediscoverCalls, address };
}
const tick = () => new Promise((r) => setTimeout(r, 10));

test("faucet: status fails over past 429/dead candidates and enables claim", async () => {
  const { api, el } = loadFaucet(async (url) => {
    if (url.startsWith("https://faucet-a.example")) return jsonRes(429, { error: "slow down" });
    return jsonRes(200, { amount_zel: "10", cooldown_secs: 3600, balance_zel: "100", chain_id: "zeles-testnet-1" });
  });
  api.loadStatus();
  await tick();
  assert.equal(api.serviceState, "available");
  assert.equal(api.apiBase, "https://faucet-b.example");
  // Valid address + healthy status => claim button enabled.
  assert.equal(el("claim-btn").disabled, false);
  assert.match(el("claim-btn").textContent, /Claim 10 ZEL/);
});

test("faucet: Retry forces rediscovery and starts from another candidate", async () => {
  let bHealthy = false;
  const { api, el, fetchCalls, rediscoverCalls } = loadFaucet(async (url) => {
    if (url.startsWith("https://faucet-b.example") && bHealthy) {
      return jsonRes(200, { amount_zel: "10", cooldown_secs: 3600, chain_id: "zeles-testnet-1" });
    }
    return htmlRes(502); // dead tunnel on both, at first
  });
  api.loadStatus();
  await tick();
  assert.equal(api.serviceState, "unavailable");
  assert.equal(el("claim-btn").disabled, true);
  const callsBefore = fetchCalls.length;

  bHealthy = true;
  el("status-retry").listeners.click();
  await tick();
  assert.ok(rediscoverCalls.includes(true), "retry forced a discovery round");
  // Rotated: the retry round starts with faucet-b, not faucet-a again.
  assert.ok(fetchCalls[callsBefore].startsWith("https://faucet-b.example"),
    `retry started at ${fetchCalls[callsBefore]}`);
  assert.equal(api.serviceState, "available");
  assert.equal(el("claim-btn").disabled, false);
});

// ---------- wallet: copy toast + account picker label ----------
test("wallet: copy feedback shows a prominent toast; picker re-renders after switch", () => {
  const app = read("apps/web-wallet/app.js");
  const css = read("apps/web-wallet/style.css");
  assert.ok(app.includes('showCopyToast(copied'), "copyText shows the toast");
  assert.ok(app.includes('"Copied to clipboard"'));
  assert.ok(css.includes(".copy-toast.show"), "toast has a visible state");
  assert.ok(css.includes("position:fixed"), "toast is fixed/visible anywhere");
  const switchBody = slice(app, '$("btn-switch-account").addEventListener', '$("btn-add-token-toggle")');
  assert.ok(switchBody.includes("renderAccountPicker()"),
    "switch handler re-renders picker so the active label moves");
  assert.ok(app.includes('aria-current=\\"true\\"'), "active account marked for AT");
});
