//! Node ZELES CHAIN Fase 1: devnet single-node.
//!
//! Perintah:
//! - `zeles-node init --data-dir DIR --dev-address zel...`
//! - `zeles-node init --data-dir DIR --genesis genesis.json`
//! - `zeles-node run --data-dir DIR [--listen 127.0.0.1:26657]`
//!
//! Ini bukan consensus multi-validator dan bukan mainnet. Validator,
//! staking, dan gossip adalah Fase 2.
use std::path::PathBuf;
use std::process::ExitCode;
use zeles_state::State;
use zeles_types::{GenesisConfig, DRAFT_TESTNET_CHAIN_ID};

fn usage() -> &'static str {
    "Penggunaan:\n  zeles-node init --data-dir DIR (--dev-address zel... | --genesis FILE) [--chain-id ID]\n  zeles-node run --data-dir DIR [--listen HOST:PORT]\n  zeles-node --version"
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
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
            println!("Status: devnet single-node Fase 1. Belum mainnet.");
            Ok(())
        }
        Some("run") => {
            let data_dir = flag(&args, "--data-dir")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--data-dir wajib diisi\n{}", usage()))?;
            let listen = flag(&args, "--listen").unwrap_or_else(|| "127.0.0.1:26657".to_string());
            let state = State::open(&data_dir, None).map_err(|error| error.to_string())?;
            println!(
                "{} node v{} — devnet single-node Fase 1",
                zeles_types::CHAIN_NAME,
                env!("CARGO_PKG_VERSION")
            );
            println!("chain_id: {}", state.chain_id());
            println!("RPC mendengarkan di http://{listen}");
            println!("Token testnet tidak bernilai. Belum mainnet.");
            zeles_rpc::serve(state, &listen).map_err(|error| error.to_string())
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
