//! Contoh token ZRC-20 ZELES. Lihat `docs/contracts.md` untuk standar.
//!
//! Init args JSON: `{"name":"ZELES Test Token","symbol":"ZTT",
//! "decimals":9,"total_supply":"1000000"}`. Seluruh supply awal dicetak
//! ke deployer; tidak ada mint setelah init.
//! Method: `transfer`, `balance_of`, `total_supply`, `approve`,
//! `allowance`, `transfer_from`, `metadata`. Jumlah adalah string u128
//! dalam base unit token agar aman untuk klien JavaScript.

use zeles_contract as z;

fn parse_args(bytes: &[u8]) -> Result<serde_json::Value, String> {
    if bytes.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(bytes).map_err(|error| format!("args JSON tidak valid: {error}"))
}

fn amount_arg(args: &serde_json::Value, field: &str) -> Result<u128, String> {
    match args.get(field) {
        Some(serde_json::Value::String(text)) => text
            .parse::<u128>()
            .map_err(|_| format!("{field} bukan jumlah u128 yang valid")),
        Some(serde_json::Value::Number(number)) => number
            .as_u64()
            .map(u128::from)
            .ok_or_else(|| format!("{field} bukan jumlah yang valid")),
        _ => Err(format!("{field} wajib diisi sebagai string jumlah")),
    }
}

fn address_arg(args: &serde_json::Value, field: &str) -> Result<String, String> {
    let address = args
        .get(field)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("{field} wajib diisi"))?
        .to_string();
    if address.len() != 71 || !address.starts_with("zel") {
        return Err(format!("alamat {field} tidak valid: {address}"));
    }
    Ok(address)
}

fn balance_key(address: &str) -> Vec<u8> {
    format!("bal:{address}").into_bytes()
}

fn allowance_key(owner: &str, spender: &str) -> Vec<u8> {
    format!("allow:{owner}:{spender}").into_bytes()
}

fn balance(address: &str) -> u128 {
    z::storage_get_u128(&balance_key(address))
}

fn set_balance(address: &str, value: u128) {
    z::storage_set_u128(&balance_key(address), value);
}

fn move_tokens(from: &str, to: &str, amount: u128) -> Result<(), String> {
    let from_balance = balance(from);
    if from_balance < amount {
        return Err(format!(
            "saldo token tidak cukup: punya {from_balance}, transfer {amount}"
        ));
    }
    set_balance(from, from_balance - amount);
    let to_balance = balance(to)
        .checked_add(amount)
        .ok_or_else(|| "saldo token penerima overflow".to_string())?;
    set_balance(to, to_balance);
    z::event_json(&format!(
        "{{\"event\":\"Transfer\",\"from\":\"{from}\",\"to\":\"{to}\",\"amount\":\"{amount}\"}}"
    ));
    Ok(())
}

fn init() -> Result<(), String> {
    let args = parse_args(&z::input())?;
    let name = args
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("ZELES Token")
        .to_string();
    let symbol = args
        .get("symbol")
        .and_then(|v| v.as_str())
        .unwrap_or("ZTK")
        .to_string();
    let decimals = args.get("decimals").and_then(|v| v.as_u64()).unwrap_or(9);
    let total_supply = amount_arg(&args, "total_supply")?;
    z::storage_set_string(b"meta:name", &name);
    z::storage_set_string(b"meta:symbol", &symbol);
    z::storage_set_u64(b"meta:decimals", decimals);
    z::storage_set_u128(b"total_supply", total_supply);
    set_balance(&z::caller(), total_supply);
    z::event_json(&format!(
        "{{\"event\":\"Transfer\",\"from\":\"\",\"to\":\"{}\",\"amount\":\"{total_supply}\"}}",
        z::caller()
    ));
    z::result_json(&format!(
        "{{\"name\":\"{name}\",\"symbol\":\"{symbol}\",\"decimals\":{decimals},\"total_supply\":\"{total_supply}\"}}"
    ));
    Ok(())
}

fn call() -> Result<(), String> {
    let (method, args_bytes) = z::method_and_args();
    let args = parse_args(&args_bytes)?;
    match method.as_str() {
        "transfer" => {
            let to = address_arg(&args, "to")?;
            let amount = amount_arg(&args, "amount")?;
            move_tokens(&z::caller(), &to, amount)?;
            z::result_json(&format!("{{\"balance\":\"{}\"}}", balance(&z::caller())));
            Ok(())
        }
        "balance_of" => {
            let address = address_arg(&args, "address")?;
            z::result_json(&format!(
                "{{\"address\":\"{address}\",\"balance\":\"{}\"}}",
                balance(&address)
            ));
            Ok(())
        }
        "total_supply" => {
            z::result_json(&format!(
                "{{\"total_supply\":\"{}\"}}",
                z::storage_get_u128(b"total_supply")
            ));
            Ok(())
        }
        "approve" => {
            let spender = address_arg(&args, "spender")?;
            let amount = amount_arg(&args, "amount")?;
            z::storage_set_u128(&allowance_key(&z::caller(), &spender), amount);
            z::event_json(&format!(
                "{{\"event\":\"Approval\",\"owner\":\"{}\",\"spender\":\"{spender}\",\"amount\":\"{amount}\"}}",
                z::caller()
            ));
            z::result_json(&format!("{{\"allowance\":\"{amount}\"}}"));
            Ok(())
        }
        "allowance" => {
            let owner = address_arg(&args, "owner")?;
            let spender = address_arg(&args, "spender")?;
            z::result_json(&format!(
                "{{\"allowance\":\"{}\"}}",
                z::storage_get_u128(&allowance_key(&owner, &spender))
            ));
            Ok(())
        }
        "transfer_from" => {
            let from = address_arg(&args, "from")?;
            let to = address_arg(&args, "to")?;
            let amount = amount_arg(&args, "amount")?;
            let key = allowance_key(&from, &z::caller());
            let allowed = z::storage_get_u128(&key);
            if allowed < amount {
                return Err(format!(
                    "allowance tidak cukup: diizinkan {allowed}, transfer {amount}"
                ));
            }
            z::storage_set_u128(&key, allowed - amount);
            move_tokens(&from, &to, amount)?;
            z::result_json(&format!("{{\"balance\":\"{}\"}}", balance(&from)));
            Ok(())
        }
        "metadata" => {
            z::result_json(&format!(
                "{{\"name\":\"{}\",\"symbol\":\"{}\",\"decimals\":{},\"total_supply\":\"{}\"}}",
                z::storage_get_string(b"meta:name").unwrap_or_default(),
                z::storage_get_string(b"meta:symbol").unwrap_or_default(),
                z::storage_get_u64(b"meta:decimals"),
                z::storage_get_u128(b"total_supply")
            ));
            Ok(())
        }
        other => Err(format!("method tidak dikenal: {other}")),
    }
}

z::export_contract!(init = init, call = call);
