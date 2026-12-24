//! RPC HTTP JSON ZELES untuk wallet, explorer, dan SDK.
//!
//! Endpoint:
//! - `GET /health`
//! - `GET /balance/{address}`
//! - `POST /tx` (body: transaksi native JSON; transfer maupun staking)
//! - `GET /tx/{id}`
//! - `GET /block/latest`
//! - `GET /block/{height}`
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
//! Rate limit dan WebSocket menyusul; jangan paparkan RPC ini ke internet
//! publik apa adanya.

use std::io::Read;
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Response, Server, StatusCode};
use zeles_state::{State, StateError};
use zeles_types::{format_zel_amount, hex_decode, DoubleSignEvidence, TransferTx};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Batas ukuran body request. Deploy contract membawa kode WASM hex
/// sampai batas draft 512 KB (~1 MB hex) plus kunci/signature ML-DSA-44.
const MAX_BODY_BYTES: u64 = 4_000_000;

fn json_response(status: u16, value: serde_json::Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{\"error\":\"internal\"}".to_vec());
    Response::from_data(body)
        .with_status_code(StatusCode(status))
        .with_header(
            Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                .expect("header statis valid"),
        )
}

fn error_response(status: u16, message: impl Into<String>) -> Response<std::io::Cursor<Vec<u8>>> {
    json_response(status, serde_json::json!({ "error": message.into() }))
}

fn state_error_response(error: StateError) -> Response<std::io::Cursor<Vec<u8>>> {
    match error {
        StateError::Invalid(message) => error_response(400, message),
        StateError::NotFound(message) => error_response(404, message),
        StateError::Storage(message) => error_response(500, message),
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

fn handle(
    state: &Arc<Mutex<State>>,
    hooks: &RpcHooks,
    request: &mut tiny_http::Request,
) -> Response<std::io::Cursor<Vec<u8>>> {
    let method = request.method().clone();
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or("/").to_string();
    let segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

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
            let mut body = String::new();
            let read = request
                .as_reader()
                .take(MAX_BODY_BYTES + 1)
                .read_to_string(&mut body);
            if read.is_err() || body.len() as u64 > MAX_BODY_BYTES {
                return error_response(400, "body transaksi tidak dapat dibaca atau terlalu besar");
            }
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
                    "height": record.height,
                    "block_hash": record.block_hash,
                    "tx": record.tx,
                    "outcome": record.outcome,
                }),
            ),
            Err(error) => state_error_response(error),
        },
        (Method::Get, ["validators"]) => {
            let validators: Vec<serde_json::Value> = state
                .validators()
                .into_iter()
                .map(|(validator, total_stake)| {
                    serde_json::json!({
                        "address": validator.address,
                        "public_key": validator.public_key,
                        "self_stake_base_units": validator.self_stake.to_string(),
                        "total_stake_base_units": total_stake.to_string(),
                        "total_stake_zel": format_zel_amount(total_stake),
                        "pending_reward_base_units": validator.pending_reward.to_string(),
                        "jailed": validator.jailed,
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
        (Method::Get, ["staking", address]) => match state.staking_info(address) {
            Ok(info) => json_response(
                200,
                serde_json::json!({
                    "address": info.address,
                    "is_validator": info.is_validator,
                    "jailed": info.jailed,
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
            let mut body = String::new();
            let read = request
                .as_reader()
                .take(MAX_BODY_BYTES + 1)
                .read_to_string(&mut body);
            if read.is_err() || body.len() as u64 > MAX_BODY_BYTES {
                return error_response(400, "body bukti tidak dapat dibaca atau terlalu besar");
            }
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
            let mut body = String::new();
            let read = request
                .as_reader()
                .take(MAX_BODY_BYTES + 1)
                .read_to_string(&mut body);
            if read.is_err() || body.len() as u64 > MAX_BODY_BYTES {
                return error_response(400, "body view tidak dapat dibaca atau terlalu besar");
            }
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
            Ok(block) => json_response(200, serde_json::to_value(block).unwrap_or_default()),
            Err(error) => state_error_response(error),
        },
        (Method::Get, ["block", height]) => {
            let Ok(height) = height.parse::<u64>() else {
                return error_response(400, format!("tinggi block tidak valid: {height}"));
            };
            match state.block(height) {
                Ok(block) => json_response(200, serde_json::to_value(block).unwrap_or_default()),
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
pub fn serve_shared(
    state: Arc<Mutex<State>>,
    listen: &str,
    hooks: RpcHooks,
) -> std::io::Result<()> {
    let server = Server::http(listen)
        .map_err(|error| std::io::Error::other(format!("gagal listen {listen}: {error}")))?;
    for mut request in server.incoming_requests() {
        let response = handle(&state, &hooks, &mut request);
        // Klien yang putus di tengah jalan bukan alasan node berhenti.
        let _ = request.respond(response);
    }
    Ok(())
}
