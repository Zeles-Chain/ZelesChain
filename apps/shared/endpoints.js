// Fixed same-origin endpoints. The browser only ever talks to
// <this origin>/api/rpc and <this origin>/api/faucet; the serverless
// proxy behind them follows the node's current address server-side.
// No discovery, no probing, no cached tunnel URLs in the browser.
// Local hosts keep their baked-in config so a local devnet points at
// the local node.
(function () {
  "use strict";
  var localHost = /^(localhost|127\.|192\.168\.|10\.|172\.(1[6-9]|2\d|3[01])\.)/
    .test(location.hostname) || location.hostname === "";
  window.ZELES_CONFIG = window.ZELES_CONFIG || {};
  var config = window.ZELES_CONFIG;
  if (!localHost) {
    config.rpcUrl = location.origin + "/api/rpc";
    config.faucetUrl = location.origin + "/api/faucet";
    config.rpcUrls = [config.rpcUrl];
    config.faucetUrls = [config.faucetUrl];
    // Drop legacy stored tunnel endpoints from older versions.
    try {
      ["zeles.rpcUrl", "zeles.faucetUrl", "zeles.endpoints.rpcUrl",
       "zeles.endpoints.faucetUrl"].forEach(function (k) {
        localStorage.removeItem(k);
      });
    } catch (e) { /* private mode */ }
  }
  window.ZELES_REDISCOVER_ENDPOINTS = function () {
    return Promise.resolve(config);
  };
  window.ZELES_ENDPOINTS_READY = Promise.resolve(config);
})();
