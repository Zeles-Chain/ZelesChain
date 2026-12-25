# @zeles/sdk

SDK ZELES CHAIN untuk web wallet, faucet, explorer, dan dApp.

SDK ditulis sebagai ESM JavaScript polos (`src/index.js`, deklarasi tipe di
`src/index.d.ts`) agar browser statis dapat mengimpornya tanpa build step.
Kriptografi — kunci dan tanda tangan ML-DSA-44 post-quantum, seed phrase
BIP39, dan signing transaksi — **tidak** diimplementasikan ulang di
JavaScript: SDK memuat core Rust yang sama dengan node (`crates/zeles-wasm`
membungkus `zeles-crypto`/`zeles-types`) yang dikompilasi ke WASM. Signing
payload transaksi karena itu identik byte-per-byte dengan node.

## Membangun artefak WASM

Artefak di `packages/sdk-ts/wasm/` (glue JS + `.wasm`) tidak di-commit;
bangun dari source dengan satu perintah:

```bash
cd packages/sdk-ts
npm run build:wasm
```

Prasyarat: Rust stable dan target `wasm32-unknown-unknown`
(`rustup target add wasm32-unknown-unknown`). Script membangun
`crates/zeles-wasm` untuk target itu lalu menjalankan `wasm-bindgen
--target web`. wasm-bindgen CLI harus persis seversi dengan crate
`wasm-bindgen` di `Cargo.lock`; bila CLI belum ada atau versinya beda,
script memasangnya sekali dengan `cargo install wasm-bindgen-cli --version
<versi-di-Cargo.lock> --locked` (pemasangan pertama bisa beberapa menit).

Tanpa artefak itu, fungsi non-kripto (validasi alamat, parse/format amount,
baca RPC) tetap jalan, sedangkan fungsi kripto melempar error yang menyuruh
menjalankan `npm run build:wasm`. CI menjalankan `npm test` tanpa build
WASM; test kripto di-skip rapi bila artefak absen.

## Pemakaian

Browser statis (folder `packages/sdk-ts/` disajikan apa adanya, atau
`src/` dan `wasm/` disalin berdampingan dengan struktur yang sama):

```js
import {
  initWasm,
  generateMnemonic,
  walletFromMnemonic,
  ZelesClient,
} from "./sdk/src/index.js";

await initWasm(); // mengambil ../wasm/zeles_wasm_bg.wasm relatif ke modul SDK

const phrase = generateMnemonic(); // 24 kata BIP39 English
const wallet = walletFromMnemonic(phrase); // { address, publicKeyHex, seedHex, accountIndex }

const client = new ZelesClient("http://127.0.0.1:26657");
console.log(await client.balance(wallet.address));
const result = await client.transfer(wallet, "zel...", "1.5"); // fee default 0.001 ZEL
console.log(result.tx_id, result.status, result.height);
```

Di Node, `initWasm()` tanpa argumen membaca file WASM dari disk. Argumen
opsional `initWasm(input)` menerima byte WASM, `URL`, atau string URL untuk
hosting khusus.

## API ringkas

Konstanta: `CHAIN_NAME`, `TOKEN_NAME`, `TOKEN_TICKER`, `TOTAL_SUPPLY_ZEL`,
`ADDRESS_PREFIX`, `ADDRESS_HEX_LEN`, `ADDRESS_LEN`,
`DRAFT_TESTNET_CHAIN_ID`, `DRAFT_TOKEN_DECIMALS`, `DRAFT_BLOCK_TIME_SECS`,
`DRAFT_DEFAULT_RPC` (`http://127.0.0.1:26657`), `DRAFT_DEFAULT_FEE_ZEL`
(`"0.001"`, fee predictable), `DRAFT_DEFAULT_GAS_LIMIT` (`2_000_000`), dan
`contractMaxFeeBaseUnits(gasLimit)` = `1000 + gasLimit` (bigint; sisa gas
dikembalikan chain).

Util (tanpa WASM): `sha3_256(bytes)`, `isValidAddress(a)`,
`addressFromDigest(hex)`, `addressFromPublicKeyHex(hex)`,
`parseZelAmount(str) -> bigint` (menolak negatif, desimal > 9, overflow),
`formatZelAmount(bigint) -> str`, `bytesToHex`, `hexToBytes`.

Kripto (butuh `await initWasm()`): `isWasmReady()`,
`generateMnemonic() -> phrase` (entropy `crypto.getRandomValues`),
`validateMnemonic(phrase) -> bool`,
`walletFromMnemonic(phrase, { passphrase = "", accountIndex = 0 })`,
`walletFromSeedHex(hex)`, `signMessage(wallet, bytes) -> hex`,
`verifySignature(publicKeyHex, bytes, signatureHex) -> bool`.

Seed phrase: BIP39 English 24 kata (entropy 256-bit); seed BIP39
PBKDF2-HMAC-SHA512 2048 iterasi, salt `"mnemonic" + passphrase`; seed akun =
`SHA3-256("ZELES-SEED-PHRASE-v1" || seed BIP39 || account_index u32 LE)`.
Semua derivasi terjadi di core Rust/WASM.

Transaksi: `buildSignedTx(wallet, { chainId, kind, to, amountBaseUnits,
feeBaseUnits, nonce, contractCodeHex?, contractArgsHex?, method?,
gasLimit? })` mengembalikan objek tx JSON persis format RPC (amount/fee
string, kind snake_case; field contract hanya bila ada; `gas_limit` hanya
bila > 0). `txId(tx)` menghitung tx_id hex.

Klien RPC: `new ZelesClient(baseUrl?)` dengan `health()`, `network()`,
`balance(address)`, `account(address)`, `addressTxs(address, {limit,
offset})`, `validators()`, `staking(address)`, `latestBlock()`,
`block(height)`, `blocks({limit, before})`, `tx(txId)`, `submitTx(tx)`,
`waitFinal(txId, {timeoutMs, intervalMs})`, `contractInfo(address)`,
`viewContract(address, method, argsObj, {caller, gasLimit})`, dan metode
kirim `transfer` / `delegate` / `undelegate` / `claimReward` / `unjail`
(validator jailed downtime meng-unjail dirinya setelah masa jail; jail
double-sign permanen) / `deployContract` / `callContract`, plus helper
swap AMM. Metode kirim mengambil `chain_id` dari `/health` dan nonce dari
`/balance`, menandatangani lokal, menunggu final (poll `/tx` bila
`pending`), mengulang sampai dua kali hanya bila node menolak nonce
secara definitif, dan mengembalikan `{tx_id, status, height, block_hash,
outcome}`. Fee transfer/staking default `DRAFT_DEFAULT_FEE_ZEL`; fee
deploy/call default `contractMaxFeeBaseUnits(gasLimit)`.

Timeout submit yang ambigu (respons hilang padahal transaksi mungkin
sudah diterima) tidak pernah di-retry sebagai operasi baru: SDK mengecek
status tx_id yang dihitung lokal, lalu bila belum final mengirim ulang
transaksi yang sama persis sekali (mempool mendedup tx_id identik). Bila
status tetap tidak pasti, error membawa `ambiguous: true` dan `tx_id` —
cek `GET /tx/{tx_id}` sebelum mengirim ulang apa pun, jangan memakai
nonce baru.

Untuk swap/add-liquidity sisi token, pakai varian `*WithAllowance`
(`swapPoolWithAllowance`, `swapTokenForZelWithAllowance`,
`addLiquidityWithAllowance`, `addLiquidityTokensWithAllowance`) atau
`withExactAllowance`: approve persis sebesar kebutuhan, dan sisa
allowance apa pun (mis. swap gagal setelah approve) di-reset ke 0
sesudahnya. `tokenAllowance`/`resetAllowance` tersedia untuk cek/reset
manual.

## Peringatan keamanan: `seedHex`

Objek Wallet berisi `seedHex`: seed akun 32 byte. **Siapa pun yang
memilikinya menguasai akun**, sama seperti seed phrase. Field ini diekspos
hanya untuk kebutuhan backend lokal — mis. faucet testnet yang
menandatangani transaksi dari akun faucet-nya sendiri, atau menyimpan
wallet terenkripsi. Jangan pernah:

- mengirim `seedHex` atau seed phrase ke server pihak ketiga (termasuk RPC
  node — node tidak pernah membutuhkannya),
- mencatatnya di log, analytics, atau error report,
- menyimpannya tanpa enkripsi di localStorage/disk.

Wallet web yang benar menyimpan seed phrase/seed terenkripsi dengan kata
sandi pengguna dan hanya mendekripsinya di memori saat menandatangani.

## Test

```bash
npm test          # tanpa WASM: test kripto skip rapi
npm run build:wasm && npm test   # dengan WASM: semua test jalan
```
