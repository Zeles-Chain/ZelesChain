//! Seed phrase BIP39 English 24 kata untuk akun ZELES (Fase 4).
//!
//! Spesifikasi terkunci (SDK TypeScript memakai persis skema ini):
//! - BIP39 English, 24 kata, entropy 256-bit, checksum 8 bit pertama
//!   SHA-256(entropy).
//! - Seed BIP39 64 byte = PBKDF2-HMAC-SHA512(password = mnemonic NFKD,
//!   salt = "mnemonic" + passphrase NFKD, iterasi 2048). Passphrase
//!   opsional, default kosong.
//! - Seed akun ML-DSA 32 byte =
//!   SHA3-256("ZELES-SEED-PHRASE-v1" || seed BIP39 64 byte ||
//!   account_index u32 little-endian).
//!
//! Wordlist resmi 2.048 kata tertanam sebagai teks (`bip39_english.txt`,
//! `include_str!`) agar ikut terbawa saat crate ini dikompilasi ke WASM.
//! Normalisasi NFKD memakai crate `unicode-normalization`, jadi passphrase
//! non-ASCII pun dinormalisasi sesuai BIP39.
//!
//! Seed phrase adalah material kunci rahasia: siapa pun yang memilikinya
//! menguasai semua akun turunannya. Jangan pernah mencetak seed phrase
//! asli ke log, meng-commit-nya, atau mengirimnya ke server mana pun.

use sha2::{Digest, Sha256, Sha512};
use unicode_normalization::UnicodeNormalization;
use zeles_types::sha3_256;

use crate::{CryptoError, KeypairZeles, Result, SEED_LEN};

/// Jumlah kata seed phrase ZELES (selalu 24).
pub const MNEMONIC_WORD_COUNT: usize = 24;
/// Panjang entropy seed phrase dalam byte (256-bit).
pub const MNEMONIC_ENTROPY_LEN: usize = 32;
/// Panjang seed BIP39 hasil PBKDF2 dalam byte.
pub const BIP39_SEED_LEN: usize = 64;
/// Domain derivasi seed akun dari seed BIP39.
pub const SEED_PHRASE_DOMAIN: &[u8] = b"ZELES-SEED-PHRASE-v1";

const WORDLIST_TEXT: &str = include_str!("bip39_english.txt");

fn wordlist() -> Vec<&'static str> {
    WORDLIST_TEXT.lines().collect()
}

/// Daftar kata BIP39 English resmi (2.048 kata, urut alfabetis).
pub fn bip39_wordlist() -> Vec<&'static str> {
    wordlist()
}

fn word_index(word: &str) -> Option<usize> {
    // Wordlist terurut alfabetis, jadi binary search valid.
    wordlist().binary_search(&word).ok()
}

/// Normalisasi phrase: whitespace berlebih diringkas jadi satu spasi dan
/// ujung-ujungnya dipangkas. Kata tidak diubah hurufnya; kata BIP39 selalu
/// huruf kecil, jadi masukan huruf besar ditolak sebagai kata tak dikenal.
pub fn normalize_mnemonic(phrase: &str) -> String {
    phrase.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Membuat seed phrase 24 kata dari entropy 32 byte (deterministik).
pub fn mnemonic_from_entropy(entropy: [u8; MNEMONIC_ENTROPY_LEN]) -> String {
    let checksum = Sha256::digest(entropy)[0];
    // 256 bit entropy + 8 bit checksum = 264 bit = 24 * 11 bit.
    let mut bits = [0u8; 33];
    bits[..32].copy_from_slice(&entropy);
    bits[32] = checksum;
    let words = wordlist();
    let mut phrase_words = Vec::with_capacity(MNEMONIC_WORD_COUNT);
    for i in 0..MNEMONIC_WORD_COUNT {
        let bit_pos = i * 11;
        let byte_pos = bit_pos / 8;
        let shift = bit_pos % 8;
        // Ambil 11 bit mulai dari bit_pos (big-endian bit order BIP39).
        let window = ((bits[byte_pos] as u32) << 16)
            | ((bits.get(byte_pos + 1).copied().unwrap_or(0) as u32) << 8)
            | (bits.get(byte_pos + 2).copied().unwrap_or(0) as u32);
        let index = ((window >> (24 - 11 - shift)) & 0x7ff) as usize;
        phrase_words.push(words[index]);
    }
    phrase_words.join(" ")
}

/// Mengembalikan entropy dari seed phrase setelah validasi penuh
/// (jumlah kata, kata dikenal, checksum).
pub fn entropy_from_mnemonic(phrase: &str) -> Result<[u8; MNEMONIC_ENTROPY_LEN]> {
    let normalized = normalize_mnemonic(phrase);
    let phrase_words: Vec<&str> = normalized.split(' ').filter(|w| !w.is_empty()).collect();
    if phrase_words.len() != MNEMONIC_WORD_COUNT {
        return Err(CryptoError(format!(
            "seed phrase harus {MNEMONIC_WORD_COUNT} kata, diterima {} kata",
            phrase_words.len()
        )));
    }
    let mut bits = [0u8; 33];
    for (i, word) in phrase_words.iter().enumerate() {
        let index = word_index(word).ok_or_else(|| {
            CryptoError(format!(
                "kata ke-{} tidak ada di wordlist BIP39 English: {word}",
                i + 1
            ))
        })? as u32;
        let bit_pos = i * 11;
        let byte_pos = bit_pos / 8;
        let shift = bit_pos % 8;
        let window = index << (24 - 11 - shift);
        bits[byte_pos] |= (window >> 16) as u8;
        if let Some(byte) = bits.get_mut(byte_pos + 1) {
            *byte |= (window >> 8) as u8;
        }
        if let Some(byte) = bits.get_mut(byte_pos + 2) {
            *byte |= window as u8;
        }
    }
    let mut entropy = [0u8; MNEMONIC_ENTROPY_LEN];
    entropy.copy_from_slice(&bits[..32]);
    let expected_checksum = Sha256::digest(entropy)[0];
    if bits[32] != expected_checksum {
        return Err(CryptoError(
            "checksum seed phrase tidak cocok; periksa kembali urutan dan ejaan kata".into(),
        ));
    }
    Ok(entropy)
}

/// Memvalidasi seed phrase 24 kata (jumlah kata, kata dikenal, checksum).
pub fn validate_mnemonic(phrase: &str) -> Result<()> {
    entropy_from_mnemonic(phrase).map(|_| ())
}

/// HMAC-SHA512 (RFC 2104) di atas `sha2`, agar tidak perlu dependensi
/// tambahan untuk PBKDF2.
fn hmac_sha512(key: &[u8], message: &[u8]) -> [u8; 64] {
    const BLOCK_LEN: usize = 128;
    let mut key_block = [0u8; BLOCK_LEN];
    if key.len() > BLOCK_LEN {
        let hashed = Sha512::digest(key);
        key_block[..64].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner_pad = [0u8; BLOCK_LEN];
    let mut outer_pad = [0u8; BLOCK_LEN];
    for i in 0..BLOCK_LEN {
        inner_pad[i] = key_block[i] ^ 0x36;
        outer_pad[i] = key_block[i] ^ 0x5c;
    }
    let mut inner = Sha512::new();
    inner.update(inner_pad);
    inner.update(message);
    let inner_hash = inner.finalize();
    let mut outer = Sha512::new();
    outer.update(outer_pad);
    outer.update(inner_hash);
    outer.finalize().into()
}

/// PBKDF2-HMAC-SHA512 dengan keluaran 64 byte (satu blok, sesuai BIP39).
fn pbkdf2_hmac_sha512_64(password: &[u8], salt: &[u8], iterations: u32) -> [u8; BIP39_SEED_LEN] {
    let mut first_input = Vec::with_capacity(salt.len() + 4);
    first_input.extend_from_slice(salt);
    first_input.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha512(password, &first_input);
    let mut result = u;
    for _ in 1..iterations {
        u = hmac_sha512(password, &u);
        for i in 0..BIP39_SEED_LEN {
            result[i] ^= u[i];
        }
    }
    result
}

/// Seed BIP39 64 byte dari phrase (tervalidasi) dan passphrase opsional.
///
/// Password adalah phrase ternormalisasi whitespace dalam NFKD; salt adalah
/// `"mnemonic" + passphrase` dalam NFKD; PBKDF2-HMAC-SHA512 2.048 iterasi.
pub fn seed_from_mnemonic(phrase: &str, passphrase: &str) -> Result<[u8; BIP39_SEED_LEN]> {
    // Validasi dulu agar phrase rusak tidak diam-diam menghasilkan akun lain.
    validate_mnemonic(phrase)?;
    let password: String = normalize_mnemonic(phrase).nfkd().collect();
    let salt: String = format!("mnemonic{passphrase}").nfkd().collect();
    Ok(pbkdf2_hmac_sha512_64(
        password.as_bytes(),
        salt.as_bytes(),
        2048,
    ))
}

/// Seed akun ML-DSA 32 byte untuk `account_index` dari seed BIP39 64 byte:
/// SHA3-256("ZELES-SEED-PHRASE-v1" || seed BIP39 || index u32 LE).
pub fn account_seed_from_bip39_seed(
    bip39_seed: &[u8; BIP39_SEED_LEN],
    account_index: u32,
) -> [u8; SEED_LEN] {
    sha3_256(&[SEED_PHRASE_DOMAIN, bip39_seed, &account_index.to_le_bytes()])
}

/// Seed akun ML-DSA 32 byte langsung dari phrase, passphrase, dan index.
pub fn account_seed_from_mnemonic(
    phrase: &str,
    passphrase: &str,
    account_index: u32,
) -> Result<[u8; SEED_LEN]> {
    let bip39_seed = seed_from_mnemonic(phrase, passphrase)?;
    Ok(account_seed_from_bip39_seed(&bip39_seed, account_index))
}

/// Keypair akun `account_index` dari seed phrase dan passphrase opsional.
/// Restore bersifat deterministik: phrase + passphrase + index yang sama
/// selalu menghasilkan alamat yang sama.
pub fn keypair_from_mnemonic(
    phrase: &str,
    passphrase: &str,
    account_index: u32,
) -> Result<KeypairZeles> {
    Ok(KeypairZeles::from_seed(account_seed_from_mnemonic(
        phrase,
        passphrase,
        account_index,
    )?))
}

/// Membuat seed phrase baru dari entropi sistem operasi beserta keypair
/// akun 0 (passphrase kosong).
///
/// Di target `wasm32` fungsi ini mengembalikan error: entropi harus
/// disediakan JavaScript (mis. `crypto.getRandomValues`) lalu diteruskan ke
/// `mnemonic_from_entropy`.
#[cfg(not(target_arch = "wasm32"))]
pub fn generate_mnemonic() -> Result<(String, KeypairZeles)> {
    let mut entropy = [0u8; MNEMONIC_ENTROPY_LEN];
    getrandom::fill(&mut entropy)
        .map_err(|error| CryptoError(format!("gagal mengambil entropi sistem: {error}")))?;
    let phrase = mnemonic_from_entropy(entropy);
    let keypair = keypair_from_mnemonic(&phrase, "", 0)?;
    Ok((phrase, keypair))
}

/// Lihat versi non-WASM; di WASM entropi disediakan JavaScript.
#[cfg(target_arch = "wasm32")]
pub fn generate_mnemonic() -> Result<(String, KeypairZeles)> {
    Err(CryptoError(
        "generate_mnemonic tidak tersedia di wasm32: sediakan entropy 32 byte dari JavaScript \
         (crypto.getRandomValues) lalu panggil mnemonic_from_entropy"
            .into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Entropy nol. TEST ONLY — phrase dan alamat turunannya publik,
    /// jangan pernah dipakai untuk dana nyata.
    const TEST_ONLY_ZERO_ENTROPY: [u8; MNEMONIC_ENTROPY_LEN] = [0u8; MNEMONIC_ENTROPY_LEN];

    fn test_only_phrase() -> String {
        // "abandon" x23 + "art" (vektor BIP39 resmi untuk entropy nol).
        let mut words = vec!["abandon"; 23];
        words.push("art");
        words.join(" ")
    }

    #[test]
    fn wordlist_is_official_shape() {
        let words = bip39_wordlist();
        assert_eq!(words.len(), 2048);
        assert_eq!(words.first(), Some(&"abandon"));
        assert_eq!(words.last(), Some(&"zoo"));
        assert!(words.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn zero_entropy_test_vector() {
        // TEST ONLY.
        let phrase = mnemonic_from_entropy(TEST_ONLY_ZERO_ENTROPY);
        assert_eq!(phrase, test_only_phrase());
        validate_mnemonic(&phrase).unwrap();
        assert_eq!(
            entropy_from_mnemonic(&phrase).unwrap(),
            TEST_ONLY_ZERO_ENTROPY
        );
        let keypair = keypair_from_mnemonic(&phrase, "", 0).unwrap();
        // Alamat akun 0 passphrase kosong dari entropy nol. TEST ONLY.
        assert_eq!(
            keypair.address(),
            "zel9f75ba512be99de0db75e2070bfb24c9ad429a17385166ccdce75c4d576dfc4452bb"
        );
    }

    #[test]
    fn restore_is_deterministic_and_whitespace_tolerant() {
        let phrase = test_only_phrase();
        let a = keypair_from_mnemonic(&phrase, "", 0).unwrap();
        let messy = format!("  {}  ", phrase.replace(' ', "   \n\t"));
        let b = keypair_from_mnemonic(&messy, "", 0).unwrap();
        assert_eq!(a.address(), b.address());
        assert_eq!(a.seed(), b.seed());
    }

    #[test]
    fn bad_checksum_is_rejected() {
        // TEST ONLY: kata terakhir diganti "abandon" merusak checksum.
        let phrase = vec!["abandon"; 24].join(" ");
        assert!(validate_mnemonic(&phrase).is_err());
        assert!(keypair_from_mnemonic(&phrase, "", 0).is_err());
    }

    #[test]
    fn unknown_word_and_wrong_count_are_rejected() {
        let mut words = vec!["abandon"; 23];
        words.push("bukanbip39");
        assert!(validate_mnemonic(&words.join(" ")).is_err());
        assert!(validate_mnemonic("abandon abandon abandon").is_err());
        assert!(validate_mnemonic("").is_err());
        // Huruf besar bukan kata wordlist.
        let upper = test_only_phrase().to_uppercase();
        assert!(validate_mnemonic(&upper).is_err());
    }

    #[test]
    fn account_index_and_passphrase_change_address() {
        let phrase = test_only_phrase();
        let base = keypair_from_mnemonic(&phrase, "", 0).unwrap();
        let next = keypair_from_mnemonic(&phrase, "", 1).unwrap();
        let with_passphrase = keypair_from_mnemonic(&phrase, "rahasia-uji", 0).unwrap();
        assert_ne!(base.address(), next.address());
        assert_ne!(base.address(), with_passphrase.address());
        assert_ne!(next.address(), with_passphrase.address());
    }

    #[test]
    fn bip39_seed_matches_known_vector() {
        // Entropy nol, passphrase "TREZOR"; nilai dihitung independen
        // dengan PBKDF2-HMAC-SHA512 standar. TEST ONLY.
        let seed = seed_from_mnemonic(&test_only_phrase(), "TREZOR").unwrap();
        assert_eq!(
            zeles_types::hex_encode(&seed),
            "bda85446c68413707090a52022edd26a1c9462295029f2e60cd7c4f2bbd3097\
             170af7a4d73245cafa9c3cca8d561a7c3de6f5d4a10be8ed2a5e608d68f92fcc8"
        );
    }
}
