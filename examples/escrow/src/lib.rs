//! Contoh escrow ZELES.
//!
//! Deploy dengan attached ZEL sebagai deposit awal. Init args JSON:
//! `{"beneficiary":"zel...","arbiter":"zel..."}` (`arbiter` opsional,
//! default deployer). Method: `deposit` (attached ZEL tambahan dari
//! depositor), `release` (hanya arbiter, seluruh saldo ke beneficiary),
//! `refund` (hanya arbiter, seluruh saldo kembali ke depositor), dan
//! `status` (view).

use zeles_contract as z;

fn parse_args(bytes: &[u8]) -> Result<serde_json::Value, String> {
    if bytes.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(bytes).map_err(|error| format!("args JSON tidak valid: {error}"))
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

fn status_json() -> String {
    format!(
        "{{\"beneficiary\":\"{}\",\"arbiter\":\"{}\",\"depositor\":\"{}\",\"balance_base_units\":\"{}\",\"released\":{}}}",
        z::storage_get_string(b"beneficiary").unwrap_or_default(),
        z::storage_get_string(b"arbiter").unwrap_or_default(),
        z::storage_get_string(b"depositor").unwrap_or_default(),
        z::contract_balance(),
        z::storage_get_u64(b"released") != 0
    )
}

fn init() -> Result<(), String> {
    let args = parse_args(&z::input())?;
    let beneficiary = address_arg(&args, "beneficiary")?;
    let arbiter = match args.get("arbiter").and_then(|v| v.as_str()) {
        Some(address) => address.to_string(),
        None => z::caller(),
    };
    z::storage_set_string(b"beneficiary", &beneficiary);
    z::storage_set_string(b"arbiter", &arbiter);
    z::storage_set_string(b"depositor", &z::caller());
    z::storage_set_u64(b"released", 0);
    z::event_json(&format!(
        "{{\"event\":\"EscrowCreated\",\"beneficiary\":\"{beneficiary}\",\"arbiter\":\"{arbiter}\",\"deposit_base_units\":\"{}\"}}",
        z::attached_value()
    ));
    z::result_json(&status_json());
    Ok(())
}

fn payout(to_key: &[u8], event: &str) -> Result<(), String> {
    if z::storage_get_string(b"arbiter").as_deref() != Some(z::caller().as_str()) {
        return Err("hanya arbiter yang dapat melepas escrow".into());
    }
    if z::storage_get_u64(b"released") != 0 {
        return Err("escrow sudah dilepas".into());
    }
    let to = z::storage_get_string(to_key).ok_or("penerima escrow tidak ditemukan")?;
    let amount = z::contract_balance();
    if amount == 0 {
        return Err("saldo escrow kosong".into());
    }
    z::storage_set_u64(b"released", 1);
    if !z::transfer(&to, amount) {
        return Err("transfer escrow gagal".into());
    }
    z::event_json(&format!(
        "{{\"event\":\"{event}\",\"to\":\"{to}\",\"amount_base_units\":\"{amount}\"}}"
    ));
    z::result_json(&status_json());
    Ok(())
}

fn call() -> Result<(), String> {
    let (method, _args) = z::method_and_args();
    match method.as_str() {
        "deposit" => {
            if z::storage_get_string(b"depositor").as_deref() != Some(z::caller().as_str()) {
                return Err("hanya depositor yang dapat menambah deposit".into());
            }
            if z::attached_value() == 0 {
                return Err("deposit wajib melampirkan ZEL".into());
            }
            z::event_json(&format!(
                "{{\"event\":\"Deposit\",\"amount_base_units\":\"{}\"}}",
                z::attached_value()
            ));
            z::result_json(&status_json());
            Ok(())
        }
        "release" => payout(b"beneficiary", "Released"),
        "refund" => payout(b"depositor", "Refunded"),
        "status" => {
            z::result_json(&status_json());
            Ok(())
        }
        other => Err(format!("method tidak dikenal: {other}")),
    }
}

z::export_contract!(init = init, call = call);
