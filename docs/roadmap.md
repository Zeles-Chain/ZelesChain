# Roadmap ZELES CHAIN

Target saat ini: **jaringan lingkaran kecil** yang lengkap dan enak
dipakai pemilik bersama beberapa orang, dengan arsitektur yang siap
dikembangkan lebih luas nanti. Mainnet tidak dijanjikan tanggalnya
sebelum audit dan validator nyata siap.

## Fase 0 — Spesifikasi dan fondasi repo

Dokumen desain, threat model, format alamat/transaksi, test vector
kriptografi, dan struktur monorepo.

Selesai bila: keputusan terkunci tertulis, parameter draft terdaftar, dan
repo dapat di-build serta di-test.

## Fase 1 — Single node hidup ✅ selesai (devnet)

Kunci ML-DSA-44, alamat `zel...` ber-checksum, genesis 1.000.000.000 ZEL,
transfer, saldo, nonce, state persisten di `redb`, RPC HTTP JSON dasar
(`/health`, `/balance`, `/tx`, `/block`), SDK Rust, dan CLI dasar
(`key new`, `key address`, `health`, `balance`, `transfer`).

Bukti selesai: `scripts/demo-phase1.sh` membuat dua kunci uji, genesis dev
mendanai kunci pertama, transfer antar alamat berhasil, transaksi dengan
signature rusak / nonce diubah / saldo kurang ditolak, lalu node di-restart
dan saldo tetap ada. Unit test kripto, alamat, transaksi, dan state lulus di
Rust; validasi checksum yang sama lulus di SDK TypeScript.

Batasan Fase 1: ini devnet single-node. Belum ada consensus
multi-validator, staking, gossip, runtime WASM, web wallet, faucet, atau
explorer. Satu transaksi valid menjadi satu block dan fee dibakar.

## Fase 2 — Consensus multi-validator ✅ selesai (devnet lokal)

Empat validator lokal, PoS BFT dua tahap vote, proposer berbobot stake,
finality minimal 2/3 stake, timeout round, gossip TCP, mempool, staking,
delegasi, reward dari fee, undelegate/unbonding, slashing double-sign,
jail downtime, persistensi, dan sinkronisasi node baru.

Bukti selesai: `scripts/demo-phase2.sh` menjalankan 4 validator,
transfer final konsisten di semua node, satu validator dimatikan dan
chain tetap final dengan quorum 75% stake, validator restart catch-up,
full node baru sync, delegate + claim reward + undelegate berjalan, dan
validator double-sign terkena slash draft 5% + jail lalu chain tetap
final dengan 3 validator aktif.

Batasan Fase 2: devnet lokal belum diaudit dan belum aman untuk publik.
Transport P2P belum terenkripsi, belum ada libp2p/discovery, runtime WASM,
web wallet, faucet, atau explorer.

## Fase 3 — Smart contract WASM ✅ selesai (devnet lokal)

Runtime WASM deterministik (`wasmi`, fuel/gas metering), host API env v1,
`zeles-contract`, standar ZRC-20, dan contoh counter, token, serta
escrow dalam Rust asli yang dikompilasi ke `wasm32-unknown-unknown`.
Deploy/call/view dari CLI dan SDK, outcome transaksi tercatat, storage
terisolasi per contract, dan contract immutable.

Bukti selesai: `scripts/demo-phase3.sh` menjalankan 4 validator,
deploy counter (41) lalu increment dari dua akun menjadi 43, deploy
token ZRC-20 supply 1.000.000 dan transfer 250.000, escrow 5 ZEL
di-release ke beneficiary, view call membaca state, call out-of-gas
gagal rapi tanpa mengubah counter, modul invalid ditolak, validator
restart dan full node baru sync dengan state contract utuh.

Batasan Fase 3: devnet lokal belum diaudit. Cross-contract call sengaja
ditunda (anti-reentrancy), ZRC-721/ZRC-1155 baru rencana, parameter
gas/fee/storage deposit masih draft, dan belum ada web wallet, faucet,
atau explorer.

## Fase 4 — Produk untuk pengguna dan developer ✅ selesai (devnet lokal)

SDK Rust dan TypeScript, web wallet, faucet testnet hybrid, explorer, dan
dokumentasi quickstart.

Bukti selesai: `./scripts/devnet.sh` menjalankan 4 validator, RPC,
faucet, dan frontend statis dalam satu perintah tanpa server/VPS;
`node scripts/devnet-e2e.mjs` membuktikan wallet seed phrase 24 kata,
klaim faucet 10 ZEL, transfer SDK TypeScript final, riwayat alamat,
deploy/call/view counter (41 → 42), dan delegate terhadap devnet hidup.
Seed phrase yang sama menghasilkan alamat yang sama di CLI Rust, SDK
TypeScript/WASM, dan web wallet (test vector TEST ONLY terkunci di test).

Batasan Fase 4: devnet lokal belum diaudit dan belum public testnet.
Captcha faucet (Turnstile) hanya hook konfigurasi dan nonaktif di lokal;
mode developer terverifikasi belum aktif tanpa OAuth. RPC rate limit dan
indeks riwayat alamat masih kelas devnet; P2P belum terenkripsi.

## Fase 5 — Lingkaran kecil lengkap ✅ selesai

Swap asli (AMM WASM ZEL ⇄ ZUSD + tab Swap di wallet), cross-contract
call terbatas anti-reentrancy, P2P terautentikasi ML-DSA dan
terenkripsi sesi dengan allowlist + peer exchange terbatas, RPC
hardening (token bucket, batas body/koneksi, header keamanan, CORS
terkendali), faucet Turnstile siap pakai + mode developer
allowlist/kode undangan, standar ZRC-721 (contoh NFT) dan ZRC-1155
(dokumentasi), serta panduan validator lingkaran kecil.

Bukti selesai: `scripts/demo-phase5.sh` menjalankan 4 validator,
menolak peer tak dikenal, deploy ZUSD + AMM, likuiditas awal, swap dua
arah, slippage mustahil ditolak, tarik likuiditas, mint + transfer
NFT, restart validator, dan full node allowlist sync dengan state
pool utuh. `./scripts/devnet.sh` men-seed pool Swap otomatis dan
wallet membuka tab Swap dengan pool tersebut.

Batasan Fase 5: belum diaudit, belum NAT traversal, contoh ZRC-1155
belum ada, parameter gas/fee tetap draft. Cocok untuk lingkaran
kecil yang saling mengenal, bukan paparan publik apa adanya.

## Fase 6 — Pengembangan lebih luas (bila diputuskan)

Validator komunitas lebih banyak, monitoring dan load test, audit
keamanan core dan wallet, governance, contoh ZRC-1155, verifikasi
source contract, storage trie/pruning, serta persiapan genesis
jaringan yang lebih besar dengan alokasi yang terkunci on-chain.

## Fase 7 — Mainnet bertahap

Sekitar 50 validator kurasi pada awal mainnet, delegasi terbuka untuk
publik, lalu whitelist dicabut bertahap menuju permissionless setelah audit
dan kestabilan terbukti. Extension browser, wallet mobile, dan grants
ekosistem menyusul setelah mainnet stabil.
