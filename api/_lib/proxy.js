// Same-origin proxy: the browser only ever talks to
// zeleschain.vercel.app/api/rpc and /api/faucet (fixed addresses).
// This function reads the operator-published endpoints.json
// server-side, then proxies to a healthy tunnel candidate with
// failover. Tunnel URLs never reach the browser.
const ENDPOINTS_URL = process.env.ZELES_ENDPOINTS_URL ||
  "https://raw.githubusercontent.com/Zeles-Chain/ZelesChain/main/endpoints.json";
const CACHE_MS = 15_000;
const UPSTREAM_TIMEOUT_MS = 8_000;
const ENDPOINTS_TIMEOUT_MS = 4_000;
const MAX_BODY_BYTES = 4 * 1024 * 1024;

const RPC_ROUTES = [
  ["GET", /^health$/], ["GET", /^network$/], ["GET", /^blocks$/],
  ["GET", /^address\/zel[0-9a-f]{68}$/],
  ["GET", /^address\/zel[0-9a-f]{68}\/txs$/],
  ["GET", /^txs$/], ["GET", /^balance\/zel[0-9a-f]{68}$/],
  ["POST", /^tx$/], ["GET", /^tx\/[0-9a-f]{64}$/],
  ["GET", /^validators$/], ["GET", /^validator\/zel[0-9a-f]{68}$/],
  ["GET", /^staking\/zel[0-9a-f]{68}$/], ["POST", /^evidence$/],
  ["GET", /^contract\/zel[0-9a-f]{68}$/],
  ["POST", /^contract\/zel[0-9a-f]{68}\/view$/],
  ["GET", /^block\/latest$/], ["GET", /^block\/\d+$/],
];
const FAUCET_ROUTES = [
  ["GET", /^(api\/)?status$/], ["POST", /^(api\/)?claim$/],
  ["POST", /^(api\/)?claim-fee$/],
];

let cache = { at: 0, data: null };

async function loadEndpoints() {
  if (cache.data && Date.now() - cache.at < CACHE_MS) return cache.data;
  const res = await fetch(ENDPOINTS_URL, {
    cache: "no-store",
    signal: AbortSignal.timeout(ENDPOINTS_TIMEOUT_MS),
  });
  if (!res.ok) throw new Error(`endpoints ${res.status}`);
  const data = await res.json();
  cache = { at: Date.now(), data };
  return data;
}

function candidates(data, plural, singular) {
  const out = [];
  for (const v of [...(Array.isArray(data?.[plural]) ? data[plural] : []),
                   data?.[singular]]) {
    if (typeof v === "string" && /^https:\/\/[^\s]+$/.test(v.trim())) {
      const u = v.trim().replace(/\/+$/, "");
      if (!out.includes(u)) out.push(u);
    }
  }
  return out;
}

async function readBody(req) {
  if (req.method === "GET" || req.method === "HEAD") return undefined;
  const chunks = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > MAX_BODY_BYTES) throw new Error("body too large");
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

export function makeHandler(kind) {
  const routes = kind === "rpc" ? RPC_ROUTES : FAUCET_ROUTES;
  const plural = kind === "rpc" ? "rpcUrls" : "faucetUrls";
  const singular = kind === "rpc" ? "rpcUrl" : "faucetUrl";
  return async function handler(req, res) {
    const send = (status, obj) => {
      res.statusCode = status;
      res.setHeader("Content-Type", "application/json");
      res.setHeader("Cache-Control", "no-store");
      res.end(JSON.stringify(obj));
    };
    try {
      const url = new URL(req.url, "http://localhost");
      const prefix = `/api/${kind}/`;
      if (!url.pathname.startsWith(prefix)) return send(404, { error: "Not found" });
      const sub = decodeURIComponent(url.pathname.slice(prefix.length)).replace(/\/+$/, "");
      if (!routes.some(([m, re]) => m === req.method && re.test(sub))) {
        return send(404, { error: "Not found" });
      }
      const body = await readBody(req);
      const data = await loadEndpoints();
      const bases = candidates(data, plural, singular);
      if (!bases.length) return send(503, { error: "Network unavailable" });
      let lastStatus = 503;
      for (const base of bases) {
        try {
          const upstreamPath = kind === "faucet" && !sub.startsWith("api/") ? `api/${sub}` : sub;
          const upstream = await fetch(`${base}/${upstreamPath}${url.search}`, {
            method: req.method,
            headers: { "Content-Type": "application/json", Accept: "application/json" },
            body,
            signal: AbortSignal.timeout(UPSTREAM_TIMEOUT_MS),
          });
          const text = await upstream.text();
          // Dead tunnels answer 502/503/504 or an HTML error page:
          // fail over to the next candidate. A real JSON answer
          // (including 4xx from the node) is returned as-is.
          const isJson = (upstream.headers.get("content-type") || "")
            .includes("json") || text.trimStart().startsWith("{") ||
            text.trimStart().startsWith("[");
          if ([502, 503, 504].includes(upstream.status) || !isJson) {
            lastStatus = 503;
            continue;
          }
          res.statusCode = upstream.status;
          res.setHeader("Content-Type", "application/json");
          res.setHeader("Cache-Control", "no-store");
          return res.end(text);
        } catch {
          lastStatus = 503; // network error / timeout: try next
        }
      }
      return send(lastStatus, { error: "Network unavailable" });
    } catch (err) {
      return send(err?.message === "body too large" ? 413 : 503,
        { error: "Network unavailable" });
    }
  };
}
