//! CLI `zeles`: kunci, health, saldo, transfer, dan staking devnet.
//!
//! Deploy contract dan klaim faucet menyusul pada fase berikutnya.

use std::path::PathBuf;
use std::process::ExitCode;
use zeles_crypto::KeypairZeles;
use zeles_sdk::{load_key_file, save_key_file, Client, DRAFT_DEFAULT_RPC};
use zeles_types::{format_zel_amount, parse_zel_amount, DoubleSignEvidence, Vote, VoteKind};

fn usage() -> &'static str {
    "Penggunaan:\n  zeles key new <file.sk>\n  zeles key address <file.sk>\n  zeles key show <file.sk>\n  zeles health [--rpc URL]\n  zeles balance <zel...> [--rpc URL]\n  zeles transfer --key <file.sk> --to <zel...> --amount <ZEL> [--fee <ZEL>] [--rpc URL]\n  zeles validators [--rpc URL]\n  zeles staking <zel...> [--rpc URL]\n  zeles delegate --key <file.sk> --validator <zel...> --amount <ZEL> [--fee <ZEL>] [--rpc URL]\n  zeles undelegate --key <file.sk> --validator <zel...> --amount <ZEL> [--fee <ZEL>] [--rpc URL]\n  zeles claim-reward --key <file.sk> --validator <zel...> [--fee <ZEL>] [--rpc URL]\n  zeles test-double-sign --key <file.sk> [--rpc URL]  (TEST ONLY)\n  zeles --version"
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
            Some("address") => {
                let path = args
                    .get(2)
                    .map(PathBuf::from)
                    .ok_or_else(|| format!("path file kunci wajib diisi\n{}", usage()))?;
                let keypair = load_key_file(&path).map_err(|error| error.to_string())?;
                println!("{}", keypair.address());
                Ok(())
            }
            Some("show") => {
                let path = args
                    .get(2)
                    .map(PathBuf::from)
                    .ok_or_else(|| format!("path file kunci wajib diisi\n{}", usage()))?;
                let keypair = load_key_file(&path).map_err(|error| error.to_string())?;
                println!("Alamat: {}", keypair.address());
                println!("Public key: {}", keypair.public_key_hex());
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
            println!("height: {}", result.height.unwrap_or(0));
            println!(
                "block_hash: {}",
                result.block_hash.as_deref().unwrap_or("-")
            );
            Ok(())
        }
        Some("validators") => {
            let client = rpc_client(&args)?;
            let value = client.validators().map_err(|error| error.to_string())?;
            println!(
                "chain_id: {}",
                value
                    .get("chain_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
            );
            if let Some(validators) = value.get("validators").and_then(|v| v.as_array()) {
                for validator in validators {
                    println!(
                        "{} stake {} ZEL{}",
                        validator
                            .get("address")
                            .and_then(|v| v.as_str())
                            .unwrap_or("-"),
                        validator
                            .get("total_stake_zel")
                            .and_then(|v| v.as_str())
                            .unwrap_or("-"),
                        if validator.get("jailed").and_then(|v| v.as_bool()) == Some(true) {
                            " [JAILED]"
                        } else {
                            ""
                        }
                    );
                }
            }
            Ok(())
        }
        Some("staking") => {
            let address = args
                .get(1)
                .ok_or_else(|| format!("alamat wajib diisi\n{}", usage()))?;
            let client = rpc_client(&args)?;
            let value = client.staking(address).map_err(|error| error.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&value).unwrap_or_default()
            );
            Ok(())
        }
        Some("delegate") | Some("undelegate") => {
            let command = args[0].clone();
            let key_path = flag(&args, "--key")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--key wajib diisi\n{}", usage()))?;
            let validator = flag(&args, "--validator")
                .ok_or_else(|| format!("--validator wajib diisi\n{}", usage()))?;
            let amount_text = flag(&args, "--amount")
                .ok_or_else(|| format!("--amount wajib diisi\n{}", usage()))?;
            let fee_text = flag(&args, "--fee").unwrap_or_else(|| "0".to_string());
            let amount = parse_zel_amount(&amount_text).map_err(|error| error.to_string())?;
            let fee = parse_zel_amount(&fee_text).map_err(|error| error.to_string())?;
            let keypair = load_key_file(&key_path).map_err(|error| error.to_string())?;
            let client = rpc_client(&args)?;
            let result = if command == "delegate" {
                client.delegate(&keypair, &validator, amount, fee)
            } else {
                client.undelegate(&keypair, &validator, amount, fee)
            }
            .map_err(|error| error.to_string())?;
            println!(
                "{} {} ZEL {} validator {}",
                command,
                format_zel_amount(amount),
                if command == "delegate" { "ke" } else { "dari" },
                validator
            );
            println!("tx_id: {}", result.tx_id);
            println!("height: {}", result.height.unwrap_or(0));
            Ok(())
        }
        Some("claim-reward") => {
            let key_path = flag(&args, "--key")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--key wajib diisi\n{}", usage()))?;
            let validator = flag(&args, "--validator")
                .ok_or_else(|| format!("--validator wajib diisi\n{}", usage()))?;
            let fee_text = flag(&args, "--fee").unwrap_or_else(|| "0".to_string());
            let fee = parse_zel_amount(&fee_text).map_err(|error| error.to_string())?;
            let keypair = load_key_file(&key_path).map_err(|error| error.to_string())?;
            let client = rpc_client(&args)?;
            let result = client
                .claim_reward(&keypair, &validator, fee)
                .map_err(|error| error.to_string())?;
            println!("Reward dari validator {validator} di-claim");
            println!("tx_id: {}", result.tx_id);
            println!("height: {}", result.height.unwrap_or(0));
            Ok(())
        }
        Some("test-double-sign") => {
            // TEST ONLY: membuat dua prevote bertentangan dari kunci
            // validator uji dan mengirimnya sebagai bukti ke node.
            // Jangan pernah jalankan dengan kunci validator sungguhan:
            // validator akan di-slash dan di-jail.
            let key_path = flag(&args, "--key")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--key wajib diisi\n{}", usage()))?;
            let keypair = load_key_file(&key_path).map_err(|error| error.to_string())?;
            let client = rpc_client(&args)?;
            let health = client.health().map_err(|error| error.to_string())?;
            let height = health.latest_height + 1;
            let make_vote = |hash: &str| -> Result<Vote, String> {
                let mut vote = Vote::unsigned(
                    health.chain_id.clone(),
                    height,
                    0,
                    VoteKind::Prevote,
                    hash,
                    keypair.address(),
                );
                keypair.sign_vote(&mut vote).map_err(|e| e.to_string())?;
                Ok(vote)
            };
            let evidence = DoubleSignEvidence {
                vote_a: make_vote(&"aa".repeat(32))?,
                vote_b: make_vote(&"bb".repeat(32))?,
            };
            let result = client
                .submit_evidence(&evidence)
                .map_err(|error| error.to_string())?;
            println!("TEST ONLY: bukti double-sign terkirim");
            println!(
                "{}",
                serde_json::to_string_pretty(&result).unwrap_or_default()
            );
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
