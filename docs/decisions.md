# Keputusan ZELES CHAIN

Dokumen ini memisahkan keputusan yang sudah terkunci oleh pemilik proyek
dari usulan draft yang masih dapat berubah.

## Terkunci

- Nama chain: ZELES CHAIN. Token: ZELES, ticker ZEL.
- Tagline: “Post-Quantum. Proof-of-Stake. Built to Last.”
- L1 post-quantum Proof-of-Stake, target serius public testnet.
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
- Batas saldo untuk klaim faucet umum 50 testnet ZEL.
- Jumlah validator per fase pada roadmap.

## Keputusan terbuka

- Alokasi genesis final dan jadwal rilisnya.
- Parameter fee, gas, dan reward final.
- Domain, username media sosial, dan pemeriksaan merek dagang.
- Entitas dan aspek legal sebelum mainnet atau distribusi token apa pun.
