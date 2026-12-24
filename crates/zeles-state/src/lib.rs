//! State ZELES Fase 1: akun, saldo, nonce, block, dan transaksi yang
//! persisten di embedded database `redb` (pure Rust, ACID).
//!
//! Fase 1 adalah devnet single-node: setiap transaksi yang valid langsung
//! menjadi satu block. Consensus multi-validator adalah Fase 2. Fee
//! transaksi dibakar pada fase ini karena belum ada validator yang dibayar.

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zeles_types::{
    hex_encode, sha3_256, Account, Block, GenesisConfig, TransferTx, STATE_ROOT_DOMAIN,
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
    /// Error database / IO.
    Storage(String),
    /// Transaksi atau genesis tidak valid; pesan aman ditampilkan ke klien.
    Invalid(String),
    /// Data tidak ditemukan.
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

impl From<redb::Error> for StateError {
    fn from(error: redb::Error) -> Self {
        StateError::Storage(error.to_string())
    }
}

impl From<redb::TransactionError> for StateError {
    fn from(error: redb::TransactionError) -> Self {
        StateError::Storage(error.to_string())
    }
}

impl From<redb::TableError> for StateError {
    fn from(error: redb::TableError) -> Self {
        StateError::Storage(error.to_string())
    }
}

impl From<redb::StorageError> for StateError {
    fn from(error: redb::StorageError) -> Self {
        StateError::Storage(error.to_string())
    }
}

impl From<redb::DatabaseError> for StateError {
    fn from(error: redb::DatabaseError) -> Self {
        StateError::Storage(error.to_string())
    }
}

impl From<redb::CommitError> for StateError {
    fn from(error: redb::CommitError) -> Self {
        StateError::Storage(error.to_string())
    }
}

type Result<T> = std::result::Result<T, StateError>;

/// Catatan transaksi yang sudah masuk block.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxRecord {
    pub tx: TransferTx,
    pub height: u64,
    pub block_hash: String,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn state_root(accounts: &[(String, Account)]) -> String {
    // Akun harus sudah terurut menurut alamat (urutan kunci redb).
    let mut parts: Vec<u8> = Vec::new();
    parts.extend_from_slice(STATE_ROOT_DOMAIN);
    for (address, account) in accounts {
        parts.extend_from_slice(address.as_bytes());
        parts.extend_from_slice(&account.balance.to_le_bytes());
        parts.extend_from_slice(&account.nonce.to_le_bytes());
    }
    hex_encode(&sha3_256(&[&parts]))
}

/// State node single-node yang persisten.
pub struct State {
    db: Database,
    chain_id: String,
    data_dir: PathBuf,
}

impl State {
    /// Membuka state di `data_dir`.
    ///
    /// Bila database belum terinisialisasi, `genesis` wajib diberikan dan
    /// block 0 dibuat dari alokasinya. Bila sudah terinisialisasi, genesis
    /// yang diberikan harus memiliki chain ID yang sama.
    pub fn open(data_dir: impl AsRef<Path>, genesis: Option<&GenesisConfig>) -> Result<Self> {
        let data_dir = data_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&data_dir)
            .map_err(|error| StateError::Storage(format!("gagal membuat data dir: {error}")))?;
        let db = Database::create(data_dir.join(DB_FILE_NAME))?;

        let existing_chain_id = {
            let read = db.begin_read()?;
            match read.open_table(META) {
                Ok(table) => table
                    .get("chain_id")?
                    .map(|value| value.value().to_string()),
                Err(redb::TableError::TableDoesNotExist(_)) => None,
                Err(error) => return Err(error.into()),
            }
        };

        match (existing_chain_id, genesis) {
            (Some(chain_id), Some(genesis)) if genesis.chain_id != chain_id => {
                Err(StateError::Invalid(format!(
                    "data dir sudah terinisialisasi untuk chain {chain_id}, bukan {}",
                    genesis.chain_id
                )))
            }
            (Some(chain_id), _) => Ok(Self {
                db,
                chain_id,
                data_dir,
            }),
            (None, None) => Err(StateError::Invalid(
                "data dir belum terinisialisasi; jalankan init dengan genesis dulu".into(),
            )),
            (None, Some(genesis)) => {
                genesis.validate().map_err(StateError::Invalid)?;
                let mut accounts: Vec<(String, Account)> = genesis
                    .allocations
                    .iter()
                    .map(|allocation| {
                        (
                            allocation.address.clone(),
                            Account {
                                balance: allocation.amount,
                                nonce: 0,
                            },
                        )
                    })
                    .collect();
                accounts.sort_by(|a, b| a.0.cmp(&b.0));
                let root = state_root(&accounts);
                let block = Block::new(0, "0".repeat(64), now_unix(), Vec::new(), root)
                    .map_err(StateError::Invalid)?;

                let write = db.begin_write()?;
                {
                    let mut meta = write.open_table(META)?;
                    meta.insert("chain_id", genesis.chain_id.as_str())?;
                    meta.insert("latest_height", "0")?;
                    let mut accounts_table = write.open_table(ACCOUNTS)?;
                    for (address, account) in &accounts {
                        let json = serde_json::to_string(account)
                            .map_err(|error| StateError::Storage(error.to_string()))?;
                        accounts_table.insert(address.as_str(), json.as_str())?;
                    }
                    let mut blocks = write.open_table(BLOCKS)?;
                    let json = serde_json::to_string(&block)
                        .map_err(|error| StateError::Storage(error.to_string()))?;
                    blocks.insert(0u64, json.as_str())?;
                    // Buat tabel transaksi sejak awal agar baca tidak gagal.
                    let _txs = write.open_table(TXS)?;
                }
                write.commit()?;
                Ok(Self {
                    db,
                    chain_id: genesis.chain_id.clone(),
                    data_dir,
                })
            }
        }
    }

    /// Chain ID state ini.
    pub fn chain_id(&self) -> &str {
        &self.chain_id
    }

    /// Data directory node.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Akun untuk alamat; alamat yang belum pernah ada bersaldo 0, nonce 0.
    pub fn account(&self, address: &str) -> Result<Account> {
        if !zeles_types::is_valid_address(address) {
            return Err(StateError::Invalid(format!(
                "alamat tidak valid: {address}"
            )));
        }
        let read = self.db.begin_read()?;
        let table = read.open_table(ACCOUNTS)?;
        let result = match table.get(address)? {
            Some(value) => serde_json::from_str(value.value())
                .map_err(|error| StateError::Storage(error.to_string())),
            None => Ok(Account::default()),
        };
        result
    }

    /// Tinggi block terakhir.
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

    /// Block pada tinggi tertentu.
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

    /// Block terakhir.
    pub fn latest_block(&self) -> Result<Block> {
        self.block(self.latest_height()?)
    }

    /// Transaksi berdasarkan ID.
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

    /// Memvalidasi dan menerapkan transaksi transfer sebagai block baru.
    ///
    /// Pemeriksaan: chain ID, format alamat + checksum, public key cocok
    /// dengan `from`, signature ML-DSA-44 valid, jumlah positif, nonce tepat,
    /// dan saldo cukup untuk amount + fee. Fee dibakar (Fase 1).
    pub fn apply_transfer(&mut self, tx: &TransferTx) -> Result<Block> {
        if tx.chain_id != self.chain_id {
            return Err(StateError::Invalid(format!(
                "chain_id transaksi {} tidak cocok dengan chain {}",
                tx.chain_id, self.chain_id
            )));
        }
        zeles_crypto::verify_transfer(tx)
            .map_err(|error| StateError::Invalid(error.to_string()))?;
        if tx.amount == 0 {
            return Err(StateError::Invalid(
                "jumlah transfer harus lebih dari 0".into(),
            ));
        }

        let sender = self.account(&tx.from)?;
        if tx.nonce != sender.nonce {
            return Err(StateError::Invalid(format!(
                "nonce salah: transaksi memakai {}, akun mengharapkan {}",
                tx.nonce, sender.nonce
            )));
        }
        let total = tx
            .amount
            .checked_add(tx.fee)
            .ok_or_else(|| StateError::Invalid("amount + fee overflow".into()))?;
        if sender.balance < total {
            return Err(StateError::Invalid(format!(
                "saldo tidak cukup: punya {} base unit, butuh {} base unit",
                sender.balance, total
            )));
        }
        let recipient = self.account(&tx.to)?;
        let recipient_balance = if tx.from == tx.to {
            sender.balance - tx.fee
        } else {
            recipient
                .balance
                .checked_add(tx.amount)
                .ok_or_else(|| StateError::Invalid("saldo penerima overflow".into()))?
        };

        let prev = self.latest_block()?;
        let height = prev.height + 1;

        // Hitung state root dari seluruh akun setelah perubahan.
        let mut accounts = self.all_accounts()?;
        for (address, account) in accounts.iter_mut() {
            if address == &tx.from {
                account.balance = if tx.from == tx.to {
                    recipient_balance
                } else {
                    sender.balance - total
                };
                account.nonce += 1;
            } else if address == &tx.to {
                account.balance = recipient_balance;
            }
        }
        if tx.from != tx.to && !accounts.iter().any(|(address, _)| address == &tx.to) {
            accounts.push((
                tx.to.clone(),
                Account {
                    balance: recipient_balance,
                    nonce: 0,
                },
            ));
            accounts.sort_by(|a, b| a.0.cmp(&b.0));
        }
        let root = state_root(&accounts);
        let block = Block::new(
            height,
            prev.hash.clone(),
            now_unix(),
            vec![tx.clone()],
            root,
        )
        .map_err(StateError::Invalid)?;
        let tx_id = tx.tx_id().map_err(StateError::Invalid)?;
        let record = TxRecord {
            tx: tx.clone(),
            height,
            block_hash: block.hash.clone(),
        };

        let write = self.db.begin_write()?;
        {
            let mut accounts_table = write.open_table(ACCOUNTS)?;
            for (address, account) in &accounts {
                if address == &tx.from || address == &tx.to {
                    let json = serde_json::to_string(account)
                        .map_err(|error| StateError::Storage(error.to_string()))?;
                    accounts_table.insert(address.as_str(), json.as_str())?;
                }
            }
            let mut blocks = write.open_table(BLOCKS)?;
            let json = serde_json::to_string(&block)
                .map_err(|error| StateError::Storage(error.to_string()))?;
            blocks.insert(height, json.as_str())?;
            let mut txs = write.open_table(TXS)?;
            let json = serde_json::to_string(&record)
                .map_err(|error| StateError::Storage(error.to_string()))?;
            txs.insert(tx_id.as_str(), json.as_str())?;
            let mut meta = write.open_table(META)?;
            meta.insert("latest_height", height.to_string().as_str())?;
        }
        write.commit()?;
        Ok(block)
    }

    fn all_accounts(&self) -> Result<Vec<(String, Account)>> {
        let read = self.db.begin_read()?;
        let table = read.open_table(ACCOUNTS)?;
        let mut accounts = Vec::new();
        for entry in table.iter()? {
            let (address, json) = entry?;
            let account: Account = serde_json::from_str(json.value())
                .map_err(|error| StateError::Storage(error.to_string()))?;
            accounts.push((address.value().to_string(), account));
        }
        accounts.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(accounts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeles_crypto::KeypairZeles;
    use zeles_types::{DRAFT_TESTNET_CHAIN_ID, DRAFT_TOTAL_SUPPLY_BASE_UNITS};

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
            allocations: vec![zeles_types::GenesisAllocation {
                address: sender.address().to_string(),
                amount: 1,
            }],
        };
        assert!(State::open(&dir, Some(&genesis)).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
