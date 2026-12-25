// Endpoint discovery with auto-recovery.
//
// The public testnet node/faucet sit behind tunnels whose URLs change on
// restart, so any baked-in config goes stale. This script keeps the page
// pointed at a live endpoint without a reload:
//
//   1. Stored Settings/cache endpoints are candidates only. They are
//      never applied blindly: an old tunnel in an old browser profile
//      must pass the same health check as every other candidate.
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
  // Legacy/manual Settings keys written by older wallet versions.
  var SETTINGS_RPC = "zeles.rpcUrl";
  var SETTINGS_FAUCET = "zeles.faucetUrl";
  var FETCH_TIMEOUT_MS = 3000;
  // The faucet /api/status proxies an RPC round-trip through a tunnel,
  // so a healthy candidate can legitimately take several seconds.
  // Probing with too short a timeout marks every candidate dead and
  // leaves pages stuck on a stale endpoint.
  var PROBE_TIMEOUT_MS = 8000;
  var READY_CAP_MS = 12000;
  var REDISCOVER_MS = 60000;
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
  function cacheRemove(key) {
    try { localStorage.removeItem(key); } catch (e) { /* private mode */ }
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
  // Probe score for one candidate:
  //   2 = status endpoint answered OK (and the chain matches when
  //       both sides name one) — genuinely healthy;
  //   1 = 429: the service is up but rate-limiting, so it must never
  //       outrank a candidate that answered OK (pages treat a 429
  //       status as unavailable, so picking it first while a healthy
  //       candidate exists wedges them on "unavailable");
  //   0 = dead, wrong chain, or a non-JSON answer (dead tunnels often
  //       serve an HTML error page, sometimes even with a 200).
  function probe(base, path, chainId) {
    return fetchWithTimeout(base + path, PROBE_TIMEOUT_MS).then(function (r) {
      if (r.status === 429) return 1;
      if (!r.ok) return 0;
      return r.json().catch(function () { return null; }).then(function (data) {
        if (!data || typeof data !== "object") return 0;
        var reported = data.chain_id || data.chainId || "";
        if (chainId && reported && reported !== chainId) return 0;
        return 2;
      });
    }).catch(function () { return 0; });
  }
  // Detailed selection returns probe scores too, so callers can
  // discard/replace stored endpoints that proved dead. A manual
  // Settings endpoint wins only when healthy; otherwise a healthy
  // sticky/discovery candidate wins. Sticky avoids tunnel flapping.
  function pickHealthy(candidates, path, chainId, sticky, preferred) {
    if (!candidates.length) {
      return Promise.resolve({ url: "", score: 0, scores: {} });
    }
    var scores = {};
    function record(url, score) { scores[url] = score; return score; }
    function full() {
      var rest = candidates.filter(function (c) { return !(c in scores); });
      return Promise.all(rest.map(function (c) {
        return probe(c, path, chainId).then(function (score) {
          return record(c, score);
        });
      })).then(function () {
        var best = 0;
        candidates.forEach(function (c) {
          if ((scores[c] || 0) > best) best = scores[c];
        });
        var winner = "";
        if (best) {
          for (var i = 0; i < candidates.length; i++) {
            if (scores[candidates[i]] === best) { winner = candidates[i]; break; }
          }
        }
        return { url: winner, score: best, scores: scores };
      });
    }
    var preferredProbe = preferred && candidates.indexOf(preferred) !== -1
      ? probe(preferred, path, chainId).then(function (score) {
          return record(preferred, score);
        })
      : Promise.resolve(0);
    return preferredProbe.then(function (preferredScore) {
      if (preferredScore === 2) {
        return { url: preferred, score: 2, scores: scores };
      }
      if (sticky && sticky !== preferred &&
          candidates.indexOf(sticky) !== -1) {
        return probe(sticky, path, chainId).then(function (stickyScore) {
          record(sticky, stickyScore);
          if (stickyScore === 2) {
            return { url: sticky, score: 2, scores: scores };
          }
          return full();
        });
      }
      return full();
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
  // force=true is an explicit user Retry: bypass the throttle so the
  // retry really re-reads the published endpoints and re-probes,
  // instead of handing back the same stale config. A forced call
  // during a running round queues one fresh round after it, since
  // that round may have started before the endpoints rotated.
  function discover(force) {
    if (localHost) return Promise.resolve(config);
    if (inFlight) {
      return force
        ? inFlight.then(function () { return discover(true); })
        : inFlight;
    }
    var now = Date.now();
    if (!force && now - lastRoundAt < MIN_ROUND_GAP_MS) {
      return Promise.resolve(config);
    }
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
      // Manual Settings endpoints are preferred only after proving
      // healthy. Published endpoints come next, then discovery cache,
      // shipped copy, and baked config. This migrates old profiles:
      // dead trycloudflare/tunnel values in zeles.rpcUrl,
      // zeles.faucetUrl, or zeles.endpoints.* cannot wedge a page.
      var settingsRpc = cacheGet(SETTINGS_RPC);
      var settingsFaucet = cacheGet(SETTINGS_FAUCET);
      var cachedRpc = cacheGet(CACHE_RPC);
      var cachedFaucet = cacheGet(CACHE_FAUCET);
      var publishedRpc = mergeLists(
        listFrom(remote, "rpcUrls", "rpcUrl"),
        listFrom(shipped, "rpcUrls", "rpcUrl")
      );
      var publishedFaucet = mergeLists(
        listFrom(remote, "faucetUrls", "faucetUrl"),
        listFrom(shipped, "faucetUrls", "faucetUrl")
      );
      var rpcCandidates = mergeLists(
        [settingsRpc], publishedRpc, [cachedRpc], baked.rpc
      );
      var faucetCandidates = mergeLists(
        [settingsFaucet], publishedFaucet, [cachedFaucet], baked.faucet
      );
      return Promise.all([
        pickHealthy(rpcCandidates, "/network", chainId,
          config.rpcUrl || cachedRpc, settingsRpc),
        pickHealthy(faucetCandidates, "/api/status", chainId,
          config.faucetUrl || cachedFaucet, settingsFaucet),
      ]).then(function (picked) {
        function settle(result, candidates, published, settings, cached,
                        settingsKey, cacheKey) {
          var winner = result.score === 2 ? result.url : "";
          var fallback = published[0] || candidates.find(function (c) {
            return c !== settings && c !== cached;
          }) || "";
          if (winner) {
            cacheSet(cacheKey, winner);
            // A dead/different manual value is replaced with the
            // healthy endpoint actually in use. A healthy manual
            // endpoint is left untouched and remains preferred.
            if (settings && settings !== winner) {
              cacheSet(settingsKey, winner);
            }
            return {
              url: winner,
              list: activeFirst(winner, candidates.filter(function (c) {
                return result.scores[c] !== 0;
              })),
            };
          }
          // No healthy winner: do not keep dead stored values at the
          // front. Replace them with the freshest published candidate
          // (or remove them when there is no replacement), and expose
          // published candidates first for page-level failover.
          if (settings && result.scores[settings] === 0) {
            if (fallback) cacheSet(settingsKey, fallback);
            else cacheRemove(settingsKey);
          }
          if (cached && result.scores[cached] === 0) {
            if (fallback) cacheSet(cacheKey, fallback);
            else cacheRemove(cacheKey);
          }
          var list = mergeLists(published, candidates.filter(function (c) {
            return result.scores[c] !== 0;
          }), baked.rpc.concat(baked.faucet));
          // The merge above is narrowed by the caller-specific list
          // below; keep only candidates for this service.
          list = list.filter(function (c) {
            return candidates.indexOf(c) !== -1;
          });
          if (!list.length) list = published.slice();
          return { url: list[0] || fallback || "", list: list };
        }
        var rpc = settle(picked[0], rpcCandidates, publishedRpc,
          settingsRpc, cachedRpc, SETTINGS_RPC, CACHE_RPC);
        var faucet = settle(picked[1], faucetCandidates, publishedFaucet,
          settingsFaucet, cachedFaucet, SETTINGS_FAUCET, CACHE_FAUCET);
        apply(rpc.url, faucet.url, rpc.list, faucet.list, chainId);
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
  // instead of at the next periodic round. Pass true for an explicit
  // user Retry, which must not be throttled into a no-op.
  window.ZELES_REDISCOVER_ENDPOINTS = function (force) {
    return discover(force === true);
  };

  if (localHost) {
    window.ZELES_ENDPOINTS_READY = Promise.resolve(config);
    return;
  }

  // Do not apply stored endpoints before health validation. Pages
  // awaiting ZELES_ENDPOINTS_READY therefore cannot start on a dead
  // tunnel from an old profile; discovery publishes the winner and
  // the zeles:endpoints event for anything already running.
  config.rpcUrl = baked.rpc[0] || "";
  config.faucetUrl = baked.faucet[0] || "";
  config.rpcUrls = baked.rpc.slice();
  config.faucetUrls = baked.faucet.slice();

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
    if (!document.hidden && Date.now() - lastRoundAt > 30000) discover();
  });
})();
