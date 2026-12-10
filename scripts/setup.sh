#!/usr/bin/env bash
# Cài Stockfish (Linux/macOS) và biên dịch bản release.
set -euo pipefail
command -v stockfish >/dev/null || echo "Hãy cài Stockfish (apt install stockfish / brew install stockfish) hoặc đặt CHESSAI_STOCKFISH_PATH."
cargo build --release
