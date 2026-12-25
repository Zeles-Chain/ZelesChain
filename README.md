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

> **Status: Fase 5 selesai — jaringan lingkaran kecil siap dites satu
> perintah: 4 validator dengan P2P terautentikasi dan terenkripsi, web
> wallet seed phrase 24 kata dengan tab Swap ZEL/ZUSD, faucet, explorer,
> dan SDK Rust + TypeScript.** Belum mainnet dan belum diaudit; untuk
> saat ini dipakai pemilik bersama beberapa orang, dan arsitekturnya
> disiapkan untuk dikembangkan lebih luas nanti.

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
                   network, rpc, sdk, contract, wasm, node, dan CLI zeles
packages/sdk-ts/   SDK TypeScript @zeles/sdk (kripto Rust via WASM)
apps/              Web wallet, faucet, dan explorer
examples/          Contoh smart contract Rust: counter, token ZRC-20, escrow, AMM swap, WZEL, WBTC, NFT ZRC-721
docs/              Arsitektur, roadmap, keputusan, dan branding
assets/branding/   Logo dan aset branding
```

## Coba ZELES dalam 15 menit

Prasyarat: Rust stable (dengan target `wasm32-unknown-unknown`), Node.js
22+, dan `curl`. Tidak butuh server/VPS; semuanya jalan di komputermu.

```bash
rustup target add wasm32-unknown-unknown
./scripts/devnet.sh
```

Perintah itu membangun node, CLI, core kripto WASM, dan contoh contract,
membuat genesis (4 validator + faucet + akun genesis, supply tepat
1 miliar ZEL), men-seed token ZUSD/WZEL/WBTC dan pool Swap dalam
ZEL/ZUSD, WZEL/ZUSD, WBTC/ZUSD, lalu menjalankan semuanya. Buka:

- Halaman awal: <http://127.0.0.1:18080/>
- Web wallet: <http://127.0.0.1:18080/wallet/>
- Explorer: <http://127.0.0.1:18080/explorer/>
- Faucet: <http://127.0.0.1:18081/>
- RPC: `http://127.0.0.1:26657`

Langkah test manual:

1. Di web wallet, **buat wallet baru**: catat 24 kata, konfirmasi, set
   password. Jangan pakai seed phrase yang sama dengan aset asli.
2. **Klaim faucet** 10 ZEL dari wallet (cooldown lokal 60 detik).
3. **Kirim** sebagian ZEL ke alamat lain, cek layar konfirmasi fee, lalu
   buka link transaksinya di explorer.
   Di tab **Swap**, pilih pasangan ZEL/ZUSD, WZEL/ZUSD, atau
   WBTC/ZUSD, tukar di pool AMM, wrap/unwrap ZEL ⇄ WZEL, atau
   sediakan likuiditas.
4. Di menu **Staking**, delegate sebagian ZEL ke validator, lihat posisi
   dan pending reward, lalu undelegate (unbonding devnet dipercepat 60
   detik; draft testnet 14 hari).
5. Di menu **Contract**, deploy `hello-counter.wasm` (unduh dari
   <http://127.0.0.1:18080/examples/hello-counter.wasm>), call
   `increment`, lalu view `get`.
6. Kunci wallet, unlock lagi dengan password, dan coba impor seed phrase
   yang sama di browser/profil lain: alamatnya harus sama persis.

Berhenti dengan `Ctrl-C`. Data devnet tersimpan di `.devnet/`
(ter-gitignore); `./scripts/devnet.sh --reset` mulai dari genesis baru,
`--no-build` melewati build. Port dapat diubah lewat env
`ZELES_DEVNET_RPC_BASE`, `ZELES_DEVNET_P2P_BASE`, `ZELES_STATIC_PORT`,
dan `FAUCET_PORT`.

Bukti otomatis terhadap devnet yang sedang berjalan (wallet seed phrase,
klaim faucet, transfer SDK TypeScript, deploy/call/view counter,
delegate):

```bash
node scripts/devnet-e2e.mjs
```

Troubleshooting:

- **Port sudah dipakai**: hentikan proses lama atau ubah env port di atas.
- **Wallet bilang artefak WASM belum ada**: jalankan
  `cd packages/sdk-ts && npm run build:wasm` (sekali saja memasang
  `wasm-bindgen-cli` versi terkunci), lalu ulangi `devnet.sh`.
- **Faucet menolak klaim**: cek cooldown, saldo penerima di atas batas
  50 ZEL, atau saldo faucet; pesan errornya menjelaskan alasannya.
- **Saldo tidak berubah**: pastikan RPC wallet menunjuk
  `http://127.0.0.1:26657` dan devnet masih berjalan; refresh dashboard.
- **Lupa password wallet**: password tidak bisa direset; impor ulang dari
  24 kata (plus passphrase bila dipakai).

## Mulai (developer)

```bash
cargo test --workspace
cargo run -p zeles-cli -- --version
cd packages/sdk-ts && npm run build:wasm && npm test
```

Fase 1 hidup sebagai devnet single-node dan Fase 2 menambahkan consensus
PoS BFT 4 validator lokal: proposer bergiliran berbobot stake, prevote dan
precommit ML-DSA-44, finality minimal 2/3 stake, gossip TCP, mempool,
staking/delegasi/reward/undelegate, slashing double-sign, jail downtime,
dan sinkronisasi node baru. Fase 3 menambahkan runtime WASM deterministik
dengan gas metering, host API env v1, pustaka `zeles-contract`, standar
ZRC-20, dan contoh counter/token/escrow Rust asli. Fase 4 menambahkan
seed phrase BIP39 24 kata yang identik di CLI, SDK TypeScript, dan web
wallet; SDK TypeScript penuh dengan ML-DSA-44 dari core Rust yang
dikompilasi ke WASM; RPC frontend (`/network`, `/blocks`,
`/address/{alamat}`, riwayat transaksi, CORS, rate limit dasar); web
wallet statis terenkripsi lokal; faucet backend kecil; explorer statis;
dan paket test lokal `scripts/devnet.sh`. Fase 5 menambahkan
cross-contract call terbatas anti-reentrancy, AMM swap ZEL/ZUSD dengan
tab Swap di wallet, P2P terautentikasi ML-DSA dan terenkripsi sesi
dengan allowlist, RPC hardening, faucet mode developer
allowlist/kode undangan, contoh NFT ZRC-721, standar ZRC-1155, dan
panduan validator lingkaran kecil (`docs/validator-guide.md`). Lihat `docs/roadmap.md` untuk tahapan dan kriteria selesai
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

## Fase 4: wallet, faucet, explorer, SDK TypeScript

Seed phrase 24 kata (BIP39 English) menurunkan akun ML-DSA-44 secara
deterministik dan identik di semua permukaan:

```bash
./target/debug/zeles key new /tmp/wallet.sk      # cetak 24 kata + alamat
./target/debug/zeles key restore /tmp/wallet2.sk # baca 24 kata dari stdin
```

Passphrase BIP39 opsional hanya lewat `--passphrase-env NAMA_VAR`.
Web wallet menyimpan seed terenkripsi di browser (AES-GCM-256, kunci
PBKDF2-HMAC-SHA256 210.000 iterasi) dan menandatangani lokal; seed tidak
pernah dikirim ke server. SDK TypeScript di `packages/sdk-ts` memakai
core Rust yang sama lewat WASM (`npm run build:wasm`), bukan implementasi
kripto JavaScript terpisah. Faucet lokal ada di `apps/faucet` (captcha
Turnstile opsional via env, nonaktif secara default; mode developer
allowlist alamat/kode undangan). Detail keamanan dan batasan ada
di README tiap app dan `docs/architecture.md`.

## Fase 5: Swap, P2P aman, dan lingkaran kecil

```bash
./scripts/demo-phase5.sh
```

Demo membuktikan di 4 validator: peer tak dikenal ditolak allowlist,
deploy ZUSD + AMM, likuiditas awal, swap dua arah dengan approve +
`transfer_from` lewat cross-contract call, slippage mustahil ditolak,
tarik likuiditas, mint + transfer NFT ZRC-721, restart validator, dan
full node allowlist sync dengan state pool utuh. Panduan menjalankan
validator bersama lingkaran Anda ada di `docs/validator-guide.md`;
desain cross-contract call, AMM, dan standar token ada di
`docs/contracts.md`.

## Deploy frontend (Vercel)

Frontend ZELES (Home + Docs, Wallet, Explorer, halaman Faucet) adalah
situs statis dan bisa di-deploy ke Vercel. Konfigurasi sudah ada di
`vercel.json`: build command `node scripts/build-vercel.mjs`, output
`dist/`. Langkahnya:

1. Di Vercel, **Add New → Project**, import repo ini. Framework preset:
   **Other**. Build command dan output directory terisi otomatis dari
   `vercel.json` — jangan diubah.
2. Isi **Environment Variables** (Production, dan Preview bila perlu):
   - `ZELES_RPC_URL` — URL publik RPC node, mis. `https://rpc.contoh.xyz`
   - `ZELES_FAUCET_URL` — URL publik faucet backend, mis.
     `https://faucet.contoh.xyz`
   - `ZELES_CHAIN_ID` — opsional, default `zeles-testnet-1`
   - `ZELES_SWAP_CONFIG` — opsional, path `swap-config.json` hasil
     `scripts/seed-swap.mjs` agar tab Swap langsung terkonfigurasi
3. **Deploy.** Build pertama memasang Rust minimal dan membangun core
   kripto WASM dari source (beberapa menit); build berikutnya memakai
   artefak yang sama bila cache tersedia.

Penting: yang naik ke Vercel hanya frontend statis. **RPC node dan
faucet backend tidak ikut** — keduanya harus berjalan di server atau
mesin validator terpisah dan bisa diakses publik lewat HTTPS (reverse
proxy TLS di depan RPC `26657` dan faucet `18081`), lalu URL-nya diisi
ke env di atas. Tanpa itu situs tetap tampil, tetapi data jaringan,
klaim faucet, dan transaksi tidak akan jalan. RPC juga perlu CORS
mengizinkan origin situs (default `*`; batasi lewat
`ZELES_RPC_CORS_ORIGINS`).

Build lokal yang sama persis dengan Vercel:

```bash
ZELES_RPC_URL=https://rpc.contoh.xyz \
ZELES_FAUCET_URL=https://faucet.contoh.xyz \
  node scripts/build-vercel.mjs   # hasil di dist/
```

## Lisensi

ZELES CHAIN dilisensikan di bawah [MIT License](LICENSE).
