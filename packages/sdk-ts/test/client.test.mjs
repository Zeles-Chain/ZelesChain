import assert from "node:assert/strict";
import test from "node:test";

import { DRAFT_DEFAULT_RPC, ZelesClient } from "../src/index.js";

// Klien RPC diuji dengan fetch mock: tanpa node dan tanpa WASM, karena
// metode baca memang harus jalan tanpa artefak WASM (mis. di CI).

function mockFetch(handler) {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url, init });
    const { status = 200, body } = handler(url, init);
    return {
      ok: status >= 200 && status < 300,
      status,
      text: async () => JSON.stringify(body),
    };
  };
  return { calls, fetchImpl };
}

test("default base URL and trailing slash handling", () => {
  assert.equal(new ZelesClient().baseUrl, DRAFT_DEFAULT_RPC);
  assert.equal(
    new ZelesClient("http://127.0.0.1:26657/").baseUrl,
    "http://127.0.0.1:26657",
  );
});

test("read endpoints hit the locked paths", async () => {
  const { calls, fetchImpl } = mockFetch(() => ({ body: { ok: true } }));
  const client = new ZelesClient("http://node.test:26657", {
    fetch: fetchImpl,
  });
  const address = `zel${"0".repeat(68)}`;
  await client.health();
  await client.network();
  await client.balance(address);
  await client.account(address);
  await client.addressTxs(address, { limit: 10, offset: 5 });
  await client.validators();
  await client.staking(address);
  await client.latestBlock();
  await client.block(42);
  await client.blocks({ limit: 20, before: 100 });
  await client.tx("abcd");
  await client.contractInfo(address);
  assert.deepEqual(
    calls.map((call) => call.url.replace("http://node.test:26657", "")),
    [
      "/health",
      "/network",
      `/balance/${address}`,
      `/address/${address}`,
      `/address/${address}/txs?limit=10&offset=5`,
      "/validators",
      `/staking/${address}`,
      "/block/latest",
      "/block/42",
      "/blocks?limit=20&before=100",
      "/tx/abcd",
      `/contract/${address}`,
    ],
  );
});

test("viewContract posts method, args, caller, gas_limit", async () => {
  const { calls, fetchImpl } = mockFetch(() => ({
    body: { return_json: { count: 3 } },
  }));
  const client = new ZelesClient("http://node.test", { fetch: fetchImpl });
  const address = `zel${"1".repeat(68)}`;
  const caller = `zel${"2".repeat(68)}`;
  const result = await client.viewContract(
    address,
    "get",
    { key: "x" },
    { caller, gasLimit: 500_000 },
  );
  assert.equal(result.return_json.count, 3);
  assert.equal(calls[0].init.method, "POST");
  assert.deepEqual(JSON.parse(calls[0].init.body), {
    method: "get",
    gas_limit: 500_000,
    args: { key: "x" },
    caller,
  });
});

// Regression: browsers throw "Illegal invocation" when native fetch is
// extracted and called with the wrong receiver (e.g. as a method of the
// client). Simulate that receiver check: this fetch only works when
// `this` is the global object, exactly like window.fetch.
function browserLikeFetch(calls) {
  return function fetch(url, init) {
    if (this !== globalThis) {
      throw new TypeError(
        "Failed to execute 'fetch' on 'Window': Illegal invocation",
      );
    }
    calls.push({ url, init });
    return Promise.resolve({
      ok: true,
      status: 200,
      text: async () => JSON.stringify({ status: "ok" }),
    });
  };
}

test("caller-supplied fetch is bound to globalThis (no Illegal invocation)", async () => {
  const calls = [];
  const client = new ZelesClient("http://node.test", {
    fetch: browserLikeFetch(calls),
  });
  assert.deepEqual(await client.health(), { status: "ok" });
  assert.equal(calls[0].url, "http://node.test/health");
});

test("default globalThis.fetch is bound (no Illegal invocation)", async () => {
  const calls = [];
  const originalFetch = globalThis.fetch;
  globalThis.fetch = browserLikeFetch(calls);
  try {
    const client = new ZelesClient("http://node.test");
    assert.deepEqual(await client.health(), { status: "ok" });
    assert.equal(calls[0].url, "http://node.test/health");
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("RPC errors surface the server message", async () => {
  const { fetchImpl } = mockFetch(() => ({
    status: 400,
    body: { error: "nonce tidak cocok: diharapkan 3" },
  }));
  const client = new ZelesClient("http://node.test", { fetch: fetchImpl });
  await assert.rejects(() => client.health(), /nonce tidak cocok/);
});

test("waitFinal polls until the tx record appears", async () => {
  let polls = 0;
  const { fetchImpl } = mockFetch(() => {
    polls += 1;
    if (polls < 3) {
      return { status: 404, body: { error: "transaksi tidak ditemukan" } };
    }
    return {
      body: {
        tx_id: "abcd",
        height: 7,
        block_hash: "beef",
        tx: {},
        outcome: null,
      },
    };
  });
  const client = new ZelesClient("http://node.test", { fetch: fetchImpl });
  const result = await client.waitFinal("abcd", {
    timeoutMs: 5_000,
    intervalMs: 1,
  });
  assert.deepEqual(result, {
    tx_id: "abcd",
    status: "final",
    height: 7,
    block_hash: "beef",
    outcome: null,
  });
});

test("waitFinal times out with a clear error", async () => {
  const { fetchImpl } = mockFetch(() => ({
    status: 404,
    body: { error: "transaksi tidak ditemukan" },
  }));
  const client = new ZelesClient("http://node.test", { fetch: fetchImpl });
  await assert.rejects(
    () => client.waitFinal("abcd", { timeoutMs: 10, intervalMs: 1 }),
    /belum final sebelum timeout/,
  );
});
