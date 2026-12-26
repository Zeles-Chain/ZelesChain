# ZELES Faucet

Faucet ZELES CHAIN untuk **ZELES Testnet** (`zeles-testnet-1`):
membagikan ZEL Testnet untuk pengembangan.

Status: **Fase 5 — dibangun** (backend Node tanpa dependensi + halaman klaim
statis mandiri, mode developer allowlist/kode undangan).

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
| `ZELES_RPC` | `http://127.0.0.1:26657` | RPC node Testnet |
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
| `FAUCET_DEV_AMOUNT_ZEL` | `100` | ZEL per klaim developer |
| `FAUCET_DEV_ADDRESSES` | *(kosong)* | Daftar alamat `zel...` dipisah koma yang berhak klaim developer |
| `FAUCET_INVITE_CODES` | *(kosong)* | Daftar kode undangan dipisah koma untuk klaim developer |
| `FAUCET_DEV_MAX_BALANCE_ZEL` | `500` | Batas saldo penerima untuk klaim developer |
| `ZELES_SDK_WASM` | *(cari otomatis)* | Path file `.wasm` SDK bila pencarian otomatis gagal |
| `FAUCET_CONTRACT_ADDRESS` | *(dari config)* | Alamat kontrak faucet on-chain (`examples/faucet`) |
| `FAUCET_CONFIG_FILE` | `swap-config.json` repo | JSON berisi field `faucet` (alamat kontrak); dibaca per request |
| `FAUCET_FEE_DUST_ZEL` | `0.01` | Fee dust untuk wallet saldo 0 sebelum klaim kontrak |

Tanpa `TURNSTILE_SECRET_KEY`, captcha berstatus **Nonaktif**
(`captcha_enabled: false` pada `/api/status`). Untuk mengaktifkan:
buat widget Turnstile di Cloudflare, lalu pasang kedua env
`TURNSTILE_SITE_KEY` (tampil di halaman) dan `TURNSTILE_SECRET_KEY`
(verifikasi server-side, timeout 5 detik). Halaman klaim hanya memuat
script eksternal Turnstile bila site key dikonfigurasi.

Mode developer aktif bila `FAUCET_DEV_ADDRESSES` dan/atau
`FAUCET_INVITE_CODES` diisi (`dev_mode_enabled: true` pada status).
Alamat allowlist atau pemegang kode undangan menerima
`FAUCET_DEV_AMOUNT_ZEL`; cooldown dan budget harian tetap berlaku.
Kode undangan dibandingkan lewat hash SHA-256 tahan timing.

## API

- `GET /api/status` →
  `{chain_id, faucet_address, balance_zel, amount_zel, cooldown_secs,
  max_balance_zel, captcha_enabled, turnstile_site_key, daily_remaining_zel,
  dev_amount_zel, dev_mode_enabled, contract_address?, contract_balance_zel?,
  contract_claim_amount_zel?, contract_cooldown_blocks?, fee_dust_zel?}`
  atau `503 {error, ...}` bila RPC/SDK mati.
- `POST /api/claim-fee` body `{address, captcha_token?}` → fee dust relayer
  untuk klaim kontrak on-chain: `{needed, amount_zel, tx_id?, height?,
  contract_address}`. Dust hanya dikirim bila view kontrak menyatakan alamat
  boleh klaim sekarang dan saldonya di bawah fee maksimum klaim; cooldown
  kontrak menjawab `429 {remaining_blocks, retry_after_secs}`. Wallet lalu
  menandatangani `claim` kontrak sendiri — server tidak menentukan kelayakan
  klaim, kontrak yang menentukan.
- `POST /api/claim` body `{address, captcha_token?, invite_code?}` → klaim
  lama yang dibayar server (cadangan bila jalur kontrak/relayer tidak tersedia) →
  `{tx_id, amount_zel, tier, height}` atau `{error, retry_after_secs?}` dengan
  status: `400` alamat invalid/checksum/captcha/saldo penerima terlalu besar,
  `429` cooldown/budget habis/rate limit, `503` layanan faucet tidak tersedia.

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
- `claim-policy.mjs` — kebijakan tingkat klaim murni + test (`node --test apps/faucet/claim-policy.test.mjs`).
- `public/index.html` — halaman klaim mandiri (CSS/JS inline, tema ZELES).

## Batasan jujur

- Mode developer memakai allowlist/kode undangan operator, bukan OAuth;
  jaga kode undangan seperti kata sandi bersama lingkaran Anda.
- Captcha Turnstile butuh kunci Cloudflare asli untuk diuji end-to-end;
  tanpa kunci, captcha nonaktif dan dinyatakan apa adanya.
- Belum ada alert saldo menipis atau metrik; pantau `/api/status`.
