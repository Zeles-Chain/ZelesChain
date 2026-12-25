# Keputusan ZELES CHAIN

Dokumen ini memisahkan keputusan yang sudah terkunci oleh pemilik proyek
dari usulan draft yang masih dapat berubah.

## Terkunci

- Nama chain: ZELES CHAIN. Token: ZELES, ticker ZEL.
- Tagline: “Post-Quantum. Proof-of-Stake. Built to Last.”
- L1 post-quantum Proof-of-Stake. Untuk saat ini jaringan lingkaran
  kecil pemilik dan beberapa orang; arsitektur disiapkan agar dapat
  dikembangkan lebih luas nanti.
- Core dibangun sendiri dalam Rust.
- Consensus Proof-of-Stake BFT.
- Signature ML-DSA-44 untuk akun dan validator.
- Alamat `zel` diikuti 68 karakter hex.
- Supply fixed 1.000.000.000 ZEL dibuat sekali di genesis, tanpa mint lagi.
- Smart contract WASM saja, Rust bahasa utama, tanpa EVM.
- Validator dikurasi dulu, dibuka bertahap menuju permissionless.
- Web wallet adalah platform wallet pertama.
- Faucet testnet hybrid: umum 10 testnet ZEL/24 jam dengan captcha,
  developer terverifikasi 100 testnet ZEL/24 jam.
- SDK Rust dan TypeScript dari awal.
- Branding logo oranye di atas hitam, warna utama sekitar `#FF6B00`.
- Lisensi kode: MIT.

## Pilihan implementasi Fase 1

- **Library ML-DSA-44: crate `ml-dsa` 0.1.3 dari RustCrypto.** Alasan: pure
  Rust (tanpa binding C), mengikuti FIPS 204 final, API seed deterministik
  32 byte (`SigningKey::from_seed`), dan signing deterministik dengan context
  string. Peringatan: crate ini menyatakan implementasinya belum diaudit
  independen, jadi pilihan ini wajib ditinjau ulang dan diaudit sebelum
  public testnet bernilai apa pun, apalagi mainnet.
- **Embedded database: `redb` 5.** Alasan: pure Rust, ACID, crash-safe,
  format file stabil, dan API key-value sederhana yang cukup untuk akun,
  block, dan transaksi Fase 1 tanpa dependensi C seperti RocksDB.
- **Derivasi alamat:** `digest = SHA3-256("ZELES-ADDRESS-v1" || public_key)`,
  alamat = `zel` + hex(digest || 2 byte pertama
  SHA3-256("ZELES-ADDRESS-CHECKSUM-v1" || digest)). Validasi alamat memeriksa
  prefix, hex kecil, dan checksum di Rust maupun TypeScript.
- **Payload transaksi** domain-separated `ZELES-TX-v1` dan menyertakan
  chain ID untuk anti-replay; tanda tangan memakai context FIPS 204
  `ZELES-CHAIN-v1`.
- **Block Fase 1:** satu block per transaksi valid, fee dibakar karena belum
  ada validator. Ini perilaku devnet single-node, bukan desain final
  consensus.

## Pilihan implementasi Fase 2

- **BFT dua tahap vote** (prevote lalu precommit) dengan finality minimal
  2/3 total stake aktif. Alasan: model finality yang terbukti dan mudah
  diaudit dibanding consensus eksperimental.
- **Proposer deterministik berbobot stake** dari hash chain ID, height,
  dan round; timeout menaikkan round bila proposer mati.
- **Transport devnet TCP JSON-lines**, bukan libp2p dulu. Alasan: cukup
  untuk 4 validator lokal dan mudah diaudit. Konsekuensi: belum ada
  enkripsi/autentikasi peer, jadi port P2P tidak boleh dipaparkan ke
  publik. libp2p direncanakan untuk public testnet.
- **Reward hanya dari fee** dengan pembagian draft 80% validator/delegator
  dan 20% burn. Tidak ada mint baru; slashing juga dibakar. Akuntansi
  supply dapat diaudit: dana terakuntansi + burned = supply genesis.
- **Snapshot state JSON di redb** untuk penerapan block atomik di devnet.
  Public testnet membutuhkan storage trie dan pruning yang sebenarnya.

## Pilihan implementasi Fase 3

- **Engine WASM: `wasmi` 2 (interpreter pure Rust), bukan Wasmtime JIT.**
  Alasan: eksekusi deterministik antar-node tanpa JIT, fuel metering per
  instruksi, permukaan audit lebih kecil untuk devnet, dan profil
  `deterministic` mengkanonikkan NaN. Kompilasi eager dipakai agar fuel
  tidak bergantung riwayat eksekusi node; modul terkompilasi di-cache
  berdasarkan hash kode. Feature `auto-dispatch` wajib aktif: tanpa itu
  dispatch portabel dapat overflow stack pada loop panjang sebelum fuel
  habis (ditemukan saat test). Konsekuensi: performa interpreter lebih
  rendah daripada JIT; pilihan engine ditinjau lagi sebelum public
  testnet berdasarkan benchmark.
- **Float diizinkan dengan kanonisasi NaN**, karena std Rust untuk
  `wasm32-unknown-unknown` memancarkan instruksi float. SIMD,
  relaxed-SIMD, multi-memory, memory64, tail-call, extended-const,
  custom page sizes, dan wide-arithmetic dinonaktifkan; start function
  dilarang.
- **Host API env v1 berversioning** lewat modul import `zeles` dan
  `env_version`. Input call adalah `method + 0x00 + args` (args contoh
  resmi JSON) agar dispatch murah dan tidak ambigu.
- **Cross-contract call ditunda secara eksplisit.** Tidak ada host
  function pemanggil contract lain di env v1, jadi reentrancy tidak
  mungkin. Transfer ZEL keluar tidak menjalankan kode penerima.
- **Contract immutable** dan alamat deterministik dari chain ID,
  deployer, nonce, dan hash kode. Tidak ada upgrade diam-diam.
- **Kegagalan eksekusi tetap final di block** (nonce + base fee + gas
  terpakai terpotong, rollback atomik), mengikuti model chain smart
  contract umumnya dan mencegah proposer menyensor transaksi gagal.
- **Contoh contract di luar Cargo workspace utama** agar CI tidak
  membutuhkan target wasm32; demo Fase 3 membangunnya dari source.


## Pilihan implementasi Fase 4

- **Seed phrase BIP39 English 24 kata** dengan derivasi akun
  domain-separated ZELES (`ZELES-SEED-PHRASE-v1` + indeks akun), bukan
  jalur BIP32/BIP44: ML-DSA tidak punya standar derivasi HD, jadi skema
  sederhana yang terdokumentasi dan identik di Rust/TypeScript dipilih.
  Passphrase BIP39 opsional didukung; lupa passphrase berarti akun lain.
- **Kripto browser dari core Rust WASM** (`crates/zeles-wasm` +
  wasm-bindgen), bukan implementasi JavaScript: satu implementasi
  ML-DSA/mnemonic/payload untuk node, CLI, SDK, dan wallet. Artefak
  `.wasm` dibangun dari source (`npm run build:wasm`) dan tidak
  di-commit; CI tetap hijau tanpa artefak (test WASM skip rapi).
- **SDK TypeScript sebagai ESM JavaScript + `.d.ts`**, agar frontend
  statis berjalan tanpa build step dan siap di-host gratis. Pengguna
  tidak punya server/VPS: frontend statis, validator komunitas, dan
  faucet kecil yang kelak bisa dititipkan adalah arah infrastrukturnya.
- **Wallet menyimpan seed terenkripsi di browser** (AES-GCM-256,
  PBKDF2-HMAC-SHA256 210.000 iterasi, auto-lock 5 menit). Tidak ada
  akun server dan tidak ada pemulihan password; 24 kata adalah
  satu-satunya cadangan.
- **Faucet backend Node tanpa dependensi** dengan cooldown/budget/antrean
  serial; captcha Turnstile hanya aktif bila kunci env dipasang, dan
  mode developer terverifikasi ditunda sampai OAuth dibangun. Status
  itu dinyatakan jujur di API dan UI, tidak pura-pura aktif.
- **RPC devnet membuka CORS `*` dan rate limit longgar per IP** agar
  frontend lokal mudah dites; keduanya bukan konfigurasi public
  testnet final.

## Pilihan implementasi Fase 5

- **Cross-contract call terbatas, bukan ledger token internal AMM.**
  Alasan: AMM harus memindahkan token ZRC-20 sungguhan milik pengguna
  (approve + `transfer_from`), dan ledger internal akan memecah saldo
  token dari standar. Runtime menegakkan: reentrancy ke contract di
  call stack dilarang (termasuk diri sendiri), kedalaman maksimum 4,
  gas diteruskan 63/64 sisa fuel, kegagalan subcall rollback atomik
  dan dikembalikan sebagai error, view read-only menular ke subcall.
  Trade-off: permukaan runtime lebih besar daripada tanpa cross-call;
  dimitigasi batas di atas, pola checks-effects-interactions + kunci
  reentrancy di AMM, dan test reentrancy/rollback.
- **AMM constant-product ZEL ⇄ ZRC-20** (`examples/amm-swap`), fee
  0,3% tinggal di pool, LP internal, slippage `min_out`, deadline
  block height, matematika 256-bit agar amount besar tidak overflow,
  pembulatan menguntungkan pool. Token fee-on-transfer tidak didukung.
- **AMM diperluas generik dua aset + WZEL/WBTC.** Satu contract AMM
  mendukung mode native (ZEL ⇄ token) dan token-token
  (`token_a`/`token_b`, kedua sisi approve + transfer_from, aturan
  reentrancy/depth yang sama), method lama tetap kompatibel. WZEL
  adalah contract wrapped terpisah dengan invariant cadangan ZEL ==
  supply WZEL (mint hanya dari deposit 1:1), sehingga pool WZEL/ZUSD
  tidak butuh jalur native khusus. WBTC adalah ZRC-20 8 desimal
  berparameter dari contoh token. Pool devnet di-seed dalam
  (ZEL/ZUSD 1 jt/1 jt, WZEL/ZUSD 500 rb/500 rb, WBTC/ZUSD
  10/1 jt) agar price impact swap ukuran wajar kecil. Logo token
  adalah SVG lokal di frontend (tanpa hotlink), field `logo` ada di
  config seed.
- **P2P terautentikasi + terenkripsi tanpa libp2p dulu.** Handshake
  tanda tangan ML-DSA-44 atas transkrip (alamat harus cocok derivasi
  public key dan ada di allowlist operator), kunci sesi X25519
  ephemeral + HKDF-SHA256, frame ChaCha20-Poly1305 nonce counter
  monoton per arah (replay/ubahan ditolak). Discovery: peer statis +
  peer exchange terbatas hanya ke identitas allowlist. Crate:
  `x25519-dalek`, `chacha20poly1305`, `hkdf` (RustCrypto/dalek).
  Batasan: belum NAT traversal, belum diaudit, DoS hanya allowlist +
  timeout + batas frame; libp2p tetap opsi saat jaringan membesar.
- **RPC hardening lingkaran kecil:** rate limit token bucket per IP,
  batas body 4 MB (413), batas 32 request bersamaan (503), header
  keamanan, CORS dapat dibatasi env, error internal tidak bocor.
  tiny_http tanpa timeout baca socket: paparan publik butuh reverse
  proxy TLS + timeout.
- **Faucet developer tanpa OAuth:** allowlist alamat dan/atau kode
  undangan operator (perbandingan hash tahan timing), klaim 100 ZEL,
  batas saldo developer lebih tinggi. Turnstile siap pakai lewat env
  dan nonaktif secara default. OAuth dapat menggantikan kode undangan
  nanti tanpa mengubah API klaim.
- **ZRC-721 diimplementasikan** (`examples/zrc721-nft`); **ZRC-1155
  distandarkan** di `docs/contracts.md`, contohnya menyusul.
- **Scope saat ini lingkaran kecil** (pemilik + beberapa orang, tanpa
  VPS): validator dijalankan sendiri-sendiri, frontend statis, pool
  Swap di-seed akun genesis di devnet lokal. Jalur pengembangan ke
  jaringan lebih luas tetap terbuka (validator komunitas, audit,
  hardening publik) tanpa bongkar arsitektur.

## Draft (belum final)

- Chain ID testnet `zeles-testnet-1`.
- Desimal token 9.
- Block time 2 detik dan batas sekitar 250 transaksi per block.
- Unbonding 14 hari.
- Alokasi genesis: komunitas/airdrop/insentif testnet 35%, pool reward
  staking 25%, ekosistem/grants 15%, tim 10% dengan vesting, treasury 10%,
  likuiditas 5%.
- Pembagian fee: 80% validator dan delegator, 20% dibakar.
- Slashing double-sign: 5% total stake validator, lalu jail.
- Jail downtime: melewatkan 10 block berturut-turut sebagai proposer.
- Self-bond validator mainnet awal 100.000 ZEL.
- Batas ukuran code contract 512 KB.
- Gas contract: maksimum 10.000.000 per transaksi dan 50.000.000 per
  block; harga gas 1 base unit; base fee contract 1.000 base unit;
  biaya host function dasar 100 + 1/byte, SHA3-256 500, verifikasi
  ML-DSA 50.000.
- Storage deposit contract 100 base unit per byte kode; batas memori
  contract 16 MiB, total storage 1 MiB, key 256 byte, value 16 KiB,
  input/return 64 KiB.
- Kedalaman cross-contract call maksimum 4; biaya dasar subcall
  5.000 gas. Fee swap AMM 0,3%.
- Batas saldo untuk klaim faucet umum 50 testnet ZEL.
- Fee default transfer/staking SDK/wallet 0,001 ZEL; gas limit default contract 2.000.000.
- Faucet: budget harian 10.000 ZEL; cooldown devnet lokal 60 detik (testnet draft 24 jam).
- Rate limit RPC 600 request/menit/IP, burst 120, body maks 4 MB,
  32 request bersamaan.
- Downtime dihitung maksimum satu missed per validator per height,
  agar satu height lambat tidak menjail semua validator sekaligus.
  Satu koneksi P2P per peer (tie-break alamat lebih kecil).
- Jumlah validator per fase pada roadmap.

## Keputusan terbuka

- Alokasi genesis final dan jadwal rilisnya.
- Parameter fee, gas, dan reward final.
- Domain, username media sosial, dan pemeriksaan merek dagang.
- Entitas dan aspek legal sebelum mainnet atau distribusi token apa pun.
