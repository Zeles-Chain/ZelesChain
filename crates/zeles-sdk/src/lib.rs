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
///
/// `ambiguous` berarti status transaksi tidak pasti (mis. timeout setelah
/// submit): transaksi MUNGKIN sudah diterima/final di chain. Error seperti
/// ini membawa `tx_id` dan TIDAK boleh ditindaklanjuti dengan mengirim
/// ulang operasi memakai nonce baru (risiko double-submit/double-spend);
/// cek `GET /tx/{tx_id}` terlebih dahulu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkError {
    message: String,
    tx_id: Option<String>,
    ambiguous: bool,
}

impl SdkError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            tx_id: None,
            ambiguous: false,
        }
    }

    /// Error ambigu untuk transaksi `tx_id` yang statusnya tidak pasti.
    pub fn ambiguous_submit(tx_id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            tx_id: Some(tx_id.into()),
            ambiguous: true,
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Tx ID terkait, bila error menyangkut transaksi tertentu.
    pub fn tx_id(&self) -> Option<&str> {
        self.tx_id.as_deref()
    }

    /// Status transaksi tidak pasti; jangan retry operasi dengan nonce baru.
    pub fn is_ambiguous(&self) -> bool {
        self.ambiguous
    }

    /// Penolakan nonce definitif dari node (transaksi tidak diterima),
    /// satu-satunya error yang aman di-retry dengan nonce segar.
    pub fn is_nonce_rejection(&self) -> bool {
        !self.ambiguous && self.message.contains("nonce")
    }

    /// Error transport/timeout: request mungkin sudah sampai ke node,
    /// jadi untuk submit transaksi statusnya ambigu.
    fn transport(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            tx_id: None,
            ambiguous: true,
        }
    }

    fn with_tx_id(mut self, tx_id: &str) -> Self {
        if self.tx_id.is_none() {
            self.tx_id = Some(tx_id.to_string());
        }
        self
    }
}

impl fmt::Display for SdkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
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
            .map_err(|_| SdkError::new("saldo dari RPC tidak valid"))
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
    /// Jendela cek status tx setelah submit ambigu sebelum kiriman identik.
    submit_confirm_timeout: Duration,
    /// Batas menunggu transaksi pending menjadi final.
    wait_final_timeout: Duration,
}

impl Client {
    /// Membuat klien dari base URL, mis. `http://127.0.0.1:26657`.
    pub fn new(base_url: impl Into<String>) -> Result<Self> {
        let base_url = base_url.into();
        let host_port = base_url
            .strip_prefix("http://")
            .ok_or_else(|| SdkError::new(format!("URL RPC harus http://... : {base_url}")))?
            .trim_end_matches('/')
            .to_string();
        if host_port.is_empty() || host_port.contains('/') {
            return Err(SdkError::new(format!("URL RPC tidak valid: {base_url}")));
        }
        Ok(Self {
            base_url,
            host_port,
            submit_confirm_timeout: Duration::from_secs(10),
            wait_final_timeout: Duration::from_secs(60),
        })
    }

    /// Base URL RPC.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Mengatur timeout pemulihan submit ambigu dan menunggu final.
    pub fn with_submit_timeouts(
        mut self,
        submit_confirm_timeout: Duration,
        wait_final_timeout: Duration,
    ) -> Self {
        self.submit_confirm_timeout = submit_confirm_timeout;
        self.wait_final_timeout = wait_final_timeout;
        self
    }

    fn request(&self, method: &str, path: &str, body: Option<&str>) -> Result<serde_json::Value> {
        let mut stream = TcpStream::connect(&self.host_port).map_err(|error| {
            SdkError::transport(format!("gagal terhubung ke RPC {}: {error}", self.base_url))
        })?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|error| SdkError::new(error.to_string()))?;
        let body = body.unwrap_or("");
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.host_port,
            body.len()
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|error| SdkError::transport(format!("gagal mengirim request RPC: {error}")))?;
        let mut response = String::new();
        stream
            .read_to_string(&mut response)
            .map_err(|error| SdkError::transport(format!("gagal membaca respons RPC: {error}")))?;
        let (head, response_body) = response
            .split_once("\r\n\r\n")
            .ok_or_else(|| SdkError::transport("respons RPC tidak valid"))?;
        let status: u16 = head
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .ok_or_else(|| SdkError::transport("status respons RPC tidak valid"))?;
        // tiny_http memakai Content-Length; tangani juga chunked sederhana.
        let decoded_body = if head.to_lowercase().contains("transfer-encoding: chunked") {
            decode_chunked(response_body)
        } else {
            response_body.to_string()
        };
        let value: serde_json::Value = serde_json::from_str(&decoded_body)
            .map_err(|_| SdkError::transport(format!("respons RPC bukan JSON: {decoded_body}")))?;
        if !(200..300).contains(&status) {
            let message = value
                .get("error")
                .and_then(|error| error.as_str())
                .unwrap_or("error RPC tidak dikenal")
                .to_string();
            // 5xx dapat terjadi setelah node menerima transaksi (ambigu);
            // 4xx adalah penolakan definitif sebelum diterima.
            return Err(if status >= 500 {
                SdkError::transport(message)
            } else {
                SdkError::new(message)
            });
        }
        Ok(value)
    }

    /// `GET /health`.
    pub fn health(&self) -> Result<Health> {
        let value = self.request("GET", "/health", None)?;
        serde_json::from_value(value).map_err(|error| SdkError::new(error.to_string()))
    }

    /// `GET /balance/{address}`.
    pub fn balance(&self, address: &str) -> Result<Balance> {
        let value = self.request("GET", &format!("/balance/{address}"), None)?;
        serde_json::from_value(value).map_err(|error| SdkError::new(error.to_string()))
    }

    /// `POST /tx` untuk transaksi yang sudah ditandatangani.
    ///
    /// Bila submit timeout/gagal transport, error bersifat ambigu dan
    /// membawa tx_id: transaksi mungkin sudah diterima node. Jangan
    /// mengirim ulang operasi dengan nonce baru; cek status tx_id ini
    /// (atau pakai jalur `transfer`/`send_tx` yang memulihkan otomatis).
    pub fn submit_tx(&self, tx: &TransferTx) -> Result<SubmitResult> {
        let tx_id = tx.tx_id().map_err(SdkError::new)?;
        let body = serde_json::to_string(tx).map_err(|error| SdkError::new(error.to_string()))?;
        let value = self
            .request("POST", "/tx", Some(&body))
            .map_err(|error| error.with_tx_id(&tx_id))?;
        serde_json::from_value(value).map_err(|error| SdkError::new(error.to_string()))
    }

    /// `GET /tx/{tx_id}`: hasil final bila transaksi sudah masuk block,
    /// `Ok(None)` bila node belum mengenalnya (belum final/masih pending).
    pub fn tx_status(&self, tx_id: &str) -> Result<Option<SubmitResult>> {
        match self.request("GET", &format!("/tx/{tx_id}"), None) {
            Ok(value) => Ok(Some(SubmitResult {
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
            })),
            Err(error) if !error.is_ambiguous() => Ok(None),
            Err(error) => Err(error),
        }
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
                .map_err(|error| SdkError::new(error.to_string()))?;
            match self.submit_and_wait(&tx) {
                Ok(result) => return Ok(result),
                Err(error) if attempt < 4 && error.is_nonce_rejection() => {
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("loop retry nonce selalu return")
    }

    /// Menunggu transaksi final (mode consensus) dengan polling `GET /tx`.
    ///
    /// Timeout di sini ambigu: transaksi masih dapat final sesudahnya,
    /// jadi error membawa tx_id dan tidak boleh di-retry sebagai operasi
    /// baru dengan nonce lain.
    pub fn wait_final(&self, tx_id: &str, timeout: Duration) -> Result<SubmitResult> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match self.tx_status(tx_id) {
                Ok(Some(result)) => return Ok(result),
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(SdkError::ambiguous_submit(
                            tx_id,
                            format!(
                                "transaksi {tx_id} belum final sebelum timeout;                                  statusnya tidak pasti, cek GET /tx/{tx_id} sebelum                                  mengirim ulang apa pun"
                            ),
                        ));
                    }
                }
                Err(error) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(SdkError::ambiguous_submit(
                            tx_id,
                            format!(
                                "transaksi {tx_id} belum terkonfirmasi final sebelum                                  timeout ({error}); cek GET /tx/{tx_id} sebelum                                  mengirim ulang apa pun"
                            ),
                        ));
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Submit + tunggu final, dengan pemulihan timeout ambigu:
    ///
    /// 1. tx_id dihitung lokal sebelum submit.
    /// 2. Bila submit timeout/gagal transport, status tx_id dicek dulu
    ///    (`GET /tx/{tx_id}`) — transaksi mungkin sudah final.
    /// 3. Bila belum final, transaksi yang SAMA PERSIS (tx_id/nonce sama)
    ///    dikirim ulang sekali: mempool node mendedup tx_id identik dan
    ///    menolak tx yang sudah final, jadi ini tidak dapat menjadi
    ///    double-submit. Operasi TIDAK PERNAH dibangun ulang dengan nonce
    ///    baru setelah submit ambigu.
    /// 4. Bila tetap tidak pasti, error ambigu membawa tx_id.
    fn submit_and_wait(&self, tx: &TransferTx) -> Result<SubmitResult> {
        let tx_id = tx.tx_id().map_err(SdkError::new)?;
        match self.submit_tx(tx) {
            Ok(result) => self.finish_submit(result),
            Err(error) if error.is_ambiguous() => self.recover_ambiguous_submit(tx, &tx_id, error),
            Err(error) => Err(error),
        }
    }

    fn finish_submit(&self, result: SubmitResult) -> Result<SubmitResult> {
        if result.status.as_deref() == Some("pending") {
            self.wait_final(&result.tx_id, self.wait_final_timeout)
        } else {
            Ok(result)
        }
    }

    fn recover_ambiguous_submit(
        &self,
        tx: &TransferTx,
        tx_id: &str,
        cause: SdkError,
    ) -> Result<SubmitResult> {
        // 1) Mungkin sudah final walau respons submit hilang.
        if let Ok(result) = self.wait_final(tx_id, self.submit_confirm_timeout) {
            return Ok(result);
        }
        // 2) Kirim ulang transaksi identik (aman: dedup tx_id di mempool).
        match self.submit_tx(tx) {
            Ok(result) => self.finish_submit(result),
            Err(error) if !error.is_ambiguous() => {
                // Penolakan definitif pada kiriman identik (mis. sudah
                // final / nonce sudah lewat) berarti tx pertama mungkin
                // sudah masuk: cek statusnya sekali lagi sebelum menyerah.
                if let Ok(result) = self.wait_final(tx_id, self.submit_confirm_timeout) {
                    return Ok(result);
                }
                Err(SdkError::ambiguous_submit(
                    tx_id,
                    format!(
                        "status transaksi {tx_id} tidak pasti setelah timeout submit                          ({cause}); kiriman identik ditolak ({error}) tetapi transaksi                          belum terlihat final. Jangan kirim ulang operasi dengan nonce                          baru; cek GET /tx/{tx_id} terlebih dahulu"
                    ),
                ))
            }
            Err(error) => {
                if let Ok(result) = self.wait_final(tx_id, self.wait_final_timeout) {
                    return Ok(result);
                }
                Err(SdkError::ambiguous_submit(
                    tx_id,
                    format!(
                        "status transaksi {tx_id} tidak pasti setelah timeout submit                          ({cause}; kiriman identik juga gagal: {error}). Jangan kirim                          ulang operasi dengan nonce baru; cek GET /tx/{tx_id} terlebih dahulu"
                    ),
                ))
            }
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
                .map_err(|error| SdkError::new(error.to_string()))?;
            match self.submit_and_wait(&tx) {
                Ok(result) => return Ok(result),
                Err(error) if attempt < 4 && error.is_nonce_rejection() => {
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

    /// Unjail validator sendiri setelah masa jail downtime selesai.
    /// Hanya validator jailed itu sendiri yang dapat mengirimnya;
    /// jail double-sign permanen dan akan ditolak chain.
    pub fn unjail(&self, keypair: &KeypairZeles, fee_base_units: u128) -> Result<SubmitResult> {
        self.send_tx(
            keypair,
            TxKind::Unjail,
            keypair.address(),
            0,
            fee_base_units,
        )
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
                .map_err(|error| SdkError::new(error.to_string()))?;
            match self.submit_and_wait(&tx) {
                Ok(result) => return Ok(result),
                Err(error) if attempt < 4 && error.is_nonce_rejection() => {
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
                .map_err(|error| SdkError::new(error.to_string()))?;
            match self.submit_and_wait(&tx) {
                Ok(result) => return Ok(result),
                Err(error) if attempt < 4 && error.is_nonce_rejection() => {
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
                .map_err(|error| SdkError::new(format!("args view bukan JSON valid: {error}")))?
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

    /// Approve spender (mis. pool AMM) menarik token ZRC-20 sebesar persis
    /// `amount_base_units` (menimpa allowance lama). Bila operasi sesudah
    /// approve gagal, allowance ini tetap ada: pakai
    /// `with_exact_allowance`/varian `*_with_allowance` agar sisa
    /// allowance otomatis di-reset ke 0, atau panggil `reset_allowance`.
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

    /// Allowance ZRC-20 saat ini: berapa token yang boleh ditarik
    /// `spender` dari `owner` (view `allowance`).
    pub fn token_allowance(&self, token: &str, owner: &str, spender: &str) -> Result<u128> {
        let args = serde_json::json!({ "owner": owner, "spender": spender }).to_string();
        let value = self.view_contract(token, "allowance", args.as_bytes())?;
        value
            .get("return_json")
            .and_then(|json| json.get("allowance"))
            .and_then(|allowance| allowance.as_str())
            .and_then(|allowance| allowance.parse::<u128>().ok())
            .ok_or_else(|| SdkError::new("respons allowance token tidak valid"))
    }

    /// Reset allowance spender ke 0 (approve 0) agar tidak ada sisa
    /// allowance yang dapat ditarik spender sesudah operasi selesai/gagal.
    pub fn reset_allowance(
        &self,
        keypair: &KeypairZeles,
        token: &str,
        spender: &str,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        self.approve_token(keypair, token, spender, 0, gas_limit, max_fee_base_units)
    }

    /// Menjalankan operasi dengan allowance persis sebesar kebutuhan dan
    /// jaminan tidak ada sisa allowance berbahaya sesudahnya:
    ///
    /// 1. Approve tiap `(token, spender, amount)` persis `amount`
    ///    (menimpa allowance lama berapa pun besarnya).
    /// 2. Jalankan `execute` (mis. swap/add-liquidity).
    /// 3. Apa pun hasilnya (sukses, gagal on-chain, error), allowance
    ///    tiap token dicek; sisa > 0 di-reset ke 0. Ini menutup kasus
    ///    swap gagal setelah approve berhasil, yang sebelumnya
    ///    meninggalkan allowance penuh untuk spender.
    ///
    /// Bila reset gagal padahal operasi sukses, error menyebut tx_id
    /// operasi dan sisa allowance agar dapat di-reset manual.
    pub fn with_exact_allowance(
        &self,
        keypair: &KeypairZeles,
        approvals: &[(&str, &str, u128)],
        gas_limit: u64,
        max_fee_base_units: u128,
        execute: impl FnOnce(&Self) -> Result<SubmitResult>,
    ) -> Result<SubmitResult> {
        let mut approved: Vec<(&str, &str)> = Vec::new();
        let mut outcome: Result<SubmitResult> = (|| {
            for (token, spender, amount) in approvals {
                let result = self.approve_token(
                    keypair,
                    token,
                    spender,
                    *amount,
                    gas_limit,
                    max_fee_base_units,
                )?;
                ensure_contract_success(&result, "approve")?;
                approved.push((token, spender));
            }
            let result = execute(self)?;
            ensure_contract_success(&result, "operasi")?;
            Ok(result)
        })();
        // Cleanup selalu dicoba untuk approve yang sudah berhasil.
        let mut cleanup_errors: Vec<String> = Vec::new();
        for (token, spender) in &approved {
            match self.token_allowance(token, keypair.address(), spender) {
                Ok(0) => {}
                Ok(residual) => {
                    match self.reset_allowance(
                        keypair,
                        token,
                        spender,
                        gas_limit,
                        max_fee_base_units,
                    ) {
                        Ok(result) => {
                            if let Err(error) = ensure_contract_success(&result, "reset allowance")
                            {
                                cleanup_errors.push(format!(
                                    "sisa allowance {residual} untuk spender {spender}                                      gagal di-reset: {error}"
                                ));
                            }
                        }
                        Err(error) => cleanup_errors.push(format!(
                            "sisa allowance {residual} untuk spender {spender}                              gagal di-reset: {error}"
                        )),
                    }
                }
                Err(error) => cleanup_errors.push(format!(
                    "gagal memeriksa sisa allowance spender {spender}: {error}"
                )),
            }
        }
        if !cleanup_errors.is_empty() {
            let cleanup = cleanup_errors.join("; ");
            outcome = match outcome {
                Ok(result) => Err(SdkError::new(format!(
                    "operasi final (tx_id {}) tetapi cleanup allowance gagal: {cleanup}.                      Reset allowance manual ke 0 sebelum memakai spender ini lagi",
                    result.tx_id
                ))),
                Err(error) => Err(SdkError::new(format!(
                    "{error}; cleanup allowance juga gagal: {cleanup}"
                ))),
            };
        }
        outcome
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

    /// Swap token→ZEL dengan approve persis + reset sisa allowance.
    /// Jalur aman yang disarankan dibanding approve+swap manual.
    #[allow(clippy::too_many_arguments)]
    pub fn swap_token_for_zel_with_allowance(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        token: &str,
        token_in_base_units: u128,
        min_out_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        self.with_exact_allowance(
            keypair,
            &[(token, amm, token_in_base_units)],
            gas_limit,
            max_fee_base_units,
            |client| {
                client.swap_token_for_zel(
                    keypair,
                    amm,
                    token_in_base_units,
                    min_out_base_units,
                    deadline_height,
                    gas_limit,
                    max_fee_base_units,
                )
            },
        )
    }

    /// Swap pool generik dengan approve persis + reset sisa allowance.
    /// `token_in` adalah alamat token sisi masuk, atau `None` bila sisi
    /// masuk native ZEL (dilampirkan lewat `attached_base_units`).
    #[allow(clippy::too_many_arguments)]
    pub fn swap_pool_with_allowance(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        token_in: Option<&str>,
        a_in: bool,
        amount_base_units: u128,
        attached_base_units: u128,
        min_out_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        let approvals: Vec<(&str, &str, u128)> = match token_in {
            Some(token) => vec![(token, amm, amount_base_units)],
            None => Vec::new(),
        };
        self.with_exact_allowance(
            keypair,
            &approvals,
            gas_limit,
            max_fee_base_units,
            |client| {
                client.swap_pool(
                    keypair,
                    amm,
                    a_in,
                    amount_base_units,
                    attached_base_units,
                    min_out_base_units,
                    deadline_height,
                    gas_limit,
                    max_fee_base_units,
                )
            },
        )
    }

    /// Tambah likuiditas ZEL+token dengan approve persis + reset sisa.
    #[allow(clippy::too_many_arguments)]
    pub fn add_liquidity_with_allowance(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        token: &str,
        zel_in_base_units: u128,
        token_in_base_units: u128,
        min_lp_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        self.with_exact_allowance(
            keypair,
            &[(token, amm, token_in_base_units)],
            gas_limit,
            max_fee_base_units,
            |client| {
                client.add_liquidity(
                    keypair,
                    amm,
                    zel_in_base_units,
                    token_in_base_units,
                    min_lp_base_units,
                    deadline_height,
                    gas_limit,
                    max_fee_base_units,
                )
            },
        )
    }

    /// Tambah likuiditas token-token dengan approve persis kedua token
    /// + reset sisa allowance keduanya.
    #[allow(clippy::too_many_arguments)]
    pub fn add_liquidity_tokens_with_allowance(
        &self,
        keypair: &KeypairZeles,
        amm: &str,
        token_a: &str,
        token_b: &str,
        amount_a_base_units: u128,
        amount_b_base_units: u128,
        min_lp_base_units: u128,
        deadline_height: u64,
        gas_limit: u64,
        max_fee_base_units: u128,
    ) -> Result<SubmitResult> {
        self.with_exact_allowance(
            keypair,
            &[
                (token_a, amm, amount_a_base_units),
                (token_b, amm, amount_b_base_units),
            ],
            gas_limit,
            max_fee_base_units,
            |client| {
                client.add_liquidity_tokens(
                    keypair,
                    amm,
                    amount_a_base_units,
                    amount_b_base_units,
                    min_lp_base_units,
                    deadline_height,
                    gas_limit,
                    max_fee_base_units,
                )
            },
        )
    }

    /// `POST /evidence` bukti double-sign.
    pub fn submit_evidence(&self, evidence: &DoubleSignEvidence) -> Result<serde_json::Value> {
        let body =
            serde_json::to_string(evidence).map_err(|error| SdkError::new(error.to_string()))?;
        self.request("POST", "/evidence", Some(&body))
    }
}

/// Transaksi contract yang final tetapi outcome-nya gagal adalah error
/// untuk jalur approve/swap (allowance mungkin belum terpakai).
fn ensure_contract_success(result: &SubmitResult, label: &str) -> Result<()> {
    if let Some(outcome) = &result.outcome {
        if !outcome.success() {
            return Err(SdkError::new(format!(
                "{label} gagal on-chain (tx_id {}): {}",
                result.tx_id,
                outcome.error.as_deref().unwrap_or("revert")
            )));
        }
    }
    Ok(())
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
        SdkError::new(format!(
            "gagal membuat file kunci {}: {error}",
            path.display()
        ))
    })?;
    writeln!(file, "{}", hex_encode(keypair.seed()))
        .map_err(|error| SdkError::new(format!("gagal menulis file kunci: {error}")))?;
    Ok(())
}

/// Memuat keypair dari file seed hex yang dibuat `save_key_file`.
pub fn load_key_file(path: impl AsRef<Path>) -> Result<KeypairZeles> {
    let path = path.as_ref();
    let text = std::fs::read_to_string(path).map_err(|error| {
        SdkError::new(format!(
            "gagal membaca file kunci {}: {error}",
            path.display()
        ))
    })?;
    let seed_bytes = hex_decode(text.trim())
        .ok_or_else(|| SdkError::new("file kunci bukan seed hex yang valid"))?;
    let seed: [u8; 32] = seed_bytes
        .try_into()
        .map_err(|_| SdkError::new("seed file kunci harus tepat 32 byte"))?;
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

    // --- Mock RPC HTTP untuk tes timeout ambigu & allowance ---

    type MockHandler = Box<dyn FnMut(&str, &str, &str) -> Option<(u16, String)> + Send>;

    struct MockRpc {
        url: String,
        requests: std::sync::Arc<std::sync::Mutex<Vec<(String, String, String)>>>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockRpc {
        fn start(mut handler: MockHandler) -> Self {
            use std::io::{BufRead, BufReader};
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let requests: std::sync::Arc<std::sync::Mutex<Vec<(String, String, String)>>> =
                Default::default();
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let requests_thread = requests.clone();
            let stop_thread = stop.clone();
            let handle = std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop_thread.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = stream else { break };
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut request_line = String::new();
                    if reader.read_line(&mut request_line).is_err() {
                        continue;
                    }
                    let mut parts = request_line.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let path = parts.next().unwrap_or("").to_string();
                    let mut content_length = 0usize;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_err() || line == "\r\n" {
                            break;
                        }
                        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                            content_length = value.trim().parse().unwrap_or(0);
                        }
                    }
                    let mut body = vec![0u8; content_length];
                    if content_length > 0 {
                        use std::io::Read as _;
                        let _ = reader.read_exact(&mut body);
                    }
                    let body = String::from_utf8_lossy(&body).to_string();
                    requests_thread.lock().unwrap().push((
                        method.clone(),
                        path.clone(),
                        body.clone(),
                    ));
                    if let Some((status, response_body)) = handler(&method, &path, &body) {
                        let response = format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                            response_body.len()
                        );
                        let _ = stream.write_all(response.as_bytes());
                    }
                    // None = tutup koneksi tanpa respons (timeout ambigu).
                }
            });
            Self {
                url: format!("http://{addr}"),
                requests,
                stop,
                handle: Some(handle),
            }
        }

        fn posts(&self) -> Vec<String> {
            self.requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(method, path, _)| method == "POST" && path == "/tx")
                .map(|(_, _, body)| body.clone())
                .collect()
        }

        fn balance_calls(&self) -> usize {
            self.requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, path, _)| path.starts_with("/balance/"))
                .count()
        }
    }

    impl Drop for MockRpc {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = TcpStream::connect(self.url.strip_prefix("http://").unwrap());
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn health_body() -> String {
        serde_json::json!({
            "status": "ok",
            "chain_id": DRAFT_TESTNET_CHAIN_ID,
            "latest_height": 10,
            "latest_block_hash": "beef",
        })
        .to_string()
    }

    fn balance_body(address: &str, nonce: u64) -> String {
        serde_json::json!({
            "address": address,
            "balance_base_units": "1000000000000",
            "balance_zel": "1000",
            "nonce": nonce,
        })
        .to_string()
    }

    fn fast_client(url: &str) -> Client {
        Client::new(url)
            .unwrap()
            .with_submit_timeouts(Duration::from_millis(600), Duration::from_secs(5))
    }

    #[test]
    fn ambiguous_submit_checks_tx_status_before_any_resubmit() {
        // Seed uji publik. TEST ONLY.
        let sender = KeypairZeles::from_seed([0x07; 32]);
        let recipient = KeypairZeles::from_seed([0x09; 32]);
        let sender_addr = sender.address().to_string();
        let mock = MockRpc::start(Box::new(move |method, path, _body| {
            match (method, path) {
                ("GET", "/health") => Some((200, health_body())),
                ("GET", p) if p.starts_with("/balance/") => {
                    Some((200, balance_body(&sender_addr, 4)))
                }
                // Respons submit hilang padahal tx diterima & final.
                ("POST", "/tx") => None,
                ("GET", p) if p.starts_with("/tx/") => Some((
                    200,
                    serde_json::json!({
                        "tx_id": p.trim_start_matches("/tx/"),
                        "status": "final",
                        "height": 11,
                        "block_hash": "beef",
                        "outcome": null,
                    })
                    .to_string(),
                )),
                _ => Some((404, "{\"error\":\"tidak ditemukan\"}".into())),
            }
        }));
        let result = fast_client(&mock.url)
            .transfer(&sender, recipient.address(), 1_000_000, 1_000)
            .unwrap();
        assert_eq!(result.height, Some(11));
        assert_eq!(mock.posts().len(), 1, "tidak ada kiriman kedua");
        assert_eq!(mock.balance_calls(), 1, "nonce tidak diambil ulang");
    }

    #[test]
    fn ambiguous_submit_resubmits_identical_tx_only() {
        let sender = KeypairZeles::from_seed([0x07; 32]);
        let recipient = KeypairZeles::from_seed([0x09; 32]);
        let sender_addr = sender.address().to_string();
        let mut posts = 0usize;
        let mut accepted = false;
        let mock = MockRpc::start(Box::new(move |method, path, body| {
            match (method, path) {
                ("GET", "/health") => Some((200, health_body())),
                ("GET", p) if p.starts_with("/balance/") => {
                    Some((200, balance_body(&sender_addr, 4)))
                }
                ("POST", "/tx") => {
                    posts += 1;
                    if posts == 1 {
                        None // timeout: status tidak pasti
                    } else {
                        accepted = true;
                        let tx: TransferTx = serde_json::from_str(body).unwrap();
                        Some((
                            202,
                            serde_json::json!({
                                "tx_id": tx.tx_id().unwrap(),
                                "status": "pending",
                            })
                            .to_string(),
                        ))
                    }
                }
                ("GET", p) if p.starts_with("/tx/") => {
                    if accepted {
                        Some((
                            200,
                            serde_json::json!({
                                "tx_id": p.trim_start_matches("/tx/"),
                                "status": "final",
                                "height": 12,
                                "block_hash": "beef",
                                "outcome": null,
                            })
                            .to_string(),
                        ))
                    } else {
                        Some((404, "{\"error\":\"transaksi tidak ditemukan\"}".into()))
                    }
                }
                _ => Some((404, "{\"error\":\"tidak ditemukan\"}".into())),
            }
        }));
        let result = fast_client(&mock.url)
            .transfer(&sender, recipient.address(), 1_000_000, 1_000)
            .unwrap();
        assert_eq!(result.height, Some(12));
        let posts = mock.posts();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0], posts[1], "kiriman kedua identik persis");
        assert_eq!(mock.balance_calls(), 1, "tidak membangun ulang nonce baru");
    }

    #[test]
    fn with_exact_allowance_resets_residual_on_failure() {
        let sender = KeypairZeles::from_seed([0x07; 32]);
        let sender_addr = sender.address().to_string();
        let token = KeypairZeles::from_seed([0x41; 32]).address().to_string();
        let pool = KeypairZeles::from_seed([0x42; 32]).address().to_string();
        let mut nonce = 0u64;
        let mock = MockRpc::start(Box::new(move |method, path, _body| match (method, path) {
            ("GET", "/health") => Some((200, health_body())),
            ("GET", p) if p.starts_with("/balance/") => {
                let body = balance_body(&sender_addr, nonce);
                nonce += 1;
                Some((200, body))
            }
            ("POST", "/tx") => Some((
                200,
                serde_json::json!({
                    "tx_id": "final-tx",
                    "status": "final",
                    "height": 11,
                    "block_hash": "beef",
                    "outcome": {
                        "status": "success",
                        "gas_used": 1,
                        "fee_charged": "1001",
                    },
                })
                .to_string(),
            )),
            ("POST", p) if p.ends_with("/view") => Some((
                200,
                serde_json::json!({
                    "return_json": { "allowance": "500" },
                    "outcome": {
                        "status": "success",
                        "gas_used": 1,
                        "fee_charged": "0",
                    },
                })
                .to_string(),
            )),
            _ => Some((404, "{\"error\":\"tidak ditemukan\"}".into())),
        }));
        let client = fast_client(&mock.url);
        let error = client
            .with_exact_allowance(
                &sender,
                &[(&token, &pool, 500)],
                2_000_000,
                contract_max_fee(2_000_000),
                |_client| Err(SdkError::new("swap gagal: slippage")),
            )
            .unwrap_err();
        assert!(error.message().contains("swap gagal: slippage"));
        let posts = mock.posts();
        assert_eq!(posts.len(), 2, "approve persis + reset allowance");
        let approve_args = |body: &str| -> String {
            let tx: TransferTx = serde_json::from_str(body).unwrap();
            assert_eq!(tx.method.as_deref(), Some("approve"));
            String::from_utf8(hex_decode(tx.contract_args.as_deref().unwrap()).unwrap()).unwrap()
        };
        assert!(approve_args(&posts[0]).contains("\"amount\":\"500\""));
        assert!(
            approve_args(&posts[1]).contains("\"amount\":\"0\""),
            "sisa allowance harus di-reset ke 0"
        );
    }

    #[test]
    fn client_rejects_bad_url() {
        assert!(Client::new("https://example.com").is_err());
        assert!(Client::new("http://127.0.0.1:26657").is_ok());
    }
}
