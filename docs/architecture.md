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

Single node devnet hidup: genesis tervalidasi tepat 1.000.000.000 ZEL,
transfer ML-DSA-44 terverifikasi penuh (alamat, public key, signature,
nonce, saldo), state persisten di `redb`, dan RPC HTTP JSON dasar. Mode
ini dipertahankan untuk demo dan pengembangan lokal.

## Status implementasi Fase 2

Consensus PoS BFT devnet lokal sudah hidup dengan 4 validator:

- **Proposer** dipilih deterministik berbobot stake dari hash chain ID,
  height, dan round. Semua node menghitung proposer yang sama.
- **Dua tahap vote**: prevote atas proposal valid, precommit setelah
  quorum prevote, dan block final hanya dengan precommit minimal 2/3
  total stake aktif. Vote ditandatangani ML-DSA-44 domain-separated dan
  ditolak bila dari non-validator, signature rusak, atau konteks salah.
- **Timeout round**: proposer mati/diam menaikkan round ke proposer
  berikutnya. Dengan 4 validator setara, 3 validator (75% stake) tetap
  memfinalkan block.
- **Jaringan** memakai TCP JSON-lines untuk gossip transaksi, proposal,
  vote, block final, bukti double-sign, dan sinkronisasi block. Transport
  ini belum terenkripsi dan belum autentikasi peer; libp2p adalah
  pekerjaan public testnet. Jangan paparkan port P2P devnet ke publik.
- **Mempool** menerima transaksi di node mana pun, meng-gossip-nya, dan
  proposer mengurutkan transaksi deterministik menurut tx_id. Block dapat
  berisi banyak transaksi (draft maksimum 250).
- **Staking**: delegate, undelegate dengan unbonding, dan claim reward
  adalah transaksi native bertanda tangan. Delegasi mengubah stake
  validator untuk height berikutnya. Fee block consensus dibagi draft
  80% reward validator/delegator proporsional stake dan 20% burn; reward
  hanya dari fee sehingga supply tidak pernah bertambah.
- **Slashing dan jail**: bukti dua vote bertentangan terverifikasi
  kriptografis memotong draft 5% stake validator (self + delegasi
  proporsional, dibakar) dan men-jail validator dari set aktif. Proposer
  yang melewatkan draft 10 block berturut-turut di-jail karena downtime.
- **Persistensi dan sync**: snapshot state, validator set, delegasi,
  reward, dan block final tersimpan di `redb`; validator restart dapat
  catch-up dan full node baru memverifikasi finality saat sync.

Batasan Fase 2: devnet lokal belum diaudit, belum ada web wallet,
faucet, explorer, rate limit RPC, enkripsi P2P, atau perlindungan DoS
yang layak publik.

## Status implementasi Fase 3

Smart contract WASM hidup di atas consensus Fase 2:

- **Runtime** `zeles-runtime` memakai interpreter `wasmi` 2 dengan fuel
  metering dan kompilasi eager agar gas identik di semua node. Fitur
  nondeterministik (SIMD, multi-memory, memory64, tail-call, dan
  sejenisnya) dinonaktifkan; float hanya dengan kanonisasi NaN profil
  deterministic. Modul terkompilasi di-cache per node agar validator
  tidak mengompilasi ulang pada setiap proposal/preview.
- **Host API env v1** (modul import `zeles`): input/result, caller,
  alamat contract, block height, attached value, saldo contract, storage
  key-value terisolasi, log/event, transfer ZEL keluar, precompile
  SHA3-256 dan verifikasi ML-DSA-44, serta panic. Tidak ada filesystem,
  jaringan, clock acak, atau randomness.
- **Transaksi contract**: deploy (kode + init args + attached) dengan
  alamat deterministik dan call (method + args + attached + gas limit)
  masuk mempool, gossip, dan block consensus yang sama dengan transfer
  dan staking. Fee predictable draft: base fee + gas terpakai, sisa fee
  maksimum dikembalikan. Kegagalan eksekusi tetap final (nonce + fee
  terpotong) dengan rollback state atomik.
- **Storage contract** persisten di snapshot `redb` yang sama, ikut
  state root, selamat restart, dan ikut sync node baru lewat block
  final. Contract immutable; storage deposit draft terkunci dan
  terakuntansi sehingga invariant supply tetap tepat 1 miliar ZEL.
- **Keamanan**: validasi modul/import/ukuran saat deploy, batas memori
  dan storage, dan cross-contract call yang sengaja ditunda sehingga
  reentrancy tidak mungkin di env v1.
- **Developer**: pustaka `zeles-contract`, contoh Rust counter, token
  ZRC-20, dan escrow di `examples/`, CLI `deploy`/`call`/`view`/
  `contract`, SDK Rust deploy/call/view, RPC `GET /contract/{address}`
  dan `POST /contract/{address}/view`. Detail di `docs/contracts.md`.

Batasan Fase 3: devnet lokal belum diaudit, belum ada cross-contract
call, ZRC-721/ZRC-1155, verifikasi source explorer, web wallet, faucet,
explorer, rate limit RPC, enkripsi P2P, atau storage trie/pruning.
