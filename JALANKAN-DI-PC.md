# ZELES di PC Sendiri — RPC Node Lokal

Jalankan node + RPC + wallet + faucet + explorer ZELES di PC sendiri.
Semua lokal di `127.0.0.1`: tanpa tunnel, tanpa discovery, tanpa server,
tanpa VPS. Chain hanya hidup selama PC dan terminalnya menyala; orang lain
tidak bisa ikut tes dari luar.

Yang jalan: 4 validator PoS BFT, RPC, faucet kontrak on-chain
(claim 10 ZEL dari wallet), pool Swap WZEL/WBTC/ZUSD, web wallet,
explorer. Data persisten di folder `.devnet/` — berhenti lalu jalan lagi,
saldo dan riwayat tetap ada.

## Windows native (tanpa Ubuntu/WSL)

1. Install prasyarat (sekali saja):

   - **Rust**: unduh dan jalankan installer dari <https://rustup.rs>
     (pilih default). Bila diminta, install juga **Visual Studio Build
     Tools** dengan workload "Desktop development with C++" — rustup akan
     menawarkannya bila belum ada.
   - **Node.js 22+**: install dari <https://nodejs.org> (pilih LTS).
   - **Git**: install dari <https://git-scm.com> (untuk clone repo).

2. Buka **PowerShell** baru, lalu sekali saja tambahkan target WASM:

   ```powershell
   rustup target add wasm32-unknown-unknown
   ```

3. Ambil kode ZELES (sekali saja), lalu jalankan:

   ```powershell
   git clone https://github.com/Zeles-Chain/ZelesChain.git
   cd ZelesChain
   .\scripts\run-testnet.ps1
   ```

   Jalan pertama membangun node dari source, bisa 5–15 menit tergantung PC.
   Jalan berikutnya jauh lebih cepat.

   Alternatif: klik dua kali **`run-testnet.bat`** di folder repo —
   file itu menjalankan perintah yang sama.

   Bila PowerShell menolak script ("running scripts is disabled"),
   jalankan lewat file `.bat` di atas, atau sekali saja:

   ```powershell
   Set-ExecutionPolicy -Scope CurrentUser RemoteSigned
   ```

4. Setelah tulisan `ZELES TESTNET` muncul, buka di browser:

   - Wallet: <http://127.0.0.1:18080/wallet/>
   - Halaman awal: <http://127.0.0.1:18080/>
   - Explorer: <http://127.0.0.1:18080/explorer/>
   - Faucet: <http://127.0.0.1:18081/>
   - RPC: `http://127.0.0.1:26657`

5. Di wallet: buat wallet baru (catat 24 kata), lalu claim faucet 10 ZEL
   dari dalam wallet. Swap, staking, dan explorer langsung bisa dites.

## Linux / macOS

Prasyarat: Rust stable + target `wasm32-unknown-unknown`, Node.js 22+,
`curl`, git. Lalu:

```bash
git clone https://github.com/Zeles-Chain/ZelesChain.git
cd ZelesChain
./scripts/run-testnet.sh
```

Alamat browser sama seperti di atas.

## Berhenti dan reset

- **Berhenti:** tekan `Ctrl-C` di terminal. Data tetap tersimpan di
  `.devnet/`; jalankan lagi untuk lanjut dari height dan saldo terakhir.
- **Reset total** (genesis baru, saldo/riwayat lama hilang):

  ```powershell
  .\scripts\run-testnet.ps1 -Reset     # Windows
  ```
  ```bash
  ./scripts/run-testnet.sh --reset     # Linux/macOS
  ```

- **Lewati build** bila binary sudah ada:

  ```powershell
  .\scripts\run-testnet.ps1 -NoBuild   # Windows
  ```
  ```bash
  ./scripts/run-testnet.sh --no-build  # Linux/macOS
  ```

## Catatan jujur

- Ini chain lokal PC sendiri: genesis-nya sendiri, terpisah dari testnet
  publik. Wallet yang sama bisa dipakai, tapi saldonya beda jaringan.
- Seed phrase jangan dipakai untuk aset asli. Ini testnet lokal.
- Port bentrok? Ubah lewat env, contoh di PowerShell:
  `$env:ZELES_STATIC_PORT=28080; $env:FAUCET_PORT=28081; .\scripts\run-testnet.ps1`
