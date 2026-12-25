// Endpoint discovery: the public testnet node/faucet sit behind tunnels
// whose URLs change on restart, so the deployed env config goes stale.
// On load, fetch the operator-published endpoints file (updated whenever
// the tunnel changes) and the copy shipped with the site, in parallel,
// and merge them over the baked-in config (remote wins, shipped copy
// fills gaps, baked-in config is the last resort). Never blocks longer
// than the fetch timeout. Local hosts keep their baked-in config so a
// local devnet never points at the public testnet.
(function () {
  "use strict";
  var REMOTE = "https://raw.githubusercontent.com/Zeles-Chain/ZelesChain/main/endpoints.json";
  var localHost = /^(localhost|127\.|192\.168\.|10\.|172\.(1[6-9]|2\d|3[01])\.)/.test(location.hostname)
    || location.hostname === "";
  function valid(u) { return typeof u === "string" && /^https:\/\/[^\s]+$/.test(u); }
  function apply(data) {
    if (!data || typeof data !== "object") return false;
    window.ZELES_CONFIG = window.ZELES_CONFIG || {};
    var changed = false;
    if (valid(data.rpcUrl)) {
      window.ZELES_CONFIG.rpcUrl = data.rpcUrl.replace(/\/+$/, "");
      changed = true;
    }
    if (valid(data.faucetUrl)) {
      window.ZELES_CONFIG.faucetUrl = data.faucetUrl.replace(/\/+$/, "");
      changed = true;
    }
    if (typeof data.chainId === "string" && data.chainId) {
      window.ZELES_CONFIG.chainId = data.chainId;
      changed = true;
    }
    return changed;
  }
  function fetchJson(url, ms) {
    var ctl = new AbortController();
    var timer = setTimeout(function () { ctl.abort(); }, ms);
    return fetch(url, { signal: ctl.signal, cache: "no-store" })
      .then(function (r) { if (!r.ok) throw new Error(String(r.status)); return r.json(); })
      .finally(function () { clearTimeout(timer); });
  }
  window.ZELES_ENDPOINTS_READY = (async function () {
    if (localHost) return window.ZELES_CONFIG || {};
    var base = "";
    try {
      base = (document.currentScript && document.currentScript.src || "")
        .replace(/endpoints\.js.*$/, "");
    } catch (e) { /* fall through with relative base */ }
    var stamp = "?t=" + Date.now();
    var results = await Promise.allSettled([
      fetchJson(REMOTE + stamp, 2500),
      fetchJson(base + "endpoints.json" + stamp, 2500),
    ]);
    // Shipped copy first, operator-published remote overrides it.
    if (results[1].status === "fulfilled") apply(results[1].value);
    if (results[0].status === "fulfilled") apply(results[0].value);
    return window.ZELES_CONFIG || {};
  })();
})();
