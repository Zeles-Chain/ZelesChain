# ZELES Wallet (web)

Web wallet ZELES CHAIN untuk **ZELES Testnet** (`zeles-testnet-1`): kelola
ZEL, staking, dan smart contract WASM dengan tanda tangan ML-DSA-44 di
perangkat pengguna.

Status: **Fase 4 — dibangun** (statis, tanpa build step, tanpa framework/CDN).

## Menjalankan

Wallet disajikan di `/wallet/` bersama SDK di `/sdk/` dan logo
di `/assets/zeles-logo.png`, karena `app.js` mengimpor SDK dari
`../sdk/index.js`. Membuka `index.html` langsung dari file tidak akan jalan
(modul ES + WASM butuh HTTP). SDK/WASM perlu dibangun terlebih dahulu agar wallet dapat dimuat.

Konfigurasi runtime (query mengalahkan localStorage mengalahkan default):

| Settings | Query | localStorage | Default |
| --- | --- | --- | --- |
| RPC node | `?rpc=` | `zeles.rpcUrl` | `DRAFT_DEFAULT_RPC` dari SDK |
| Explorer | `?explorer=` | `zeles.explorerUrl` | `../explorer/` |
| Faucet | `?faucet=` | `zeles.faucetUrl` | `http://127.0.0.1:18081` |

## Fitur

- Buat wallet baru: seed phrase 24 kata (grid bernomor), wajib centang
  "sudah saya catat", konfirmasi 3 kata acak, password, passphrase BIP39
  opsional (dengan penjelasan), indeks akun.
- Impor seed phrase 24 kata dengan validasi checksum, passphrase opsional,
  indeks akun.
- Dashboard: status RPC (chain_id, height), alamat + salin + QR code lokal
  (`qr.js`, byte mode EC M, tanpa library), saldo, nonce, auto-refresh 5 detik.
- Send ZEL dengan validasi checksum alamat langsung, fee yang bisa diubah
  (default dari SDK), layar konfirmasi sebelum tanda tangan, link explorer.
- Receive: alamat + QR + klaim faucet (`POST {faucet}/api/claim`).
- Staking: daftar validator, delegate/undelegate/claim reward, posisi saya
  (delegasi, pending reward, unbonding).
- Swap: panel dua sisi (bayar/terima, tombol tukar arah, Max) untuk pair
  ZEL/ZUSD, WZEL/ZUSD, WBTC/ZUSD di pool AMM — quote hidup (rate, bar price
  impact, minimum received), preset slippage, wrap/unwrap ZEL⇄WZEL,
  tambah/tarik likuiditas, saldo semua token + LP. Alamat pool dan token
  dibaca dari `../swap-config.json` (di-seed saat setup jaringan lokal)
  dan dapat ditimpa di Settings. Deep link `#swap` membuka tab Swap.
- Contract: view read-only, call dengan konfirmasi, deploy dari file `.wasm`
  dan menampilkan alamat contract hasil deploy.
- History transaksi dari RPC dengan link explorer.
- Multi-wallet: beberapa wallet tersimpan di satu browser, masing-masing
  terenkripsi dengan password sendiri. Picker di layar unlock dan Settings
  untuk memilih/switch wallet (switch meminta password wallet tujuan),
  rename, tambah wallet (create/import), dan forget per wallet. Header
  menampilkan wallet aktif; lock mengunci semua wallet.
- Settings: URL RPC/explorer/faucet, ganti indeks akun (derive ulang dari
  seed tersimpan), ekspor seed phrase wallet aktif dengan password ulang.

## Keamanan

- Seed phrase **tidak pernah dikirim ke server**. Signing ML-DSA-44 terjadi
  lokal via SDK/WASM; RPC hanya menerima transaksi bertanda tangan.
- Salinan di perangkat: localStorage kunci `zeles.wallets.v2`, berisi daftar
  wallet `{id, label, address, accountIndex, accountLabels, blob}`; blob tiap
  wallet JSON `{v, kdf, iterations, cipher, salt, iv, ciphertext}` (base64).
  Plaintext `{phrase, passphrase, accountIndex}` dienkripsi **AES-GCM-256**
  dengan kunci dari **PBKDF2-HMAC-SHA256, 310.000 iterasi** (blob lama
  210.000 tetap bisa dibuka dan di-upgrade saat unlock), salt acak 16 byte,
  IV acak 12 byte (WebCrypto). Wallet tunggal format lama `zeles.wallet.v1`
  dimigrasi otomatis jadi wallet pertama tanpa mengubah ciphertext/password;
  kunci lama hanya dihapus setelah salinan v2 terverifikasi. Password tidak
  disimpan; hanya satu wallet yang terbuka di memori tab pada satu waktu.
- Auto-lock setelah 5 menit tanpa aktivitas + tombol "Kunci sekarang".
  Mengunci membuang seed dari memori tab.
- Forget satu wallet dari perangkat wajib mengetik `DELETE`; wallet lain tidak terpengaruh.
- Password yang lupa tidak bisa dipulihkan; pulihkan dari seed phrase.
- Passphrase BIP39 mengubah seed menjadi wallet berbeda. Wallet tidak
  menampilkan passphrase saat ekspor — pengguna harus mengingatnya sendiri.
- Wallet ini untuk ZELES Testnet.

## File

- `index.html` — struktur layar (buat/impor/unlock/dashboard).
- `app.js` — logika wallet (ES module, impor SDK dari `../sdk/index.js`).
- `wallet-store.js` — storage multi-wallet terenkripsi + migrasi format lama
  (tanpa DOM; diuji `wallet-store.test.mjs` dengan `node --test`).
- `qr.js` — encoder QR lokal (byte mode, EC M, versi 1–6; alamat 71 karakter
  masuk versi 5-M) + gambar ke canvas hitam di atas putih dengan quiet zone.
- `style.css` — design system premium: warm off-white `#F7F3EE`, ink
  `#0B1220`, oranye `#FF6B00`/`#E85D04`, navy `#0A2A5E`, garis `#E5DED4`;
  dark ink dengan toggle tersimpan (`zeles.theme`), radius panel 24–28px,
  motion halus + `prefers-reduced-motion`, responsif, tanpa font eksternal.

## Batasan jujur

- Butuh SDK TypeScript + WASM yang sudah dibangun dan disajikan di `/sdk/`.
- QR diverifikasi dengan decoder roundtrip buatan sendiri (format BCH +
  sindrom Reed-Solomon + parse byte-mode), belum diuji dengan aplikasi
  kamera/decoder eksternal.
- Tab Swap menampilkan saldo ZUSD dan LP; belum ada: manajemen token
  ZRC-20/NFT umum di UI, watch-only, connect dApp, extension.
