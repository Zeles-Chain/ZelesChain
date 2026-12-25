# Smart Contract ZELES

Status: **jaringan lingkaran kecil, belum diaudit, bukan mainnet.**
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
| `call_contract(addr, method, args, attached_ptr) -> i32` | | Cross-contract call Fase 5 (lihat bawah); sukses = panjang return value di register, gagal = -1 dan register berisi pesan error |
| `sha3_256(ptr, len, out_ptr)` | | Precompile hash |
| `verify_ml_dsa(pk, msg, sig) -> i32` | | Precompile verifikasi ML-DSA-44 (context ZELES) |
| `panic(ptr, len)` | | Trap dengan pesan; state di-rollback |

## Cross-contract call (Fase 5)

`call_contract` memanggil method contract lain dengan args JSON dan
attached ZEL opsional. Aturan runtime:

- `caller` di contract tujuan adalah alamat contract pemanggil,
  sehingga pola ZRC-20 `approve` + `transfer_from` bekerja (dipakai
  AMM untuk menarik token pengguna).
- **Reentrancy mustahil**: contract yang sedang berada di call stack
  tidak dapat dipanggil lagi, termasuk memanggil diri sendiri.
- Kedalaman call stack maksimum 4 (termasuk contract terluar).
- Gas yang diteruskan 63/64 sisa fuel pemanggil; gas subcall terpotong
  dari budget pemanggil, biaya dasar subcall 5.000 gas + 1/byte.
- Kegagalan subcall (revert, trap, out-of-gas) me-rollback atomik
  seluruh perubahan subcall — storage, saldo, transfer, log/event —
  dan dikembalikan sebagai error ke pemanggil, yang dapat melanjutkan
  atau ikut revert. Kegagalan transaksi terluar tetap me-rollback
  semuanya.
- View call meneruskan read-only ke semua subcall dan melarang
  attached value, storage write, dan transfer keluar di seluruh pohon
  panggilan.

Pustaka Rust `zeles-contract` membungkus API ini dengan helper storage
bertipe (`u64`/`u128`/string), `caller()`, `attached_value()`,
`event_json()`, `transfer()`, `call_contract()` /
`call_contract_json()`, revert rapi lewat `Err(...)`, dan makro
`export_contract!`. Penulis contract tetap wajib pola
checks-effects-interactions: perbarui state sendiri sebelum panggilan
eksternal.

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

## AMM Swap (contoh resmi)

`examples/amm-swap` adalah pool constant-product dua aset dengan fee
swap 0,3% untuk penyedia likuiditas, token LP internal, proteksi
slippage `min_out`/`min_lp`, dan deadline berbasis block height. Dua
mode: native (init `{"token":...}` → ZEL ⇄ token, contoh ZEL/ZUSD) dan
token-token (init `{"token_a":...,"token_b":...}`, contoh WZEL/ZUSD dan
WBTC/ZUSD; kedua sisi ditarik lewat `approve` + `transfer_from`).
Method generik: `pool_info`, `quote_a_in`, `quote_b_in`, `lp_balance`
(view), `swap_a_for_b`, `swap_b_for_a`, `add_liquidity_tokens`,
`remove_liquidity`; method lama mode native (`quote_zel_in`,
`add_liquidity`, `swap_zel_for_token`, `swap_token_for_zel`) tetap ada.
Likuiditas awal mengunci 1.000 unit LP selamanya. Token
fee-on-transfer/rebasing tidak didukung. SDK menyediakan helper pool
generik dan wrap/unwrap (TypeScript: `poolInfo`, `quotePool`,
`swapPool`, `addLiquidityTokens`, `wrapZel`, `unwrapZel`), dan web
wallet punya tab Swap dengan pemilih pasangan dan logo token.

Token contoh yang di-seed devnet lokal (`scripts/seed-swap.mjs`):

- **ZUSD** — ZRC-20 9 desimal (`examples/zrc20-token`).
- **WZEL** — wrapped ZEL (`examples/wzel`): `deposit` melampirkan ZEL
  dan mencetak WZEL 1:1, `withdraw` membakar WZEL dan mengembalikan
  ZEL 1:1; invariant saldo ZEL contract == total supply WZEL, view
  `reserve` membuktikannya. Supply awal 0.
- **WBTC** — ZRC-20 8 desimal bernama Wrapped BTC (token testnet untuk
  uji swap, bukan klaim bridge BTC asli; lihat `examples/wbtc`).

Pool awal devnet lokal dalam agar swap stabil: ZEL/ZUSD
1.000.000/1.000.000, WZEL/ZUSD 500.000/500.000, WBTC/ZUSD
10/1.000.000 (harga awal 1 WBTC = 100.000 ZUSD). Swap 1.000 ZUSD di
pool WBTC/ZUSD berdampak harga < 0,5% di luar fee. Semua likuiditas
dari akun genesis; total ZEL tetap tepat 1 miliar.

## Standar ZRC-721 (NFT)

Interface wajib (args JSON; `token_id` string alfanumerik/`-`/`_`
maksimum 64 karakter, unik selamanya di contract):

| Method | Args | Hasil |
| --- | --- | --- |
| init | `name`, `symbol` | Metadata; deployer adalah minter awal |
| `mint` | `to`, `token_id`, `uri` (opsional) | `{"token_id", "owner"}` |
| `transfer` | `to`, `token_id` | Pemilik atau yang di-approve |
| `approve` | `spender`, `token_id` | Hanya pemilik; approval hilang setelah transfer |
| `owner_of` | `token_id` | `{"token_id", "owner"}` |
| `balance_of` | `address` | `{"address", "balance"}` (jumlah NFT) |
| `token_uri` | `token_id` | `{"token_id", "uri"}` |
| `total_supply` / `metadata` | – | Jumlah NFT / `name`, `symbol`, `total_supply` |

Event wajib: `Transfer` (`from`, `to`, `token_id`; mint memakai `from`
kosong) dan `Approval` (`owner`, `spender`, `token_id`). Metadata
off-chain dirujuk lewat `uri` (mis. `ipfs://...` atau URL HTTPS);
contract tidak memvalidasi isi URI. Contoh: `examples/zrc721-nft`.

## Standar ZRC-1155 (multi-token)

Satu contract menampung banyak jenis token (fungible maupun NFT)
dengan ID numerik string u128. Interface wajib:

| Method | Args | Hasil |
| --- | --- | --- |
| init | `name`, `symbol`, `uri_template` (opsional, `{id}` diganti ID) | Metadata; deployer minter awal |
| `mint` | `to`, `id`, `amount` | Cetak `amount` unit ID tersebut |
| `mint_batch` | `to`, `ids[]`, `amounts[]` | Cetak banyak ID sekaligus (atomik) |
| `transfer` | `to`, `id`, `amount` | Pindah dari pemanggil |
| `transfer_batch` | `to`, `ids[]`, `amounts[]` | Pindah banyak ID sekaligus (atomik) |
| `approve_all` | `operator`, `approved` (bool) | Operator boleh memindahkan semua ID pemilik |
| `is_approved_all` | `owner`, `operator` | `{"approved": bool}` |
| `balance_of` | `address`, `id` | `{"address", "id", "balance"}` |
| `balance_of_batch` | `addresses[]`, `ids[]` | Daftar saldo sejajar input |
| `uri` | `id` | `{"id", "uri"}` dari template |
| `metadata` | – | `name`, `symbol`, `uri_template` |

Event wajib: `TransferSingle` (`operator`, `from`, `to`, `id`,
`amount`), `TransferBatch` (`operator`, `from`, `to`, `ids`,
`amounts`), dan `ApprovalAll` (`owner`, `operator`, `approved`).
Batch wajib atomik: satu kegagalan membatalkan seluruh batch.
Implementasi contoh ZRC-1155 menyusul; standar ini sudah tetap agar
wallet/explorer dapat dibangun di atasnya.

## Contoh dan cara build

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/hello-counter/Cargo.toml
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/zrc20-token/Cargo.toml
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/escrow/Cargo.toml
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/amm-swap/Cargo.toml
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/zrc721-nft/Cargo.toml
./scripts/demo-phase3.sh
./scripts/demo-phase5.sh
```

Contoh tidak masuk Cargo workspace utama agar CI tidak membutuhkan
target wasm32; demo membangunnya dari source. Ukuran hasil release
contoh saat ini sekitar 50–84 KB per contract.

Deploy/call/view dari CLI:

```bash
zeles deploy --key a.sk --wasm hello_counter.wasm --init-args '{"initial":41}'
zeles call --key a.sk --contract zel... --method increment --args '{"by":1}'
zeles view --contract zel... --method get
zeles contract zel...
```

## Batasan tersisa

Belum diaudit; belum ada verifikasi source di explorer, storage
trie/pruning, atau contoh ZRC-1155. Parameter gas/fee/deposit di atas
seluruhnya DRAFT dan dapat berubah sebelum jaringan dibuka lebih luas.
