# Arsitektur ZELES CHAIN

ZELES CHAIN adalah Layer 1 post-quantum Proof-of-Stake yang dibangun dari
core sendiri dalam Rust. Target terdekat adalah public testnet.

## Prinsip desain

- **Post-quantum sejak block pertama.** Akun dan validator menandatangani
  dengan ML-DSA-44 (FIPS 204). Tidak ada mode kriptografi lama yang harus
  dimigrasikan nanti. Konsekuensinya, kunci dan signature jauh lebih besar
  daripada skema kurva eliptik, sehingga ukuran block, TPS, dan storage
  harus dikelola sejak awal.
- **Consensus yang terbukti.** Proof-of-Stake dengan BFT: proposer bergiliran
  sesuai stake, block final pada persetujuan minimal 2/3 stake, slashing
  untuk double-sign, dan jail untuk downtime.
- **Fee yang dapat diprediksi.** Base fee menyesuaikan beban jaringan secara
  perlahan, bukan lelang gas.
- **Urutan transaksi deterministik** di dalam block untuk memotong ruang MEV
  proposer.
- **Smart contract WASM saja**, dengan Rust sebagai bahasa utama. Tidak ada
  EVM.

## Komponen

| Komponen | Tanggung jawab |
| --- | --- |
| `crates/zeles-types` | Tipe dan konstanta protokol bersama |
| `crates/zeles-crypto` | ML-DSA-44, derivasi alamat `zel...`, test vector |
| `crates/zeles-consensus` | PoS BFT, proposer, finality, slashing |
| `crates/zeles-state` | Akun, saldo, nonce, staking, state root |
| `crates/zeles-runtime` | Eksekusi transaksi dan contract WASM, gas metering |
| `crates/zeles-network` | Gossip transaksi/block/vote dan sinkronisasi |
| `crates/zeles-rpc` | HTTP JSON dan WebSocket untuk wallet, explorer, SDK |
| `crates/zeles-node` | Binary validator dan full node |
| `crates/zeles-sdk` | SDK Rust |
| `crates/zeles-contract` | Pustaka menulis contract WASM dalam Rust |
| `crates/zeles-cli` | CLI `zeles` |
| `packages/sdk-ts` | SDK TypeScript `@zeles/sdk` |
| `apps/web-wallet` | Web wallet (platform pertama) |
| `apps/faucet` | Faucet testnet hybrid |
| `apps/explorer` | Explorer block, transaksi, validator, contract |

## Akun dan alamat

Alamat berbentuk `zel` diikuti 68 karakter hex: 32 byte digest
`SHA3-256("ZELES-ADDRESS-v1" || public_key)` ditambah 2 byte checksum
domain-separated. Validasi alamat memeriksa prefix, hex kecil, dan
checksum. Payload transaksi domain-separated dan chain ID ikut
ditandatangani untuk mencegah replay transaksi antar-chain. Wallet yang
direncanakan memakai seed phrase 24 kata; kunci disimpan terenkripsi di
perangkat dan signing berjalan lokal. CLI Fase 1 memakai file seed hex
dengan permission ketat sebagai alat devnet, bukan wallet final.

## Validator

Validator dikurasi pada tahap awal lalu dibuka bertahap menuju
permissionless. Delegasi direncanakan terbuka untuk publik sejak mainnet
awal agar pemegang ZEL kecil tetap dapat staking tanpa menjadi validator.

## RPC

RPC publik direncanakan tanpa API key wajib, dengan rate limit. API key
hanya untuk batas yang lebih tinggi, dan siapa pun dapat menjalankan RPC
sendiri.

Parameter teknis yang masih draft tercatat di `docs/decisions.md`.

## Status implementasi Fase 1

Single node devnet sudah hidup: genesis tervalidasi tepat
1.000.000.000 ZEL, transfer ML-DSA-44 terverifikasi penuh (alamat,
public key, signature, nonce, saldo), state persisten di `redb`, satu
transaksi valid menjadi satu block dengan state root deterministik, dan
RPC HTTP JSON dasar. Consensus multi-validator, staking, gossip, runtime
WASM, web wallet, faucet, dan explorer belum dibangun.
