#!/usr/bin/env bash
# Demo end-to-end Fase 2 ZELES CHAIN: consensus PoS BFT 4 validator lokal.
#
# Membuat 4 kunci validator + akun pengguna di direktori temp, genesis
# dengan validator ter-stake, menjalankan 4 node, membuktikan finality,
# chain tetap jalan dengan 1 validator mati, restart catch-up, sync node
# baru, delegate/reward/undelegate, dan slashing double-sign (TEST ONLY).
# Kunci dan data demo tidak pernah masuk repo.
set -euo pipefail

cd "$(dirname "$0")/.."
RPC_BASE="${ZELES_DEMO2_RPC_BASE:-28657}"
P2P_BASE="${ZELES_DEMO2_P2P_BASE:-29656}"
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
    --block-time-ms 700 --round-timeout-ms 1200 \
    >"${WORK}/node${index}.log" 2>&1 &
  PIDS+=($!)
  echo "validator ${index} pid $!"
  wait_health "${index}"
}

echo "== Build =="
cargo build -p zeles-node -p zeles-cli

echo "== Buat kunci validator dan pengguna =="
for i in 1 2 3 4; do
  ./target/debug/zeles key new "${WORK}/v${i}.sk" >/dev/null
  echo "validator ${i}: $(./target/debug/zeles key address "${WORK}/v${i}.sk")"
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
validators = []
allocations = []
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
print("genesis.json tertulis: 4 validator stake 5.000.000 ZEL")
PY

for i in 1 2 3 4; do
  ./target/debug/zeles-node init --data-dir "${WORK}/data${i}" \
    --genesis "${WORK}/genesis.json" >/dev/null
done
echo "4 data dir terinisialisasi"

echo "== Start 4 validator =="
for i in 1 2 3 4; do start_validator "${i}"; done
for i in 1 2 3 4; do wait_height_at_least "${i}" 2; done
./target/debug/zeles validators --rpc "$(rpc 1)"

echo "== Transfer user -> other lewat node 2, final di semua node =="
./target/debug/zeles transfer --key "${WORK}/user.sk" --to "${ADDR_OTHER}" \
  --amount 25 --fee 0.01 --rpc "$(rpc 2)"
TARGET="$(height_of 2)"
for i in 1 2 3 4; do
  wait_height_at_least "${i}" "${TARGET}"
  ./target/debug/zeles balance "${ADDR_OTHER}" --rpc "$(rpc "${i}")" \
    | grep -c "Saldo: 25 ZEL"
done
echo "saldo other 25 ZEL konsisten di 4 node"

echo "== Matikan validator 4, chain harus tetap final =="
kill "${PIDS[3]}"
wait "${PIDS[3]}" 2>/dev/null || true
sleep 1
./target/debug/zeles transfer --key "${WORK}/user.sk" --to "${ADDR_OTHER}" \
  --amount 5 --fee 0.01 --rpc "$(rpc 1)"
wait_height_at_least 3 "$(height_of 1)"
./target/debug/zeles balance "${ADDR_OTHER}" --rpc "$(rpc 3)" \
  | grep -c "Saldo: 30 ZEL"
echo "transfer final dengan 3 dari 4 validator (quorum 75% stake)"

echo "== Restart validator 4, harus catch-up =="
CATCHUP_TARGET="$(height_of 1)"
start_validator 4
wait_height_at_least 4 "${CATCHUP_TARGET}"
./target/debug/zeles balance "${ADDR_OTHER}" --rpc "$(rpc 4)" \
  | grep -c "Saldo: 30 ZEL"
echo "validator 4 catch-up dan saldo konsisten"

echo "== Node baru (full node) sync dari peer =="
./target/debug/zeles-node init --data-dir "${WORK}/data5" \
  --genesis "${WORK}/genesis.json" >/dev/null
./target/debug/zeles-node run --data-dir "${WORK}/data5" \
  --listen "127.0.0.1:$((RPC_BASE + 5))" \
  --p2p-listen "$(p2p 5)" --peers "$(p2p 1),$(p2p 2)" --node-key "${WORK}/full.sk" \
  --block-time-ms 700 --round-timeout-ms 1200 \
  >"${WORK}/node5.log" 2>&1 &
PIDS+=($!)
wait_health 5
SYNC_TARGET="$(height_of 1)"
wait_height_at_least 5 "${SYNC_TARGET}"
./target/debug/zeles balance "${ADDR_OTHER}" --rpc "$(rpc 5)" \
  | grep -c "Saldo: 30 ZEL"
echo "full node baru sync sampai height ${SYNC_TARGET}"

echo "== Delegate, reward, claim, undelegate =="
ADDR_V2="$(./target/debug/zeles key address "${WORK}/v2.sk")"
./target/debug/zeles delegate --key "${WORK}/user.sk" --validator "${ADDR_V2}" \
  --amount 1000 --fee 0.01 --rpc "$(rpc 1)"
./target/debug/zeles transfer --key "${WORK}/user.sk" --to "${ADDR_OTHER}" \
  --amount 1 --fee 1 --rpc "$(rpc 3)" >/dev/null
wait_height_at_least 1 "$(height_of 3)"
curl -fsS "$(rpc 1)/staking/${ADDR_USER}" | python3 -c '
import json, sys
info = json.load(sys.stdin)
print("pending reward delegator:", info["pending_reward_zel"], "ZEL")
assert int(info["pending_reward_base_units"]) > 0
assert info["delegations"][0]["amount"] == str(1000 * 10**9)
'
./target/debug/zeles claim-reward --key "${WORK}/user.sk" \
  --validator "${ADDR_V2}" --rpc "$(rpc 1)"
./target/debug/zeles undelegate --key "${WORK}/user.sk" --validator "${ADDR_V2}" \
  --amount 400 --rpc "$(rpc 1)"
echo "menunggu unbonding dev 2 detik..."
for _ in $(seq 1 50); do
  if curl -fsS "$(rpc 1)/staking/${ADDR_USER}" | python3 -c '
import json, sys
info = json.load(sys.stdin)
sys.exit(0 if not info["unbonding"] else 1)
'; then
    break
  fi
  sleep 0.3
done
curl -fsS "$(rpc 1)/staking/${ADDR_USER}" | python3 -c '
import json, sys
info = json.load(sys.stdin)
assert not info["unbonding"], info
assert info["delegations"][0]["amount"] == str(600 * 10**9), info
print("unbonding selesai, sisa delegasi 600 ZEL")
'

echo "== Double-sign validator 1 (TEST ONLY) harus kena slash + jail =="
ADDR_V1="$(./target/debug/zeles key address "${WORK}/v1.sk")"
./target/debug/zeles test-double-sign --key "${WORK}/v1.sk" --rpc "$(rpc 2)"
for _ in $(seq 1 100); do
  if curl -fsS "$(rpc 2)/validators" | python3 -c "
import json, sys
data = json.load(sys.stdin)
v = [x for x in data['validators'] if x['address'] == '${ADDR_V1}'][0]
sys.exit(0 if v['jailed'] and int(v['slashed_total_base_units']) > 0 else 1)
"; then
    break
  fi
  sleep 0.3
done
curl -fsS "$(rpc 2)/validators" | python3 -c "
import json, sys
data = json.load(sys.stdin)
v = [x for x in data['validators'] if x['address'] == '${ADDR_V1}'][0]
print('validator 1 jailed:', v['jailed'],
      'slashed base units:', v['slashed_total_base_units'],
      'stake tersisa:', v['total_stake_zel'], 'ZEL')
assert v['jailed'] and int(v['slashed_total_base_units']) > 0
"

echo "== Chain tetap final setelah slash (3 validator aktif) =="
FINAL_OUT="$(./target/debug/zeles transfer --key "${WORK}/user.sk" \
  --to "${ADDR_OTHER}" --amount 2 --fee 0.01 --rpc "$(rpc 2)")"
echo "${FINAL_OUT}"
FINAL_HEIGHT="$(echo "${FINAL_OUT}" | awk '/^height:/ {print $2}')"
wait_height_at_least 4 "${FINAL_HEIGHT}"
./target/debug/zeles balance "${ADDR_OTHER}" --rpc "$(rpc 4)" \
  | grep -c "Saldo: 33 ZEL"
for i in 1 2 3 4 5; do
  echo "node ${i} height $(height_of "${i}")"
done

echo "DEMO FASE 2 LULUS"
