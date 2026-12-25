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
//! Fase 3: contract WASM immutable dengan storage terisolasi per contract
//! di snapshot yang sama; eksekusi lewat `zeles-runtime` (fuel/gas
//! metering). Transaksi contract yang gagal tetap final (nonce + fee gas
//! terpakai terpotong) tetapi state contract di-rollback atomik.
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
use zeles_runtime::{EntryPoint, ExecutionContext};
use zeles_types::{
    contract_address, contract_code_hash, hex_decode, hex_encode, sha3_256, Account, Block,
    ChainParams, ContractInfo, Delegation, DoubleSignEvidence, GenesisConfig, JailReason,
    TransferTx, TxKind, TxOutcome, UnbondingEntry, Validator, DRAFT_CONTRACT_BASE_FEE_BASE_UNITS,
    DRAFT_GAS_PRICE_BASE_UNITS, DRAFT_MAX_CONTRACT_IO_BYTES, DRAFT_MAX_GAS_PER_BLOCK,
    DRAFT_MAX_GAS_PER_TX, DRAFT_STORAGE_DEPOSIT_PER_CODE_BYTE, STATE_ROOT_DOMAIN,
};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Nama file database di dalam data directory node.
pub const DB_FILE_NAME: &str = "zeles.redb";

const META: TableDefinition<&str, &str> = TableDefinition::new("meta");
const ACCOUNTS: TableDefinition<&str, &str> = TableDefinition::new("accounts");
const BLOCKS: TableDefinition<u64, &str> = TableDefinition::new("blocks");
const TXS: TableDefinition<&str, &str> = TableDefinition::new("txs");
/// Indeks urutan transaksi: kunci `{height:020}:{idx:06}` -> tx_id.
/// Tanpa indeks ini `/txs` dan riwayat alamat memindai seluruh block
/// (10 ribu+ block = detik-detik scan sambil memegang mutex state).
const TX_ORDER: TableDefinition<&str, &str> = TableDefinition::new("tx_order");
/// Indeks per alamat: kunci `{address}:{height:020}:{idx:06}` -> tx_id.
const ADDR_TX: TableDefinition<&str, &str> = TableDefinition::new("addr_tx");

fn tx_order_key(height: u64, idx: usize) -> String {
    format!("{height:020}:{idx:06}")
}

fn addr_tx_key(address: &str, height: u64, idx: usize) -> String {
    format!("{address}:{height:020}:{idx:06}")
}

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
    /// Hasil eksekusi untuk transaksi contract (Fase 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<TxOutcome>,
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
    /// Contract WASM immutable (Fase 3), key alamat contract.
    #[serde(default)]
    pub contracts: BTreeMap<String, ContractInfo>,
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
            contracts: BTreeMap::new(),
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
        // Saldo contract ada di accounts; storage deposit terkunci terpisah.
        let storage_deposits: u128 = self.contracts.values().map(|c| c.storage_deposit).sum();
        liquid
            + self_stake
            + validator_rewards
            + delegated
            + delegation_rewards
            + unbonding
            + storage_deposits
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
            // Field jail v2 hanya ikut root bila tercatat, agar state root
            // snapshot lama (jailed tanpa alasan/until) tidak berubah.
            if validator.jail_reason.is_some() || validator.jailed_until_height.is_some() {
                parts.extend_from_slice(b"jail-v2");
                parts.extend_from_slice(
                    validator
                        .jail_reason
                        .map(|r| r.as_str())
                        .unwrap_or("")
                        .as_bytes(),
                );
                parts.push(0);
                parts.extend_from_slice(&validator.jailed_until_height.unwrap_or(0).to_le_bytes());
            }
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
        for contract in self.contracts.values() {
            parts.extend_from_slice(b"contract");
            parts.extend_from_slice(contract.address.as_bytes());
            parts.extend_from_slice(contract.code_hash.as_bytes());
            parts.extend_from_slice(contract.deployer.as_bytes());
            parts.extend_from_slice(&contract.created_height.to_le_bytes());
            parts.extend_from_slice(&contract.storage_deposit.to_le_bytes());
            for (key, value) in &contract.storage {
                parts.extend_from_slice(key.as_bytes());
                parts.push(0);
                parts.extend_from_slice(value.as_bytes());
                parts.push(0);
            }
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
    /// Alasan jail ("downtime"/"double_sign"); None bila tidak jailed
    /// atau jail lama tanpa catatan alasan (diperlakukan downtime).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jail_reason: Option<JailReason>,
    /// Height paling awal unjail dapat masuk block (jail downtime).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jailed_until_height: Option<u64>,
    /// Jail permanen double-sign: unjail tidak akan pernah diterima.
    #[serde(default)]
    pub jail_permanent: bool,
    /// Unjail dapat masuk block berikutnya (masa jail lewat, bukan
    /// permanen, self-stake cukup).
    #[serde(default)]
    pub unjail_eligible: bool,
    /// Self-stake minimum untuk unjail (base unit, parameter chain).
    #[serde(with = "zeles_types::u128_string", default)]
    pub min_validator_self_stake_base_units: u128,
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
                state.ensure_tx_index()?;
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
                            jail_reason: None,
                            jailed_until_height: None,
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

    /// Membangun indeks tx sekali untuk database lama yang belum punya.
    /// Atomik dalam satu transaksi tulis; ditandai meta `tx_index_v1`.
    fn ensure_tx_index(&mut self) -> Result<()> {
        {
            let read = self.db.begin_read()?;
            if let Ok(table) = read.open_table(META) {
                if table.get("tx_index_v1")?.is_some() {
                    return Ok(());
                }
            }
        }
        let latest = self.latest_height().unwrap_or(0);
        // Kumpulkan dulu dari block (baca), baru tulis dalam satu txn.
        let mut order_entries: Vec<(String, String)> = Vec::new();
        let mut addr_entries: Vec<(String, String)> = Vec::new();
        for height in 0..=latest {
            let block = match self.block(height) {
                Ok(block) => block,
                Err(_) => continue,
            };
            for (idx, (tx_id, tx)) in block
                .tx_ids
                .iter()
                .zip(block.transactions.iter())
                .enumerate()
            {
                order_entries.push((tx_order_key(height, idx), tx_id.clone()));
                let outcome = self.tx(tx_id).ok().and_then(|record| record.outcome);
                let mut addresses = vec![tx.from.as_str(), tx.to.as_str()];
                if let Some(contract) = outcome.as_ref().and_then(|o| o.contract_address.as_deref())
                {
                    addresses.push(contract);
                }
                addresses.sort_unstable();
                addresses.dedup();
                for address in addresses {
                    addr_entries.push((addr_tx_key(address, height, idx), tx_id.clone()));
                }
            }
        }
        let write = self.db.begin_write()?;
        {
            let mut order = write.open_table(TX_ORDER)?;
            for (key, tx_id) in &order_entries {
                order.insert(key.as_str(), tx_id.as_str())?;
            }
            let mut addr = write.open_table(ADDR_TX)?;
            for (key, tx_id) in &addr_entries {
                addr.insert(key.as_str(), tx_id.as_str())?;
            }
            let mut meta = write.open_table(META)?;
            meta.insert("tx_index_v1", "done")?;
        }
        write.commit()?;
        Ok(())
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
            let _order = write.open_table(TX_ORDER)?;
            let _addr = write.open_table(ADDR_TX)?;
            meta.insert("tx_index_v1", "done")?;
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
            // Tabel accounts hanya untuk migrasi Fase 1; snapshot adalah
            // sumber kebenaran. Menulis ulang semua akun tiap block adalah
            // write amplification murni.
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

    /// Daftar block terbaru dulu, paling banyak `limit` block.
    ///
    /// `before` eksklusif: hanya block dengan height < `before` yang
    /// dikembalikan. Tanpa `before`, mulai dari block terbaru. `before`
    /// yang melebihi height terbaru diperlakukan seperti mulai dari
    /// terbaru; `before = 0` menghasilkan daftar kosong.
    pub fn blocks(&self, limit: usize, before: Option<u64>) -> Result<Vec<Block>> {
        let latest = self.latest_height()?;
        let start = match before {
            None => latest,
            Some(0) => return Ok(Vec::new()),
            Some(before) => (before - 1).min(latest),
        };
        let mut blocks = Vec::with_capacity(limit.min(100));
        let mut height = start;
        loop {
            if blocks.len() >= limit {
                break;
            }
            blocks.push(self.block(height)?);
            if height == 0 {
                break;
            }
            height -= 1;
        }
        Ok(blocks)
    }

    /// Riwayat transaksi satu alamat, terbaru dulu (height menurun; di
    /// dalam satu block urutan terbalik dari urutan masuknya).
    ///
    /// Cocok bila `tx.from == address`, `tx.to == address`, atau
    /// `outcome.contract_address == address` (mis. alamat contract hasil
    /// deploy). Mengembalikan `(total, halaman)`; `total` adalah jumlah
    /// seluruh transaksi yang cocok sebelum `offset`/`limit` diterapkan.
    ///
    /// Memakai indeks persisten per alamat (`addr_tx`).
    pub fn address_txs(
        &self,
        address: &str,
        limit: usize,
        offset: usize,
    ) -> Result<(usize, Vec<(String, TxRecord)>)> {
        if !zeles_types::is_valid_address(address) {
            return invalid(format!("alamat tidak valid: {address}"));
        }
        // Indeks per alamat: hanya entri alamat ini yang disentuh.
        let prefix = format!("{address}:");
        let upper = format!("{address};");
        let tx_ids: Vec<String> = {
            let read = self.db.begin_read()?;
            let table = read.open_table(ADDR_TX)?;
            let mut ids = Vec::new();
            for entry in table.range(prefix.as_str()..upper.as_str())? {
                let (_, tx_id) = entry?;
                ids.push(tx_id.value().to_string());
            }
            ids
        };
        let total = tx_ids.len();
        let page = tx_ids
            .into_iter()
            .rev()
            .skip(offset)
            .take(limit)
            .map(|tx_id| {
                let record = self.tx(&tx_id)?;
                Ok((tx_id, record))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((total, page))
    }

    /// Transaksi terbaru di seluruh chain, terbaru dulu.
    ///
    /// Mengembalikan `(has_more, halaman)` dari indeks urutan tx:
    /// biayanya sebanding ukuran halaman, bukan jarak ke tx terakhir.
    pub fn latest_txs(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<(bool, Vec<(String, TxRecord)>)> {
        let want = offset.saturating_add(limit).saturating_add(1);
        let tx_ids: Vec<String> = {
            let read = self.db.begin_read()?;
            let table = read.open_table(TX_ORDER)?;
            let mut ids = Vec::new();
            for entry in table.iter()?.rev() {
                if ids.len() >= want {
                    break;
                }
                let (_, tx_id) = entry?;
                ids.push(tx_id.value().to_string());
            }
            ids
        };
        let has_more = tx_ids.len() > offset.saturating_add(limit);
        let page = tx_ids
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|tx_id| {
                let record = self.tx(&tx_id)?;
                Ok((tx_id, record))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((has_more, page))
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
        let next_height = self.latest_height()? + 1;
        let min_self_stake = self.snapshot.params.min_validator_self_stake_base_units;
        Ok(StakingInfo {
            address: address.to_string(),
            is_validator: validator.is_some(),
            jailed: validator.map(|v| v.jailed).unwrap_or(false),
            jail_reason: validator.and_then(|v| v.jail_reason),
            jailed_until_height: validator.and_then(|v| v.jailed_until_height),
            jail_permanent: validator.map(|v| v.jail_permanent()).unwrap_or(false),
            unjail_eligible: validator
                .map(|v| v.unjail_eligible_at(next_height, min_self_stake))
                .unwrap_or(false),
            min_validator_self_stake_base_units: min_self_stake,
            self_stake: validator.map(|v| v.self_stake).unwrap_or(0),
            total_stake_as_validator: self.snapshot.validator_total_stake(address),
            delegations,
            unbonding,
            pending_reward,
        })
    }
}

/// Snapshot hasil simulasi, transaksi yang masuk, outcome contract yang
/// sejajar dengan transaksi masuk, dan transaksi yang ditolak.
type Simulation = (
    Snapshot,
    Vec<TransferTx>,
    Vec<Option<TxOutcome>>,
    Vec<(String, String)>,
);

struct AppliedTx {
    fee: u128,
    gas_used: u64,
    outcome: Option<TxOutcome>,
}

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
            // Satu height lambat (banyak round) hanya dihitung satu
            // missed per validator; kalau tidak, gangguan jaringan sesaat
            // bisa menjail semua validator dan menghentikan chain.
            let mut missed_once = std::collections::BTreeSet::new();
            for missed_round in 0..round {
                if let Some(missed) = set_before.proposer_for(&self.chain_id, height, missed_round)
                {
                    if missed != proposer {
                        missed_once.insert(missed);
                    }
                }
            }
            for missed in missed_once {
                if let Some(validator) = snapshot.validators.get_mut(&missed) {
                    validator.missed_blocks += 1;
                    if validator.missed_blocks >= snapshot.params.downtime_jail_threshold
                        && !validator.jailed
                    {
                        validator.jailed = true;
                        validator.jail_reason = Some(JailReason::Downtime);
                        validator.jailed_until_height =
                            Some(height + snapshot.params.downtime_jail_min_blocks);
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

        let height = self.latest_height()? + 1;
        let mut included = Vec::new();
        let mut outcomes = Vec::new();
        let mut total_fees: u128 = 0;
        let mut total_gas: u64 = 0;
        for tx in transactions {
            // Batas gas per block (draft): transaksi contract yang akan
            // melewatinya ditolak dari kandidat / menggagalkan preview.
            if tx.is_contract_tx()
                && total_gas.saturating_add(tx.gas_limit) > DRAFT_MAX_GAS_PER_BLOCK
            {
                let error = StateError::Invalid(
                    "gas transaksi melewati batas gas per block (draft)".into(),
                );
                if strict {
                    return Err(error);
                }
                let id = tx.tx_id().unwrap_or_else(|_| "unknown".to_string());
                rejected.push((id, error.to_string()));
                continue;
            }
            match apply_tx(&mut snapshot, &self.chain_id, tx, timestamp_unix, height) {
                Ok(applied) => {
                    total_fees += applied.fee;
                    total_gas += applied.gas_used;
                    included.push(tx.clone());
                    outcomes.push(applied.outcome);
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
        Ok((snapshot, included, outcomes, rejected))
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
        let (snapshot, included, _outcomes, rejected) = self.simulate(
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
        Ok(self.preview_block_with_outcomes(block)?.0)
    }

    /// Seperti `preview_block`, tetapi juga mengembalikan outcome contract
    /// per transaksi untuk dicatat di TxRecord.
    pub fn preview_block_with_outcomes(
        &self,
        block: &Block,
    ) -> Result<(Snapshot, Vec<Option<TxOutcome>>)> {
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
        let (snapshot, included, outcomes, _) = self.simulate(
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
        Ok((snapshot, outcomes))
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
        let (snapshot, outcomes) = self.preview_block_with_outcomes(block)?;
        let write = self.db.begin_write()?;
        {
            let mut meta = write.open_table(META)?;
            meta.insert("latest_height", block.height.to_string().as_str())?;
            let snapshot_json = serde_json::to_string(&snapshot)
                .map_err(|error| StateError::Storage(error.to_string()))?;
            meta.insert("snapshot_v2", snapshot_json.as_str())?;
            let mut blocks = write.open_table(BLOCKS)?;
            let json = serde_json::to_string(block)
                .map_err(|error| StateError::Storage(error.to_string()))?;
            blocks.insert(block.height, json.as_str())?;
            let mut txs = write.open_table(TXS)?;
            let mut order = write.open_table(TX_ORDER)?;
            let mut addr_index = write.open_table(ADDR_TX)?;
            for (idx, (tx, outcome)) in block.transactions.iter().zip(outcomes.iter()).enumerate() {
                let tx_id = tx.tx_id().map_err(StateError::Invalid)?;
                let record = TxRecord {
                    tx: tx.clone(),
                    height: block.height,
                    block_hash: block.hash.clone(),
                    outcome: outcome.clone(),
                };
                let json = serde_json::to_string(&record)
                    .map_err(|error| StateError::Storage(error.to_string()))?;
                txs.insert(tx_id.as_str(), json.as_str())?;
                order.insert(tx_order_key(block.height, idx).as_str(), tx_id.as_str())?;
                let mut addresses = vec![tx.from.as_str(), tx.to.as_str()];
                if let Some(contract) = outcome.as_ref().and_then(|o| o.contract_address.as_deref())
                {
                    addresses.push(contract);
                }
                addresses.sort_unstable();
                addresses.dedup();
                for address in addresses {
                    addr_index.insert(
                        addr_tx_key(address, block.height, idx).as_str(),
                        tx_id.as_str(),
                    )?;
                }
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
        let (snapshot, included, _outcomes, _) = self.simulate(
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
        if tx.kind == TxKind::Unjail {
            // Tolak sejak mempool dengan alasan jelas (terlalu dini,
            // permanen, bukan validator) agar transaksi tidak menggantung
            // pending dan memblokir nonce validator.
            validate_unjail(&self.snapshot, tx, self.latest_height()? + 1)?;
        }
        if tx.is_contract_tx() {
            validate_contract_tx_shape(tx).map_err(StateError::Invalid)?;
            match tx.kind {
                TxKind::DeployContract => {
                    let code = hex_decode(tx.contract_code.as_deref().unwrap_or_default())
                        .ok_or_else(|| StateError::Invalid("contract_code bukan hex".into()))?;
                    zeles_runtime::validate_module(&code).map_err(StateError::Invalid)?;
                }
                TxKind::CallContract => {
                    if !self.snapshot.contracts.contains_key(&tx.to) {
                        return invalid(format!("contract {} tidak ditemukan", tx.to));
                    }
                }
                _ => unreachable!(),
            }
        }
        Ok(())
    }

    /// Info contract untuk RPC/CLI, termasuk saldo akun contract.
    pub fn contract_info(&self, address: &str) -> Result<(ContractInfo, Account)> {
        if !zeles_types::is_valid_address(address) {
            return invalid(format!("alamat tidak valid: {address}"));
        }
        let contract = self
            .snapshot
            .contracts
            .get(address)
            .cloned()
            .ok_or_else(|| StateError::NotFound(format!("contract {address} tidak ditemukan")))?;
        let account = self.account(address)?;
        Ok((contract, account))
    }

    /// View call read-only: eksekusi tanpa mengubah state.
    pub fn view_contract(
        &self,
        address: &str,
        method: &str,
        args_json: &[u8],
        caller: Option<&str>,
        gas_limit: u64,
    ) -> Result<TxOutcome> {
        let (contract, account) = self.contract_info(address)?;
        let code = contract
            .code_bytes()
            .ok_or_else(|| StateError::Storage("kode contract rusak di state".into()))?;
        let input = contract_call_input(method, args_json);
        let caller = caller.unwrap_or(address).to_string();
        if !zeles_types::is_valid_address(&caller) {
            return invalid(format!("alamat caller tidak valid: {caller}"));
        }
        let storage = contract
            .storage
            .iter()
            .filter_map(|(k, v)| Some((hex_decode(k)?, hex_decode(v)?)))
            .collect();
        let outcome = zeles_runtime::execute_with_world(
            &code,
            EntryPoint::Call,
            &input,
            ExecutionContext {
                caller,
                contract_address: address.to_string(),
                block_height: self.latest_height()?,
                attached_value: 0,
                contract_balance: account.balance,
                read_only: true,
            },
            storage,
            gas_limit.min(DRAFT_MAX_GAS_PER_TX),
            contract_world(&self.snapshot),
        );
        Ok(TxOutcome {
            status: if outcome.success { "success" } else { "failed" }.to_string(),
            gas_used: outcome.gas_used,
            fee_charged: 0,
            contract_address: Some(address.to_string()),
            return_value: Some(hex_encode(&outcome.return_value)),
            logs: outcome.logs,
            events: outcome.events,
            error: outcome.error,
        })
    }
}

/// Membangun dunia contract untuk runtime dari snapshot: kode, storage
/// ter-decode, dan saldo akun setiap contract. Dipakai eksekusi transaksi
/// dan view agar cross-contract call Fase 5 mencapai contract lain.
fn contract_world(
    snapshot: &Snapshot,
) -> std::collections::BTreeMap<String, zeles_runtime::ContractWorldEntry> {
    snapshot
        .contracts
        .values()
        .filter_map(|contract| {
            Some((
                contract.address.clone(),
                zeles_runtime::ContractWorldEntry {
                    code: contract.code_bytes()?,
                    storage: contract
                        .storage
                        .iter()
                        .filter_map(|(k, v)| Some((hex_decode(k)?, hex_decode(v)?)))
                        .collect(),
                    balance: snapshot
                        .accounts
                        .get(&contract.address)
                        .map(|account| account.balance)
                        .unwrap_or(0),
                },
            ))
        })
        .collect()
}

/// Input call contract: byte method + 0x00 + byte args. Konvensi contoh
/// Rust: args adalah JSON (mis. `{"to":"zel..."}`), kosong berarti tanpa
/// argumen. Format ini membuat dispatch method murah dan tidak ambigu.
pub fn contract_call_input(method: &str, args: &[u8]) -> Vec<u8> {
    let mut input = Vec::with_capacity(method.len() + 1 + args.len());
    input.extend_from_slice(method.as_bytes());
    input.push(0);
    input.extend_from_slice(args);
    input
}

/// Fee maksimum minimum untuk transaksi contract: base fee + gas * harga.
pub fn contract_max_fee(gas_limit: u64) -> u128 {
    DRAFT_CONTRACT_BASE_FEE_BASE_UNITS + gas_limit as u128 * DRAFT_GAS_PRICE_BASE_UNITS
}

/// Validasi bentuk transaksi contract sebelum eksekusi (tanpa state).
pub fn validate_contract_tx_shape(tx: &TransferTx) -> std::result::Result<(), String> {
    if tx.gas_limit == 0 || tx.gas_limit > DRAFT_MAX_GAS_PER_TX {
        return Err(format!(
            "gas_limit {} di luar rentang 1..={} (draft)",
            tx.gas_limit, DRAFT_MAX_GAS_PER_TX
        ));
    }
    if tx.fee < contract_max_fee(tx.gas_limit) {
        return Err(format!(
            "fee maksimum {} base unit kurang dari base fee + gas_limit * harga gas = {} (draft)",
            tx.fee,
            contract_max_fee(tx.gas_limit)
        ));
    }
    let args = match &tx.contract_args {
        Some(hex) => hex_decode(hex).ok_or("contract_args bukan hex kecil yang valid")?,
        None => Vec::new(),
    };
    if args.len() > DRAFT_MAX_CONTRACT_IO_BYTES {
        return Err("args contract melebihi batas draft".into());
    }
    match tx.kind {
        TxKind::DeployContract => {
            if tx.to != tx.from {
                return Err("deploy contract: to harus alamat pengirim sendiri".into());
            }
            if tx.method.is_some() {
                return Err("deploy contract tidak memakai method".into());
            }
            let code_hex = tx
                .contract_code
                .as_deref()
                .ok_or("deploy contract wajib membawa contract_code")?;
            let code = hex_decode(code_hex).ok_or("contract_code bukan hex kecil yang valid")?;
            if code.is_empty() {
                return Err("kode contract kosong".into());
            }
        }
        TxKind::CallContract => {
            if tx.contract_code.is_some() {
                return Err("call contract tidak membawa contract_code".into());
            }
            let method = tx.method.as_deref().unwrap_or_default();
            if method.is_empty() || method.len() > 128 {
                return Err("method call contract kosong atau terlalu panjang".into());
            }
        }
        _ => return Err("bukan transaksi contract".into()),
    }
    Ok(())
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
        // Double-sign permanen, termasuk menimpa jail downtime yang
        // sedang berjalan: tidak ada jalur unjail untuk validator ini.
        validator.jail_reason = Some(JailReason::DoubleSign);
        validator.jailed_until_height = None;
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

/// Memvalidasi prasyarat transaksi unjail terhadap snapshot pada block
/// `height` (height block yang akan memuat transaksi ini).
///
/// Aturan: hanya validator jailed itu sendiri (`from == to`), amount 0,
/// jail bukan double-sign (permanen), masa jail minimum sudah lewat
/// (`height >= jailed_until_height`; jail lama tanpa catatan dianggap
/// sudah lewat), dan self-stake memenuhi minimum parameter chain.
fn validate_unjail(snapshot: &Snapshot, tx: &TransferTx, height: u64) -> Result<()> {
    if tx.amount != 0 {
        return invalid("unjail tidak membawa amount");
    }
    if tx.from != tx.to {
        return invalid(
            "unjail hanya dapat dikirim validator itu sendiri (from harus sama dengan to)",
        );
    }
    let validator = snapshot
        .validators
        .get(&tx.from)
        .ok_or_else(|| StateError::Invalid(format!("{} bukan validator", tx.from)))?;
    if !validator.jailed {
        return invalid(format!("validator {} tidak sedang di-jail", tx.from));
    }
    if validator.jail_permanent() {
        return invalid(format!(
            "validator {} di-jail permanen karena double-sign dan tidak dapat di-unjail",
            tx.from
        ));
    }
    let until = validator.jailed_until_height.unwrap_or(0);
    if height < until {
        return invalid(format!(
            "masa jail validator {} belum selesai: unjail paling awal pada height {until}, block ini {height}",
            tx.from
        ));
    }
    let min_self_stake = snapshot.params.min_validator_self_stake_base_units;
    if validator.self_stake < min_self_stake {
        return invalid(format!(
            "self-stake validator {} {} base unit di bawah minimum unjail {} base unit",
            tx.from, validator.self_stake, min_self_stake
        ));
    }
    Ok(())
}

fn apply_tx(
    snapshot: &mut Snapshot,
    chain_id: &str,
    tx: &TransferTx,
    timestamp_unix: u64,
    height: u64,
) -> Result<AppliedTx> {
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

    if tx.is_contract_tx() {
        return apply_contract_tx(snapshot, chain_id, tx, height);
    }
    if tx.contract_code.is_some()
        || tx.contract_args.is_some()
        || tx.method.is_some()
        || tx.gas_limit != 0
    {
        return invalid("transaksi non-contract tidak boleh membawa field contract");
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
        TxKind::Unjail => {
            validate_unjail(snapshot, tx, height)?;
            debit(snapshot, tx.fee)?;
            if let Some(validator) = snapshot.validators.get_mut(&tx.from) {
                validator.jailed = false;
                validator.jail_reason = None;
                validator.jailed_until_height = None;
                // Reset hitungan missed agar satu block terlewat setelah
                // unjail tidak langsung menjail lagi.
                validator.missed_blocks = 0;
            }
        }
        TxKind::DeployContract | TxKind::CallContract => {
            unreachable!("transaksi contract ditangani apply_contract_tx")
        }
    }

    let account = snapshot.accounts.entry(tx.from.clone()).or_default();
    account.nonce += 1;
    Ok(AppliedTx {
        fee: tx.fee,
        gas_used: 0,
        outcome: None,
    })
}

/// Menerapkan transaksi deploy/call contract.
///
/// Kegagalan eksekusi (modul invalid, contract tidak ditemukan, trap,
/// out-of-gas, revert) BUKAN error block: transaksi tetap final, nonce
/// naik, fee base + gas terpakai terpotong, sisa fee maksimum dikembalikan,
/// dan seluruh perubahan state contract (termasuk attached value dan
/// storage deposit) di-rollback atomik. Error hanya untuk pelanggaran
/// pra-syarat transaksi (bentuk, saldo untuk amount+fee maksimum+deposit).
fn apply_contract_tx(
    snapshot: &mut Snapshot,
    chain_id: &str,
    tx: &TransferTx,
    height: u64,
) -> Result<AppliedTx> {
    validate_contract_tx_shape(tx).map_err(StateError::Invalid)?;
    let args = match &tx.contract_args {
        Some(hex) => hex_decode(hex).ok_or_else(|| StateError::Invalid("args bukan hex".into()))?,
        None => Vec::new(),
    };

    // Tentukan target dan kode; kegagalan di tahap ini menjadi outcome
    // gagal dengan fee base saja.
    let (contract_addr, code, entry, input, storage_deposit) = match tx.kind {
        TxKind::DeployContract => {
            let code = hex_decode(tx.contract_code.as_deref().unwrap_or_default())
                .ok_or_else(|| StateError::Invalid("contract_code bukan hex".into()))?;
            let code_hash = contract_code_hash(&code);
            let address = contract_address(chain_id, &tx.from, tx.nonce, &code_hash)
                .ok_or_else(|| StateError::Invalid("alamat deployer tidak valid".into()))?;
            let deposit = code.len() as u128 * DRAFT_STORAGE_DEPOSIT_PER_CODE_BYTE;
            (address, code, EntryPoint::Init, args.clone(), deposit)
        }
        TxKind::CallContract => {
            let method = tx.method.as_deref().unwrap_or_default();
            let input = contract_call_input(method, &args);
            match snapshot.contracts.get(&tx.to) {
                Some(contract) => {
                    let code = contract.code_bytes().ok_or_else(|| {
                        StateError::Storage("kode contract rusak di state".into())
                    })?;
                    (tx.to.clone(), code, EntryPoint::Call, input, 0)
                }
                None => {
                    return failed_contract_outcome(
                        snapshot,
                        tx,
                        None,
                        format!("contract {} tidak ditemukan", tx.to),
                    );
                }
            }
        }
        _ => unreachable!(),
    };

    if tx.kind == TxKind::DeployContract {
        if snapshot.contracts.contains_key(&contract_addr) {
            return failed_contract_outcome(
                snapshot,
                tx,
                Some(contract_addr),
                "alamat contract sudah terpakai".into(),
            );
        }
        if let Err(error) = zeles_runtime::validate_module(&code) {
            return failed_contract_outcome(snapshot, tx, Some(contract_addr), error);
        }
    }

    // Pra-syarat saldo: attached + fee maksimum + storage deposit.
    let total_debit = tx
        .amount
        .checked_add(tx.fee)
        .and_then(|value| value.checked_add(storage_deposit))
        .ok_or_else(|| StateError::Invalid("amount + fee + deposit overflow".into()))?;
    let sender_balance = snapshot
        .accounts
        .get(&tx.from)
        .map(|account| account.balance)
        .unwrap_or(0);
    if sender_balance < total_debit {
        return invalid(format!(
            "saldo tidak cukup: punya {sender_balance} base unit, butuh {total_debit} base unit (attached + fee maksimum + storage deposit)"
        ));
    }

    let backup = snapshot.clone();
    {
        let sender = snapshot.accounts.entry(tx.from.clone()).or_default();
        sender.balance -= total_debit;
        sender.nonce += 1;
        let contract_account = snapshot.accounts.entry(contract_addr.clone()).or_default();
        contract_account.balance = contract_account
            .balance
            .checked_add(tx.amount)
            .ok_or_else(|| StateError::Invalid("saldo contract overflow".into()))?;
    }
    if tx.kind == TxKind::DeployContract {
        snapshot.contracts.insert(
            contract_addr.clone(),
            ContractInfo {
                address: contract_addr.clone(),
                code: hex_encode(&code),
                code_hash: contract_code_hash(&code),
                deployer: tx.from.clone(),
                created_height: height,
                storage: BTreeMap::new(),
                storage_deposit,
            },
        );
    }
    let storage: BTreeMap<Vec<u8>, Vec<u8>> = snapshot
        .contracts
        .get(&contract_addr)
        .map(|contract| {
            contract
                .storage
                .iter()
                .filter_map(|(k, v)| Some((hex_decode(k)?, hex_decode(v)?)))
                .collect()
        })
        .unwrap_or_default();
    let contract_balance = snapshot
        .accounts
        .get(&contract_addr)
        .map(|account| account.balance)
        .unwrap_or(0);
    let world = contract_world(snapshot);
    let outcome = zeles_runtime::execute_with_world(
        &code,
        entry,
        &input,
        ExecutionContext {
            caller: tx.from.clone(),
            contract_address: contract_addr.clone(),
            block_height: height,
            attached_value: tx.amount,
            contract_balance,
            read_only: false,
        },
        storage,
        tx.gas_limit,
        world,
    );
    let fee_charged =
        DRAFT_CONTRACT_BASE_FEE_BASE_UNITS + outcome.gas_used as u128 * DRAFT_GAS_PRICE_BASE_UNITS;

    if !outcome.success {
        // Rollback atomik: pulihkan snapshot, lalu potong fee + nonce saja.
        *snapshot = backup;
        let sender = snapshot.accounts.entry(tx.from.clone()).or_default();
        sender.balance -= fee_charged;
        sender.nonce += 1;
        return Ok(AppliedTx {
            fee: fee_charged,
            gas_used: outcome.gas_used,
            outcome: Some(TxOutcome {
                status: "failed".to_string(),
                gas_used: outcome.gas_used,
                fee_charged,
                contract_address: Some(contract_addr),
                return_value: if outcome.return_value.is_empty() {
                    None
                } else {
                    Some(hex_encode(&outcome.return_value))
                },
                logs: outcome.logs,
                events: outcome.events,
                error: outcome.error,
            }),
        });
    }

    // Sukses: terapkan dunia contract (storage + saldo semua contract
    // yang disentuh, termasuk subcall), kredit transfer eksternal
    // (saldo pengirim sudah terpotong di dunia), lalu refund sisa fee.
    for (address, entry) in &outcome.world {
        if let Some(contract) = snapshot.contracts.get_mut(address) {
            contract.storage = entry
                .storage
                .iter()
                .map(|(k, v)| (hex_encode(k), hex_encode(v)))
                .collect();
            snapshot
                .accounts
                .entry(address.clone())
                .or_default()
                .balance = entry.balance;
        }
    }
    for (to, amount) in &outcome.transfers {
        let recipient = snapshot.accounts.entry(to.clone()).or_default();
        recipient.balance = recipient.balance.checked_add(*amount).ok_or_else(|| {
            StateError::Invalid("saldo penerima transfer contract overflow".into())
        })?;
    }
    let refund = tx.fee - fee_charged;
    if refund > 0 {
        let sender = snapshot.accounts.entry(tx.from.clone()).or_default();
        sender.balance += refund;
    }
    Ok(AppliedTx {
        fee: fee_charged,
        gas_used: outcome.gas_used,
        outcome: Some(TxOutcome {
            status: "success".to_string(),
            gas_used: outcome.gas_used,
            fee_charged,
            contract_address: Some(contract_addr),
            return_value: Some(hex_encode(&outcome.return_value)),
            logs: outcome.logs,
            events: outcome.events,
            error: None,
        }),
    })
}

/// Outcome gagal sebelum eksekusi: hanya base fee terpotong, nonce naik.
fn failed_contract_outcome(
    snapshot: &mut Snapshot,
    tx: &TransferTx,
    contract_address: Option<String>,
    error: String,
) -> Result<AppliedTx> {
    let fee_charged = DRAFT_CONTRACT_BASE_FEE_BASE_UNITS;
    let sender = snapshot.accounts.entry(tx.from.clone()).or_default();
    if sender.balance < fee_charged {
        return invalid("saldo tidak cukup untuk base fee contract");
    }
    sender.balance -= fee_charged;
    sender.nonce += 1;
    Ok(AppliedTx {
        fee: fee_charged,
        gas_used: 0,
        outcome: Some(TxOutcome {
            status: "failed".to_string(),
            gas_used: 0,
            fee_charged,
            contract_address,
            return_value: None,
            logs: Vec::new(),
            events: Vec::new(),
            error: Some(error),
        }),
    })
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
    fn blocks_and_address_txs_queries() {
        let (dir, mut state, sender, recipient) = funded_state("queries");
        let tx1 = signed_tx(&sender, &recipient, 100, 1, 0);
        state.apply_transfer(&tx1).unwrap();
        let tx2 = signed_tx(&sender, &recipient, 200, 1, 1);
        state.apply_transfer(&tx2).unwrap();

        // Terbaru dulu, before eksklusif.
        let heights: Vec<u64> = state
            .blocks(20, None)
            .unwrap()
            .iter()
            .map(|b| b.height)
            .collect();
        assert_eq!(heights, vec![2, 1, 0]);
        let heights: Vec<u64> = state
            .blocks(20, Some(2))
            .unwrap()
            .iter()
            .map(|b| b.height)
            .collect();
        assert_eq!(heights, vec![1, 0]);
        assert!(state.blocks(20, Some(0)).unwrap().is_empty());
        assert_eq!(state.blocks(1, None).unwrap()[0].height, 2);

        // Riwayat penerima: total + pagination, terbaru dulu.
        let (total, page) = state.address_txs(recipient.address(), 50, 0).unwrap();
        assert_eq!(total, 2);
        assert_eq!(page[0].0, tx2.tx_id().unwrap());
        assert_eq!(page[0].1.height, 2);
        assert_eq!(page[1].0, tx1.tx_id().unwrap());
        let (total, page) = state.address_txs(recipient.address(), 1, 1).unwrap();
        assert_eq!(total, 2);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].0, tx1.tx_id().unwrap());
        // Pengirim juga cocok; alamat asing kosong; alamat invalid ditolak.
        assert_eq!(state.address_txs(sender.address(), 50, 0).unwrap().0, 2);
        let stranger = KeypairZeles::from_seed([0x55; 32]);
        assert_eq!(state.address_txs(stranger.address(), 50, 0).unwrap().0, 0);
        assert!(state.address_txs("zelbukanalamat", 50, 0).is_err());
        // Transaksi terbaru seluruh chain: urutan menurun + pagination.
        let (has_more, page) = state.latest_txs(1, 0).unwrap();
        assert!(has_more);
        assert_eq!(page.len(), 1);
        let (has_more, rest) = state.latest_txs(50, 1).unwrap();
        assert!(!has_more);
        assert_eq!(page.len() + rest.len(), 2);
        assert!(page[0].1.height >= rest[0].1.height);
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
        // Satu height lambat hanya satu missed per validator; dengan
        // threshold 1, proposer round sebelumnya yang absen kena jail.
        fixture.state.snapshot.params.downtime_jail_threshold = 1;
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

    fn signed_unjail(keypair: &KeypairZeles, to: &str, nonce: u64) -> TransferTx {
        let mut tx = TransferTx::unsigned_kind(
            TxKind::Unjail,
            DRAFT_TESTNET_CHAIN_ID,
            keypair.address(),
            to,
            0,
            0,
            nonce,
        );
        keypair.sign_tx(&mut tx).unwrap();
        tx
    }

    fn jail_downtime(fixture: &mut Phase2Fixture, index: usize, until_height: u64) -> String {
        let address = fixture.validators[index].address().to_string();
        let validator = fixture.state.snapshot.validators.get_mut(&address).unwrap();
        validator.jailed = true;
        validator.jail_reason = Some(JailReason::Downtime);
        validator.jailed_until_height = Some(until_height);
        validator.missed_blocks = 10;
        address
    }

    #[test]
    fn unjail_after_jail_period_rejoins_active_set() {
        let mut fixture = phase2_state("unjail-ok");
        // Jail downtime sampai height 2; block berikutnya adalah height 1.
        let address = jail_downtime(&mut fixture, 0, 2);
        assert!(!fixture.state.active_validator_set().is_validator(&address));
        assert!(
            !fixture
                .state
                .staking_info(&address)
                .unwrap()
                .unjail_eligible
        );
        // Block kosong height 1, lalu unjail masuk block height 2.
        apply_candidate(&mut fixture, vec![], vec![], 0, 1_900_000_000);
        assert!(
            fixture
                .state
                .staking_info(&address)
                .unwrap()
                .unjail_eligible
        );
        let key = KeypairZeles::from_seed([0x21; 32]);
        let tx = signed_unjail(&key, &address, 0);
        apply_candidate(&mut fixture, vec![tx], vec![], 0, 1_900_000_001);
        let info = fixture.state.staking_info(&address).unwrap();
        assert!(!info.jailed);
        assert!(fixture.state.active_validator_set().is_validator(&address));
        assert_eq!(fixture.state.active_validator_set().validators.len(), 4);
        // Hitungan missed direset agar tidak langsung jail lagi.
        assert_eq!(
            fixture.state.snapshot().validators[&address].missed_blocks,
            0
        );
        assert_eq!(
            fixture.state.snapshot().total_accounted() + fixture.state.snapshot().burned,
            DRAFT_TOTAL_SUPPLY_BASE_UNITS
        );
        let _ = std::fs::remove_dir_all(&fixture.dir);
    }

    #[test]
    fn unjail_rejected_before_jail_period_ends() {
        let mut fixture = phase2_state("unjail-early");
        let address = jail_downtime(&mut fixture, 0, 100);
        let key = KeypairZeles::from_seed([0x21; 32]);
        let tx = signed_unjail(&key, &address, 0);
        // Ditolak sejak mempool dengan alasan masa jail.
        let error = fixture.state.validate_tx_for_mempool(&tx).unwrap_err();
        assert!(error.to_string().contains("masa jail"), "{error}");
        // Dan ditolak saat membangun block; nonce tidak terpakai.
        let proposer_addr = proposer(&fixture, 0);
        let built = fixture
            .state
            .build_candidate(vec![tx], vec![], &proposer_addr, 0, 1_900_000_000)
            .unwrap();
        assert!(built.block.transactions.is_empty());
        assert_eq!(built.rejected.len(), 1);
        assert!(built.rejected[0].1.contains("masa jail"));
        assert!(fixture.state.staking_info(&address).unwrap().jailed);
        assert_eq!(fixture.state.account(&address).unwrap().nonce, 0);
        let _ = std::fs::remove_dir_all(&fixture.dir);
    }

    #[test]
    fn unjail_rejected_for_double_sign_permanent() {
        let mut fixture = phase2_state("unjail-double-sign");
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
        apply_candidate(&mut fixture, vec![], vec![evidence], 0, 1_900_000_000);
        let info = fixture.state.staking_info(&bad).unwrap();
        assert!(info.jailed && info.jail_permanent && !info.unjail_eligible);
        assert_eq!(info.jail_reason, Some(JailReason::DoubleSign));
        // Lewati masa jail downtime berapa pun: tetap ditolak permanen.
        for i in 0..3 {
            apply_candidate(&mut fixture, vec![], vec![], 0, 1_900_000_010 + i);
        }
        let tx = signed_unjail(&bad_key, &bad, 0);
        let error = fixture.state.validate_tx_for_mempool(&tx).unwrap_err();
        assert!(error.to_string().contains("permanen"), "{error}");
        let proposer_addr = proposer(&fixture, 0);
        let built = fixture
            .state
            .build_candidate(vec![tx], vec![], &proposer_addr, 0, 1_900_000_020)
            .unwrap();
        assert!(built.block.transactions.is_empty());
        assert!(built.rejected[0].1.contains("permanen"));
        assert!(!fixture.state.active_validator_set().is_validator(&bad));
        let _ = std::fs::remove_dir_all(&fixture.dir);
    }

    #[test]
    fn unjail_rejected_for_non_validator_and_for_others() {
        let mut fixture = phase2_state("unjail-non-validator");
        let jailed = jail_downtime(&mut fixture, 0, 0);
        // Non-validator meng-unjail dirinya: ditolak.
        let user_tx = signed_unjail(&fixture.user, fixture.user.address(), 0);
        let error = fixture.state.validate_tx_for_mempool(&user_tx).unwrap_err();
        assert!(error.to_string().contains("bukan validator"), "{error}");
        // Validator lain tidak dapat meng-unjail validator jailed.
        let other_key = KeypairZeles::from_seed([0x22; 32]);
        let for_other = signed_unjail(&other_key, &jailed, 0);
        let error = fixture
            .state
            .validate_tx_for_mempool(&for_other)
            .unwrap_err();
        assert!(error.to_string().contains("itu sendiri"), "{error}");
        // Validator yang tidak jailed juga ditolak.
        let active = fixture.validators[1].address().to_string();
        let not_jailed = signed_unjail(&other_key, &active, 0);
        let error = fixture
            .state
            .validate_tx_for_mempool(&not_jailed)
            .unwrap_err();
        assert!(
            error.to_string().contains("tidak sedang di-jail"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&fixture.dir);
    }

    #[test]
    fn unjail_legacy_jailed_without_reason_recovers() {
        // Snapshot lama: jailed=true tanpa alasan/until (validator downtime
        // yang sudah lama jailed sebelum mekanisme unjail ada).
        let mut fixture = phase2_state("unjail-legacy");
        let address = fixture.validators[3].address().to_string();
        {
            let validator = fixture.state.snapshot.validators.get_mut(&address).unwrap();
            validator.jailed = true;
            validator.missed_blocks = 10;
        }
        assert!(
            fixture
                .state
                .staking_info(&address)
                .unwrap()
                .unjail_eligible
        );
        let key = KeypairZeles::from_seed([0x24; 32]);
        let tx = signed_unjail(&key, &address, 0);
        apply_candidate(&mut fixture, vec![tx], vec![], 0, 1_900_000_000);
        assert!(fixture.state.active_validator_set().is_validator(&address));
        let _ = std::fs::remove_dir_all(&fixture.dir);
    }

    #[test]
    fn unjail_rejected_insufficient_self_stake() {
        let mut fixture = phase2_state("unjail-low-stake");
        let address = jail_downtime(&mut fixture, 0, 0);
        fixture
            .state
            .snapshot
            .validators
            .get_mut(&address)
            .unwrap()
            .self_stake = 1;
        let key = KeypairZeles::from_seed([0x21; 32]);
        let tx = signed_unjail(&key, &address, 0);
        let error = fixture.state.validate_tx_for_mempool(&tx).unwrap_err();
        assert!(error.to_string().contains("self-stake"), "{error}");
        let _ = std::fs::remove_dir_all(&fixture.dir);
    }

    #[test]
    fn downtime_jail_records_reason_and_until_height() {
        let mut fixture = phase2_state("downtime-jail-record");
        fixture.state.snapshot.params.downtime_jail_threshold = 1;
        fixture.state.snapshot.params.downtime_jail_min_blocks = 7;
        apply_candidate(&mut fixture, vec![], vec![], 40, 1_900_000_000);
        let jailed: Vec<_> = fixture
            .state
            .validators()
            .into_iter()
            .filter(|(validator, _)| validator.jailed)
            .collect();
        assert!(!jailed.is_empty());
        for (validator, _) in jailed {
            assert_eq!(validator.jail_reason, Some(JailReason::Downtime));
            // Jail terjadi di block height 1, unjail paling awal height 8.
            assert_eq!(validator.jailed_until_height, Some(8));
        }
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
    // ---- Fase 3: contract WASM (WAT uji; contoh Rust asli di examples/) ----

    const COUNTER_WAT: &str = r#"
(module
  (import "zeles" "input_read" (func $input_read (param i32)))
  (import "zeles" "result_set" (func $result_set (param i32 i32)))
  (import "zeles" "storage_get" (func $storage_get (param i32 i32) (result i32)))
  (import "zeles" "register_read" (func $register_read (param i32)))
  (import "zeles" "storage_set" (func $storage_set (param i32 i32 i32 i32)))
  (import "zeles" "event" (func $event (param i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "count")
  (data (i32.const 512) "{\"event\":\"increment\"}")
  (func $load (result i64)
    (if (result i64) (i32.eq (call $storage_get (i32.const 0) (i32.const 5)) (i32.const -1))
      (then (i64.const 0))
      (else (call $register_read (i32.const 128)) (i64.load (i32.const 128)))))
  (func $save (param $v i64)
    (i64.store (i32.const 128) (local.get $v))
    (call $storage_set (i32.const 0) (i32.const 5) (i32.const 128) (i32.const 8)))
  (func (export "zeles_init") (result i32)
    (call $input_read (i32.const 64))
    (call $save (i64.load (i32.const 64)))
    (i32.const 0))
  (func (export "zeles_call") (result i32)
    (local $v i64)
    (call $input_read (i32.const 64))
    (local.set $v (call $load))
    (if (i32.eq (i32.load8_u (i32.const 66)) (i32.const 1))
      (then (local.set $v (i64.add (local.get $v) (i64.const 1)))
            (call $save (local.get $v))
            (call $event (i32.const 512) (i32.const 21))))
    (i64.store (i32.const 256) (local.get $v))
    (call $result_set (i32.const 256) (i32.const 8))
    (i32.const 0)))
"#;

    // Token uji u64: init amount -> saldo deployer; call 1=transfer
    // (to 71 byte + amount u64), 2=balance_of (addr 71 byte).
    const TOKEN_WAT: &str = r#"
(module
  (import "zeles" "input_read" (func $input_read (param i32)))
  (import "zeles" "result_set" (func $result_set (param i32 i32)))
  (import "zeles" "caller" (func $caller (param i32) (result i32)))
  (import "zeles" "storage_get" (func $storage_get (param i32 i32) (result i32)))
  (import "zeles" "register_read" (func $register_read (param i32)))
  (import "zeles" "storage_set" (func $storage_set (param i32 i32 i32 i32)))
  (memory (export "memory") 1)
  (func $copy (param $dst i32) (param $src i32) (param $len i32)
    (local $i i32)
    (loop $l
      (if (i32.lt_u (local.get $i) (local.get $len))
        (then
          (i32.store8 (i32.add (local.get $dst) (local.get $i))
                      (i32.load8_u (i32.add (local.get $src) (local.get $i))))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br $l)))))
  (func $key_for (param $addr i32)
    (i32.store8 (i32.const 0) (i32.const 98))
    (call $copy (i32.const 1) (local.get $addr) (i32.const 71)))
  (func $bal (param $addr i32) (result i64)
    (call $key_for (local.get $addr))
    (if (result i64) (i32.eq (call $storage_get (i32.const 0) (i32.const 72)) (i32.const -1))
      (then (i64.const 0))
      (else (call $register_read (i32.const 320)) (i64.load (i32.const 320)))))
  (func $set_bal (param $addr i32) (param $v i64)
    (call $key_for (local.get $addr))
    (i64.store (i32.const 320) (local.get $v))
    (call $storage_set (i32.const 0) (i32.const 72) (i32.const 320) (i32.const 8)))
  (func (export "zeles_init") (result i32)
    (drop (call $caller (i32.const 384)))
    (call $input_read (i32.const 128))
    (call $set_bal (i32.const 384) (i64.load (i32.const 128)))
    (i32.const 0))
  (func (export "zeles_call") (result i32)
    (local $amount i64) (local $from_bal i64)
    (call $input_read (i32.const 128))
    (if (i32.eq (i32.load8_u (i32.const 130)) (i32.const 2))
      (then
        (i64.store (i32.const 448) (call $bal (i32.const 131)))
        (call $result_set (i32.const 448) (i32.const 8))
        (return (i32.const 0))))
    (drop (call $caller (i32.const 384)))
    (local.set $amount (i64.load (i32.const 202)))
    (local.set $from_bal (call $bal (i32.const 384)))
    (if (i64.lt_u (local.get $from_bal) (local.get $amount))
      (then (return (i32.const 1))))
    (call $set_bal (i32.const 384) (i64.sub (local.get $from_bal) (local.get $amount)))
    (call $set_bal (i32.const 131)
      (i64.add (call $bal (i32.const 131)) (local.get $amount)))
    (i32.const 0)))
"#;

    // Escrow uji: init input = alamat beneficiary; call 1=release oleh
    // deployer, 2=status (saldo contract u128).
    const ESCROW_WAT: &str = r#"
(module
  (import "zeles" "input_read" (func $input_read (param i32)))
  (import "zeles" "result_set" (func $result_set (param i32 i32)))
  (import "zeles" "caller" (func $caller (param i32) (result i32)))
  (import "zeles" "contract_balance" (func $contract_balance (param i32)))
  (import "zeles" "transfer" (func $transfer (param i32 i32 i32) (result i32)))
  (import "zeles" "storage_get" (func $storage_get (param i32 i32) (result i32)))
  (import "zeles" "register_read" (func $register_read (param i32)))
  (import "zeles" "storage_set" (func $storage_set (param i32 i32 i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "beneficiary")
  (data (i32.const 32) "deployer")
  (func $eq71 (param $a i32) (param $b i32) (result i32)
    (local $i i32)
    (loop $l
      (if (i32.lt_u (local.get $i) (i32.const 71))
        (then
          (if (i32.ne (i32.load8_u (i32.add (local.get $a) (local.get $i)))
                      (i32.load8_u (i32.add (local.get $b) (local.get $i))))
            (then (return (i32.const 0))))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br $l))))
    (i32.const 1))
  (func (export "zeles_init") (result i32)
    (call $input_read (i32.const 128))
    (call $storage_set (i32.const 0) (i32.const 11) (i32.const 128) (i32.const 71))
    (drop (call $caller (i32.const 256)))
    (call $storage_set (i32.const 32) (i32.const 8) (i32.const 256) (i32.const 71))
    (i32.const 0))
  (func (export "zeles_call") (result i32)
    (call $input_read (i32.const 128))
    (if (i32.eq (i32.load8_u (i32.const 130)) (i32.const 2))
      (then
        (call $contract_balance (i32.const 640))
        (call $result_set (i32.const 640) (i32.const 16))
        (return (i32.const 0))))
    (drop (call $caller (i32.const 256)))
    (drop (call $storage_get (i32.const 32) (i32.const 8)))
    (call $register_read (i32.const 384))
    (if (i32.eqz (call $eq71 (i32.const 256) (i32.const 384)))
      (then (return (i32.const 1))))
    (drop (call $storage_get (i32.const 0) (i32.const 11)))
    (call $register_read (i32.const 512))
    (call $contract_balance (i32.const 640))
    (if (result i32) (i32.eqz (call $transfer (i32.const 512) (i32.const 71) (i32.const 640)))
      (then (i32.const 0))
      (else (i32.const 2)))))
"#;

    fn deploy_tx(
        sender: &KeypairZeles,
        code: &[u8],
        init_args: &[u8],
        attached: u128,
        gas: u64,
        nonce: u64,
    ) -> TransferTx {
        let mut tx = TransferTx::unsigned_deploy(
            DRAFT_TESTNET_CHAIN_ID,
            sender.address(),
            code,
            init_args,
            attached,
            contract_max_fee(gas),
            gas,
            nonce,
        );
        sender.sign_tx(&mut tx).unwrap();
        tx
    }

    fn call_tx(
        sender: &KeypairZeles,
        contract: &str,
        method: &str,
        args: &[u8],
        attached: u128,
        gas: u64,
        nonce: u64,
    ) -> TransferTx {
        let mut tx = TransferTx::unsigned_call(
            DRAFT_TESTNET_CHAIN_ID,
            sender.address(),
            contract,
            method,
            args,
            attached,
            contract_max_fee(gas),
            gas,
            nonce,
        );
        sender.sign_tx(&mut tx).unwrap();
        tx
    }

    fn outcome_of(state: &State, tx: &TransferTx) -> TxOutcome {
        state
            .tx(&tx.tx_id().unwrap())
            .unwrap()
            .outcome
            .expect("transaksi contract punya outcome")
    }

    fn assert_supply_invariant(state: &State) {
        let snapshot = state.snapshot();
        assert_eq!(
            snapshot.total_accounted() + snapshot.burned,
            DRAFT_TOTAL_SUPPLY_BASE_UNITS,
            "invariant supply: terakuntansi + burned = 1 miliar ZEL"
        );
    }

    #[test]
    fn deploy_call_view_counter_and_isolation() {
        let (dir, mut state, sender, recipient) = funded_state("contract-counter");
        let code = wat::parse_str(COUNTER_WAT).unwrap();
        let deploy = deploy_tx(&sender, &code, &41u64.to_le_bytes(), 0, 2_000_000, 0);
        state.apply_transfer(&deploy).unwrap();
        let outcome = outcome_of(&state, &deploy);
        assert!(outcome.success(), "{:?}", outcome.error);
        let contract = outcome.contract_address.clone().unwrap();
        assert!(zeles_types::is_valid_address(&contract));
        // Fee yang terpotong kurang dari fee maksimum (refund sisa gas).
        assert!(outcome.fee_charged < contract_max_fee(2_000_000));
        assert!(outcome.gas_used > 0);

        // Increment dari akun lain (recipient tidak punya saldo: danai dulu).
        let fund = signed_tx(&sender, &recipient, 1_000_000_000, 1_000, 1);
        state.apply_transfer(&fund).unwrap();
        let inc = call_tx(&recipient, &contract, "c", &[1], 0, 2_000_000, 0);
        state.apply_transfer(&inc).unwrap();
        let inc_outcome = outcome_of(&state, &inc);
        assert!(inc_outcome.success(), "{:?}", inc_outcome.error);
        assert_eq!(inc_outcome.events.len(), 1);
        let value = u64::from_le_bytes(
            hex_decode(inc_outcome.return_value.as_deref().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        );
        assert_eq!(value, 42);

        // View read-only tidak mengubah state/nonce.
        let height_before = state.latest_height().unwrap();
        let view = state
            .view_contract(&contract, "c", &[2], None, 1_000_000)
            .unwrap();
        assert!(view.success());
        assert_eq!(state.latest_height().unwrap(), height_before);

        // Contract kedua terisolasi storage-nya.
        let deploy2 = deploy_tx(&sender, &code, &7u64.to_le_bytes(), 0, 2_000_000, 2);
        state.apply_transfer(&deploy2).unwrap();
        let contract2 = outcome_of(&state, &deploy2).contract_address.unwrap();
        assert_ne!(contract, contract2);
        let view2 = state
            .view_contract(&contract2, "c", &[2], None, 1_000_000)
            .unwrap();
        let value2 = u64::from_le_bytes(
            hex_decode(view2.return_value.as_deref().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        );
        assert_eq!(value2, 7, "storage contract terisolasi");
        assert_supply_invariant(&state);

        // Persistensi restart.
        drop(state);
        let reopened = State::open(&dir, None).unwrap();
        let (info, _account) = reopened.contract_info(&contract).unwrap();
        assert_eq!(info.deployer, sender.address());
        assert!(!info.storage.is_empty());
        assert_supply_invariant(&reopened);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn out_of_gas_call_fails_rolls_back_and_charges_fee() {
        let (dir, mut state, sender, _recipient) = funded_state("contract-oog");
        let loop_code = wat::parse_str(
            r#"(module (memory (export "memory") 1)
                 (func (export "zeles_call") (result i32) (loop (br 0)) (i32.const 0)))"#,
        )
        .unwrap();
        let deploy = deploy_tx(&sender, &loop_code, &[], 5_000_000_000, 1_000_000, 0);
        state.apply_transfer(&deploy).unwrap();
        let contract = outcome_of(&state, &deploy).contract_address.unwrap();
        let balance_before = state.account(sender.address()).unwrap();
        let call = call_tx(&sender, &contract, "c", &[], 3_000_000_000, 50_000, 1);
        // Transaksi gagal tetap final di block, bukan error RPC/state.
        state.apply_transfer(&call).unwrap();
        let outcome = outcome_of(&state, &call);
        assert!(!outcome.success());
        assert_eq!(outcome.error.as_deref(), Some("out of gas"));
        assert_eq!(outcome.gas_used, 50_000);
        let balance_after = state.account(sender.address()).unwrap();
        assert_eq!(balance_after.nonce, balance_before.nonce + 1);
        // Attached 3 ZEL kembali (rollback), hanya fee terpotong.
        assert_eq!(
            balance_before.balance - balance_after.balance,
            outcome.fee_charged
        );
        assert_eq!(state.account(&contract).unwrap().balance, 5_000_000_000);
        assert_supply_invariant(&state);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_module_deploy_fails_gracefully() {
        let (dir, mut state, sender, _recipient) = funded_state("contract-invalid");
        let illegal = wat::parse_str(
            r#"(module (import "env" "foo" (func)) (memory (export "memory") 1)
                 (func (export "zeles_call") (result i32) (i32.const 0)))"#,
        )
        .unwrap();
        let deploy = deploy_tx(&sender, &illegal, &[], 0, 1_000_000, 0);
        // Mempool menolak sejak awal.
        assert!(state.validate_tx_for_mempool(&deploy).is_err());
        // Bila tetap masuk block, outcome gagal rapi dan tidak ada contract.
        state.apply_transfer(&deploy).unwrap();
        let outcome = outcome_of(&state, &deploy);
        assert!(!outcome.success());
        assert!(state.snapshot().contracts.is_empty());
        assert_supply_invariant(&state);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn token_accounting_and_insufficient_revert() {
        let (dir, mut state, sender, recipient) = funded_state("contract-token");
        let code = wat::parse_str(TOKEN_WAT).unwrap();
        let deploy = deploy_tx(&sender, &code, &1_000u64.to_le_bytes(), 0, 2_000_000, 0);
        state.apply_transfer(&deploy).unwrap();
        let contract = outcome_of(&state, &deploy).contract_address.unwrap();
        let balance_of = |state: &State, who: &str| -> u64 {
            let mut args = vec![2u8];
            args.extend_from_slice(who.as_bytes());
            let view = state
                .view_contract(&contract, "t", &args, None, 1_000_000)
                .unwrap();
            assert!(view.success(), "{:?}", view.error);
            u64::from_le_bytes(
                hex_decode(view.return_value.as_deref().unwrap())
                    .unwrap()
                    .try_into()
                    .unwrap(),
            )
        };
        assert_eq!(balance_of(&state, sender.address()), 1_000);
        // Transfer 300 ke recipient.
        let mut args = vec![1u8];
        args.extend_from_slice(recipient.address().as_bytes());
        args.extend_from_slice(&300u64.to_le_bytes());
        let transfer = call_tx(&sender, &contract, "t", &args, 0, 2_000_000, 1);
        state.apply_transfer(&transfer).unwrap();
        assert!(outcome_of(&state, &transfer).success());
        assert_eq!(balance_of(&state, sender.address()), 700);
        assert_eq!(balance_of(&state, recipient.address()), 300);
        // Transfer melebihi saldo revert, saldo tidak berubah.
        let mut args = vec![1u8];
        args.extend_from_slice(recipient.address().as_bytes());
        args.extend_from_slice(&701u64.to_le_bytes());
        let too_much = call_tx(&sender, &contract, "t", &args, 0, 2_000_000, 2);
        state.apply_transfer(&too_much).unwrap();
        assert!(!outcome_of(&state, &too_much).success());
        assert_eq!(balance_of(&state, sender.address()), 700);
        assert_eq!(balance_of(&state, recipient.address()), 300);
        assert_supply_invariant(&state);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn escrow_deposit_release_only_by_deployer() {
        let (dir, mut state, sender, recipient) = funded_state("contract-escrow");
        let code = wat::parse_str(ESCROW_WAT).unwrap();
        // Deploy dengan attached 5 ZEL untuk beneficiary recipient.
        let deploy = deploy_tx(
            &sender,
            &code,
            recipient.address().as_bytes(),
            5_000_000_000,
            2_000_000,
            0,
        );
        state.apply_transfer(&deploy).unwrap();
        let contract = outcome_of(&state, &deploy).contract_address.unwrap();
        assert_eq!(state.account(&contract).unwrap().balance, 5_000_000_000);
        // Status view menunjukkan saldo escrow.
        let view = state
            .view_contract(&contract, "e", &[2], None, 1_000_000)
            .unwrap();
        assert!(view.success());
        let escrow_balance = u128::from_le_bytes(
            hex_decode(view.return_value.as_deref().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        );
        assert_eq!(escrow_balance, 5_000_000_000);
        // Release oleh bukan deployer gagal (recipient didanai fee dulu).
        let fund = signed_tx(&sender, &recipient, 1_000_000_000, 1_000, 1);
        state.apply_transfer(&fund).unwrap();
        let bad_release = call_tx(&recipient, &contract, "e", &[1], 0, 2_000_000, 0);
        state.apply_transfer(&bad_release).unwrap();
        assert!(!outcome_of(&state, &bad_release).success());
        assert_eq!(state.account(&contract).unwrap().balance, 5_000_000_000);
        // Release oleh deployer: 5 ZEL ke beneficiary.
        let release = call_tx(&sender, &contract, "e", &[1], 0, 2_000_000, 2);
        state.apply_transfer(&release).unwrap();
        assert!(outcome_of(&state, &release).success());
        assert_eq!(state.account(&contract).unwrap().balance, 0);
        // 1 ZEL dana fee + 5 ZEL escrow - fee release gagal.
        assert_eq!(
            state.account(recipient.address()).unwrap().balance,
            1_000_000_000 + 5_000_000_000 - outcome_of(&state, &bad_release).fee_charged
        );
        assert_supply_invariant(&state);
        let _ = std::fs::remove_dir_all(dir);
    }
}
