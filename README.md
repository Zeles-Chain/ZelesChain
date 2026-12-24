<p align="center">
  <img src="assets/branding/zeles-logo.png" alt="ZELES" width="720">
</p>

<h1 align="center">ZELES CHAIN</h1>

<p align="center"><strong>Post-Quantum. Proof-of-Stake. Built to Last.</strong></p>

ZELES CHAIN adalah Layer 1 post-quantum Proof-of-Stake yang dibangun dari
core sendiri dalam Rust. Akun dan validator menandatangani dengan ML-DSA-44,
smart contract berjalan sebagai WASM dengan Rust sebagai bahasa utama, dan
token native-nya adalah ZELES (ZEL) dengan supply fixed 1.000.000.000 dari
genesis tanpa mint lagi. Alamat ZELES berawalan `zel` diikuti 68 karakter
hex.

> **Status: Fase 3 selesai — smart contract WASM hidup di atas consensus
> PoS BFT 4 validator lokal, menuju public testnet.** Proyek ini belum mainnet, belum diaudit, dan
> belum aman untuk jaringan publik. Token testnet tidak bernilai dan
> jaringan testnet dapat di-reset.

## Ringkasan desain

- Consensus Proof-of-Stake BFT dengan finality minimal 2/3 stake.
- Signature ML-DSA-44 post-quantum sejak block pertama.
- Fee yang dapat diprediksi dan urutan transaksi deterministik di block.
- Smart contract WASM saja, tanpa EVM; standar ZRC-20, ZRC-721, ZRC-1155.
- Validator dikurasi dulu, dibuka bertahap menuju permissionless.
- Web wallet pertama, faucet testnet hybrid, explorer, dan SDK Rust +
  TypeScript.

## Struktur repo

```text
crates/            Core Rust: types, crypto, consensus, state, runtime,
                   network, rpc, sdk, contract, node, dan CLI zeles
packages/sdk-ts/   SDK TypeScript @zeles/sdk
apps/              Web wallet, faucet, dan explorer (rencana)
examples/          Contoh smart contract Rust: counter, token ZRC-20, escrow
docs/              Arsitektur, roadmap, keputusan, dan branding
assets/branding/   Logo dan aset branding
```

## Mulai

Butuh Rust stable dan Node.js 22+ untuk test SDK TypeScript.

```bash
cargo test --workspace
cargo run -p zeles-cli -- --version
cd packages/sdk-ts && npm test
```

Fase 1 hidup sebagai devnet single-node dan Fase 2 menambahkan consensus
PoS BFT 4 validator lokal: proposer bergiliran berbobot stake, prevote dan
precommit ML-DSA-44, finality minimal 2/3 stake, gossip TCP, mempool,
staking/delegasi/reward/undelegate, slashing double-sign, jail downtime,
dan sinkronisasi node baru. Fase 3 menambahkan runtime WASM deterministik
dengan gas metering, host API env v1, pustaka `zeles-contract`, standar
ZRC-20, dan contoh counter/token/escrow Rust asli. Web wallet, faucet,
dan explorer belum dibangun. Lihat `docs/roadmap.md` untuk tahapan dan kriteria selesai
tiap fase, serta `docs/decisions.md` untuk pemisahan keputusan terkunci dan
parameter draft.

## Demo Fase 1

Demo end-to-end yang bisa diulang (kunci dan data hanya di direktori temp):

```bash
./scripts/demo-phase1.sh
```

Manualnya:

```bash
cargo build -p zeles-node -p zeles-cli
./target/debug/zeles key new /tmp/a.sk
./target/debug/zeles key new /tmp/b.sk
./target/debug/zeles-node init --data-dir /tmp/zeles-data \
  --dev-address <alamat-A>
./target/debug/zeles-node run --data-dir /tmp/zeles-data \
  --listen 127.0.0.1:26657
# di terminal lain:
./target/debug/zeles health
./target/debug/zeles balance <alamat-A>
./target/debug/zeles transfer --key /tmp/a.sk --to <alamat-B> \
  --amount 12.5 --fee 0.001
./target/debug/zeles balance <alamat-B>
```

File `.sk` berisi seed rahasia: simpan offline, jangan commit, jangan
bagikan. Genesis dev mendanai satu alamat uji dengan seluruh supply
testnet; itu hanya untuk devnet lokal.

## Demo Fase 2

Demo consensus 4 validator yang bisa diulang (kunci dan data hanya di
direktori temp, proses dibersihkan sendiri):

```bash
./scripts/demo-phase2.sh
```

Demo membuktikan transfer final di semua node, chain tetap final dengan
satu validator mati, restart catch-up, full node baru sync, delegate +
claim reward + undelegate, dan validator double-sign terkena slash + jail
lalu chain tetap berjalan. Perintah staking di CLI: `validators`,
`staking`, `delegate`, `undelegate`, dan `claim-reward`. Mode consensus
node memakai `--p2p-listen`, `--peers`, dan `--validator-key`; tanpa kunci
validator node berjalan sebagai full node.

## Demo Fase 3

Demo smart contract di atas 4 validator (kunci/data hanya di temp;
membutuhkan target `wasm32-unknown-unknown`):

```bash
rustup target add wasm32-unknown-unknown
./scripts/demo-phase3.sh
```

Demo membangun contoh Rust ke WASM, deploy counter dan increment dari
dua akun, deploy token ZRC-20 dan transfer, escrow deposit + release,
view call, call out-of-gas yang gagal rapi tanpa mengubah state, modul
invalid yang ditolak, restart validator, dan sync full node baru dengan
state contract. CLI contract: `deploy`, `call`, `view`, `contract`.
Host API, model gas/fee draft, dan standar ZRC-20 ada di
`docs/contracts.md`.

## Lisensi

ZELES CHAIN dilisensikan di bawah [MIT License](LICENSE).
