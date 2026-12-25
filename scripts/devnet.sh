#!/usr/bin/env bash
# Paket test lokal ZELES CHAIN satu perintah (Fase 4).
#
# Menjalankan: 4 validator PoS BFT + RPC + faucet + frontend statis
# (wallet, explorer, halaman awal). Semua lokal, tanpa server/VPS.
# Data dan kunci testnet lokal ada di .devnet/ (ter-gitignore).
#
# Penggunaan:
#   ./scripts/devnet.sh           # build seperlunya lalu jalankan
#   ./scripts/devnet.sh --reset   # hapus data devnet lama, mulai dari genesis
#   ./scripts/devnet.sh --no-build
#
# Port dapat diubah lewat env: ZELES_DEVNET_RPC_BASE (default 26656,
# RPC validator 1..4 = base+1..base+4), ZELES_DEVNET_P2P_BASE (27655),
# ZELES_STATIC_PORT (18080), FAUCET_PORT (18081).
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$(pwd)"
DATA_DIR="${ZELES_DEVNET_DATA:-$ROOT/.devnet}"
RPC_BASE="${ZELES_DEVNET_RPC_BASE:-26656}"
P2P_BASE="${ZELES_DEVNET_P2P_BASE:-27655}"
STATIC_PORT="${ZELES_STATIC_PORT:-18080}"
FAUCET_PORT="${FAUCET_PORT:-18081}"
RESET=0
BUILD=1
for arg in "$@"; do
  case "$arg" in
    --reset) RESET=1 ;;
    --no-build) BUILD=0 ;;
    -h|--help)
      sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *) echo "argumen tidak dikenal: $arg (pakai --reset / --no-build)" >&2; exit 2 ;;
  esac
done

# Toolchain Rust lokal Muse bila cargo belum ada di PATH.
if ! command -v cargo >/dev/null 2>&1 && [[ -x "$HOME/workspace/.tools/cargo/bin/cargo" ]]; then
  export PATH="$HOME/workspace/.tools/cargo/bin:$PATH"
  export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/workspace/.tools/rustup}"
  export CARGO_HOME="${CARGO_HOME:-$HOME/workspace/.tools/cargo}"
fi
for tool in cargo node curl; do
  command -v "$tool" >/dev/null 2>&1 || { echo "butuh '$tool' di PATH" >&2; exit 1; }
done

rpc() { echo "http://127.0.0.1:$((RPC_BASE + $1))"; }
p2p() { echo "127.0.0.1:$((P2P_BASE + $1))"; }

PIDS=()
cleanup() {
  echo
  echo "Menghentikan devnet ZELES..."
  for pid in "${PIDS[@]:-}"; do
    if [[ -n "${pid}" ]] && kill -0 "${pid}" 2>/dev/null; then
      kill "${pid}" 2>/dev/null || true
    fi
  done
  for pid in "${PIDS[@]:-}"; do
    wait "${pid}" 2>/dev/null || true
  done
  echo "Devnet berhenti. Data tetap di ${DATA_DIR} (hapus dengan --reset)."
}
trap cleanup EXIT INT TERM

if [[ "${RESET}" == "1" ]]; then
  echo "== Reset data devnet di ${DATA_DIR} =="
  rm -rf "${DATA_DIR}"
fi
mkdir -p "${DATA_DIR}/keys" "${DATA_DIR}/logs"

if [[ "${BUILD}" == "1" ]]; then
  echo "== Build node + CLI =="
  cargo build -p zeles-node -p zeles-cli
  echo "== Build core kripto WASM untuk SDK/wallet =="
  (cd packages/sdk-ts && npm run build:wasm)
  echo "== Build contoh contract (counter, token, AMM, NFT) =="
  for example in hello-counter zrc20-token amm-swap zrc721-nft wzel; do
    (cd "examples/${example}" && cargo build --target wasm32-unknown-unknown --release)
  done
fi
[[ -x ./target/debug/zeles-node && -x ./target/debug/zeles ]] || {
  echo "binary belum ada; jalankan tanpa --no-build" >&2; exit 1; }
[[ -f packages/sdk-ts/wasm/zeles_wasm_bg.wasm ]] || {
  echo "artefak WASM SDK belum ada; jalankan: cd packages/sdk-ts && npm run build:wasm" >&2; exit 1; }

echo "== Kunci jaringan testnet lokal =="
for name in v1 v2 v3 v4 faucet demo; do
  if [[ ! -f "${DATA_DIR}/keys/${name}.sk" ]]; then
    # Seed phrase akun devnet sengaja tidak dicetak; file kunci cukup lokal.
    ./target/debug/zeles key new "${DATA_DIR}/keys/${name}.sk" >/dev/null
  fi
done
ADDR_FAUCET="$(./target/debug/zeles key address "${DATA_DIR}/keys/faucet.sk")"
ADDR_DEMO="$(./target/debug/zeles key address "${DATA_DIR}/keys/demo.sk")"
echo "faucet: ${ADDR_FAUCET}"
echo "genesis: ${ADDR_DEMO}"

if [[ ! -f "${DATA_DIR}/genesis.json" ]]; then
  echo "== Genesis: 4 validator, faucet, akun genesis; supply tepat 1 miliar ZEL =="
  DATA_DIR="${DATA_DIR}" node <<'NODE'
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const dataDir = process.env.DATA_DIR;
const ZEL = 10n ** 9n;
function keyInfo(name) {
  const out = execFileSync("./target/debug/zeles", ["key", "show", `${dataDir}/keys/${name}.sk`], { encoding: "utf8" });
  const fields = Object.fromEntries(out.trim().split("\n").map((line) => line.split(": ", 2)));
  return { address: fields["Alamat"], publicKey: fields["Public key"] };
}
const validators = [];
const allocations = [];
for (let i = 1; i <= 4; i++) {
  const v = keyInfo(`v${i}`);
  validators.push({ address: v.address, public_key: v.publicKey, stake: String(5_000_000n * ZEL) });
  allocations.push({ address: v.address, amount: String(10_000_000n * ZEL) });
}
allocations.push({ address: keyInfo("faucet").address, amount: String(200_000_000n * ZEL) });
allocations.push({ address: keyInfo("demo").address, amount: String(760_000_000n * ZEL) });
const total = allocations.reduce((sum, a) => sum + BigInt(a.amount), 0n);
if (total !== 1_000_000_000n * ZEL) throw new Error(`total genesis ${total} != 1 miliar ZEL`);
const genesis = {
  chain_id: "zeles-testnet-1",
  allocations,
  validators,
  params: {
    // Devnet lokal: unbonding dipercepat agar staking bisa dites cepat.
    // Parameter public testnet draft tetap 14 hari.
    unbonding_secs: 60,
    fee_reward_bps: 8000,
    double_sign_slash_bps: 500,
    downtime_jail_threshold: 10,
  },
};
fs.writeFileSync(`${dataDir}/genesis.json`, JSON.stringify(genesis, null, 2));
console.log("genesis.json tertulis (total tepat 1.000.000.000 ZEL)");
NODE
fi

for i in 1 2 3 4; do
  if [[ ! -d "${DATA_DIR}/data${i}" ]]; then
    ./target/debug/zeles-node init --data-dir "${DATA_DIR}/data${i}" \
      --genesis "${DATA_DIR}/genesis.json" >/dev/null
  fi
done

echo "== Rakit frontend statis di ${DATA_DIR}/www =="
WWW="${DATA_DIR}/www"
rm -rf "${WWW}"
mkdir -p "${WWW}/wallet" "${WWW}/explorer" "${WWW}/sdk" "${WWW}/wasm" "${WWW}/assets" "${WWW}/examples"
cp scripts/devnet-home.html "${WWW}/index.html"
cp apps/web-wallet/index.html apps/web-wallet/app.js apps/web-wallet/style.css "${WWW}/wallet/"
mkdir -p "${WWW}/wallet/icons" "${WWW}/explorer/icons"
cp apps/web-wallet/icons/*.svg "${WWW}/wallet/icons/"
cp apps/explorer/icons/*.svg "${WWW}/explorer/icons/"
[[ -f apps/web-wallet/qr.js ]] && cp apps/web-wallet/qr.js "${WWW}/wallet/"
cp apps/explorer/index.html apps/explorer/app.js apps/explorer/style.css "${WWW}/explorer/"
cp packages/sdk-ts/src/index.js "${WWW}/sdk/index.js"
# SDK memuat core WASM dari ../wasm/ relatif terhadap /sdk/index.js.
cp packages/sdk-ts/wasm/* "${WWW}/wasm/"
cp assets/branding/zeles-logo.png "${WWW}/assets/zeles-logo.png"
COUNTER_WASM="examples/hello-counter/target/wasm32-unknown-unknown/release/hello_counter.wasm"
[[ -f "${COUNTER_WASM}" ]] && cp "${COUNTER_WASM}" "${WWW}/examples/hello-counter.wasm"
for pair in "zrc20-token zrc20_token zrc20-token" "amm-swap amm_swap amm-swap" "zrc721-nft zrc721_nft zrc721-nft" "wzel wzel wzel"; do
  set -- $pair
  wasm="examples/$1/target/wasm32-unknown-unknown/release/$2.wasm"
  [[ -f "${wasm}" ]] && cp "${wasm}" "${WWW}/examples/$3.wasm"
done

wait_health() {
  local index="$1"
  for _ in $(seq 1 100); do
    if curl -fsS "$(rpc "${index}")/health" >/dev/null 2>&1; then return 0; fi
    sleep 0.2
  done
  echo "validator ${index} gagal start; log:" >&2
  cat "${DATA_DIR}/logs/node${index}.log" >&2 || true
  return 1
}

echo "== Start 4 validator =="
for i in 1 2 3 4; do
  peers=""
  for other in 1 2 3 4; do
    if [[ "${other}" -ne "${i}" ]]; then peers="${peers:+${peers},}$(p2p "${other}")"; fi
  done
  ./target/debug/zeles-node run --data-dir "${DATA_DIR}/data${i}" \
    --listen "127.0.0.1:$((RPC_BASE + i))" \
    --p2p-listen "$(p2p "${i}")" --peers "${peers}" \
    --validator-key "${DATA_DIR}/keys/v${i}.sk" \
    --block-time-ms 1000 --round-timeout-ms 3000 \
    >"${DATA_DIR}/logs/node${i}.log" 2>&1 &
  PIDS+=($!)
  wait_health "${i}"
  echo "validator ${i} hidup, RPC $(rpc "${i}")"
done

echo "== Start faucet =="
ZELES_RPC="$(rpc 1)" \
FAUCET_PORT="${FAUCET_PORT}" \
FAUCET_KEY_FILE="${DATA_DIR}/keys/faucet.sk" \
FAUCET_STATE_FILE="${DATA_DIR}/faucet-state.json" \
FAUCET_COOLDOWN_SECS="${FAUCET_COOLDOWN_SECS:-60}" \
  node apps/faucet/server.mjs >"${DATA_DIR}/logs/faucet.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 50); do
  curl -fsS "http://127.0.0.1:${FAUCET_PORT}/api/status" >/dev/null 2>&1 && break
  sleep 0.2
done
curl -fsS "http://127.0.0.1:${FAUCET_PORT}/api/status" >/dev/null || {
  echo "faucet gagal start; log:" >&2; cat "${DATA_DIR}/logs/faucet.log" >&2; exit 1; }

echo "== Seed token ZUSD/WZEL/WBTC + pool Swap dalam =="
ZELES_RPC="$(rpc 1)" \
SEED_KEY_FILE="${DATA_DIR}/keys/demo.sk" \
SWAP_CONFIG_OUT="${DATA_DIR}/swap-config.json" \
  node scripts/seed-swap.mjs
cp "${DATA_DIR}/swap-config.json" "${WWW}/swap-config.json"

echo "== Start frontend statis =="
node scripts/static-server.mjs "${WWW}" "${STATIC_PORT}" \
  >"${DATA_DIR}/logs/static.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 50); do
  curl -fsS "http://127.0.0.1:${STATIC_PORT}/" >/dev/null 2>&1 && break
  sleep 0.2
done
curl -fsS "http://127.0.0.1:${STATIC_PORT}/" >/dev/null || {
  echo "frontend gagal start; log:" >&2; cat "${DATA_DIR}/logs/static.log" >&2; exit 1; }

cat <<EOF

============================================================
ZELES TESTNET
============================================================
Halaman awal : http://127.0.0.1:${STATIC_PORT}/
Web wallet   : http://127.0.0.1:${STATIC_PORT}/wallet/
Explorer     : http://127.0.0.1:${STATIC_PORT}/explorer/
Faucet       : http://127.0.0.1:${FAUCET_PORT}/
RPC          : $(rpc 1)  (validator lain: $(rpc 2) $(rpc 3) $(rpc 4))
Akun genesis : ${ADDR_DEMO} (760.000.000 ZEL)
Faucet       : ${ADDR_FAUCET} (200.000.000 ZEL, klaim 10 ZEL)

Coba: buka wallet -> buat wallet 24 kata -> klaim faucet -> kirim ZEL ->
tab Swap untuk ZEL/WZEL/WBTC/ZUSD -> lihat di explorer -> delegate ke validator ->
deploy hello-counter.wasm dari
http://127.0.0.1:${STATIC_PORT}/examples/hello-counter.wasm

Tekan Ctrl-C untuk berhenti. Data tersimpan; ./scripts/devnet.sh --reset
untuk mulai dari genesis baru.
============================================================
EOF

# Tunggu sampai Ctrl-C atau salah satu proses mati.
while true; do
  for pid in "${PIDS[@]}"; do
    if ! kill -0 "${pid}" 2>/dev/null; then
      echo "salah satu proses devnet berhenti (pid ${pid}); cek log di ${DATA_DIR}/logs/" >&2
      exit 1
    fi
  done
  sleep 2
done
