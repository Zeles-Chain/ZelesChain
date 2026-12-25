//! AMM swap ZELES: constant-product pool dua aset.
//!
//! Dua mode pool:
//! - Native: init `{"token":"zel..."}` → pool ZEL (native) ⇄ token
//!   ZRC-20 (contoh ZEL/ZUSD).
//! - Token-token: init `{"token_a":"zel...","token_b":"zel..."}` →
//!   pool dua token ZRC-20 (contoh WZEL/ZUSD, WBTC/ZUSD). Kedua sisi
//!   ditarik lewat `approve` + `transfer_from`.
//!
//! Method generik (kedua mode; sisi A = ZEL native atau token_a,
//! sisi B = token/token_b):
//! - `pool_info` (view): mode, token_a/b, symbol, reserve_a/b, total
//!   LP, fee (plus field lama token/reserve_zel/reserve_token).
//! - `quote_a_in` / `quote_b_in` (view): `{"amount":"..."}`.
//! - `swap_a_for_b` / `swap_b_for_a`: `{"amount":"...","min_out":"...",
//!   "deadline_height":N}` (sisi native: lampirkan ZEL sebesar amount).
//! - `add_liquidity_tokens`: `{"amount_a":"...","amount_b":"...",
//!   "min_lp":"...","deadline_height":N}` (mode token-token).
//! - `remove_liquidity`: `{"lp_amount":"...","min_a":"...","min_b":"..."}`
//!   (alias lama min_zel/min_token tetap diterima).
//! - `lp_balance` (view).
//! Method lama mode native tetap ada: `quote_zel_in`,
//! `quote_token_in`, `add_liquidity`, `swap_zel_for_token`,
//! `swap_token_for_zel`.
//!
//! Jumlah adalah string u128 base unit. Fee swap 0,3% tinggal di pool
//! untuk penyedia likuiditas. Pembulatan selalu menguntungkan pool.
//! Token fee-on-transfer/rebasing tidak didukung: jumlah yang ditarik
//! diasumsikan diterima penuh (standar ZRC-20 ZELES).
//!
//! Keamanan: reserve/LP diperbarui sebelum panggilan eksternal
//! (checks-effects-interactions), ada kunci reentrancy lokal, dan
//! runtime melarang memanggil contract yang sedang di call stack.
//! Kegagalan panggilan token me-revert seluruh transaksi.

use zeles_contract as z;

pub const FEE_BPS: u128 = 30;
const MINIMUM_LIQUIDITY: u128 = 1_000;

// ---------- matematika 256-bit minimal (amount sampai ~1e18) ----------

/// Perkalian u128×u128 → [u64;4] little-endian.
fn mul256(a: u128, b: u128) -> [u64; 4] {
    let a = [a as u64, (a >> 64) as u64];
    let b = [b as u64, (b >> 64) as u64];
    let mut out = [0u64; 4];
    for (i, &ai) in a.iter().enumerate() {
        let mut carry: u128 = 0;
        for (j, &bj) in b.iter().enumerate() {
            let cur = out[i + j] as u128 + ai as u128 * bj as u128 + carry;
            out[i + j] = cur as u64;
            carry = cur >> 64;
        }
        out[i + 2] = (out[i + 2] as u128 + carry) as u64;
    }
    out
}

fn cmp256(a: &[u64; 4], b: &[u64; 4]) -> core::cmp::Ordering {
    for i in (0..4).rev() {
        match a[i].cmp(&b[i]) {
            core::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    core::cmp::Ordering::Equal
}

/// floor(a*b/c) dengan intermediate 256-bit; None bila c=0 atau hasil
/// tidak muat u128.
pub fn mul_div(a: u128, b: u128, c: u128) -> Option<u128> {
    if c == 0 {
        return None;
    }
    let product = mul256(a, b);
    // Pembagian panjang bitwise 256/128.
    let mut quotient = [0u64; 4];
    let mut remainder: u128 = 0;
    for i in (0..256).rev() {
        let bit = (product[i / 64] >> (i % 64)) & 1;
        let overflow = remainder >> 127;
        remainder = (remainder << 1) | bit as u128;
        if overflow == 1 || remainder >= c {
            remainder = remainder.wrapping_sub(c);
            quotient[i / 64] |= 1 << (i % 64);
        }
    }
    if quotient[2] != 0 || quotient[3] != 0 {
        return None;
    }
    Some(quotient[0] as u128 | ((quotient[1] as u128) << 64))
}

/// floor(sqrt(a*b)) dengan intermediate 256-bit.
pub fn sqrt_mul(a: u128, b: u128) -> u128 {
    let product = mul256(a, b);
    let (mut lo, mut hi) = (0u128, u128::MAX);
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if cmp256(&mul256(mid, mid), &product) != core::cmp::Ordering::Greater {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// Output constant-product setelah fee 0,3%; pembulatan ke bawah
/// (menguntungkan pool).
pub fn quote_out(amount_in: u128, reserve_in: u128, reserve_out: u128) -> Option<u128> {
    if amount_in == 0 || reserve_in == 0 || reserve_out == 0 {
        return None;
    }
    let in_with_fee = amount_in.checked_mul(10_000 - FEE_BPS)?;
    let denominator = reserve_in.checked_mul(10_000)?.checked_add(in_with_fee)?;
    mul_div(in_with_fee, reserve_out, denominator)
}

// ---------- helper args/storage ----------

fn parse_args(bytes: &[u8]) -> Result<serde_json::Value, String> {
    if bytes.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(bytes).map_err(|e| format!("args JSON tidak valid: {e}"))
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

fn optional_amount(args: &serde_json::Value, field: &str) -> u128 {
    amount_arg(args, field).unwrap_or(0)
}

fn check_deadline(args: &serde_json::Value) -> Result<(), String> {
    let deadline = args
        .get("deadline_height")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if deadline != 0 && z::block_height() > deadline {
        return Err(format!(
            "transaksi kedaluwarsa: height {} melewati deadline {deadline}",
            z::block_height()
        ));
    }
    Ok(())
}

fn is_token_mode() -> bool {
    z::storage_get_string(b"mode").as_deref() == Some("token")
}
fn token_a() -> String {
    z::storage_get_string(b"token_a").unwrap_or_default()
}
fn token_b() -> String {
    // Mode native lama menyimpan token di kunci "token".
    z::storage_get_string(b"token_b")
        .or_else(|| z::storage_get_string(b"token"))
        .unwrap_or_default()
}
fn token() -> String {
    token_b()
}
fn symbol_a() -> String {
    z::storage_get_string(b"symbol_a").unwrap_or_else(|| "ZEL".to_string())
}
fn symbol_b() -> String {
    z::storage_get_string(b"symbol_b")
        .or_else(|| z::storage_get_string(b"token_symbol"))
        .unwrap_or_default()
}
fn reserve_a() -> u128 {
    z::storage_get_u128(b"reserve_a") + z::storage_get_u128(b"reserve_zel")
}
fn reserve_b() -> u128 {
    z::storage_get_u128(b"reserve_b") + z::storage_get_u128(b"reserve_token")
}
fn set_reserves(a: u128, b: u128) {
    z::storage_set_u128(b"reserve_a", a);
    z::storage_set_u128(b"reserve_b", b);
    // Nolkan kunci lama agar tidak terhitung ganda.
    z::storage_set_u128(b"reserve_zel", 0);
    z::storage_set_u128(b"reserve_token", 0);
}
fn reserve_zel() -> u128 {
    reserve_a()
}
fn reserve_token() -> u128 {
    reserve_b()
}
fn total_lp() -> u128 {
    z::storage_get_u128(b"total_lp")
}
fn lp_key(address: &str) -> Vec<u8> {
    format!("lp:{address}").into_bytes()
}
fn lp_balance_of(address: &str) -> u128 {
    z::storage_get_u128(&lp_key(address))
}

fn enter() -> Result<(), String> {
    if z::storage_get_u64(b"locked") != 0 {
        return Err("pool sedang terkunci (reentrancy)".into());
    }
    z::storage_set_u64(b"locked", 1);
    Ok(())
}
fn exit() {
    z::storage_set_u64(b"locked", 0);
}

/// Menarik token dari pengguna lewat allowance ZRC-20.
fn pull_from(token_addr: &str, from: &str, amount: u128) -> Result<(), String> {
    let args = format!(
        "{{\"from\":\"{from}\",\"to\":\"{}\",\"amount\":\"{amount}\"}}",
        z::contract_address()
    );
    z::call_contract_json(token_addr, "transfer_from", &args, 0)
        .map_err(|e| format!("menarik token gagal (sudah approve pool?): {e}"))?;
    Ok(())
}

fn push_to(token_addr: &str, to: &str, amount: u128) -> Result<(), String> {
    let args = format!("{{\"to\":\"{to}\",\"amount\":\"{amount}\"}}");
    z::call_contract_json(token_addr, "transfer", &args, 0)
        .map_err(|e| format!("mengirim token gagal: {e}"))?;
    Ok(())
}

fn pull_token(from: &str, amount: u128) -> Result<(), String> {
    pull_from(&token_b(), from, amount)
}

fn push_token(to: &str, amount: u128) -> Result<(), String> {
    push_to(&token_b(), to, amount)
}

/// Bayar sisi A ke pengguna: ZEL native atau token_a.
fn payout_a(to: &str, amount: u128) -> Result<(), String> {
    if is_token_mode() {
        push_to(&token_a(), to, amount)
    } else if z::transfer(to, amount) {
        Ok(())
    } else {
        Err("transfer ZEL dari pool gagal".into())
    }
}

fn pool_json() -> String {
    format!(
        "{{\"mode\":\"{}\",\"token_a\":\"{}\",\"token_b\":\"{}\",\"symbol_a\":\"{}\",\"symbol_b\":\"{}\",\"reserve_a\":\"{}\",\"reserve_b\":\"{}\",\"token\":\"{}\",\"token_symbol\":\"{}\",\"reserve_zel\":\"{}\",\"reserve_token\":\"{}\",\"total_lp\":\"{}\",\"fee_bps\":{}}}",
        if is_token_mode() { "token" } else { "native" },
        token_a(),
        token_b(),
        symbol_a(),
        symbol_b(),
        reserve_a(),
        reserve_b(),
        token(),
        symbol_b(),
        reserve_zel(),
        reserve_token(),
        total_lp(),
        FEE_BPS
    )
}

fn token_symbol_of(token_addr: &str) -> Result<String, String> {
    if token_addr.len() != 71 || !token_addr.starts_with("zel") {
        return Err(format!("alamat token tidak valid: {token_addr}"));
    }
    let metadata = z::call_contract_json(token_addr, "metadata", "{}", 0)
        .map_err(|e| format!("token tidak menjawab metadata ZRC-20: {e}"))?;
    Ok(serde_json::from_str::<serde_json::Value>(&metadata)
        .ok()
        .and_then(|v| v.get("symbol").and_then(|s| s.as_str()).map(String::from))
        .unwrap_or_else(|| "TOKEN".to_string()))
}

// ---------- entry points ----------

fn init() -> Result<(), String> {
    let args = parse_args(&z::input())?;
    if let (Some(a), Some(b)) = (
        args.get("token_a").and_then(|v| v.as_str()),
        args.get("token_b").and_then(|v| v.as_str()),
    ) {
        if a == b {
            return Err("token_a dan token_b harus berbeda".into());
        }
        let (a, b) = (a.to_string(), b.to_string());
        let symbol_a = token_symbol_of(&a)?;
        let symbol_b = token_symbol_of(&b)?;
        z::storage_set_string(b"mode", "token");
        z::storage_set_string(b"token_a", &a);
        z::storage_set_string(b"token_b", &b);
        z::storage_set_string(b"symbol_a", &symbol_a);
        z::storage_set_string(b"symbol_b", &symbol_b);
        z::storage_set_string(b"owner", &z::caller());
        z::event_json(&format!(
            "{{\"event\":\"PoolCreated\",\"mode\":\"token\",\"token_a\":\"{a}\",\"token_b\":\"{b}\",\"symbol_a\":\"{symbol_a}\",\"symbol_b\":\"{symbol_b}\"}}"
        ));
        z::result_json(&pool_json());
        return Ok(());
    }
    let token_addr = args
        .get("token")
        .and_then(|v| v.as_str())
        .ok_or("token atau token_a+token_b wajib diisi")?
        .to_string();
    let symbol = token_symbol_of(&token_addr)?;
    z::storage_set_string(b"mode", "native");
    z::storage_set_string(b"token", &token_addr);
    z::storage_set_string(b"token_b", &token_addr);
    z::storage_set_string(b"symbol_a", "ZEL");
    z::storage_set_string(b"symbol_b", &symbol);
    z::storage_set_string(b"token_symbol", &symbol);
    z::storage_set_string(b"owner", &z::caller());
    z::event_json(&format!(
        "{{\"event\":\"PoolCreated\",\"mode\":\"native\",\"token\":\"{token_addr}\",\"symbol\":\"{symbol}\"}}"
    ));
    z::result_json(&pool_json());
    Ok(())
}

fn add_liquidity(args: &serde_json::Value) -> Result<(), String> {
    check_deadline(args)?;
    let zel_in = z::attached_value();
    let token_in = amount_arg(args, "token_amount")?;
    if zel_in == 0 || token_in == 0 {
        return Err("likuiditas ZEL dan token harus lebih dari 0".into());
    }
    let (rz, rt, total) = (reserve_zel(), reserve_token(), total_lp());
    let lp_minted = if total == 0 {
        let lp = sqrt_mul(zel_in, token_in);
        if lp <= MINIMUM_LIQUIDITY {
            return Err("likuiditas awal terlalu kecil".into());
        }
        // MINIMUM_LIQUIDITY terkunci selamanya agar pool tidak pernah
        // kosong total dan harga awal tidak mudah dimanipulasi.
        z::storage_set_u128(&lp_key("locked"), MINIMUM_LIQUIDITY);
        lp - MINIMUM_LIQUIDITY
    } else {
        let by_zel = mul_div(zel_in, total, rz).ok_or("perhitungan LP overflow")?;
        let by_token = mul_div(token_in, total, rt).ok_or("perhitungan LP overflow")?;
        by_zel.min(by_token)
    };
    if lp_minted == 0 {
        return Err("likuiditas terlalu kecil untuk mencetak LP".into());
    }
    let min_lp = optional_amount(args, "min_lp");
    if lp_minted < min_lp {
        return Err(format!(
            "LP diterima {lp_minted} di bawah minimum {min_lp} (slippage)"
        ));
    }
    let caller = z::caller();
    // Effects sebelum interaksi eksternal.
    set_reserves(rz + zel_in, rt + token_in);
    z::storage_set_u128(
        b"total_lp",
        total + lp_minted + if total == 0 { MINIMUM_LIQUIDITY } else { 0 },
    );
    z::storage_set_u128(&lp_key(&caller), lp_balance_of(&caller) + lp_minted);
    pull_token(&caller, token_in)?;
    z::event_json(&format!(
        "{{\"event\":\"AddLiquidity\",\"provider\":\"{caller}\",\"zel\":\"{zel_in}\",\"token\":\"{token_in}\",\"lp\":\"{lp_minted}\"}}"
    ));
    z::result_json(&format!(
        "{{\"lp_minted\":\"{lp_minted}\",\"pool\":{}}}",
        pool_json()
    ));
    Ok(())
}

fn remove_liquidity(args: &serde_json::Value) -> Result<(), String> {
    check_deadline(args)?;
    let lp_amount = amount_arg(args, "lp_amount")?;
    let caller = z::caller();
    if lp_amount == 0 || lp_balance_of(&caller) < lp_amount {
        return Err("saldo LP tidak cukup".into());
    }
    let (rz, rt, total) = (reserve_zel(), reserve_token(), total_lp());
    let zel_out = mul_div(lp_amount, rz, total).ok_or("perhitungan LP overflow")?;
    let token_out = mul_div(lp_amount, rt, total).ok_or("perhitungan LP overflow")?;
    let min_a = optional_amount(args, "min_a").max(optional_amount(args, "min_zel"));
    let min_b = optional_amount(args, "min_b").max(optional_amount(args, "min_token"));
    if zel_out < min_a || token_out < min_b {
        return Err("hasil di bawah minimum (slippage)".into());
    }
    if zel_out == 0 || token_out == 0 {
        return Err("likuiditas yang ditarik terlalu kecil".into());
    }
    z::storage_set_u128(&lp_key(&caller), lp_balance_of(&caller) - lp_amount);
    z::storage_set_u128(b"total_lp", total - lp_amount);
    set_reserves(rz - zel_out, rt - token_out);
    payout_a(&caller, zel_out)?;
    push_token(&caller, token_out)?;
    z::event_json(&format!(
        "{{\"event\":\"RemoveLiquidity\",\"provider\":\"{caller}\",\"zel\":\"{zel_out}\",\"token\":\"{token_out}\",\"lp\":\"{lp_amount}\"}}"
    ));
    z::result_json(&format!(
        "{{\"amount_a_out\":\"{zel_out}\",\"amount_b_out\":\"{token_out}\",\"zel_out\":\"{zel_out}\",\"token_out\":\"{token_out}\",\"pool\":{}}}",
        pool_json()
    ));
    Ok(())
}

fn swap_zel_for_token(args: &serde_json::Value) -> Result<(), String> {
    check_deadline(args)?;
    let zel_in = z::attached_value();
    let (rz, rt) = (reserve_zel(), reserve_token());
    let token_out = quote_out(zel_in, rz, rt).ok_or("pool belum punya likuiditas")?;
    if token_out == 0 || token_out >= rt {
        return Err("jumlah swap terlalu kecil atau melebihi reserve".into());
    }
    if token_out < optional_amount(args, "min_out") {
        return Err(format!("output {token_out} di bawah minimum (slippage)"));
    }
    let caller = z::caller();
    set_reserves(rz + zel_in, rt - token_out);
    push_token(&caller, token_out)?;
    z::event_json(&format!(
        "{{\"event\":\"Swap\",\"trader\":\"{caller}\",\"zel_in\":\"{zel_in}\",\"token_out\":\"{token_out}\"}}"
    ));
    z::result_json(&format!(
        "{{\"token_out\":\"{token_out}\",\"pool\":{}}}",
        pool_json()
    ));
    Ok(())
}

fn swap_token_for_zel(args: &serde_json::Value) -> Result<(), String> {
    check_deadline(args)?;
    let token_in = amount_arg(args, "token_amount")?;
    let (rz, rt) = (reserve_zel(), reserve_token());
    let zel_out = quote_out(token_in, rt, rz).ok_or("pool belum punya likuiditas")?;
    if zel_out == 0 || zel_out >= rz {
        return Err("jumlah swap terlalu kecil atau melebihi reserve".into());
    }
    if zel_out < optional_amount(args, "min_out") {
        return Err(format!("output {zel_out} di bawah minimum (slippage)"));
    }
    let caller = z::caller();
    set_reserves(rz - zel_out, rt + token_in);
    pull_token(&caller, token_in)?;
    if !z::transfer(&caller, zel_out) {
        return Err("transfer ZEL dari pool gagal".into());
    }
    z::event_json(&format!(
        "{{\"event\":\"Swap\",\"trader\":\"{caller}\",\"token_in\":\"{token_in}\",\"zel_out\":\"{zel_out}\"}}"
    ));
    z::result_json(&format!(
        "{{\"zel_out\":\"{zel_out}\",\"pool\":{}}}",
        pool_json()
    ));
    Ok(())
}

fn mint_lp(caller: &str, a_in: u128, b_in: u128, min_lp: u128) -> Result<u128, String> {
    let (ra, rb, total) = (reserve_a(), reserve_b(), total_lp());
    let lp_minted = if total == 0 {
        let lp = sqrt_mul(a_in, b_in);
        if lp <= MINIMUM_LIQUIDITY {
            return Err("likuiditas awal terlalu kecil".into());
        }
        z::storage_set_u128(&lp_key("locked"), MINIMUM_LIQUIDITY);
        lp - MINIMUM_LIQUIDITY
    } else {
        let by_a = mul_div(a_in, total, ra).ok_or("perhitungan LP overflow")?;
        let by_b = mul_div(b_in, total, rb).ok_or("perhitungan LP overflow")?;
        by_a.min(by_b)
    };
    if lp_minted == 0 {
        return Err("likuiditas terlalu kecil untuk mencetak LP".into());
    }
    if lp_minted < min_lp {
        return Err(format!(
            "LP diterima {lp_minted} di bawah minimum {min_lp} (slippage)"
        ));
    }
    set_reserves(ra + a_in, rb + b_in);
    z::storage_set_u128(
        b"total_lp",
        total + lp_minted + if total == 0 { MINIMUM_LIQUIDITY } else { 0 },
    );
    z::storage_set_u128(&lp_key(caller), lp_balance_of(caller) + lp_minted);
    Ok(lp_minted)
}

fn add_liquidity_tokens(args: &serde_json::Value) -> Result<(), String> {
    check_deadline(args)?;
    if !is_token_mode() {
        return Err("pool native memakai add_liquidity".into());
    }
    let a_in = amount_arg(args, "amount_a")?;
    let b_in = amount_arg(args, "amount_b")?;
    if a_in == 0 || b_in == 0 {
        return Err("likuiditas kedua token harus lebih dari 0".into());
    }
    let caller = z::caller();
    let lp_minted = mint_lp(&caller, a_in, b_in, optional_amount(args, "min_lp"))?;
    pull_from(&token_a(), &caller, a_in)?;
    pull_from(&token_b(), &caller, b_in)?;
    z::event_json(&format!(
        "{{\"event\":\"AddLiquidity\",\"provider\":\"{caller}\",\"amount_a\":\"{a_in}\",\"amount_b\":\"{b_in}\",\"lp\":\"{lp_minted}\"}}"
    ));
    z::result_json(&format!(
        "{{\"lp_minted\":\"{lp_minted}\",\"pool\":{}}}",
        pool_json()
    ));
    Ok(())
}

fn swap_generic(args: &serde_json::Value, a_in_side: bool) -> Result<(), String> {
    check_deadline(args)?;
    let amount_in = amount_arg(args, "amount")?;
    let (ra, rb) = (reserve_a(), reserve_b());
    let (reserve_in, reserve_out) = if a_in_side { (ra, rb) } else { (rb, ra) };
    let amount_out =
        quote_out(amount_in, reserve_in, reserve_out).ok_or("pool belum punya likuiditas")?;
    if amount_out == 0 || amount_out >= reserve_out {
        return Err("jumlah swap terlalu kecil atau melebihi reserve".into());
    }
    if amount_out < optional_amount(args, "min_out") {
        return Err(format!("output {amount_out} di bawah minimum (slippage)"));
    }
    let caller = z::caller();
    if a_in_side {
        set_reserves(ra + amount_in, rb - amount_out);
    } else {
        set_reserves(ra - amount_out, rb + amount_in);
    }
    // Tarik sisi masuk (kecuali native yang sudah dilampirkan), bayar keluar.
    if a_in_side {
        if is_token_mode() {
            pull_from(&token_a(), &caller, amount_in)?;
        } else if z::attached_value() != amount_in {
            return Err("ZEL terlampir harus sama dengan amount".into());
        }
        push_token(&caller, amount_out)?;
    } else {
        pull_from(&token_b(), &caller, amount_in)?;
        payout_a(&caller, amount_out)?;
    }
    z::event_json(&format!(
        "{{\"event\":\"Swap\",\"trader\":\"{caller}\",\"a_in\":{},\"amount_in\":\"{amount_in}\",\"amount_out\":\"{amount_out}\"}}",
        a_in_side
    ));
    z::result_json(&format!(
        "{{\"amount_out\":\"{amount_out}\",\"pool\":{}}}",
        pool_json()
    ));
    Ok(())
}

fn call() -> Result<(), String> {
    let (method, args_bytes) = z::method_and_args();
    let args = parse_args(&args_bytes)?;
    match method.as_str() {
        "pool_info" => {
            z::result_json(&pool_json());
            Ok(())
        }
        "quote_a_in" | "quote_zel_in" => {
            let amount = amount_arg(&args, "amount")?;
            let out = quote_out(amount, reserve_zel(), reserve_token()).unwrap_or(0);
            z::result_json(&format!(
                "{{\"amount_in\":\"{amount}\",\"amount_out\":\"{out}\"}}"
            ));
            Ok(())
        }
        "quote_b_in" | "quote_token_in" => {
            let amount = amount_arg(&args, "amount")?;
            let out = quote_out(amount, reserve_token(), reserve_zel()).unwrap_or(0);
            z::result_json(&format!(
                "{{\"amount_in\":\"{amount}\",\"amount_out\":\"{out}\"}}"
            ));
            Ok(())
        }
        "lp_balance" => {
            let address = args
                .get("address")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(z::caller);
            z::result_json(&format!(
                "{{\"address\":\"{address}\",\"lp_balance\":\"{}\"}}",
                lp_balance_of(&address)
            ));
            Ok(())
        }
        "add_liquidity"
        | "add_liquidity_tokens"
        | "remove_liquidity"
        | "swap_zel_for_token"
        | "swap_token_for_zel"
        | "swap_a_for_b"
        | "swap_b_for_a" => {
            enter()?;
            let result = match method.as_str() {
                "add_liquidity" => add_liquidity(&args),
                "add_liquidity_tokens" => add_liquidity_tokens(&args),
                "remove_liquidity" => remove_liquidity(&args),
                "swap_zel_for_token" => swap_zel_for_token(&args),
                "swap_token_for_zel" => swap_token_for_zel(&args),
                "swap_a_for_b" => swap_generic(&args, true),
                _ => swap_generic(&args, false),
            };
            // Bila result Err, transaksi revert dan kunci ikut rollback.
            exit();
            result
        }
        other => Err(format!("method tidak dikenal: {other}")),
    }
}

z::export_contract!(init = init, call = call);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mul_div_handles_large_amounts() {
        // 1 miliar ZEL dalam base unit = 1e18; produknya melewati u128.
        assert_eq!(
            mul_div(1_000_000_000_000_000_000, 997, 1000),
            Some(997_000_000_000_000_000)
        );
        assert_eq!(mul_div(u128::MAX, 2, 2), Some(u128::MAX));
        assert_eq!(mul_div(7, 3, 2), Some(10));
        assert_eq!(mul_div(1, 1, 0), None);
    }

    #[test]
    fn sqrt_mul_is_floor() {
        assert_eq!(sqrt_mul(100_000, 100_000), 100_000);
        assert_eq!(sqrt_mul(2, 2), 2);
        assert_eq!(sqrt_mul(3, 3), 3);
        assert_eq!(
            sqrt_mul(1_000_000_000_000_000_000, 1_000_000_000_000_000_000),
            1_000_000_000_000_000_000
        );
    }

    #[test]
    fn quote_charges_fee_and_favors_pool() {
        // Pool 1000/1000, masuk 100: output < 100 karena fee + price impact.
        let out = quote_out(100, 1000, 1000).unwrap();
        assert_eq!(out, 90);
        // k tidak menurun setelah swap.
        assert!((1000 + 100) * (1000 - out) >= 1000 * 1000);
        assert_eq!(quote_out(0, 1000, 1000), None);
    }

    #[test]
    fn deep_pool_price_impact_is_small() {
        // Pool WBTC/ZUSD: 10 WBTC (8 des) / 1.000.000 ZUSD (9 des).
        // Swap 1.000 ZUSD masuk: dampak harga di luar fee < 0,5%.
        let reserve_wbtc = 10 * 100_000_000u128;
        let reserve_zusd = 1_000_000 * 1_000_000_000u128;
        let amount_in = 1_000 * 1_000_000_000u128;
        let out = quote_out(amount_in, reserve_zusd, reserve_wbtc).unwrap();
        // Harga spot: 1.000 ZUSD = 0,01 WBTC = 1_000_000 base.
        // Setelah fee 0,3% idealnya 997_000; dampak tambahan < 0,5%.
        assert!(out > 992_000 && out <= 997_000, "out={out}");
        // Pool ZEL/ZUSD 1 jt/1 jt: swap 1.000 ZEL dampak < 0,5% di luar fee.
        let out2 = quote_out(
            1_000 * 1_000_000_000,
            1_000_000 * 1_000_000_000,
            1_000_000 * 1_000_000_000,
        )
        .unwrap();
        assert!(out2 > 992 * 1_000_000_000 && out2 <= 997 * 1_000_000_000);
    }

    #[test]
    fn quote_zero_and_empty() {
        assert_eq!(quote_out(0, 1000, 1000), None);
        assert_eq!(quote_out(100, 0, 1000), None);
    }
}
