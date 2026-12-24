//! Runtime smart contract WASM ZELES (Fase 3, devnet lokal).
//!
//! Engine: `wasmi` 2 (interpreter pure Rust) dengan fuel metering. Alasan pilihan tercatat di `docs/decisions.md`: deterministik antar-node (tidak
//! ada JIT), fuel per instruksi, dan permukaan audit lebih kecil daripada
//! engine JIT untuk devnet. Kompilasi modul memakai mode eager agar fuel
//! yang terpakai tidak bergantung pada riwayat eksekusi node.
//!
//! Determinisme: SIMD, relaxed-SIMD, multi-memory, memory64, tail-call,
//! extended-const, custom page sizes, dan wide-arithmetic dinonaktifkan;
//! threads/GC/component-model tidak didukung engine ini. Float diizinkan
//! hanya karena feature `deterministic` wasmi mengkanonikkan NaN di
//! interpreter (std Rust membutuhkannya); penulis contract tetap dilarang
//! memakai float untuk uang/amount.
//! start function dilarang (entry point adalah `zeles_init`/`zeles_call`).
//! Contract hanya dapat mengimpor host API modul `zeles` versi 1 di bawah
//! ini. Tidak ada akses filesystem, jaringan, clock acak, atau randomness.
//!
//! Cross-contract call SENGAJA ditunda di Fase 3: tidak ada host function
//! untuk memanggil contract lain, sehingga reentrancy tidak mungkin.
//! Contract dapat mentransfer ZEL keluar lewat host function `transfer`;
//! penerima tidak menjalankan kode apa pun saat menerima.
//!
//! Gas = fuel wasmi ditambah biaya host function yang ditabelkan di sini.
//! Semua parameter batas adalah DRAFT (lihat `zeles_types`).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use wasmi::{
    Caller, CompilationMode, Config, Engine, ExternType, Linker, Memory, Module, Store,
    StoreLimits, StoreLimitsBuilder, ValType,
};
use zeles_types::{
    is_valid_address, sha3_256, CONTRACT_ENV_MODULE, CONTRACT_ENV_VERSION,
    DRAFT_MAX_CONTRACT_CODE_BYTES, DRAFT_MAX_CONTRACT_IO_BYTES, DRAFT_MAX_CONTRACT_MEMORY_BYTES,
    DRAFT_MAX_CONTRACT_STORAGE_BYTES, DRAFT_MAX_GAS_PER_TX, DRAFT_MAX_STORAGE_KEY_BYTES,
    DRAFT_MAX_STORAGE_VALUE_BYTES,
};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Biaya gas dasar satu host function (DRAFT).
pub const DRAFT_HOST_CALL_GAS: u64 = 100;
/// Biaya gas per byte data yang disentuh host function (DRAFT).
pub const DRAFT_HOST_BYTE_GAS: u64 = 1;
/// Biaya gas verifikasi ML-DSA-44 sebagai precompile (DRAFT).
pub const DRAFT_VERIFY_ML_DSA_GAS: u64 = 50_000;
/// Biaya gas hash SHA3-256 (DRAFT, di luar per-byte).
pub const DRAFT_SHA3_GAS: u64 = 500;
/// Batas jumlah log+event per eksekusi (DRAFT).
pub const DRAFT_MAX_LOGS_PER_CALL: usize = 64;
/// Batas total byte log+event per eksekusi (DRAFT).
pub const DRAFT_MAX_LOG_BYTES_PER_CALL: usize = 16 * 1024;

/// Entry point contract yang dieksekusi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryPoint {
    Init,
    Call,
}

impl EntryPoint {
    pub fn export_name(&self) -> &'static str {
        match self {
            EntryPoint::Init => "zeles_init",
            EntryPoint::Call => "zeles_call",
        }
    }
}

/// Konteks eksekusi satu pemanggilan contract.
#[derive(Debug, Clone)]
pub struct ExecutionContext {
    pub caller: String,
    pub contract_address: String,
    pub block_height: u64,
    /// ZEL (base unit) yang dilampirkan pemanggil; sudah termasuk dalam
    /// `contract_balance` saat eksekusi dimulai.
    pub attached_value: u128,
    pub contract_balance: u128,
    /// View call: storage write dan transfer keluar dilarang.
    pub read_only: bool,
}

/// Hasil eksekusi contract. Pada kegagalan, `storage` dan `transfers`
/// harus dibuang pemanggil (rollback); runtime mengembalikannya apa adanya
/// hanya untuk inspeksi test.
#[derive(Debug, Clone)]
pub struct ExecutionOutcome {
    pub success: bool,
    pub gas_used: u64,
    pub return_value: Vec<u8>,
    pub logs: Vec<String>,
    pub events: Vec<String>,
    pub storage: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Transfer ZEL keluar dari contract: (alamat penerima, base unit).
    pub transfers: Vec<(String, u128)>,
    pub error: Option<String>,
}

impl ExecutionOutcome {
    fn failed(gas_used: u64, error: String, storage: BTreeMap<Vec<u8>, Vec<u8>>) -> Self {
        Self {
            success: false,
            gas_used,
            return_value: Vec::new(),
            logs: Vec::new(),
            events: Vec::new(),
            storage,
            transfers: Vec::new(),
            error: Some(error),
        }
    }
}

struct HostState {
    ctx: ExecutionContext,
    input: Vec<u8>,
    storage: BTreeMap<Vec<u8>, Vec<u8>>,
    register: Vec<u8>,
    result: Vec<u8>,
    logs: Vec<String>,
    events: Vec<String>,
    log_bytes: usize,
    transfers: Vec<(String, u128)>,
    /// Saldo contract yang masih dapat ditransfer keluar.
    spendable: u128,
    limits: StoreLimits,
}

fn engine() -> Engine {
    let mut config = Config::default();
    config.consume_fuel(true);
    config.compilation_mode(CompilationMode::Eager);
    config.allow_start_fn(false);
    // Float aktif dengan kanonisasi NaN (feature deterministic wasmi).
    config.floats(true);
    config.wasm_multi_memory(false);
    config.wasm_tail_call(false);
    config.wasm_extended_const(false);
    config.wasm_custom_page_sizes(false);
    config.wasm_wide_arithmetic(false);
    // SIMD/relaxed-SIMD/memory64 tidak diaktifkan lewat feature crate
    // wasmi yang dipakai ZELES, jadi modul yang memakainya gagal validasi.
    Engine::new(&config)
}

/// Signature host API env v1: (nama, params, results). Hanya import ini
/// yang diterima saat deploy.
fn host_api() -> Vec<(&'static str, Vec<ValType>, Vec<ValType>)> {
    use ValType::{I32, I64};
    vec![
        ("env_version", vec![], vec![I32]),
        ("input_len", vec![], vec![I32]),
        ("input_read", vec![I32], vec![]),
        ("result_set", vec![I32, I32], vec![]),
        ("caller", vec![I32], vec![I32]),
        ("contract_address", vec![I32], vec![I32]),
        ("block_height", vec![], vec![I64]),
        ("attached_value", vec![I32], vec![]),
        ("contract_balance", vec![I32], vec![]),
        ("storage_get", vec![I32, I32], vec![I32]),
        ("register_read", vec![I32], vec![]),
        ("storage_set", vec![I32, I32, I32, I32], vec![]),
        ("storage_remove", vec![I32, I32], vec![I32]),
        ("log", vec![I32, I32], vec![]),
        ("event", vec![I32, I32], vec![]),
        ("transfer", vec![I32, I32, I32], vec![I32]),
        ("sha3_256", vec![I32, I32, I32], vec![]),
        (
            "verify_ml_dsa",
            vec![I32, I32, I32, I32, I32, I32],
            vec![I32],
        ),
        ("panic", vec![I32, I32], vec![]),
    ]
}

fn check_module(module: &Module) -> Result<(), String> {
    let api = host_api();
    for import in module.imports() {
        if import.module() != CONTRACT_ENV_MODULE {
            return Err(format!(
                "import ilegal {}.{}: hanya modul {CONTRACT_ENV_MODULE} yang diizinkan",
                import.module(),
                import.name()
            ));
        }
        let Some((_, params, results)) = api.iter().find(|(name, _, _)| *name == import.name())
        else {
            return Err(format!(
                "import ilegal {CONTRACT_ENV_MODULE}.{}: bukan host API env v{CONTRACT_ENV_VERSION}",
                import.name()
            ));
        };
        match import.ty() {
            ExternType::Func(ty) if ty.params() == params.as_slice() && ty.results() == results.as_slice() => {}
            _ => {
                return Err(format!(
                    "signature import {CONTRACT_ENV_MODULE}.{} tidak cocok dengan env v{CONTRACT_ENV_VERSION}",
                    import.name()
                ))
            }
        }
    }
    match module.get_export("memory") {
        Some(ExternType::Memory(_)) => {}
        _ => return Err("contract wajib mengekspor memory bernama \"memory\"".into()),
    }
    for entry in ["zeles_call", "zeles_init"] {
        match module.get_export(entry) {
            Some(ExternType::Func(ty))
                if ty.params().is_empty() && ty.results() == [ValType::I32] => {}
            Some(_) => return Err(format!("export {entry} harus fungsi () -> i32")),
            None if entry == "zeles_call" => {
                return Err("contract wajib mengekspor zeles_call() -> i32".into())
            }
            None => {}
        }
    }
    Ok(())
}

thread_local! {
    /// Cache modul terkompilasi per thread, key hash kode. Kompilasi eager
    /// modul Rust ~50 KB cukup mahal di build debug; tanpa cache setiap
    /// validator mengompilasi ulang saat mempool/proposal/preview dan
    /// round consensus kedaluwarsa. Cache tidak mengubah hasil eksekusi
    /// atau fuel (mode eager), hanya menghindari kompilasi berulang.
    static MODULE_CACHE: RefCell<HashMap<String, (Engine, Module)>> =
        RefCell::new(HashMap::new());
}

fn compiled_module(code: &[u8]) -> Result<(Engine, Module), String> {
    let key = zeles_types::contract_code_hash(code);
    if let Some(hit) = MODULE_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Ok(hit);
    }
    let engine = engine();
    let module =
        Module::new(&engine, code).map_err(|error| format!("modul WASM tidak valid: {error}"))?;
    check_module(&module)?;
    MODULE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert(key, (engine.clone(), module.clone()));
    });
    Ok((engine, module))
}

/// Memvalidasi modul contract saat deploy: ukuran, validitas WASM,
/// fitur deterministik, import whitelist, dan export wajib.
pub fn validate_module(code: &[u8]) -> Result<(), String> {
    if code.is_empty() {
        return Err("kode contract kosong".into());
    }
    if code.len() > DRAFT_MAX_CONTRACT_CODE_BYTES {
        return Err(format!(
            "kode contract {} byte melebihi batas draft {} byte",
            code.len(),
            DRAFT_MAX_CONTRACT_CODE_BYTES
        ));
    }
    compiled_module(code).map(|_| ())
}

type HostResult<T> = Result<T, wasmi::Error>;

fn host_error(message: impl Into<String>) -> wasmi::Error {
    wasmi::Error::new(message.into())
}

fn charge(caller: &mut Caller<'_, HostState>, amount: u64) -> HostResult<()> {
    let remaining = caller.get_fuel().unwrap_or(0);
    if remaining < amount {
        let _ = caller.set_fuel(0);
        return Err(host_error("out of gas"));
    }
    caller
        .set_fuel(remaining - amount)
        .map_err(|error| host_error(error.to_string()))
}

fn charge_bytes(caller: &mut Caller<'_, HostState>, bytes: usize) -> HostResult<()> {
    charge(
        caller,
        DRAFT_HOST_CALL_GAS + DRAFT_HOST_BYTE_GAS * bytes as u64,
    )
}

fn memory(caller: &Caller<'_, HostState>) -> HostResult<Memory> {
    caller
        .get_export("memory")
        .and_then(|extern_| extern_.into_memory())
        .ok_or_else(|| host_error("contract tidak mengekspor memory"))
}

fn read_mem(caller: &Caller<'_, HostState>, ptr: i32, len: i32) -> HostResult<Vec<u8>> {
    if ptr < 0 || len < 0 {
        return Err(host_error("pointer/panjang memori negatif"));
    }
    let len = len as usize;
    if len > DRAFT_MAX_CONTRACT_IO_BYTES.max(DRAFT_MAX_STORAGE_VALUE_BYTES) && len > 1024 * 1024 {
        return Err(host_error("akses memori contract terlalu besar"));
    }
    let mut buffer = vec![0u8; len];
    memory(caller)?
        .read(caller, ptr as usize, &mut buffer)
        .map_err(|_| host_error("akses memori contract di luar batas"))?;
    Ok(buffer)
}

fn write_mem(caller: &mut Caller<'_, HostState>, ptr: i32, bytes: &[u8]) -> HostResult<()> {
    if ptr < 0 {
        return Err(host_error("pointer memori negatif"));
    }
    let mem = memory(caller)?;
    mem.write(caller, ptr as usize, bytes)
        .map_err(|_| host_error("tulis memori contract di luar batas"))
}

fn read_key(caller: &Caller<'_, HostState>, ptr: i32, len: i32) -> HostResult<Vec<u8>> {
    if len < 0 || len as usize > DRAFT_MAX_STORAGE_KEY_BYTES {
        return Err(host_error(format!(
            "key storage melebihi batas draft {DRAFT_MAX_STORAGE_KEY_BYTES} byte"
        )));
    }
    read_mem(caller, ptr, len)
}

fn push_log(state: &mut HostState, text: String, is_event: bool) -> HostResult<()> {
    if state.logs.len() + state.events.len() >= DRAFT_MAX_LOGS_PER_CALL
        || state.log_bytes + text.len() > DRAFT_MAX_LOG_BYTES_PER_CALL
    {
        return Err(host_error("batas log/event per call terlampaui (draft)"));
    }
    state.log_bytes += text.len();
    if is_event {
        state.events.push(text);
    } else {
        state.logs.push(text);
    }
    Ok(())
}

fn build_linker(engine: &Engine) -> Linker<HostState> {
    let mut linker = Linker::new(engine);
    let m = CONTRACT_ENV_MODULE;
    // Setiap definisi di bawah harus persis sama dengan host_api().
    linker
        .func_wrap(m, "env_version", |mut caller: Caller<'_, HostState>| {
            charge(&mut caller, DRAFT_HOST_CALL_GAS)?;
            Ok::<i32, wasmi::Error>(CONTRACT_ENV_VERSION)
        })
        .expect("definisi host unik");
    linker
        .func_wrap(m, "input_len", |mut caller: Caller<'_, HostState>| {
            charge(&mut caller, DRAFT_HOST_CALL_GAS)?;
            Ok::<i32, wasmi::Error>(caller.data().input.len() as i32)
        })
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "input_read",
            |mut caller: Caller<'_, HostState>, ptr: i32| {
                let input = caller.data().input.clone();
                charge_bytes(&mut caller, input.len())?;
                write_mem(&mut caller, ptr, &input)
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "result_set",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
                if len < 0 || len as usize > DRAFT_MAX_CONTRACT_IO_BYTES {
                    return Err(host_error("return value melebihi batas draft"));
                }
                charge_bytes(&mut caller, len as usize)?;
                let bytes = read_mem(&caller, ptr, len)?;
                caller.data_mut().result = bytes;
                Ok(())
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "caller",
            |mut caller: Caller<'_, HostState>, ptr: i32| {
                let address = caller.data().ctx.caller.clone();
                charge_bytes(&mut caller, address.len())?;
                write_mem(&mut caller, ptr, address.as_bytes())?;
                Ok::<i32, wasmi::Error>(address.len() as i32)
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "contract_address",
            |mut caller: Caller<'_, HostState>, ptr: i32| {
                let address = caller.data().ctx.contract_address.clone();
                charge_bytes(&mut caller, address.len())?;
                write_mem(&mut caller, ptr, address.as_bytes())?;
                Ok::<i32, wasmi::Error>(address.len() as i32)
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(m, "block_height", |mut caller: Caller<'_, HostState>| {
            charge(&mut caller, DRAFT_HOST_CALL_GAS)?;
            Ok::<i64, wasmi::Error>(caller.data().ctx.block_height as i64)
        })
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "attached_value",
            |mut caller: Caller<'_, HostState>, ptr: i32| {
                let value = caller.data().ctx.attached_value;
                charge_bytes(&mut caller, 16)?;
                write_mem(&mut caller, ptr, &value.to_le_bytes())
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "contract_balance",
            |mut caller: Caller<'_, HostState>, ptr: i32| {
                let value = caller.data().spendable;
                charge_bytes(&mut caller, 16)?;
                write_mem(&mut caller, ptr, &value.to_le_bytes())
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "storage_get",
            |mut caller: Caller<'_, HostState>, key_ptr: i32, key_len: i32| {
                charge_bytes(&mut caller, key_len.max(0) as usize)?;
                let key = read_key(&caller, key_ptr, key_len)?;
                match caller.data().storage.get(&key).cloned() {
                    Some(value) => {
                        let len = value.len() as i32;
                        caller.data_mut().register = value;
                        Ok::<i32, wasmi::Error>(len)
                    }
                    None => {
                        caller.data_mut().register.clear();
                        Ok(-1)
                    }
                }
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "register_read",
            |mut caller: Caller<'_, HostState>, ptr: i32| {
                let bytes = caller.data().register.clone();
                charge_bytes(&mut caller, bytes.len())?;
                write_mem(&mut caller, ptr, &bytes)
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "storage_set",
            |mut caller: Caller<'_, HostState>,
             key_ptr: i32,
             key_len: i32,
             value_ptr: i32,
             value_len: i32| {
                if caller.data().ctx.read_only {
                    return Err(host_error("storage_set dilarang pada view call"));
                }
                if value_len < 0 || value_len as usize > DRAFT_MAX_STORAGE_VALUE_BYTES {
                    return Err(host_error(format!(
                        "value storage melebihi batas draft {DRAFT_MAX_STORAGE_VALUE_BYTES} byte"
                    )));
                }
                charge_bytes(&mut caller, key_len.max(0) as usize + value_len as usize)?;
                let key = read_key(&caller, key_ptr, key_len)?;
                let value = read_mem(&caller, value_ptr, value_len)?;
                let state = caller.data_mut();
                let old_len = state
                    .storage
                    .get(&key)
                    .map(|v| v.len() + key.len())
                    .unwrap_or(0);
                let total: usize = state.storage.iter().map(|(k, v)| k.len() + v.len()).sum();
                if total - old_len + key.len() + value.len() > DRAFT_MAX_CONTRACT_STORAGE_BYTES {
                    return Err(host_error(
                        "total storage contract melebihi batas draft 1 MiB",
                    ));
                }
                state.storage.insert(key, value);
                Ok(())
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "storage_remove",
            |mut caller: Caller<'_, HostState>, key_ptr: i32, key_len: i32| {
                if caller.data().ctx.read_only {
                    return Err(host_error("storage_remove dilarang pada view call"));
                }
                charge_bytes(&mut caller, key_len.max(0) as usize)?;
                let key = read_key(&caller, key_ptr, key_len)?;
                let existed = caller.data_mut().storage.remove(&key).is_some();
                Ok::<i32, wasmi::Error>(i32::from(existed))
            },
        )
        .expect("definisi host unik");
    for (name, is_event) in [("log", false), ("event", true)] {
        linker
            .func_wrap(
                m,
                name,
                move |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
                    if len < 0 || len as usize > DRAFT_MAX_LOG_BYTES_PER_CALL {
                        return Err(host_error("log/event terlalu besar"));
                    }
                    charge_bytes(&mut caller, len as usize)?;
                    let bytes = read_mem(&caller, ptr, len)?;
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    push_log(caller.data_mut(), text, is_event)
                },
            )
            .expect("definisi host unik");
    }
    linker
        .func_wrap(
            m,
            "transfer",
            |mut caller: Caller<'_, HostState>, to_ptr: i32, to_len: i32, amount_ptr: i32| {
                if caller.data().ctx.read_only {
                    return Err(host_error("transfer dilarang pada view call"));
                }
                charge_bytes(&mut caller, to_len.max(0) as usize + 16)?;
                let to_bytes = read_mem(&caller, to_ptr, to_len)?;
                let amount_bytes = read_mem(&caller, amount_ptr, 16)?;
                let amount = u128::from_le_bytes(amount_bytes.try_into().expect("16 byte"));
                let Ok(to) = String::from_utf8(to_bytes) else {
                    return Ok::<i32, wasmi::Error>(-1);
                };
                if !is_valid_address(&to) || amount == 0 {
                    return Ok(-1);
                }
                let state = caller.data_mut();
                if amount > state.spendable {
                    return Ok(-1);
                }
                state.spendable -= amount;
                state.transfers.push((to, amount));
                Ok(0)
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "sha3_256",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32, out_ptr: i32| {
                if len < 0 || len as usize > 1024 * 1024 {
                    return Err(host_error("input sha3_256 terlalu besar"));
                }
                charge(&mut caller, DRAFT_SHA3_GAS + len as u64)?;
                let bytes = read_mem(&caller, ptr, len)?;
                let digest = sha3_256(&[&bytes]);
                write_mem(&mut caller, out_ptr, &digest)
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "verify_ml_dsa",
            |mut caller: Caller<'_, HostState>,
             pk_ptr: i32,
             pk_len: i32,
             msg_ptr: i32,
             msg_len: i32,
             sig_ptr: i32,
             sig_len: i32| {
                charge(&mut caller, DRAFT_VERIFY_ML_DSA_GAS)?;
                let public_key = read_mem(&caller, pk_ptr, pk_len)?;
                let message = read_mem(&caller, msg_ptr, msg_len)?;
                let signature = read_mem(&caller, sig_ptr, sig_len)?;
                let valid = zeles_crypto::verify_signature(&public_key, &message, &signature);
                Ok::<i32, wasmi::Error>(i32::from(valid))
            },
        )
        .expect("definisi host unik");
    linker
        .func_wrap(
            m,
            "panic",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
                let bytes = read_mem(&caller, ptr, len.clamp(0, 4096)).unwrap_or_default();
                let _ = charge_bytes(&mut caller, bytes.len());
                Err::<(), wasmi::Error>(host_error(format!(
                    "contract panic: {}",
                    String::from_utf8_lossy(&bytes)
                )))
            },
        )
        .expect("definisi host unik");
    linker
}

/// Mengeksekusi contract. Tidak pernah panik ke pemanggil: trap,
/// out-of-gas, dan revert (return code bukan 0) menjadi outcome gagal.
pub fn execute(
    code: &[u8],
    entry: EntryPoint,
    input: &[u8],
    ctx: ExecutionContext,
    storage: BTreeMap<Vec<u8>, Vec<u8>>,
    gas_limit: u64,
) -> ExecutionOutcome {
    let gas_limit = gas_limit.min(DRAFT_MAX_GAS_PER_TX);
    if input.len() > DRAFT_MAX_CONTRACT_IO_BYTES {
        return ExecutionOutcome::failed(0, "input contract melebihi batas draft".into(), storage);
    }
    if code.is_empty() || code.len() > DRAFT_MAX_CONTRACT_CODE_BYTES {
        return ExecutionOutcome::failed(
            0,
            "ukuran kode contract di luar batas draft".into(),
            storage,
        );
    }
    let (engine, module) = match compiled_module(code) {
        Ok(pair) => pair,
        Err(error) => return ExecutionOutcome::failed(0, error, storage),
    };
    let spendable = ctx.contract_balance;
    let limits = StoreLimitsBuilder::new()
        .memory_size(DRAFT_MAX_CONTRACT_MEMORY_BYTES)
        .instances(1)
        .memories(1)
        .tables(4)
        .table_elements(100_000)
        .trap_on_grow_failure(true)
        .build();
    let mut store = Store::new(
        &engine,
        HostState {
            ctx,
            input: input.to_vec(),
            storage,
            register: Vec::new(),
            result: Vec::new(),
            logs: Vec::new(),
            events: Vec::new(),
            log_bytes: 0,
            transfers: Vec::new(),
            spendable,
            limits,
        },
    );
    store.limiter(|state: &mut HostState| &mut state.limits);
    if store.set_fuel(gas_limit).is_err() {
        return ExecutionOutcome::failed(
            0,
            "fuel metering tidak aktif".into(),
            store.into_data().storage,
        );
    }
    let linker = build_linker(&engine);
    let gas_used =
        |store: &Store<HostState>| gas_limit.saturating_sub(store.get_fuel().unwrap_or(0));
    let instance = match linker.instantiate_and_start(&mut store, &module) {
        Ok(instance) => instance,
        Err(error) => {
            let used = gas_used(&store);
            let data = store.into_data();
            return ExecutionOutcome {
                success: false,
                gas_used: used,
                return_value: Vec::new(),
                logs: data.logs,
                events: data.events,
                storage: data.storage,
                transfers: Vec::new(),
                error: Some(format!("instansiasi contract gagal: {error}")),
            };
        }
    };
    // zeles_init opsional: deploy tanpa init dianggap sukses tanpa eksekusi.
    if entry == EntryPoint::Init && module.get_export("zeles_init").is_none() {
        let used = gas_used(&store);
        let data = store.into_data();
        return ExecutionOutcome {
            success: true,
            gas_used: used,
            return_value: data.result,
            logs: data.logs,
            events: data.events,
            storage: data.storage,
            transfers: data.transfers,
            error: None,
        };
    }
    let func = match instance.get_typed_func::<(), i32>(&store, entry.export_name()) {
        Ok(func) => func,
        Err(error) => {
            let used = gas_used(&store);
            let data = store.into_data();
            return ExecutionOutcome::failed(
                used,
                format!(
                    "entry point {} tidak ditemukan: {error}",
                    entry.export_name()
                ),
                data.storage,
            );
        }
    };
    let call_result = func.call(&mut store, ());
    let used = gas_used(&store);
    let data = store.into_data();
    match call_result {
        Ok(0) => ExecutionOutcome {
            success: true,
            gas_used: used,
            return_value: data.result,
            logs: data.logs,
            events: data.events,
            storage: data.storage,
            transfers: data.transfers,
            error: None,
        },
        Ok(code) => {
            let message = if data.result.is_empty() {
                format!("contract revert dengan kode {code}")
            } else {
                format!("contract revert: {}", String::from_utf8_lossy(&data.result))
            };
            ExecutionOutcome {
                success: false,
                gas_used: used,
                return_value: data.result,
                logs: data.logs,
                events: data.events,
                storage: data.storage,
                transfers: Vec::new(),
                error: Some(message),
            }
        }
        Err(error) => {
            // Fuel wasmi ditagih per potongan instruksi, jadi sisa fuel
            // saat trap out-of-fuel bisa > 0. Normalisasi: out-of-gas
            // selalu menagih seluruh gas limit agar fee deterministik dan
            // mudah dijelaskan.
            let out_of_gas = error.as_trap_code() == Some(wasmi::TrapCode::OutOfFuel)
                || error.to_string().contains("all fuel consumed")
                || used >= gas_limit;
            let message = if out_of_gas {
                "out of gas".to_string()
            } else {
                format!("contract trap: {error}")
            };
            ExecutionOutcome {
                success: false,
                gas_used: if out_of_gas { gas_limit } else { used },
                return_value: data.result,
                logs: data.logs,
                events: data.events,
                storage: data.storage,
                transfers: Vec::new(),
                error: Some(message),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const COUNTER_WAT: &str = r#"
(module
  (import "zeles" "input_len" (func $input_len (result i32)))
  (import "zeles" "input_read" (func $input_read (param i32)))
  (import "zeles" "result_set" (func $result_set (param i32 i32)))
  (import "zeles" "storage_get" (func $storage_get (param i32 i32) (result i32)))
  (import "zeles" "register_read" (func $register_read (param i32)))
  (import "zeles" "storage_set" (func $storage_set (param i32 i32 i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "count")
  (func $load (result i64)
    (if (result i64) (i32.eq (call $storage_get (i32.const 0) (i32.const 5)) (i32.const -1))
      (then (i64.const 0))
      (else (call $register_read (i32.const 128)) (i64.load (i32.const 128)))))
  (func $save (param $v i64)
    (i64.store (i32.const 128) (local.get $v))
    (call $storage_set (i32.const 0) (i32.const 5) (i32.const 128) (i32.const 8)))
  (func (export "zeles_init") (result i32)
    (call $input_read (i32.const 64))
    (call $save (i64.load (i32.const 64)))
    (i32.const 0))
  (func (export "zeles_call") (result i32)
    (local $v i64)
    (call $input_read (i32.const 64))
    (local.set $v (call $load))
    (if (i32.eq (i32.load8_u (i32.const 64)) (i32.const 1))
      (then (local.set $v (i64.add (local.get $v) (i64.const 1))) (call $save (local.get $v))))
    (i64.store (i32.const 256) (local.get $v))
    (call $result_set (i32.const 256) (i32.const 8))
    (i32.const 0)))
"#;

    fn ctx(read_only: bool) -> ExecutionContext {
        ExecutionContext {
            caller: zeles_types::address_from_digest(&[1u8; 32]),
            contract_address: zeles_types::address_from_digest(&[2u8; 32]),
            block_height: 7,
            attached_value: 0,
            contract_balance: 0,
            read_only,
        }
    }

    #[test]
    fn counter_init_increment_get() {
        let code = wat::parse_str(COUNTER_WAT).unwrap();
        validate_module(&code).unwrap();
        let init = execute(
            &code,
            EntryPoint::Init,
            &41u64.to_le_bytes(),
            ctx(false),
            BTreeMap::new(),
            1_000_000,
        );
        assert!(init.success, "{:?}", init.error);
        let inc = execute(
            &code,
            EntryPoint::Call,
            &[1],
            ctx(false),
            init.storage,
            1_000_000,
        );
        assert!(inc.success, "{:?}", inc.error);
        assert_eq!(
            u64::from_le_bytes(inc.return_value.clone().try_into().unwrap()),
            42
        );
        assert!(inc.gas_used > 0 && inc.gas_used < 1_000_000);
        let get = execute(
            &code,
            EntryPoint::Call,
            &[2],
            ctx(true),
            inc.storage,
            1_000_000,
        );
        assert!(get.success);
        assert_eq!(u64::from_le_bytes(get.return_value.try_into().unwrap()), 42);
    }

    #[test]
    fn infinite_loop_runs_out_of_gas() {
        let code = wat::parse_str(
            r#"(module (memory (export "memory") 1)
                 (func (export "zeles_call") (result i32) (loop (br 0)) (i32.const 0)))"#,
        )
        .unwrap();
        let out = execute(
            &code,
            EntryPoint::Call,
            &[],
            ctx(false),
            BTreeMap::new(),
            100_000,
        );
        assert!(!out.success);
        assert_eq!(out.gas_used, 100_000);
        assert_eq!(out.error.as_deref(), Some("out of gas"));
    }

    #[test]
    fn excessive_memory_growth_traps() {
        let code = wat::parse_str(
            r#"(module (memory (export "memory") 1)
                 (func (export "zeles_call") (result i32)
                   (drop (memory.grow (i32.const 1000))) (i32.const 0)))"#,
        )
        .unwrap();
        let out = execute(
            &code,
            EntryPoint::Call,
            &[],
            ctx(false),
            BTreeMap::new(),
            1_000_000,
        );
        assert!(!out.success, "grow melewati batas memori harus gagal");
    }

    #[test]
    fn illegal_import_float_and_oversize_rejected() {
        let illegal = wat::parse_str(
            r#"(module (import "env" "foo" (func)) (memory (export "memory") 1)
                 (func (export "zeles_call") (result i32) (i32.const 0)))"#,
        )
        .unwrap();
        assert!(validate_module(&illegal)
            .unwrap_err()
            .contains("import ilegal"));
        let multi_memory = wat::parse_str(
            r#"(module (memory (export "memory") 1) (memory 1)
                 (func (export "zeles_call") (result i32) (i32.const 0)))"#,
        )
        .unwrap();
        assert!(
            validate_module(&multi_memory).is_err(),
            "multi-memory harus dinonaktifkan"
        );
        assert!(validate_module(&vec![0u8; DRAFT_MAX_CONTRACT_CODE_BYTES + 1]).is_err());
        assert!(validate_module(b"bukan wasm").is_err());
        assert!(validate_module(&[]).is_err());
    }

    #[test]
    fn read_only_view_cannot_write_storage() {
        let code = wat::parse_str(COUNTER_WAT).unwrap();
        let out = execute(
            &code,
            EntryPoint::Call,
            &[1],
            ctx(true),
            BTreeMap::new(),
            1_000_000,
        );
        assert!(!out.success);
    }
}
