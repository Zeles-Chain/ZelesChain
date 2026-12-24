//! RPC HTTP JSON ZELES Fase 1 untuk wallet, explorer, dan SDK.
//!
//! Endpoint:
//! - `GET /health`
//! - `GET /balance/{address}`
//! - `POST /tx` (body: transaksi transfer JSON)
//! - `GET /tx/{id}`
//! - `GET /block/latest`
//! - `GET /block/{height}`
//!
//! Ini devnet single-node. Rate limit, WebSocket, dan API key menyusul pada
//! fase berikutnya; jangan paparkan RPC ini ke internet publik apa adanya.

use std::io::Read;
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Response, Server, StatusCode};
use zeles_state::{State, StateError};
use zeles_types::{format_zel_amount, TransferTx};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Batas ukuran body request. Transaksi Fase 1 hanya beberapa KB karena
/// public key dan signature ML-DSA-44 di-encode sebagai hex.
const MAX_BODY_BYTES: u64 = 1_000_000;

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

fn handle(
    state: &Arc<Mutex<State>>,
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
            match state.apply_transfer(&tx) {
                Ok(block) => json_response(
                    200,
                    serde_json::json!({
                        "tx_id": tx_id,
                        "height": block.height,
                        "block_hash": block.hash,
                    }),
                ),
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
                }),
            ),
            Err(error) => state_error_response(error),
        },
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

/// Menjalankan server RPC sampai proses dihentikan.
pub fn serve(state: State, listen: &str) -> std::io::Result<()> {
    let server = Server::http(listen)
        .map_err(|error| std::io::Error::other(format!("gagal listen {listen}: {error}")))?;
    let state = Arc::new(Mutex::new(state));
    for mut request in server.incoming_requests() {
        let response = handle(&state, &mut request);
        // Klien yang putus di tengah jalan bukan alasan node berhenti.
        let _ = request.respond(response);
    }
    Ok(())
}
