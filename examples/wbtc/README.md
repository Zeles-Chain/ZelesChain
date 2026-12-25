# WBTC — Wrapped BTC (ZELES Testnet)

WBTC on ZELES Testnet is a plain ZRC-20 token (8 decimals) deployed from
`examples/zrc20-token` with init args
`{"name":"Wrapped BTC","symbol":"WBTC","decimals":8,"total_supply":"..."}`.
The initial supply goes to the deployer (genesis account), which seeds the
WBTC/ZUSD pool and holds the remainder for the small circle. It is a
testnet token for swap testing, not a bridge claim on real BTC.
