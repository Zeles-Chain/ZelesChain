// Endpoint discovery: the public testnet node/faucet sit behind tunnels
// whose URLs change on restart, so the deployed env config goes stale.
// On load, fetch the operator-published endpoints file (updated whenever
// the tunnel changes) and merge it over the baked-in config. Falls back
// to the baked-in config, then to the endpoints file shipped with the
// site. Never blocks longer than the fetch timeout.
(function () {
  "use strict";
  var REMOTE = "https://raw.githubusercontent.com/Zeles-Chain/ZelesChain/main/endpoints.json";
  var localHost = /^(localhost|127\.|192\.168\.|10\.)/.test(location.hostname);
  function valid(u) { return typeof u === "string" && /^https:\/\/[^\s]+$/.test(u); }
  function apply(data) {
    if (!data || !valid(data.rpcUrl)) return false;
    window.ZELES_CONFIG = window.ZELES_CONFIG || {};
    window.ZELES_CONFIG.rpcUrl = data.rpcUrl.replace(/\/+$/, "");
    if (valid(data.faucetUrl)) window.ZELES_CONFIG.faucetUrl = data.faucetUrl.replace(/\/+$/, "");
    if (typeof data.chainId === "string" && data.chainId) window.ZELES_CONFIG.chainId = data.chainId;
    return true;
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
    try {
      if (apply(await fetchJson(REMOTE + "?t=" + Date.now(), 2500))) return window.ZELES_CONFIG;
    } catch (e) { /* fall through */ }
    var cfg = window.ZELES_CONFIG || {};
    if (!valid(cfg.rpcUrl)) {
      try {
        var base = (document.currentScript && document.currentScript.src || "").replace(/endpoints\.js.*$/, "");
        apply(await fetchJson(base + "endpoints.json?t=" + Date.now(), 2500));
      } catch (e) { /* baked-in config stands */ }
    }
    return window.ZELES_CONFIG || {};
  })();
})();
