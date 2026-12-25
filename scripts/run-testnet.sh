#!/usr/bin/env bash
# Start the ZELES Testnet locally: validators, faucet, and frontend.
set -euo pipefail
cd "$(dirname "$0")/.."
exec bash scripts/devnet.sh "$@"
