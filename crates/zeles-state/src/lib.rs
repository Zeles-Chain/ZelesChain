//! State ZELES: akun, staking, validator, reward, slashing, block, dan
//! transaksi yang persisten di embedded database `redb` (pure Rust, ACID).
//!
//! Fase 1 (single-node): setiap transaksi valid langsung menjadi satu
//! block dan fee dibakar. Fase 2 (consensus): block dibangun proposer dari
//! mempool, divote validator, lalu diterapkan atomik setelah finality
//! quorum. Fee block consensus dibagi draft 80% reward validator/delegator
//! dan 20% burn. Supply tidak pernah bertambah: reward hanya berasal dari
//! fee, dan slashing membakar stake yang dipotong.
//!
//! Snapshot state devnet disimpan sebagai satu dokumen JSON di tabel meta
//! agar penerapan block atomik dan mudah diaudit. Ini cukup untuk devnet
//! lokal; public testnet membutuhkan storage trie yang sebenarnya.

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zeles_consensus::{ValidatorInfo, ValidatorSet};
use zeles_types::{
    hex_encode, sha3_256, Account, Block, ChainParams, Delegation, DoubleSignEvidence,
    GenesisConfig, TransferTx, TxKind, UnbondingEntry, Validator, STATE_ROOT_DOMAIN,
};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Nama file database di dalam data directory node.
pub const DB_FILE_NAME: &str = "zeles.redb";

const META: TableDefinition<&str, &str> = TableDefinition::new("meta");
const ACCOUNTS: TableDefinition<&str, &str> = TableDefinition::new("accounts");
const BLOCKS: TableDefinition<u64, &str> = TableDefinition::new("blocks");
const TXS: TableDefinition<&str, &str> = TableDefinition::new("txs");

/// Error state ZELES.
#[derive(Debug)]
pub enum StateError {
    Storage(String),
    Invalid(String),
    NotFound(String),
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StateError::Storage(message)
            | StateError::Invalid(message)
            | StateError::NotFound(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for StateError {}

macro_rules! storage_from {
    ($($type:ty),+ $(,)?) => {
        $(
            impl From<$type> for StateError {
                fn from(error: $type) -> Self {
                    StateError::Storage(error.to_string())
                }
            }
        )+
    };
}
storage_from!(
    redb::Error,
    redb::TransactionError,
    redb::TableError,
    redb::StorageError,
    redb::DatabaseError,
    redb::CommitError
);

type Result<T> = std::result::Result<T, StateError>;

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(StateError::Invalid(message.into()))
}

/// Catatan transaksi yang sudah masuk block.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxRecord {
    pub tx: TransferTx,
    pub height: u64,
    pub block_hash: String,
}

/// Snapshot seluruh state yang berubah per block.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub params: ChainParams,
    pub accounts: BTreeMap<String, Account>,
    #[serde(default)]
    pub validators: BTreeMap<String, Validator>,
    #[serde(default)]
    pub delegations: Vec<Delegation>,
    #[serde(default)]
    pub unbonding: Vec<UnbondingEntry>,
    /// Total fee yang pernah dibakar (termasuk slashing).
    #[serde(with = "zeles_types::u128_string", default)]
    pub burned: u128,
    /// Sisa pembagian reward karena pembulatan; tetap terakuntansi.
    #[serde(with = "zeles_types::u128_string", default)]
    pub reward_reserve: u128,
    #[serde(with = "zeles_types::u128_string", default)]
    pub total_fees: u128,
    #[serde(default)]
    pub processed_evidence: BTreeSet<String>,
}

impl Snapshot {
    fn empty(params: ChainParams) -> Self {
        Self {
            params,
            accounts: BTreeMap::new(),
            validators: BTreeMap::new(),
            delegations: Vec::new(),
            unbonding: Vec::new(),
            burned: 0,
            reward_reserve: 0,
            total_fees: 0,
            processed_evidence: BTreeSet::new(),
        }
    }

    /// Total stake satu validator (self + semua delegasi).
    pub fn validator_total_stake(&self, address: &str) -> u128 {
        let self_stake = self
            .validators
            .get(address)
            .map(|v| v.self_stake)
            .unwrap_or(0);
        let delegated: u128 = self
            .delegations
            .iter()
            .filter(|d| d.validator == address)
            .map(|d| d.amount)
            .sum();
        self_stake + delegated
    }

    /// Set validator aktif (tidak di-jail, stake > 0) untuk consensus.
    pub fn active_validator_set(&self) -> ValidatorSet {
        ValidatorSet::new(
            self.validators
                .values()
                .filter(|validator| !validator.jailed)
                .map(|validator| ValidatorInfo {
                    address: validator.address.clone(),
                    public_key: validator.public_key.clone(),
                    stake: self.validator_total_stake(&validator.address),
                })
                .collect(),
        )
    }

    /// Total dana yang terakuntansi di state (belum termasuk yang dibakar).
    pub fn total_accounted(&self) -> u128 {
        let liquid: u128 = self.accounts.values().map(|a| a.balance).sum();
        let self_stake: u128 = self.validators.values().map(|v| v.self_stake).sum();
        let validator_rewards: u128 = self.validators.values().map(|v| v.pending_reward).sum();
        let delegated: u128 = self.delegations.iter().map(|d| d.amount).sum();
        let delegation_rewards: u128 = self.delegations.iter().map(|d| d.pending_reward).sum();
        let unbonding: u128 = self.unbonding.iter().map(|u| u.amount).sum();
        liquid
            + self_stake
            + validator_rewards
            + delegated
            + delegation_rewards
            + unbonding
            + self.reward_reserve
    }

    /// State root deterministik atas seluruh snapshot.
    pub fn state_root(&self) -> String {
        let mut parts: Vec<u8> = Vec::new();
        parts.extend_from_slice(STATE_ROOT_DOMAIN);
        for (address, account) in &self.accounts {
            parts.extend_from_slice(address.as_bytes());
            parts.extend_from_slice(&account.balance.to_le_bytes());
            parts.extend_from_slice(&account.nonce.to_le_bytes());
        }
        for validator in self.validators.values() {
            parts.extend_from_slice(b"validator");
            parts.extend_from_slice(validator.address.as_bytes());
            parts.extend_from_slice(&validator.self_stake.to_le_bytes());
            parts.extend_from_slice(&validator.pending_reward.to_le_bytes());
            parts.push(u8::from(validator.jailed));
            parts.extend_from_slice(&validator.missed_blocks.to_le_bytes());
            parts.extend_from_slice(&validator.slashed_total.to_le_bytes());
        }
        let mut delegations = self.delegations.clone();
        delegations.sort_by(|a, b| (&a.delegator, &a.validator).cmp(&(&b.delegator, &b.validator)));
        for delegation in &delegations {
            parts.extend_from_slice(b"delegation");
            parts.extend_from_slice(delegation.delegator.as_bytes());
            parts.extend_from_slice(delegation.validator.as_bytes());
            parts.extend_from_slice(&delegation.amount.to_le_bytes());
            parts.extend_from_slice(&delegation.pending_reward.to_le_bytes());
        }
        let mut unbonding = self.unbonding.clone();
        unbonding.sort_by(|a, b| {
            (&a.delegator, &a.validator, a.release_unix, a.amount).cmp(&(
                &b.delegator,
                &b.validator,
                b.release_unix,
                b.amount,
            ))
        });
        for entry in &unbonding {
            parts.extend_from_slice(b"unbonding");
            parts.extend_from_slice(entry.delegator.as_bytes());
            parts.extend_from_slice(entry.validator.as_bytes());
            parts.extend_from_slice(&entry.amount.to_le_bytes());
            parts.extend_from_slice(&entry.release_unix.to_le_bytes());
        }
        parts.extend_from_slice(&self.burned.to_le_bytes());
        parts.extend_from_slice(&self.reward_reserve.to_le_bytes());
        parts.extend_from_slice(&self.total_fees.to_le_bytes());
        for evidence_id in &self.processed_evidence {
            parts.extend_from_slice(evidence_id.as_bytes());
        }
        hex_encode(&sha3_256(&[&parts]))
    }
}

/// Ringkasan staking satu alamat untuk RPC/CLI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StakingInfo {
    pub address: String,
    pub is_validator: bool,
    pub jailed: bool,
    #[serde(with = "zeles_types::u128_string")]
    pub self_stake: u128,
    #[serde(with = "zeles_types::u128_string")]
    pub total_stake_as_validator: u128,
    pub delegations: Vec<Delegation>,
    pub unbonding: Vec<UnbondingEntry>,
    #[serde(with = "zeles_types::u128_string")]
    pub pending_reward: u128,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Pembagian proporsional `amount * part / total` yang aman dari overflow
/// untuk rentang supply ZELES.
fn proportional(amount: u128, part: u128, total: u128) -> u128 {
    if amount == 0 || part == 0 || total == 0 {
        return 0;
    }
    (amount / total) * part + (amount % total) * part / total
}

/// State node yang persisten.
pub struct State {
    db: Database,
    chain_id: String,
    data_dir: PathBuf,
    snapshot: Snapshot,
}

impl State {
    /// Membuka state di `data_dir`, menginisialisasi dari genesis bila perlu.
    ///
    /// Data Fase 1 (tabel akun tanpa snapshot) dimigrasikan otomatis.
    pub fn open(data_dir: impl AsRef<Path>, genesis: Option<&GenesisConfig>) -> Result<Self> {
        let data_dir = data_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&data_dir)
            .map_err(|error| StateError::Storage(format!("gagal membuat data dir: {error}")))?;
        let db = Database::create(data_dir.join(DB_FILE_NAME))?;

        let (existing_chain_id, existing_snapshot) = {
            let read = db.begin_read()?;
            match read.open_table(META) {
                Ok(table) => {
                    let chain_id = table
                        .get("chain_id")?
                        .map(|value| value.value().to_string());
                    let snapshot = table
                        .get("snapshot_v2")?
                        .map(|value| value.value().to_string());
                    (chain_id, snapshot)
                }
                Err(redb::TableError::TableDoesNotExist(_)) => (None, None),
                Err(error) => return Err(error.into()),
            }
        };

        match (existing_chain_id, genesis) {
            (Some(chain_id), Some(genesis)) if genesis.chain_id != chain_id => invalid(format!(
                "data dir sudah terinisialisasi untuk chain {chain_id}, bukan {}",
                genesis.chain_id
            )),
            (Some(chain_id), _) => {
                let snapshot = match existing_snapshot {
                    Some(json) => serde_json::from_str(&json)
                        .map_err(|error| StateError::Storage(error.to_string()))?,
                    None => {
                        // Migrasi Fase 1: bangun snapshot dari tabel akun.
                        let mut snapshot = Snapshot::empty(ChainParams::default());
                        let read = db.begin_read()?;
                        if let Ok(table) = read.open_table(ACCOUNTS) {
                            for entry in table.iter()? {
                                let (address, json) = entry?;
                                let account: Account = serde_json::from_str(json.value())
                                    .map_err(|error| StateError::Storage(error.to_string()))?;
                                snapshot
                                    .accounts
                                    .insert(address.value().to_string(), account);
                            }
                        }
                        snapshot
                    }
                };
                let mut state = Self {
                    db,
                    chain_id,
                    data_dir,
                    snapshot,
                };
                state.persist_snapshot()?;
                Ok(state)
            }
            (None, None) => {
                invalid("data dir belum terinisialisasi; jalankan init dengan genesis dulu")
            }
            (None, Some(genesis)) => {
                genesis.validate().map_err(StateError::Invalid)?;
                // Public key validator harus menurunkan alamat validatornya.
                for validator in &genesis.validators {
                    let public_key =
                        zeles_types::hex_decode(&validator.public_key).ok_or_else(|| {
                            StateError::Invalid("public_key validator invalid".into())
                        })?;
                    if zeles_crypto::address_from_public_key(&public_key) != validator.address {
                        return invalid(format!(
                            "public_key validator tidak cocok dengan alamat {}",
                            validator.address
                        ));
                    }
                }
                let mut snapshot = Snapshot::empty(genesis.params.clone());
                for allocation in &genesis.allocations {
                    snapshot.accounts.insert(
                        allocation.address.clone(),
                        Account {
                            balance: allocation.amount,
                            nonce: 0,
                        },
                    );
                }
                for validator in &genesis.validators {
                    if let Some(account) = snapshot.accounts.get_mut(&validator.address) {
                        account.balance -= validator.stake;
                    }
                    snapshot.validators.insert(
                        validator.address.clone(),
                        Validator {
                            address: validator.address.clone(),
                            public_key: validator.public_key.clone(),
                            self_stake: validator.stake,
                            pending_reward: 0,
                            jailed: false,
                            missed_blocks: 0,
                            slashed_total: 0,
                        },
                    );
                }
                let root = snapshot.state_root();
                // Timestamp genesis tetap 0 agar semua node menurunkan
                // genesis block yang identik dari konfigurasi yang sama.
                let block = Block::new(0, "0".repeat(64), 0, Vec::new(), root)
                    .map_err(StateError::Invalid)?;
                let mut state = Self {
                    db,
                    chain_id: genesis.chain_id.clone(),
                    data_dir,
                    snapshot,
                };
                state.persist_genesis(&block)?;
                Ok(state)
            }
        }
    }

    fn persist_genesis(&mut self, block: &Block) -> Result<()> {
        let write = self.db.begin_write()?;
        {
            let mut meta = write.open_table(META)?;
            meta.insert("chain_id", self.chain_id.as_str())?;
            meta.insert("latest_height", "0")?;
            let snapshot_json = serde_json::to_string(&self.snapshot)
                .map_err(|error| StateError::Storage(error.to_string()))?;
            meta.insert("snapshot_v2", snapshot_json.as_str())?;
            let mut accounts = write.open_table(ACCOUNTS)?;
            for (address, account) in &self.snapshot.accounts {
                let json = serde_json::to_string(account)
                    .map_err(|error| StateError::Storage(error.to_string()))?;
                accounts.insert(address.as_str(), json.as_str())?;
            }
            let mut blocks = write.open_table(BLOCKS)?;
            let json = serde_json::to_string(block)
                .map_err(|error| StateError::Storage(error.to_string()))?;
            blocks.insert(0u64, json.as_str())?;
            let _txs = write.open_table(TXS)?;
        }
        write.commit()?;
        Ok(())
    }

    fn persist_snapshot(&mut self) -> Result<()> {
        let write = self.db.begin_write()?;
        {
            let mut meta = write.open_table(META)?;
            let snapshot_json = serde_json::to_string(&self.snapshot)
                .map_err(|error| StateError::Storage(error.to_string()))?;
            meta.insert("snapshot_v2", snapshot_json.as_str())?;
            let mut accounts = write.open_table(ACCOUNTS)?;
            for (address, account) in &self.snapshot.accounts {
                let json = serde_json::to_string(account)
                    .map_err(|error| StateError::Storage(error.to_string()))?;
                accounts.insert(address.as_str(), json.as_str())?;
            }
        }
        write.commit()?;
        Ok(())
    }

    pub fn chain_id(&self) -> &str {
        &self.chain_id
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn params(&self) -> &ChainParams {
        &self.snapshot.params
    }

    pub fn account(&self, address: &str) -> Result<Account> {
        if !zeles_types::is_valid_address(address) {
            return invalid(format!("alamat tidak valid: {address}"));
        }
        Ok(self
            .snapshot
            .accounts
            .get(address)
            .copied()
            .unwrap_or_default())
    }

    pub fn latest_height(&self) -> Result<u64> {
        let read = self.db.begin_read()?;
        let table = read.open_table(META)?;
        let value = table
            .get("latest_height")?
            .ok_or_else(|| StateError::Storage("latest_height hilang dari meta".into()))?;
        value
            .value()
            .parse::<u64>()
            .map_err(|error| StateError::Storage(error.to_string()))
    }

    pub fn block(&self, height: u64) -> Result<Block> {
        let read = self.db.begin_read()?;
        let table = read.open_table(BLOCKS)?;
        let result = match table.get(height)? {
            Some(value) => serde_json::from_str(value.value())
                .map_err(|error| StateError::Storage(error.to_string())),
            None => Err(StateError::NotFound(format!(
                "block {height} tidak ditemukan"
            ))),
        };
        result
    }

    pub fn latest_block(&self) -> Result<Block> {
        self.block(self.latest_height()?)
    }

    pub fn tx(&self, tx_id: &str) -> Result<TxRecord> {
        let read = self.db.begin_read()?;
        let table = read.open_table(TXS)?;
        let result = match table.get(tx_id)? {
            Some(value) => serde_json::from_str(value.value())
                .map_err(|error| StateError::Storage(error.to_string())),
            None => Err(StateError::NotFound(format!(
                "transaksi {tx_id} tidak ditemukan"
            ))),
        };
        result
    }

    pub fn has_tx(&self, tx_id: &str) -> bool {
        self.tx(tx_id).is_ok()
    }

    /// Daftar validator beserta stake total, termasuk yang di-jail.
    pub fn validators(&self) -> Vec<(Validator, u128)> {
        self.snapshot
            .validators
            .values()
            .map(|validator| {
                (
                    validator.clone(),
                    self.snapshot.validator_total_stake(&validator.address),
                )
            })
            .collect()
    }

    pub fn active_validator_set(&self) -> ValidatorSet {
        self.snapshot.active_validator_set()
    }

    pub fn staking_info(&self, address: &str) -> Result<StakingInfo> {
        if !zeles_types::is_valid_address(address) {
            return invalid(format!("alamat tidak valid: {address}"));
        }
        let validator = self.snapshot.validators.get(address);
        let delegations: Vec<Delegation> = self
            .snapshot
            .delegations
            .iter()
            .filter(|d| d.delegator == address)
            .cloned()
            .collect();
        let unbonding: Vec<UnbondingEntry> = self
            .snapshot
            .unbonding
            .iter()
            .filter(|u| u.delegator == address)
            .cloned()
            .collect();
        let pending_reward = validator.map(|v| v.pending_reward).unwrap_or(0)
            + delegations.iter().map(|d| d.pending_reward).sum::<u128>();
        Ok(StakingInfo {
            address: address.to_string(),
            is_validator: validator.is_some(),
            jailed: validator.map(|v| v.jailed).unwrap_or(false),
            self_stake: validator.map(|v| v.self_stake).unwrap_or(0),
            total_stake_as_validator: self.snapshot.validator_total_stake(address),
            delegations,
            unbonding,
            pending_reward,
        })
    }
}

type Simulation = (Snapshot, Vec<TransferTx>, Vec<(String, String)>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeeMode {
    /// Fase 1 single-node: seluruh fee dibakar.
    BurnAll,
    /// Fase 2 consensus: draft 80% reward, 20% burn.
    RewardSplit,
}

/// Hasil membangun block kandidat dari mempool.
#[derive(Debug)]
pub struct BuiltBlock {
    pub block: Block,
    pub included_tx_ids: Vec<String>,
    pub rejected: Vec<(String, String)>,
}

impl State {
    #[allow(clippy::too_many_arguments)]
    fn simulate(
        &self,
        transactions: &[TransferTx],
        evidence: &[DoubleSignEvidence],
        proposer: Option<&str>,
        round: u64,
        timestamp_unix: u64,
        fee_mode: FeeMode,
        strict: bool,
    ) -> Result<Simulation> {
        let mut snapshot = self.snapshot.clone();
        let mut rejected: Vec<(String, String)> = Vec::new();

        // Downtime: proposer round-round sebelumnya pada height ini yang
        // gagal menghasilkan block final dihitung melewatkan block.
        if let Some(proposer) = proposer {
            let height = self.latest_height()? + 1;
            let set_before = snapshot.active_validator_set();
            for missed_round in 0..round {
                if let Some(missed) = set_before.proposer_for(&self.chain_id, height, missed_round)
                {
                    if missed != proposer {
                        if let Some(validator) = snapshot.validators.get_mut(&missed) {
                            validator.missed_blocks += 1;
                            if validator.missed_blocks >= snapshot.params.downtime_jail_threshold {
                                validator.jailed = true;
                            }
                        }
                    }
                }
            }
            if let Some(validator) = snapshot.validators.get_mut(proposer) {
                validator.missed_blocks = 0;
            }
        }

        // Unbonding yang sudah matang dikembalikan ke saldo likuid.
        let mut still_unbonding = Vec::new();
        for entry in snapshot.unbonding.drain(..) {
            if entry.release_unix <= timestamp_unix {
                let account = snapshot
                    .accounts
                    .entry(entry.delegator.clone())
                    .or_default();
                account.balance = account
                    .balance
                    .checked_add(entry.amount)
                    .ok_or_else(|| StateError::Invalid("saldo unbonding overflow".into()))?;
            } else {
                still_unbonding.push(entry);
            }
        }
        snapshot.unbonding = still_unbonding;

        // Bukti double-sign diterapkan sebelum transaksi.
        for item in evidence {
            match apply_evidence(&mut snapshot, &self.chain_id, item) {
                Ok(()) => {}
                Err(error) => {
                    if strict {
                        return Err(error);
                    }
                    rejected.push((item.evidence_id(), error.to_string()));
                }
            }
        }

        let mut included = Vec::new();
        let mut total_fees: u128 = 0;
        for tx in transactions {
            match apply_tx(&mut snapshot, &self.chain_id, tx, timestamp_unix) {
                Ok(fee) => {
                    total_fees += fee;
                    included.push(tx.clone());
                }
                Err(error) => {
                    if strict {
                        return Err(error);
                    }
                    let id = tx.tx_id().unwrap_or_else(|_| "unknown".to_string());
                    rejected.push((id, error.to_string()));
                }
            }
        }

        snapshot.total_fees += total_fees;
        match fee_mode {
            FeeMode::BurnAll => {
                snapshot.burned += total_fees;
            }
            FeeMode::RewardSplit => {
                distribute_fees(&mut snapshot, total_fees);
            }
        }
        Ok((snapshot, included, rejected))
    }

    /// Membangun block kandidat consensus dari transaksi mempool.
    ///
    /// Urutan transaksi deterministik menurut tx_id. Transaksi tidak valid
    /// dilewati dan dilaporkan di `rejected`, bukan menggagalkan block.
    pub fn build_candidate(
        &self,
        mut transactions: Vec<TransferTx>,
        evidence: Vec<DoubleSignEvidence>,
        proposer: &str,
        round: u64,
        timestamp_unix: u64,
    ) -> Result<BuiltBlock> {
        transactions.sort_by_key(|tx| tx.tx_id().unwrap_or_default());
        transactions.dedup_by(|a, b| a.tx_id().ok() == b.tx_id().ok());
        transactions.truncate(zeles_types::DRAFT_MAX_TXS_PER_BLOCK);
        let prev = self.latest_block()?;
        let (snapshot, included, rejected) = self.simulate(
            &transactions,
            &evidence,
            Some(proposer),
            round,
            timestamp_unix,
            FeeMode::RewardSplit,
            false,
        )?;
        // Hanya bukti yang benar-benar diterapkan yang masuk block.
        let applied_evidence: Vec<DoubleSignEvidence> = evidence
            .into_iter()
            .filter(|item| snapshot.processed_evidence.contains(&item.evidence_id()))
            .filter(|item| {
                !self
                    .snapshot
                    .processed_evidence
                    .contains(&item.evidence_id())
            })
            .collect();
        let block = Block::new_consensus(
            prev.height + 1,
            prev.hash.clone(),
            timestamp_unix,
            included.clone(),
            snapshot.state_root(),
            proposer.to_string(),
            round,
            applied_evidence,
        )
        .map_err(StateError::Invalid)?;
        Ok(BuiltBlock {
            included_tx_ids: block.tx_ids.clone(),
            block,
            rejected,
        })
    }

    /// Memvalidasi block kandidat/final terhadap state saat ini dan
    /// mengembalikan snapshot hasil simulasinya.
    pub fn preview_block(&self, block: &Block) -> Result<Snapshot> {
        let prev = self.latest_block()?;
        if block.height != prev.height + 1 {
            return invalid(format!(
                "height block {} tidak mengikuti height terakhir {}",
                block.height, prev.height
            ));
        }
        if block.prev_hash != prev.hash {
            return invalid("prev_hash block tidak cocok dengan block terakhir");
        }
        if block.hash != block.compute_hash() {
            return invalid("hash block tidak cocok dengan isinya");
        }
        if block.timestamp_unix < prev.timestamp_unix {
            return invalid("timestamp block mundur dari block sebelumnya");
        }
        let expected_ids: Vec<String> = block
            .transactions
            .iter()
            .map(|tx| tx.tx_id())
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(StateError::Invalid)?;
        if expected_ids != block.tx_ids {
            return invalid("tx_ids block tidak cocok dengan transaksinya");
        }
        let mut sorted = expected_ids.clone();
        sorted.sort();
        if block.proposer.is_some() && sorted != expected_ids {
            return invalid("urutan transaksi block tidak deterministik menurut tx_id");
        }
        if let Some(proposer) = &block.proposer {
            let set = self.active_validator_set();
            if !set.is_validator(proposer) {
                return invalid(format!("proposer {proposer} bukan validator aktif"));
            }
            let expected = set.proposer_for(&self.chain_id, block.height, block.round);
            if expected.as_deref() != Some(proposer.as_str()) {
                return invalid(format!(
                    "proposer {proposer} bukan proposer terpilih untuk height {} round {}",
                    block.height, block.round
                ));
            }
        }
        let fee_mode = if block.proposer.is_some() {
            FeeMode::RewardSplit
        } else {
            FeeMode::BurnAll
        };
        let (snapshot, included, _) = self.simulate(
            &block.transactions,
            &block.evidence,
            block.proposer.as_deref(),
            block.round,
            block.timestamp_unix,
            fee_mode,
            true,
        )?;
        if included.len() != block.transactions.len() {
            return invalid("block berisi transaksi tidak valid");
        }
        if snapshot.state_root() != block.state_root {
            return invalid("state_root block tidak cocok dengan hasil eksekusi");
        }
        Ok(snapshot)
    }

    /// Menerapkan block yang sudah final (atau block single-node Fase 1).
    ///
    /// Idempoten untuk block yang sama persis dengan yang sudah tersimpan.
    pub fn apply_final_block(&mut self, block: &Block) -> Result<()> {
        if block.height <= self.latest_height()? {
            let existing = self.block(block.height)?;
            if existing.hash == block.hash {
                return Ok(());
            }
            return invalid(format!(
                "block {} yang berbeda sudah final di node ini",
                block.height
            ));
        }
        let snapshot = self.preview_block(block)?;
        let write = self.db.begin_write()?;
        {
            let mut meta = write.open_table(META)?;
            meta.insert("latest_height", block.height.to_string().as_str())?;
            let snapshot_json = serde_json::to_string(&snapshot)
                .map_err(|error| StateError::Storage(error.to_string()))?;
            meta.insert("snapshot_v2", snapshot_json.as_str())?;
            let mut accounts = write.open_table(ACCOUNTS)?;
            for (address, account) in &snapshot.accounts {
                let json = serde_json::to_string(account)
                    .map_err(|error| StateError::Storage(error.to_string()))?;
                accounts.insert(address.as_str(), json.as_str())?;
            }
            let mut blocks = write.open_table(BLOCKS)?;
            let json = serde_json::to_string(block)
                .map_err(|error| StateError::Storage(error.to_string()))?;
            blocks.insert(block.height, json.as_str())?;
            let mut txs = write.open_table(TXS)?;
            for tx in &block.transactions {
                let tx_id = tx.tx_id().map_err(StateError::Invalid)?;
                let record = TxRecord {
                    tx: tx.clone(),
                    height: block.height,
                    block_hash: block.hash.clone(),
                };
                let json = serde_json::to_string(&record)
                    .map_err(|error| StateError::Storage(error.to_string()))?;
                txs.insert(tx_id.as_str(), json.as_str())?;
            }
        }
        write.commit()?;
        self.snapshot = snapshot;
        Ok(())
    }

    /// Fase 1: memvalidasi dan menerapkan satu transaksi sebagai block baru.
    /// Fee dibakar. Dipakai mode single-node agar demo Fase 1 tetap sama.
    pub fn apply_transfer(&mut self, tx: &TransferTx) -> Result<Block> {
        let prev = self.latest_block()?;
        let timestamp = now_unix().max(prev.timestamp_unix);
        let (snapshot, included, _) = self.simulate(
            std::slice::from_ref(tx),
            &[],
            None,
            0,
            timestamp,
            FeeMode::BurnAll,
            true,
        )?;
        debug_assert_eq!(included.len(), 1);
        let block = Block::new(
            prev.height + 1,
            prev.hash.clone(),
            timestamp,
            vec![tx.clone()],
            snapshot.state_root(),
        )
        .map_err(StateError::Invalid)?;
        self.apply_final_block(&block)?;
        Ok(block)
    }

    /// Memvalidasi transaksi terhadap state saat ini tanpa menerapkannya
    /// (untuk mempool). Nonce masa depan diterima agar transaksi berurutan
    /// dari akun yang sama dapat mengantre.
    pub fn validate_tx_for_mempool(&self, tx: &TransferTx) -> Result<()> {
        if tx.chain_id != self.chain_id {
            return invalid(format!(
                "chain_id transaksi {} tidak cocok dengan chain {}",
                tx.chain_id, self.chain_id
            ));
        }
        zeles_crypto::verify_tx(tx).map_err(|error| StateError::Invalid(error.to_string()))?;
        let account = self.account(&tx.from)?;
        if tx.nonce < account.nonce {
            return invalid(format!(
                "nonce {} sudah lewat, akun mengharapkan {}",
                tx.nonce, account.nonce
            ));
        }
        if self.has_tx(&tx.tx_id().map_err(StateError::Invalid)?) {
            return invalid("transaksi sudah final");
        }
        Ok(())
    }
}

fn apply_evidence(
    snapshot: &mut Snapshot,
    chain_id: &str,
    evidence: &DoubleSignEvidence,
) -> Result<()> {
    if evidence.vote_a.chain_id != chain_id {
        return invalid("bukti double-sign untuk chain lain");
    }
    zeles_crypto::verify_double_sign_evidence(evidence)
        .map_err(|error| StateError::Invalid(error.to_string()))?;
    let evidence_id = evidence.evidence_id();
    if snapshot.processed_evidence.contains(&evidence_id) {
        return invalid("bukti double-sign sudah diproses");
    }
    let address = evidence.vote_a.validator.clone();
    let validator = snapshot
        .validators
        .get(&address)
        .ok_or_else(|| StateError::Invalid(format!("{address} bukan validator")))?;
    if validator.public_key != evidence.vote_a.public_key {
        return invalid("public_key bukti tidak cocok dengan validator");
    }
    let slash_bps = snapshot.params.double_sign_slash_bps as u128;
    let mut slashed: u128 = 0;
    if let Some(validator) = snapshot.validators.get_mut(&address) {
        let cut = validator.self_stake * slash_bps / 10_000;
        validator.self_stake -= cut;
        validator.slashed_total += cut;
        validator.jailed = true;
        slashed += cut;
    }
    for delegation in snapshot
        .delegations
        .iter_mut()
        .filter(|d| d.validator == address)
    {
        let cut = delegation.amount * slash_bps / 10_000;
        delegation.amount -= cut;
        slashed += cut;
    }
    snapshot.burned += slashed;
    snapshot.processed_evidence.insert(evidence_id);
    Ok(())
}

fn apply_tx(
    snapshot: &mut Snapshot,
    chain_id: &str,
    tx: &TransferTx,
    timestamp_unix: u64,
) -> Result<u128> {
    if tx.chain_id != chain_id {
        return invalid(format!(
            "chain_id transaksi {} tidak cocok dengan chain {}",
            tx.chain_id, chain_id
        ));
    }
    zeles_crypto::verify_tx(tx).map_err(|error| StateError::Invalid(error.to_string()))?;
    let sender = snapshot.accounts.get(&tx.from).copied().unwrap_or_default();
    if tx.nonce != sender.nonce {
        return invalid(format!(
            "nonce salah: transaksi memakai {}, akun mengharapkan {}",
            tx.nonce, sender.nonce
        ));
    }

    let debit = |snapshot: &mut Snapshot, amount: u128| -> Result<()> {
        let account = snapshot.accounts.entry(tx.from.clone()).or_default();
        if account.balance < amount {
            return invalid(format!(
                "saldo tidak cukup: punya {} base unit, butuh {} base unit",
                account.balance, amount
            ));
        }
        account.balance -= amount;
        Ok(())
    };

    match tx.kind {
        TxKind::Transfer => {
            if tx.amount == 0 {
                return invalid("jumlah transfer harus lebih dari 0");
            }
            let total = tx
                .amount
                .checked_add(tx.fee)
                .ok_or_else(|| StateError::Invalid("amount + fee overflow".into()))?;
            debit(snapshot, total)?;
            let recipient = snapshot.accounts.entry(tx.to.clone()).or_default();
            recipient.balance = recipient
                .balance
                .checked_add(tx.amount)
                .ok_or_else(|| StateError::Invalid("saldo penerima overflow".into()))?;
        }
        TxKind::Delegate => {
            if tx.amount == 0 {
                return invalid("jumlah delegasi harus lebih dari 0");
            }
            let validator = snapshot
                .validators
                .get(&tx.to)
                .ok_or_else(|| StateError::Invalid(format!("{} bukan validator", tx.to)))?;
            if validator.jailed {
                return invalid(format!("validator {} sedang di-jail", tx.to));
            }
            let total = tx
                .amount
                .checked_add(tx.fee)
                .ok_or_else(|| StateError::Invalid("amount + fee overflow".into()))?;
            debit(snapshot, total)?;
            if let Some(delegation) = snapshot
                .delegations
                .iter_mut()
                .find(|d| d.delegator == tx.from && d.validator == tx.to)
            {
                delegation.amount += tx.amount;
            } else {
                snapshot.delegations.push(Delegation {
                    delegator: tx.from.clone(),
                    validator: tx.to.clone(),
                    amount: tx.amount,
                    pending_reward: 0,
                });
            }
        }
        TxKind::Undelegate => {
            if tx.amount == 0 {
                return invalid("jumlah undelegate harus lebih dari 0");
            }
            let index = snapshot
                .delegations
                .iter()
                .position(|d| d.delegator == tx.from && d.validator == tx.to)
                .ok_or_else(|| {
                    StateError::Invalid(format!("tidak ada delegasi ke validator {}", tx.to))
                })?;
            if snapshot.delegations[index].amount < tx.amount {
                return invalid(format!(
                    "delegasi tidak cukup: punya {} base unit, undelegate {} base unit",
                    snapshot.delegations[index].amount, tx.amount
                ));
            }
            debit(snapshot, tx.fee)?;
            snapshot.delegations[index].amount -= tx.amount;
            snapshot.unbonding.push(UnbondingEntry {
                delegator: tx.from.clone(),
                validator: tx.to.clone(),
                amount: tx.amount,
                release_unix: timestamp_unix + snapshot.params.unbonding_secs,
            });
        }
        TxKind::ClaimReward => {
            if tx.amount != 0 {
                return invalid("claim reward tidak membawa amount");
            }
            let mut pending: u128 = 0;
            if tx.from == tx.to {
                if let Some(validator) = snapshot.validators.get_mut(&tx.to) {
                    pending += validator.pending_reward;
                    validator.pending_reward = 0;
                }
            }
            if let Some(delegation) = snapshot
                .delegations
                .iter_mut()
                .find(|d| d.delegator == tx.from && d.validator == tx.to)
            {
                pending += delegation.pending_reward;
                delegation.pending_reward = 0;
            }
            if pending == 0 {
                return invalid("tidak ada reward yang dapat di-claim");
            }
            let account = snapshot.accounts.entry(tx.from.clone()).or_default();
            let available = account.balance + pending;
            if available < tx.fee {
                return invalid("saldo + reward tidak cukup untuk fee");
            }
            account.balance = available - tx.fee;
        }
    }

    let account = snapshot.accounts.entry(tx.from.clone()).or_default();
    account.nonce += 1;
    Ok(tx.fee)
}

fn distribute_fees(snapshot: &mut Snapshot, total_fees: u128) {
    if total_fees == 0 {
        return;
    }
    let reward_pool = total_fees * snapshot.params.fee_reward_bps as u128 / 10_000;
    let burn = total_fees - reward_pool;
    snapshot.burned += burn;
    if reward_pool == 0 {
        return;
    }
    let active: Vec<String> = snapshot
        .validators
        .values()
        .filter(|validator| !validator.jailed)
        .map(|validator| validator.address.clone())
        .collect();
    let total_stake: u128 = active
        .iter()
        .map(|address| snapshot.validator_total_stake(address))
        .sum();
    if total_stake == 0 {
        snapshot.burned += reward_pool;
        return;
    }
    let mut distributed: u128 = 0;
    for address in &active {
        let validator_stake = snapshot.validator_total_stake(address);
        let validator_share = proportional(reward_pool, validator_stake, total_stake);
        if validator_share == 0 || validator_stake == 0 {
            continue;
        }
        let self_stake = snapshot
            .validators
            .get(address)
            .map(|v| v.self_stake)
            .unwrap_or(0);
        let self_share = proportional(validator_share, self_stake, validator_stake);
        if let Some(validator) = snapshot.validators.get_mut(address) {
            validator.pending_reward += self_share;
        }
        distributed += self_share;
        let delegation_indexes: Vec<usize> = snapshot
            .delegations
            .iter()
            .enumerate()
            .filter(|(_, d)| &d.validator == address && d.amount > 0)
            .map(|(index, _)| index)
            .collect();
        for index in delegation_indexes {
            let amount = snapshot.delegations[index].amount;
            let share = proportional(validator_share, amount, validator_stake);
            snapshot.delegations[index].pending_reward += share;
            distributed += share;
        }
    }
    snapshot.reward_reserve += reward_pool - distributed;
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeles_crypto::KeypairZeles;
    use zeles_types::{
        ChainParams, GenesisAllocation, GenesisValidator, Vote, VoteKind, DRAFT_TESTNET_CHAIN_ID,
        DRAFT_TOTAL_SUPPLY_BASE_UNITS,
    };

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("zeles-state-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn funded_state(name: &str) -> (PathBuf, State, KeypairZeles, KeypairZeles) {
        // Seed uji publik. TEST ONLY — jangan pernah dipakai untuk dana nyata.
        let sender = KeypairZeles::from_seed([0x07; 32]);
        let recipient = KeypairZeles::from_seed([0x09; 32]);
        let dir = temp_dir(name);
        let genesis = GenesisConfig::dev(DRAFT_TESTNET_CHAIN_ID, sender.address());
        let state = State::open(&dir, Some(&genesis)).unwrap();
        (dir, state, sender, recipient)
    }

    fn signed_tx(
        sender: &KeypairZeles,
        recipient: &KeypairZeles,
        amount: u128,
        fee: u128,
        nonce: u64,
    ) -> TransferTx {
        let mut tx = TransferTx::unsigned(
            DRAFT_TESTNET_CHAIN_ID,
            sender.address(),
            recipient.address(),
            amount,
            fee,
            nonce,
        );
        sender.sign_transfer(&mut tx).unwrap();
        tx
    }

    #[test]
    fn genesis_funds_and_transfer_moves_balance() {
        let (dir, mut state, sender, recipient) = funded_state("transfer");
        assert_eq!(
            state.account(sender.address()).unwrap().balance,
            DRAFT_TOTAL_SUPPLY_BASE_UNITS
        );
        let tx = signed_tx(&sender, &recipient, 1_500, 10, 0);
        let block = state.apply_transfer(&tx).unwrap();
        assert_eq!(block.height, 1);
        assert_eq!(
            state.account(sender.address()).unwrap(),
            Account {
                balance: DRAFT_TOTAL_SUPPLY_BASE_UNITS - 1_510,
                nonce: 1
            }
        );
        assert_eq!(state.account(recipient.address()).unwrap().balance, 1_500);
        assert_eq!(state.tx(&tx.tx_id().unwrap()).unwrap().height, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restart_preserves_state() {
        let (dir, mut state, sender, recipient) = funded_state("restart");
        let tx = signed_tx(&sender, &recipient, 42, 1, 0);
        state.apply_transfer(&tx).unwrap();
        drop(state);
        let reopened = State::open(&dir, None).unwrap();
        assert_eq!(reopened.latest_height().unwrap(), 1);
        assert_eq!(reopened.account(recipient.address()).unwrap().balance, 42);
        assert_eq!(reopened.account(sender.address()).unwrap().nonce, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_wrong_nonce_insufficient_and_bad_signature() {
        let (dir, mut state, sender, recipient) = funded_state("rejects");
        let wrong_nonce = signed_tx(&sender, &recipient, 1, 0, 5);
        assert!(state.apply_transfer(&wrong_nonce).is_err());
        let too_much = signed_tx(&sender, &recipient, DRAFT_TOTAL_SUPPLY_BASE_UNITS + 1, 0, 0);
        assert!(state.apply_transfer(&too_much).is_err());
        let mut bad_sig = signed_tx(&sender, &recipient, 1, 0, 0);
        let mut chars: Vec<char> = bad_sig.signature.chars().collect();
        chars[10] = if chars[10] == '0' { '1' } else { '0' };
        bad_sig.signature = chars.into_iter().collect();
        assert!(state.apply_transfer(&bad_sig).is_err());
        assert_eq!(state.latest_height().unwrap(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_bad_genesis_total() {
        let sender = KeypairZeles::from_seed([0x07; 32]);
        let dir = temp_dir("bad-genesis");
        let genesis = GenesisConfig {
            chain_id: DRAFT_TESTNET_CHAIN_ID.into(),
            allocations: vec![GenesisAllocation {
                address: sender.address().to_string(),
                amount: 1,
            }],
            validators: Vec::new(),
            params: ChainParams::default(),
        };
        assert!(State::open(&dir, Some(&genesis)).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    struct Phase2Fixture {
        dir: PathBuf,
        state: State,
        validators: Vec<KeypairZeles>,
        user: KeypairZeles,
        other: KeypairZeles,
    }

    fn phase2_state(name: &str) -> Phase2Fixture {
        // Seed uji publik. TEST ONLY — jangan pernah dipakai untuk dana nyata.
        let validators: Vec<KeypairZeles> = [0x21u8, 0x22, 0x23, 0x24]
            .iter()
            .map(|seed| KeypairZeles::from_seed([*seed; 32]))
            .collect();
        let user = KeypairZeles::from_seed([0x31; 32]);
        let other = KeypairZeles::from_seed([0x32; 32]);
        let validator_alloc = 10_000_000_000_000u128; // 10.000 ZEL
        let validator_stake = 5_000_000_000_000u128; // 5.000 ZEL
        let mut allocations: Vec<GenesisAllocation> = validators
            .iter()
            .map(|v| GenesisAllocation {
                address: v.address().to_string(),
                amount: validator_alloc,
            })
            .collect();
        allocations.push(GenesisAllocation {
            address: user.address().to_string(),
            amount: DRAFT_TOTAL_SUPPLY_BASE_UNITS - validator_alloc * 4,
        });
        let genesis = GenesisConfig {
            chain_id: DRAFT_TESTNET_CHAIN_ID.into(),
            allocations,
            validators: validators
                .iter()
                .map(|v| GenesisValidator {
                    address: v.address().to_string(),
                    public_key: v.public_key_hex(),
                    stake: validator_stake,
                })
                .collect(),
            params: ChainParams {
                unbonding_secs: 2,
                ..ChainParams::default()
            },
        };
        let dir = temp_dir(name);
        let state = State::open(&dir, Some(&genesis)).unwrap();
        Phase2Fixture {
            dir,
            state,
            validators,
            user,
            other,
        }
    }

    fn proposer(fixture: &Phase2Fixture, round: u64) -> String {
        let height = fixture.state.latest_height().unwrap() + 1;
        fixture
            .state
            .active_validator_set()
            .proposer_for(DRAFT_TESTNET_CHAIN_ID, height, round)
            .unwrap()
    }

    fn apply_candidate(
        fixture: &mut Phase2Fixture,
        txs: Vec<TransferTx>,
        evidence: Vec<DoubleSignEvidence>,
        round: u64,
        timestamp: u64,
    ) -> Block {
        let proposer = proposer(fixture, round);
        let built = fixture
            .state
            .build_candidate(txs, evidence, &proposer, round, timestamp)
            .unwrap();
        let block = built.block.clone();
        fixture.state.apply_final_block(&block).unwrap();
        block
    }

    #[test]
    fn delegate_reward_claim_undelegate_accounting() {
        let mut fixture = phase2_state("staking");
        let validator = fixture.validators[0].address().to_string();
        let base_time = fixture.state.latest_block().unwrap().timestamp_unix + 10;

        // Delegate 1.000 ZEL dari user ke validator 0.
        let mut delegate = TransferTx::unsigned_kind(
            TxKind::Delegate,
            DRAFT_TESTNET_CHAIN_ID,
            fixture.user.address(),
            validator.clone(),
            1_000_000_000_000,
            1_000_000,
            0,
        );
        fixture.user.sign_tx(&mut delegate).unwrap();
        apply_candidate(&mut fixture, vec![delegate], vec![], 0, base_time);
        let info = fixture.state.staking_info(fixture.user.address()).unwrap();
        assert_eq!(info.delegations[0].amount, 1_000_000_000_000);
        assert_eq!(
            fixture.state.snapshot().validator_total_stake(&validator),
            6_000_000_000_000
        );

        // Transfer berfee besar: 80% fee jadi reward, 20% burn.
        let burned_before = fixture.state.snapshot().burned;
        let tx = signed_tx(&fixture.user, &fixture.other, 1_000, 100_000_000, 1);
        apply_candidate(&mut fixture, vec![tx], vec![], 0, base_time + 1);
        let info = fixture.state.staking_info(fixture.user.address()).unwrap();
        assert!(info.pending_reward > 0, "delegator harus dapat reward");
        assert_eq!(
            fixture.state.snapshot().burned - burned_before,
            20_000_000,
            "20% fee harus dibakar"
        );
        // Supply tidak pernah bertambah: terakuntansi + burned = genesis.
        assert_eq!(
            fixture.state.snapshot().total_accounted() + fixture.state.snapshot().burned,
            DRAFT_TOTAL_SUPPLY_BASE_UNITS
        );

        // Claim reward ke saldo.
        let balance_before = fixture
            .state
            .account(fixture.user.address())
            .unwrap()
            .balance;
        let mut claim = TransferTx::unsigned_kind(
            TxKind::ClaimReward,
            DRAFT_TESTNET_CHAIN_ID,
            fixture.user.address(),
            validator.clone(),
            0,
            0,
            2,
        );
        fixture.user.sign_tx(&mut claim).unwrap();
        apply_candidate(&mut fixture, vec![claim], vec![], 0, base_time + 2);
        let balance_after = fixture
            .state
            .account(fixture.user.address())
            .unwrap()
            .balance;
        assert_eq!(balance_after - balance_before, info.pending_reward);

        // Undelegate sebagian, lalu tunggu unbonding matang di block berikut.
        let mut undelegate = TransferTx::unsigned_kind(
            TxKind::Undelegate,
            DRAFT_TESTNET_CHAIN_ID,
            fixture.user.address(),
            validator.clone(),
            400_000_000_000,
            0,
            3,
        );
        fixture.user.sign_tx(&mut undelegate).unwrap();
        apply_candidate(&mut fixture, vec![undelegate], vec![], 0, base_time + 3);
        let info = fixture.state.staking_info(fixture.user.address()).unwrap();
        assert_eq!(info.unbonding.len(), 1);
        assert_eq!(info.delegations[0].amount, 600_000_000_000);
        let balance_before = fixture
            .state
            .account(fixture.user.address())
            .unwrap()
            .balance;
        // Block kosong setelah release (unbonding dev 2 detik).
        apply_candidate(&mut fixture, vec![], vec![], 0, base_time + 10);
        let info = fixture.state.staking_info(fixture.user.address()).unwrap();
        assert!(info.unbonding.is_empty());
        assert_eq!(
            fixture
                .state
                .account(fixture.user.address())
                .unwrap()
                .balance
                - balance_before,
            400_000_000_000
        );
        assert_eq!(
            fixture.state.snapshot().total_accounted() + fixture.state.snapshot().burned,
            DRAFT_TOTAL_SUPPLY_BASE_UNITS
        );
        let _ = std::fs::remove_dir_all(&fixture.dir);
    }

    #[test]
    fn double_sign_slashes_and_jails() {
        let mut fixture = phase2_state("slash");
        let bad = fixture.validators[1].address().to_string();
        let bad_key = KeypairZeles::from_seed([0x22; 32]);
        let make_vote = |hash: &str| {
            let mut vote = Vote::unsigned(
                DRAFT_TESTNET_CHAIN_ID,
                1,
                0,
                VoteKind::Prevote,
                hash,
                bad.clone(),
            );
            bad_key.sign_vote(&mut vote).unwrap();
            vote
        };
        let evidence = DoubleSignEvidence {
            vote_a: make_vote(&"aa".repeat(32)),
            vote_b: make_vote(&"bb".repeat(32)),
        };
        // Bukti palsu (block sama) ditolak saat preview block.
        let fake = DoubleSignEvidence {
            vote_a: make_vote(&"aa".repeat(32)),
            vote_b: make_vote(&"aa".repeat(32)),
        };
        let proposer_addr = proposer(&fixture, 0);
        let built = fixture
            .state
            .build_candidate(vec![], vec![fake], &proposer_addr, 0, 1_900_000_000)
            .unwrap();
        assert!(built.block.evidence.is_empty());
        assert_eq!(built.rejected.len(), 1);

        let stake_before = fixture.state.snapshot().validator_total_stake(&bad);
        apply_candidate(&mut fixture, vec![], vec![evidence], 0, 1_900_000_001);
        let info = fixture.state.staking_info(&bad).unwrap();
        assert!(info.jailed);
        // Slash draft 5% dari stake.
        assert_eq!(
            stake_before - fixture.state.snapshot().validator_total_stake(&bad),
            stake_before * 500 / 10_000
        );
        assert!(!fixture.state.active_validator_set().is_validator(&bad));
        assert_eq!(
            fixture.state.snapshot().total_accounted() + fixture.state.snapshot().burned,
            DRAFT_TOTAL_SUPPLY_BASE_UNITS
        );
        let _ = std::fs::remove_dir_all(&fixture.dir);
    }

    #[test]
    fn downtime_jails_after_threshold() {
        let mut fixture = phase2_state("downtime");
        // Turunkan threshold lewat genesis tidak bisa setelah init; pakai
        // round besar: proposer round 0..N-1 yang bukan proposer final
        // dihitung missed. Dengan threshold default 10 dan round 40,
        // setidaknya satu validator melewati threshold.
        apply_candidate(&mut fixture, vec![], vec![], 40, 1_900_000_000);
        let jailed = fixture
            .state
            .validators()
            .iter()
            .filter(|(validator, _)| validator.jailed)
            .count();
        assert!(jailed >= 1, "validator yang sering absen harus di-jail");
        let _ = std::fs::remove_dir_all(&fixture.dir);
    }

    #[test]
    fn multi_tx_block_and_restart() {
        let mut fixture = phase2_state("multi");
        let tx1 = signed_tx(&fixture.user, &fixture.other, 100, 10, 0);
        let tx2 = signed_tx(&fixture.user, &fixture.other, 200, 10, 1);
        let block = apply_candidate(&mut fixture, vec![tx2, tx1], vec![], 0, 1_900_000_000);
        assert_eq!(block.transactions.len(), 2);
        assert_eq!(
            fixture
                .state
                .account(fixture.other.address())
                .unwrap()
                .balance,
            300
        );
        let dir = fixture.dir.clone();
        drop(fixture.state);
        let reopened = State::open(&dir, None).unwrap();
        assert_eq!(reopened.latest_height().unwrap(), 1);
        assert_eq!(reopened.validators().len(), 4);
        assert_eq!(reopened.active_validator_set().validators.len(), 4);
        let _ = std::fs::remove_dir_all(dir);
    }
}
