//! Tipe dan konstanta protokol ZELES CHAIN.
//!
//! Konstanta di modul ini memisahkan keputusan yang sudah terkunci dari
//! parameter draft. Parameter draft ditandai dengan awalan `DRAFT_` dan
//! belum final sampai spesifikasi protokol dibekukan untuk public testnet.

use serde::{Deserialize, Serialize};
use sha3::{Digest, Sha3_256};
use std::collections::HashSet;
use std::fmt;

/// Nama chain. Terkunci.
pub const CHAIN_NAME: &str = "ZELES CHAIN";

/// Nama token native. Terkunci.
pub const TOKEN_NAME: &str = "ZELES";

/// Ticker token native. Terkunci.
pub const TOKEN_TICKER: &str = "ZEL";

/// Total supply ZEL. Terkunci: dibuat sekali di genesis, tanpa mint lagi.
pub const TOTAL_SUPPLY_ZEL: u64 = 1_000_000_000;

/// Awalan alamat akun ZELES. Terkunci.
pub const ADDRESS_PREFIX: &str = "zel";

/// Jumlah karakter hex setelah awalan alamat. Terkunci.
pub const ADDRESS_HEX_LEN: usize = 68;

/// Panjang total alamat ZELES dalam karakter.
pub const ADDRESS_LEN: usize = ADDRESS_PREFIX.len() + ADDRESS_HEX_LEN;

/// Panjang byte alamat terdekode: 32 byte digest + 2 byte checksum.
pub const ADDRESS_BYTES_LEN: usize = 34;

/// DRAFT: chain ID testnet publik pertama.
pub const DRAFT_TESTNET_CHAIN_ID: &str = "zeles-testnet-1";

/// DRAFT: jumlah desimal token.
pub const DRAFT_TOKEN_DECIMALS: u8 = 9;

/// DRAFT: target waktu block dalam detik.
pub const DRAFT_BLOCK_TIME_SECS: u64 = 2;

/// DRAFT: total supply dalam base unit mengikuti desimal draft.
pub const DRAFT_TOTAL_SUPPLY_BASE_UNITS: u128 =
    TOTAL_SUPPLY_ZEL as u128 * 10u128.pow(DRAFT_TOKEN_DECIMALS as u32);

/// DRAFT: masa unbonding delegasi dalam detik (14 hari).
pub const DRAFT_UNBONDING_SECS: u64 = 14 * 24 * 60 * 60;
/// DRAFT: bagian fee untuk reward validator/delegator dalam basis point.
pub const DRAFT_FEE_REWARD_BPS: u64 = 8_000;
/// DRAFT: slashing double-sign dalam basis point dari total stake validator.
pub const DRAFT_DOUBLE_SIGN_SLASH_BPS: u64 = 500;
/// DRAFT: jumlah block berturut-turut yang dilewatkan proposer sebelum jail.
pub const DRAFT_DOWNTIME_JAIL_THRESHOLD: u64 = 10;
/// DRAFT: masa jail minimum validator downtime dalam block sebelum dapat
/// mengirim transaksi unjail (300 block ≈ 10 menit pada target 2 detik/block).
/// Jail double-sign bersifat permanen dan tidak memakai masa ini.
pub const DRAFT_DOWNTIME_JAIL_MIN_BLOCKS: u64 = 300;
/// DRAFT: self-stake minimum (base unit) agar validator dapat unjail dan
/// masuk kembali ke active set: 1.000 ZEL.
pub const DRAFT_MIN_VALIDATOR_SELF_STAKE_BASE_UNITS: u128 = 1_000 * 1_000_000_000;
/// DRAFT: batas transaksi per block.
pub const DRAFT_MAX_TXS_PER_BLOCK: usize = 250;
/// DRAFT: batas ukuran kode WASM contract (512 KB).
pub const DRAFT_MAX_CONTRACT_CODE_BYTES: usize = 512 * 1024;
/// DRAFT: gas maksimum per transaksi contract.
pub const DRAFT_MAX_GAS_PER_TX: u64 = 10_000_000;
/// DRAFT: gas maksimum per block.
pub const DRAFT_MAX_GAS_PER_BLOCK: u64 = 50_000_000;
/// DRAFT: harga gas dalam base unit per unit gas.
pub const DRAFT_GAS_PRICE_BASE_UNITS: u128 = 1;
/// DRAFT: base fee transaksi contract dalam base unit.
pub const DRAFT_CONTRACT_BASE_FEE_BASE_UNITS: u128 = 1_000;
/// DRAFT: storage deposit per byte kode contract, dalam base unit.
/// Deposit terkunci di contract (terakuntansi, tidak dapat ditarik contract).
pub const DRAFT_STORAGE_DEPOSIT_PER_CODE_BYTE: u128 = 100;
/// DRAFT: batas memori linear contract dalam byte (16 MiB).
pub const DRAFT_MAX_CONTRACT_MEMORY_BYTES: usize = 16 * 1024 * 1024;
/// DRAFT: batas total storage key+value satu contract dalam byte (1 MiB).
pub const DRAFT_MAX_CONTRACT_STORAGE_BYTES: usize = 1024 * 1024;
/// DRAFT: batas panjang key storage contract.
pub const DRAFT_MAX_STORAGE_KEY_BYTES: usize = 256;
/// DRAFT: batas panjang value storage contract.
pub const DRAFT_MAX_STORAGE_VALUE_BYTES: usize = 16 * 1024;
/// DRAFT: batas panjang input/args dan return value contract.
pub const DRAFT_MAX_CONTRACT_IO_BYTES: usize = 64 * 1024;
/// Versi host API contract. Import WASM wajib dari modul `zeles`.
pub const CONTRACT_ENV_VERSION: i32 = 1;
/// Nama modul import host API contract.
pub const CONTRACT_ENV_MODULE: &str = "zeles";

/// Domain derivasi alamat dari public key.
pub const ADDRESS_DOMAIN: &[u8] = b"ZELES-ADDRESS-v1";
/// Domain checksum alamat.
pub const ADDRESS_CHECKSUM_DOMAIN: &[u8] = b"ZELES-ADDRESS-CHECKSUM-v1";
/// Domain payload transaksi yang ditandatangani.
pub const TX_SIGNING_DOMAIN: &[u8] = b"ZELES-TX-v1";
/// Domain ID transaksi.
pub const TX_ID_DOMAIN: &[u8] = b"ZELES-TX-ID-v1";
/// Domain hash block.
pub const BLOCK_HASH_DOMAIN: &[u8] = b"ZELES-BLOCK-v1";
/// Domain state root.
pub const STATE_ROOT_DOMAIN: &[u8] = b"ZELES-STATE-ROOT-v1";
/// Domain payload proposal consensus.
pub const PROPOSAL_DOMAIN: &[u8] = b"ZELES-PROPOSAL-v1";
/// Domain payload vote consensus.
pub const VOTE_DOMAIN: &[u8] = b"ZELES-VOTE-v1";
/// Domain derivasi alamat contract.
pub const CONTRACT_ADDRESS_DOMAIN: &[u8] = b"ZELES-CONTRACT-v1";
/// Domain hash kode contract.
pub const CONTRACT_CODE_HASH_DOMAIN: &[u8] = b"ZELES-CONTRACT-CODE-v1";

/// Hash SHA3-256 dari gabungan beberapa potongan byte.
pub fn sha3_256(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha3_256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

/// Encode byte sebagai hex kecil.
pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Decode hex kecil (huruf besar ditolak agar format kanonis).
pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(text.len() / 2);
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    };
    for pair in bytes.as_chunks::<2>().0 {
        out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    Some(out)
}

/// Checksum alamat: 2 byte pertama SHA3-256 domain checksum + digest.
pub fn address_checksum(digest: &[u8; 32]) -> [u8; 2] {
    let hash = sha3_256(&[ADDRESS_CHECKSUM_DOMAIN, digest]);
    [hash[0], hash[1]]
}

/// Membentuk alamat `zel...` dari digest 32 byte.
pub fn address_from_digest(digest: &[u8; 32]) -> String {
    let mut bytes = Vec::with_capacity(ADDRESS_BYTES_LEN);
    bytes.extend_from_slice(digest);
    bytes.extend_from_slice(&address_checksum(digest));
    format!("{ADDRESS_PREFIX}{}", hex_encode(&bytes))
}

/// Mem-parse alamat dan memverifikasi prefix, hex, dan checksum.
///
/// Mengembalikan 34 byte alamat terdekode bila valid.
pub fn parse_address(address: &str) -> Option<[u8; ADDRESS_BYTES_LEN]> {
    let hex = address.strip_prefix(ADDRESS_PREFIX)?;
    if hex.len() != ADDRESS_HEX_LEN {
        return None;
    }
    let decoded = hex_decode(hex)?;
    let bytes: [u8; ADDRESS_BYTES_LEN] = decoded.try_into().ok()?;
    let digest: [u8; 32] = bytes[..32].try_into().ok()?;
    if bytes[32..] != address_checksum(&digest) {
        return None;
    }
    Some(bytes)
}

/// Memeriksa alamat ZELES termasuk checksum-nya.
pub fn is_valid_address(address: &str) -> bool {
    parse_address(address).is_some()
}

/// Error parsing jumlah ZEL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmountError(pub String);

impl fmt::Display for AmountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for AmountError {}

/// Parse jumlah ZEL desimal (mis. "12.5") ke base unit.
///
/// Menolak negatif, format kosong, desimal melebihi `DRAFT_TOKEN_DECIMALS`,
/// dan overflow u128.
pub fn parse_zel_amount(text: &str) -> Result<u128, AmountError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AmountError("jumlah kosong".into()));
    }
    if text.starts_with('-') || text.starts_with('+') {
        return Err(AmountError("jumlah tidak boleh bertanda".into()));
    }
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (text, ""),
    };
    if whole.is_empty() && fraction.is_empty() {
        return Err(AmountError("jumlah tidak valid".into()));
    }
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AmountError(format!("jumlah tidak valid: {text}")));
    }
    if fraction.len() > DRAFT_TOKEN_DECIMALS as usize {
        return Err(AmountError(format!(
            "terlalu banyak desimal, maksimum {}",
            DRAFT_TOKEN_DECIMALS
        )));
    }
    let scale = 10u128.pow(DRAFT_TOKEN_DECIMALS as u32);
    let whole_value: u128 = if whole.is_empty() {
        0
    } else {
        whole
            .parse()
            .map_err(|_| AmountError("jumlah overflow".into()))?
    };
    let mut fraction_value: u128 = 0;
    if !fraction.is_empty() {
        let parsed: u128 = fraction
            .parse()
            .map_err(|_| AmountError("jumlah overflow".into()))?;
        fraction_value = parsed * 10u128.pow(DRAFT_TOKEN_DECIMALS as u32 - fraction.len() as u32);
    }
    whole_value
        .checked_mul(scale)
        .and_then(|value| value.checked_add(fraction_value))
        .ok_or_else(|| AmountError("jumlah overflow".into()))
}

/// Format base unit sebagai jumlah ZEL desimal tanpa nol berlebih.
pub fn format_zel_amount(base_units: u128) -> String {
    let scale = 10u128.pow(DRAFT_TOKEN_DECIMALS as u32);
    let whole = base_units / scale;
    let fraction = base_units % scale;
    if fraction == 0 {
        return whole.to_string();
    }
    let fraction_text = format!(
        "{:0width$}",
        fraction,
        width = DRAFT_TOKEN_DECIMALS as usize
    );
    format!("{whole}.{}", fraction_text.trim_end_matches('0'))
}

/// Serialisasi u128 sebagai string desimal di JSON agar aman untuk klien JS.
pub mod u128_string {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &u128, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u128, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse::<u128>().map_err(serde::de::Error::custom)
    }
}

/// Jenis transaksi native ZELES.
///
/// `Transfer` adalah format Fase 1. Jenis staking Fase 2 memakai amplop
/// transaksi yang sama agar nonce, fee, dan verifikasi ML-DSA tetap satu
/// jalur; field `to` berisi alamat validator untuk delegate/undelegate dan
/// alamat pengirim sendiri untuk claim reward. Fase 3 menambah deploy/call
/// contract: `to` berisi alamat pengirim sendiri untuk deploy (alamat
/// contract diturunkan deterministik) dan alamat contract untuk call;
/// `amount` adalah ZEL yang dilampirkan (attached value), `fee` adalah
/// batas fee maksimum (base fee + gas), sisa gas yang tidak terpakai
/// dikembalikan ke pengirim.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TxKind {
    #[default]
    Transfer,
    Delegate,
    Undelegate,
    ClaimReward,
    /// Validator jailed (downtime) meminta masuk kembali ke active set.
    /// `from == to == alamat validator`, `amount == 0`; hanya dapat
    /// dikirim validator itu sendiri setelah masa jail minimum.
    Unjail,
    DeployContract,
    CallContract,
}

impl TxKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TxKind::Transfer => "transfer",
            TxKind::Delegate => "delegate",
            TxKind::Undelegate => "undelegate",
            TxKind::ClaimReward => "claim_reward",
            TxKind::Unjail => "unjail",
            TxKind::DeployContract => "deploy_contract",
            TxKind::CallContract => "call_contract",
        }
    }
}

/// Transaksi native ZEL.
///
/// `amount` dan `fee` dalam base unit. `public_key` dan `signature` adalah
/// hex kecil dari byte ML-DSA-44 (public key 1.312 byte, signature 2.420 byte).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferTx {
    pub chain_id: String,
    #[serde(default)]
    pub kind: TxKind,
    pub from: String,
    pub to: String,
    #[serde(with = "u128_string")]
    pub amount: u128,
    #[serde(with = "u128_string")]
    pub fee: u128,
    pub nonce: u64,
    pub public_key: String,
    pub signature: String,
    /// Kode WASM (hex) untuk deploy contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_code: Option<String>,
    /// Argumen init/call (hex dari byte, konvensi JSON) untuk contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_args: Option<String>,
    /// Nama method untuk call contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Batas gas untuk deploy/call contract.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub gas_limit: u64,
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

impl TransferTx {
    /// Transaksi belum ditandatangani (public key dan signature kosong).
    pub fn unsigned(
        chain_id: impl Into<String>,
        from: impl Into<String>,
        to: impl Into<String>,
        amount: u128,
        fee: u128,
        nonce: u64,
    ) -> Self {
        Self::unsigned_kind(TxKind::Transfer, chain_id, from, to, amount, fee, nonce)
    }

    /// Transaksi jenis tertentu yang belum ditandatangani.
    pub fn unsigned_kind(
        kind: TxKind,
        chain_id: impl Into<String>,
        from: impl Into<String>,
        to: impl Into<String>,
        amount: u128,
        fee: u128,
        nonce: u64,
    ) -> Self {
        Self {
            chain_id: chain_id.into(),
            kind,
            from: from.into(),
            to: to.into(),
            amount,
            fee,
            nonce,
            public_key: String::new(),
            signature: String::new(),
            contract_code: None,
            contract_args: None,
            method: None,
            gas_limit: 0,
        }
    }

    /// Transaksi deploy contract belum ditandatangani. `amount` adalah
    /// attached deposit awal contract, `fee` batas fee maksimum.
    #[allow(clippy::too_many_arguments)]
    pub fn unsigned_deploy(
        chain_id: impl Into<String>,
        from: impl Into<String>,
        code: &[u8],
        init_args: &[u8],
        attached: u128,
        max_fee: u128,
        gas_limit: u64,
        nonce: u64,
    ) -> Self {
        let from = from.into();
        let mut tx = Self::unsigned_kind(
            TxKind::DeployContract,
            chain_id,
            from.clone(),
            from,
            attached,
            max_fee,
            nonce,
        );
        tx.contract_code = Some(hex_encode(code));
        tx.contract_args = Some(hex_encode(init_args));
        tx.gas_limit = gas_limit;
        tx
    }

    /// Transaksi call contract belum ditandatangani.
    #[allow(clippy::too_many_arguments)]
    pub fn unsigned_call(
        chain_id: impl Into<String>,
        from: impl Into<String>,
        contract: impl Into<String>,
        method: impl Into<String>,
        args: &[u8],
        attached: u128,
        max_fee: u128,
        gas_limit: u64,
        nonce: u64,
    ) -> Self {
        let mut tx = Self::unsigned_kind(
            TxKind::CallContract,
            chain_id,
            from,
            contract,
            attached,
            max_fee,
            nonce,
        );
        tx.method = Some(method.into());
        tx.contract_args = Some(hex_encode(args));
        tx.gas_limit = gas_limit;
        tx
    }

    pub fn is_contract_tx(&self) -> bool {
        matches!(self.kind, TxKind::DeployContract | TxKind::CallContract)
    }

    /// Payload kanonis yang ditandatangani.
    ///
    /// Format: domain, panjang chain_id (u32 LE) + chain_id, byte alamat
    /// from (34), byte alamat to (34), amount (u128 LE), fee (u128 LE),
    /// nonce (u64 LE), public key mentah. Chain ID di dalam payload mencegah
    /// replay antar-chain.
    pub fn signing_payload(&self) -> Result<Vec<u8>, String> {
        let from = parse_address(&self.from)
            .ok_or_else(|| format!("alamat from tidak valid: {}", self.from))?;
        let to =
            parse_address(&self.to).ok_or_else(|| format!("alamat to tidak valid: {}", self.to))?;
        let public_key = hex_decode(&self.public_key)
            .ok_or_else(|| "public_key bukan hex kecil yang valid".to_string())?;
        let mut payload = Vec::with_capacity(128 + public_key.len());
        payload.extend_from_slice(TX_SIGNING_DOMAIN);
        // Transfer Fase 1 tidak menyertakan kind agar payload lama tetap
        // valid. Jenis staking menyertakan kind agar tidak dapat diubah
        // menjadi transfer (atau sebaliknya) setelah ditandatangani.
        if self.kind != TxKind::Transfer {
            payload.extend_from_slice(self.kind.as_str().as_bytes());
            payload.push(0);
        }
        payload.extend_from_slice(&(self.chain_id.len() as u32).to_le_bytes());
        payload.extend_from_slice(self.chain_id.as_bytes());
        payload.extend_from_slice(&from);
        payload.extend_from_slice(&to);
        payload.extend_from_slice(&self.amount.to_le_bytes());
        payload.extend_from_slice(&self.fee.to_le_bytes());
        payload.extend_from_slice(&self.nonce.to_le_bytes());
        if self.is_contract_tx() {
            // Field contract ikut ditandatangani lewat hash-nya agar kode,
            // args, method, dan gas limit tidak dapat diubah setelah sign.
            payload.extend_from_slice(&self.gas_limit.to_le_bytes());
            let method = self.method.as_deref().unwrap_or("");
            payload.extend_from_slice(&(method.len() as u32).to_le_bytes());
            payload.extend_from_slice(method.as_bytes());
            let code = match &self.contract_code {
                Some(hex) => hex_decode(hex)
                    .ok_or_else(|| "contract_code bukan hex kecil yang valid".to_string())?,
                None => Vec::new(),
            };
            payload.extend_from_slice(&sha3_256(&[CONTRACT_CODE_HASH_DOMAIN, &code]));
            let args = match &self.contract_args {
                Some(hex) => hex_decode(hex)
                    .ok_or_else(|| "contract_args bukan hex kecil yang valid".to_string())?,
                None => Vec::new(),
            };
            payload.extend_from_slice(&sha3_256(&[b"ZELES-CONTRACT-ARGS-v1", &args]));
        }
        payload.extend_from_slice(&public_key);
        Ok(payload)
    }

    /// ID transaksi: hex SHA3-256 domain ID + payload + signature.
    pub fn tx_id(&self) -> Result<String, String> {
        let payload = self.signing_payload()?;
        let signature = hex_decode(&self.signature)
            .ok_or_else(|| "signature bukan hex kecil yang valid".to_string())?;
        Ok(hex_encode(&sha3_256(&[TX_ID_DOMAIN, &payload, &signature])))
    }
}

/// Satu alokasi genesis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenesisAllocation {
    pub address: String,
    #[serde(with = "u128_string")]
    pub amount: u128,
}

/// Validator genesis (set kurasi awal Fase 2).
///
/// `stake` adalah bagian dari alokasi genesis validator yang langsung
/// dibonding; saldo likuid awal validator adalah alokasi dikurangi stake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenesisValidator {
    pub address: String,
    pub public_key: String,
    #[serde(with = "u128_string")]
    pub stake: u128,
}

/// Parameter chain yang dapat diatur di genesis devnet.
///
/// Semua nilai default adalah DRAFT dan belum final untuk public testnet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainParams {
    #[serde(default = "default_unbonding_secs")]
    pub unbonding_secs: u64,
    #[serde(default = "default_fee_reward_bps")]
    pub fee_reward_bps: u64,
    #[serde(default = "default_double_sign_slash_bps")]
    pub double_sign_slash_bps: u64,
    #[serde(default = "default_downtime_jail_threshold")]
    pub downtime_jail_threshold: u64,
    /// Masa jail minimum downtime (block) sebelum unjail. Default serde
    /// agar genesis/snapshot lama tanpa field ini tetap terbaca.
    #[serde(default = "default_downtime_jail_min_blocks")]
    pub downtime_jail_min_blocks: u64,
    /// Self-stake minimum (base unit) untuk unjail/masuk active set.
    #[serde(
        with = "u128_string",
        default = "default_min_validator_self_stake_base_units"
    )]
    pub min_validator_self_stake_base_units: u128,
}

fn default_unbonding_secs() -> u64 {
    DRAFT_UNBONDING_SECS
}
fn default_fee_reward_bps() -> u64 {
    DRAFT_FEE_REWARD_BPS
}
fn default_double_sign_slash_bps() -> u64 {
    DRAFT_DOUBLE_SIGN_SLASH_BPS
}
fn default_downtime_jail_threshold() -> u64 {
    DRAFT_DOWNTIME_JAIL_THRESHOLD
}
fn default_downtime_jail_min_blocks() -> u64 {
    DRAFT_DOWNTIME_JAIL_MIN_BLOCKS
}
fn default_min_validator_self_stake_base_units() -> u128 {
    DRAFT_MIN_VALIDATOR_SELF_STAKE_BASE_UNITS
}

impl Default for ChainParams {
    fn default() -> Self {
        Self {
            unbonding_secs: DRAFT_UNBONDING_SECS,
            fee_reward_bps: DRAFT_FEE_REWARD_BPS,
            double_sign_slash_bps: DRAFT_DOUBLE_SIGN_SLASH_BPS,
            downtime_jail_threshold: DRAFT_DOWNTIME_JAIL_THRESHOLD,
            downtime_jail_min_blocks: DRAFT_DOWNTIME_JAIL_MIN_BLOCKS,
            min_validator_self_stake_base_units: DRAFT_MIN_VALIDATOR_SELF_STAKE_BASE_UNITS,
        }
    }
}

impl ChainParams {
    pub fn validate(&self) -> Result<(), String> {
        if self.fee_reward_bps > 10_000 {
            return Err("fee_reward_bps tidak boleh melebihi 10000".into());
        }
        if self.double_sign_slash_bps > 10_000 {
            return Err("double_sign_slash_bps tidak boleh melebihi 10000".into());
        }
        if self.downtime_jail_threshold == 0 {
            return Err("downtime_jail_threshold harus lebih dari 0".into());
        }
        if self.downtime_jail_min_blocks == 0 {
            return Err("downtime_jail_min_blocks harus lebih dari 0".into());
        }
        if self.min_validator_self_stake_base_units == 0 {
            return Err("min_validator_self_stake_base_units harus lebih dari 0".into());
        }
        Ok(())
    }
}

/// Alasan validator di-jail.
///
/// `Downtime` dapat di-unjail setelah masa jail minimum; `DoubleSign`
/// permanen (tidak ada jalur unjail di protokol).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JailReason {
    Downtime,
    DoubleSign,
}

impl JailReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            JailReason::Downtime => "downtime",
            JailReason::DoubleSign => "double_sign",
        }
    }
}

/// State validator yang tersimpan di chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validator {
    pub address: String,
    pub public_key: String,
    #[serde(with = "u128_string")]
    pub self_stake: u128,
    /// Reward self-stake yang belum di-claim.
    #[serde(with = "u128_string", default)]
    pub pending_reward: u128,
    #[serde(default)]
    pub jailed: bool,
    /// Alasan jail. `None` pada validator jailed berarti jail lama
    /// (snapshot sebelum field ini ada, ketika jail hanya downtime yang
    /// tercatat tanpa alasan): diperlakukan sebagai downtime yang masa
    /// jailnya sudah lewat agar validator lama dapat pulih lewat unjail.
    /// Jail double-sign baru selalu mencatat `DoubleSign` (permanen).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jail_reason: Option<JailReason>,
    /// Height block paling awal transaksi unjail dapat masuk block
    /// (jail downtime). `None` untuk jail permanen/jail lama.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jailed_until_height: Option<u64>,
    #[serde(default)]
    pub missed_blocks: u64,
    #[serde(with = "u128_string", default)]
    pub slashed_total: u128,
}

impl Validator {
    /// Jail permanen (double-sign): tidak dapat di-unjail.
    pub fn jail_permanent(&self) -> bool {
        self.jailed && self.jail_reason == Some(JailReason::DoubleSign)
    }

    /// Apakah unjail dapat masuk block pada `height` dengan syarat
    /// self-stake minimum `min_self_stake` (base unit).
    pub fn unjail_eligible_at(&self, height: u64, min_self_stake: u128) -> bool {
        self.jailed
            && !self.jail_permanent()
            && height >= self.jailed_until_height.unwrap_or(0)
            && self.self_stake >= min_self_stake
    }
}

/// Delegasi dari satu delegator ke satu validator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delegation {
    pub delegator: String,
    pub validator: String,
    #[serde(with = "u128_string")]
    pub amount: u128,
    #[serde(with = "u128_string", default)]
    pub pending_reward: u128,
}

/// Dana undelegate yang menunggu masa unbonding selesai.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnbondingEntry {
    pub delegator: String,
    pub validator: String,
    #[serde(with = "u128_string")]
    pub amount: u128,
    pub release_unix: u64,
}

/// Tahap vote BFT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoteKind {
    Prevote,
    Precommit,
}

impl VoteKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            VoteKind::Prevote => "prevote",
            VoteKind::Precommit => "precommit",
        }
    }
}

/// Vote validator atas satu block hash pada height/round tertentu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vote {
    pub chain_id: String,
    pub height: u64,
    pub round: u64,
    pub kind: VoteKind,
    pub block_hash: String,
    pub validator: String,
    pub public_key: String,
    pub signature: String,
}

impl Vote {
    pub fn unsigned(
        chain_id: impl Into<String>,
        height: u64,
        round: u64,
        kind: VoteKind,
        block_hash: impl Into<String>,
        validator: impl Into<String>,
    ) -> Self {
        Self {
            chain_id: chain_id.into(),
            height,
            round,
            kind,
            block_hash: block_hash.into(),
            validator: validator.into(),
            public_key: String::new(),
            signature: String::new(),
        }
    }

    pub fn signing_payload(&self) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(VOTE_DOMAIN);
        payload.extend_from_slice(&(self.chain_id.len() as u32).to_le_bytes());
        payload.extend_from_slice(self.chain_id.as_bytes());
        payload.extend_from_slice(&self.height.to_le_bytes());
        payload.extend_from_slice(&self.round.to_le_bytes());
        payload.extend_from_slice(self.kind.as_str().as_bytes());
        payload.push(0);
        payload.extend_from_slice(self.block_hash.as_bytes());
        payload.push(0);
        if let Some(address) = parse_address(&self.validator) {
            payload.extend_from_slice(&address);
        } else {
            payload.extend_from_slice(self.validator.as_bytes());
        }
        payload
    }
}

/// Proposal block dari proposer untuk satu height/round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub chain_id: String,
    pub height: u64,
    pub round: u64,
    pub proposer: String,
    pub block: Block,
    pub public_key: String,
    pub signature: String,
}

impl Proposal {
    pub fn signing_payload(&self) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(PROPOSAL_DOMAIN);
        payload.extend_from_slice(&(self.chain_id.len() as u32).to_le_bytes());
        payload.extend_from_slice(self.chain_id.as_bytes());
        payload.extend_from_slice(&self.height.to_le_bytes());
        payload.extend_from_slice(&self.round.to_le_bytes());
        if let Some(address) = parse_address(&self.proposer) {
            payload.extend_from_slice(&address);
        } else {
            payload.extend_from_slice(self.proposer.as_bytes());
        }
        payload.extend_from_slice(self.block.hash.as_bytes());
        payload
    }
}

/// Bukti double-sign: dua vote bertentangan dari validator yang sama pada
/// height, round, dan tahap yang sama.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoubleSignEvidence {
    pub vote_a: Vote,
    pub vote_b: Vote,
}

impl DoubleSignEvidence {
    /// ID bukti deterministik untuk mencegah slashing ganda atas bukti sama.
    pub fn evidence_id(&self) -> String {
        fn vote_bytes(vote: &Vote) -> Vec<u8> {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(vote.chain_id.as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(&vote.height.to_le_bytes());
            bytes.extend_from_slice(&vote.round.to_le_bytes());
            bytes.extend_from_slice(vote.kind.as_str().as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(vote.block_hash.as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(vote.validator.as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(vote.signature.as_bytes());
            bytes
        }
        let a = vote_bytes(&self.vote_a);
        let b = vote_bytes(&self.vote_b);
        let (first, second) = if a <= b { (a, b) } else { (b, a) };
        hex_encode(&sha3_256(&[b"ZELES-EVIDENCE-v1", &first, &second]))
    }
}

/// Hash kode contract (hex SHA3-256 domain-separated).
pub fn contract_code_hash(code: &[u8]) -> String {
    hex_encode(&sha3_256(&[CONTRACT_CODE_HASH_DOMAIN, code]))
}

/// Alamat contract deterministik dari chain, deployer, nonce deploy, dan
/// hash kode. Contract immutable: alamat ini tidak pernah menunjuk kode lain.
pub fn contract_address(
    chain_id: &str,
    deployer: &str,
    nonce: u64,
    code_hash_hex: &str,
) -> Option<String> {
    let deployer_bytes = parse_address(deployer)?;
    let code_hash = hex_decode(code_hash_hex)?;
    let digest = sha3_256(&[
        CONTRACT_ADDRESS_DOMAIN,
        &(chain_id.len() as u32).to_le_bytes(),
        chain_id.as_bytes(),
        &deployer_bytes,
        &nonce.to_le_bytes(),
        &code_hash,
    ]);
    Some(address_from_digest(&digest))
}

/// State contract yang tersimpan di chain. Kode immutable sejak deploy;
/// tidak ada jalur upgrade diam-diam di protokol Fase 3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractInfo {
    pub address: String,
    /// Kode WASM sebagai hex kecil.
    pub code: String,
    pub code_hash: String,
    pub deployer: String,
    pub created_height: u64,
    /// Storage key-value terisolasi per contract; key dan value hex.
    #[serde(default)]
    pub storage: std::collections::BTreeMap<String, String>,
    /// Storage deposit terkunci (base unit), terakuntansi dalam supply.
    #[serde(with = "u128_string", default)]
    pub storage_deposit: u128,
}

impl ContractInfo {
    pub fn code_bytes(&self) -> Option<Vec<u8>> {
        hex_decode(&self.code)
    }
    /// Total byte storage (key+value) untuk batas draft.
    pub fn storage_bytes(&self) -> usize {
        self.storage
            .iter()
            .map(|(k, v)| k.len() / 2 + v.len() / 2)
            .sum()
    }
}

/// Hasil eksekusi transaksi contract yang masuk block.
///
/// Transaksi contract yang gagal (trap/out-of-gas/revert) tetap final di
/// block: nonce dan fee gas terpakai tetap terpotong, tetapi perubahan
/// state contract dan attached value di-rollback atomik.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxOutcome {
    /// "success" atau "failed".
    pub status: String,
    pub gas_used: u64,
    #[serde(with = "u128_string")]
    pub fee_charged: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_address: Option<String>,
    /// Return value contract sebagai hex (konvensi JSON untuk contoh Rust).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_value: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logs: Vec<String>,
    /// Event contract (string JSON) sesuai urutan emisi.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl TxOutcome {
    pub fn success(&self) -> bool {
        self.status == "success"
    }
}

/// Konfigurasi genesis. Total alokasi wajib tepat total supply base unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenesisConfig {
    pub chain_id: String,
    pub allocations: Vec<GenesisAllocation>,
    #[serde(default)]
    pub validators: Vec<GenesisValidator>,
    #[serde(default)]
    pub params: ChainParams,
}

impl GenesisConfig {
    /// Genesis dev lokal: seluruh supply ke satu alamat uji.
    pub fn dev(chain_id: impl Into<String>, address: impl Into<String>) -> Self {
        Self {
            chain_id: chain_id.into(),
            allocations: vec![GenesisAllocation {
                address: address.into(),
                amount: DRAFT_TOTAL_SUPPLY_BASE_UNITS,
            }],
            validators: Vec::new(),
            params: ChainParams::default(),
        }
    }

    /// Memvalidasi chain ID, alamat, duplikat, dan total supply.
    pub fn validate(&self) -> Result<(), String> {
        if self.chain_id.trim().is_empty() {
            return Err("chain_id genesis kosong".into());
        }
        if self.allocations.is_empty() {
            return Err("genesis tidak punya alokasi".into());
        }
        let mut seen = HashSet::new();
        let mut total: u128 = 0;
        for allocation in &self.allocations {
            if !is_valid_address(&allocation.address) {
                return Err(format!(
                    "alamat alokasi genesis tidak valid: {}",
                    allocation.address
                ));
            }
            if !seen.insert(allocation.address.clone()) {
                return Err(format!(
                    "alamat alokasi genesis duplikat: {}",
                    allocation.address
                ));
            }
            total = total
                .checked_add(allocation.amount)
                .ok_or_else(|| "total alokasi genesis overflow".to_string())?;
        }
        if total != DRAFT_TOTAL_SUPPLY_BASE_UNITS {
            return Err(format!(
                "total alokasi genesis {total} base unit, wajib tepat {} base unit ({} ZEL)",
                DRAFT_TOTAL_SUPPLY_BASE_UNITS, TOTAL_SUPPLY_ZEL
            ));
        }
        self.params.validate()?;
        let mut validator_seen = HashSet::new();
        for validator in &self.validators {
            if !is_valid_address(&validator.address) {
                return Err(format!(
                    "alamat validator genesis tidak valid: {}",
                    validator.address
                ));
            }
            if !validator_seen.insert(validator.address.clone()) {
                return Err(format!("validator genesis duplikat: {}", validator.address));
            }
            if validator.stake == 0 {
                return Err(format!(
                    "stake validator {} harus lebih dari 0",
                    validator.address
                ));
            }
            let public_key = hex_decode(&validator.public_key).ok_or_else(|| {
                format!(
                    "public_key validator {} bukan hex kecil yang valid",
                    validator.address
                )
            })?;
            if public_key.len() != 1312 {
                return Err(format!(
                    "public_key validator {} harus 1312 byte ML-DSA-44",
                    validator.address
                ));
            }
            let allocation = self
                .allocations
                .iter()
                .find(|allocation| allocation.address == validator.address)
                .ok_or_else(|| {
                    format!(
                        "validator {} tidak punya alokasi genesis",
                        validator.address
                    )
                })?;
            if validator.stake > allocation.amount {
                return Err(format!(
                    "stake validator {} melebihi alokasi genesisnya",
                    validator.address
                ));
            }
        }
        Ok(())
    }
}

/// State akun: saldo base unit dan nonce berikutnya yang diharapkan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    #[serde(with = "u128_string")]
    pub balance: u128,
    pub nonce: u64,
}

/// Block ZELES. Genesis adalah block 0 kosong. Block Fase 2 membawa
/// proposer, round, bukti double-sign yang diterapkan, dan precommit
/// quorum yang memfinalkannya. Field Fase 2 memakai default agar JSON
/// block Fase 1 tetap dapat dibaca.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub height: u64,
    pub prev_hash: String,
    pub timestamp_unix: u64,
    pub tx_ids: Vec<String>,
    pub transactions: Vec<TransferTx>,
    pub state_root: String,
    pub hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposer: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub round: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<DoubleSignEvidence>,
    /// Precommit quorum. Tidak ikut hash block (vote menandatangani hash).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub precommits: Vec<Vote>,
}

impl Block {
    /// Menghitung hash block dari field selain `hash` itu sendiri.
    pub fn compute_hash(&self) -> String {
        let mut parts: Vec<u8> = Vec::new();
        parts.extend_from_slice(BLOCK_HASH_DOMAIN);
        parts.extend_from_slice(&self.height.to_le_bytes());
        parts.extend_from_slice(self.prev_hash.as_bytes());
        parts.extend_from_slice(&self.timestamp_unix.to_le_bytes());
        for tx_id in &self.tx_ids {
            parts.extend_from_slice(tx_id.as_bytes());
        }
        parts.extend_from_slice(self.state_root.as_bytes());
        if self.proposer.is_some() || self.round != 0 || !self.evidence.is_empty() {
            parts.extend_from_slice(b"ZELES-BLOCK-CONSENSUS-v1");
            parts.extend_from_slice(self.proposer.as_deref().unwrap_or("").as_bytes());
            parts.push(0);
            parts.extend_from_slice(&self.round.to_le_bytes());
            for evidence in &self.evidence {
                parts.extend_from_slice(evidence.evidence_id().as_bytes());
            }
        }
        hex_encode(&sha3_256(&[&parts]))
    }

    /// Membuat block dan mengisi hash-nya.
    pub fn new(
        height: u64,
        prev_hash: String,
        timestamp_unix: u64,
        transactions: Vec<TransferTx>,
        state_root: String,
    ) -> Result<Self, String> {
        let tx_ids = transactions
            .iter()
            .map(TransferTx::tx_id)
            .collect::<Result<Vec<_>, _>>()?;
        let mut block = Self {
            height,
            prev_hash,
            timestamp_unix,
            tx_ids,
            transactions,
            state_root,
            hash: String::new(),
            proposer: None,
            round: 0,
            evidence: Vec::new(),
            precommits: Vec::new(),
        };
        block.hash = block.compute_hash();
        Ok(block)
    }

    /// Membuat block consensus Fase 2 (precommit diisi setelah quorum).
    #[allow(clippy::too_many_arguments)]
    pub fn new_consensus(
        height: u64,
        prev_hash: String,
        timestamp_unix: u64,
        transactions: Vec<TransferTx>,
        state_root: String,
        proposer: String,
        round: u64,
        evidence: Vec<DoubleSignEvidence>,
    ) -> Result<Self, String> {
        let mut block = Self::new(height, prev_hash, timestamp_unix, transactions, state_root)?;
        block.proposer = Some(proposer);
        block.round = round;
        block.evidence = evidence;
        block.hash = block.compute_hash();
        Ok(block)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_address() -> String {
        address_from_digest(&[7u8; 32])
    }

    #[test]
    fn accepts_address_with_valid_checksum() {
        let address = sample_address();
        assert_eq!(address.len(), ADDRESS_LEN);
        assert!(is_valid_address(&address));
        assert!(parse_address(&address).is_some());
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut address = sample_address();
        let last = address.pop().unwrap();
        address.push(if last == '0' { '1' } else { '0' });
        assert!(!is_valid_address(&address));
    }

    #[test]
    fn rejects_wrong_prefix_length_and_uppercase() {
        let address = sample_address();
        assert!(!is_valid_address(&format!("abc{}", &address[3..])));
        assert!(!is_valid_address("zel1234"));
        assert!(!is_valid_address(&address.to_uppercase()));
    }

    #[test]
    fn locked_supply_is_one_billion() {
        assert_eq!(TOTAL_SUPPLY_ZEL, 1_000_000_000);
        assert_eq!(DRAFT_TOTAL_SUPPLY_BASE_UNITS, 1_000_000_000_000_000_000);
    }

    #[test]
    fn parses_and_formats_amounts() {
        assert_eq!(parse_zel_amount("0").unwrap(), 0);
        assert_eq!(parse_zel_amount("1").unwrap(), 1_000_000_000);
        assert_eq!(parse_zel_amount("12.5").unwrap(), 12_500_000_000);
        assert_eq!(parse_zel_amount("0.000000001").unwrap(), 1);
        assert_eq!(format_zel_amount(12_500_000_000), "12.5");
        assert_eq!(format_zel_amount(1), "0.000000001");
        assert_eq!(format_zel_amount(1_000_000_000), "1");
    }

    #[test]
    fn rejects_bad_amounts() {
        assert!(parse_zel_amount("-1").is_err());
        assert!(parse_zel_amount("").is_err());
        assert!(parse_zel_amount("1.0000000001").is_err());
        assert!(parse_zel_amount("abc").is_err());
        assert!(parse_zel_amount("999999999999999999999999999999999999999").is_err());
    }

    #[test]
    fn genesis_total_must_match_supply() {
        let address = sample_address();
        assert!(GenesisConfig::dev(DRAFT_TESTNET_CHAIN_ID, address.clone())
            .validate()
            .is_ok());
        let bad = GenesisConfig {
            chain_id: DRAFT_TESTNET_CHAIN_ID.into(),
            allocations: vec![GenesisAllocation { address, amount: 1 }],
            validators: Vec::new(),
            params: ChainParams::default(),
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn contract_address_is_deterministic_and_valid() {
        let deployer = sample_address();
        let hash = contract_code_hash(b"\0asm fake");
        let a = contract_address(DRAFT_TESTNET_CHAIN_ID, &deployer, 3, &hash).unwrap();
        let b = contract_address(DRAFT_TESTNET_CHAIN_ID, &deployer, 3, &hash).unwrap();
        let c = contract_address(DRAFT_TESTNET_CHAIN_ID, &deployer, 4, &hash).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(is_valid_address(&a));
    }

    #[test]
    fn tx_payload_includes_chain_id() {
        let address = sample_address();
        let mut tx =
            TransferTx::unsigned(DRAFT_TESTNET_CHAIN_ID, address.clone(), address, 5, 1, 0);
        tx.public_key = hex_encode(&[1u8; 1312]);
        let payload_a = tx.signing_payload().unwrap();
        tx.chain_id = "zeles-other-1".into();
        let payload_b = tx.signing_payload().unwrap();
        assert_ne!(payload_a, payload_b);
    }
}
