//! SDK Rust ZELES: klien RPC, file kunci, transfer, staking, dan contract
//! (deploy/call/view) bertanda tangan lokal. CLI `zeles` memakai crate ini
//! agar logika tidak duplikat. Faucet menyusul pada fase berikutnya.

use serde::Deserialize;
use std::fmt;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;
use zeles_crypto::KeypairZeles;
use zeles_types::{
    hex_decode, hex_encode, DoubleSignEvidence, TransferTx, TxKind, TxOutcome,
    DRAFT_CONTRACT_BASE_FEE_BASE_UNITS, DRAFT_GAS_PRICE_BASE_UNITS, DRAFT_TESTNET_CHAIN_ID,
};

/// Gas limit default SDK/CLI untuk deploy/call contract (draft).
pub const DRAFT_DEFAULT_GAS_LIMIT: u64 = 2_000_000;

/// Fee maksimum contract: base fee + gas_limit * harga gas (draft).
/// Sisa gas yang tidak terpakai dikembalikan chain ke pengirim.
pub fn contract_max_fee(gas_limit: u64) -> u128 {
    DRAFT_CONTRACT_BASE_FEE_BASE_UNITS + gas_limit as u128 * DRAFT_GAS_PRICE_BASE_UNITS
}

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// RPC lokal default untuk devnet Fase 1 (draft).
pub const DRAFT_DEFAULT_RPC: &str = "http://127.0.0.1:26657";

/// Error SDK ZELES.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkError(pub String);

impl fmt::Display for SdkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for SdkError {}

type Result<T> = std::result::Result<T, SdkError>;

/// Respons `GET /health`.
#[derive(Debug, Clone, Deserialize)]
pub struct Health {
    pub status: String,
    pub chain_id: String,
    pub latest_height: u64,
    pub latest_block_hash: String,
}

/// Respons `GET /balance/{address}`.
#[derive(Debug, Clone, Deserialize)]
pub struct Balance {
    pub address: String,
    pub balance_base_units: String,
    pub balance_zel: String,
    pub nonce: u64,
}

impl Balance {
    /// Saldo dalam base unit.
    pub fn balance(&self) -> Result<u128> {
        self.balance_base_units
            .parse()
            .map_err(|_| SdkError("saldo dari RPC tidak valid".into()))
    }
}

/// Respons `POST /tx`.
#[derive(Debug, Clone, Deserialize)]
pub struct SubmitResult {
    pub tx_id: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub height: Option<u64>,
    #[serde(default)]
    pub block_hash: Option<String>,
    /// Outcome eksekusi untuk transaksi contract.
    #[serde(default)]
    pub outcome: Option<TxOutcome>,
}

/// Klien RPC HTTP JSON ZELES.
///
/// Implementasi HTTP/1.1 minimal di atas `TcpStream` agar SDK Fase 1 tidak
/// menarik dependensi HTTP besar. Hanya mendukung URL `http://host:port`.
#[derive(Debug, Clone)]
pub struct Client {
    base_url: String,
    host_port: String,
}

impl Client {
    /// Membuat klien dari base URL, mis. `http://127.0.0.1:26657`.
    pub fn new(base_url: impl Into<String>) -> Result<Self> {
        let base_url = base_url.into();
        let host_port = base_url
            .strip_prefix("http://")
            .ok_or_else(|| SdkError(format!("URL RPC harus http://... : {base_url}")))?
            .trim_end_matches('/')
            .to_string();
        if host_port.is_empty() || host_port.contains('/') {
            return Err(SdkError(format!("URL RPC tidak valid: {base_url}")));
        }
        Ok(Self {
            base_url,
            host_port,
        })
    }

    /// Base URL RPC.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn request(&self, method: &str, path: &str, body: Option<&str>) -> Result<serde_json::Value> {
        let mut stream = TcpStream::connect(&self.host_port).map_err(|error| {
            SdkError(format!("gagal terhubung ke RPC {}: {error}", self.base_url))
        })?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|error| SdkError(error.to_string()))?;
        let body = body.unwrap_or("");
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.host_port,
            body.len()
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|error| SdkError(format!("gagal mengirim request RPC: {error}")))?;
        let mut response = String::new();
        stream
            .read_to_string(&mut response)
            .map_err(|error| SdkError(format!("gagal membaca respons RPC: {error}")))?;
        let (head, response_body) = response
            .split_once("\r\n\r\n")
            .ok_or_else(|| SdkError("respons RPC tidak valid".into()))?;
        let status: u16 = head
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .ok_or_else(|| SdkError("status respons RPC tidak valid".into()))?;
        // tiny_http memakai Content-Length; tangani juga chunked sederhana.
        let decoded_body = if head.to_lowercase().contains("transfer-encoding: chunked") {
            decode_chunked(response_body)
        } else {
            response_body.to_string()
        };
        let value: serde_json::Value = serde_json::from_str(&decoded_body)
            .map_err(|_| SdkError(format!("respons RPC bukan JSON: {decoded_body}")))?;
        if !(200..300).contains(&status) {
            let message = value
                .get("error")
                .and_then(|error| error.as_str())
                .unwrap_or("error RPC tidak dikenal")
                .to_string();
            return Err(SdkError(message));
        }
        Ok(value)
    }

    /// `GET /health`.
    pub fn health(&self) -> Result<Health> {
        let value = self.request("GET", "/health", None)?;
        serde_json::from_value(value).map_err(|error| SdkError(error.to_string()))
    }

    /// `GET /balance/{address}`.
    pub fn balance(&self, address: &str) -> Result<Balance> {
        let value = self.request("GET", &format!("/balance/{address}"), None)?;
        serde_json::from_value(value).map_err(|error| SdkError(error.to_string()))
    }

    /// `POST /tx` untuk transaksi yang sudah ditandatangani.
    pub fn submit_tx(&self, tx: &TransferTx) -> Result<SubmitResult> {
        let body = serde_json::to_string(tx).map_err(|error| SdkError(error.to_string()))?;
        let value = self.request("POST", "/tx", Some(&body))?;
        serde_json::from_value(value).map_err(|error| SdkError(error.to_string()))
    }

    /// Transfer ZEL: ambil nonce dan chain ID dari node, tanda tangan lokal,
    /// lalu kirim. Kunci tidak pernah meninggalkan perangkat.
    pub fn transfer(
        &self,
        keypair: &KeypairZeles,
        to: &str,
        amount_base_units: u128,
        fee_base_units: u128,
    ) -> Result<SubmitResult> {
        // Retry nonce: node RPC dapat tertinggal satu block dari node
        // tempat transaksi sebelumnya final.
        for attempt in 0..5 {
            let health = self.health()?;
            let account = self.balance(keypair.address())?;
            let mut tx = TransferTx::unsigned(
                health.chain_id,
                keypair.address(),
                to,
                amount_base_units,
                fee_base_units,
                account.nonce,
            );
            keypair
                .sign_transfer(&mut tx)
                .map_err(|error| SdkError(error.to_string()))?;
            match self.submit_and_wait(&tx) {
                Ok(result) => return Ok(result),
                Err(error) if attempt < 4 && error.0.contains("nonce") => {
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("loop retry nonce selalu return")
    }

    /// Menunggu transaksi final (mode consensus) dengan polling `GET /tx`.
    pub fn wait_final(&self, tx_id: &str, timeout: Duration) -> Result<SubmitResult> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match self.request("GET", &format!("/tx/{tx_id}"), None) {
                Ok(value) => {
                    return Ok(SubmitResult {
                        tx_id: tx_id.to_string(),
                        status: Some("final".to_string()),
                        height: value.get("height").and_then(|v| v.as_u64()),
                        block_hash: value
                            .get("block_hash")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        outcome: value
                            .get("outcome")
                            .and_then(|v| serde_json::from_value(v.clone()).ok()),
                    });
                }
                Err(error) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(SdkError(format!(
                            "transaksi {tx_id} belum final sebelum timeout: {error}"
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
    }

    fn submit_and_wait(&self, tx: &TransferTx) -> Result<SubmitResult> {
        let result = self.submit_tx(tx)?;
        if result.status.as_deref() == Some("pending") {
            self.wait_final(&result.tx_id, Duration::from_secs(60))
        } else {
            Ok(result)
        }
    }

    /// Transaksi native generik bertanda tangan lokal.
    pub fn send_tx(
        &self,
        keypair: &KeypairZeles,
        kind: TxKind,
        to: &str,
        amount_base_units: u128,
        fee_base_units: u128,
    ) -> Result<SubmitResult> {
        for attempt in 0..5 {
            let health = self.health()?;
            let account = self.balance(keypair.address())?;
            let mut tx = TransferTx::unsigned_kind(
                kind,
                health.chain_id,
                keypair.address(),
                to,
                amount_base_units,
                fee_base_units,
                account.nonce,
            );
            keypair
                .sign_tx(&mut tx)
                .map_err(|error| SdkError(error.to_string()))?;
            match self.submit_and_wait(&tx) {
                Ok(result) => return Ok(result),
                Err(error) if attempt < 4 && error.0.contains("nonce") => {
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("loop retry nonce selalu return")
    }

    /// Delegate stake ke validator.
    pub fn delegate(
        &self,
        keypair: &KeypairZeles,
        validator: &str,
        amount_base_units: u128,
        fee_base_units: u128,
    ) -> Result<SubmitResult> {
        self.send_tx(
            keypair,
            TxKind::Delegate,
            validator,
            amount_base_units,
            fee_base_units,
        )
    }

    /// Undelegate stake dari validator (masuk unbonding).
    pub fn undelegate(
        &self,
        keypair: &KeypairZeles,
        validator: &str,
        amount_base_units: u128,
        fee_base_units: u128,
    ) -> Result<SubmitResult> {
        self.send_tx(
            keypair,
            TxKind::Undelegate,
            validator,
            amount_base_units,
            fee_base_units,
        )
    }

    /// Claim reward dari delegasi ke validator (dan self-reward bila
    /// pengirim adalah validator itu sendiri).
    pub fn claim_reward(
        &self,
        keypair: &KeypairZeles,
        validator: &str,
        fee_base_units: u128,
    ) -> Result<SubmitResult> {
        self.send_tx(keypair, TxKind::ClaimReward, validator, 0, fee_base_units)
    }

    /// `GET /validators` sebagai JSON mentah.
    pub fn validators(&self) -> Result<serde_json::Value> {
        self.request("GET", "/validators", None)
    }

    /// `GET /staking/{address}` sebagai JSON mentah.
    pub fn staking(&self, address: &str) -> Result<serde_json::Value> {
        self.request("GET", &format!("/staking/{address}"), None)
    }

    /// Deploy contract WASM. `init_args` adalah byte args init (contoh
    /// resmi: JSON). Alamat contract ada di `outcome.contract_address`
    /// setelah final.
    #[allow(clippy::too_many_arguments)]
    pub fn deploy_contract(
        &self,
        keypair: &KeypairZeles,
        code: &[u8],
        init_args: &[u8],
        attached_base_units: u128,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        // Retry nonce: node RPC dapat tertinggal satu block dari node
        // tempat transaksi sebelumnya final.
        for attempt in 0..5 {
            let health = self.health()?;
            let account = self.balance(keypair.address())?;
            let mut tx = TransferTx::unsigned_deploy(
                health.chain_id,
                keypair.address(),
                code,
                init_args,
                attached_base_units,
                max_fee_base_units,
                gas_limit,
                account.nonce,
            );
            keypair
                .sign_tx(&mut tx)
                .map_err(|error| SdkError(error.to_string()))?;
            match self.submit_and_wait(&tx) {
                Ok(result) => return Ok(result),
                Err(error) if attempt < 4 && error.0.contains("nonce") => {
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("loop retry nonce selalu return")
    }

    /// Call method contract dengan args byte (contoh resmi: JSON).
    #[allow(clippy::too_many_arguments)]
    pub fn call_contract(
        &self,
        keypair: &KeypairZeles,
        contract: &str,
        method: &str,
        args: &[u8],
        attached_base_units: u128,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        for attempt in 0..5 {
            let health = self.health()?;
            let account = self.balance(keypair.address())?;
            let mut tx = TransferTx::unsigned_call(
                health.chain_id,
                keypair.address(),
                contract,
                method,
                args,
                attached_base_units,
                max_fee_base_units,
                gas_limit,
                account.nonce,
            );
            keypair
                .sign_tx(&mut tx)
                .map_err(|error| SdkError(error.to_string()))?;
            match self.submit_and_wait(&tx) {
                Ok(result) => return Ok(result),
                Err(error) if attempt < 4 && error.0.contains("nonce") => {
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("loop retry nonce selalu return")
    }

    /// `GET /contract/{address}` sebagai JSON mentah.
    pub fn contract_info(&self, address: &str) -> Result<serde_json::Value> {
        self.request("GET", &format!("/contract/{address}"), None)
    }

    /// View call read-only. `args` adalah JSON mentah argumen.
    pub fn view_contract(
        &self,
        address: &str,
        method: &str,
        args: &[u8],
    ) -> Result<serde_json::Value> {
        let args_json: serde_json::Value = if args.is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_slice(args)
                .map_err(|error| SdkError(format!("args view bukan JSON valid: {error}")))?
        };
        let body = serde_json::json!({
            "method": method,
            "args": args_json,
            "gas_limit": DRAFT_DEFAULT_GAS_LIMIT,
        })
        .to_string();
        self.request("POST", &format!("/contract/{address}/view"), Some(&body))
    }

    // ---- Swap AMM (Fase 5) ----

    /// Info pool AMM (`pool_info` view): reserve, total LP, token.
    pub fn pool_info(&self, amm: &str) -> Result<serde_json::Value> {
        self.view_contract(amm, "pool_info", b"{}")
    }

    /// Quote swap: `zel_in` true untuk ZEL→token, false token→ZEL.
    /// Jumlah dalam base unit.
    pub fn quote_swap(
        &self,
        amm: &str,
        zel_in: bool,
        amount_base_units: u128,
    ) -> Result<serde_json::Value> {
        let method = if zel_in {
            "quote_zel_in"
        } else {
            "quote_token_in"
        };
        let args = serde_json::json!({ "amount": amount_base_units.to_string() }).to_string();
        self.view_contract(amm, method, args.as_bytes())
    }

    /// Saldo token ZRC-20 satu alamat (view `balance_of`).
    pub fn token_balance(&self, token: &str, address: &str) -> Result<serde_json::Value> {
        let args = serde_json::json!({ "address": address }).to_string();
        self.view_contract(token, "balance_of", args.as_bytes())
    }

    /// Approve spender (mis. pool AMM) menarik token ZRC-20.
    pub fn approve_token(
        &self,
        keypair: &KeypairZeles,
        token: &str,
        spender: &str,
        amount_base_units: u128,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        let args = serde_json::json!({
            "spender": spender,
            "amount": amount_base_units.to_string(),
        })
        .to_string();
        self.call_contract(
            keypair,
            token,
            "approve",
            args.as_bytes(),
            0,
            gas_limit,
            max_fee_base_units,
        )
    }

    /// Swap ZEL (dilampirkan) menjadi token pool.
    #[allow(clippy::too_many_arguments)]
    pub fn swap_zel_for_token(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        zel_in_base_units: u128,
        min_out_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        let args = serde_json::json!({
            "min_out": min_out_base_units.to_string(),
            "deadline_height": deadline_height,
        })
        .to_string();
        self.call_contract(
            keypair,
            amm,
            "swap_zel_for_token",
            args.as_bytes(),
            zel_in_base_units,
            gas_limit,
            max_fee_base_units,
        )
    }

    /// Swap token menjadi ZEL. Wajib `approve_token` ke pool lebih dulu.
    #[allow(clippy::too_many_arguments)]
    pub fn swap_token_for_zel(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        token_in_base_units: u128,
        min_out_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        let args = serde_json::json!({
            "token_amount": token_in_base_units.to_string(),
            "min_out": min_out_base_units.to_string(),
            "deadline_height": deadline_height,
        })
        .to_string();
        self.call_contract(
            keypair,
            amm,
            "swap_token_for_zel",
            args.as_bytes(),
            0,
            gas_limit,
            max_fee_base_units,
        )
    }

    /// Tambah likuiditas: lampirkan ZEL + token (wajib approve dulu).
    #[allow(clippy::too_many_arguments)]
    pub fn add_liquidity(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        zel_in_base_units: u128,
        token_in_base_units: u128,
        min_lp_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        let args = serde_json::json!({
            "token_amount": token_in_base_units.to_string(),
            "min_lp": min_lp_base_units.to_string(),
            "deadline_height": deadline_height,
        })
        .to_string();
        self.call_contract(
            keypair,
            amm,
            "add_liquidity",
            args.as_bytes(),
            zel_in_base_units,
            gas_limit,
            max_fee_base_units,
        )
    }

    /// Tarik likuiditas sebesar LP yang dimiliki.
    #[allow(clippy::too_many_arguments)]
    pub fn remove_liquidity(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        lp_base_units: u128,
        min_zel_base_units: u128,
        min_token_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        let args = serde_json::json!({
            "lp_amount": lp_base_units.to_string(),
            "min_zel": min_zel_base_units.to_string(),
            "min_token": min_token_base_units.to_string(),
            "deadline_height": deadline_height,
        })
        .to_string();
        self.call_contract(
            keypair,
            amm,
            "remove_liquidity",
            args.as_bytes(),
            0,
            gas_limit,
            max_fee_base_units,
        )
    }

    /// Wrap ZEL menjadi WZEL 1:1 (deposit).
    pub fn wrap_zel(
        &self,
        keypair: &KeypairZeles,
        wzel: &str,
        zel_in_base_units: u128,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        self.call_contract(
            keypair,
            wzel,
            "deposit",
            b"{}",
            zel_in_base_units,
            gas_limit,
            max_fee_base_units,
        )
    }

    /// Unwrap WZEL menjadi ZEL 1:1 (withdraw).
    pub fn unwrap_zel(
        &self,
        keypair: &KeypairZeles,
        wzel: &str,
        amount_base_units: u128,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        let args = serde_json::json!({ "amount": amount_base_units.to_string() }).to_string();
        self.call_contract(
            keypair,
            wzel,
            "withdraw",
            args.as_bytes(),
            0,
            gas_limit,
            max_fee_base_units,
        )
    }

    /// Quote pool generik; `a_in` true = sisi A masuk.
    pub fn quote_pool(
        &self,
        amm: &str,
        a_in: bool,
        amount_base_units: u128,
    ) -> Result<serde_json::Value> {
        let method = if a_in { "quote_a_in" } else { "quote_b_in" };
        let args = serde_json::json!({ "amount": amount_base_units.to_string() }).to_string();
        self.view_contract(amm, method, args.as_bytes())
    }

    /// Swap pool generik. Sisi token wajib approve dulu; sisi native
    /// dilampirkan lewat `attached_base_units`.
    #[allow(clippy::too_many_arguments)]
    pub fn swap_pool(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        a_in: bool,
        amount_base_units: u128,
        attached_base_units: u128,
        min_out_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        let args = serde_json::json!({
            "amount": amount_base_units.to_string(),
            "min_out": min_out_base_units.to_string(),
            "deadline_height": deadline_height,
        })
        .to_string();
        self.call_contract(
            keypair,
            amm,
            if a_in { "swap_a_for_b" } else { "swap_b_for_a" },
            args.as_bytes(),
            attached_base_units,
            gas_limit,
            max_fee_base_units,
        )
    }

    /// Tambah likuiditas pool token-token (approve kedua token dulu).
    #[allow(clippy::too_many_arguments)]
    pub fn add_liquidity_tokens(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        amount_a_base_units: u128,
        amount_b_base_units: u128,
        min_lp_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        let args = serde_json::json!({
            "amount_a": amount_a_base_units.to_string(),
            "amount_b": amount_b_base_units.to_string(),
            "min_lp": min_lp_base_units.to_string(),
            "deadline_height": deadline_height,
        })
        .to_string();
        self.call_contract(
            keypair,
            amm,
            "add_liquidity_tokens",
            args.as_bytes(),
            0,
            gas_limit,
            max_fee_base_units,
        )
    }

    /// `POST /evidence` bukti double-sign.
    pub fn submit_evidence(&self, evidence: &DoubleSignEvidence) -> Result<serde_json::Value> {
        let body = serde_json::to_string(evidence).map_err(|error| SdkError(error.to_string()))?;
        self.request("POST", "/evidence", Some(&body))
    }
}

fn decode_chunked(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some((size_line, after)) = rest.split_once("\r\n") {
        let Ok(size) = usize::from_str_radix(size_line.trim(), 16) else {
            break;
        };
        if size == 0 || after.len() < size {
            break;
        }
        out.push_str(&after[..size]);
        rest = &after[size..];
        rest = rest.strip_prefix("\r\n").unwrap_or(rest);
    }
    out
}

/// Menyimpan seed kunci sebagai hex ke file baru dengan permission 0600 di
/// Unix. Menolak menimpa file yang sudah ada.
pub fn save_key_file(path: impl AsRef<Path>, keypair: &KeypairZeles) -> Result<()> {
    let path = path.as_ref();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|error| {
        SdkError(format!(
            "gagal membuat file kunci {}: {error}",
            path.display()
        ))
    })?;
    writeln!(file, "{}", hex_encode(keypair.seed()))
        .map_err(|error| SdkError(format!("gagal menulis file kunci: {error}")))?;
    Ok(())
}

/// Memuat keypair dari file seed hex yang dibuat `save_key_file`.
pub fn load_key_file(path: impl AsRef<Path>) -> Result<KeypairZeles> {
    let path = path.as_ref();
    let text = std::fs::read_to_string(path).map_err(|error| {
        SdkError(format!(
            "gagal membaca file kunci {}: {error}",
            path.display()
        ))
    })?;
    let seed_bytes = hex_decode(text.trim())
        .ok_or_else(|| SdkError("file kunci bukan seed hex yang valid".into()))?;
    let seed: [u8; 32] = seed_bytes
        .try_into()
        .map_err(|_| SdkError("seed file kunci harus tepat 32 byte".into()))?;
    Ok(KeypairZeles::from_seed(seed))
}

/// Chain ID testnet draft, diekspor ulang untuk kenyamanan klien.
pub const TESTNET_CHAIN_ID_DRAFT: &str = DRAFT_TESTNET_CHAIN_ID;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_file_roundtrip() {
        // Seed uji publik. TEST ONLY — jangan pernah dipakai untuk dana nyata.
        let keypair = KeypairZeles::from_seed([0x07; 32]);
        let path =
            std::env::temp_dir().join(format!("zeles-sdk-key-test-{}.sk", std::process::id()));
        let _ = std::fs::remove_file(&path);
        save_key_file(&path, &keypair).unwrap();
        // Menimpa file kunci yang ada harus ditolak.
        assert!(save_key_file(&path, &keypair).is_err());
        let loaded = load_key_file(&path).unwrap();
        assert_eq!(loaded.address(), keypair.address());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn client_rejects_bad_url() {
        assert!(Client::new("https://example.com").is_err());
        assert!(Client::new("http://127.0.0.1:26657").is_ok());
    }
}
