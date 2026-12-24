//! Kriptografi ZELES: kunci dan tanda tangan ML-DSA-44 post-quantum serta
//! derivasi alamat `zel...`.
//!
//! Implementasi memakai crate `ml-dsa` dari RustCrypto (pure Rust, FIPS 204)
//! dengan API seed deterministik 32 byte. Lihat `docs/decisions.md` untuk
//! alasan pilihan library dan peringatan auditnya.

pub mod mnemonic;

pub use mnemonic::{
    account_seed_from_bip39_seed, account_seed_from_mnemonic, bip39_wordlist,
    entropy_from_mnemonic, generate_mnemonic, keypair_from_mnemonic, mnemonic_from_entropy,
    normalize_mnemonic, seed_from_mnemonic, validate_mnemonic, BIP39_SEED_LEN,
    MNEMONIC_ENTROPY_LEN, MNEMONIC_WORD_COUNT, SEED_PHRASE_DOMAIN,
};

use ml_dsa::{Keypair, MlDsa44, Signature, SigningKey, VerifyingKey};
use std::fmt;
use zeles_types::{
    address_from_digest, hex_decode, hex_encode, sha3_256, DoubleSignEvidence, Proposal,
    TransferTx, Vote, ADDRESS_DOMAIN,
};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Panjang seed kunci ML-DSA-44 dalam byte.
pub const SEED_LEN: usize = 32;
/// Panjang public key ML-DSA-44 ter-encode dalam byte.
pub const PUBLIC_KEY_LEN: usize = 1312;
/// Panjang signature ML-DSA-44 ter-encode dalam byte.
pub const SIGNATURE_LEN: usize = 2420;

/// Context string FIPS 204 untuk semua tanda tangan ZELES.
pub const SIGNING_CONTEXT: &[u8] = b"ZELES-CHAIN-v1";

/// Error kriptografi ZELES.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CryptoError(pub String);

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for CryptoError {}

type Result<T> = std::result::Result<T, CryptoError>;

/// Keypair ML-DSA-44 ZELES yang diturunkan dari seed 32 byte.
///
/// Seed adalah material kunci rahasia: siapa pun yang memilikinya menguasai
/// akun. Jangan pernah mencetak atau meng-commit seed asli.
pub struct KeypairZeles {
    seed: [u8; SEED_LEN],
    signing_key: SigningKey<MlDsa44>,
    public_key: Vec<u8>,
    address: String,
}

impl KeypairZeles {
    /// Menurunkan keypair secara deterministik dari seed 32 byte.
    pub fn from_seed(seed: [u8; SEED_LEN]) -> Self {
        let signing_key = SigningKey::<MlDsa44>::from_seed(&seed.into());
        let public_key = signing_key.verifying_key().encode().to_vec();
        let address = address_from_public_key(&public_key);
        Self {
            seed,
            signing_key,
            public_key,
            address,
        }
    }

    /// Membuat keypair baru dari entropi sistem operasi.
    ///
    /// Di target `wasm32` fungsi ini mengembalikan error: entropi harus
    /// disediakan JavaScript (mis. `crypto.getRandomValues`) lalu
    /// diteruskan ke `KeypairZeles::from_seed`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn generate() -> Result<Self> {
        let mut seed = [0u8; SEED_LEN];
        getrandom::fill(&mut seed)
            .map_err(|error| CryptoError(format!("gagal mengambil entropi sistem: {error}")))?;
        Ok(Self::from_seed(seed))
    }

    /// Lihat versi non-WASM; di WASM entropi disediakan JavaScript.
    #[cfg(target_arch = "wasm32")]
    pub fn generate() -> Result<Self> {
        Err(CryptoError(
            "KeypairZeles::generate tidak tersedia di wasm32: sediakan seed 32 byte dari \
             JavaScript (crypto.getRandomValues) lalu panggil KeypairZeles::from_seed"
                .into(),
        ))
    }

    /// Seed rahasia. Hanya untuk ditulis ke file kunci milik pengguna.
    pub fn seed(&self) -> &[u8; SEED_LEN] {
        &self.seed
    }

    /// Public key ter-encode (1.312 byte).
    pub fn public_key(&self) -> &[u8] {
        &self.public_key
    }

    /// Public key sebagai hex kecil.
    pub fn public_key_hex(&self) -> String {
        hex_encode(&self.public_key)
    }

    /// Alamat `zel...` akun ini.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Menandatangani pesan dengan varian deterministik FIPS 204 dan
    /// context ZELES.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>> {
        let signature = self
            .signing_key
            .expanded_key()
            .sign_deterministic(message, SIGNING_CONTEXT)
            .map_err(|_| CryptoError("gagal membuat tanda tangan ML-DSA-44".into()))?;
        Ok(signature.encode().to_vec())
    }

    /// Mengisi public key dan signature pada transaksi native apa pun
    /// (transfer maupun staking).
    pub fn sign_tx(&self, tx: &mut TransferTx) -> Result<()> {
        if tx.from != self.address {
            return Err(CryptoError(format!(
                "alamat from {} tidak cocok dengan kunci {}",
                tx.from, self.address
            )));
        }
        tx.public_key = self.public_key_hex();
        let payload = tx.signing_payload().map_err(CryptoError)?;
        tx.signature = hex_encode(&self.sign(&payload)?);
        Ok(())
    }

    /// Alias Fase 1 untuk `sign_tx`.
    pub fn sign_transfer(&self, tx: &mut TransferTx) -> Result<()> {
        self.sign_tx(tx)
    }

    /// Menandatangani vote consensus sebagai validator.
    pub fn sign_vote(&self, vote: &mut Vote) -> Result<()> {
        if vote.validator != self.address {
            return Err(CryptoError(format!(
                "validator vote {} tidak cocok dengan kunci {}",
                vote.validator, self.address
            )));
        }
        vote.public_key = self.public_key_hex();
        vote.signature = hex_encode(&self.sign(&vote.signing_payload())?);
        Ok(())
    }

    /// Menandatangani proposal consensus sebagai proposer.
    pub fn sign_proposal(&self, proposal: &mut Proposal) -> Result<()> {
        if proposal.proposer != self.address {
            return Err(CryptoError(format!(
                "proposer {} tidak cocok dengan kunci {}",
                proposal.proposer, self.address
            )));
        }
        proposal.public_key = self.public_key_hex();
        proposal.signature = hex_encode(&self.sign(&proposal.signing_payload())?);
        Ok(())
    }
}

/// Derivasi alamat dari public key ML-DSA-44 ter-encode.
///
/// `digest = SHA3-256("ZELES-ADDRESS-v1" || public_key)`, lalu alamat adalah
/// `zel` + hex(digest || checksum 2 byte). Lihat `zeles_types::parse_address`.
pub fn address_from_public_key(public_key: &[u8]) -> String {
    let digest = sha3_256(&[ADDRESS_DOMAIN, public_key]);
    address_from_digest(&digest)
}

/// Memverifikasi signature ML-DSA-44 terhadap pesan dan context ZELES.
pub fn verify_signature(public_key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    if public_key.len() != PUBLIC_KEY_LEN || signature.len() != SIGNATURE_LEN {
        return false;
    }
    let Ok(encoded_key) = public_key.try_into() else {
        return false;
    };
    let verifying_key = VerifyingKey::<MlDsa44>::decode(&encoded_key);
    let Ok(signature) = Signature::<MlDsa44>::try_from(signature) else {
        return false;
    };
    verifying_key.verify_with_context(message, SIGNING_CONTEXT, &signature)
}

/// Memverifikasi transaksi native: format alamat, public key cocok dengan
/// alamat `from`, dan signature valid atas payload kanonis.
pub fn verify_tx(tx: &TransferTx) -> Result<()> {
    if !zeles_types::is_valid_address(&tx.from) {
        return Err(CryptoError(format!("alamat from tidak valid: {}", tx.from)));
    }
    if !zeles_types::is_valid_address(&tx.to) {
        return Err(CryptoError(format!("alamat to tidak valid: {}", tx.to)));
    }
    let public_key = hex_decode(&tx.public_key)
        .ok_or_else(|| CryptoError("public_key bukan hex kecil yang valid".into()))?;
    if public_key.len() != PUBLIC_KEY_LEN {
        return Err(CryptoError(format!(
            "panjang public_key {} byte, wajib {PUBLIC_KEY_LEN} byte",
            public_key.len()
        )));
    }
    let derived = address_from_public_key(&public_key);
    if derived != tx.from {
        return Err(CryptoError(format!(
            "public_key tidak cocok dengan alamat from {}",
            tx.from
        )));
    }
    let signature = hex_decode(&tx.signature)
        .ok_or_else(|| CryptoError("signature bukan hex kecil yang valid".into()))?;
    if signature.len() != SIGNATURE_LEN {
        return Err(CryptoError(format!(
            "panjang signature {} byte, wajib {SIGNATURE_LEN} byte",
            signature.len()
        )));
    }
    let payload = tx.signing_payload().map_err(CryptoError)?;
    if !verify_signature(&public_key, &payload, &signature) {
        return Err(CryptoError("signature transaksi tidak valid".into()));
    }
    Ok(())
}

/// Alias Fase 1 untuk `verify_tx`.
pub fn verify_transfer(tx: &TransferTx) -> Result<()> {
    verify_tx(tx)
}

fn verify_signed(
    address: &str,
    public_key_hex: &str,
    signature_hex: &str,
    payload: &[u8],
    what: &str,
) -> Result<()> {
    if !zeles_types::is_valid_address(address) {
        return Err(CryptoError(format!("alamat {what} tidak valid: {address}")));
    }
    let public_key = hex_decode(public_key_hex)
        .ok_or_else(|| CryptoError(format!("public_key {what} bukan hex yang valid")))?;
    if public_key.len() != PUBLIC_KEY_LEN {
        return Err(CryptoError(format!(
            "panjang public_key {what} {} byte, wajib {PUBLIC_KEY_LEN} byte",
            public_key.len()
        )));
    }
    if address_from_public_key(&public_key) != address {
        return Err(CryptoError(format!(
            "public_key {what} tidak cocok dengan alamat {address}"
        )));
    }
    let signature = hex_decode(signature_hex)
        .ok_or_else(|| CryptoError(format!("signature {what} bukan hex yang valid")))?;
    if signature.len() != SIGNATURE_LEN || !verify_signature(&public_key, payload, &signature) {
        return Err(CryptoError(format!("signature {what} tidak valid")));
    }
    Ok(())
}

/// Memverifikasi signature vote dan kecocokan public key dengan validator.
pub fn verify_vote(vote: &Vote) -> Result<()> {
    verify_signed(
        &vote.validator,
        &vote.public_key,
        &vote.signature,
        &vote.signing_payload(),
        "vote",
    )
}

/// Memverifikasi signature proposal dan kecocokan public key dengan proposer.
pub fn verify_proposal(proposal: &Proposal) -> Result<()> {
    verify_signed(
        &proposal.proposer,
        &proposal.public_key,
        &proposal.signature,
        &proposal.signing_payload(),
        "proposal",
    )
}

/// Memverifikasi bukti double-sign secara kriptografis: kedua vote valid,
/// dari validator yang sama, pada chain/height/round/tahap yang sama, tetapi
/// untuk block hash yang berbeda.
pub fn verify_double_sign_evidence(evidence: &DoubleSignEvidence) -> Result<()> {
    let a = &evidence.vote_a;
    let b = &evidence.vote_b;
    if a.validator != b.validator
        || a.chain_id != b.chain_id
        || a.height != b.height
        || a.round != b.round
        || a.kind != b.kind
    {
        return Err(CryptoError(
            "bukti double-sign harus dua vote validator/height/round/tahap yang sama".into(),
        ));
    }
    if a.block_hash == b.block_hash {
        return Err(CryptoError(
            "bukti double-sign harus untuk dua block hash berbeda".into(),
        ));
    }
    verify_vote(a)?;
    verify_vote(b)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeles_types::DRAFT_TESTNET_CHAIN_ID;

    /// Seed uji publik. TEST ONLY — jangan pernah dipakai untuk dana nyata.
    const TEST_ONLY_SEED: [u8; SEED_LEN] = [0x07; SEED_LEN];
    /// Alamat test vector dari `TEST_ONLY_SEED`. TEST ONLY.
    const TEST_ONLY_ADDRESS: &str =
        "zel07afb83edaa5ccc8f51d38c9c3f4564cde9dc110d6ab089dfb42d4e3915c1cf6f400";

    #[test]
    fn deterministic_keypair_and_address() {
        let a = KeypairZeles::from_seed(TEST_ONLY_SEED);
        let b = KeypairZeles::from_seed(TEST_ONLY_SEED);
        assert_eq!(a.public_key(), b.public_key());
        assert_eq!(a.public_key().len(), PUBLIC_KEY_LEN);
        assert_eq!(a.address(), b.address());
        assert!(zeles_types::is_valid_address(a.address()));
        assert_eq!(a.address(), TEST_ONLY_ADDRESS);
    }

    #[test]
    fn sign_and_verify_roundtrip() {
        let keypair = KeypairZeles::from_seed(TEST_ONLY_SEED);
        let signature = keypair.sign(b"halo zeles").unwrap();
        assert_eq!(signature.len(), SIGNATURE_LEN);
        assert!(verify_signature(
            keypair.public_key(),
            b"halo zeles",
            &signature
        ));
        assert!(!verify_signature(
            keypair.public_key(),
            b"pesan lain",
            &signature
        ));
    }

    #[test]
    fn tampered_signature_is_rejected() {
        let keypair = KeypairZeles::from_seed(TEST_ONLY_SEED);
        let mut signature = keypair.sign(b"halo zeles").unwrap();
        signature[100] ^= 0xff;
        assert!(!verify_signature(
            keypair.public_key(),
            b"halo zeles",
            &signature
        ));
    }

    #[test]
    fn transfer_signing_and_verification() {
        let sender = KeypairZeles::from_seed(TEST_ONLY_SEED);
        let recipient = KeypairZeles::from_seed([0x09; SEED_LEN]);
        let mut tx = TransferTx::unsigned(
            DRAFT_TESTNET_CHAIN_ID,
            sender.address(),
            recipient.address(),
            1_000,
            10,
            0,
        );
        sender.sign_transfer(&mut tx).unwrap();
        verify_transfer(&tx).unwrap();

        // Mengubah jumlah setelah ditandatangani harus ditolak.
        tx.amount = 2_000;
        assert!(verify_transfer(&tx).is_err());
    }
}
