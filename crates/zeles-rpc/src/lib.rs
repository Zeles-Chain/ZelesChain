//! RPC HTTP JSON ZELES untuk wallet, explorer, dan SDK.
//!
//! Endpoint:
//! - `GET /health`
//! - `GET /network` (ringkasan chain untuk frontend)
//! - `GET /blocks?limit=20&before=<height>` (ringkasan block, terbaru dulu)
//! - `GET /balance/{address}`
//! - `GET /address/{address}` (akun + contract + validator dalam satu respons)
//! - `GET /address/{address}/txs?limit=50&offset=0` (riwayat, terbaru dulu)
//! - `GET /txs?limit=20&offset=0` (transaksi terbaru seluruh chain)
//! - `POST /tx` (body: transaksi native JSON; transfer maupun staking)
//! - `GET /tx/{id}` (dengan `"status":"final"`)
//! - `GET /block/latest` dan `GET /block/{height}` (termasuk `tx_records`
//!   yang sejajar dengan `tx_ids`)
//! - `GET /validators`
//! - `GET /staking/{address}`
//! - `POST /evidence` (bukti double-sign; mode consensus)
//! - `GET /contract/{address}` (info contract Fase 3)
//! - `POST /contract/{address}/view` (view call read-only;
//!   body `{"method":"get","args":{},"caller":"zel...","gas_limit":1000000}`)
//!
//! Mode single-node Fase 1 menerapkan transaksi langsung. Mode consensus
//! Fase 2 memakai hook submit untuk memasukkan transaksi ke mempool dan
//! meng-gossip-nya; respons POST /tx berstatus `pending` sampai final.
//!
//! Keamanan Fase 5 (lingkaran kecil, fondasi bisa diskalakan):
//! - Rate limit token bucket per IP (default 600/menit, burst 120),
//!   di luar preflight OPTIONS; melebihi batas dibalas 429 + Retry-After.
//! - Batas ukuran body (default 4 MB, cukup deploy WASM hex 512 KB),
//!   dibalas 413. Batas request bersamaan (default 32); selebihnya 503.
//! - Header keamanan di semua respons (nosniff, frame deny, no-store,
//!   CSP `default-src 'none'` untuk API JSON).
//! - CORS terkendali: default `*` untuk frontend lokal; operator dapat
//!   membatasi lewat `ZELES_RPC_CORS_ORIGINS` (daftar origin dipisah
//!   koma). Origin di luar daftar tidak menerima header CORS.
//! - Error storage/internal tidak membocorkan detail ke klien.
//!
//! Konfigurasi env: `ZELES_RPC_RATE_PER_MINUTE`, `ZELES_RPC_BURST`,
//! `ZELES_RPC_MAX_BODY_BYTES`, `ZELES_RPC_MAX_CONCURRENT`,
//! `ZELES_RPC_CORS_ORIGINS`. Batasan: tiny_http tidak menyediakan
//! timeout baca socket; untuk paparan publik letakkan reverse proxy
//! dengan timeout + TLS di depan RPC ini.

use std::collections::HashMap;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Response, Server, StatusCode};
use zeles_state::{State, StateError};
use zeles_types::{
    format_zel_amount, hex_decode, is_valid_address, Block, DoubleSignEvidence, TransferTx,
    TOKEN_NAME, TOKEN_TICKER, TOTAL_SUPPLY_ZEL,
};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Konfigurasi RPC yang dapat diatur operator lewat env.
#[derive(Debug, Clone)]
pub struct RpcConfig {
    pub rate_per_minute: u32,
    pub burst: u32,
    pub max_body_bytes: u64,
    pub max_concurrent: usize,
    /// Origin CORS yang diizinkan; `["*"]` berarti semua (default lokal).
    pub cors_origins: Vec<String>,
}

impl Default for RpcConfig {
    fn default() -> Self {
        Self {
            rate_per_minute: 600,
            burst: 120,
            // Deploy contract membawa kode WASM hex sampai batas draft
            // 512 KB (~1 MB hex) plus kunci/signature ML-DSA-44.
            max_body_bytes: 4_000_000,
            max_concurrent: 32,
            cors_origins: vec!["*".to_string()],
        }
    }
}

impl RpcConfig {
    pub fn from_env() -> Self {
        fn env_u64(name: &str, fallback: u64) -> u64 {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .filter(|v| *v > 0)
                .unwrap_or(fallback)
        }
        let default = Self::default();
        Self {
            rate_per_minute: env_u64("ZELES_RPC_RATE_PER_MINUTE", default.rate_per_minute as u64)
                as u32,
            burst: env_u64("ZELES_RPC_BURST", default.burst as u64) as u32,
            max_body_bytes: env_u64("ZELES_RPC_MAX_BODY_BYTES", default.max_body_bytes),
            max_concurrent: env_u64("ZELES_RPC_MAX_CONCURRENT", default.max_concurrent as u64)
                as usize,
            cors_origins: std::env::var("ZELES_RPC_CORS_ORIGINS")
                .ok()
                .map(|text| {
                    text.split(',')
                        .map(|origin| origin.trim().to_string())
                        .filter(|origin| !origin.is_empty())
                        .collect::<Vec<_>>()
                })
                .filter(|origins| !origins.is_empty())
                .unwrap_or(default.cors_origins),
        }
    }

    /// Nilai header Access-Control-Allow-Origin untuk origin request,
    /// atau None bila origin tidak diizinkan.
    fn cors_allow_origin(&self, origin: Option<&str>) -> Option<String> {
        if self.cors_origins.iter().any(|o| o == "*") {
            return Some("*".to_string());
        }
        let origin = origin?;
        self.cors_origins
            .iter()
            .find(|allowed| allowed.as_str() == origin)
            .cloned()
    }
}

fn header(name: &[u8], value: &[u8]) -> Header {
    Header::from_bytes(name, value).expect("header valid")
}

fn add_security_headers(
    response: &mut Response<std::io::Cursor<Vec<u8>>>,
    cors_origin: Option<&str>,
) {
    response.add_header(header(b"X-Content-Type-Options", b"nosniff"));
    response.add_header(header(b"X-Frame-Options", b"DENY"));
    response.add_header(header(b"Referrer-Policy", b"no-referrer"));
    response.add_header(header(b"Cache-Control", b"no-store"));
    response.add_header(header(
        b"Content-Security-Policy",
        b"default-src 'none'; frame-ancestors 'none'",
    ));
    if let Some(origin) = cors_origin {
        response.add_header(header(b"Access-Control-Allow-Origin", origin.as_bytes()));
        response.add_header(header(b"Vary", b"Origin"));
    }
}

fn json_response(status: u16, value: serde_json::Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{\"error\":\"internal\"}".to_vec());
    Response::from_data(body)
        .with_status_code(StatusCode(status))
        .with_header(header(b"Content-Type", b"application/json"))
}

/// Jawaban preflight CORS: 204 tanpa body.
fn preflight_response() -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(Vec::new())
        .with_status_code(StatusCode(204))
        .with_header(header(
            b"Access-Control-Allow-Methods",
            b"GET, POST, OPTIONS",
        ))
        .with_header(header(b"Access-Control-Allow-Headers", b"Content-Type"))
        .with_header(header(b"Access-Control-Max-Age", b"600"))
}

/// Rate limiter token bucket per alamat IP: burst sampai `burst`,
/// terisi ulang `rate_per_minute`/60 token per detik.
struct RateLimiter {
    buckets: HashMap<IpAddr, (f64, Instant)>,
    rate_per_minute: u32,
    burst: u32,
}

impl RateLimiter {
    fn new(config: &RpcConfig) -> Self {
        Self {
            buckets: HashMap::new(),
            rate_per_minute: config.rate_per_minute,
            burst: config.burst,
        }
    }

    /// Ok bila request diizinkan; Err(detik) = Retry-After.
    fn allow(&mut self, ip: IpAddr, now: Instant) -> Result<(), u64> {
        if self.buckets.len() > 4096 {
            self.buckets
                .retain(|_, (_, last)| now.duration_since(*last) < Duration::from_secs(600));
        }
        let capacity = self.burst.max(1) as f64;
        let refill_per_sec = self.rate_per_minute.max(1) as f64 / 60.0;
        let entry = self.buckets.entry(ip).or_insert((capacity, now));
        let elapsed = now.duration_since(entry.1).as_secs_f64();
        entry.0 = (entry.0 + elapsed * refill_per_sec).min(capacity);
        entry.1 = now;
        if entry.0 >= 1.0 {
            entry.0 -= 1.0;
            Ok(())
        } else {
            Err(((1.0 - entry.0) / refill_per_sec).ceil() as u64)
        }
    }
}

/// Parsing query string sederhana: `?a=1&b=2` menjadi pasangan nama/nilai
/// dengan percent-decoding dasar. Parameter tanpa `=` atau percent-encoding
/// rusak adalah error.
fn parse_query(url: &str) -> Result<Vec<(String, String)>, String> {
    let Some((_, query)) = url.split_once('?') else {
        return Ok(Vec::new());
    };
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let mut params = Vec::new();
    for pair in query.split('&') {
        let (name, value) = pair
            .split_once('=')
            .ok_or_else(|| format!("parameter query tidak valid: {pair}"))?;
        if name.is_empty() {
            return Err("parameter query tanpa nama".to_string());
        }
        params.push((percent_decode(name)?, percent_decode(value)?));
    }
    Ok(params)
}

fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = text
                    .get(i + 1..i + 3)
                    .ok_or_else(|| format!("percent-encoding tidak valid: {text}"))?;
                let byte = u8::from_str_radix(hex, 16)
                    .map_err(|_| format!("percent-encoding tidak valid: {text}"))?;
                out.push(byte);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| format!("parameter query bukan UTF-8 valid: {text}"))
}

/// Nilai parameter query sebagai u64 non-negatif. Parameter yang muncul
/// lebih dari sekali atau bukan angka murni adalah error.
fn query_u64(params: &[(String, String)], name: &str) -> Result<Option<u64>, String> {
    let mut found: Option<&str> = None;
    for (key, value) in params {
        if key == name {
            if found.is_some() {
                return Err(format!("parameter {name} muncul lebih dari sekali"));
            }
            found = Some(value);
        }
    }
    match found {
        None => Ok(None),
        Some(value) => {
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(format!("parameter {name} tidak valid: {value}"));
            }
            value
                .parse::<u64>()
                .map(Some)
                .map_err(|_| format!("parameter {name} tidak valid: {value}"))
        }
    }
}

/// `limit` query dengan default dan clamp 1..=100.
fn query_limit(params: &[(String, String)], default: u64) -> Result<usize, String> {
    Ok(query_u64(params, "limit")?.unwrap_or(default).clamp(1, 100) as usize)
}

/// JSON block lengkap (field lama) ditambah `tx_records` yang sejajar
/// dengan `tx_ids`; `outcome` null bila catatan transaksi tidak ada.
fn block_json(state: &State, block: &Block) -> serde_json::Value {
    let mut value = serde_json::to_value(block).unwrap_or_default();
    let tx_records: Vec<serde_json::Value> = block
        .tx_ids
        .iter()
        .zip(block.transactions.iter())
        .map(|(tx_id, tx)| {
            let outcome = state.tx(tx_id).ok().and_then(|record| record.outcome);
            serde_json::json!({
                "tx_id": tx_id,
                "height": block.height,
                "block_hash": block.hash,
                "tx": tx,
                "outcome": outcome,
            })
        })
        .collect();
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "tx_records".to_string(),
            serde_json::Value::Array(tx_records),
        );
    }
    value
}

/// Tx untuk daftar: tanpa signature/public_key/contract_code.
/// ML-DSA signature+pubkey hex ~7,5 KB per tx; daftar 10 tx = 90 KB
/// yang lewat tunnel gratis bisa puluhan detik. Detail /tx/{id} tetap
/// lengkap.
fn tx_summary_json(tx: &TransferTx) -> serde_json::Value {
    let mut value = serde_json::to_value(tx).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        object.remove("signature");
        object.remove("public_key");
        object.remove("contract_code");
        object.remove("contract_args");
    }
    value
}

/// Outcome untuk daftar: tanpa logs/events/return_value (detail tetap
/// lengkap lewat /tx/{id}).
fn outcome_summary_json(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(object) = value.as_object_mut() {
        object.remove("logs");
        object.remove("events");
        object.remove("return_value");
    }
    value
}

fn error_response(status: u16, message: impl Into<String>) -> Response<std::io::Cursor<Vec<u8>>> {
    json_response(status, serde_json::json!({ "error": message.into() }))
}

fn state_error_response(error: StateError) -> Response<std::io::Cursor<Vec<u8>>> {
    match error {
        StateError::Invalid(message) => error_response(400, message),
        StateError::NotFound(message) => error_response(404, message),
        StateError::Storage(message) => {
            eprintln!("RPC error internal: {message}");
            error_response(500, "error internal")
        }
    }
}

/// Hook submit mode consensus. Mengembalikan JSON respons atau pesan error.
pub type SubmitHook =
    Arc<dyn Fn(serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync>;

/// Hook opsional untuk node consensus.
#[derive(Clone, Default)]
pub struct RpcHooks {
    pub submit_tx: Option<SubmitHook>,
    pub submit_evidence: Option<SubmitHook>,
}

/// Membaca body request dengan batas ukuran; Err adalah respons siap
/// kirim (413 bila terlalu besar, 400 bila tidak terbaca).
fn read_body(
    request: &mut tiny_http::Request,
    max_bytes: u64,
) -> Result<String, Response<std::io::Cursor<Vec<u8>>>> {
    if let Some(length) = request.body_length() {
        if length as u64 > max_bytes {
            return Err(error_response(413, "body request terlalu besar"));
        }
    }
    let mut body = String::new();
    let read = request
        .as_reader()
        .take(max_bytes + 1)
        .read_to_string(&mut body);
    if read.is_err() {
        return Err(error_response(400, "body request tidak dapat dibaca"));
    }
    if body.len() as u64 > max_bytes {
        return Err(error_response(413, "body request terlalu besar"));
    }
    Ok(body)
}

fn handle(
    state: &Arc<Mutex<State>>,
    hooks: &RpcHooks,
    config: &RpcConfig,
    rate_limiter: &Mutex<RateLimiter>,
    request: &mut tiny_http::Request,
) -> Response<std::io::Cursor<Vec<u8>>> {
    let origin = request
        .headers()
        .iter()
        .find(|h| h.field.as_str().to_string().eq_ignore_ascii_case("origin"))
        .map(|h| h.value.as_str().to_string());
    let cors = config.cors_allow_origin(origin.as_deref());
    let mut response = handle_inner(state, hooks, config, rate_limiter, request);
    add_security_headers(&mut response, cors.as_deref());
    response
}

fn handle_inner(
    state: &Arc<Mutex<State>>,
    hooks: &RpcHooks,
    config: &RpcConfig,
    rate_limiter: &Mutex<RateLimiter>,
    request: &mut tiny_http::Request,
) -> Response<std::io::Cursor<Vec<u8>>> {
    let method = request.method().clone();
    if method == Method::Options {
        return preflight_response();
    }
    let ip = request
        .remote_addr()
        .map(|addr| addr.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let rate = rate_limiter
        .lock()
        .map(|mut limiter| limiter.allow(ip, Instant::now()))
        .unwrap_or(Ok(()));
    if let Err(retry_after) = rate {
        let mut response = error_response(
            429,
            format!(
                "terlalu banyak request dari IP ini (batas {} per menit)",
                config.rate_per_minute
            ),
        );
        response.add_header(header(b"Retry-After", retry_after.to_string().as_bytes()));
        return response;
    }
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or("/").to_string();
    let segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let query = match parse_query(&url) {
        Ok(query) => query,
        Err(message) => return error_response(400, message),
    };

    let mut state = match state.lock() {
        Ok(state) => state,
        Err(_) => return error_response(500, "state terkunci oleh thread yang panik"),
    };

    match (method, segments.as_slice()) {
        (Method::Get, ["health"]) => match state.latest_block() {
            Ok(block) => json_response(
                200,
                serde_json::json!({
                    "status": "ok",
                    "chain_name": CHAIN_NAME,
                    "chain_id": state.chain_id(),
                    "latest_height": block.height,
                    "latest_block_hash": block.hash,
                    "mode": if hooks.submit_tx.is_some() { "consensus" } else { "single" },
                    "validators": state.validators().len(),
                }),
            ),
            Err(error) => state_error_response(error),
        },
        (Method::Get, ["network"]) => match state.latest_block() {
            Ok(block) => {
                let validators = state.validators();
                let total_stake: u128 = validators.iter().map(|(_, stake)| *stake).sum();
                json_response(
                    200,
                    serde_json::json!({
                        "chain_name": CHAIN_NAME,
                        "chain_id": state.chain_id(),
                        "latest_height": block.height,
                        "latest_block_hash": block.hash,
                        "mode": if hooks.submit_tx.is_some() { "consensus" } else { "single" },
                        "validators_total": validators.len(),
                        "validators_active": state.active_validator_set().validators.len(),
                        "total_stake_base_units": total_stake.to_string(),
                        "total_stake_zel": format_zel_amount(total_stake),
                        "finality": "2/3 stake",
                        "token_name": TOKEN_NAME,
                        "token_ticker": TOKEN_TICKER,
                        "total_supply_zel": TOTAL_SUPPLY_ZEL,
                    }),
                )
            }
            Err(error) => state_error_response(error),
        },
        (Method::Get, ["blocks"]) => {
            let limit = match query_limit(&query, 20) {
                Ok(limit) => limit,
                Err(message) => return error_response(400, message),
            };
            let before = match query_u64(&query, "before") {
                Ok(before) => before,
                Err(message) => return error_response(400, message),
            };
            match state.blocks(limit, before) {
                Ok(blocks) => {
                    let summaries: Vec<serde_json::Value> = blocks
                        .iter()
                        .map(|block| {
                            serde_json::json!({
                                "height": block.height,
                                "hash": block.hash,
                                "prev_hash": block.prev_hash,
                                "timestamp_unix": block.timestamp_unix,
                                "proposer": block.proposer,
                                "round": block.round,
                                "tx_count": block.tx_ids.len(),
                                "state_root": block.state_root,
                                "precommit_count": block.precommits.len(),
                            })
                        })
                        .collect();
                    json_response(
                        200,
                        serde_json::json!({
                            "chain_id": state.chain_id(),
                            "latest_height": state.latest_height().unwrap_or(0),
                            "blocks": summaries,
                        }),
                    )
                }
                Err(error) => state_error_response(error),
            }
        }
        (Method::Get, ["address", address]) => {
            if !is_valid_address(address) {
                return error_response(400, format!("alamat tidak valid: {address}"));
            }
            let account = match state.account(address) {
                Ok(account) => account,
                Err(error) => return state_error_response(error),
            };
            let staking = match state.staking_info(address) {
                Ok(info) => info,
                Err(error) => return state_error_response(error),
            };
            let contract = match state.contract_info(address) {
                Ok((contract, _)) => serde_json::json!({
                    "code_hash": contract.code_hash,
                    "code_size_bytes": contract.code.len() / 2,
                    "deployer": contract.deployer,
                    "created_height": contract.created_height,
                    "storage_deposit_base_units": contract.storage_deposit.to_string(),
                    "storage_entries": contract.storage.len(),
                    "storage_bytes": contract.storage_bytes(),
                    "immutable": true,
                }),
                Err(StateError::NotFound(_)) => serde_json::Value::Null,
                Err(error) => return state_error_response(error),
            };
            let is_contract = !contract.is_null();
            json_response(
                200,
                serde_json::json!({
                    "address": address,
                    "balance_base_units": account.balance.to_string(),
                    "balance_zel": format_zel_amount(account.balance),
                    "nonce": account.nonce,
                    "is_contract": is_contract,
                    "contract": contract,
                    "is_validator": staking.is_validator,
                    "jailed": staking.jailed,
                    "jail_reason": staking.jail_reason.map(|r| r.as_str()),
                    "jailed_until_height": staking.jailed_until_height,
                    "jail_permanent": staking.jail_permanent,
                    "unjail_eligible": staking.unjail_eligible,
                    "pending_reward_base_units": staking.pending_reward.to_string(),
                    "pending_reward_zel": format_zel_amount(staking.pending_reward),
                }),
            )
        }
        (Method::Get, ["address", address, "txs"]) => {
            if !is_valid_address(address) {
                return error_response(400, format!("alamat tidak valid: {address}"));
            }
            let limit = match query_limit(&query, 50) {
                Ok(limit) => limit,
                Err(message) => return error_response(400, message),
            };
            let offset = match query_u64(&query, "offset") {
                Ok(offset) => offset.unwrap_or(0),
                Err(message) => return error_response(400, message),
            };
            let offset_usize = usize::try_from(offset).unwrap_or(usize::MAX);
            match state.address_txs(address, limit, offset_usize) {
                Ok((total, records)) => {
                    let transactions: Vec<serde_json::Value> = records
                        .into_iter()
                        .map(|(tx_id, record)| {
                            serde_json::json!({
                                "tx_id": tx_id,
                                "height": record.height,
                                "block_hash": record.block_hash,
                                "tx": tx_summary_json(&record.tx),
                                "outcome": outcome_summary_json(serde_json::json!(record.outcome)),
                            })
                        })
                        .collect();
                    json_response(
                        200,
                        serde_json::json!({
                            "address": address,
                            "total": total,
                            "limit": limit,
                            "offset": offset,
                            "transactions": transactions,
                        }),
                    )
                }
                Err(error) => state_error_response(error),
            }
        }
        (Method::Get, ["txs"]) => {
            let limit = match query_limit(&query, 20) {
                Ok(limit) => limit,
                Err(message) => return error_response(400, message),
            };
            let offset = match query_u64(&query, "offset") {
                Ok(offset) => offset.unwrap_or(0),
                Err(message) => return error_response(400, message),
            };
            let offset_usize = usize::try_from(offset).unwrap_or(usize::MAX);
            match state.latest_txs(limit, offset_usize) {
                Ok((has_more, records)) => {
                    let transactions: Vec<serde_json::Value> = records
                        .into_iter()
                        .map(|(tx_id, record)| {
                            serde_json::json!({
                                "tx_id": tx_id,
                                "height": record.height,
                                "block_hash": record.block_hash,
                                "tx": tx_summary_json(&record.tx),
                                "outcome": outcome_summary_json(serde_json::json!(record.outcome)),
                            })
                        })
                        .collect();
                    json_response(
                        200,
                        serde_json::json!({
                            "chain_id": state.chain_id(),
                            "latest_height": state.latest_height().unwrap_or(0),
                            "limit": limit,
                            "offset": offset,
                            "has_more": has_more,
                            "transactions": transactions,
                        }),
                    )
                }
                Err(error) => state_error_response(error),
            }
        }
        (Method::Get, ["balance", address]) => match state.account(address) {
            Ok(account) => json_response(
                200,
                serde_json::json!({
                    "address": address,
                    "balance_base_units": account.balance.to_string(),
                    "balance_zel": format_zel_amount(account.balance),
                    "nonce": account.nonce,
                }),
            ),
            Err(error) => state_error_response(error),
        },
        (Method::Post, ["tx"]) => {
            let body = match read_body(request, config.max_body_bytes) {
                Ok(body) => body,
                Err(response) => return response,
            };
            let tx: TransferTx = match serde_json::from_str(&body) {
                Ok(tx) => tx,
                Err(error) => {
                    return error_response(400, format!("JSON transaksi tidak valid: {error}"))
                }
            };
            let tx_id = match tx.tx_id() {
                Ok(tx_id) => tx_id,
                Err(error) => return error_response(400, error),
            };
            if let Some(hook) = &hooks.submit_tx {
                // Lepaskan lock state sebelum hook agar hook bebas membaca
                // state lewat jalur node.
                drop(state);
                let value = serde_json::to_value(&tx).unwrap_or_default();
                return match hook(value) {
                    Ok(result) => json_response(202, result),
                    Err(message) => error_response(400, message),
                };
            }
            match state.apply_transfer(&tx) {
                Ok(block) => {
                    let outcome = state.tx(&tx_id).ok().and_then(|record| record.outcome);
                    json_response(
                        200,
                        serde_json::json!({
                            "tx_id": tx_id,
                            "status": "final",
                            "height": block.height,
                            "block_hash": block.hash,
                            "outcome": outcome,
                        }),
                    )
                }
                Err(error) => state_error_response(error),
            }
        }
        (Method::Get, ["tx", tx_id]) => match state.tx(tx_id) {
            Ok(record) => json_response(
                200,
                serde_json::json!({
                    "tx_id": tx_id,
                    "status": "final",
                    "height": record.height,
                    "block_hash": record.block_hash,
                    "tx": record.tx,
                    "outcome": record.outcome,
                }),
            ),
            Err(error) => state_error_response(error),
        },
        (Method::Get, ["validators"]) => {
            let next_height = state.latest_height().unwrap_or(0) + 1;
            let min_self_stake = state.params().min_validator_self_stake_base_units;
            let validators: Vec<serde_json::Value> = state
                .validators()
                .into_iter()
                .map(|(validator, total_stake)| {
                    serde_json::json!({
                        "address": validator.address,
                        // public_key ML-DSA hex 2,6 KB/validator tidak
                        // dikirim di daftar; detail: /validator/{address}.
                        "self_stake_base_units": validator.self_stake.to_string(),
                        "total_stake_base_units": total_stake.to_string(),
                        "total_stake_zel": format_zel_amount(total_stake),
                        "pending_reward_base_units": validator.pending_reward.to_string(),
                        "jailed": validator.jailed,
                        "jail_reason": validator.jail_reason.map(|r| r.as_str()),
                        "jailed_until_height": validator.jailed_until_height,
                        "jail_permanent": validator.jail_permanent(),
                        "unjail_eligible": validator
                            .unjail_eligible_at(next_height, min_self_stake),
                        "missed_blocks": validator.missed_blocks,
                        "slashed_total_base_units": validator.slashed_total.to_string(),
                    })
                })
                .collect();
            json_response(
                200,
                serde_json::json!({
                    "chain_id": state.chain_id(),
                    "latest_height": state.latest_height().unwrap_or(0),
                    "validators": validators,
                }),
            )
        }
        (Method::Get, ["validator", address]) => {
            let next_height = state.latest_height().unwrap_or(0) + 1;
            let min_self_stake = state.params().min_validator_self_stake_base_units;
            match state
                .validators()
                .into_iter()
                .find(|(validator, _)| validator.address == *address)
            {
                Some((validator, total_stake)) => json_response(
                    200,
                    serde_json::json!({
                        "address": validator.address,
                        "public_key": validator.public_key,
                        "self_stake_base_units": validator.self_stake.to_string(),
                        "total_stake_base_units": total_stake.to_string(),
                        "total_stake_zel": format_zel_amount(total_stake),
                        "pending_reward_base_units": validator.pending_reward.to_string(),
                        "jailed": validator.jailed,
                        "jail_reason": validator.jail_reason.map(|r| r.as_str()),
                        "jailed_until_height": validator.jailed_until_height,
                        "jail_permanent": validator.jail_permanent(),
                        "unjail_eligible": validator
                            .unjail_eligible_at(next_height, min_self_stake),
                        "missed_blocks": validator.missed_blocks,
                        "slashed_total_base_units": validator.slashed_total.to_string(),
                    }),
                ),
                None => error_response(404, format!("validator {address} tidak ditemukan")),
            }
        }
        (Method::Get, ["staking", address]) => match state.staking_info(address) {
            Ok(info) => json_response(
                200,
                serde_json::json!({
                    "address": info.address,
                    "is_validator": info.is_validator,
                    "jailed": info.jailed,
                    "jail_reason": info.jail_reason.map(|r| r.as_str()),
                    "jailed_until_height": info.jailed_until_height,
                    "jail_permanent": info.jail_permanent,
                    "unjail_eligible": info.unjail_eligible,
                    "min_validator_self_stake_base_units":
                        info.min_validator_self_stake_base_units.to_string(),
                    "self_stake_base_units": info.self_stake.to_string(),
                    "total_stake_as_validator_base_units":
                        info.total_stake_as_validator.to_string(),
                    "delegations": info.delegations,
                    "unbonding": info.unbonding,
                    "pending_reward_base_units": info.pending_reward.to_string(),
                    "pending_reward_zel": format_zel_amount(info.pending_reward),
                }),
            ),
            Err(error) => state_error_response(error),
        },
        (Method::Post, ["evidence"]) => {
            let body = match read_body(request, config.max_body_bytes) {
                Ok(body) => body,
                Err(response) => return response,
            };
            let evidence: DoubleSignEvidence = match serde_json::from_str(&body) {
                Ok(evidence) => evidence,
                Err(error) => {
                    return error_response(400, format!("JSON bukti tidak valid: {error}"))
                }
            };
            match &hooks.submit_evidence {
                Some(hook) => {
                    drop(state);
                    let value = serde_json::to_value(&evidence).unwrap_or_default();
                    match hook(value) {
                        Ok(result) => json_response(202, result),
                        Err(message) => error_response(400, message),
                    }
                }
                None => error_response(400, "node ini tidak menerima bukti (bukan mode consensus)"),
            }
        }
        (Method::Get, ["contract", address]) => match state.contract_info(address) {
            Ok((contract, account)) => json_response(
                200,
                serde_json::json!({
                    "address": contract.address,
                    "code_hash": contract.code_hash,
                    "code_size_bytes": contract.code.len() / 2,
                    "deployer": contract.deployer,
                    "created_height": contract.created_height,
                    "balance_base_units": account.balance.to_string(),
                    "balance_zel": format_zel_amount(account.balance),
                    "storage_deposit_base_units": contract.storage_deposit.to_string(),
                    "storage_entries": contract.storage.len(),
                    "storage_bytes": contract.storage_bytes(),
                    "immutable": true,
                }),
            ),
            Err(error) => state_error_response(error),
        },
        (Method::Post, ["contract", address, "view"]) => {
            let body = match read_body(request, config.max_body_bytes) {
                Ok(body) => body,
                Err(response) => return response,
            };
            let request_json: serde_json::Value = match serde_json::from_str(&body) {
                Ok(value) => value,
                Err(error) => {
                    return error_response(400, format!("JSON view tidak valid: {error}"))
                }
            };
            let Some(method) = request_json.get("method").and_then(|v| v.as_str()) else {
                return error_response(400, "field method wajib diisi");
            };
            // args boleh JSON apa pun (dikirim apa adanya) atau hex lewat
            // args_hex untuk input biner.
            let args: Vec<u8> =
                if let Some(hex) = request_json.get("args_hex").and_then(|v| v.as_str()) {
                    match hex_decode(hex) {
                        Some(bytes) => bytes,
                        None => return error_response(400, "args_hex bukan hex kecil yang valid"),
                    }
                } else if let Some(args) = request_json.get("args") {
                    serde_json::to_vec(args).unwrap_or_default()
                } else {
                    Vec::new()
                };
            let caller = request_json.get("caller").and_then(|v| v.as_str());
            let gas_limit = request_json
                .get("gas_limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(1_000_000);
            match state.view_contract(address, method, &args, caller, gas_limit) {
                Ok(outcome) => {
                    let return_json = outcome
                        .return_value
                        .as_deref()
                        .and_then(hex_decode)
                        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
                    json_response(
                        200,
                        serde_json::json!({
                            "address": address,
                            "method": method,
                            "outcome": outcome,
                            "return_json": return_json,
                        }),
                    )
                }
                Err(error) => state_error_response(error),
            }
        }
        (Method::Get, ["block", "latest"]) => match state.latest_block() {
            Ok(block) => json_response(200, block_json(&state, &block)),
            Err(error) => state_error_response(error),
        },
        (Method::Get, ["block", height]) => {
            let Ok(height) = height.parse::<u64>() else {
                return error_response(400, format!("tinggi block tidak valid: {height}"));
            };
            match state.block(height) {
                Ok(block) => json_response(200, block_json(&state, &block)),
                Err(error) => state_error_response(error),
            }
        }
        (Method::Get, _) | (Method::Post, _) => {
            error_response(404, format!("endpoint tidak ditemukan: {path}"))
        }
        _ => error_response(405, "method tidak diizinkan"),
    }
}

/// Menjalankan server RPC single-node sampai proses dihentikan.
pub fn serve(state: State, listen: &str) -> std::io::Result<()> {
    serve_shared(Arc::new(Mutex::new(state)), listen, RpcHooks::default())
}

/// Menjalankan server RPC dengan state bersama dan hook consensus.
/// Request ditangani thread terpisah dengan batas bersamaan dari
/// konfigurasi env; selebihnya dibalas 503.
pub fn serve_shared(
    state: Arc<Mutex<State>>,
    listen: &str,
    hooks: RpcHooks,
) -> std::io::Result<()> {
    let config = RpcConfig::from_env();
    let server = Server::http(listen)
        .map_err(|error| std::io::Error::other(format!("gagal listen {listen}: {error}")))?;
    let rate_limiter = Arc::new(Mutex::new(RateLimiter::new(&config)));
    let config = Arc::new(config);
    // Semaphore sederhana: token di channel = slot request bersamaan.
    let (slot_tx, slot_rx) = std::sync::mpsc::sync_channel::<()>(config.max_concurrent);
    for _ in 0..config.max_concurrent {
        let _ = slot_tx.try_send(());
    }
    let slot_rx = Arc::new(Mutex::new(slot_rx));
    for mut request in server.incoming_requests() {
        let slot = slot_rx.lock().ok().and_then(|rx| rx.try_recv().ok());
        if slot.is_none() {
            let mut response = error_response(503, "server sibuk, coba lagi sebentar");
            add_security_headers(&mut response, None);
            let _ = request.respond(response);
            continue;
        }
        let state = Arc::clone(&state);
        let hooks = hooks.clone();
        let config = Arc::clone(&config);
        let rate_limiter = Arc::clone(&rate_limiter);
        let slot_tx = slot_tx.clone();
        std::thread::spawn(move || {
            let response = handle(&state, &hooks, &config, &rate_limiter, &mut request);
            let _ = request.respond(response);
            let _ = slot_tx.try_send(());
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_parsing_and_validation() {
        let params = parse_query("/blocks?limit=20&before=5").unwrap();
        assert_eq!(query_limit(&params, 20).unwrap(), 20);
        assert_eq!(query_u64(&params, "before").unwrap(), Some(5));
        assert!(parse_query("/blocks").unwrap().is_empty());
        // Clamp limit 1..=100.
        assert_eq!(
            query_limit(&parse_query("/blocks?limit=0").unwrap(), 20).unwrap(),
            1
        );
        assert_eq!(
            query_limit(&parse_query("/blocks?limit=9999").unwrap(), 20).unwrap(),
            100
        );
        assert_eq!(
            query_limit(&parse_query("/blocks").unwrap(), 50).unwrap(),
            50
        );
        // Nilai invalid, duplikat, dan bentuk rusak ditolak.
        assert!(query_u64(&parse_query("/blocks?before=-1").unwrap(), "before").is_err());
        assert!(query_u64(&parse_query("/blocks?before=abc").unwrap(), "before").is_err());
        assert!(query_u64(&parse_query("/blocks?before=").unwrap(), "before").is_err());
        assert!(query_u64(&parse_query("/blocks?before=1&before=2").unwrap(), "before").is_err());
        assert!(parse_query("/blocks?limit").is_err());
        assert!(parse_query("/blocks?limit=%zz").is_err());
        assert_eq!(
            query_u64(&parse_query("/x?offset=%32").unwrap(), "offset").unwrap(),
            Some(2)
        );
    }

    #[test]
    fn rate_limiter_token_bucket_burst_then_refill() {
        let config = RpcConfig {
            rate_per_minute: 60,
            burst: 3,
            ..RpcConfig::default()
        };
        let mut limiter = RateLimiter::new(&config);
        let ip = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
        let other = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
        let start = Instant::now();
        for _ in 0..3 {
            assert!(limiter.allow(ip, start).is_ok());
        }
        // Burst habis: ditolak dengan Retry-After, IP lain tidak terpengaruh.
        assert!(limiter.allow(ip, start).is_err());
        assert!(limiter.allow(other, start).is_ok());
        // Setelah 1 detik satu token terisi (60/menit).
        assert!(limiter.allow(ip, start + Duration::from_secs(1)).is_ok());
    }

    #[test]
    fn cors_allowlist_is_enforced() {
        let config = RpcConfig {
            cors_origins: vec!["http://127.0.0.1:18080".to_string()],
            ..RpcConfig::default()
        };
        assert_eq!(
            config
                .cors_allow_origin(Some("http://127.0.0.1:18080"))
                .as_deref(),
            Some("http://127.0.0.1:18080")
        );
        assert_eq!(
            config.cors_allow_origin(Some("https://jahat.example")),
            None
        );
        assert_eq!(config.cors_allow_origin(None), None);
        assert_eq!(
            RpcConfig::default().cors_allow_origin(None).as_deref(),
            Some("*")
        );
    }
}
