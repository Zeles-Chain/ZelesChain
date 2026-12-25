# Panduan Validator ZELES (Lingkaran Kecil)

Panduan ini untuk menjalankan node ZELES bersama lingkaran kecil Anda:
beberapa validator yang saling mengenal, tanpa server khusus. Satu
komputer biasa cukup. Jaringan dapat dikembangkan lebih besar nanti;
panduan ini adalah fondasinya.

## Yang dibutuhkan

- Komputer yang menyala selama jaringan dipakai (laptop/PC/mini-PC).
  Spesifikasi ringan: 2 core, 2 GB RAM, ruang disk beberapa GB.
- Rust stable dan Node.js 22+ untuk membangun dari source, atau binary
  `zeles-node` dan `zeles` yang dibagikan pengelola jaringan.
- Koneksi antar validator: mereka harus dapat saling menjangkau port
  P2P. Di jaringan rumah yang sama cukup alamat IP lokal. Antar rumah,
  gunakan VPN mesh pribadi (mis. WireGuard/Tailscale) agar port P2P
  tidak terbuka ke internet umum.

## Konsep penting

- **Kunci validator** (`validator.sk`) adalah identitas dan hak suara
  validator. Siapa pun yang memilikinya dapat menandatangani vote atas
  nama validator. Simpan offline, buat cadangan terenkripsi, jangan
  pernah membagikannya lewat chat.
- **Allowlist P2P**: node hanya menerima koneksi dari alamat `zel...`
  validator genesis dan alamat tambahan `--allowed-peers`. Koneksi
  diautentikasi tanda tangan ML-DSA-44 dan dienkripsi sesi; peer yang
  tidak dikenal ditolak sebelum pesan apa pun diterima.
- **Genesis bersama**: semua validator harus mulai dari file
  `genesis.json` yang sama persis (chain ID, alokasi, validator, stake).
  Supply total tepat 1.000.000.000 ZEL.
- **Finality** butuh minimal 2/3 stake aktif. Dengan 4 validator
  setara, jaringan tetap jalan bila 1 validator mati; bila 2 mati,
  block berhenti final sampai salah satunya kembali.

## Langkah menjalankan validator

1. Buat kunci validator dan catat alamatnya:

   ```bash
   ./target/debug/zeles key new validator.sk
   ./target/debug/zeles key address validator.sk
   ```

   Kirim **alamat** (bukan file kunci) ke pengelola jaringan untuk
   dimasukkan ke genesis.

2. Terima `genesis.json` dari pengelola, lalu inisialisasi data:

   ```bash
   ./target/debug/zeles-node init --data-dir ./data --genesis genesis.json
   ```

3. Jalankan node. `--peers` berisi alamat P2P validator lain;
   `--allowed-peers` berisi alamat full node tambahan yang diizinkan
   (validator genesis otomatis diizinkan):

   ```bash
   ./target/debug/zeles-node run --data-dir ./data \
     --listen 127.0.0.1:26657 \
     --p2p-listen 0.0.0.0:26656 \
     --peers 192.168.1.11:26656,192.168.1.12:26656 \
     --validator-key validator.sk \
     --allowed-peers zel...alamat-full-node...
   ```

   RPC (`--listen`) sebaiknya tetap di `127.0.0.1` kecuali memang
   dibagikan ke lingkaran Anda di belakang VPN/reverse proxy.

4. Periksa kesehatan:

   ```bash
   curl http://127.0.0.1:26657/health
   curl http://127.0.0.1:26657/network
   ./target/debug/zeles validators --rpc http://127.0.0.1:26657
   ```

   Height harus bertambah dan sama dengan validator lain.

## Menjalankan full node (bukan validator)

Full node mengikuti dan memverifikasi chain tanpa hak suara, berguna
untuk RPC pribadi/explorer. Beri identitas stabil dengan `--node-key`,
dan minta pengelola menambahkan alamatnya ke `--allowed-peers`
validator:

```bash
./target/debug/zeles key new node.sk
./target/debug/zeles key address node.sk   # kirim alamat ini ke pengelola
./target/debug/zeles-node init --data-dir ./data-full --genesis genesis.json
./target/debug/zeles-node run --data-dir ./data-full \
  --listen 127.0.0.1:26657 \
  --p2p-listen 0.0.0.0:26656 \
  --peers 192.168.1.11:26656 \
  --node-key node.sk
```

Node juga belajar peer lain dari peer exchange terbatas, jadi cukup
tahu satu validator untuk mulai sinkron.

## Operasional

- **Node tertinggal/mati**: nyalakan lagi dengan perintah yang sama;
  node meminta block yang terlewat dari peer dan catch-up otomatis.
  Data di `--data-dir` jangan dihapus kecuali memang mulai ulang dari
  genesis (itu menghapus riwayat lokal node tersebut).
- **Cadangan**: cadangkan file kunci dan folder data secara berkala.
  Kunci yang hilang berarti validator tidak dapat vote lagi; stake
  hanya dapat dipindahkan lewat transaksi dari akun tersebut.
- **Jangan menjalankan dua node dengan kunci validator yang sama**
  bersamaan. Vote ganda pada height yang sama adalah double-sign dan
  terkena slashing + jail oleh protokol.
- **Jail downtime & unjail**: validator yang melewatkan proposer
  berturut-turut melewati ambang draft (10 block) di-jail keluar dari
  active set. Setelah masa jail minimum draft (300 block, ±10 menit)
  dan node kembali online/sinkron, validator itu sendiri mengirim
  transaksi unjail untuk masuk kembali:
  `zeles unjail --key node.sk --rpc http://127.0.0.1:26657`
  (atau tombol Unjail di tab Staking web wallet). Syarat: self-stake
  minimal draft 1.000 ZEL; hitungan missed direset. Status jail, alasan,
  dan height unjail paling awal terlihat di `GET /validators` dan
  `GET /staking/{address}` (`jail_reason`, `jailed_until_height`,
  `unjail_eligible`). Validator yang sudah jailed sebelum mekanisme ini
  ada (tanpa catatan alasan) dapat langsung unjail setelah upgrade.
- **Jail double-sign permanen**: bukti double-sign memotong stake
  (draft 5%, dibakar) dan menjail validator selamanya; transaksi unjail
  selalu ditolak. Jangan pernah menjalankan dua node dengan kunci yang
  sama.
- **Monitoring sederhana**: pantau `/health` (height bertambah),
  log node (proposal/vote), dan ruang disk folder data.
- **Upgrade**: sepakati versi bersama lingkaran Anda, hentikan node,
  ganti binary, jalankan lagi dengan data yang sama. Jangan upgrade
  sepihak di tengah jaringan yang sedang final.

## Keamanan

- Port P2P hanya untuk lingkaran Anda: VPN mesh atau firewall
  allowlist IP, walaupun transport sudah terautentikasi dan
  terenkripsi. Perlindungan DoS saat ini sebatas allowlist, timeout
  handshake, dan batas ukuran frame.
- RPC publik butuh reverse proxy TLS + timeout di depan; RPC bawaan
  sudah punya rate limit token bucket per IP, batas body, dan batas
  request bersamaan yang dapat diatur lewat env `ZELES_RPC_*`.
- Faucet: aktifkan captcha Turnstile (`TURNSTILE_SITE_KEY` +
  `TURNSTILE_SECRET_KEY`) sebelum dibuka ke siapa pun di luar
  lingkaran, dan jaga saldo akun faucet tetap terbatas.
