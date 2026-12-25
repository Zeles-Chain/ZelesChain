import assert from "node:assert/strict";
import test from "node:test";

import {
  connectState,
  faucetCandidates,
  initialRpcCandidate,
  pickRpcCandidate,
  rpcCandidates,
  signingBlockReason,
} from "./endpoint-selection.js";

const QUERY = "https://query.example";
const SETTINGS = "https://dead-tunnel.example";
const DISCOVERY_A = "https://fresh-a.example";
const DISCOVERY_B = "https://fresh-b.example";
const DEFAULT = "http://127.0.0.1:26657";

test("query parameter pins the RPC endpoint", () => {
  const candidates = rpcCandidates({
    queryUrl: QUERY,
    settingsUrl: SETTINGS,
    discoveryUrls: [DISCOVERY_A],
    defaultUrl: DEFAULT,
  });
  assert.deepEqual(candidates, [{ url: QUERY, source: "query" }]);
  assert.deepEqual(
    initialRpcCandidate({ queryUrl: QUERY, discoveryUrls: [DISCOVERY_A] }),
    { url: QUERY, source: "query" },
  );
});

test("dead saved settings fall back to the healthy discovery candidate", () => {
  const candidates = rpcCandidates({
    settingsUrl: SETTINGS,
    discoveryUrls: [DISCOVERY_A, DISCOVERY_B],
    discoveryUrl: DISCOVERY_A,
    defaultUrl: DEFAULT,
  });
  // Settings first for probing, discovery next, duplicates removed.
  assert.deepEqual(candidates.map((c) => c.url), [
    SETTINGS, DISCOVERY_A, DISCOVERY_B, DEFAULT,
  ]);
  const picked = pickRpcCandidate(candidates, {
    [SETTINGS]: { ok: false },
    [DISCOVERY_A]: { ok: true, health: { chain_id: "zeles-testnet-1" } },
    [DISCOVERY_B]: { ok: true },
    [DEFAULT]: { ok: false },
  });
  assert.equal(picked.url, DISCOVERY_A);
  assert.equal(picked.source, "discovery");
  assert.equal(picked.healthy, true);
});

test("healthy saved settings are respected over discovery", () => {
  const candidates = rpcCandidates({
    settingsUrl: SETTINGS,
    discoveryUrls: [DISCOVERY_A],
    defaultUrl: DEFAULT,
  });
  const picked = pickRpcCandidate(candidates, {
    [SETTINGS]: { ok: true },
    [DISCOVERY_A]: { ok: true },
  });
  assert.equal(picked.url, SETTINGS);
  assert.equal(picked.source, "settings");
});

test("settings on the wrong chain fall back to discovery", () => {
  const candidates = rpcCandidates({
    settingsUrl: SETTINGS,
    discoveryUrls: [DISCOVERY_A],
  });
  const picked = pickRpcCandidate(candidates, {
    [SETTINGS]: { ok: false, wrongChain: true },
    [DISCOVERY_A]: { ok: true },
  });
  assert.equal(picked.url, DISCOVERY_A);
});

test("first healthy discovery candidate wins, in published order", () => {
  const candidates = rpcCandidates({
    discoveryUrls: [DISCOVERY_A, DISCOVERY_B],
  });
  const picked = pickRpcCandidate(candidates, {
    [DISCOVERY_A]: { ok: false },
    [DISCOVERY_B]: { ok: true },
  });
  assert.equal(picked.url, DISCOVERY_B);
  assert.equal(picked.healthy, true);
});

test("nothing healthy: discovery stays the retry target, not stale settings", () => {
  const candidates = rpcCandidates({
    settingsUrl: SETTINGS,
    discoveryUrls: [DISCOVERY_A],
    defaultUrl: DEFAULT,
  });
  const picked = pickRpcCandidate(candidates, {});
  assert.equal(picked.url, DISCOVERY_A);
  assert.equal(picked.healthy, false);
});

test("initial endpoint prefers health-checked discovery over unvalidated settings", () => {
  assert.deepEqual(
    initialRpcCandidate({
      settingsUrl: SETTINGS,
      discoveryUrls: [DISCOVERY_A],
      defaultUrl: DEFAULT,
    }),
    { url: DISCOVERY_A, source: "discovery" },
  );
  // No discovery (local devnet): settings, then default.
  assert.deepEqual(
    initialRpcCandidate({ settingsUrl: SETTINGS, defaultUrl: DEFAULT }),
    { url: SETTINGS, source: "settings" },
  );
  assert.deepEqual(
    initialRpcCandidate({ defaultUrl: DEFAULT }),
    { url: DEFAULT, source: "default" },
  );
});

test("faucet candidates fail over past a dead saved settings URL", () => {
  assert.deepEqual(
    faucetCandidates({
      settingsUrl: SETTINGS,
      discoveryUrls: [DISCOVERY_A, DISCOVERY_B],
      discoveryUrl: DISCOVERY_A,
      defaultUrl: DEFAULT,
    }),
    [SETTINGS, DISCOVERY_A, DISCOVERY_B, DEFAULT],
  );
  assert.deepEqual(
    faucetCandidates({ queryUrl: QUERY, settingsUrl: SETTINGS }),
    [QUERY],
  );
});

test("Connected is reported only when the RPC actually answered", () => {
  const base = { hasSession: true, hasStoredWallet: true };
  assert.equal(connectState({ ...base, rpcStatus: "connected" }), "connected");
  assert.equal(connectState({ ...base, rpcStatus: "checking" }), "connecting");
  assert.equal(connectState({ ...base, rpcStatus: "unknown" }), "connecting");
  assert.equal(connectState({ ...base, rpcStatus: "disconnected" }), "offline");
  assert.equal(connectState({ ...base, rpcStatus: "wrong-network" }), "offline");
  assert.equal(
    connectState({ hasSession: false, hasStoredWallet: true, rpcStatus: "connected" }),
    "locked",
  );
  assert.equal(
    connectState({ hasSession: false, hasStoredWallet: false, rpcStatus: "connected" }),
    "none",
  );
});

test("signing is blocked with a clear reason when RPC is down or balance unknown", () => {
  assert.match(
    signingBlockReason({ hasSession: false, rpcStatus: "connected", balanceKnown: true }),
    /locked/i,
  );
  assert.match(
    signingBlockReason({ hasSession: true, rpcStatus: "disconnected", balanceKnown: true }),
    /RPC is not connected.*Signing is disabled/s,
  );
  assert.match(
    signingBlockReason({ hasSession: true, rpcStatus: "checking", balanceKnown: false }),
    /RPC is not connected/,
  );
  assert.match(
    signingBlockReason({ hasSession: true, rpcStatus: "wrong-network", balanceKnown: true }),
    /different network.*Signing is disabled/s,
  );
  assert.match(
    signingBlockReason({ hasSession: true, rpcStatus: "connected", balanceKnown: false }),
    /balance has not loaded.*Signing is disabled/s,
  );
  assert.equal(
    signingBlockReason({ hasSession: true, rpcStatus: "connected", balanceKnown: true }),
    null,
  );
});
