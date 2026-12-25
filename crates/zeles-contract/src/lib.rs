//! Pustaka menulis smart contract WASM ZELES dalam Rust (Fase 3).
//!
//! Contract mengekspor `zeles_init() -> i32` (opsional) dan
//! `zeles_call() -> i32`, mengimpor host API modul `zeles` env v1, dan
//! memakai konvensi input: init menerima args mentah (contoh resmi: JSON),
//! call menerima `method + 0x00 + args` (args contoh resmi: JSON).
//! Return code 0 berarti sukses; bukan 0 berarti revert dengan pesan di
//! result. Trap/panic juga menggagalkan transaksi dengan rollback atomik.
//!
//! Contoh pemakaian ada di `examples/hello-counter`, `examples/zrc20-token`,
//! dan `examples/escrow`. Build:
//!
//! ```bash
//! rustup target add wasm32-unknown-unknown
//! cargo build --release --target wasm32-unknown-unknown \
//!   --manifest-path examples/hello-counter/Cargo.toml
//! ```
//!
//! Fase 5: cross-contract call terbatas lewat [`call_contract`]
//! (kedalaman maksimum 4, reentrancy ke contract di call stack dilarang
//! runtime, kegagalan subcall rollback atomik dan dikembalikan sebagai
//! `Err`). Contract juga dapat mentransfer ZEL keluar lewat [`transfer`].

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = "ZELES CHAIN";
/// Versi host API yang dipakai pustaka ini.
pub const ENV_VERSION: i32 = 1;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "zeles")]
extern "C" {
    #[link_name = "env_version"]
    fn host_env_version() -> i32;
    #[link_name = "input_len"]
    fn host_input_len() -> i32;
    #[link_name = "input_read"]
    fn host_input_read(ptr: i32);
    #[link_name = "result_set"]
    fn host_result_set(ptr: i32, len: i32);
    #[link_name = "caller"]
    fn host_caller(ptr: i32) -> i32;
    #[link_name = "contract_address"]
    fn host_contract_address(ptr: i32) -> i32;
    #[link_name = "block_height"]
    fn host_block_height() -> i64;
    #[link_name = "attached_value"]
    fn host_attached_value(ptr: i32);
    #[link_name = "contract_balance"]
    fn host_contract_balance(ptr: i32);
    #[link_name = "storage_get"]
    fn host_storage_get(key_ptr: i32, key_len: i32) -> i32;
    #[link_name = "register_read"]
    fn host_register_read(ptr: i32);
    #[link_name = "storage_set"]
    fn host_storage_set(key_ptr: i32, key_len: i32, value_ptr: i32, value_len: i32);
    #[link_name = "storage_remove"]
    fn host_storage_remove(key_ptr: i32, key_len: i32) -> i32;
    #[link_name = "log"]
    fn host_log(ptr: i32, len: i32);
    #[link_name = "event"]
    fn host_event(ptr: i32, len: i32);
    #[link_name = "transfer"]
    fn host_transfer(to_ptr: i32, to_len: i32, amount_ptr: i32) -> i32;
    #[link_name = "call_contract"]
    fn host_call_contract(
        addr_ptr: i32,
        addr_len: i32,
        method_ptr: i32,
        method_len: i32,
        args_ptr: i32,
        args_len: i32,
        attached_ptr: i32,
    ) -> i32;
    #[link_name = "sha3_256"]
    fn host_sha3_256(ptr: i32, len: i32, out_ptr: i32);
    #[link_name = "verify_ml_dsa"]
    fn host_verify_ml_dsa(
        pk_ptr: i32,
        pk_len: i32,
        msg_ptr: i32,
        msg_len: i32,
        sig_ptr: i32,
        sig_len: i32,
    ) -> i32;
    #[link_name = "panic"]
    fn host_panic(ptr: i32, len: i32);
}

#[cfg(not(target_arch = "wasm32"))]
mod host_stub {
    // Stub host agar crate dapat di-build/di-test di luar WASM. Semua
    // fungsi panik: logika contract hanya berjalan di runtime ZELES.
    macro_rules! stub {
        ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty) => {
            #[allow(unused_variables)]
            pub unsafe fn $name($($arg: $ty),*) -> $ret {
                panic!("zeles-contract hanya berjalan di dalam runtime WASM ZELES")
            }
        };
        ($name:ident($($arg:ident: $ty:ty),* $(,)?)) => {
            #[allow(unused_variables)]
            pub unsafe fn $name($($arg: $ty),*) {
                panic!("zeles-contract hanya berjalan di dalam runtime WASM ZELES")
            }
        };
    }
    stub!(host_env_version() -> i32);
    stub!(host_input_len() -> i32);
    stub!(host_input_read(ptr: i32));
    stub!(host_result_set(ptr: i32, len: i32));
    stub!(host_caller(ptr: i32) -> i32);
    stub!(host_contract_address(ptr: i32) -> i32);
    stub!(host_block_height() -> i64);
    stub!(host_attached_value(ptr: i32));
    stub!(host_contract_balance(ptr: i32));
    stub!(host_storage_get(key_ptr: i32, key_len: i32) -> i32);
    stub!(host_register_read(ptr: i32));
    stub!(host_storage_set(key_ptr: i32, key_len: i32, value_ptr: i32, value_len: i32));
    stub!(host_storage_remove(key_ptr: i32, key_len: i32) -> i32);
    stub!(host_log(ptr: i32, len: i32));
    stub!(host_event(ptr: i32, len: i32));
    stub!(host_transfer(to_ptr: i32, to_len: i32, amount_ptr: i32) -> i32);
    stub!(
        host_call_contract(
            addr_ptr: i32,
            addr_len: i32,
            method_ptr: i32,
            method_len: i32,
            args_ptr: i32,
            args_len: i32,
            attached_ptr: i32,
        ) -> i32
    );
    stub!(host_sha3_256(ptr: i32, len: i32, out_ptr: i32));
    stub!(
        host_verify_ml_dsa(
            pk_ptr: i32,
            pk_len: i32,
            msg_ptr: i32,
            msg_len: i32,
            sig_ptr: i32,
            sig_len: i32,
        ) -> i32
    );
    stub!(host_panic(ptr: i32, len: i32));
}

#[cfg(not(target_arch = "wasm32"))]
use host_stub::*;

fn ptr(bytes: &[u8]) -> i32 {
    bytes.as_ptr() as i32
}

/// Versi host API runtime.
pub fn env_version() -> i32 {
    unsafe { host_env_version() }
}

/// Input mentah pemanggilan (init: args; call: method + 0x00 + args).
pub fn input() -> Vec<u8> {
    let len = unsafe { host_input_len() }.max(0) as usize;
    let mut buffer = vec![0u8; len];
    if len > 0 {
        unsafe { host_input_read(buffer.as_mut_ptr() as i32) };
    }
    buffer
}

/// Memisah input call menjadi (method, args).
pub fn method_and_args() -> (String, Vec<u8>) {
    let input = input();
    match input.iter().position(|byte| *byte == 0) {
        Some(index) => (
            String::from_utf8_lossy(&input[..index]).into_owned(),
            input[index + 1..].to_vec(),
        ),
        None => (String::from_utf8_lossy(&input).into_owned(), Vec::new()),
    }
}

/// Menetapkan return value contract.
pub fn result_set(bytes: &[u8]) {
    unsafe { host_result_set(ptr(bytes), bytes.len() as i32) }
}

/// Menetapkan return value JSON.
pub fn result_json(json: &str) {
    result_set(json.as_bytes())
}

fn read_address(which: unsafe fn(i32) -> i32) -> String {
    let mut buffer = vec![0u8; 128];
    let len = unsafe { which(buffer.as_mut_ptr() as i32) }.max(0) as usize;
    buffer.truncate(len.min(buffer.len()));
    String::from_utf8_lossy(&buffer).into_owned()
}

/// Alamat pemanggil (`zel...`).
pub fn caller() -> String {
    read_address(|ptr| unsafe { host_caller(ptr) })
}

/// Alamat contract ini sendiri (`zel...`).
pub fn contract_address() -> String {
    read_address(|ptr| unsafe { host_contract_address(ptr) })
}

/// Height block yang sedang dieksekusi.
pub fn block_height() -> u64 {
    unsafe { host_block_height() }.max(0) as u64
}

fn read_u128(which: unsafe fn(i32)) -> u128 {
    let mut buffer = [0u8; 16];
    unsafe { which(buffer.as_mut_ptr() as i32) };
    u128::from_le_bytes(buffer)
}

/// ZEL base unit yang dilampirkan pemanggil pada call/deploy ini.
pub fn attached_value() -> u128 {
    read_u128(|ptr| unsafe { host_attached_value(ptr) })
}

/// Saldo ZEL contract (base unit) yang masih dapat ditransfer keluar.
pub fn contract_balance() -> u128 {
    read_u128(|ptr| unsafe { host_contract_balance(ptr) })
}

/// Membaca storage contract ini. Storage terisolasi antar contract oleh
/// runtime; tidak ada cara membaca storage contract lain di env v1.
pub fn storage_get(key: &[u8]) -> Option<Vec<u8>> {
    let len = unsafe { host_storage_get(ptr(key), key.len() as i32) };
    if len < 0 {
        return None;
    }
    let mut buffer = vec![0u8; len as usize];
    if !buffer.is_empty() {
        unsafe { host_register_read(buffer.as_mut_ptr() as i32) };
    }
    Some(buffer)
}

/// Menulis storage contract ini.
pub fn storage_set(key: &[u8], value: &[u8]) {
    unsafe { host_storage_set(ptr(key), key.len() as i32, ptr(value), value.len() as i32) }
}

/// Menghapus key storage; mengembalikan true bila sebelumnya ada.
pub fn storage_remove(key: &[u8]) -> bool {
    unsafe { host_storage_remove(ptr(key), key.len() as i32) != 0 }
}

pub fn storage_get_u64(key: &[u8]) -> u64 {
    storage_get(key)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_le_bytes)
        .unwrap_or(0)
}

pub fn storage_set_u64(key: &[u8], value: u64) {
    storage_set(key, &value.to_le_bytes())
}

pub fn storage_get_u128(key: &[u8]) -> u128 {
    storage_get(key)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u128::from_le_bytes)
        .unwrap_or(0)
}

pub fn storage_set_u128(key: &[u8], value: u128) {
    storage_set(key, &value.to_le_bytes())
}

pub fn storage_get_string(key: &[u8]) -> Option<String> {
    storage_get(key).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

pub fn storage_set_string(key: &[u8], value: &str) {
    storage_set(key, value.as_bytes())
}

/// Log debug contract (masuk outcome transaksi, dibatasi runtime).
pub fn log(message: &str) {
    unsafe { host_log(ptr(message.as_bytes()), message.len() as i32) }
}

/// Event contract sebagai string JSON (masuk outcome transaksi).
pub fn event_json(json: &str) {
    unsafe { host_event(ptr(json.as_bytes()), json.len() as i32) }
}

/// Mentransfer ZEL dari saldo contract ke alamat penerima. Penerima tidak
/// menjalankan kode (tidak ada reentrancy). Mengembalikan false bila saldo
/// tidak cukup atau alamat tidak valid.
pub fn transfer(to: &str, amount_base_units: u128) -> bool {
    let amount = amount_base_units.to_le_bytes();
    unsafe { host_transfer(ptr(to.as_bytes()), to.len() as i32, amount.as_ptr() as i32) == 0 }
}

fn read_register(len: usize) -> Vec<u8> {
    let mut buffer = vec![0u8; len];
    if !buffer.is_empty() {
        unsafe { host_register_read(buffer.as_mut_ptr() as i32) };
    }
    buffer
}

/// Memanggil contract lain (cross-contract call Fase 5).
///
/// `caller` di contract tujuan adalah alamat contract ini, jadi pola
/// ZRC-20 `approve` + `transfer_from` bekerja: pengguna approve contract
/// ini, lalu contract ini menarik token pengguna. `attached` ZEL (base
/// unit) berpindah dari saldo contract ini ke contract tujuan sebelum
/// eksekusi. Gas yang diteruskan 63/64 sisa fuel; gas subcall terpotong
/// dari budget pemanggil.
///
/// Kegagalan subcall (revert, trap, out-of-gas, reentrancy, kedalaman
/// maksimum, contract tidak ditemukan) me-rollback atomik seluruh
/// perubahan subcall dan dikembalikan sebagai `Err(pesan)`; pemanggil
/// dapat melanjutkan atau ikut revert. Sukses mengembalikan return
/// value contract tujuan.
pub fn call_contract(
    address: &str,
    method: &str,
    args: &[u8],
    attached: u128,
) -> Result<Vec<u8>, String> {
    let amount = attached.to_le_bytes();
    let status = unsafe {
        host_call_contract(
            ptr(address.as_bytes()),
            address.len() as i32,
            ptr(method.as_bytes()),
            method.len() as i32,
            ptr(args),
            args.len() as i32,
            amount.as_ptr() as i32,
        )
    };
    if status < 0 {
        // Register berisi pesan error; panjangnya tidak dikembalikan host,
        // jadi baca lewat storage_get trik tidak tersedia — pesan error
        // dibaca dengan batas tetap dan dipotong di NUL pertama.
        let bytes = read_register(512);
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        let message = String::from_utf8_lossy(&bytes[..end]).into_owned();
        return Err(if message.is_empty() {
            "subcall gagal".to_string()
        } else {
            message
        });
    }
    Ok(read_register(status as usize))
}

/// Seperti [`call_contract`] dengan args dan hasil JSON (konvensi contoh
/// resmi ZELES).
pub fn call_contract_json(
    address: &str,
    method: &str,
    args_json: &str,
    attached: u128,
) -> Result<String, String> {
    let bytes = call_contract(address, method, args_json.as_bytes(), attached)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Hash SHA3-256 lewat host (precompile).
pub fn sha3_256(data: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    unsafe { host_sha3_256(ptr(data), data.len() as i32, out.as_mut_ptr() as i32) };
    out
}

/// Verifikasi signature ML-DSA-44 lewat host (precompile). Pesan adalah
/// byte mentah; context tanda tangan ZELES dipakai runtime.
pub fn verify_ml_dsa(public_key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    unsafe {
        host_verify_ml_dsa(
            ptr(public_key),
            public_key.len() as i32,
            ptr(message),
            message.len() as i32,
            ptr(signature),
            signature.len() as i32,
        ) != 0
    }
}

/// Menggagalkan eksekusi dengan pesan (trap; state di-rollback runtime).
pub fn panic(message: &str) -> ! {
    unsafe { host_panic(ptr(message.as_bytes()), message.len() as i32) };
    // Host panic selalu trap; baris ini hanya untuk tipe `!` di stub host.
    #[allow(unreachable_code)]
    loop {
        std::hint::spin_loop();
    }
}

/// Revert rapi: pesan menjadi return value dan entry point mengembalikan 1.
/// Pakai lewat `Err(...)` dari fungsi init/call bila memungkinkan.
pub fn revert(message: &str) -> ! {
    result_set(message.as_bytes());
    panic(message)
}

fn install_panic_hook() {
    #[cfg(target_arch = "wasm32")]
    {
        std::panic::set_hook(Box::new(|info| {
            let message = format!("{info}");
            unsafe { host_panic(ptr(message.as_bytes()), message.len() as i32) };
        }));
    }
}

/// Menjalankan fungsi init/call dan mengubah `Err` menjadi revert rapi.
pub fn run_entry(entry: fn() -> Result<(), String>) -> i32 {
    install_panic_hook();
    match entry() {
        Ok(()) => 0,
        Err(message) => {
            result_set(message.as_bytes());
            1
        }
    }
}

/// Mengekspor entry point contract.
///
/// ```ignore
/// fn init() -> Result<(), String> { Ok(()) }
/// fn call() -> Result<(), String> { Ok(()) }
/// zeles_contract::export_contract!(init = init, call = call);
/// ```
#[macro_export]
macro_rules! export_contract {
    (init = $init:path, call = $call:path) => {
        #[no_mangle]
        pub extern "C" fn zeles_init() -> i32 {
            $crate::run_entry($init)
        }
        #[no_mangle]
        pub extern "C" fn zeles_call() -> i32 {
            $crate::run_entry($call)
        }
    };
    (call = $call:path) => {
        #[no_mangle]
        pub extern "C" fn zeles_call() -> i32 {
            $crate::run_entry($call)
        }
    };
}

#[cfg(test)]
mod tests {
    #[test]
    fn env_version_is_one() {
        assert_eq!(super::ENV_VERSION, 1);
    }
}
