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

/// Transaksi transfer native ZEL (Fase 1).
///
/// `amount` dan `fee` dalam base unit. `public_key` dan `signature` adalah
/// hex kecil dari byte ML-DSA-44 (public key 1.312 byte, signature 2.420 byte).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferTx {
    pub chain_id: String,
    pub from: String,
    pub to: String,
    #[serde(with = "u128_string")]
    pub amount: u128,
    #[serde(with = "u128_string")]
    pub fee: u128,
    pub nonce: u64,
    pub public_key: String,
    pub signature: String,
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
        Self {
            chain_id: chain_id.into(),
            from: from.into(),
            to: to.into(),
            amount,
            fee,
            nonce,
            public_key: String::new(),
            signature: String::new(),
        }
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
        payload.extend_from_slice(&(self.chain_id.len() as u32).to_le_bytes());
        payload.extend_from_slice(self.chain_id.as_bytes());
        payload.extend_from_slice(&from);
        payload.extend_from_slice(&to);
        payload.extend_from_slice(&self.amount.to_le_bytes());
        payload.extend_from_slice(&self.fee.to_le_bytes());
        payload.extend_from_slice(&self.nonce.to_le_bytes());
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

/// Konfigurasi genesis. Total alokasi wajib tepat total supply base unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenesisConfig {
    pub chain_id: String,
    pub allocations: Vec<GenesisAllocation>,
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

/// Block Fase 1: satu block per transaksi (genesis adalah block 0 kosong).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub height: u64,
    pub prev_hash: String,
    pub timestamp_unix: u64,
    pub tx_ids: Vec<String>,
    pub transactions: Vec<TransferTx>,
    pub state_root: String,
    pub hash: String,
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
        };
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
        };
        assert!(bad.validate().is_err());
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
