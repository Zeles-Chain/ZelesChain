// Endpoint discovery with auto-recovery.
//
// The public testnet node/faucet sit behind tunnels whose URLs change on
// restart, so any baked-in config goes stale. This script keeps the page
// pointed at a live endpoint without a reload:
//
//   1. On load it immediately applies the last known-healthy endpoints
//      from localStorage (instant, no waiting), then runs discovery.
//   2. Discovery fetches the operator-published endpoints file and the
//      copy shipped with the site. Each may carry rpcUrls/faucetUrls
//      arrays (preferred) or the legacy rpcUrl/faucetUrl strings.
//   3. Every candidate is health-checked (RPC GET /network, faucet
//      GET /api/status, short timeout, chain_id must match when known)
//      and the first healthy one in published order wins. The winner is
//      cached in localStorage for the next visit.
//   4. Discovery re-runs every 30 seconds, when the browser comes back
//      online, and whenever a page calls
//      window.ZELES_REDISCOVER_ENDPOINTS() after a failed fetch.
//   5. Whenever the active endpoint changes, window.ZELES_CONFIG is
//      updated (rpcUrl/faucetUrl plus the full ordered rpcUrls/
//      faucetUrls candidate lists, active first) and a
//      "zeles:endpoints" CustomEvent is dispatched on window so pages
//      can retry against the fresh endpoint.
//
// window.ZELES_ENDPOINTS_READY resolves with the config after the first
// discovery round, but never blocks longer than a few seconds; if
// discovery is still running, pages proceed with the cached/baked
// config and get the event when discovery lands. Local hosts keep
// their baked-in config so a local devnet never points at the public
// testnet.
(function () {
  "use strict";
  var REMOTE = "https://raw.githubusercontent.com/Zeles-Chain/ZelesChain/main/endpoints.json";
  var CACHE_RPC = "zeles.endpoints.rpcUrl";
  var CACHE_FAUCET = "zeles.endpoints.faucetUrl";
  var FETCH_TIMEOUT_MS = 2500;
  var PROBE_TIMEOUT_MS = 2500;
  var READY_CAP_MS = 3500;
  var REDISCOVER_MS = 30000;
  var MIN_ROUND_GAP_MS = 4000;

  var localHost = /^(localhost|127\.|192\.168\.|10\.|172\.(1[6-9]|2\d|3[01])\.)/.test(location.hostname)
    || location.hostname === "";

  window.ZELES_CONFIG = window.ZELES_CONFIG || {};
  var config = window.ZELES_CONFIG;

  function valid(u) { return typeof u === "string" && /^https:\/\/[^\s]+$/.test(u.trim()); }
  function norm(u) { return u.trim().replace(/\/+$/, ""); }
  function cacheGet(key) {
    try {
      var v = localStorage.getItem(key);
      return valid(v) ? norm(v) : "";
    } catch (e) { return ""; }
  }
  function cacheSet(key, value) {
    try { localStorage.setItem(key, value); } catch (e) { /* private mode */ }
  }
  // Ordered, de-duplicated candidate list from one endpoints payload:
  // the array form first, then the legacy singular field.
  function listFrom(data, plural, singular) {
    var out = [];
    if (!data || typeof data !== "object") return out;
    var raw = Array.isArray(data[plural]) ? data[plural] : [];
    for (var i = 0; i < raw.length; i++) {
      if (valid(raw[i]) && out.indexOf(norm(raw[i])) === -1) out.push(norm(raw[i]));
    }
    if (valid(data[singular]) && out.indexOf(norm(data[singular])) === -1) {
      out.push(norm(data[singular]));
    }
    return out;
  }
  function mergeLists() {
    var out = [];
    for (var a = 0; a < arguments.length; a++) {
      var list = arguments[a] || [];
      for (var i = 0; i < list.length; i++) {
        if (list[i] && out.indexOf(list[i]) === -1) out.push(list[i]);
      }
    }
    return out;
  }
  function fetchWithTimeout(url, ms) {
    var ctl = new AbortController();
    var timer = setTimeout(function () { ctl.abort(); }, ms);
    return fetch(url, { signal: ctl.signal, cache: "no-store" })
      .finally(function () { clearTimeout(timer); });
  }
  function fetchJson(url, ms) {
    return fetchWithTimeout(url, ms).then(function (r) {
      if (!r.ok) throw new Error(String(r.status));
      return r.json();
    });
  }
  // A candidate is healthy when its status endpoint answers in time
  // (429 still proves the service is up) and, when both sides name a
  // chain, the chain matches the one this site is configured for.
  function probe(base, path, chainId) {
    return fetchWithTimeout(base + path, PROBE_TIMEOUT_MS).then(function (r) {
      if (r.status === 429) return true;
      if (!r.ok) return false;
      return r.json().catch(function () { return null; }).then(function (data) {
        if (!data || typeof data !== "object") return false;
        var reported = data.chain_id || data.chainId || "";
        if (chainId && reported && reported !== chainId) return false;
        return true;
      });
    }).catch(function () { return false; });
  }
  function pickHealthy(candidates, path, chainId) {
    if (!candidates.length) return Promise.resolve("");
    return Promise.all(candidates.map(function (c) {
      return probe(c, path, chainId);
    })).then(function (results) {
      for (var i = 0; i < candidates.length; i++) {
        if (results[i]) return candidates[i];
      }
      return "";
    });
  }

  // Baked-in config (config.js) is the last resort; capture it before
  // discovery overwrites anything.
  var baked = {
    rpc: mergeLists(listFrom(config, "rpcUrls", "rpcUrl")),
    faucet: mergeLists(listFrom(config, "faucetUrls", "faucetUrl")),
    chainId: typeof config.chainId === "string" ? config.chainId : "",
  };

  function apply(rpcUrl, faucetUrl, rpcUrls, faucetUrls, chainId) {
    var changed =
      (rpcUrl && config.rpcUrl !== rpcUrl) ||
      (faucetUrl && config.faucetUrl !== faucetUrl) ||
      (chainId && config.chainId !== chainId) ||
      JSON.stringify(config.rpcUrls || []) !== JSON.stringify(rpcUrls) ||
      JSON.stringify(config.faucetUrls || []) !== JSON.stringify(faucetUrls);
    if (rpcUrl) config.rpcUrl = rpcUrl;
    if (faucetUrl) config.faucetUrl = faucetUrl;
    if (chainId) config.chainId = chainId;
    config.rpcUrls = rpcUrls;
    config.faucetUrls = faucetUrls;
    if (changed) {
      try {
        window.dispatchEvent(new CustomEvent("zeles:endpoints", {
          detail: {
            rpcUrl: config.rpcUrl || "",
            faucetUrl: config.faucetUrl || "",
            rpcUrls: rpcUrls.slice(),
            faucetUrls: faucetUrls.slice(),
            chainId: config.chainId || "",
          },
        }));
      } catch (e) { /* very old browser: config is still updated */ }
    }
    return changed;
  }
  // Candidate list with the active endpoint first, so pages that fail
  // over simply walk the list from the top.
  function activeFirst(active, candidates) {
    if (!active) return candidates.slice();
    return mergeLists([active], candidates);
  }

  var inFlight = null;
  var lastRoundAt = 0;
  function discover() {
    if (localHost) return Promise.resolve(config);
    if (inFlight) return inFlight;
    var now = Date.now();
    if (now - lastRoundAt < MIN_ROUND_GAP_MS) return Promise.resolve(config);
    lastRoundAt = now;

    var base = "";
    try {
      base = (document.currentScript && document.currentScript.src || "")
        .replace(/endpoints\.js.*$/, "");
    } catch (e) { /* fall through with relative base */ }
    // currentScript is only set during initial execution; remember the
    // shipped-copy URL from the first round for later rounds.
    if (base) discover.shippedUrl = base + "endpoints.json";
    var shippedUrl = discover.shippedUrl || "endpoints.json";
    var stamp = "?t=" + now;

    inFlight = Promise.allSettled([
      fetchJson(REMOTE + stamp, FETCH_TIMEOUT_MS),
      fetchJson(shippedUrl + stamp, FETCH_TIMEOUT_MS),
    ]).then(function (results) {
      var remote = results[0].status === "fulfilled" ? results[0].value : null;
      var shipped = results[1].status === "fulfilled" ? results[1].value : null;
      var chainId =
        (remote && typeof remote.chainId === "string" && remote.chainId) ||
        (shipped && typeof shipped.chainId === "string" && shipped.chainId) ||
        config.chainId || baked.chainId || "";
      // Published order wins; the last healthy endpoint outranks the
      // shipped copy (which may be older than the cache); baked-in
      // config is the final fallback.
      var rpcCandidates = mergeLists(
        listFrom(remote, "rpcUrls", "rpcUrl"),
        [cacheGet(CACHE_RPC)],
        listFrom(shipped, "rpcUrls", "rpcUrl"),
        baked.rpc
      );
      var faucetCandidates = mergeLists(
        listFrom(remote, "faucetUrls", "faucetUrl"),
        [cacheGet(CACHE_FAUCET)],
        listFrom(shipped, "faucetUrls", "faucetUrl"),
        baked.faucet
      );
      return Promise.all([
        pickHealthy(rpcCandidates, "/network", chainId),
        pickHealthy(faucetCandidates, "/api/status", chainId),
      ]).then(function (picked) {
        var rpcUrl = picked[0];
        var faucetUrl = picked[1];
        if (rpcUrl) cacheSet(CACHE_RPC, rpcUrl);
        if (faucetUrl) cacheSet(CACHE_FAUCET, faucetUrl);
        // Nothing healthy: keep the current endpoint rather than
        // flapping to a dead candidate; on first load, surface the
        // best candidate so pages have something to retry against
        // while periodic discovery keeps looking.
        if (!rpcUrl) rpcUrl = valid(config.rpcUrl) ? norm(config.rpcUrl) : (rpcCandidates[0] || "");
        if (!faucetUrl) faucetUrl = valid(config.faucetUrl) ? norm(config.faucetUrl) : (faucetCandidates[0] || "");
        apply(
          rpcUrl, faucetUrl,
          activeFirst(rpcUrl, rpcCandidates),
          activeFirst(faucetUrl, faucetCandidates),
          chainId
        );
        return config;
      });
    }).catch(function () {
      return config;
    }).finally(function () {
      inFlight = null;
    });
    return inFlight;
  }

  // Pages call this after a failed fetch so recovery starts now
  // instead of at the next periodic round.
  window.ZELES_REDISCOVER_ENDPOINTS = function () { return discover(); };

  if (localHost) {
    window.ZELES_ENDPOINTS_READY = Promise.resolve(config);
    return;
  }

  // Instant start from the last healthy endpoints, before any network.
  var cachedRpc = cacheGet(CACHE_RPC);
  var cachedFaucet = cacheGet(CACHE_FAUCET);
  if (cachedRpc || cachedFaucet) {
    apply(
      cachedRpc || (valid(config.rpcUrl) ? norm(config.rpcUrl) : ""),
      cachedFaucet || (valid(config.faucetUrl) ? norm(config.faucetUrl) : ""),
      activeFirst(cachedRpc, mergeLists([cachedRpc], baked.rpc)),
      activeFirst(cachedFaucet, mergeLists([cachedFaucet], baked.faucet)),
      ""
    );
  }

  var firstRound = discover();
  window.ZELES_ENDPOINTS_READY = Promise.race([
    firstRound,
    new Promise(function (resolve) {
      setTimeout(function () { resolve(config); }, READY_CAP_MS);
    }),
  ]).then(function () { return config; });

  setInterval(function () {
    if (!document.hidden) discover();
  }, REDISCOVER_MS);
  window.addEventListener("online", function () { discover(); });
  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) discover();
  });
})();
