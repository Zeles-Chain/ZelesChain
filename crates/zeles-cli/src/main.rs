//! CLI `zeles` Fase 1: kunci, health, saldo, dan transfer devnet.
//!
//! Staking, deploy contract, dan klaim faucet menyusul pada fase berikutnya.

use std::path::PathBuf;
use std::process::ExitCode;
use zeles_crypto::KeypairZeles;
use zeles_sdk::{load_key_file, save_key_file, Client, DRAFT_DEFAULT_RPC};
use zeles_types::{format_zel_amount, parse_zel_amount};

fn usage() -> &'static str {
    "Penggunaan:\n  zeles key new <file.sk>\n  zeles key address <file.sk>\n  zeles health [--rpc URL]\n  zeles balance <zel...> [--rpc URL]\n  zeles transfer --key <file.sk> --to <zel...> --amount <ZEL> [--fee <ZEL>] [--rpc URL]\n  zeles --version"
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
}

fn rpc_client(args: &[String]) -> Result<Client, String> {
    let url = flag(args, "--rpc")
        .or_else(|| std::env::var("ZELES_RPC").ok())
        .unwrap_or_else(|| DRAFT_DEFAULT_RPC.to_string());
    Client::new(url).map_err(|error| error.to_string())
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") | Some("version") => {
            println!("zeles {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("key") => match args.get(1).map(String::as_str) {
            Some("new") => {
                let path = args
                    .get(2)
                    .map(PathBuf::from)
                    .ok_or_else(|| format!("path file kunci wajib diisi\n{}", usage()))?;
                let keypair = KeypairZeles::generate().map_err(|error| error.to_string())?;
                save_key_file(&path, &keypair).map_err(|error| error.to_string())?;
                println!("Alamat: {}", keypair.address());
                println!("File kunci: {}", path.display());
                println!(
                    "PERINGATAN: file ini berisi seed rahasia. Siapa pun yang memilikinya \
                     menguasai akun. Simpan offline, jangan commit, jangan bagikan."
                );
                Ok(())
            }
            Some("address") | Some("show") => {
                let path = args
                    .get(2)
                    .map(PathBuf::from)
                    .ok_or_else(|| format!("path file kunci wajib diisi\n{}", usage()))?;
                let keypair = load_key_file(&path).map_err(|error| error.to_string())?;
                println!("{}", keypair.address());
                Ok(())
            }
            _ => Err(usage().to_string()),
        },
        Some("health") => {
            let client = rpc_client(&args)?;
            let health = client.health().map_err(|error| error.to_string())?;
            println!("status: {}", health.status);
            println!("chain_id: {}", health.chain_id);
            println!("latest_height: {}", health.latest_height);
            println!("latest_block_hash: {}", health.latest_block_hash);
            Ok(())
        }
        Some("balance") => {
            let address = args
                .get(1)
                .ok_or_else(|| format!("alamat wajib diisi\n{}", usage()))?;
            let client = rpc_client(&args)?;
            let balance = client.balance(address).map_err(|error| error.to_string())?;
            println!("Alamat: {}", balance.address);
            println!(
                "Saldo: {} ZEL ({} base unit)",
                balance.balance_zel, balance.balance_base_units
            );
            println!("Nonce: {}", balance.nonce);
            Ok(())
        }
        Some("transfer") => {
            let key_path = flag(&args, "--key")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--key wajib diisi\n{}", usage()))?;
            let to = flag(&args, "--to").ok_or_else(|| format!("--to wajib diisi\n{}", usage()))?;
            let amount_text = flag(&args, "--amount")
                .ok_or_else(|| format!("--amount wajib diisi\n{}", usage()))?;
            let fee_text = flag(&args, "--fee").unwrap_or_else(|| "0".to_string());
            let amount = parse_zel_amount(&amount_text).map_err(|error| error.to_string())?;
            let fee = parse_zel_amount(&fee_text).map_err(|error| error.to_string())?;
            let keypair = load_key_file(&key_path).map_err(|error| error.to_string())?;
            let client = rpc_client(&args)?;
            let result = client
                .transfer(&keypair, &to, amount, fee)
                .map_err(|error| error.to_string())?;
            println!(
                "Transfer {} ZEL (fee {} ZEL) dari {} ke {}",
                format_zel_amount(amount),
                format_zel_amount(fee),
                keypair.address(),
                to
            );
            println!("tx_id: {}", result.tx_id);
            println!("height: {}", result.height);
            println!("block_hash: {}", result.block_hash);
            Ok(())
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
