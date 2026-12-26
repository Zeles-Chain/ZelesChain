//! On-chain ZELES Testnet faucet.
//!
//! The contract holds native ZEL and pays a fixed claim amount to the
//! caller, at most once per cooldown period per address. Eligibility is
//! enforced here, on-chain: `last_claim[address]` is written before the
//! transfer (checks-effects-interactions), so a second claim inside the
//! cooldown reverts regardless of which frontend or relayer submitted it.
//!
//! ZELES contracts see block height, not wall-clock time, so the cooldown
//! is expressed in blocks. The deployed Testnet faucet uses 60 blocks,
//! which is about 60 seconds at the current 1-second block time.
//!
//! Init args JSON (all optional):
//! `{"claim_amount": "10000000000", "cooldown_blocks": 60}`
//! Amounts are base units (1 ZEL = 1_000_000_000). Defaults are 10 ZEL
//! and 60 blocks. Parameters are immutable after deployment; changing
//! them means deploying a new faucet.
//!
//! Funding: attach ZEL to the deploy transaction, call `fund` with
//! attached ZEL, or simply transfer ZEL to the contract address.
//! `withdraw` is owner-only (the deployer) so the operator can reclaim
//! an over-funded faucet; the owner cannot change the claim amount or
//! cooldown, and cannot block individual claims.
//!
//! Methods:
//! - `claim` — pay the caller; reverts while the cooldown is active.
//! - `status` (view) — contract balance, claim amount, cooldown, and,
//!   with `{"address": "zel..."}`, that address's last/next claim height,
//!   remaining cooldown blocks, and whether it can claim now.
//! - `can_claim` / `last_claim` / `next_claim_height` (views, `{"address"}`)
//! - `claim_amount` / `cooldown_blocks` (views)
//! - `fund` — accept attached ZEL into the faucet balance.
//! - `withdraw` — owner only, `{"amount": "...", "to": "zel..."}` (`to`
//!   optional, defaults to the owner).

use zeles_contract as z;

/// 10 ZEL in base units.
pub const DEFAULT_CLAIM_AMOUNT: u128 = 10 * 1_000_000_000;
/// About 60 seconds at the current 1-second Testnet block time.
pub const DEFAULT_COOLDOWN_BLOCKS: u64 = 60;

const OWNER: &[u8] = b"owner";
const CLAIM_AMOUNT: &[u8] = b"claim_amount";
const COOLDOWN_BLOCKS: &[u8] = b"cooldown_blocks";
const TOTAL_CLAIMED: &[u8] = b"total_claimed";
const CLAIM_COUNT: &[u8] = b"claim_count";

fn last_claim_key(address: &str) -> Vec<u8> {
    format!("last:{address}").into_bytes()
}

/// Blocks until `address` may claim again. 0 means it can claim now.
/// A `last_claim_height` of 0 means the address has never claimed.
pub fn cooldown_remaining(last_claim_height: u64, height: u64, cooldown_blocks: u64) -> u64 {
    if last_claim_height == 0 {
        return 0;
    }
    last_claim_height
        .saturating_add(cooldown_blocks)
        .saturating_sub(height)
}

pub fn can_claim_at(last_claim_height: u64, height: u64, cooldown_blocks: u64) -> bool {
    cooldown_remaining(last_claim_height, height, cooldown_blocks) == 0
}

fn parse_args(bytes: &[u8]) -> Result<serde_json::Value, String> {
    if bytes.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(bytes).map_err(|error| format!("Invalid JSON args: {error}"))
}

fn amount_arg(args: &serde_json::Value, field: &str) -> Result<Option<u128>, String> {
    match args.get(field) {
        None => Ok(None),
        Some(serde_json::Value::String(text)) => text
            .parse::<u128>()
            .map(Some)
            .map_err(|_| format!("{field} must be a base-unit amount string")),
        Some(serde_json::Value::Number(number)) => number
            .as_u64()
            .map(|value| Some(u128::from(value)))
            .ok_or_else(|| format!("{field} must be a base-unit amount string")),
        Some(_) => Err(format!("{field} must be a base-unit amount string")),
    }
}

fn address_arg(args: &serde_json::Value, field: &str) -> Result<String, String> {
    let address = args
        .get(field)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("{field} is required"))?
        .to_string();
    if address.len() != 71 || !address.starts_with("zel") {
        return Err(format!("Invalid {field} address: {address}"));
    }
    Ok(address)
}

fn claim_amount() -> u128 {
    let stored = z::storage_get_u128(CLAIM_AMOUNT);
    if stored == 0 {
        DEFAULT_CLAIM_AMOUNT
    } else {
        stored
    }
}

fn cooldown_blocks() -> u64 {
    let stored = z::storage_get_u64(COOLDOWN_BLOCKS);
    if stored == 0 {
        DEFAULT_COOLDOWN_BLOCKS
    } else {
        stored
    }
}

fn last_claim_height(address: &str) -> u64 {
    z::storage_get_u64(&last_claim_key(address))
}

fn status_json(address: Option<&str>) -> String {
    let height = z::block_height();
    let cooldown = cooldown_blocks();
    let mut value = serde_json::json!({
        "contract_address": z::contract_address(),
        "owner": z::storage_get_string(OWNER).unwrap_or_default(),
        "balance": z::contract_balance().to_string(),
        "claim_amount": claim_amount().to_string(),
        "cooldown_blocks": cooldown,
        "block_height": height,
        "total_claimed": z::storage_get_u128(TOTAL_CLAIMED).to_string(),
        "claim_count": z::storage_get_u64(CLAIM_COUNT),
    });
    if let Some(address) = address {
        let last = last_claim_height(address);
        let remaining = cooldown_remaining(last, height, cooldown);
        value["address"] = serde_json::json!(address);
        value["last_claim_height"] = serde_json::json!(last);
        value["next_claim_height"] = serde_json::json!(if last == 0 {
            0
        } else {
            last.saturating_add(cooldown)
        });
        value["remaining_blocks"] = serde_json::json!(remaining);
        value["can_claim"] = serde_json::json!(remaining == 0);
    }
    value.to_string()
}

fn init() -> Result<(), String> {
    let args = parse_args(&z::input())?;
    let amount = amount_arg(&args, "claim_amount")?.unwrap_or(DEFAULT_CLAIM_AMOUNT);
    if amount == 0 {
        return Err("claim_amount must be greater than 0".into());
    }
    let cooldown = args
        .get("cooldown_blocks")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_COOLDOWN_BLOCKS);
    if cooldown == 0 {
        return Err("cooldown_blocks must be greater than 0".into());
    }
    z::storage_set_string(OWNER, &z::caller());
    z::storage_set_u128(CLAIM_AMOUNT, amount);
    z::storage_set_u64(COOLDOWN_BLOCKS, cooldown);
    z::event_json(&format!(
        "{{\"event\":\"FaucetCreated\",\"owner\":\"{}\",\"claim_amount\":\"{amount}\",\"cooldown_blocks\":{cooldown},\"funded\":\"{}\"}}",
        z::caller(),
        z::attached_value()
    ));
    z::result_json(&status_json(None));
    Ok(())
}

fn claim() -> Result<(), String> {
    if z::attached_value() != 0 {
        return Err("claim does not accept attached ZEL; use fund to top up the faucet".into());
    }
    let caller = z::caller();
    let height = z::block_height();
    let cooldown = cooldown_blocks();
    let remaining = cooldown_remaining(last_claim_height(&caller), height, cooldown);
    if remaining > 0 {
        return Err(format!(
            "Cooldown active: this address can claim again in {remaining} blocks."
        ));
    }
    let amount = claim_amount();
    if z::contract_balance() < amount {
        return Err(
            "The faucet is empty right now. Please try again after it is refilled.".into(),
        );
    }
    // Effects before interaction: record the claim first, then pay out.
    // A failed transfer reverts the whole transaction, including this
    // write, so the caller is never charged a cooldown without payment.
    z::storage_set_u64(&last_claim_key(&caller), height);
    z::storage_set_u128(
        TOTAL_CLAIMED,
        z::storage_get_u128(TOTAL_CLAIMED).saturating_add(amount),
    );
    z::storage_set_u64(CLAIM_COUNT, z::storage_get_u64(CLAIM_COUNT).saturating_add(1));
    if !z::transfer(&caller, amount) {
        return Err("Faucet payout failed. Please try again.".into());
    }
    z::event_json(&format!(
        "{{\"event\":\"Claimed\",\"address\":\"{caller}\",\"amount\":\"{amount}\",\"height\":{height},\"next_claim_height\":{}}}",
        height.saturating_add(cooldown)
    ));
    z::result_json(&status_json(Some(&caller)));
    Ok(())
}

fn call() -> Result<(), String> {
    let (method, args_bytes) = z::method_and_args();
    let args = parse_args(&args_bytes)?;
    match method.as_str() {
        "claim" => claim(),
        "status" | "get_status" => {
            let address = match args.get("address").and_then(|v| v.as_str()) {
                Some(_) => Some(address_arg(&args, "address")?),
                None => None,
            };
            z::result_json(&status_json(address.as_deref()));
            Ok(())
        }
        "can_claim" => {
            let address = address_arg(&args, "address")?;
            let remaining = cooldown_remaining(
                last_claim_height(&address),
                z::block_height(),
                cooldown_blocks(),
            );
            z::result_json(&format!(
                "{{\"address\":\"{address}\",\"can_claim\":{},\"remaining_blocks\":{remaining}}}",
                remaining == 0
            ));
            Ok(())
        }
        "last_claim" => {
            let address = address_arg(&args, "address")?;
            z::result_json(&format!(
                "{{\"address\":\"{address}\",\"last_claim_height\":{}}}",
                last_claim_height(&address)
            ));
            Ok(())
        }
        "next_claim_height" | "next_claim_at" => {
            let address = address_arg(&args, "address")?;
            let last = last_claim_height(&address);
            let next = if last == 0 {
                0
            } else {
                last.saturating_add(cooldown_blocks())
            };
            z::result_json(&format!(
                "{{\"address\":\"{address}\",\"next_claim_height\":{next}}}"
            ));
            Ok(())
        }
        "claim_amount" => {
            z::result_json(&format!(
                "{{\"claim_amount\":\"{}\"}}",
                claim_amount()
            ));
            Ok(())
        }
        "cooldown_blocks" => {
            z::result_json(&format!(
                "{{\"cooldown_blocks\":{}}}",
                cooldown_blocks()
            ));
            Ok(())
        }
        "fund" => {
            let attached = z::attached_value();
            if attached == 0 {
                return Err("fund requires attached ZEL".into());
            }
            z::event_json(&format!(
                "{{\"event\":\"Funded\",\"from\":\"{}\",\"amount\":\"{attached}\",\"balance\":\"{}\"}}",
                z::caller(),
                z::contract_balance()
            ));
            z::result_json(&status_json(None));
            Ok(())
        }
        "withdraw" => {
            if z::storage_get_string(OWNER).as_deref() != Some(z::caller().as_str()) {
                return Err("Only the faucet owner can withdraw.".into());
            }
            let amount = amount_arg(&args, "amount")?
                .ok_or_else(|| "amount is required".to_string())?;
            if amount == 0 {
                return Err("amount must be greater than 0".into());
            }
            let to = match args.get("to").and_then(|v| v.as_str()) {
                Some(_) => address_arg(&args, "to")?,
                None => z::caller(),
            };
            if z::contract_balance() < amount {
                return Err("Insufficient faucet balance for this withdrawal.".into());
            }
            if !z::transfer(&to, amount) {
                return Err("Withdrawal transfer failed.".into());
            }
            z::event_json(&format!(
                "{{\"event\":\"Withdrawn\",\"to\":\"{to}\",\"amount\":\"{amount}\",\"balance\":\"{}\"}}",
                z::contract_balance()
            ));
            z::result_json(&status_json(None));
            Ok(())
        }
        other => Err(format!("Unknown method: {other}")),
    }
}

z::export_contract!(init = init, call = call);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_claimed_can_claim() {
        assert_eq!(cooldown_remaining(0, 100, 60), 0);
        assert!(can_claim_at(0, 100, 60));
    }

    #[test]
    fn cooldown_counts_down_in_blocks() {
        assert_eq!(cooldown_remaining(100, 100, 60), 60);
        assert_eq!(cooldown_remaining(100, 159, 60), 1);
        assert!(!can_claim_at(100, 159, 60));
    }

    #[test]
    fn claim_allowed_exactly_at_cooldown_end() {
        assert_eq!(cooldown_remaining(100, 160, 60), 0);
        assert!(can_claim_at(100, 160, 60));
        assert!(can_claim_at(100, 10_000, 60));
    }

    #[test]
    fn defaults_are_10_zel_and_60_blocks() {
        assert_eq!(DEFAULT_CLAIM_AMOUNT, 10_000_000_000);
        assert_eq!(DEFAULT_COOLDOWN_BLOCKS, 60);
    }
}
