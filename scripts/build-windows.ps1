# Biên dịch bản desktop + server cho Windows và gói cùng Stockfish trong dist\duckchess
$ErrorActionPreference = "Stop"
cargo build --release -p duckchess-desktop -p duckchess-server
New-Item -ItemType Directory -Force dist\duckchess | Out-Null
Copy-Item target\release\duckchess-desktop.exe dist\duckchess\duckchess.exe -Force
Copy-Item target\release\duckchess-server.exe dist\duckchess\ -Force
if (Test-Path tools\stockfish) { Copy-Item tools\stockfish dist\duckchess\tools\stockfish -Recurse -Force }
Copy-Item THIRD_PARTY_NOTICES.md dist\duckchess\ -Force
Write-Host "Xong: dist\duckchess\duckchess.exe"
