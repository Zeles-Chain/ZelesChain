//! CLI `zeles`: kunci, health, saldo, transfer, staking, dan contract
//! (deploy/call/view) devnet. Klaim faucet menyusul pada fase berikutnya.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use zeles_crypto::{generate_mnemonic, keypair_from_mnemonic};
use zeles_sdk::{
    contract_max_fee, load_key_file, save_key_file, Client, SubmitResult, DRAFT_DEFAULT_GAS_LIMIT,
    DRAFT_DEFAULT_RPC,
};
use zeles_types::{format_zel_amount, parse_zel_amount, DoubleSignEvidence, Vote, VoteKind};

/// Keterangan jail untuk daftar validator, mis.
/// " [JAILED downtime, unjail mulai height 1234]" / " [JAILED permanen]".
fn jail_suffix(validator: &serde_json::Value) -> String {
    if validator.get("jailed").and_then(|v| v.as_bool()) != Some(true) {
        return String::new();
    }
    if validator.get("jail_permanent").and_then(|v| v.as_bool()) == Some(true) {
        return " [JAILED permanen: double-sign]".to_string();
    }
    let reason = validator
        .get("jail_reason")
        .and_then(|v| v.as_str())
        .unwrap_or("downtime");
    match validator
        .get("jailed_until_height")
        .and_then(|v| v.as_u64())
    {
        Some(until) => format!(" [JAILED {reason}, unjail mulai height {until}]"),
        None => format!(" [JAILED {reason}, dapat di-unjail]"),
    }
}

fn usage() -> &'static str {
    "Penggunaan:\n  zeles key new <file.sk> [--account N] [--passphrase-env VAR]\n  zeles key restore <file.sk> [--account N] [--passphrase-env VAR]  (seed phrase dibaca dari stdin)\n  zeles key address <file.sk>\n  zeles key show <file.sk>\n  zeles health [--rpc URL]\n  zeles balance <zel...> [--rpc URL]\n  zeles transfer --key <file.sk> --to <zel...> --amount <ZEL> [--fee <ZEL>] [--rpc URL]\n  zeles validators [--rpc URL]\n  zeles staking <zel...> [--rpc URL]\n  zeles delegate --key <file.sk> --validator <zel...> --amount <ZEL> [--fee <ZEL>] [--rpc URL]\n  zeles undelegate --key <file.sk> --validator <zel...> --amount <ZEL> [--fee <ZEL>] [--rpc URL]\n  zeles claim-reward --key <file.sk> --validator <zel...> [--fee <ZEL>] [--rpc URL]\n  zeles unjail --key <file.sk> [--fee <ZEL>] [--rpc URL]  (validator jailed downtime, setelah masa jail)\n  zeles deploy --key <file.sk> --wasm <file.wasm> [--init-args '<JSON>'] [--attached <ZEL>] [--gas N] [--fee <ZEL>] [--rpc URL]\n  zeles call --key <file.sk> --contract <zel...> --method <nama> [--args '<JSON>'] [--attached <ZEL>] [--gas N] [--fee <ZEL>] [--rpc URL]\n  zeles view --contract <zel...> --method <nama> [--args '<JSON>'] [--rpc URL]\n  zeles contract <zel...> [--rpc URL]\n  zeles test-double-sign --key <file.sk> [--rpc URL]  (TEST ONLY)\n  zeles --version"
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

fn print_outcome(result: &SubmitResult) {
    println!("tx_id: {}", result.tx_id);
    println!("height: {}", result.height.unwrap_or(0));
    if let Some(outcome) = &result.outcome {
        println!("status: {}", outcome.status);
        println!("gas_used: {}", outcome.gas_used);
        println!(
            "fee_charged: {} ZEL ({} base unit)",
            format_zel_amount(outcome.fee_charged),
            outcome.fee_charged
        );
        if let Some(address) = &outcome.contract_address {
            println!("contract_address: {address}");
        }
        if let Some(return_value) = &outcome.return_value {
            if let Some(bytes) = zeles_types::hex_decode(return_value) {
                if let Ok(text) = String::from_utf8(bytes) {
                    if !text.is_empty() {
                        println!("return: {text}");
                    }
                }
            }
        }
        for event in &outcome.events {
            println!("event: {event}");
        }
        for log in &outcome.logs {
            println!("log: {log}");
        }
        if let Some(error) = &outcome.error {
            println!("error: {error}");
        }
    }
}

fn gas_and_fee(args: &[String]) -> Result<(u64, u128), String> {
    let gas: u64 = match flag(args, "--gas") {
        Some(text) => text
            .parse()
            .map_err(|_| format!("--gas tidak valid: {text}"))?,
        None => DRAFT_DEFAULT_GAS_LIMIT,
    };
    let fee = match flag(args, "--fee") {
        Some(text) => parse_zel_amount(&text).map_err(|error| error.to_string())?,
        None => contract_max_fee(gas),
    };
    Ok((gas, fee))
}

/// Argumen `key new` / `key restore`: path file kunci, index akun, dan
/// passphrase. Passphrase hanya boleh datang dari environment variable yang
/// disebut namanya lewat `--passphrase-env`, tidak pernah dari argv (argv
/// terlihat proses lain dan tersimpan di history shell). Seed phrase juga
/// tidak pernah diterima lewat argv.
fn parse_key_args(args: &[String]) -> Result<(PathBuf, u32, String), String> {
    let path = args
        .get(2)
        .filter(|value| !value.starts_with("--"))
        .map(PathBuf::from)
        .ok_or_else(|| format!("path file kunci wajib diisi\n{}", usage()))?;
    let mut account: u32 = 0;
    let mut passphrase = String::new();
    let mut rest = args[3..].iter();
    while let Some(flag_name) = rest.next() {
        match flag_name.as_str() {
            "--account" => {
                let value = rest
                    .next()
                    .ok_or_else(|| "--account wajib diikuti nomor akun".to_string())?;
                account = value
                    .parse::<u32>()
                    .map_err(|_| format!("--account tidak valid: {value}"))?;
            }
            "--passphrase-env" => {
                let var_name = rest
                    .next()
                    .ok_or_else(|| "--passphrase-env wajib diikuti nama variabel".to_string())?;
                passphrase = std::env::var(var_name).map_err(|_| {
                    format!("environment variable {var_name} tidak terisi (passphrase kosong tidak diasumsikan)")
                })?;
            }
            "--passphrase" => {
                return Err(
                    "passphrase tidak boleh lewat argv; pakai --passphrase-env NAMA_VAR"
                        .to_string(),
                );
            }
            other => {
                return Err(format!("argumen tidak dikenal: {other}\n{}", usage()));
            }
        }
    }
    Ok((path, account, passphrase))
}

/// Memastikan file kunci belum ada sebelum phrase dibuat/diminta, agar
/// kegagalan tidak mencetak seed phrase baru yang membingungkan.
fn ensure_key_file_absent(path: &PathBuf) -> Result<(), String> {
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(format!(
            "file kunci {} sudah ada; menolak menimpa. Pilih path lain.",
            path.display()
        ));
    }
    Ok(())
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
                let (path, account, passphrase) = parse_key_args(&args)?;
                // Cek dulu sebelum membuat/mencetak phrase apa pun.
                ensure_key_file_absent(&path)?;
                let (phrase, _) = generate_mnemonic().map_err(|error| error.to_string())?;
                let keypair = keypair_from_mnemonic(&phrase, &passphrase, account)
                    .map_err(|error| error.to_string())?;
                // Simpan file kunci dulu (create_new, 0600, tolak timpa);
                // phrase hanya dicetak setelah file berhasil dibuat.
                save_key_file(&path, &keypair).map_err(|error| error.to_string())?;
                println!(
                    "PERINGATAN KERAS: seed phrase 24 kata di bawah ini adalah kunci utama \
                     akunmu. Siapa pun yang memilikinya menguasai seluruh dana, tanpa \
                     kecuali. Tulis di kertas dan simpan offline. JANGAN difoto, \
                     di-screenshot, diketik di website mana pun, atau dibagikan ke siapa \
                     pun — termasuk yang mengaku tim ZELES. Jika seed phrase hilang, akun \
                     tidak bisa dipulihkan oleh siapa pun."
                );
                if !passphrase.is_empty() {
                    println!(
                        "Catatan: akun ini juga dilindungi passphrase; restore tanpa \
                         passphrase yang sama menghasilkan alamat yang berbeda."
                    );
                }
                println!("Seed phrase (24 kata):");
                println!("{phrase}");
                println!("Alamat: {}", keypair.address());
                println!("Akun: {account}");
                println!("File kunci: {}", path.display());
                println!(
                    "PERINGATAN: file kunci berisi seed turunan akun ini. Simpan offline, \
                     jangan commit, jangan bagikan."
                );
                Ok(())
            }
            Some("restore") => {
                let (path, account, passphrase) = parse_key_args(&args)?;
                ensure_key_file_absent(&path)?;
                // Phrase hanya dari stdin, tidak pernah dari argv.
                eprint!("Masukkan seed phrase 24 kata: ");
                std::io::stderr().flush().ok();
                let mut line = String::new();
                std::io::stdin()
                    .lock()
                    .read_line(&mut line)
                    .map_err(|error| format!("gagal membaca seed phrase dari stdin: {error}"))?;
                let keypair = keypair_from_mnemonic(line.trim(), &passphrase, account)
                    .map_err(|error| error.to_string())?;
                save_key_file(&path, &keypair).map_err(|error| error.to_string())?;
                println!("Alamat: {}", keypair.address());
                println!("Akun: {account}");
                println!("File kunci: {}", path.display());
                println!(
                    "PERINGATAN: file kunci berisi seed turunan akun ini. Simpan offline, \
                     jangan commit, jangan bagikan."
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
                        jail_suffix(validator)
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
        Some("unjail") => {
            let key_path = flag(&args, "--key")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--key wajib diisi\n{}", usage()))?;
            let fee_text = flag(&args, "--fee").unwrap_or_else(|| "0".to_string());
            let fee = parse_zel_amount(&fee_text).map_err(|error| error.to_string())?;
            let keypair = load_key_file(&key_path).map_err(|error| error.to_string())?;
            let client = rpc_client(&args)?;
            let result = client
                .unjail(&keypair, fee)
                .map_err(|error| error.to_string())?;
            println!(
                "Validator {} di-unjail, masuk kembali active set",
                keypair.address()
            );
            println!("tx_id: {}", result.tx_id);
            println!("height: {}", result.height.unwrap_or(0));
            Ok(())
        }
        Some("deploy") => {
            let key_path = flag(&args, "--key")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--key wajib diisi\n{}", usage()))?;
            let wasm_path = flag(&args, "--wasm")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--wasm wajib diisi\n{}", usage()))?;
            let code = std::fs::read(&wasm_path)
                .map_err(|error| format!("gagal membaca {}: {error}", wasm_path.display()))?;
            let init_args = flag(&args, "--init-args").unwrap_or_else(|| "{}".to_string());
            let attached =
                parse_zel_amount(&flag(&args, "--attached").unwrap_or_else(|| "0".to_string()))
                    .map_err(|error| error.to_string())?;
            let (gas, fee) = gas_and_fee(&args)?;
            let keypair = load_key_file(&key_path).map_err(|error| error.to_string())?;
            let client = rpc_client(&args)?;
            let result = client
                .deploy_contract(&keypair, &code, init_args.as_bytes(), attached, gas, fee)
                .map_err(|error| error.to_string())?;
            println!(
                "Deploy contract {} byte dari {} (attached {} ZEL, gas limit {gas})",
                code.len(),
                keypair.address(),
                format_zel_amount(attached)
            );
            print_outcome(&result);
            if result.outcome.as_ref().map(|o| o.success()) == Some(false) {
                return Err("deploy contract gagal (lihat outcome di atas)".into());
            }
            Ok(())
        }
        Some("call") => {
            let key_path = flag(&args, "--key")
                .map(PathBuf::from)
                .ok_or_else(|| format!("--key wajib diisi\n{}", usage()))?;
            let contract = flag(&args, "--contract")
                .ok_or_else(|| format!("--contract wajib diisi\n{}", usage()))?;
            let method = flag(&args, "--method")
                .ok_or_else(|| format!("--method wajib diisi\n{}", usage()))?;
            let call_args = flag(&args, "--args").unwrap_or_else(|| "{}".to_string());
            let attached =
                parse_zel_amount(&flag(&args, "--attached").unwrap_or_else(|| "0".to_string()))
                    .map_err(|error| error.to_string())?;
            let (gas, fee) = gas_and_fee(&args)?;
            let keypair = load_key_file(&key_path).map_err(|error| error.to_string())?;
            let client = rpc_client(&args)?;
            let result = client
                .call_contract(
                    &keypair,
                    &contract,
                    &method,
                    call_args.as_bytes(),
                    attached,
                    gas,
                    fee,
                )
                .map_err(|error| error.to_string())?;
            println!("Call {method} pada contract {contract}");
            print_outcome(&result);
            if result.outcome.as_ref().map(|o| o.success()) == Some(false) {
                return Err("call contract gagal (lihat outcome di atas)".into());
            }
            Ok(())
        }
        Some("view") => {
            let contract = flag(&args, "--contract")
                .ok_or_else(|| format!("--contract wajib diisi\n{}", usage()))?;
            let method = flag(&args, "--method")
                .ok_or_else(|| format!("--method wajib diisi\n{}", usage()))?;
            let view_args = flag(&args, "--args").unwrap_or_else(|| "{}".to_string());
            let client = rpc_client(&args)?;
            let value = client
                .view_contract(&contract, &method, view_args.as_bytes())
                .map_err(|error| error.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&value).unwrap_or_default()
            );
            Ok(())
        }
        Some("contract") => {
            let address = args
                .get(1)
                .ok_or_else(|| format!("alamat contract wajib diisi\n{}", usage()))?;
            let client = rpc_client(&args)?;
            let value = client
                .contract_info(address)
                .map_err(|error| error.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&value).unwrap_or_default()
            );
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
