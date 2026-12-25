// Pure endpoint-selection logic for the web wallet (no DOM, no fetch),
// split out of app.js so the failover rules are unit-testable.
//
// The problem this solves: a saved Settings RPC URL (localStorage) used
// to outrank endpoint discovery forever. Tunnel URLs change on restart,
// so one saved tunnel eventually points at a dead host and the wallet
// could never reconnect even though discovery knew a healthy endpoint.
//
// Rules:
//   1. An explicit ?rpc= query parameter pins the endpoint.
//   2. Otherwise the saved Settings endpoint is used only while it
//      passes a health check; when it is dead (or on the wrong chain)
//      the first healthy discovery candidate wins instead.
//   3. Discovery candidates are tried in published order, then the
//      built-in default (local devnet).
//   4. When nothing is healthy, the freshest discovery candidate (or
//      the first candidate) stays as the retry target and the wallet
//      reports itself disconnected — never "Connected".
//
// All URLs passed in must already be scheme-validated by the caller.

function dedupeCandidates(pairs) {
  const seen = new Set();
  const out = [];
  for (const [url, source] of pairs) {
    if (typeof url !== "string" || !url || seen.has(url)) continue;
    seen.add(url);
    out.push({ url, source });
  }
  return out;
}

// Ordered RPC candidates for health probing / selection.
export function rpcCandidates({
  queryUrl = null,
  settingsUrl = null,
  discoveryUrls = [],
  discoveryUrl = null,
  defaultUrl = null,
} = {}) {
  if (queryUrl) return [{ url: queryUrl, source: "query" }];
  return dedupeCandidates([
    [settingsUrl, "settings"],
    ...(Array.isArray(discoveryUrls) ? discoveryUrls : [])
      .map((url) => [url, "discovery"]),
    [discoveryUrl, "discovery"],
    [defaultUrl, "default"],
  ]);
}

// The endpoint to talk to before health probes finish. Discovery's
// winner was already health-checked by the discovery script, so it
// outranks an unvalidated Settings URL here: a stale saved tunnel must
// not delay (or block) the first dashboard load. If the Settings
// endpoint then proves healthy, selection switches to it.
export function initialRpcCandidate({
  queryUrl = null,
  settingsUrl = null,
  discoveryUrls = [],
  discoveryUrl = null,
  defaultUrl = null,
} = {}) {
  if (queryUrl) return { url: queryUrl, source: "query" };
  const discovery = dedupeCandidates([
    ...(Array.isArray(discoveryUrls) ? discoveryUrls : [])
      .map((url) => [url, "discovery"]),
    [discoveryUrl, "discovery"],
  ]);
  if (discovery.length) return discovery[0];
  return dedupeCandidates([
    [settingsUrl, "settings"],
    [defaultUrl, "default"],
  ])[0] || null;
}

// Pick the winning candidate from health results.
// `healthByUrl` maps url -> { ok, wrongChain?, health?, error? }.
// Returns { url, source, healthy, wrongChain, health } or null when
// there are no candidates at all. A dead Settings endpoint falls back
// to the first healthy discovery candidate; when nothing answers, the
// discovery candidate (freshest known) is kept as the retry target.
export function pickRpcCandidate(candidates, healthByUrl = {}) {
  const list = Array.isArray(candidates) ? candidates : [];
  if (!list.length) return null;
  const healthOf = (url) =>
    (healthByUrl instanceof Map ? healthByUrl.get(url) : healthByUrl[url]) ||
    { ok: false };
  for (const candidate of list) {
    const health = healthOf(candidate.url);
    if (health.ok) {
      return { ...candidate, healthy: true, wrongChain: false, health: health.health ?? null };
    }
  }
  const fallback = list.find((c) => c.source === "discovery") || list[0];
  const health = healthOf(fallback.url);
  return {
    ...fallback,
    healthy: false,
    wrongChain: Boolean(health.wrongChain),
    health: health.health ?? null,
  };
}

// Faucet claim candidates, in the order they should be attempted. A
// saved Settings faucet is tried first but no longer locks the claim:
// on a network failure the caller walks on to the discovery
// candidates. An explicit ?faucet= query parameter still pins.
export function faucetCandidates({
  queryUrl = null,
  settingsUrl = null,
  discoveryUrls = [],
  discoveryUrl = null,
  defaultUrl = null,
} = {}) {
  if (queryUrl) return [queryUrl];
  return dedupeCandidates([
    [settingsUrl, "settings"],
    ...(Array.isArray(discoveryUrls) ? discoveryUrls : [])
      .map((url) => [url, "discovery"]),
    [discoveryUrl, "discovery"],
    [defaultUrl, "default"],
  ]).map((candidate) => candidate.url);
}

// Header connection state. "connected" is reported only when the RPC
// has actually answered a health check; an unlocked wallet on a dead
// endpoint is "offline", and one still probing is "connecting".
export function connectState({ hasSession, hasStoredWallet, rpcStatus }) {
  if (hasSession) {
    if (rpcStatus === "connected") return "connected";
    if (rpcStatus === "checking" || rpcStatus === "unknown") return "connecting";
    return "offline"; // disconnected / wrong-network
  }
  return hasStoredWallet ? "locked" : "none";
}

// Why signing must be blocked right now, or null when it may proceed.
// Signing requires a live RPC *and* a successfully loaded balance for
// the active account on that endpoint: never sign blind.
export function signingBlockReason({ hasSession, rpcStatus, balanceKnown }) {
  if (!hasSession) return "Wallet is locked. Unlock it and try again.";
  if (rpcStatus === "wrong-network") {
    return "The RPC node is on a different network. Signing is disabled " +
      "until the wallet reconnects to the right network — check the " +
      "RPC URL in Settings.";
  }
  if (rpcStatus !== "connected") {
    return "RPC is not connected, so your balance and nonce cannot be " +
      "verified. Signing is disabled until the wallet reconnects. " +
      "Reconnecting automatically — check your connection, or change " +
      "the RPC URL in Settings.";
  }
  if (!balanceKnown) {
    return "Your ZEL balance has not loaded yet, so this transaction " +
      "cannot be verified. Signing is disabled until the balance " +
      "loads — wait a moment or press Refresh.";
  }
  return null;
}
