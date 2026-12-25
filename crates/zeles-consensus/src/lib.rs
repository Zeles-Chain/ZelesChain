//! Consensus Proof-of-Stake BFT ZELES (Fase 2, devnet lokal).
//!
//! Desain: dua tahap vote ala BFT klasik. Proposer bergiliran dipilih
//! secara deterministik berbobot stake untuk tiap height/round, validator
//! mengirim prevote atas proposal yang valid, lalu precommit setelah
//! melihat quorum prevote. Block final hanya bila precommit mencapai
//! minimal 2/3 total stake aktif. Bila proposer mati atau diam, timeout
//! menaikkan round dan proposer berikutnya mencoba lagi.
//!
//! Ini implementasi devnet yang belum diaudit; jangan dianggap aman untuk
//! jaringan publik bernilai apa pun.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use zeles_types::{hex_encode, sha3_256, DoubleSignEvidence, Vote, VoteKind};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Satu validator aktif beserta stake totalnya (self + delegasi).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidatorInfo {
    pub address: String,
    pub public_key: String,
    #[serde(with = "zeles_types::u128_string")]
    pub stake: u128,
}

/// Set validator aktif pada satu height, terurut menurut alamat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidatorSet {
    pub validators: Vec<ValidatorInfo>,
}

impl ValidatorSet {
    /// Membuat set dari daftar validator; stake nol dibuang dan daftar
    /// diurutkan menurut alamat agar deterministik di semua node.
    pub fn new(mut validators: Vec<ValidatorInfo>) -> Self {
        validators.retain(|validator| validator.stake > 0);
        validators.sort_by(|a, b| a.address.cmp(&b.address));
        validators.dedup_by(|a, b| a.address == b.address);
        Self { validators }
    }

    pub fn total_stake(&self) -> u128 {
        self.validators.iter().map(|v| v.stake).sum()
    }

    pub fn get(&self, address: &str) -> Option<&ValidatorInfo> {
        self.validators.iter().find(|v| v.address == address)
    }

    pub fn is_validator(&self, address: &str) -> bool {
        self.get(address).is_some()
    }

    /// Ambang quorum finality: stake terkecil yang mencapai >= 2/3 total.
    pub fn quorum_stake(&self) -> u128 {
        let total = self.total_stake();
        (total / 3) * 2 + (total % 3 * 2).div_ceil(3)
    }

    pub fn has_quorum(&self, stake: u128) -> bool {
        let total = self.total_stake();
        total > 0 && stake >= self.quorum_stake()
    }

    /// Proposer deterministik berbobot stake untuk height/round tertentu.
    pub fn proposer_for(&self, chain_id: &str, height: u64, round: u64) -> Option<String> {
        let total = self.total_stake();
        if total == 0 {
            return None;
        }
        let seed = sha3_256(&[
            b"ZELES-PROPOSER-v1",
            chain_id.as_bytes(),
            &height.to_le_bytes(),
            &round.to_le_bytes(),
        ]);
        let mut value = u128::from_le_bytes(seed[..16].try_into().ok()?);
        value %= total;
        let mut cumulative: u128 = 0;
        for validator in &self.validators {
            cumulative += validator.stake;
            if value < cumulative {
                return Some(validator.address.clone());
            }
        }
        self.validators.last().map(|v| v.address.clone())
    }
}

/// Error consensus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsensusError(pub String);

impl fmt::Display for ConsensusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ConsensusError {}

type Result<T> = std::result::Result<T, ConsensusError>;

/// Hasil penghitungan vote untuk satu block hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoteTally {
    pub stake: u128,
    pub voters: Vec<String>,
    pub quorum: bool,
}

/// Memvalidasi satu vote terhadap set validator dan konteks yang diharapkan.
pub fn validate_vote(
    set: &ValidatorSet,
    vote: &Vote,
    chain_id: &str,
    height: u64,
    round: u64,
    kind: VoteKind,
) -> Result<()> {
    if vote.chain_id != chain_id {
        return Err(ConsensusError(format!(
            "vote chain_id {} tidak cocok dengan {}",
            vote.chain_id, chain_id
        )));
    }
    if vote.height != height || vote.round != round || vote.kind != kind {
        return Err(ConsensusError(format!(
            "vote untuk height {} round {} tahap {}, diharapkan height {} round {} tahap {}",
            vote.height,
            vote.round,
            vote.kind.as_str(),
            height,
            round,
            kind.as_str()
        )));
    }
    let validator = set
        .get(&vote.validator)
        .ok_or_else(|| ConsensusError(format!("vote dari non-validator {}", vote.validator)))?;
    if validator.public_key != vote.public_key {
        return Err(ConsensusError(format!(
            "public_key vote tidak cocok dengan validator {}",
            vote.validator
        )));
    }
    // Cache vote yang sudah terverifikasi: tally quorum dipanggil ulang
    // tiap vote baru, verifikasi ML-DSA yang sama tidak perlu diulang.
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static VERIFIED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let cache_key = hex_encode(&sha3_256(&[
        vote.chain_id.as_bytes(),
        &vote.height.to_le_bytes(),
        &vote.round.to_le_bytes(),
        vote.kind.as_str().as_bytes(),
        vote.block_hash.as_bytes(),
        vote.validator.as_bytes(),
        vote.signature.as_bytes(),
    ]));
    let cache = VERIFIED.get_or_init(|| Mutex::new(HashSet::new()));
    if cache
        .lock()
        .map(|set| set.contains(&cache_key))
        .unwrap_or(false)
    {
        return Ok(());
    }
    zeles_crypto::verify_vote(vote).map_err(|error| ConsensusError(error.to_string()))?;
    if let Ok(mut set) = cache.lock() {
        if set.len() > 10_000 {
            set.clear();
        }
        set.insert(cache_key);
    }
    Ok(())
}

/// Menghitung stake vote yang valid untuk satu block hash.
pub fn tally_votes(
    set: &ValidatorSet,
    votes: &[Vote],
    chain_id: &str,
    height: u64,
    round: u64,
    kind: VoteKind,
    block_hash: &str,
) -> Result<VoteTally> {
    let mut by_validator: BTreeMap<String, u128> = BTreeMap::new();
    for vote in votes {
        validate_vote(set, vote, chain_id, height, round, kind)?;
        if vote.block_hash != block_hash {
            return Err(ConsensusError(format!(
                "vote {} untuk block {} bukan {}",
                vote.validator, vote.block_hash, block_hash
            )));
        }
        let stake = set.get(&vote.validator).map(|v| v.stake).unwrap_or(0);
        by_validator.insert(vote.validator.clone(), stake);
    }
    let stake: u128 = by_validator.values().sum();
    Ok(VoteTally {
        stake,
        voters: by_validator.keys().cloned().collect(),
        quorum: set.has_quorum(stake),
    })
}

/// Memverifikasi sertifikat finality precommit quorum >= 2/3 stake aktif.
pub fn verify_finality(
    set: &ValidatorSet,
    chain_id: &str,
    height: u64,
    round: u64,
    block_hash: &str,
    precommits: &[Vote],
) -> Result<VoteTally> {
    let tally = tally_votes(
        set,
        precommits,
        chain_id,
        height,
        round,
        VoteKind::Precommit,
        block_hash,
    )?;
    if !tally.quorum {
        return Err(ConsensusError(format!(
            "finality belum quorum: stake {} dari total {} (butuh >= {})",
            tally.stake,
            set.total_stake(),
            set.quorum_stake()
        )));
    }
    Ok(tally)
}

/// Mendeteksi equivocation dari daftar vote.
pub fn detect_double_sign(votes: &[Vote]) -> Option<DoubleSignEvidence> {
    for (index, a) in votes.iter().enumerate() {
        for b in &votes[index + 1..] {
            if a.validator == b.validator
                && a.chain_id == b.chain_id
                && a.height == b.height
                && a.round == b.round
                && a.kind == b.kind
                && a.block_hash != b.block_hash
                && zeles_crypto::verify_double_sign_evidence(&DoubleSignEvidence {
                    vote_a: a.clone(),
                    vote_b: b.clone(),
                })
                .is_ok()
            {
                return Some(DoubleSignEvidence {
                    vote_a: a.clone(),
                    vote_b: b.clone(),
                });
            }
        }
    }
    None
}

/// Hash seed proposer (untuk log/debug).
pub fn proposer_seed_hex(chain_id: &str, height: u64, round: u64) -> String {
    hex_encode(&sha3_256(&[
        b"ZELES-PROPOSER-v1",
        chain_id.as_bytes(),
        &height.to_le_bytes(),
        &round.to_le_bytes(),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeles_crypto::KeypairZeles;
    use zeles_types::DRAFT_TESTNET_CHAIN_ID;

    fn validator(seed: u8, stake: u128) -> (KeypairZeles, ValidatorInfo) {
        // Seed uji publik. TEST ONLY — jangan pernah dipakai untuk dana nyata.
        let keypair = KeypairZeles::from_seed([seed; 32]);
        let info = ValidatorInfo {
            address: keypair.address().to_string(),
            public_key: keypair.public_key_hex(),
            stake,
        };
        (keypair, info)
    }

    fn signed_vote(
        keypair: &KeypairZeles,
        height: u64,
        round: u64,
        kind: VoteKind,
        block_hash: &str,
    ) -> Vote {
        let mut vote = Vote::unsigned(
            DRAFT_TESTNET_CHAIN_ID,
            height,
            round,
            kind,
            block_hash,
            keypair.address(),
        );
        keypair.sign_vote(&mut vote).unwrap();
        vote
    }

    #[test]
    fn quorum_is_by_stake_not_headcount() {
        let (_a, a) = validator(0x11, 70);
        let (_b, b) = validator(0x12, 10);
        let (_c, c) = validator(0x13, 10);
        let (_d, d) = validator(0x14, 10);
        let set = ValidatorSet::new(vec![a, b, c, d]);
        assert_eq!(set.total_stake(), 100);
        assert_eq!(set.quorum_stake(), 67);
        assert!(set.has_quorum(70));
        assert!(!set.has_quorum(30));
        assert!(set.has_quorum(67));
        assert!(!set.has_quorum(66));
    }

    #[test]
    fn proposer_rotation_is_deterministic_and_weighted() {
        let (_a, a) = validator(0x21, 25);
        let (_b, b) = validator(0x22, 25);
        let (_c, c) = validator(0x23, 25);
        let (_d, d) = validator(0x24, 25);
        let set = ValidatorSet::new(vec![a, b, c, d]);
        let mut seen = std::collections::HashSet::new();
        for height in 1..=40 {
            let proposer = set.proposer_for(DRAFT_TESTNET_CHAIN_ID, height, 0).unwrap();
            assert_eq!(
                proposer,
                set.proposer_for(DRAFT_TESTNET_CHAIN_ID, height, 0).unwrap()
            );
            seen.insert(proposer);
        }
        assert!(seen.len() > 1, "proposer harus bergiliran: {seen:?}");
    }

    #[test]
    fn finality_requires_two_thirds_stake() {
        let (ka, a) = validator(0x31, 25);
        let (kb, b) = validator(0x32, 25);
        let (kc, c) = validator(0x33, 25);
        let (_kd, d) = validator(0x34, 25);
        let set = ValidatorSet::new(vec![a, b, c, d]);
        let hash = "ab".repeat(32);
        let two = vec![
            signed_vote(&ka, 1, 0, VoteKind::Precommit, &hash),
            signed_vote(&kb, 1, 0, VoteKind::Precommit, &hash),
        ];
        assert!(verify_finality(&set, DRAFT_TESTNET_CHAIN_ID, 1, 0, &hash, &two).is_err());
        let three = vec![
            signed_vote(&ka, 1, 0, VoteKind::Precommit, &hash),
            signed_vote(&kb, 1, 0, VoteKind::Precommit, &hash),
            signed_vote(&kc, 1, 0, VoteKind::Precommit, &hash),
        ];
        let tally = verify_finality(&set, DRAFT_TESTNET_CHAIN_ID, 1, 0, &hash, &three).unwrap();
        assert_eq!(tally.stake, 75);
        assert!(tally.quorum);
    }

    #[test]
    fn invalid_votes_are_rejected() {
        let (ka, a) = validator(0x41, 50);
        let (_kb, b) = validator(0x42, 50);
        let set = ValidatorSet::new(vec![a, b]);
        let hash = "cd".repeat(32);
        let outsider = KeypairZeles::from_seed([0x43; 32]);
        let vote = signed_vote(&outsider, 1, 0, VoteKind::Prevote, &hash);
        assert!(
            validate_vote(&set, &vote, DRAFT_TESTNET_CHAIN_ID, 1, 0, VoteKind::Prevote).is_err()
        );
        let vote = signed_vote(&ka, 2, 0, VoteKind::Prevote, &hash);
        assert!(
            validate_vote(&set, &vote, DRAFT_TESTNET_CHAIN_ID, 1, 0, VoteKind::Prevote).is_err()
        );
        let mut vote = signed_vote(&ka, 1, 0, VoteKind::Prevote, &hash);
        let mut chars: Vec<char> = vote.signature.chars().collect();
        chars[5] = if chars[5] == '0' { '1' } else { '0' };
        vote.signature = chars.into_iter().collect();
        assert!(
            validate_vote(&set, &vote, DRAFT_TESTNET_CHAIN_ID, 1, 0, VoteKind::Prevote).is_err()
        );
    }

    #[test]
    fn double_sign_is_detected() {
        let (ka, _a) = validator(0x51, 50);
        let vote_a = signed_vote(&ka, 3, 1, VoteKind::Prevote, &"aa".repeat(32));
        let vote_b = signed_vote(&ka, 3, 1, VoteKind::Prevote, &"bb".repeat(32));
        let evidence = detect_double_sign(&[vote_a.clone(), vote_b]).unwrap();
        assert_eq!(evidence.vote_a.validator, ka.address());
        assert!(detect_double_sign(&[vote_a.clone(), vote_a]).is_none());
    }
}
