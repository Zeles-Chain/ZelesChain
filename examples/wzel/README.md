# WZEL — Wrapped ZEL

ZRC-20 token backed 1:1 by locked native ZEL.

- `deposit` — attach ZEL, receive the same amount of WZEL (9 decimals).
- `withdraw` — `{"amount":"<base units>"}` burns WZEL and returns ZEL 1:1.
- `reserve` — view of locked ZEL vs total WZEL supply; they stay equal.
- Standard ZRC-20 methods: `transfer`, `approve`, `transfer_from`,
  `balance_of`, `allowance`, `total_supply`, `metadata`.

Build: `cargo build --target wasm32-unknown-unknown --release`
