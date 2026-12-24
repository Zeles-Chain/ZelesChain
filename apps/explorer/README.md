# ZELES Explorer

Explorer ZELES CHAIN untuk **devnet lokal**: block, transaksi, alamat,
validator, dan contract. ZEL devnet tidak bernilai dan jaringan bisa di-reset.

Status: **Fase 4 — dibangun** (statis, tanpa build step, tanpa framework/CDN).

## Menjalankan

Disajikan server devnet di `/explorer/` (logo dari `../assets/zeles-logo.png`,
dengan fallback teks bila logo tidak ada). Explorer memakai **fetch langsung
ke RPC** tanpa SDK/WASM, jadi tetap jalan walau modul kripto belum dibangun;
satu-satunya pemakaian SDK adalah validasi checksum alamat saat pencarian,
dan itu pun opsional (bila SDK tidak termuat, cek format saja lalu RPC yang
memutuskan).

Konfigurasi RPC: query `?rpc=` mengalahkan localStorage `zeles.rpcUrl`
mengalahkan default `http://127.0.0.1:26657`.

## Fitur

- Beranda: status jaringan (chain_id, height, validator aktif/total, total
  stake, finality ≥2/3), block terakhir, validator + stake + status jailed.
  Auto-refresh 5 detik, jeda saat tab tersembunyi.
- Pencarian satu input: angka → block, 64 hex → tx, `zel…` → alamat
  (validasi format + checksum bila SDK tersedia).
- Routing hash: `#/block/N`, `#/tx/ID`, `#/address/ADDR`, `#/validators`.
- Halaman block: semua field + daftar `tx_records` (jenis, dari, ke, jumlah,
  fee, outcome/gas contract).
- Halaman tx: field lengkap + outcome (status, gas_used, fee_charged,
  contract_address, return value, logs, events, error); public key/signature
  ML-DSA yang panjang disembunyikan di `<details>`.
- Halaman alamat: saldo, nonce, info contract bila contract, staking
  (delegasi, unbonding, pending reward, status validator), riwayat tx dengan
  paginasi limit/offset.
- Link ke wallet di `../wallet/`.

## Keamanan & ketahanan

- Semua data dari RPC di-escape sebelum masuk HTML (anti-XSS), termasuk
  logs/events/return value contract.
- Alamat/hash dipotong untuk tampilan dengan `title` berisi nilai penuh +
  tombol salin.
- Endpoint yang belum ada di node ditangani rapi: beranda fallback dari
  `/network` ke `/health` + `/validators`, dan bagian yang gagal menampilkan
  pesan, bukan halaman kosong.

## Endpoint RPC yang dipakai

`GET /network`, `GET /blocks?limit=`, `GET /block/{height}` (dengan
`tx_records`), `GET /tx/{id}`, `GET /validators`, `GET /address/{addr}`,
`GET /address/{addr}/txs?limit=&offset=`, `GET /staking/{addr}`,
`GET /contract/{addr}`.

## File

- `index.html` — kerangka + kotak pencarian.
- `app.js` — routing hash, fetch RPC, render semua halaman.
- `style.css` — tema hitam + oranye `#FF6B00`, responsif, tanpa font eksternal.

## Batasan jujur

- Belum ada verifikasi source contract, grafik, atau pencarian nama.
- Bentuk respons endpoint baru (`/network`, `/blocks`, `/address/...`)
  ditangani defensif terhadap variasi nama field; sesuaikan bila kontrak RPC
  final berbeda.
