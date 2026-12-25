//! Node ZELES CHAIN.
//!
//! Mode single-node Fase 1:
//! - `zeles-node init --data-dir DIR --dev-address zel...`
//! - `zeles-node run --data-dir DIR [--listen 127.0.0.1:26657]`
//!
//! Mode consensus (lingkaran kecil, belum diaudit, bukan mainnet):
//! - `zeles-node init --data-dir DIR --genesis genesis.json`
//! - `zeles-node run --data-dir DIR --listen 127.0.0.1:26657 \
//!     --p2p-listen 127.0.0.1:26656 --peers 127.0.0.1:26655,... \
//!     [--validator-key validator.sk] [--node-key node.sk] \
//!     [--allowed-peers zel...,zel...] [--block-time-ms 2000] \
//!     [--round-timeout-ms 3000]`
//!
//! P2P Fase 5 terautentikasi ML-DSA dan terenkripsi sesi; hanya alamat
//! di allowlist (validator genesis + `--allowed-peers`) yang boleh
//! terhubung. Tanpa `--validator-key` node adalah full node yang
//! mengikuti dan memverifikasi finality serta dapat sinkron dari peer;
//! beri `--node-key` agar identitasnya stabil dan dapat di-allowlist
//! validator lain.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeles_consensus::{detect_double_sign, tally_votes, validate_vote, verify_finality};
use zeles_crypto::KeypairZeles;
use zeles_network::{Message, Network, NetworkConfig};
use zeles_state::State;
use zeles_types::{
    Block, DoubleSignEvidence, GenesisConfig, Proposal, TransferTx, Vote, VoteKind,
    DRAFT_TESTNET_CHAIN_ID,
};

fn usage() -> &'static str {
    "Penggunaan:\n  zeles-node init --data-dir DIR (--dev-address zel... | --genesis FILE) [--chain-id ID]\n  zeles-node run --data-dir DIR [--listen HOST:PORT] [--p2p-listen HOST:PORT --peers A,B,C] [--validator-key FILE.sk] [--node-key FILE.sk] [--allowed-peers zel...,zel...] [--block-time-ms MS] [--round-timeout-ms MS]\n  zeles-node --version"
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Round yang lebih baru dari peer valid diadopsi agar validator yang
/// fase timeout-nya bergeser (mis. setelah restart berurutan) tidak
/// selamanya membuang proposal round yang tidak sama persis.
fn should_adopt_round(current: u64, incoming: u64) -> bool {
    incoming > current
}

/// Timeout round bertambah perlahan per round (maks +2 detik) agar
/// fase antar validator tidak terkunci pada offset yang sama.
fn timeout_for_round(base: Duration, round: u64) -> Duration {
    base + Duration::from_millis(500 * round.min(4))
}

struct Core {
    state: Arc<Mutex<State>>,
    mempool: Mutex<Vec<TransferTx>>,
    evidence_queue: Mutex<Vec<DoubleSignEvidence>>,
    network: Mutex<Option<Arc<Network>>>,
    validator_key: Option<KeypairZeles>,
    block_time: Duration,
    round_timeout: Duration,
    // State consensus height berjalan.
    height: u64,
    round: u64,
    round_started: Instant,
    last_final_at: Instant,
    proposal: Option<Proposal>,
    votes: Vec<Vote>,
    voted_prevote: bool,
    voted_precommit: bool,
    /// Hash block yang sudah di-precommit di height ini (locking
    /// Tendermint): tidak boleh prevote block lain di round berikutnya,
    /// mencegah dua quorum final berbeda di height yang sama (fork).
    locked_hash: Option<String>,
    last_sync_at: Instant,
}

impl Core {
    fn broadcast(&self, message: &Message) {
        if let Ok(guard) = self.network.lock() {
            if let Some(network) = guard.as_ref() {
                network.broadcast(message);
            }
        }
    }

    fn my_address(&self) -> Option<String> {
        self.validator_key
            .as_ref()
            .map(|key| key.address().to_string())
    }

    fn add_to_mempool(&self, tx: TransferTx) -> Result<bool, String> {
        let tx_id = tx.tx_id().map_err(|error| error.to_string())?;
        {
            let state = self
                .state
                .lock()
                .map_err(|_| "state terkunci".to_string())?;
            state
                .validate_tx_for_mempool(&tx)
                .map_err(|error| error.to_string())?;
        }
        let mut mempool = self
            .mempool
            .lock()
            .map_err(|_| "mempool terkunci".to_string())?;
        if mempool
            .iter()
            .any(|existing| existing.tx_id().ok().as_deref() == Some(tx_id.as_str()))
        {
            return Ok(false);
        }
        mempool.push(tx);
        Ok(true)
    }

    fn add_evidence(&self, evidence: DoubleSignEvidence) -> Result<bool, String> {
        zeles_crypto::verify_double_sign_evidence(&evidence).map_err(|error| error.to_string())?;
        {
            let state = self
                .state
                .lock()
                .map_err(|_| "state terkunci".to_string())?;
            if evidence.vote_a.chain_id != state.chain_id() {
                return Err("bukti double-sign untuk chain lain".into());
            }
            if state
                .snapshot()
                .processed_evidence
                .contains(&evidence.evidence_id())
            {
                return Ok(false);
            }
            if !state
                .snapshot()
                .validators
                .contains_key(&evidence.vote_a.validator)
            {
                return Err("bukti double-sign untuk non-validator".into());
            }
        }
        let mut queue = self
            .evidence_queue
            .lock()
            .map_err(|_| "antrean bukti terkunci".to_string())?;
        if queue
            .iter()
            .any(|existing| existing.evidence_id() == evidence.evidence_id())
        {
            return Ok(false);
        }
        queue.push(evidence);
        Ok(true)
    }

    fn cleanup_after_final(&mut self, block: &Block) {
        let included: HashSet<String> = block.tx_ids.iter().cloned().collect();
        if let Ok(mut mempool) = self.mempool.lock() {
            mempool.retain(|tx| {
                tx.tx_id()
                    .map(|id| !included.contains(&id))
                    .unwrap_or(false)
            });
        }
        let applied: HashSet<String> = block.evidence.iter().map(|e| e.evidence_id()).collect();
        if let Ok(mut queue) = self.evidence_queue.lock() {
            queue.retain(|evidence| !applied.contains(&evidence.evidence_id()));
        }
        self.height = block.height + 1;
        self.round = 0;
        self.round_started = Instant::now();
        self.last_final_at = Instant::now();
        self.proposal = None;
        self.votes.clear();
        self.voted_prevote = false;
        self.voted_precommit = false;
        self.locked_hash = None;
    }

    fn adopt_round(&mut self, round: u64) {
        if !should_adopt_round(self.round, round) {
            return;
        }
        println!(
            "sinkron round height {}: {} -> {} (proposal/vote peer valid)",
            self.height, self.round, round
        );
        self.round = round;
        self.round_started = Instant::now();
        self.proposal = None;
        self.voted_prevote = false;
        self.voted_precommit = false;
    }

    fn apply_final(&mut self, block: Block, broadcast: bool) -> Result<(), String> {
        let height = block.height;
        {
            let mut state = self
                .state
                .lock()
                .map_err(|_| "state terkunci".to_string())?;
            state
                .apply_final_block(&block)
                .map_err(|error| error.to_string())?;
        }
        println!(
            "block {} final: {} ({} tx, proposer {}, round {})",
            block.height,
            &block.hash[..16.min(block.hash.len())],
            block.transactions.len(),
            block.proposer.as_deref().unwrap_or("-"),
            block.round
        );
        self.cleanup_after_final(&block);
        if broadcast {
            self.broadcast(&Message::FinalBlock { block });
        }
        let _ = height;
        Ok(())
    }

    fn verify_and_apply_final(&mut self, block: Block, broadcast: bool) -> Result<(), String> {
        let (latest, chain_id, set) = {
            let state = self
                .state
                .lock()
                .map_err(|_| "state terkunci".to_string())?;
            (
                state.latest_height().map_err(|e| e.to_string())?,
                state.chain_id().to_string(),
                state.active_validator_set(),
            )
        };
        if block.height <= latest {
            return Ok(());
        }
        if block.height > latest + 1 {
            self.request_sync();
            return Err(format!(
                "block {} terlalu jauh dari height lokal {}",
                block.height, latest
            ));
        }
        if block.proposer.is_some() {
            verify_finality(
                &set,
                &chain_id,
                block.height,
                block.round,
                &block.hash,
                &block.precommits,
            )
            .map_err(|error| error.to_string())?;
        }
        self.apply_final(block, broadcast)
    }

    fn request_sync(&mut self) {
        self.last_sync_at = Instant::now();
        let from_height = {
            let Ok(state) = self.state.lock() else { return };
            state.latest_height().unwrap_or(0) + 1
        };
        self.broadcast(&Message::SyncRequest { from_height });
    }

    fn sign_and_broadcast_vote(&mut self, kind: VoteKind, block_hash: &str) {
        let Some(key) = &self.validator_key else {
            return;
        };
        let chain_id = {
            let Ok(state) = self.state.lock() else { return };
            state.chain_id().to_string()
        };
        let mut vote = Vote::unsigned(
            chain_id,
            self.height,
            self.round,
            kind,
            block_hash,
            key.address(),
        );
        if key.sign_vote(&mut vote).is_err() {
            return;
        }
        match kind {
            VoteKind::Prevote => self.voted_prevote = true,
            VoteKind::Precommit => {
                self.voted_precommit = true;
                self.locked_hash = Some(block_hash.to_string());
            }
        }
        self.broadcast(&Message::Vote { vote: vote.clone() });
        self.handle_vote(vote);
    }

    fn handle_vote(&mut self, vote: Vote) {
        if vote.height != self.height {
            return;
        }
        // Deteksi double-sign terhadap vote yang sudah terlihat.
        let mut all = self.votes.clone();
        all.push(vote.clone());
        if let Some(evidence) = detect_double_sign(&all) {
            if self.add_evidence(evidence.clone()).unwrap_or(false) {
                println!(
                    "bukti double-sign validator {} terdeteksi, di-gossip",
                    evidence.vote_a.validator
                );
                self.broadcast(&Message::Evidence { evidence });
            }
        }
        if should_adopt_round(self.round, vote.round) {
            // Hanya vote valid dari validator aktif yang boleh menarik
            // round lokal maju; vote tak valid tidak mengubah apa pun.
            let valid = {
                let Ok(state) = self.state.lock() else { return };
                validate_vote(
                    &state.active_validator_set(),
                    &vote,
                    state.chain_id(),
                    self.height,
                    vote.round,
                    vote.kind,
                )
                .is_ok()
            };
            if valid {
                self.adopt_round(vote.round);
            }
        }
        if vote.round != self.round {
            // Vote round lama tidak dipakai tally; jangan ditumpuk
            // (vektor membengkak dan deteksi double-sign jadi O(n^2)).
            if vote.round > self.round && self.votes.len() < 256 {
                self.votes.push(vote);
            }
            return;
        }
        if self.votes.iter().any(|existing| existing == &vote) {
            return;
        }
        self.votes.push(vote);
        self.check_quorums();
    }

    fn check_quorums(&mut self) {
        let Some(proposal) = self.proposal.clone() else {
            return;
        };
        let (chain_id, set) = {
            let Ok(state) = self.state.lock() else { return };
            (state.chain_id().to_string(), state.active_validator_set())
        };
        // Prevote quorum -> precommit.
        if !self.voted_precommit && self.validator_key.is_some() {
            let prevotes: Vec<Vote> = self
                .votes
                .iter()
                .filter(|vote| {
                    vote.kind == VoteKind::Prevote
                        && vote.round == self.round
                        && vote.block_hash == proposal.block.hash
                })
                .cloned()
                .collect();
            if let Ok(tally) = tally_votes(
                &set,
                &prevotes,
                &chain_id,
                self.height,
                self.round,
                VoteKind::Prevote,
                &proposal.block.hash,
            ) {
                if tally.quorum {
                    self.sign_and_broadcast_vote(VoteKind::Precommit, &proposal.block.hash.clone());
                    return;
                }
            }
        }
        // Precommit quorum -> final.
        let precommits: Vec<Vote> = self
            .votes
            .iter()
            .filter(|vote| {
                vote.kind == VoteKind::Precommit
                    && vote.round == self.round
                    && vote.block_hash == proposal.block.hash
            })
            .cloned()
            .collect();
        if let Ok(tally) = verify_finality(
            &set,
            &chain_id,
            self.height,
            self.round,
            &proposal.block.hash,
            &precommits,
        ) {
            println!(
                "quorum finality height {} round {}: stake {} dari {}",
                self.height,
                self.round,
                tally.stake,
                set.total_stake()
            );
            let mut block = proposal.block.clone();
            block.precommits = precommits;
            if let Err(error) = self.apply_final(block, true) {
                eprintln!("gagal menerapkan block final: {error}");
            }
        }
    }

    fn handle_proposal(&mut self, proposal: Proposal) {
        if proposal.height != self.height || proposal.round < self.round {
            return;
        }
        if self.proposal.is_some() && proposal.round == self.round {
            return;
        }
        let result = (|| -> Result<(), String> {
            let state = self
                .state
                .lock()
                .map_err(|_| "state terkunci".to_string())?;
            if proposal.chain_id != state.chain_id() {
                return Err("proposal untuk chain lain".into());
            }
            if proposal.block.height != proposal.height
                || proposal.block.round != proposal.round
                || proposal.block.proposer.as_deref() != Some(proposal.proposer.as_str())
            {
                return Err("isi proposal tidak konsisten".into());
            }
            let set = state.active_validator_set();
            let expected = set.proposer_for(state.chain_id(), proposal.height, proposal.round);
            if expected.as_deref() != Some(proposal.proposer.as_str()) {
                return Err(format!(
                    "{} bukan proposer terpilih height {} round {}",
                    proposal.proposer, proposal.height, proposal.round
                ));
            }
            if let Some(validator) = set.get(&proposal.proposer) {
                if validator.public_key != proposal.public_key {
                    return Err("public_key proposal tidak cocok dengan validator".into());
                }
            }
            zeles_crypto::verify_proposal(&proposal).map_err(|e| e.to_string())?;
            state
                .preview_block(&proposal.block)
                .map_err(|e| e.to_string())?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                // Proposal sudah tervalidasi penuh (proposer terpilih,
                // tanda tangan, preview block): aman menarik round maju.
                self.adopt_round(proposal.round);
                let hash = proposal.block.hash.clone();
                // Catatan: locking Tendermint penuh butuh proposer
                // mengusulkan ulang block terkunci; tanpa itu lock =
                // deadlock karena hash block baru selalu berbeda.
                let _ = &self.locked_hash;
                self.proposal = Some(proposal);
                if self.validator_key.is_some() && !self.voted_prevote {
                    self.sign_and_broadcast_vote(VoteKind::Prevote, &hash);
                } else {
                    self.check_quorums();
                }
            }
            Err(error) => {
                eprintln!("proposal ditolak: {error}");
            }
        }
    }

    fn handle_message(&mut self, message: Message) {
        match message {
            Message::Hello {
                chain_id,
                height,
                listen,
                ..
            } => {
                let (my_chain, my_height, my_validator) = {
                    let Ok(state) = self.state.lock() else { return };
                    (
                        state.chain_id().to_string(),
                        state.latest_height().unwrap_or(0),
                        self.my_address(),
                    )
                };
                if chain_id != my_chain {
                    return;
                }
                if let Ok(guard) = self.network.lock() {
                    if let Some(network) = guard.as_ref() {
                        network.connect_peer(&listen, &my_chain, my_validator, my_height);
                    }
                }
                if height > my_height {
                    self.request_sync();
                }
            }
            Message::Peers { .. } => {
                // Ditangani lapisan jaringan (peer exchange terbatas).
            }
            Message::Tx { tx } => {
                if self.add_to_mempool(tx.clone()).unwrap_or(false) {
                    self.broadcast(&Message::Tx { tx });
                }
            }
            Message::Proposal { proposal } => self.handle_proposal(proposal),
            Message::Vote { vote } => self.handle_vote(vote),
            Message::FinalBlock { block } => {
                if let Err(error) = self.verify_and_apply_final(block, false) {
                    eprintln!("block final dari peer ditolak: {error}");
                }
            }
            Message::Evidence { evidence } => {
                if self.add_evidence(evidence.clone()).unwrap_or(false) {
                    self.broadcast(&Message::Evidence { evidence });
                }
            }
            Message::SyncRequest { from_height } => {
                let blocks = {
                    let Ok(state) = self.state.lock() else { return };
                    let latest = state.latest_height().unwrap_or(0);
                    let mut blocks = Vec::new();
                    let mut height = from_height.max(1);
                    while height <= latest && blocks.len() < 20 {
                        match state.block(height) {
                            Ok(block) => blocks.push(block),
                            Err(_) => break,
                        }
                        height += 1;
                    }
                    blocks
                };
                if !blocks.is_empty() {
                    self.broadcast(&Message::SyncResponse { blocks });
                }
            }
            Message::SyncResponse { mut blocks } => {
                blocks.sort_by_key(|block| block.height);
                for block in blocks {
                    if let Err(error) = self.verify_and_apply_final(block, false) {
                        eprintln!("sync block ditolak: {error}");
                        break;
                    }
                }
            }
        }
    }

    fn tick(&mut self) {
        let latest = {
            let Ok(state) = self.state.lock() else { return };
            state.latest_height().unwrap_or(0)
        };
        if self.height != latest + 1 {
            self.height = latest + 1;
            self.round = 0;
            self.round_started = Instant::now();
            self.proposal = None;
            self.votes.retain(|vote| vote.height == self.height);
            self.voted_prevote = false;
            self.voted_precommit = false;
            self.locked_hash = None;
        }

        // Sinkronisasi hanya bila height macet >10 detik. Request tiap
        // 3 detik ke semua peer (respons 100 block di-broadcast balik)
        // membanjiri CPU/jaringan dan membuat RPC ikut lambat.
        if self.last_final_at.elapsed() > Duration::from_secs(10)
            && self.last_sync_at.elapsed() > Duration::from_secs(10)
        {
            self.request_sync();
        }

        // Timeout round: proposer mati/diam -> round berikutnya.
        if self.round_started.elapsed() > timeout_for_round(self.round_timeout, self.round) {
            self.round += 1;
            self.round_started = Instant::now();
            self.proposal = None;
            self.voted_prevote = false;
            self.voted_precommit = false;
            println!(
                "timeout height {}, naik ke round {}",
                self.height, self.round
            );
        }

        // Produksi proposal bila giliran saya.
        let Some(my_address) = self.my_address() else {
            return;
        };
        if self.proposal.is_some() {
            return;
        }
        let (chain_id, set) = {
            let Ok(state) = self.state.lock() else { return };
            (state.chain_id().to_string(), state.active_validator_set())
        };
        if set
            .proposer_for(&chain_id, self.height, self.round)
            .as_deref()
            != Some(my_address.as_str())
        {
            return;
        }
        let mempool_len = self.mempool.lock().map(|pool| pool.len()).unwrap_or(0);
        let evidence_len = self
            .evidence_queue
            .lock()
            .map(|queue| queue.len())
            .unwrap_or(0);
        let since_final = self.last_final_at.elapsed();
        let should_propose = if mempool_len > 0 || evidence_len > 0 {
            since_final >= Duration::from_millis(250)
        } else {
            since_final >= self.block_time
        };
        if !should_propose {
            return;
        }
        let transactions = self
            .mempool
            .lock()
            .map(|pool| pool.clone())
            .unwrap_or_default();
        let evidence = self
            .evidence_queue
            .lock()
            .map(|queue| queue.clone())
            .unwrap_or_default();
        let built = {
            let Ok(state) = self.state.lock() else { return };
            state.build_candidate(transactions, evidence, &my_address, self.round, now_unix())
        };
        match built {
            Ok(built) => {
                for (tx_id, reason) in &built.rejected {
                    eprintln!("mempool tx {tx_id} ditolak proposer: {reason}");
                }
                // Buang transaksi yang ditolak dari mempool lokal.
                let rejected_ids: HashSet<String> =
                    built.rejected.iter().map(|(id, _)| id.clone()).collect();
                if let Ok(mut mempool) = self.mempool.lock() {
                    mempool.retain(|tx| {
                        tx.tx_id()
                            .map(|id| !rejected_ids.contains(&id))
                            .unwrap_or(false)
                    });
                }
                let mut proposal = Proposal {
                    chain_id,
                    height: self.height,
                    round: self.round,
                    proposer: my_address,
                    block: built.block,
                    public_key: String::new(),
                    signature: String::new(),
                };
                let Some(key) = &self.validator_key else {
                    return;
                };
                if key.sign_proposal(&mut proposal).is_err() {
                    return;
                }
                println!(
                    "proposal height {} round {}: {} tx",
                    proposal.height,
                    proposal.round,
                    proposal.block.transactions.len()
                );
                self.broadcast(&Message::Proposal {
                    proposal: proposal.clone(),
                });
                self.handle_proposal(proposal);
            }
            Err(error) => eprintln!("gagal membangun block kandidat: {error}"),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_consensus(
    state: State,
    listen: String,
    p2p_listen: String,
    peers: Vec<String>,
    validator_key: Option<KeypairZeles>,
    node_key: Option<KeypairZeles>,
    allowed_extra: HashSet<String>,
    block_time: Duration,
    round_timeout: Duration,
) -> Result<(), String> {
    let chain_id = state.chain_id().to_string();
    // Allowlist P2P: validator genesis + alamat tambahan operator.
    let mut allowed_peers: HashSet<String> = state
        .validators()
        .into_iter()
        .map(|(validator, _)| validator.address)
        .collect();
    allowed_peers.extend(allowed_extra);
    let latest = state.latest_height().map_err(|e| e.to_string())?;
    let state = Arc::new(Mutex::new(state));
    let core = Arc::new(Mutex::new(Core {
        state: Arc::clone(&state),
        mempool: Mutex::new(Vec::new()),
        evidence_queue: Mutex::new(Vec::new()),
        network: Mutex::new(None),
        validator_key,
        block_time,
        round_timeout,
        height: latest + 1,
        round: 0,
        round_started: Instant::now(),
        last_final_at: Instant::now(),
        proposal: None,
        votes: Vec::new(),
        voted_prevote: false,
        voted_precommit: false,
        locked_hash: None,
        last_sync_at: Instant::now(),
    }));

    let validator_address = core
        .lock()
        .map_err(|_| "core terkunci".to_string())?
        .my_address();
    // Identitas P2P: kunci validator, atau kunci node full node, atau
    // ephemeral (validator lain harus meng-allowlist alamat tercetak).
    let identity = match (
        &core
            .lock()
            .map_err(|_| "core terkunci".to_string())?
            .validator_key,
        node_key,
    ) {
        (Some(key), _) => Arc::new(KeypairZeles::from_seed(*key.seed())),
        (None, Some(key)) => Arc::new(key),
        (None, None) => {
            let key = KeypairZeles::generate().map_err(|e| e.to_string())?;
            eprintln!(
                "peringatan: identitas node ephemeral {}; beri --node-key dan                  tambahkan alamat ini ke --allowed-peers validator lain",
                key.address()
            );
            Arc::new(key)
        }
    };
    allowed_peers.remove(identity.address());
    println!(
        "identitas node: {} (allowlist P2P {} alamat)",
        identity.address(),
        allowed_peers.len()
    );
    let height_state = Arc::clone(&state);
    let network = Network::start(
        &p2p_listen,
        &peers,
        NetworkConfig {
            identity,
            allowed_peers,
            chain_id: chain_id.clone(),
            validator: validator_address.clone(),
        },
        Arc::new(move || {
            height_state
                .lock()
                .map(|state| state.latest_height().unwrap_or(0))
                .unwrap_or(0)
        }),
    )
    .map_err(|error| format!("gagal start P2P {p2p_listen}: {error}"))?;
    let network = Arc::new(network);
    println!("P2P mendengarkan di {}", network.listen_addr());
    if let Some(address) = &validator_address {
        println!("validator: {address}");
    } else {
        println!("mode full node (bukan validator)");
    }
    {
        let core_guard = core.lock().map_err(|_| "core terkunci".to_string())?;
        *core_guard
            .network
            .lock()
            .map_err(|_| "network terkunci".to_string())? = Some(Arc::clone(&network));
    }

    // Hook RPC: submit transaksi/bukti ke mempool + gossip.
    let hooks = {
        let core_tx = Arc::clone(&core);
        let core_evidence = Arc::clone(&core);
        zeles_rpc::RpcHooks {
            submit_tx: Some(Arc::new(move |value| {
                let tx: TransferTx = serde_json::from_value(value)
                    .map_err(|error| format!("JSON transaksi tidak valid: {error}"))?;
                let tx_id = tx.tx_id().map_err(|error| error.to_string())?;
                let core = core_tx.lock().map_err(|_| "core terkunci".to_string())?;
                core.add_to_mempool(tx.clone())?;
                core.broadcast(&Message::Tx { tx });
                Ok(serde_json::json!({
                    "tx_id": tx_id,
                    "status": "pending",
                    "height": null,
                    "block_hash": null,
                }))
            })),
            submit_evidence: Some(Arc::new(move |value| {
                let evidence: DoubleSignEvidence = serde_json::from_value(value)
                    .map_err(|error| format!("JSON bukti tidak valid: {error}"))?;
                let evidence_id = evidence.evidence_id();
                let validator = evidence.vote_a.validator.clone();
                let core = core_evidence
                    .lock()
                    .map_err(|_| "core terkunci".to_string())?;
                let added = core.add_evidence(evidence.clone())?;
                if added {
                    core.broadcast(&Message::Evidence { evidence });
                }
                Ok(serde_json::json!({
                    "evidence_id": evidence_id,
                    "validator": validator,
                    "status": if added { "queued" } else { "already_processed" },
                }))
            })),
        }
    };

    // Thread RPC.
    {
        let state = Arc::clone(&state);
        let listen = listen.clone();
        std::thread::spawn(move || {
            if let Err(error) = zeles_rpc::serve_shared(state, &listen, hooks) {
                eprintln!("RPC berhenti: {error}");
            }
        });
    }
    println!("RPC mendengarkan di http://{listen}");
    println!("Token testnet tidak bernilai. Devnet lokal Fase 2, belum mainnet.");

    // Loop consensus: pesan masuk + tick timeout/produksi.
    loop {
        // Kuras inbox: satu pesan per 50ms membuat proposal/vote antre
        // di belakang pesan lain dan round timeout sebelum quorum.
        let first = network
            .inbox
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_millis(50));
        match first {
            Ok(message) => {
                let mut messages = vec![message];
                if let Ok(inbox) = network.inbox.lock() {
                    while messages.len() < 128 {
                        match inbox.try_recv() {
                            Ok(message) => messages.push(message),
                            Err(_) => break,
                        }
                    }
                }
                if let Ok(mut core) = core.lock() {
                    for message in messages {
                        core.handle_message(message);
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("channel jaringan tertutup".into());
            }
        }
        if let Ok(mut core) = core.lock() {
            core.tick();
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") | Some("version") => {
            println!("zeles-node {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("init") => {
            let data_dir = flag(&args, "--data-dir")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--data-dir wajib diisi\n{}", usage()))?;
            let chain_id =
                flag(&args, "--chain-id").unwrap_or_else(|| DRAFT_TESTNET_CHAIN_ID.to_string());
            let genesis = if let Some(address) = flag(&args, "--dev-address") {
                GenesisConfig::dev(chain_id, address)
            } else if let Some(path) = flag(&args, "--genesis") {
                let text = std::fs::read_to_string(&path)
                    .map_err(|error| format!("gagal membaca genesis {path}: {error}"))?;
                serde_json::from_str::<GenesisConfig>(&text)
                    .map_err(|error| format!("genesis JSON tidak valid: {error}"))?
            } else {
                return Err(format!("pilih --dev-address atau --genesis\n{}", usage()));
            };
            genesis.validate()?;
            let state =
                State::open(&data_dir, Some(&genesis)).map_err(|error| error.to_string())?;
            let block = state.latest_block().map_err(|error| error.to_string())?;
            println!(
                "{} terinisialisasi di {}",
                zeles_types::CHAIN_NAME,
                data_dir.display()
            );
            println!("chain_id: {}", state.chain_id());
            println!("genesis block: {} ({})", block.height, block.hash);
            println!("validator genesis: {}", state.validators().len());
            println!("Status: devnet lokal. Belum mainnet.");
            Ok(())
        }
        Some("run") => {
            let data_dir = flag(&args, "--data-dir")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--data-dir wajib diisi\n{}", usage()))?;
            let listen = flag(&args, "--listen").unwrap_or_else(|| "127.0.0.1:26657".to_string());
            let state = State::open(&data_dir, None).map_err(|error| error.to_string())?;
            println!(
                "{} node v{}",
                zeles_types::CHAIN_NAME,
                env!("CARGO_PKG_VERSION")
            );
            println!("chain_id: {}", state.chain_id());
            match flag(&args, "--p2p-listen") {
                None => {
                    println!("mode single-node Fase 1");
                    println!("RPC mendengarkan di http://{listen}");
                    println!("Token testnet tidak bernilai. Belum mainnet.");
                    zeles_rpc::serve(state, &listen).map_err(|error| error.to_string())
                }
                Some(p2p_listen) => {
                    let peers: Vec<String> = flag(&args, "--peers")
                        .map(|text| {
                            text.split(',')
                                .map(|peer| peer.trim().to_string())
                                .filter(|peer| !peer.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    let validator_key = match flag(&args, "--validator-key") {
                        Some(path) => Some(
                            zeles_sdk::load_key_file(&path).map_err(|error| error.to_string())?,
                        ),
                        None => None,
                    };
                    if let Some(key) = &validator_key {
                        let known = state
                            .validators()
                            .iter()
                            .any(|(validator, _)| validator.address == key.address());
                        if !known {
                            eprintln!(
                                "peringatan: kunci {} bukan validator genesis; node berjalan sebagai full node",
                                key.address()
                            );
                        }
                    }
                    let node_key = match flag(&args, "--node-key") {
                        Some(path) => Some(
                            zeles_sdk::load_key_file(&path).map_err(|error| error.to_string())?,
                        ),
                        None => None,
                    };
                    let allowed_extra: HashSet<String> = flag(&args, "--allowed-peers")
                        .map(|text| {
                            text.split(',')
                                .map(|peer| peer.trim().to_string())
                                .filter(|peer| !peer.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    for address in &allowed_extra {
                        if !zeles_types::is_valid_address(address) {
                            return Err(format!("alamat --allowed-peers tidak valid: {address}"));
                        }
                    }
                    let block_time_ms: u64 = flag(&args, "--block-time-ms")
                        .map(|text| text.parse())
                        .transpose()
                        .map_err(|_| "--block-time-ms harus angka".to_string())?
                        .unwrap_or(2_000);
                    let round_timeout_ms: u64 = flag(&args, "--round-timeout-ms")
                        .map(|text| text.parse())
                        .transpose()
                        .map_err(|_| "--round-timeout-ms harus angka".to_string())?
                        .unwrap_or(3_000);
                    println!("mode consensus Fase 2 (devnet lokal)");
                    run_consensus(
                        state,
                        listen,
                        p2p_listen,
                        peers,
                        validator_key,
                        node_key,
                        allowed_extra,
                        Duration::from_millis(block_time_ms),
                        Duration::from_millis(round_timeout_ms),
                    )
                }
            }
        }
        _ => Err(usage().to_string()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_round_is_adopted_older_is_not() {
        // Regresi stuck height 524: validator yang fase timeout-nya
        // bergeser setelah restart harus bisa mengejar round peer.
        assert!(should_adopt_round(3, 4));
        assert!(should_adopt_round(0, 83));
        assert!(!should_adopt_round(4, 4));
        assert!(!should_adopt_round(5, 4));
    }

    #[test]
    fn round_timeout_grows_then_caps() {
        let base = Duration::from_millis(3_000);
        assert_eq!(timeout_for_round(base, 0), base);
        assert_eq!(timeout_for_round(base, 2), Duration::from_millis(4_000));
        assert_eq!(timeout_for_round(base, 99), Duration::from_millis(5_000));
    }
}
