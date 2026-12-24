# Contoh: escrow

Escrow ZEL sederhana: deploy dengan attached ZEL dan init args
`{"beneficiary":"zel..."}` (`arbiter` opsional, default deployer).
Method `deposit`, `release` (arbiter ke beneficiary), `refund` (arbiter
ke depositor), dan `status` (view).

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/escrow/Cargo.toml
zeles deploy --key a.sk \
  --wasm examples/escrow/target/wasm32-unknown-unknown/release/escrow.wasm \
  --init-args '{"beneficiary":"zel..."}' --attached 5
```

Lihat `docs/contracts.md` dan `scripts/demo-phase3.sh`.
