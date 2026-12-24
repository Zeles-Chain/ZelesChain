//! Contoh contract ZELES: counter.
//!
//! Init args JSON: `{"initial": 41}` (opsional).
//! Method: `increment` args `{"by": 1}` (by opsional), `get`/`value`
//! (view), `reset` (hanya deployer). Hasil JSON: `{"value": N}`.

use zeles_contract as z;

const COUNT: &[u8] = b"count";
const OWNER: &[u8] = b"owner";

fn parse_args(bytes: &[u8]) -> Result<serde_json::Value, String> {
    if bytes.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(bytes).map_err(|error| format!("args JSON tidak valid: {error}"))
}

fn value() -> u64 {
    z::storage_get_u64(COUNT)
}

fn result_value() {
    z::result_json(&format!("{{\"value\":{}}}", value()));
}

fn init() -> Result<(), String> {
    let args = parse_args(&z::input())?;
    let initial = args.get("initial").and_then(|v| v.as_u64()).unwrap_or(0);
    z::storage_set_u64(COUNT, initial);
    z::storage_set_string(OWNER, &z::caller());
    z::event_json(&format!(
        "{{\"event\":\"init\",\"owner\":\"{}\",\"value\":{initial}}}",
        z::caller()
    ));
    result_value();
    Ok(())
}

fn call() -> Result<(), String> {
    let (method, args_bytes) = z::method_and_args();
    let args = parse_args(&args_bytes)?;
    match method.as_str() {
        "increment" => {
            let by = args.get("by").and_then(|v| v.as_u64()).unwrap_or(1);
            let next = value()
                .checked_add(by)
                .ok_or_else(|| "counter overflow".to_string())?;
            z::storage_set_u64(COUNT, next);
            z::event_json(&format!(
                "{{\"event\":\"increment\",\"by\":{by},\"value\":{next},\"caller\":\"{}\"}}",
                z::caller()
            ));
            result_value();
            Ok(())
        }
        "get" | "value" => {
            result_value();
            Ok(())
        }
        "reset" => {
            if z::storage_get_string(OWNER).as_deref() != Some(z::caller().as_str()) {
                return Err("hanya deployer yang dapat reset counter".into());
            }
            z::storage_set_u64(COUNT, 0);
            z::event_json("{\"event\":\"reset\",\"value\":0}");
            result_value();
            Ok(())
        }
        other => Err(format!("method tidak dikenal: {other}")),
    }
}

z::export_contract!(init = init, call = call);
