# Smart Contract ZELES (Fase 3)

Status: **devnet lokal, belum diaudit, bukan public testnet/mainnet.**
Contract adalah WASM saja (tanpa EVM), Rust adalah bahasa utama, dan
contract bersifat **immutable** sejak deploy: tidak ada jalur upgrade
diam-diam di protokol. Upgrade hanya lewat deploy contract baru dan
migrasi eksplisit oleh pengguna.

## Runtime

Engine `wasmi` 2 (interpreter pure Rust) dengan fuel metering dan
kompilasi eager agar gas yang terpakai identik di semua node. Fitur
nondeterministik dinonaktifkan: SIMD, relaxed-SIMD, multi-memory,
memory64, tail-call, extended-const, custom page sizes, dan
wide-arithmetic. Threads, GC, dan component model tidak didukung engine
ini. Float diizinkan hanya dengan kanonisasi NaN profil deterministic
wasmi (std Rust membutuhkannya); jangan pakai float untuk uang. Start
function dilarang. Modul terkompilasi di-cache per node berdasarkan hash
kode; cache tidak mengubah hasil eksekusi maupun fuel.

Validasi deploy menolak: kode kosong atau melebihi batas draft 512 KB,
modul WASM invalid, import di luar host API `zeles` env v1, signature
import yang salah, tidak mengekspor `memory`, dan tidak mengekspor
`zeles_call() -> i32` (`zeles_init() -> i32` opsional).

## Host API env v1

Semua import wajib dari modul `zeles`. Tidak ada akses filesystem,
jaringan, clock acak, atau randomness. Alamat diteruskan sebagai string
`zel...` (71 byte), jumlah ZEL sebagai u128 little-endian 16 byte.

| Fungsi | Signature | Keterangan |
| --- | --- | --- |
| `env_version` | `() -> i32` | Selalu 1 di env ini |
| `input_len` / `input_read(ptr)` | | Input init (args mentah) atau call (`method + 0x00 + args`) |
| `result_set(ptr, len)` | | Return value; pada revert berisi pesan error |
| `caller(ptr) -> i32` | | Alamat pemanggil, mengembalikan panjang |
| `contract_address(ptr) -> i32` | | Alamat contract ini |
| `block_height` | `() -> i64` | Height block yang dieksekusi |
| `attached_value(ptr)` | | ZEL base unit yang dilampirkan pemanggil |
| `contract_balance(ptr)` | | Saldo ZEL contract yang dapat ditransfer keluar |
| `storage_get(key_ptr, key_len) -> i32` | | Panjang value atau -1; value masuk register |
| `register_read(ptr)` | | Menyalin register hasil `storage_get` |
| `storage_set(key_ptr, key_len, value_ptr, value_len)` | | Storage terisolasi per contract |
| `storage_remove(key_ptr, key_len) -> i32` | | 1 bila key sebelumnya ada |
| `log(ptr, len)` / `event(ptr, len)` | | Masuk outcome transaksi; event konvensi JSON |
| `transfer(to_ptr, to_len, amount_ptr) -> i32` | | Transfer ZEL keluar; 0 sukses, -1 gagal. Penerima tidak menjalankan kode |
| `sha3_256(ptr, len, out_ptr)` | | Precompile hash |
| `verify_ml_dsa(pk, msg, sig) -> i32` | | Precompile verifikasi ML-DSA-44 (context ZELES) |
| `panic(ptr, len)` | | Trap dengan pesan; state di-rollback |

**Cross-contract call sengaja belum ada di env v1.** Tidak ada host
function untuk memanggil contract lain, sehingga reentrancy tidak
mungkin. Batas kedalaman dan proteksi reentrancy akan dirancang sebelum
fitur itu dibuka; sampai saat itu contract tidak dapat memanggil contract
lain secara diam-diam.

Pustaka Rust `zeles-contract` membungkus API ini dengan helper storage
bertipe (`u64`/`u128`/string), `caller()`, `attached_value()`,
`event_json()`, `transfer()`, revert rapi lewat `Err(...)`, dan makro
`export_contract!`.

## Transaksi, gas, dan fee (parameter DRAFT)

- `deploy`: kode WASM + init args + attached deposit. Alamat contract
  deterministik dari chain ID, deployer, nonce, dan hash kode.
- `call`: alamat contract + method + args + attached ZEL + gas limit.
- Fee predictable: pengirim menetapkan fee maksimum yang wajib minimal
  **base fee 1.000 base unit + gas_limit × 1 base unit**. Fee terpotong
  adalah base fee + gas terpakai; sisa dikembalikan ke pengirim.
- Gas = fuel wasmi per instruksi + biaya host function (dasar 100,
  1/byte data; SHA3-256 500; verifikasi ML-DSA 50.000).
- Batas draft: gas per transaksi 10.000.000, gas per block 50.000.000,
  memori contract 16 MiB, total storage contract 1 MiB, key 256 byte,
  value 16 KiB, input/return 64 KiB, log+event 64 entri/16 KiB.
- Storage deposit draft: 100 base unit per byte kode, terkunci di
  contract dan terakuntansi dalam supply (tidak dapat ditarik contract).
- Kegagalan (modul invalid, contract tidak ditemukan, trap, out-of-gas,
  revert) tetap final di block: nonce naik dan base fee + gas terpakai
  terpotong, tetapi perubahan storage, attached value, dan storage
  deposit di-rollback atomik. Out-of-gas menagih seluruh gas limit.
- Fee contract masuk pembagian fee block yang sama dengan transaksi lain
  (draft 80% reward validator/delegator, 20% burn). Supply tidak pernah
  bertambah: total terakuntansi + burned selalu 1.000.000.000 ZEL.

Outcome transaksi (status, gas_used, fee_charged, alamat contract,
return value, log, event, error) tersimpan di record transaksi dan
tersedia lewat `GET /tx/{id}`. Query read-only: `GET /contract/{address}`
dan `POST /contract/{address}/view` (view tidak mengubah state; storage
write dan transfer keluar dilarang di view).

## Standar ZRC-20 (fungible token)

Interface wajib (method, args JSON, jumlah string u128 base unit):

| Method | Args | Hasil |
| --- | --- | --- |
| init | `name`, `symbol`, `decimals`, `total_supply` | Metadata; supply awal ke deployer |
| `transfer` | `to`, `amount` | `{"balance": "..."}` pengirim |
| `balance_of` | `address` | `{"address": "...", "balance": "..."}` |
| `total_supply` | – | `{"total_supply": "..."}` |
| `approve` | `spender`, `amount` | `{"allowance": "..."}` |
| `allowance` | `owner`, `spender` | `{"allowance": "..."}` |
| `transfer_from` | `from`, `to`, `amount` | `{"balance": "..."}` pemilik |
| `metadata` | – | `name`, `symbol`, `decimals`, `total_supply` |

Event wajib: `Transfer` (`from`, `to`, `amount`; mint awal memakai
`from` kosong) dan `Approval` (`owner`, `spender`, `amount`) sebagai
JSON. Contoh implementasi: `examples/zrc20-token`.

ZRC-721 (NFT) dan ZRC-1155 (multi-token) **belum diimplementasikan**;
keduanya direncanakan di atas host API yang sama setelah ZRC-20 stabil
di public testnet.

## Contoh dan cara build

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/hello-counter/Cargo.toml
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/zrc20-token/Cargo.toml
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/escrow/Cargo.toml
./scripts/demo-phase3.sh
```

Contoh tidak masuk Cargo workspace utama agar CI tidak membutuhkan
target wasm32; demo Fase 3 membangunnya dari source. Ukuran hasil
release contoh saat ini sekitar 50–58 KB per contract.

Deploy/call/view dari CLI:

```bash
zeles deploy --key a.sk --wasm hello_counter.wasm --init-args '{"initial":41}'
zeles call --key a.sk --contract zel... --method increment --args '{"by":1}'
zeles view --contract zel... --method get
zeles contract zel...
```

## Batasan tersisa

Belum diaudit; belum ada cross-contract call, verifikasi source di
explorer, storage trie/pruning, rate limit RPC, atau perlindungan DoS
layak publik. Parameter gas/fee/deposit di atas seluruhnya DRAFT dan
dapat berubah sebelum public testnet.
