# ZELES Faucet contract

On-chain Testnet faucet: the contract holds native ZEL and pays a fixed
amount to the caller, at most once per cooldown period per address.
Cooldown eligibility is enforced by the contract itself
(`last_claim[address]` is recorded before payout), not by a server.

- Claim amount: 10 ZEL (init arg `claim_amount`, base units)
- Cooldown: 60 blocks (init arg `cooldown_blocks`) — about 60 seconds
  at the current 1-second Testnet block time. ZELES contracts see block
  height, not wall-clock time, so the cooldown is in blocks.
- Parameters are immutable after deployment.
- Funding: attach ZEL to the deploy transaction, call `fund` with
  attached ZEL, or transfer ZEL to the contract address.
- `withdraw` is owner-only (deployer) for reclaiming an over-funded
  faucet. The owner cannot change the amount/cooldown or block claims.

## Methods

| Method | Kind | Args | Result |
| --- | --- | --- | --- |
| `claim` | call | — | status JSON for the caller |
| `status` | view | `{"address": "zel..."}` (optional) | balance, claim amount, cooldown, block height, totals, and per-address `last_claim_height` / `next_claim_height` / `remaining_blocks` / `can_claim` |
| `can_claim` | view | `{"address": "zel..."}` | `can_claim`, `remaining_blocks` |
| `last_claim` | view | `{"address": "zel..."}` | `last_claim_height` (0 = never) |
| `next_claim_height` | view | `{"address": "zel..."}` | next height the address may claim (0 = now) |
| `claim_amount` / `cooldown_blocks` | view | — | configured values |
| `fund` | call, attached ZEL | — | status JSON |
| `withdraw` | call, owner only | `{"amount": "...", "to": "zel..."}` | status JSON |

A claim inside the cooldown reverts with
`Cooldown active: this address can claim again in N blocks.`

## The zero-balance fee problem

A brand-new wallet holds 0 ZEL, so it cannot pay the claim
transaction's fee upfront (the chain checks `attached + max fee`
against the sender balance before execution). ZELES solves this
without a consensus change: the faucet service acts as a fee relayer
only — `POST /api/claim-fee` sends the address a tiny amount of fee
dust (0.01 ZEL, rate-limited per address/IP, and only when the
contract view says the address can claim and its balance is below the
dust amount). The wallet then signs and submits the `claim`
transaction itself. The server cannot grant or deny a claim; the
contract decides. A wallet that already holds enough ZEL for the fee
claims directly with no server involved.

## Build & deploy

```bash
cargo build --target wasm32-unknown-unknown --release \
  --manifest-path examples/faucet/Cargo.toml
cargo test --manifest-path examples/faucet/Cargo.toml

# Deploy + fund + record the address in swap-config.json (idempotent):
ZELES_RPC=http://127.0.0.1:26657 \
FAUCET_KEY_FILE=<faucet .sk> \
SWAP_CONFIG_OUT=swap-config.json \
node scripts/deploy-faucet.mjs
```
