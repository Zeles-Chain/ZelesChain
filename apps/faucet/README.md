# ZELES Faucet

Faucet **devnet/testnet** ZELES CHAIN: membagikan ZEL devnet gratis.
Token devnet tidak bernilai dan jaringan bisa di-reset.

Status: **Fase 4 — dibangun** (backend Node tanpa dependensi + halaman klaim
statis mandiri).

## Menjalankan

Butuh Node 22+ dan SDK TypeScript ZELES yang sudah dibangun (signing
ML-DSA-44 via WASM dari `packages/sdk-ts`; faucet tidak mengimplementasikan
kripto sendiri).

```bash
# file kunci: seed hex akun faucet, di luar repo, izin ketat
chmod 600 /path/ke/faucet-seed.hex
FAUCET_KEY_FILE=/path/ke/faucet-seed.hex node apps/faucet/server.mjs
# buka http://127.0.0.1:18081
```

Server **menolak start** bila `FAUCET_KEY_FILE` absen/tidak terbaca/bukan hex.
Bila SDK/WASM belum tersedia, server tetap start tetapi `/api/status` dan
klaim menjawab `503` dengan pesan jelas, dan akan retry memuat SDK pada
request berikutnya (tidak perlu restart setelah SDK dibangun).

## Konfigurasi (env)

| Env | Default | Keterangan |
| --- | --- | --- |
| `ZELES_RPC` | `http://127.0.0.1:26657` | RPC node devnet |
| `FAUCET_PORT` | `18081` | Port HTTP faucet |
| `FAUCET_HOST` | `127.0.0.1` | Bind address. Mengubahnya memaparkan faucet ke jaringan — wajib reverse proxy + captcha + rate limit di depan |
| `FAUCET_KEY_FILE` | *(wajib)* | Path file seed hex akun faucet |
| `FAUCET_AMOUNT_ZEL` | `10` | ZEL per klaim publik |
| `FAUCET_COOLDOWN_SECS` | `86400` | Cooldown per alamat **dan** per IP |
| `FAUCET_MAX_BALANCE_ZEL` | `50` | Tolak klaim bila saldo penerima di atas ini |
| `FAUCET_DAILY_BUDGET_ZEL` | `10000` | Budget harian, reset tengah malam UTC |
| `TURNSTILE_SECRET_KEY` | *(kosong)* | Bila diisi, captcha Cloudflare Turnstile diverifikasi server-side |
| `TURNSTILE_SITE_KEY` | *(kosong)* | Site key untuk widget di halaman klaim |
| `FAUCET_STATE_FILE` | di samping key file | JSON cooldown/budget persisten |
| `FAUCET_DEV_AMOUNT_ZEL` | `100` | **Hanya konfigurasi rencana** — mode developer terverifikasi belum aktif (belum ada OAuth GitHub), klaim publik tetap `FAUCET_AMOUNT_ZEL` |
| `ZELES_SDK_WASM` | *(cari otomatis)* | Path file `.wasm` SDK bila pencarian otomatis gagal |

Tanpa `TURNSTILE_SECRET_KEY`, captcha **nonaktif** dan `/api/status`
mengatakannya jujur (`captcha_enabled: false`). Mode itu hanya untuk lokal;
jangan paparkan faucet tanpa captcha ke internet. Halaman klaim hanya memuat
script eksternal Turnstile bila site key dikonfigurasi.

## API

- `GET /api/status` →
  `{chain_id, faucet_address, balance_zel, amount_zel, cooldown_secs,
  max_balance_zel, captcha_enabled, turnstile_site_key, daily_remaining_zel,
  dev_amount_zel, dev_mode_enabled}` atau `503 {error, ...}` bila RPC/SDK mati.
- `POST /api/claim` body `{address, captcha_token?}` →
  `{tx_id, amount_zel, height}` atau `{error, retry_after_secs?}` dengan
  status: `400` alamat invalid/checksum/captcha/saldo penerima terlalu besar,
  `429` cooldown/budget habis/rate limit, `503` faucet kosong/RPC mati/SDK
  belum siap.

Halaman klaim di `GET /` (link explorer bisa diatur dengan `?explorer=URL`,
default `../explorer/`).

## Perlindungan

- Antrean klaim serial (nonce tidak tabrakan).
- Cooldown per alamat dan per IP, dicatat hanya setelah klaim sukses,
  persisten di `FAUCET_STATE_FILE` (tulis atomik, mode 0600).
- Cek saldo penerima dan saldo faucet sebelum kirim; budget harian UTC.
- Rate limit IP sederhana in-memory (klaim 30/menit, status 120/menit).
- CORS terbuka untuk wallet lokal; body dibatasi 16 KB.
- Kunci faucet tidak pernah diekspos API/log. Akun faucet sebaiknya akun
  panas bersaldo terbatas yang diisi ulang dari alokasi genesis testnet.
- IP diambil dari socket, **bukan** `X-Forwarded-For`. Di belakang reverse
  proxy semua pengguna terlihat satu IP — tegakkan rate limit/cooldown IP di
  proxy, atau sesuaikan kode dengan sadar risiko spoofing header.

## File

- `server.mjs` — backend Node tanpa dependensi.
- `public/index.html` — halaman klaim mandiri (CSS/JS inline, tema ZELES).

## Batasan jujur

- Mode developer terverifikasi (100 ZEL) belum aktif: belum ada OAuth.
- Captcha Turnstile butuh kunci Cloudflare asli untuk diuji end-to-end;
  tanpa kunci, captcha nonaktif dan dinyatakan apa adanya.
- Belum ada alert saldo menipis atau metrik; pantau `/api/status`.
