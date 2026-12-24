# Contoh: hello-counter

Counter Rust pertama ZELES, dikompilasi ke WASM dan dijalankan runtime
Fase 3. Init args `{"initial":41}`, method `increment` (`{"by":1}`),
`get`/`value` (view), dan `reset` (hanya deployer).

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown \
  --manifest-path examples/hello-counter/Cargo.toml
zeles deploy --key a.sk \
  --wasm examples/hello-counter/target/wasm32-unknown-unknown/release/hello_counter.wasm \
  --init-args '{"initial":41}'
```

Lihat `docs/contracts.md` dan `scripts/demo-phase3.sh`.
