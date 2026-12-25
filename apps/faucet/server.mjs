// ZELES Faucet devnet/testnet — backend Node tanpa dependensi eksternal.
// Signing memakai SDK TypeScript ZELES (ML-DSA-44 via WASM); file ini tidak
// mengimplementasikan kripto sendiri. Kunci faucet hanya dibaca dari
// FAUCET_KEY_FILE dan tidak pernah diekspos lewat API atau log.
//
// Lihat README.md di folder ini untuk daftar env dan catatan keamanan.
import { createServer } from "node:http";
import { readFileSync, writeFileSync, renameSync, readdirSync, existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseList, claimTier, devModeEnabled } from "./claim-policy.mjs";

const here = dirname(fileURLToPath(import.meta.url));

// --- Konfigurasi env ---
function envNum(name, fallback) {
  const raw = process.env[name];
  if (raw === undefined || raw === "") return fallback;
  const value = Number(raw);
  if (!Number.isFinite(value) || value < 0) {
    console.error(`Env ${name} tidak valid: ${raw}`);
    process.exit(1);
  }
  return value;
}
const RPC_URL = process.env.ZELES_RPC || "http://127.0.0.1:26657";
const PORT = envNum("FAUCET_PORT", 18081);
const HOST = process.env.FAUCET_HOST || "127.0.0.1";
const KEY_FILE = process.env.FAUCET_KEY_FILE;
const AMOUNT_ZEL = String(envNum("FAUCET_AMOUNT_ZEL", 10));
const DEV_AMOUNT_ZEL = String(envNum("FAUCET_DEV_AMOUNT_ZEL", 100));
const COOLDOWN_SECS = envNum("FAUCET_COOLDOWN_SECS", 86400);
const MAX_BALANCE_ZEL = String(envNum("FAUCET_MAX_BALANCE_ZEL", 50));
const DEV_MAX_BALANCE_ZEL = String(envNum("FAUCET_DEV_MAX_BALANCE_ZEL", 500));
const DEV_ADDRESSES = parseList(process.env.FAUCET_DEV_ADDRESSES);
const INVITE_CODES = parseList(process.env.FAUCET_INVITE_CODES);
const DAILY_BUDGET_ZEL = String(envNum("FAUCET_DAILY_BUDGET_ZEL", 10000));
const TURNSTILE_SECRET = process.env.TURNSTILE_SECRET_KEY || "";
const TURNSTILE_SITE_KEY = process.env.TURNSTILE_SITE_KEY || "";
const STATE_FILE = process.env.FAUCET_STATE_FILE
  || (KEY_FILE ? join(dirname(resolve(KEY_FILE)), "faucet-state.json")
               : join(here, "faucet-state.json"));

if (!KEY_FILE) {
  console.error(
    "FAUCET_KEY_FILE wajib diisi (path file berisi seed hex akun faucet). " +
    "Server menolak start tanpa kunci.",
  );
  process.exit(1);
}
let seedHex;
try {
  seedHex = readFileSync(KEY_FILE, "utf8").trim().replace(/^0x/, "").toLowerCase();
} catch {
  console.error(`Tidak bisa membaca FAUCET_KEY_FILE: ${KEY_FILE}`);
  process.exit(1);
}
if (!/^[0-9a-f]+$/.test(seedHex) || seedHex.length % 2 !== 0 || seedHex.length < 32) {
  console.error("Isi FAUCET_KEY_FILE bukan seed hex yang valid.");
  process.exit(1);
}
if (HOST !== "127.0.0.1" && HOST !== "localhost") {
  console.warn(
    `PERINGATAN: faucet bind ke ${HOST} (bukan localhost). ` +
    "Pastikan ada reverse proxy + captcha + rate limit di depannya.",
  );
}

// --- Util jumlah ZEL (9 desimal, BigInt) — bukan kripto ---
function parseZelToBase(text) {
  const [whole, frac = ""] = String(text).trim().split(".");
  if (!/^\d+$/.test(whole) || !/^\d*$/.test(frac) || frac.length > 9) {
    throw new Error(`jumlah ZEL tidak valid: ${text}`);
  }
  return BigInt(whole) * 1_000_000_000n
    + BigInt(frac.padEnd(9, "0") || "0");
}
function formatBase(base) {
  const whole = base / 1_000_000_000n;
  const frac = (base % 1_000_000_000n).toString().padStart(9, "0").replace(/0+$/, "");
  return frac ? `${whole}.${frac}` : whole.toString();
}
const DAILY_BUDGET_BASE = parseZelToBase(DAILY_BUDGET_ZEL);

// --- State persisten: cooldown per alamat/IP + budget harian (UTC) ---
function todayUtc() {
  return new Date().toISOString().slice(0, 10);
}
let state = { day: todayUtc(), spent_base: "0", claims: {}, ips: {} };
try {
  if (existsSync(STATE_FILE)) {
    const loaded = JSON.parse(readFileSync(STATE_FILE, "utf8"));
    if (loaded && typeof loaded === "object") state = { ...state, ...loaded };
  }
} catch {
  console.warn(`State faucet di ${STATE_FILE} rusak; mulai dari state kosong.`);
}
function rollDayIfNeeded() {
  const today = todayUtc();
  if (state.day !== today) {
    state.day = today;
    state.spent_base = "0";
  }
}
function saveState() {
  rollDayIfNeeded();
  const cutoff = Date.now() - COOLDOWN_SECS * 1000;
  for (const map of [state.claims, state.ips]) {
    for (const [key, ts] of Object.entries(map)) {
      if (ts < cutoff) delete map[key];
    }
  }
  const tmp = `${STATE_FILE}.tmp`;
  writeFileSync(tmp, JSON.stringify(state), { mode: 0o600 });
  renameSync(tmp, STATE_FILE);
}
function dailyRemainingBase() {
  rollDayIfNeeded();
  const remaining = DAILY_BUDGET_BASE - BigInt(state.spent_base || "0");
  return remaining > 0n ? remaining : 0n;
}
function secsUntilUtcMidnight() {
  const now = new Date();
  const midnight = Date.UTC(
    now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate() + 1,
  );
  return Math.max(1, Math.ceil((midnight - now.getTime()) / 1000));
}

// --- SDK (dimuat malas + retry: server tetap start walau SDK/WASM belum siap) ---
let sdk = null;
let faucetWallet = null;
let client = null;
let sdkError = null;

function findWasmFile() {
  if (process.env.ZELES_SDK_WASM) return process.env.ZELES_SDK_WASM;
  const sdkRoot = resolve(here, "../../packages/sdk-ts");
  const queue = [sdkRoot];
  while (queue.length) {
    const dir = queue.shift();
    let entries;
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      continue;
    }
    for (const entry of entries) {
      const full = join(dir, entry.name);
      if (entry.isDirectory() && entry.name !== "node_modules") queue.push(full);
      else if (entry.isFile() && entry.name.endsWith(".wasm")) return full;
    }
  }
  return null;
}

async function ensureSdk() {
  if (sdk && faucetWallet && client) return true;
  try {
    sdk = await import("../../packages/sdk-ts/src/index.js");
    const wasmPath = findWasmFile();
    // SDK: initWasm() tanpa argumen membaca packages/sdk-ts/wasm/ dari disk
    // di Node; argumen string diperlakukan sebagai URL, jadi path file
    // diteruskan sebagai byte. Urutan: byte file (bila ketemu), lalu default.
    let lastError = null;
    let initialized = false;
    const attempts = [];
    if (wasmPath) {
      attempts.push(() => sdk.initWasm(readFileSync(wasmPath)));
    }
    attempts.push(() => sdk.initWasm());
    for (const attempt of attempts) {
      try {
        await attempt();
        initialized = true;
        break;
      } catch (err) {
        lastError = err;
      }
    }
    if (!initialized) throw lastError || new Error("initWasm gagal");
    faucetWallet = sdk.walletFromSeedHex(seedHex);
    client = new sdk.ZelesClient(RPC_URL);
    sdkError = null;
    return true;
  } catch (err) {
    sdkError = err;
    sdk = null;
    faucetWallet = null;
    client = null;
    return false;
  }
}

// --- Rate limit IP sederhana (in-memory) ---
const rateBuckets = new Map(); // ip -> timestamp[]
function rateLimited(ip, limit, windowMs = 60_000) {
  const now = Date.now();
  const list = (rateBuckets.get(ip) || []).filter((ts) => now - ts < windowMs);
  list.push(now);
  rateBuckets.set(ip, list);
  return list.length > limit;
}

// --- HTTP ---
function sendJson(res, status, obj) {
  const body = status === 204 ? "" : JSON.stringify(obj);
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Access-Control-Allow-Origin": "*",
    "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type",
    "X-Content-Type-Options": "nosniff",
    "Cache-Control": "no-store",
  });
  res.end(body);
}
function clientIp(req) {
  // Sengaja tidak mempercayai X-Forwarded-For: di belakang reverse proxy,
  // rate limit/cooldown IP harus ditegakkan proxy atau kode ini disesuaikan.
  return (req.socket.remoteAddress || "unknown").replace(/^::ffff:/, "");
}
function readBody(req) {
  return new Promise((resolveBody, reject) => {
    const chunks = [];
    let size = 0;
    req.on("data", (chunk) => {
      size += chunk.length;
      if (size > 16_384) {
        reject(new Error("body terlalu besar"));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on("end", () => resolveBody(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

async function verifyCaptcha(token, ip) {
  if (!TURNSTILE_SECRET) return true; // captcha nonaktif, diakui jujur di /api/status
  if (!token) return false;
  const form = new URLSearchParams({
    secret: TURNSTILE_SECRET,
    response: token,
    remoteip: ip,
  });
  const res = await fetch("https://challenges.cloudflare.com/turnstile/v0/siteverify", {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: form,
    signal: AbortSignal.timeout(5000),
  });
  const data = await res.json().catch(() => ({}));
  return data.success === true;
}

function statusPayload(extra = {}) {
  return {
    amount_zel: AMOUNT_ZEL,
    cooldown_secs: COOLDOWN_SECS,
    max_balance_zel: MAX_BALANCE_ZEL,
    captcha_enabled: Boolean(TURNSTILE_SECRET),
    turnstile_site_key: TURNSTILE_SITE_KEY || null,
    daily_remaining_zel: formatBase(dailyRemainingBase()),
    // Mode developer: allowlist alamat/kode undangan operator.
    dev_amount_zel: DEV_AMOUNT_ZEL,
    dev_mode_enabled: devModeEnabled({ devAddresses: DEV_ADDRESSES, inviteCodes: INVITE_CODES }),
    ...extra,
  };
}

// Status is probed by every visitor's endpoint discovery; cache the
// RPC-backed payload briefly so probes do not stampede the node
// through slow tunnels and time each other out.
let statusCache = null; // { at, payload }
async function handleStatus(res) {
  if (statusCache && Date.now() - statusCache.at < 5000) {
    sendJson(res, 200, statusCache.payload);
    return;
  }
  if (!(await ensureSdk())) {
    sendJson(res, 503, statusPayload({
      error: "The ZELES SDK/WASM is not available on the faucet server yet; claims cannot be processed.",
    }));
    return;
  }
  try {
    const [network, balance] = await Promise.all([
      client.network ? client.network() : client.health(),
      client.balance(faucetWallet.address),
    ]);
    const payload = statusPayload({
      chain_id: network.chain_id ?? null,
      faucet_address: faucetWallet.address,
      balance_zel: balance.balance_zel ?? formatBase(BigInt(balance.balance_base_units)),
    });
    statusCache = { at: Date.now(), payload };
    sendJson(res, 200, payload);
  } catch {
    sendJson(res, 503, statusPayload({
      error: `Network RPC is unreachable at ${RPC_URL}.`,
      faucet_address: faucetWallet.address,
    }));
  }
}

// Antrean serial: klaim diproses satu per satu agar nonce tidak tabrakan.
let queue = Promise.resolve();
function enqueue(task) {
  const run = queue.then(task, task);
  queue = run.catch(() => {});
  return run;
}

async function processClaim(address, captchaToken, ip, inviteCode) {
  // Validasi format dulu (400) bahkan sebelum SDK siap.
  if (typeof address !== "string" || !/^zel[0-9a-f]{68}$/.test(address)) {
    return [400, { error: "Invalid address: it must be zel + 68 lowercase hex characters." }];
  }
  if (!(await ensureSdk())) {
    return [503, { error: "The ZELES SDK/WASM is not available on the faucet server yet." }];
  }
  if (typeof sdk.isValidAddress === "function" && !sdk.isValidAddress(address)) {
    return [400, { error: "Address checksum does not match." }];
  }
  if (!(await verifyCaptcha(captchaToken, ip).catch(() => false))) {
    return [400, { error: "Captcha verification failed. Reload the page and try again." }];
  }
  const now = Date.now();
  const cooldownMs = COOLDOWN_SECS * 1000;
  for (const [label, last] of [
    ["this address", state.claims[address]],
    ["this IP", state.ips[ip]],
  ]) {
    if (last && now - last < cooldownMs) {
      return [429, {
        error: `Cooldown active for ${label}. One claim per ${COOLDOWN_SECS} seconds.`,
        retry_after_secs: Math.ceil((cooldownMs - (now - last)) / 1000),
      }];
    }
  }
  const tier = claimTier({
    address,
    inviteCode,
    devAddresses: DEV_ADDRESSES,
    inviteCodes: INVITE_CODES,
    amountZel: AMOUNT_ZEL,
    devAmountZel: DEV_AMOUNT_ZEL,
    maxBalanceZel: MAX_BALANCE_ZEL,
    devMaxBalanceZel: DEV_MAX_BALANCE_ZEL,
  });
  const amountBase = parseZelToBase(tier.amountZel);
  const maxBalanceBase = parseZelToBase(tier.maxBalanceZel);
  if (dailyRemainingBase() < amountBase) {
    return [429, {
      error: "Today's faucet budget is used up. Try again tomorrow (UTC reset).",
      retry_after_secs: secsUntilUtcMidnight(),
    }];
  }
  let recipient;
  let faucetBalance;
  try {
    [recipient, faucetBalance] = await Promise.all([
      client.balance(address),
      client.balance(faucetWallet.address),
    ]);
  } catch {
    return [503, { error: `Network RPC is unreachable at ${RPC_URL}.` }];
  }
  const recipientBase = recipient.balance_base_units !== undefined
    ? BigInt(recipient.balance_base_units)
    : parseZelToBase(recipient.balance_zel ?? "0");
  if (recipientBase > maxBalanceBase) {
    return [400, {
      error: `This address balance is already above the faucet limit (${tier.maxBalanceZel} ZEL). ` +
        "The faucet is for addresses with a small balance.",
    }];
  }
  const faucetBase = faucetBalance.balance_base_units !== undefined
    ? BigInt(faucetBalance.balance_base_units)
    : parseZelToBase(faucetBalance.balance_zel ?? "0");
  if (faucetBase < amountBase) {
    return [503, { error: "The faucet balance is empty. The operator needs to refill the faucet account." }];
  }
  let result;
  try {
    result = await client.transfer(faucetWallet, address, tier.amountZel, {
      feeZelStr: sdk.DRAFT_DEFAULT_FEE_ZEL || "0.001",
    });
  } catch (err) {
    return [503, { error: `Faucet transfer failed: ${err.message || err}` }];
  }
  state.claims[address] = Date.now();
  state.ips[ip] = Date.now();
  rollDayIfNeeded();
  state.spent_base = (BigInt(state.spent_base || "0") + amountBase).toString();
  saveState();
  return [200, {
    tx_id: result.tx_id,
    amount_zel: tier.amountZel,
    tier: tier.tier,
    height: result.height ?? null,
  }];
}

const indexHtml = readFileSync(join(here, "public", "index.html"), "utf8");

const server = createServer(async (req, res) => {
  const url = new URL(req.url || "/", "http://localhost");
  const ip = clientIp(req);
  try {
    if (req.method === "OPTIONS") {
      sendJson(res, 204, {});
      return;
    }
    if (req.method === "GET" && (url.pathname === "/" || url.pathname === "/index.html")) {
      res.writeHead(200, {
        "Content-Type": "text/html; charset=utf-8",
        "X-Content-Type-Options": "nosniff",
        "Cache-Control": "no-store",
      });
      res.end(indexHtml);
      return;
    }
    if (req.method === "GET" && url.pathname === "/assets/zeles-logo.png") {
      try {
        const png = readFileSync(join(here, "..", "..", "assets", "branding", "zeles-logo.png"));
        res.writeHead(200, {
          "Content-Type": "image/png",
          "X-Content-Type-Options": "nosniff",
          "Cache-Control": "public, max-age=86400",
        });
        res.end(png);
      } catch {
        sendJson(res, 404, { error: "Not found." });
      }
      return;
    }
    if (req.method === "GET" && /^\/icons\/(zel|faucet)\.svg$/.test(url.pathname)) {
      try {
        const svg = readFileSync(join(here, "public", url.pathname), "utf8");
        res.writeHead(200, {
          "Content-Type": "image/svg+xml",
          "X-Content-Type-Options": "nosniff",
          "Cache-Control": "public, max-age=86400",
        });
        res.end(svg);
      } catch {
        sendJson(res, 404, { error: "Not found." });
      }
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/status") {
      if (rateLimited(ip, 120)) {
        sendJson(res, 429, { error: "Too many requests. Please slow down." });
        return;
      }
      await handleStatus(res);
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/claim") {
      if (rateLimited(ip, 30)) {
        sendJson(res, 429, {
          error: "Too many claim attempts from this IP.",
          retry_after_secs: 60,
        });
        return;
      }
      let body;
      try {
        body = JSON.parse(await readBody(req) || "{}");
      } catch {
        sendJson(res, 400, { error: "Body must be JSON: {\"address\": \"zel...\"}." });
        return;
      }
      const [status, payload] = await enqueue(
        () => processClaim(body.address, body.captcha_token, ip, body.invite_code),
      );
      sendJson(res, status, payload);
      return;
    }
    sendJson(res, 404, { error: "Not found." });
  } catch (err) {
    console.error("Error faucet:", err.message || err);
    if (!res.headersSent) sendJson(res, 500, { error: "Internal faucet error." });
  }
});

server.listen(PORT, HOST, () => {
  console.log(`ZELES faucet jalan di http://${HOST}:${PORT} (RPC ${RPC_URL})`);
  console.log(`Klaim publik ${AMOUNT_ZEL} ZEL / ${COOLDOWN_SECS} detik; ` +
    `captcha ${TURNSTILE_SECRET ? "aktif (Turnstile)" : "nonaktif"}; ` +
    `mode developer ${devModeEnabled({ devAddresses: DEV_ADDRESSES, inviteCodes: INVITE_CODES }) ? "aktif" : "nonaktif"}.`);
  ensureSdk().then((ok) => {
    if (ok) console.log(`Alamat faucet: ${faucetWallet.address}`);
    else console.warn("SDK/WASM belum siap; /api/status akan 503 sampai SDK tersedia " +
      `(detail: ${sdkError?.message || sdkError}). Server tetap jalan dan akan retry per request.`);
  });
});
for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => server.close(() => process.exit(0)));
}
