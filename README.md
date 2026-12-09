# DuckChess (Rust)

Trợ lý phân tích cờ vua thời gian thực viết lại bằng Rust từ bản Python/PySide6 gốc —
một binary duy nhất cho Windows, không cần Python runtime, làm việc offline với engine dự phòng thuần Rust khi không có Stockfish.

## Tính năng

- **Theo dõi trực tiếp**: chụp màn hình (`xcap`), tự định vị bàn cờ, nhận diện quân bằng
  chữ ký local-contrast (port `TemplateRecognizer`), lọc khung hình ổn định, tiến trạng thái
  ván bằng nước hợp lệ (reconcile theo bố trí quân / theo ô có quân), gợi ý nước của engine,
  thanh đánh giá, mũi tên nước tốt nhất, âm thanh nước đi.
- **Chơi từ ảnh chụp**: kéo-thả ảnh vào cửa sổ, Ctrl+V (clipboard), hoặc nhập đường dẫn ảnh;
  nhận diện → đồng bộ vào ván → đi cờ trực tiếp trên bàn cờ cảm ứng chuột.
- **Học & Chiến thuật**: 46 bài tập chiến thuật kèm giải thích tiếng Việt từng nước, gợi ý, xem nước đúng.
- **Engine**: Stockfish qua UCI nếu tìm thấy (mặc định thư mục `tools/stockfish/` cạnh exe,
  biến môi trường `STOCKFISH_EXECUTABLE`, hoặc PATH), nếu không dùng engine dự phòng
  negamax alpha-beta + quiescence + piece-square table thuần Rust. Trong panel gợi ý có
  nút **Tải Stockfish** (tải bản Windows chính thức vào `%LOCALAPPDATA%\DuckChess\stockfish\`
  và dùng ngay) và nút **Xóa Stockfish đã tải** để gỡ bản đó cho gọn.
- **Sách khai cuộc**: 25 mục Trắng / 22 mục Đen, chèn nước sách lên đầu gợi ý.
- **Hiệu chỉnh (calibration)**: học template bộ quân từ ảnh thế cờ đã biết FEN, lưu tại
  `%LOCALAPPDATA%\DuckChess\calibration.json`.
- **Cập nhật** từ GitHub Releases (kênh `duckconvitt/duckchess`).
- **Web API** (binary riêng `duckchess-server`, axum): `/api/health`, `/api/status`,
  `/api/analyze`, `/api/game/reset`, `/api/game/move`, `/api/game/pgn`, `/api/calibration`,
  `/api/capture/frame`, `/api/capture/monitors`, `/api/capture/local/start|stop`, `/ws`.

## Cách build & chạy

Yêu cầu: Rust toolchain ổn định (edition 2021).

```powershell
cargo build --release
.\target\release\duckchess.exe          # giao diện desktop
.\target\release\duckchess-server.exe   # web API tại http://127.0.0.1:8000
```

Tuỳ chọn Stockfish: đặt `stockfish.exe` vào thư mục `tools\stockfish\` cạnh file exe,
hoặc đặt biến môi trường:

```powershell
$env:STOCKFISH_EXECUTABLE = "C:\duong\dan\stockfish.exe"
$env:CHESSAI_PORT = "8000"
```

## Cấu hình (`CHESSAI_*` / file `.env`)

| Biến | Mặc định | Ý nghĩa |
|---|---|---|
| `CHESSAI_HOST` / `CHESSAI_PORT` | `127.0.0.1` / `8000` | Địa chỉ server web |
| `CHESSAI_STOCKFISH_THREADS` | `2` | Số luồng Stockfish |
| `CHESSAI_STOCKFISH_HASH_MB` | `256` | Bộ nhớ hash Stockfish |
| `CHESSAI_DEFAULT_MOVETIME_MS` | `180` | Thời gian nghĩ mặc định (ms) |
| `CHESSAI_DEFAULT_MULTIPV` | `4` | Số đường phân tích mặc định |
| `CHESSAI_STABLE_FRAMES` | `2` | Số khung ổn định liên tiếp trước khi nhận diện |
| `CHESSAI_STABLE_THRESHOLD` | `1.8` | Ngưỡng ổn định khung hình |
| `CHESSAI_MIN_RECOGNITION_CONFIDENCE` | `0.65` | Tin cậy nhận diện tối thiểu |
| `CHESSAI_UPDATE_REPO` | `duckconvitt/duckchess` | Kho GitHub cho updater |
| `CHESSAI_UPDATE_CHECK_ENABLED` | `true` | Bật/tắt kiểm tra bản mới |

Thư mục dữ liệu (calibration) mặc định `%LOCALAPPDATA%\DuckChess`, ghi đè bằng `DUCKCHESS_DATA_DIR`.

## Cách dùng nhanh

1. Mở trang cờ (Lichess/Chess.com...) ở thế xuất phát, mở DuckChess → tab **Theo dõi trực tiếp**.
2. Chọn màn hình + vùng chụp ôm bàn cờ → **Bắt đầu theo dõi**.
3. Bấm **Hiệu chỉnh thế xuất phát** (lần đầu) để học bộ quân.
4. Đi tiếp trên trang cờ như bình thường — gợi ý nước và đánh giá hiện ở panel phải.
   Bạn cũng có thể nhấp chuột đi trực tiếp trên bàn trong app.

## Cấu trúc mã nguồn

- `src/lib.rs` — thư viện lõi: `game` (luật + reconcile), `engine` (Stockfish UCI + facade),
  `builtin_engine`, `vision` (định vị + nhận diện + hiệu chỉnh), `capture` (xcap/clipboard),
  `openings`, `tactics`, `sounds`, `updater`, `config`.
- `src/bin/duckchess.rs` — GUI egui (3 tab).
- `src/bin/duckchess-server.rs` — web API axum + WebSocket.
- `assets/` — dữ liệu nhúng lúc biên dịch: `puzzles.json` (46 bài), `openings.json`,
  `glyph_templates.json` (template quân dự phòng). Tái sinh bằng `python _extract.py`.

## Ghi chú

- Nhận diện hiệu quả nhất sau khi hiệu chỉnh với đúng bộ quân + màu bàn đang dùng;
  đổi theme cờ trên trang web nên hiệu chỉnh lại.
- Dữ liệu thật của bản gốc: 46 puzzle (không phải 100 như README cũ quảng cáo) và
  9 nhóm chiến thuật; bản Rust port đúng dữ liệu này.
