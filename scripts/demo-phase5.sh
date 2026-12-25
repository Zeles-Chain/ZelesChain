#!/usr/bin/env bash
# Demo end-to-end Fase 5 ZELES CHAIN di 4 validator lokal:
# - P2P terautentikasi ML-DSA + terenkripsi sesi (peer tak dikenal ditolak)
# - AMM swap ZEL ⇄ ZUSD (cross-contract call, approve + transfer_from)
# - add/remove liquidity, slippage ditolak, quote
# - WZEL wrap/unwrap 1:1 (invariant cadangan == supply), WBTC, pool
#   token-token WZEL/ZUSD dan WBTC/ZUSD dalam (price impact kecil)
# - NFT ZRC-721 mint + transfer
# - restart validator dan full node baru sync dengan state pool utuh
# Kunci dan data demo hanya di direktori temp.
set -euo pipefail

cd "$(dirname "$0")/.."
RPC_BASE="${ZELES_DEMO5_RPC_BASE:-32657}"
P2P_BASE="${ZELES_DEMO5_P2P_BASE:-33656}"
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

view_json() {
  # view_json <rpc-index> <contract> <method> <args-json>
  ./target/debug/zeles view --contract "$2" --method "$3" --args "$4" \
    --rpc "$(rpc "$1")"
}

echo "== Build node, CLI, dan contoh contract Rust ke WASM =="
cargo build -p zeles-node -p zeles-cli
for example in zrc20-token amm-swap zrc721-nft wzel; do
  cargo build --release --target wasm32-unknown-unknown \
    --manifest-path "examples/${example}/Cargo.toml"
done
TOKEN_WASM="examples/zrc20-token/target/wasm32-unknown-unknown/release/zrc20_token.wasm"
AMM_WASM="examples/amm-swap/target/wasm32-unknown-unknown/release/amm_swap.wasm"
NFT_WASM="examples/zrc721-nft/target/wasm32-unknown-unknown/release/zrc721_nft.wasm"
WZEL_WASM="examples/wzel/target/wasm32-unknown-unknown/release/wzel.wasm"
ls -l "${TOKEN_WASM}" "${AMM_WASM}" "${NFT_WASM}" "${WZEL_WASM}"

echo "== Buat kunci validator dan pengguna =="
for i in 1 2 3 4; do
  ./target/debug/zeles key new "${WORK}/v${i}.sk" >/dev/null
done
ADDR_USER="$(./target/debug/zeles key new "${WORK}/user.sk" | awk '/^Alamat:/ {print $2}')"
ADDR_OTHER="$(./target/debug/zeles key new "${WORK}/other.sk" | awk '/^Alamat:/ {print $2}')"
ADDR_FULL="$(./target/debug/zeles key new "${WORK}/full.sk" | awk '/^Alamat:/ {print $2}')"
./target/debug/zeles key new "${WORK}/evil.sk" >/dev/null
echo "user: ${ADDR_USER}"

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
for i in 1 2 3 4 5 6; do
  ./target/debug/zeles-node init --data-dir "${WORK}/data${i}" \
    --genesis "${WORK}/genesis.json" >/dev/null
done

echo "== Start 4 validator (P2P terautentikasi + terenkripsi) =="
for i in 1 2 3 4; do start_validator "${i}"; done
for i in 1 2 3 4; do wait_height_at_least "${i}" 2; done

echo "== Peer tak dikenal harus ditolak allowlist =="
./target/debug/zeles-node run --data-dir "${WORK}/data6" \
  --listen "127.0.0.1:$((RPC_BASE + 6))" \
  --p2p-listen "$(p2p 6)" --peers "$(p2p 1),$(p2p 2)" \
  --node-key "${WORK}/evil.sk" \
  --block-time-ms 700 --round-timeout-ms 5000 \
  >"${WORK}/node6.log" 2>&1 &
EVIL_PID=$!
PIDS+=($EVIL_PID)
wait_health 6
sleep 3
EVIL_HEIGHT="$(height_of 6)"
CHAIN_HEIGHT="$(height_of 1)"
echo "height peer tak dikenal ${EVIL_HEIGHT}, chain ${CHAIN_HEIGHT}"
if [[ "${EVIL_HEIGHT}" -ge "${CHAIN_HEIGHT}" && "${CHAIN_HEIGHT}" -gt 2 ]]; then
  echo "peer tak dikenal ikut sync; allowlist gagal" >&2
  exit 1
fi
grep -c "allowlist" "${WORK}/node1.log" || grep -c "allowlist" "${WORK}/node2.log" || {
  echo "log validator tidak menunjukkan penolakan allowlist" >&2
  tail -5 "${WORK}/node1.log" "${WORK}/node2.log" >&2
  exit 1
}
kill "${EVIL_PID}" 2>/dev/null || true
wait "${EVIL_PID}" 2>/dev/null || true
echo "peer tak dikenal ditolak dan tidak sync"

echo "== Danai other 100 ZEL =="
./target/debug/zeles transfer --key "${WORK}/user.sk" --to "${ADDR_OTHER}" \
  --amount 100 --fee 0.01 --rpc "$(rpc 1)" >/dev/null

echo "== Deploy ZUSD dan AMM =="
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${TOKEN_WASM}" --gas 5000000 \
  --init-args '{"name":"ZELES USD","symbol":"ZUSD","decimals":9,"total_supply":"1000000000000000"}' \
  --rpc "$(rpc 1)")"
TOKEN="$(contract_address_of "${DEPLOY_OUT}")"
echo "ZUSD: ${TOKEN}"
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${AMM_WASM}" --gas 5000000 \
  --init-args "{\"token\":\"${TOKEN}\"}" \
  --rpc "$(rpc 2)")"
AMM="$(contract_address_of "${DEPLOY_OUT}")"
echo "AMM: ${AMM}"

echo "== Approve + likuiditas awal 1000 ZEL / 1000 ZUSD =="
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${TOKEN}" \
  --method approve --gas 2000000 \
  --args "{\"spender\":\"${AMM}\",\"amount\":\"1000000000000\"}" \
  --rpc "$(rpc 1)" | grep -E "status|return"
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${AMM}" \
  --method add_liquidity --gas 5000000 --attached 1000 \
  --args '{"token_amount":"1000000000000","min_lp":"0"}' \
  --rpc "$(rpc 3)" | grep -E "status|return|event"
view_json 1 "${AMM}" pool_info '{}' | python3 -c '
import json, sys
info = json.load(sys.stdin)["return_json"]
print("pool:", info)
assert info["reserve_zel"] == "1000000000000", info
assert info["reserve_token"] == "1000000000000", info
assert int(info["total_lp"]) == 1000000000000, info
'

echo "== Quote dan swap 10 ZEL -> ZUSD (dari other) =="
view_json 2 "${AMM}" quote_zel_in '{"amount":"10000000000"}' | python3 -c '
import json, sys
quote = json.load(sys.stdin)["return_json"]
print("quote 10 ZEL ->", quote["amount_out"], "base ZUSD")
assert 9_800_000_000 < int(quote["amount_out"]) < 10_000_000_000
'
./target/debug/zeles call --key "${WORK}/other.sk" --contract "${AMM}" \
  --method swap_zel_for_token --gas 5000000 --attached 10 \
  --args '{"min_out":"9800000000"}' \
  --rpc "$(rpc 2)" | grep -E "status|return|event"
view_json 3 "${TOKEN}" balance_of "{\"address\":\"${ADDR_OTHER}\"}" | python3 -c '
import json, sys
balance = int(json.load(sys.stdin)["return_json"]["balance"])
print("saldo ZUSD other (base):", balance)
assert 9_800_000_000 < balance < 10_000_000_000
'

echo "== Swap balik 5 ZUSD -> ZEL (approve dulu) =="
./target/debug/zeles call --key "${WORK}/other.sk" --contract "${TOKEN}" \
  --method approve --gas 2000000 \
  --args "{\"spender\":\"${AMM}\",\"amount\":\"5000000000\"}" \
  --rpc "$(rpc 1)" | grep -E "status|return"
./target/debug/zeles call --key "${WORK}/other.sk" --contract "${AMM}" \
  --method swap_token_for_zel --gas 5000000 \
  --args '{"token_amount":"5000000000","min_out":"4000000000"}' \
  --rpc "$(rpc 4)" | grep -E "status|return|event"

echo "== Slippage: min_out mustahil harus revert =="
if ./target/debug/zeles call --key "${WORK}/other.sk" --contract "${AMM}" \
  --method swap_zel_for_token --gas 5000000 --attached 1 \
  --args '{"min_out":"999000000000"}' \
  --rpc "$(rpc 1)" >"${WORK}/slippage.out" 2>&1; then
  echo "swap slippage mustahil seharusnya gagal" >&2
  cat "${WORK}/slippage.out" >&2
  exit 1
fi
grep -ci "slippage\|gagal" "${WORK}/slippage.out"
echo "swap dengan min_out mustahil ditolak"

echo "== Tarik sebagian likuiditas =="
LP_BALANCE="$(view_json 1 "${AMM}" lp_balance "{\"address\":\"${ADDR_USER}\"}" | python3 -c 'import json,sys; print(json.load(sys.stdin)["return_json"]["lp_balance"])')"
echo "LP user: ${LP_BALANCE}"
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${AMM}" \
  --method remove_liquidity --gas 5000000 \
  --args '{"lp_amount":"100000000000","min_zel":"0","min_token":"0"}' \
  --rpc "$(rpc 2)" | grep -E "status|return|event"

echo "== WZEL: deploy, wrap 600.000 ZEL, invariant cadangan == supply =="
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${WZEL_WASM}" --gas 5000000 \
  --init-args '{"name":"Wrapped ZEL","symbol":"WZEL"}' \
  --rpc "$(rpc 1)")"
WZEL="$(contract_address_of "${DEPLOY_OUT}")"
echo "WZEL: ${WZEL}"
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${WZEL}" \
  --method deposit --gas 2000000 --attached 600000 \
  --args '{}' --rpc "$(rpc 1)" | grep -E "status|return"
view_json 2 "${WZEL}" reserve '{}' | python3 -c '
import json, sys
info = json.load(sys.stdin)["return_json"]
print("cadangan WZEL:", info)
assert info["reserve_zel"] == info["total_supply"] == "600000000000000", info
'

echo "== WBTC + pool token-token dalam WZEL/ZUSD dan WBTC/ZUSD =="
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${TOKEN_WASM}" --gas 5000000 \
  --init-args '{"name":"Wrapped BTC","symbol":"WBTC","decimals":8,"total_supply":"2100000000000"}' \
  --rpc "$(rpc 1)")"
WBTC="$(contract_address_of "${DEPLOY_OUT}")"
echo "WBTC: ${WBTC}"
# ZUSD demo hanya 1.000.000 supply; pool dalam memakai 400rb + 400rb.
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${AMM_WASM}" --gas 5000000 \
  --init-args "{\"token_a\":\"${WZEL}\",\"token_b\":\"${TOKEN}\"}" \
  --rpc "$(rpc 2)")"
AMM_WZEL="$(contract_address_of "${DEPLOY_OUT}")"
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${AMM_WASM}" --gas 5000000 \
  --init-args "{\"token_a\":\"${WBTC}\",\"token_b\":\"${TOKEN}\"}" \
  --rpc "$(rpc 3)")"
AMM_WBTC="$(contract_address_of "${DEPLOY_OUT}")"
echo "AMM WZEL/ZUSD: ${AMM_WZEL}  AMM WBTC/ZUSD: ${AMM_WBTC}"
for spec in "${WZEL} ${AMM_WZEL} 500000000000000" "${TOKEN} ${AMM_WZEL} 400000000000000" \
            "${WBTC} ${AMM_WBTC} 1000000000" "${TOKEN} ${AMM_WBTC} 400000000000000"; do
  set -- $spec
  ./target/debug/zeles call --key "${WORK}/user.sk" --contract "$1" \
    --method approve --gas 2000000 \
    --args "{\"spender\":\"$2\",\"amount\":\"$3\"}" \
    --rpc "$(rpc 1)" >/dev/null
done
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${AMM_WZEL}" \
  --method add_liquidity_tokens --gas 5000000 \
  --args '{"amount_a":"500000000000000","amount_b":"400000000000000","min_lp":"0"}' \
  --rpc "$(rpc 1)" | grep -E "status|return"
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${AMM_WBTC}" \
  --method add_liquidity_tokens --gas 5000000 \
  --args '{"amount_a":"1000000000","amount_b":"400000000000000","min_lp":"0"}' \
  --rpc "$(rpc 2)" | grep -E "status|return"
view_json 1 "${AMM_WBTC}" quote_b_in '{"amount":"1000000000000"}' | python3 -c '
import json, sys
out = int(json.load(sys.stdin)["return_json"]["amount_out"])
print("quote 1.000 ZUSD ->", out, "base WBTC")
# Spot 1.000 ZUSD = 0,025 WBTC pada pool 10/400.000; fee 0,3% +
# price impact kecil: hasil di atas 99,2% dari spot.
assert 2_480_000 < out <= 2_500_000, out
'

echo "== Swap token-token: 100 WZEL -> ZUSD, lalu unwrap sisa WZEL =="
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${WZEL}" \
  --method approve --gas 2000000 \
  --args "{\"spender\":\"${AMM_WZEL}\",\"amount\":\"100000000000\"}" \
  --rpc "$(rpc 1)" >/dev/null
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${AMM_WZEL}" \
  --method swap_a_for_b --gas 5000000 \
  --args '{"amount":"100000000000","min_out":"0"}' \
  --rpc "$(rpc 3)" | grep -E "status|return|event"
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${WZEL}" \
  --method withdraw --gas 2000000 \
  --args '{"amount":"50000000000000"}' \
  --rpc "$(rpc 4)" | grep -E "status|return"
view_json 1 "${WZEL}" reserve '{}' | python3 -c '
import json, sys
info = json.load(sys.stdin)["return_json"]
print("cadangan WZEL setelah swap+unwrap:", info)
assert info["reserve_zel"] == info["total_supply"], info
'

echo "== NFT ZRC-721 mint + transfer =="
DEPLOY_OUT="$(./target/debug/zeles deploy --key "${WORK}/user.sk" \
  --wasm "${NFT_WASM}" --gas 5000000 \
  --init-args '{"name":"ZELES Art","symbol":"ZART"}' \
  --rpc "$(rpc 1)")"
NFT="$(contract_address_of "${DEPLOY_OUT}")"
echo "NFT: ${NFT}"
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${NFT}" \
  --method mint --gas 2000000 \
  --args "{\"to\":\"${ADDR_USER}\",\"token_id\":\"1\",\"uri\":\"zeles://art/1\"}" \
  --rpc "$(rpc 1)" | grep -E "status|return|event"
./target/debug/zeles call --key "${WORK}/user.sk" --contract "${NFT}" \
  --method transfer --gas 2000000 \
  --args "{\"to\":\"${ADDR_OTHER}\",\"token_id\":\"1\"}" \
  --rpc "$(rpc 2)" | grep -E "status|return|event"
view_json 3 "${NFT}" owner_of '{"token_id":"1"}' | python3 -c "
import json, sys
owner = json.load(sys.stdin)['return_json']['owner']
print('pemilik NFT 1:', owner)
assert owner == '${ADDR_OTHER}'
"

echo "== Restart validator 4, state pool tetap =="
kill "${PIDS[3]}"
wait "${PIDS[3]}" 2>/dev/null || true
sleep 1
CATCHUP_TARGET="$(height_of 1)"
start_validator 4
wait_height_at_least 4 "${CATCHUP_TARGET}"
view_json 4 "${AMM}" pool_info '{}' | python3 -c '
import json, sys
info = json.load(sys.stdin)["return_json"]
print("pool di validator 4 setelah restart:", info)
assert int(info["reserve_zel"]) > 0 and int(info["reserve_token"]) > 0
'

echo "== Full node baru (allowlist) sync, state pool ikut =="
./target/debug/zeles-node run --data-dir "${WORK}/data5" \
  --listen "127.0.0.1:$((RPC_BASE + 5))" \
  --p2p-listen "$(p2p 5)" --peers "$(p2p 1),$(p2p 2)" --node-key "${WORK}/full.sk" \
  --block-time-ms 700 --round-timeout-ms 5000 \
  >"${WORK}/node5.log" 2>&1 &
PIDS+=($!)
wait_health 5
SYNC_TARGET="$(height_of 1)"
wait_height_at_least 5 "${SYNC_TARGET}"
view_json 5 "${AMM}" pool_info '{}' | python3 -c '
import json, sys
info = json.load(sys.stdin)["return_json"]
print("pool di full node baru:", info)
assert int(info["reserve_zel"]) > 0
'
for i in 1 2 3 4 5; do
  echo "node ${i} height $(height_of "${i}")"
done

echo "DEMO FASE 5 LULUS"
