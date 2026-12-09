# Chuyển DuckChess (Python/PySide6) → Rust — phương án đã chọn

## Problem
duckchess-main.zip là app Python: PySide6 desktop (3 tab: Live / Chơi từ ảnh / Chiến thuật 100 puzzle),
FastAPI+React web phụ trợ, OpenCV vision (nhận diện 64 ô + học theme), python-chess, Stockfish UCI,
MSS capture, sách khai cuộc 44, updater GitHub, sounds synth. Yêu cầu: chuyển sang Rust đầy đủ tính năng.

## Hypothesis / Approach đã chọn (single crate, 2 binary, tái dùng tối đa)
- **Chess core**: crate `shakmaty` (luật đầy đủ: FEN/SAN/legality/PGN thủ công) thay python-chess.
- **Engine**: UCI client tự viết (port service.py: MultiPV, elo clamp 1320–3190, brilliant/sacrifice
  classification port nguyên thuật toán) + **builtin engine fallback** (alpha-beta + PST) để app chạy
  được kể cả chưa cài Stockfish — bản Python không có fallback này.
- **GUI**: `eframe/egui` (1 binary, không cần Qt). Board vẽ bằng painter + glyph ♔ từ seguisym.ttf.
- **Vision**: thuần Rust bằng crate `image` (không dùng opencv crate vì cần LLVM/OpenCV native):
  locate_board bằng integral-image scoring ô bàn cờ 8×8; occupancy bằng Otsu trên điểm khác-nền;
  piece-id bằng template correlation (templates học từ calibration + glyph templates sinh từ
  seguisym.ttf bằng PIL lúc extract). Live ưu tiên đường occupancy + reconcile hợp lệ (đúng triết lý gốc).
- **Capture**: `xcap`. **Clipboard ảnh**: `arboard`. **Server**: `axum+tokio` port các route /api/* + /ws.
- **Data**: 100 puzzle + sách khai cuộc extract tự động từ tactics_data.py/openings.py → JSON nhúng
  (include_str!), không chép tay. Âm thanh: port synth WAV + PlaySoundW qua FFI winmm (không thêm crate).
- **GameState reconcile**: port trung thực state.py (piece-placement BFS theo lớp, occupancy BFS có
  highlight tiebreak + noise fallback, resync bảo thủ bỏ castling, correct_turn).

## Risks
- egui không có sẵn glyph cờ vua trong font mặc định → nạp seguisym.ttf/DejaVu lúc khởi động.
- Vision thuần Rust kém hơn OpenCV đã tinh chỉnh nhiều năm → giữ cơ chế học template + occupancy Otsu thích nghi.
- Compile eframe+axum+xcap nặng (vài phút) nhưng đổi lại 1 exe duy nhất.
