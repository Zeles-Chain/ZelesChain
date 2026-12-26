/**
 * Deklarasi tipe SDK ZELES CHAIN. Implementasi: `index.js` (ESM polos,
 * tanpa build step) + core kripto Rust yang dikompilasi ke WASM.
 *
 * PERINGATAN: `Wallet.seedHex` adalah material kunci rahasia. Siapa pun
 * yang memilikinya menguasai akun. Hanya untuk backend lokal; jangan
 * pernah mengirimnya ke server pihak ketiga atau mencatatnya di log.
 */

export declare const CHAIN_NAME: "ZELES CHAIN";
export declare const TOKEN_NAME: "ZELES";
export declare const TOKEN_TICKER: "ZEL";
export declare const TOTAL_SUPPLY_ZEL: 1000000000;
export declare const ADDRESS_PREFIX: "zel";
export declare const ADDRESS_HEX_LEN: 68;
export declare const ADDRESS_LEN: number;
export declare const DRAFT_TESTNET_CHAIN_ID: "zeles-testnet-1";
export declare const DRAFT_TOKEN_DECIMALS: 9;
export declare const DRAFT_BLOCK_TIME_SECS: 2;
export declare const DRAFT_DEFAULT_RPC: "http://127.0.0.1:26657";
export declare const DRAFT_DEFAULT_FEE_ZEL: "0.001";
export declare const DRAFT_DEFAULT_GAS_LIMIT: 2000000;
export declare const FAUCET_CLAIM_GAS_LIMIT: 1000000;

/** Fee maksimum contract (base unit): 1000 + gasLimit. Sisa gas kembali. */
export declare function contractMaxFeeBaseUnits(
  gasLimit: number | bigint,
): bigint;

/** SHA3-256, mengembalikan 32 byte. */
export declare function sha3_256(data: Uint8Array): Uint8Array;

/** Encode byte sebagai hex kecil. */
export declare function bytesToHex(bytes: Uint8Array): string;

/** Decode hex (awalan 0x dan huruf besar diterima) menjadi byte. */
export declare function hexToBytes(hex: string): Uint8Array;

/** Membentuk alamat `zel...` dari digest 32 byte (hex). */
export declare function addressFromDigest(digestHex: string): string;

/** Memeriksa prefix, panjang, hex, dan checksum alamat ZELES. */
export declare function isValidAddress(address: unknown): boolean;

/**
 * Derivasi alamat dari public key ML-DSA-44 hex (hash murni, tanpa WASM).
 */
export declare function addressFromPublicKeyHex(publicKeyHex: string): string;

/** Parse jumlah ZEL desimal ("12.5") ke base unit. */
export declare function parseZelAmount(text: string): bigint;

/** Format base unit sebagai jumlah ZEL desimal. */
export declare function formatZelAmount(baseUnits: bigint): string;

/**
 * Memuat modul kripto WASM. Tanpa argumen: browser mengambil
 * `../wasm/zeles_wasm_bg.wasm` relatif terhadap modul SDK; Node membaca
 * file yang sama dari disk. Bila artefak belum dibangun, error menyuruh
 * menjalankan `npm run build:wasm` di packages/sdk-ts.
 */
export declare function initWasm(
  input?: Uint8Array | ArrayBuffer | URL | string,
): Promise<void>;

/** Apakah modul kripto WASM sudah dimuat. */
export declare function isWasmReady(): boolean;

export interface Wallet {
  address: string;
  publicKeyHex: string;
  /**
   * RAHASIA: seed akun 32 byte (hex). Siapa pun yang memilikinya
   * menguasai akun; hanya untuk backend lokal (mis. faucet testnet).
   */
  seedHex: string;
  /** Index akun dari seed phrase; null bila dibuat dari seed hex. */
  accountIndex: number | null;
}

/** Seed phrase BIP39 English baru, 24 kata. Butuh initWasm(). */
export declare function generateMnemonic(): string;

/** Memeriksa seed phrase BIP39 24 kata. Butuh initWasm(). */
export declare function validateMnemonic(phrase: string): boolean;

/** Menurunkan wallet dari seed phrase. Butuh initWasm(). */
export declare function walletFromMnemonic(
  phrase: string,
  options?: { passphrase?: string; accountIndex?: number },
): Wallet;

/** Menurunkan wallet dari seed akun hex 32 byte. Butuh initWasm(). */
export declare function walletFromSeedHex(seedHex: string): Wallet;

/** Menandatangani pesan; hasil signature ML-DSA-44 hex. Butuh initWasm(). */
export declare function signMessage(
  wallet: Wallet,
  bytes: Uint8Array | string,
): string;

/** Memverifikasi signature ML-DSA-44 ZELES. Butuh initWasm(). */
export declare function verifySignature(
  publicKeyHex: string,
  bytes: Uint8Array | string,
  signatureHex: string,
): boolean;

export type TxKind =
  | "transfer"
  | "delegate"
  | "undelegate"
  | "claim_reward"
  | "unjail"
  | "deploy_contract"
  | "call_contract";

/** Transaksi JSON persis format RPC node (amount/fee string base unit). */
export interface TxJson {
  chain_id: string;
  kind: TxKind;
  from: string;
  to: string;
  amount: string;
  fee: string;
  nonce: number;
  public_key: string;
  signature: string;
  contract_code?: string;
  contract_args?: string;
  method?: string;
  gas_limit?: number;
}

export interface BuildSignedTxParams {
  chainId: string;
  kind?: TxKind;
  to?: string;
  amountBaseUnits: bigint | number | string;
  feeBaseUnits: bigint | number | string;
  nonce: number | bigint;
  contractCodeHex?: string;
  contractArgsHex?: string;
  method?: string;
  gasLimit?: number | bigint;
}

/**
 * Membangun + menandatangani transaksi format RPC (signing di WASM,
 * payload identik core Rust). Butuh initWasm().
 */
export declare function buildSignedTx(
  wallet: Wallet,
  params: BuildSignedTxParams,
): TxJson;

/** tx_id hex dari transaksi bertanda tangan. Butuh initWasm(). */
export declare function txId(tx: TxJson | string): string;

export interface TxOutcome {
  status: "success" | "failed" | string;
  gas_used: number;
  fee_charged: string;
  contract_address?: string;
  return_value?: string;
  logs?: string[];
  events?: string[];
  error?: string;
}

export interface SubmitResult {
  tx_id: string;
  status: string;
  height: number | null;
  block_hash: string | null;
  outcome: TxOutcome | null;
}

export interface SendOptions {
  feeZelStr?: string;
}

export interface ContractSendOptions {
  attachedZelStr?: string;
  gasLimit?: number;
  feeZelStr?: string;
}

/**
 * Klien RPC HTTP JSON ZELES. Metode baca jalan tanpa WASM; metode kirim
 * menandatangani lokal lewat WASM, menunggu final, dan mengembalikan
 * SubmitResult.
 */
export declare class ZelesClient {
  constructor(
    baseUrl?: string,
    options?: {
      fetch?: typeof fetch;
      timeoutMs?: number;
      submitConfirmTimeoutMs?: number;
      waitFinalTimeoutMs?: number;
      pollIntervalMs?: number;
    },
  );
  readonly baseUrl: string;

  health(): Promise<any>;
  network(): Promise<any>;
  balance(address: string): Promise<any>;
  account(address: string): Promise<any>;
  addressTxs(
    address: string,
    options?: { limit?: number; offset?: number },
  ): Promise<any>;
  validators(): Promise<any>;
  staking(address: string): Promise<any>;
  latestBlock(): Promise<any>;
  block(height: number): Promise<any>;
  blocks(options?: { limit?: number; before?: number }): Promise<any>;
  tx(txId: string): Promise<any>;
  submitTx(tx: TxJson): Promise<any>;
  contractInfo(address: string): Promise<any>;
  viewContract(
    address: string,
    method: string,
    argsObj?: unknown,
    options?: { caller?: string; gasLimit?: number },
  ): Promise<any>;
  waitFinal(
    txId: string,
    options?: { timeoutMs?: number; intervalMs?: number },
  ): Promise<SubmitResult>;

  transfer(
    wallet: Wallet,
    to: string,
    amountZelStr: string,
    options?: SendOptions,
  ): Promise<SubmitResult>;
  delegate(
    wallet: Wallet,
    validator: string,
    amountZelStr: string,
    options?: SendOptions,
  ): Promise<SubmitResult>;
  undelegate(
    wallet: Wallet,
    validator: string,
    amountZelStr: string,
    options?: SendOptions,
  ): Promise<SubmitResult>;
  claimReward(
    wallet: Wallet,
    validator: string,
    options?: SendOptions,
  ): Promise<SubmitResult>;
  /** Unjail validator sendiri setelah masa jail downtime selesai. */
  unjail(wallet: Wallet, options?: SendOptions): Promise<SubmitResult>;
  deployContract(
    wallet: Wallet,
    codeBytes: Uint8Array | string,
    initArgsObj?: unknown,
    options?: ContractSendOptions,
  ): Promise<SubmitResult>;
  callContract(
    wallet: Wallet,
    contract: string,
    method: string,
    argsObj?: unknown,
    options?: ContractSendOptions,
  ): Promise<SubmitResult>;
  faucetStatus(faucet: string, address?: string): Promise<any>;
  claimFaucet(
    wallet: Wallet,
    faucet: string,
    options?: ContractSendOptions,
  ): Promise<SubmitResult>;
  poolInfo(amm: string): Promise<any>;
  quoteSwap(amm: string, zelIn: boolean, amountBaseUnits: string | bigint): Promise<any>;
  tokenBalance(token: string, address: string): Promise<any>;
  approveToken(
    wallet: Wallet,
    token: string,
    spender: string,
    amountBaseUnits: string | bigint,
    options?: ContractSendOptions,
  ): Promise<SubmitResult>;
  tokenAllowance(token: string, owner: string, spender: string): Promise<bigint>;
  resetAllowance(
    wallet: Wallet,
    token: string,
    spender: string,
    options?: ContractSendOptions,
  ): Promise<SubmitResult>;
  withExactAllowance(
    wallet: Wallet,
    approvals: Array<{
      token: string;
      spender: string;
      amountBaseUnits: string | bigint;
    }>,
    execute: () => Promise<SubmitResult>,
    options?: ContractSendOptions,
  ): Promise<SubmitResult>;
  swapTokenForZelWithAllowance(
    wallet: Wallet,
    amm: string,
    token: string,
    tokenInBaseUnits: string | bigint,
    minOutBaseUnits: string | bigint,
    options?: ContractSendOptions & { deadlineHeight?: number },
  ): Promise<SubmitResult>;
  swapPoolWithAllowance(
    wallet: Wallet,
    amm: string,
    aIn: boolean,
    amountBaseUnits: string | bigint,
    minOutBaseUnits: string | bigint,
    options?: ContractSendOptions & {
      deadlineHeight?: number;
      tokenInAddress?: string;
    },
  ): Promise<SubmitResult>;
  addLiquidityWithAllowance(
    wallet: Wallet,
    amm: string,
    token: string,
    zelInStr: string,
    tokenInBaseUnits: string | bigint,
    minLpBaseUnits: string | bigint,
    options?: ContractSendOptions & { deadlineHeight?: number },
  ): Promise<SubmitResult>;
  addLiquidityTokensWithAllowance(
    wallet: Wallet,
    amm: string,
    tokenA: string,
    tokenB: string,
    amountABaseUnits: string | bigint,
    amountBBaseUnits: string | bigint,
    minLpBaseUnits: string | bigint,
    options?: ContractSendOptions & { deadlineHeight?: number },
  ): Promise<SubmitResult>;
  swapZelForToken(
    wallet: Wallet,
    amm: string,
    zelInStr: string,
    minOutBaseUnits: string | bigint,
    options?: ContractSendOptions & { deadlineHeight?: number },
  ): Promise<SubmitResult>;
  swapTokenForZel(
    wallet: Wallet,
    amm: string,
    tokenInBaseUnits: string | bigint,
    minOutBaseUnits: string | bigint,
    options?: ContractSendOptions & { deadlineHeight?: number },
  ): Promise<SubmitResult>;
  addLiquidity(
    wallet: Wallet,
    amm: string,
    zelInStr: string,
    tokenInBaseUnits: string | bigint,
    minLpBaseUnits: string | bigint,
    options?: ContractSendOptions & { deadlineHeight?: number },
  ): Promise<SubmitResult>;
  removeLiquidity(
    wallet: Wallet,
    amm: string,
    lpBaseUnits: string | bigint,
    minZelBaseUnits: string | bigint,
    minTokenBaseUnits: string | bigint,
    options?: ContractSendOptions & { deadlineHeight?: number },
  ): Promise<SubmitResult>;
  wrapZel(
    wallet: Wallet,
    wzel: string,
    zelInStr: string,
    options?: ContractSendOptions,
  ): Promise<SubmitResult>;
  unwrapZel(
    wallet: Wallet,
    wzel: string,
    amountBaseUnits: string | bigint,
    options?: ContractSendOptions,
  ): Promise<SubmitResult>;
  quotePool(amm: string, aIn: boolean, amountBaseUnits: string | bigint): Promise<any>;
  swapPool(
    wallet: Wallet,
    amm: string,
    aIn: boolean,
    amountBaseUnits: string | bigint,
    minOutBaseUnits: string | bigint,
    options?: ContractSendOptions & { deadlineHeight?: number },
  ): Promise<SubmitResult>;
  addLiquidityTokens(
    wallet: Wallet,
    amm: string,
    amountABaseUnits: string | bigint,
    amountBBaseUnits: string | bigint,
    minLpBaseUnits: string | bigint,
    options?: ContractSendOptions & { deadlineHeight?: number },
  ): Promise<SubmitResult>;
}
