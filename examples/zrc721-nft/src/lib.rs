//! Contoh NFT ZRC-721 ZELES. Lihat `docs/contracts.md` untuk standar.
//!
//! Init args JSON: `{"name":"ZELES Art","symbol":"ZART"}`; deployer
//! adalah minter. Method: `mint` (hanya deployer; args `{"to":"zel...",
//! "token_id":"1","uri":"..."}`), `transfer` (`{"to":"zel...",
//! "token_id":"1"}`), `approve` (`{"spender":"zel...","token_id":"1"}`),
//! `owner_of`, `balance_of`, `token_uri`, `total_supply`, `metadata`.
//! Token ID adalah string alfanumerik/`-`/`_` maksimum 64 karakter dan
//! unik selamanya di contract ini.

use zeles_contract as z;

fn parse_args(bytes: &[u8]) -> Result<serde_json::Value, String> {
    if bytes.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(bytes).map_err(|e| format!("args JSON tidak valid: {e}"))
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

fn token_id_arg(args: &serde_json::Value) -> Result<String, String> {
    let id = args
        .get("token_id")
        .and_then(|v| v.as_str())
        .ok_or("token_id wajib diisi")?
        .to_string();
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!("token_id tidak valid: {id}"));
    }
    Ok(id)
}

fn owner_key(id: &str) -> Vec<u8> {
    format!("owner:{id}").into_bytes()
}
fn balance_key(address: &str) -> Vec<u8> {
    format!("bal:{address}").into_bytes()
}
fn owner_of(id: &str) -> Option<String> {
    z::storage_get_string(&owner_key(id))
}

fn init() -> Result<(), String> {
    let args = parse_args(&z::input())?;
    let name = args
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("ZELES NFT")
        .to_string();
    let symbol = args
        .get("symbol")
        .and_then(|v| v.as_str())
        .unwrap_or("ZNFT")
        .to_string();
    z::storage_set_string(b"meta:name", &name);
    z::storage_set_string(b"meta:symbol", &symbol);
    z::storage_set_string(b"minter", &z::caller());
    z::result_json(&format!("{{\"name\":\"{name}\",\"symbol\":\"{symbol}\"}}"));
    Ok(())
}

fn call() -> Result<(), String> {
    let (method, args_bytes) = z::method_and_args();
    let args = parse_args(&args_bytes)?;
    match method.as_str() {
        "mint" => {
            if z::storage_get_string(b"minter").as_deref() != Some(z::caller().as_str()) {
                return Err("hanya deployer yang dapat mint".into());
            }
            let to = address_arg(&args, "to")?;
            let id = token_id_arg(&args)?;
            if owner_of(&id).is_some() {
                return Err(format!("token_id {id} sudah ada"));
            }
            let uri = args.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            z::storage_set_string(&owner_key(&id), &to);
            z::storage_set_string(format!("uri:{id}").as_bytes(), uri);
            z::storage_set_u64(&balance_key(&to), z::storage_get_u64(&balance_key(&to)) + 1);
            z::storage_set_u64(b"total_supply", z::storage_get_u64(b"total_supply") + 1);
            z::event_json(&format!(
                "{{\"event\":\"Transfer\",\"from\":\"\",\"to\":\"{to}\",\"token_id\":\"{id}\"}}"
            ));
            z::result_json(&format!("{{\"token_id\":\"{id}\",\"owner\":\"{to}\"}}"));
            Ok(())
        }
        "transfer" => {
            let to = address_arg(&args, "to")?;
            let id = token_id_arg(&args)?;
            let owner = owner_of(&id).ok_or_else(|| format!("token_id {id} tidak ditemukan"))?;
            let caller = z::caller();
            let approved = z::storage_get_string(format!("approval:{id}").as_bytes());
            if caller != owner && approved.as_deref() != Some(caller.as_str()) {
                return Err("hanya pemilik atau yang di-approve yang dapat transfer".into());
            }
            z::storage_set_string(&owner_key(&id), &to);
            z::storage_remove(format!("approval:{id}").as_bytes());
            z::storage_set_u64(
                &balance_key(&owner),
                z::storage_get_u64(&balance_key(&owner)).saturating_sub(1),
            );
            z::storage_set_u64(&balance_key(&to), z::storage_get_u64(&balance_key(&to)) + 1);
            z::event_json(&format!(
                "{{\"event\":\"Transfer\",\"from\":\"{owner}\",\"to\":\"{to}\",\"token_id\":\"{id}\"}}"
            ));
            z::result_json(&format!("{{\"token_id\":\"{id}\",\"owner\":\"{to}\"}}"));
            Ok(())
        }
        "approve" => {
            let spender = address_arg(&args, "spender")?;
            let id = token_id_arg(&args)?;
            let owner = owner_of(&id).ok_or_else(|| format!("token_id {id} tidak ditemukan"))?;
            if z::caller() != owner {
                return Err("hanya pemilik yang dapat approve".into());
            }
            z::storage_set_string(format!("approval:{id}").as_bytes(), &spender);
            z::event_json(&format!(
                "{{\"event\":\"Approval\",\"owner\":\"{owner}\",\"spender\":\"{spender}\",\"token_id\":\"{id}\"}}"
            ));
            z::result_json(&format!(
                "{{\"token_id\":\"{id}\",\"approved\":\"{spender}\"}}"
            ));
            Ok(())
        }
        "owner_of" => {
            let id = token_id_arg(&args)?;
            let owner = owner_of(&id).ok_or_else(|| format!("token_id {id} tidak ditemukan"))?;
            z::result_json(&format!("{{\"token_id\":\"{id}\",\"owner\":\"{owner}\"}}"));
            Ok(())
        }
        "balance_of" => {
            let address = address_arg(&args, "address")?;
            z::result_json(&format!(
                "{{\"address\":\"{address}\",\"balance\":{}}}",
                z::storage_get_u64(&balance_key(&address))
            ));
            Ok(())
        }
        "token_uri" => {
            let id = token_id_arg(&args)?;
            if owner_of(&id).is_none() {
                return Err(format!("token_id {id} tidak ditemukan"));
            }
            let uri = z::storage_get_string(format!("uri:{id}").as_bytes()).unwrap_or_default();
            // URI disimpan apa adanya; escape minimal untuk JSON string.
            let uri = uri.replace('\\', "\\\\").replace('"', "\\\"");
            z::result_json(&format!("{{\"token_id\":\"{id}\",\"uri\":\"{uri}\"}}"));
            Ok(())
        }
        "total_supply" => {
            z::result_json(&format!(
                "{{\"total_supply\":{}}}",
                z::storage_get_u64(b"total_supply")
            ));
            Ok(())
        }
        "metadata" => {
            z::result_json(&format!(
                "{{\"name\":\"{}\",\"symbol\":\"{}\",\"total_supply\":{}}}",
                z::storage_get_string(b"meta:name").unwrap_or_default(),
                z::storage_get_string(b"meta:symbol").unwrap_or_default(),
                z::storage_get_u64(b"total_supply")
            ));
            Ok(())
        }
        other => Err(format!("method tidak dikenal: {other}")),
    }
}

z::export_contract!(init = init, call = call);
