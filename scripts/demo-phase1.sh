#!/usr/bin/env bash
# Demo end-to-end Fase 1 ZELES CHAIN (devnet single-node).
#
# Membuat dua kunci uji di direktori temp, genesis dev yang mendanai kunci A
# dengan seluruh supply testnet, menjalankan node, transfer A -> B, memeriksa
# penolakan transaksi rusak, restart node, dan memeriksa saldo tetap ada.
# Kunci dan data demo tidak pernah masuk repo.
set -euo pipefail

cd "$(dirname "$0")/.."
PORT="${ZELES_DEMO_PORT:-27657}"
RPC="http://127.0.0.1:${PORT}"
WORK="$(mktemp -d)"
NODE_PID=""

cleanup() {
  if [[ -n "${NODE_PID}" ]] && kill -0 "${NODE_PID}" 2>/dev/null; then
    kill "${NODE_PID}" 2>/dev/null || true
    wait "${NODE_PID}" 2>/dev/null || true
  fi
  rm -rf "${WORK}"
}
trap cleanup EXIT

start_node() {
  ./target/debug/zeles-node run --data-dir "${WORK}/data" \
    --listen "127.0.0.1:${PORT}" >"${WORK}/node.log" 2>&1 &
  NODE_PID=$!
  for _ in $(seq 1 50); do
    if curl -fsS "${RPC}/health" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.2
  done
  echo "node gagal start:" >&2
  cat "${WORK}/node.log" >&2
  return 1
}

stop_node() {
  kill "${NODE_PID}"
  wait "${NODE_PID}" 2>/dev/null || true
  NODE_PID=""
}

echo "== Build =="
cargo build -p zeles-node -p zeles-cli

echo "== Buat kunci uji A dan B =="
ADDR_A="$(./target/debug/zeles key new "${WORK}/a.sk" | awk '/^Alamat:/ {print $2}')"
ADDR_B="$(./target/debug/zeles key new "${WORK}/b.sk" | awk '/^Alamat:/ {print $2}')"
echo "A: ${ADDR_A}"
echo "B: ${ADDR_B}"

echo "== Init genesis dev (seluruh supply testnet ke A) =="
./target/debug/zeles-node init --data-dir "${WORK}/data" --dev-address "${ADDR_A}"

echo "== Start node =="
start_node
./target/debug/zeles health --rpc "${RPC}"
./target/debug/zeles balance "${ADDR_A}" --rpc "${RPC}"

echo "== Transfer 12.5 ZEL A -> B (fee 0.001 ZEL) =="
TRANSFER_OUT="$(./target/debug/zeles transfer --key "${WORK}/a.sk" \
  --to "${ADDR_B}" --amount 12.5 --fee 0.001 --rpc "${RPC}")"
echo "${TRANSFER_OUT}"
TX_ID="$(echo "${TRANSFER_OUT}" | awk '/^tx_id:/ {print $2}')"

echo "== Saldo setelah transfer =="
./target/debug/zeles balance "${ADDR_A}" --rpc "${RPC}"
./target/debug/zeles balance "${ADDR_B}" --rpc "${RPC}" | tee "${WORK}/balance-b.txt"
grep -c "Saldo: 12.5 ZEL" "${WORK}/balance-b.txt"

echo "== Penolakan: signature rusak dan nonce diubah =="
python3 - "${RPC}" "${TX_ID}" <<'PY'
import json
import sys
import urllib.error
import urllib.request

rpc, tx_id = sys.argv[1], sys.argv[2]
with urllib.request.urlopen(f"{rpc}/tx/{tx_id}") as response:
    record = json.load(response)
tx = record["tx"]

def post(payload):
    request = urllib.request.Request(
        f"{rpc}/tx",
        data=json.dumps(payload).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(request) as response:
            return response.status, json.load(response)
    except urllib.error.HTTPError as error:
        return error.code, json.load(error)

bad_sig = dict(tx)
chars = list(bad_sig["signature"])
chars[10] = "0" if chars[10] != "0" else "1"
bad_sig["signature"] = "".join(chars)
status, body = post(bad_sig)
print(f"signature rusak -> HTTP {status}: {body.get('error')}")
assert status == 400

bad_nonce = dict(tx)
bad_nonce["nonce"] = tx["nonce"] + 5
status, body = post(bad_nonce)
print(f"nonce diubah -> HTTP {status}: {body.get('error')}")
assert status == 400
PY

echo "== Penolakan: saldo tidak cukup =="
if ./target/debug/zeles transfer --key "${WORK}/b.sk" --to "${ADDR_A}" \
    --amount 2000000000 --rpc "${RPC}" 2>"${WORK}/insufficient.txt"; then
  echo "transfer melebihi saldo seharusnya ditolak" >&2
  exit 1
fi
cat "${WORK}/insufficient.txt"

echo "== Restart node, saldo harus tetap =="
stop_node
start_node
./target/debug/zeles health --rpc "${RPC}"
./target/debug/zeles balance "${ADDR_B}" --rpc "${RPC}" | tee "${WORK}/balance-b-after.txt"
grep -c "Saldo: 12.5 ZEL" "${WORK}/balance-b-after.txt"
curl -fsS "${RPC}/block/latest" | python3 -c 'import json,sys; b=json.load(sys.stdin); print({k: b[k] for k in ("height","hash","prev_hash","state_root","tx_ids")})' 
stop_node

echo "DEMO FASE 1 LULUS"
