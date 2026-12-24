# Contoh: token ZRC-20

Implementasi standar ZRC-20 ZELES: `transfer`, `balance_of`,
`total_supply`, `approve`, `allowance`, `transfer_from`, `metadata`,
event `Transfer`/`Approval`. Supply awal dicetak ke deployer saat init;
tidak ada mint setelah itu. Jumlah adalah string u128 base unit.

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/zrc20-token/Cargo.toml
zeles deploy --key a.sk \
  --wasm examples/zrc20-token/target/wasm32-unknown-unknown/release/zrc20_token.wasm \
  --init-args '{"name":"ZELES Test Token","symbol":"ZTT","decimals":9,"total_supply":"1000000"}'
```

Standar lengkap ada di `docs/contracts.md`.
