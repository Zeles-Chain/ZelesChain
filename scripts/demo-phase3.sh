#!/usr/bin/env bash
# Demo end-to-end Fase 3 ZELES CHAIN: smart contract WASM di atas
# consensus PoS BFT 4 validator lokal.
#
# Membangun contoh Rust asli (counter, token ZRC-20, escrow) ke
# wasm32-unknown-unknown, deploy + call lewat CLI, membuktikan view call,
# out-of-gas gagal rapi, modul invalid ditolak, restart validator dan
# sync full node baru mempertahankan state contract.
# Kunci dan data demo hanya di direktori temp, tidak pernah masuk repo.
set -euo pipefail

cd "$(dirname "$0")/.."
RPC_BASE="${ZELES_DEMO3_RPC_BASE:-30657}"
P2P_BASE="${ZELES_DEMO3_P2P_BASE:-31656}"
WORK="$(mktemp -d)"
PIDS=()

cleanup() {
  for pid in "${PIDS[@]:-}"; do
    if [[ -n "${pid}" ]] && kill -0 "${pid}" 2>/dev/null; then
      kill "${pid}" 2>/dev/null || true
    fi
  done
  for pid in "${PIDS[@]:-}"; do
    wait "${pid}" 2>/dev/null || true
  done
  if [[ "${ZELES_DEMO_KEEP:-}" == "1" ]]; then
    echo "data demo disimpan di ${WORK}"
  else
    rm -rf "${WORK}"
  fi
}
trap cleanup EXIT

rpc() { echo "http://127.0.0.1:$((RPC_BASE + $1))"; }
p2p() { echo "127.0.0.1:$((P2P_BASE + $1))"; }

wait_health() {
  local index="$1"
  for _ in $(seq 1 100); do
    if curl -fsS "$(rpc "${index}")/health" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.2
  done
  echo "node ${index} gagal start:" >&2
  cat "${WORK}/node${index}.log" >&2 || true
  return 1
}

height_of() {
  curl -fsS "$(rpc "$1")/health" | python3 -c 'import json,sys; print(json.load(sys.stdin)["latest_height"])'
}

wait_height_at_least() {
  local index="$1" target="$2"
  for _ in $(seq 1 150); do
    local height
    height="$(height_of "${index}" 2>/dev/null || echo 0)"
    if [[ "${height}" -ge "${target}" ]]; then
      echo "node ${index} height ${height} (>= ${target})"
      return 0
    fi
    sleep 0.2
  done
  echo "node ${index} tidak mencapai height ${target}" >&2
  cat "${WORK}/node${index}.log" >&2 || true
  return 1
}

start_validator() {
  local index="$1"
  local peers=""
  for other in 1 2 3 4; do
    if [[ "${other}" -ne "${index}" ]]; then
      peers="${peers:+${peers},}$(p2p "${other}")"
    fi
  done
  ./target/debug/zeles-node run --data-dir "${WORK}/data${index}" \
    --listen "127.0.0.1:$((RPC_BASE + index))" \
    --p2p-listen "$(p2p "${index}")" --peers "${peers}" \
    --validator-key "${WORK}/v${index}.sk" --allowed-peers "${ADDR_FULL}" \
    --block-time-ms 700 --round-timeout-ms 5000 \
    >"${WORK}/node${index}.log" 2>&1 &
  PIDS+=($!)
  echo "validator ${index} pid $!"
  wait_health "${index}"
}

contract_address_of() {
  echo "$1" | awk '/^contract_address:/ {print $2}'
}

echo "== Build node, CLI, dan contoh contract Rust ke WASM =="
cargo build -p zeles-node -p zeles-cli
for example in hello-counter zrc20-token escrow; do
  cargo build --release --target wasm32-unknown-unknown \
    --manifest-path "examples/${example}/Cargo.toml"
done
COUNTER_WASM="examples/hello-counter/target/wasm32-unknown-unknown/release/hello_counter.wasm"
TOKEN_WASM="examples/zrc20-token/target/wasm32-unknown-unknown/release/zrc20_token.wasm"
ESCROW_WASM="examples/escrow/target/wasm32-unknown-unknown/release/escrow.wasm"
ls -l "${COUNTER_WASM}" "${TOKEN_WASM}" "${ESCROW_WASM}"

echo "== Buat kunci validator dan pengguna =="
for i in 1 2 3 4; do
  ./target/debug/zeles key new "${WORK}/v${i}.sk" >/dev/null
done
ADDR_USER="$(./target/debug/zeles key new "${WORK}/user.sk" | awk '/^Alamat:/ {print $2}')"
ADDR_OTHER="$(./target/debug/zeles key new "${WORK}/other.sk" | awk '/^Alamat:/ {print $2}')"
ADDR_FULL="$(./target/debug/zeles key new "${WORK}/full.sk" | awk '/^Alamat:/ {print $2}')"
echo "user:  ${ADDR_USER}"
echo "other: ${ADDR_OTHER}"

echo "== Genesis: 4 validator ter-stake, supply tepat 1 miliar ZEL =="
python3 - "${WORK}" "${ADDR_USER}" <<'PY'
import json, subprocess, sys
work, user = sys.argv[1], sys.argv[2]
validators, allocations = [], []
for i in range(1, 5):
    out = subprocess.check_output(
        ["./target/debug/zeles", "key", "show", f"{work}/v{i}.sk"], text=True
    )
    fields = dict(line.split(": ", 1) for line in out.strip().splitlines())
    validators.append({
        "address": fields["Alamat"],
        "public_key": fields["Public key"],
        "stake": str(5_000_000 * 10**9),
    })
    allocations.append({
        "address": fields["Alamat"],
        "amount": str(10_000_000 * 10**9),
    })
allocations.append({
    "address": user,
    "amount": str((1_000_000_000 - 40_000_000) * 10**9),
})
genesis = {
    "chain_id": "zeles-testnet-1",
    "allocations": allocations,
    "validators": validators,
    "params": {
        "unbonding_secs": 2,
        "fee_reward_bps": 8000,
        "double_sign_slash_bps": 500,
        "downtime_jail_threshold": 10,
    },
}
with open(f"{work}/genesis.json", "w") as handle:
    json.dump(genesis, handle, indent=2)
print("genesis.json tertulis")
PY
for i in 1 2 3 4; do
  ./target/debug/zeles-node init --data-dir "${WORK}/data${i}" \
    --genesis "${WORK}/genesis.json" >/dev/null
done

echo "== Start 4 validator =="
for i in 1 2 3 4; do start_validator "${i}"; done
for i in 1 2 3 4; do wait_height_at_least "${i}" 2; done

echo "== Danai other 100 ZEL untuk fee =="
./target/debug/zeles transfer --key "${WORK}/user.sk" --to "${ADDR_OTHER}" \
  --amount 100 --fee 0.01 --rpc "$(rpc 1)"

echo "== Deploy counter (initial 41) lewat node 2 =="
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${COUNTER_WASM}" --init-args '{"initial":41}' --rpc "$(rpc 2)")"
echo "${DEPLOY_OUT}"
COUNTER="$(contract_address_of "${DEPLOY_OUT}")"
echo "counter contract: ${COUNTER}"

echo "== Increment dari user dan other =="
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${COUNTER}" \
  --method increment --args '{"by":1}' --rpc "$(rpc 1)" | grep -E "status|return|gas_used"
./target/debug/zeles call --key "${WORK}/other.sk" --contract "${COUNTER}" \
  --method increment --args '{"by":1}' --rpc "$(rpc 3)" | grep -E "status|return|gas_used"
./target/debug/zeles view --contract "${COUNTER}" --method get --rpc "$(rpc 3)" \
  | python3 -c '
import json, sys
data = json.load(sys.stdin)
print("counter value:", data["return_json"]["value"])
assert data["return_json"]["value"] == 43
'

echo "== Deploy token ZRC-20 dan transfer =="
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${TOKEN_WASM}" \
  --init-args '{"name":"ZELES Test Token","symbol":"ZTT","decimals":9,"total_supply":"1000000"}' \
  --rpc "$(rpc 1)")"
echo "${DEPLOY_OUT}" | grep -E "status|contract_address|return|gas_used"
TOKEN="$(contract_address_of "${DEPLOY_OUT}")"
echo "token contract: ${TOKEN}"
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${TOKEN}" \
  --method transfer --args "{\"to\":\"${ADDR_OTHER}\",\"amount\":\"250000\"}" \
  --rpc "$(rpc 2)" | grep -E "status|return|event"
./target/debug/zeles view --contract "${TOKEN}" --method balance_of \
  --args "{\"address\":\"${ADDR_OTHER}\"}" --rpc "$(rpc 2)" | python3 -c '
import json, sys
data = json.load(sys.stdin)
print("saldo token other:", data["return_json"]["balance"])
assert data["return_json"]["balance"] == "250000"
'
./target/debug/zeles view --contract "${TOKEN}" --method balance_of \
  --args "{\"address\":\"${ADDR_USER}\"}" --rpc "$(rpc 2)" | python3 -c '
import json, sys
data = json.load(sys.stdin)
print("saldo token user:", data["return_json"]["balance"])
assert data["return_json"]["balance"] == "750000"
'

echo "== Escrow: deposit 5 ZEL, release ke other =="
OTHER_BEFORE="$(curl -fsS "$(rpc 1)/balance/${ADDR_OTHER}" | python3 -c 'import json,sys; print(json.load(sys.stdin)["balance_base_units"])')"
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${ESCROW_WASM}" --init-args "{\"beneficiary\":\"${ADDR_OTHER}\"}" \
  --attached 5 --rpc "$(rpc 1)")"
echo "${DEPLOY_OUT}" | grep -E "status|contract_address|return|event"
ESCROW="$(contract_address_of "${DEPLOY_OUT}")"
echo "escrow contract: ${ESCROW}"
./target/debug/zeles view --contract "${ESCROW}" --method status --rpc "$(rpc 1)" \
  | python3 -c '
import json, sys
data = json.load(sys.stdin)
print("escrow status:", data["return_json"])
assert data["return_json"]["balance_base_units"] == str(5 * 10**9)
assert data["return_json"]["released"] is False
'
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${ESCROW}" \
  --method release --rpc "$(rpc 4)" | grep -E "status|return|event"
OTHER_AFTER="$(curl -fsS "$(rpc 4)/balance/${ADDR_OTHER}" | python3 -c 'import json,sys; print(json.load(sys.stdin)["balance_base_units"])')"
python3 -c "
before, after = int('${OTHER_BEFORE}'), int('${OTHER_AFTER}')
print('saldo other bertambah', (after - before) / 10**9, 'ZEL dari escrow')
assert after - before == 5 * 10**9
"

echo "== Call out-of-gas harus gagal rapi, counter tidak berubah =="
if ./target/debug/zeles call --key "${WORK}/user.sk" --contract "${COUNTER}" \
    --method increment --args '{"by":100}' --gas 1000 --rpc "$(rpc 1)"; then
  echo "call out-of-gas seharusnya gagal" >&2
  exit 1
fi
./target/debug/zeles view --contract "${COUNTER}" --method get --rpc "$(rpc 1)" \
  | python3 -c '
import json, sys
data = json.load(sys.stdin)
print("counter setelah out-of-gas:", data["return_json"]["value"])
assert data["return_json"]["value"] == 43
'

echo "== Modul invalid ditolak saat deploy =="
printf 'bukan wasm' > "${WORK}/bad.wasm"
if ./target/debug/zeles deploy --key "${WORK}/user.sk" \
    --wasm "${WORK}/bad.wasm" --rpc "$(rpc 1)"; then
  echo "deploy modul invalid seharusnya ditolak" >&2
  exit 1
fi
echo "modul invalid ditolak"

echo "== Info contract counter =="
./target/debug/zeles contract "${COUNTER}" --rpc "$(rpc 1)"

echo "== Restart validator 4, state contract tetap ada =="
kill "${PIDS[3]}"
wait "${PIDS[3]}" 2>/dev/null || true
sleep 1
CATCHUP_TARGET="$(height_of 1)"
start_validator 4
wait_height_at_least 4 "${CATCHUP_TARGET}"
./target/debug/zeles view --contract "${COUNTER}" --method get --rpc "$(rpc 4)" \
  | python3 -c '
import json, sys
data = json.load(sys.stdin)
print("counter di validator 4 setelah restart:", data["return_json"]["value"])
assert data["return_json"]["value"] == 43
'

echo "== Full node baru sync, state contract ikut =="
./target/debug/zeles-node init --data-dir "${WORK}/data5" \
  --genesis "${WORK}/genesis.json" >/dev/null
./target/debug/zeles-node run --data-dir "${WORK}/data5" \
  --listen "127.0.0.1:$((RPC_BASE + 5))" \
  --p2p-listen "$(p2p 5)" --peers "$(p2p 1),$(p2p 2)" --node-key "${WORK}/full.sk" \
  --block-time-ms 700 --round-timeout-ms 5000 \
  >"${WORK}/node5.log" 2>&1 &
PIDS+=($!)
wait_health 5
SYNC_TARGET="$(height_of 1)"
wait_height_at_least 5 "${SYNC_TARGET}"
./target/debug/zeles view --contract "${TOKEN}" --method balance_of \
  --args "{\"address\":\"${ADDR_OTHER}\"}" --rpc "$(rpc 5)" | python3 -c '
import json, sys
data = json.load(sys.stdin)
print("saldo token other di full node baru:", data["return_json"]["balance"])
assert data["return_json"]["balance"] == "250000"
'
for i in 1 2 3 4 5; do
  echo "node ${i} height $(height_of "${i}")"
done

echo "DEMO FASE 3 LULUS"
