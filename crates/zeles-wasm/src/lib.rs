//! Binding WASM core kripto ZELES untuk SDK TypeScript dan web wallet.
//!
//! Crate ini hanya membungkus `zeles-crypto` dan `zeles-types`: kunci dan
//! tanda tangan ML-DSA-44, seed phrase BIP39, derivasi alamat, dan signing
//! transaksi memakai implementasi Rust yang sama persis dengan node, bukan
//! implementasi JavaScript terpisah. Entropi untuk seed phrase baru diambil
//! di sisi JavaScript (`crypto.getRandomValues`) lalu diteruskan ke sini,
//! sehingga modul WASM tidak butuh akses entropi sistem.
//!
//! Semua error dikembalikan sebagai string Bahasa Indonesia. Fungsi inti
//! (`*_inner`) terpisah dari wrapper `wasm-bindgen` agar dapat diuji secara
//! native dengan `cargo test -p zeles-wasm`.

use wasm_bindgen::prelude::*;
use zeles_crypto::{
    address_from_public_key as crypto_address_from_public_key,
    verify_signature as crypto_verify_signature, KeypairZeles, PUBLIC_KEY_LEN, SEED_LEN,
    SIGNATURE_LEN,
};
use zeles_types::{hex_decode, hex_encode, TransferTx};

fn js_err(message: String) -> JsValue {
    JsValue::from_str(&message)
}

/// Parse seed hex 32 byte (hex kecil kanonis).
fn parse_seed(seed_hex: &str) -> Result<[u8; SEED_LEN], String> {
    let bytes = hex_decode(seed_hex.trim())
        .ok_or_else(|| "seed harus berupa hex kecil yang valid".to_string())?;
    bytes
        .try_into()
        .map_err(|_| format!("seed harus tepat {SEED_LEN} byte"))
}

/// JSON wallet: `{address, public_key_hex, seed_hex}`.
///
/// PERINGATAN: `seed_hex` adalah material kunci rahasia. Siapa pun yang
/// memilikinya menguasai akun. SDK hanya mengeksposnya untuk kebutuhan
/// backend lokal (mis. faucet testnet); jangan pernah mengirimnya ke server
/// pihak ketiga atau mencatatnya di log.
fn wallet_json(keypair: &KeypairZeles) -> String {
    serde_json::json!({
        "address": keypair.address(),
        "public_key_hex": keypair.public_key_hex(),
        "seed_hex": hex_encode(keypair.seed()),
    })
    .to_string()
}

fn mnemonic_from_entropy_inner(entropy: &[u8]) -> Result<String, String> {
    let entropy: [u8; zeles_crypto::MNEMONIC_ENTROPY_LEN] = entropy.try_into().map_err(|_| {
        format!(
            "entropy seed phrase harus tepat {} byte",
            zeles_crypto::MNEMONIC_ENTROPY_LEN
        )
    })?;
    Ok(zeles_crypto::mnemonic_from_entropy(entropy))
}

fn wallet_from_mnemonic_inner(
    phrase: &str,
    passphrase: &str,
    account_index: u32,
) -> Result<String, String> {
    let keypair = zeles_crypto::keypair_from_mnemonic(phrase, passphrase, account_index)
        .map_err(|error| error.to_string())?;
    Ok(wallet_json(&keypair))
}

fn wallet_from_seed_inner(seed_hex: &str) -> Result<String, String> {
    let seed = parse_seed(seed_hex)?;
    Ok(wallet_json(&KeypairZeles::from_seed(seed)))
}

fn sign_message_inner(seed_hex: &str, message: &[u8]) -> Result<String, String> {
    let seed = parse_seed(seed_hex)?;
    let keypair = KeypairZeles::from_seed(seed);
    let signature = keypair.sign(message).map_err(|error| error.to_string())?;
    Ok(hex_encode(&signature))
}

fn verify_signature_inner(public_key_hex: &str, message: &[u8], signature_hex: &str) -> bool {
    let Some(public_key) = hex_decode(public_key_hex.trim()) else {
        return false;
    };
    let Some(signature) = hex_decode(signature_hex.trim()) else {
        return false;
    };
    if public_key.len() != PUBLIC_KEY_LEN || signature.len() != SIGNATURE_LEN {
        return false;
    }
    crypto_verify_signature(&public_key, message, &signature)
}

fn address_from_public_key_inner(public_key_hex: &str) -> Result<String, String> {
    let public_key = hex_decode(public_key_hex.trim())
        .ok_or_else(|| "public key harus berupa hex kecil yang valid".to_string())?;
    if public_key.len() != PUBLIC_KEY_LEN {
        return Err(format!(
            "public key harus {PUBLIC_KEY_LEN} byte ML-DSA-44, diterima {} byte",
            public_key.len()
        ));
    }
    Ok(crypto_address_from_public_key(&public_key))
}

/// Parse JSON transaksi RPC. Field `public_key`/`signature` boleh kosong
/// atau tidak ada (transaksi belum ditandatangani).
fn parse_tx(tx_json: &str) -> Result<TransferTx, String> {
    let mut value: serde_json::Value = serde_json::from_str(tx_json)
        .map_err(|error| format!("JSON transaksi tidak valid: {error}"))?;
    if let Some(object) = value.as_object_mut() {
        object
            .entry("public_key")
            .or_insert_with(|| serde_json::Value::String(String::new()));
        object
            .entry("signature")
            .or_insert_with(|| serde_json::Value::String(String::new()));
    }
    serde_json::from_value(value).map_err(|error| format!("JSON transaksi tidak valid: {error}"))
}

fn sign_transaction_inner(seed_hex: &str, tx_json: &str) -> Result<String, String> {
    let seed = parse_seed(seed_hex)?;
    let keypair = KeypairZeles::from_seed(seed);
    let mut tx = parse_tx(tx_json)?;
    keypair
        .sign_tx(&mut tx)
        .map_err(|error| error.to_string())?;
    let tx_id = tx.tx_id()?;
    Ok(serde_json::json!({ "tx": tx, "tx_id": tx_id }).to_string())
}

fn tx_id_inner(tx_json: &str) -> Result<String, String> {
    parse_tx(tx_json)?.tx_id()
}

// --- Wrapper wasm-bindgen ---------------------------------------------------
// Nama ekspor snake_case ini adalah kontrak dengan SDK TypeScript
// (packages/sdk-ts). Jangan diganti tanpa mengubah SDK.

/// Membuat phrase BIP39 24 kata dari entropy 32 byte yang disediakan
/// pemanggil (di browser/Node: `crypto.getRandomValues`).
#[wasm_bindgen]
pub fn mnemonic_from_entropy(entropy: &[u8]) -> Result<String, JsValue> {
    mnemonic_from_entropy_inner(entropy).map_err(js_err)
}

/// Memeriksa phrase BIP39 (kata, jumlah kata, dan checksum).
#[wasm_bindgen]
pub fn validate_mnemonic(phrase: &str) -> bool {
    zeles_crypto::validate_mnemonic(phrase).is_ok()
}

/// Menurunkan wallet dari seed phrase. Mengembalikan JSON
/// `{address, public_key_hex, seed_hex}`.
#[wasm_bindgen]
pub fn wallet_from_mnemonic(
    phrase: &str,
    passphrase: &str,
    account_index: u32,
) -> Result<String, JsValue> {
    wallet_from_mnemonic_inner(phrase, passphrase, account_index).map_err(js_err)
}

/// Menurunkan wallet dari seed hex 32 byte. Mengembalikan JSON
/// `{address, public_key_hex, seed_hex}`.
#[wasm_bindgen]
pub fn wallet_from_seed(seed_hex: &str) -> Result<String, JsValue> {
    wallet_from_seed_inner(seed_hex).map_err(js_err)
}

/// Menandatangani pesan dengan kunci dari seed hex; hasil signature hex.
#[wasm_bindgen]
pub fn sign_message(seed_hex: &str, message: &[u8]) -> Result<String, JsValue> {
    sign_message_inner(seed_hex, message).map_err(js_err)
}

/// Memverifikasi signature ML-DSA-44 ZELES atas pesan.
#[wasm_bindgen]
pub fn verify_signature(public_key_hex: &str, message: &[u8], signature_hex: &str) -> bool {
    verify_signature_inner(public_key_hex, message, signature_hex)
}

/// Derivasi alamat `zel...` dari public key hex ML-DSA-44.
#[wasm_bindgen]
pub fn address_from_public_key(public_key_hex: &str) -> Result<String, JsValue> {
    address_from_public_key_inner(public_key_hex).map_err(js_err)
}

/// Menandatangani transaksi JSON format RPC dengan seed hex.
/// Mengembalikan JSON string `{"tx": {...}, "tx_id": "..."}` dengan
/// `public_key` dan `signature` terisi. Payload signing persis
/// `zeles_types::TransferTx::signing_payload`.
#[wasm_bindgen]
pub fn sign_transaction(seed_hex: &str, tx_json: &str) -> Result<String, JsValue> {
    sign_transaction_inner(seed_hex, tx_json).map_err(js_err)
}

/// Menghitung tx_id (hex) dari transaksi JSON yang sudah ditandatangani.
#[wasm_bindgen]
pub fn tx_id(tx_json: &str) -> Result<String, JsValue> {
    tx_id_inner(tx_json).map_err(js_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeles_types::DRAFT_TESTNET_CHAIN_ID;

    /// Seed uji publik. TEST ONLY — jangan pernah dipakai untuk dana nyata.
    const TEST_ONLY_SEED_HEX: &str =
        "0707070707070707070707070707070707070707070707070707070707070707";
    /// Alamat test vector dari seed uji di atas. TEST ONLY.
    const TEST_ONLY_ADDRESS: &str =
        "zel07afb83edaa5ccc8f51d38c9c3f4564cde9dc110d6ab089dfb42d4e3915c1cf6f400";

    #[test]
    fn wallet_from_seed_matches_test_vector() {
        let json = wallet_from_seed_inner(TEST_ONLY_SEED_HEX).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["address"], TEST_ONLY_ADDRESS);
        assert_eq!(value["seed_hex"], TEST_ONLY_SEED_HEX);
        assert_eq!(value["public_key_hex"].as_str().unwrap().len(), 1312 * 2);
        assert!(wallet_from_seed_inner("zz").is_err());
        assert!(wallet_from_seed_inner("07").is_err());
    }

    #[test]
    fn mnemonic_zero_entropy_test_vector() {
        // TEST ONLY: entropy nol adalah vektor publik BIP39, bukan rahasia.
        let phrase = mnemonic_from_entropy_inner(&[0u8; 32]).unwrap();
        let expected = format!("{}art", "abandon ".repeat(23));
        assert_eq!(phrase, expected);
        assert!(zeles_crypto::validate_mnemonic(&phrase).is_ok());
        assert!(mnemonic_from_entropy_inner(&[0u8; 16]).is_err());

        let wallet_a: serde_json::Value =
            serde_json::from_str(&wallet_from_mnemonic_inner(&phrase, "", 0).unwrap()).unwrap();
        let wallet_b: serde_json::Value =
            serde_json::from_str(&wallet_from_mnemonic_inner(&phrase, "", 0).unwrap()).unwrap();
        assert_eq!(wallet_a, wallet_b, "restore seed phrase deterministik");
        // Alamat akun 0 vektor ini harus sama persis dengan hasil SDK
        // TypeScript/WASM (test wasm.test.mjs). TEST ONLY.
        assert_eq!(
            wallet_a["address"],
            "zel9f75ba512be99de0db75e2070bfb24c9ad429a17385166ccdce75c4d576dfc4452bb"
        );
        assert!(zeles_types::is_valid_address(
            wallet_a["address"].as_str().unwrap()
        ));
        // Index akun dan passphrase berbeda menghasilkan akun berbeda.
        let other_index: serde_json::Value =
            serde_json::from_str(&wallet_from_mnemonic_inner(&phrase, "", 1).unwrap()).unwrap();
        assert_ne!(wallet_a["address"], other_index["address"]);
        let other_passphrase: serde_json::Value =
            serde_json::from_str(&wallet_from_mnemonic_inner(&phrase, "rahasia-uji", 0).unwrap())
                .unwrap();
        assert_ne!(wallet_a["address"], other_passphrase["address"]);
        assert!(wallet_from_mnemonic_inner("kata tidak valid", "", 0).is_err());
    }

    #[test]
    fn sign_and_verify_message_roundtrip() {
        let wallet: serde_json::Value =
            serde_json::from_str(&wallet_from_seed_inner(TEST_ONLY_SEED_HEX).unwrap()).unwrap();
        let public_key_hex = wallet["public_key_hex"].as_str().unwrap();
        let signature = sign_message_inner(TEST_ONLY_SEED_HEX, b"halo zeles").unwrap();
        assert_eq!(signature.len(), SIGNATURE_LEN * 2);
        assert!(verify_signature_inner(
            public_key_hex,
            b"halo zeles",
            &signature
        ));
        assert!(!verify_signature_inner(
            public_key_hex,
            b"pesan lain",
            &signature
        ));
        assert!(!verify_signature_inner("00", b"halo zeles", &signature));
    }

    #[test]
    fn address_from_public_key_matches_wallet() {
        let wallet: serde_json::Value =
            serde_json::from_str(&wallet_from_seed_inner(TEST_ONLY_SEED_HEX).unwrap()).unwrap();
        let address =
            address_from_public_key_inner(wallet["public_key_hex"].as_str().unwrap()).unwrap();
        assert_eq!(address, TEST_ONLY_ADDRESS);
        assert!(address_from_public_key_inner("00").is_err());
    }

    #[test]
    fn sign_transaction_is_deterministic_and_verifiable() {
        // Penerima dari seed uji lain. TEST ONLY.
        let recipient: serde_json::Value =
            serde_json::from_str(&wallet_from_seed_inner(&"09".repeat(32)).unwrap()).unwrap();
        let unsigned = serde_json::json!({
            "chain_id": DRAFT_TESTNET_CHAIN_ID,
            "kind": "transfer",
            "from": TEST_ONLY_ADDRESS,
            "to": recipient["address"],
            "amount": "1000",
            "fee": "10",
            "nonce": 0,
        })
        .to_string();
        let signed_a = sign_transaction_inner(TEST_ONLY_SEED_HEX, &unsigned).unwrap();
        let signed_b = sign_transaction_inner(TEST_ONLY_SEED_HEX, &unsigned).unwrap();
        assert_eq!(signed_a, signed_b, "signing ML-DSA-44 deterministik");

        let value: serde_json::Value = serde_json::from_str(&signed_a).unwrap();
        let tx: TransferTx = serde_json::from_value(value["tx"].clone()).unwrap();
        zeles_crypto::verify_tx(&tx).unwrap();
        assert_eq!(value["tx_id"].as_str().unwrap(), tx.tx_id().unwrap());
        assert_eq!(
            tx_id_inner(&value["tx"].to_string()).unwrap(),
            tx.tx_id().unwrap()
        );
        // Seed yang tidak cocok dengan alamat from harus ditolak.
        assert!(sign_transaction_inner(&"09".repeat(32), &unsigned).is_err());
    }
}
