# Trạng thái chuyển đổi Python → Rust

Kiểm chứng: `cargo test --release -p duckchess-core` (44 test, pass) + chạy thử server với Stockfish 16 thật.

## Đã chuyển và đã kiểm chứng

| Module Python | Rust | Cách kiểm chứng |
|---|---|---|
| `game/state.py` (reconcile_piece_placement, reconcile_occupancy, resync, correct_turn, pgn) | `core/game.rs` | 6 test + chạy qua server |
| `engine/service.py` (UCI, MultiPV, Elo, huỷ phân tích) | `core/engine.rs` | test với Stockfish thật |
| Phân loại nước "thiên tài" / gợi ý | `core/quality.rs` | 9 test port nguyên từ `test_engine_quality.py` |
| `desktop/openings.py` (47 khai cuộc, sách khai cuộc, troll openings) | `core/openings.rs` | port `test_opening_book_legality.py` |
| `desktop/tactics_data.py` (46 đòn + 100 puzzle, `explain_tactic_move`) | `core/tactics.rs` | mọi lời giải đều hợp lệ + đúng bên đi |
| `desktop/updater.py` | `core/updater.rs` | 3 test |
| `vision/recognizer.py`: calibrate, recognize, occupancy, màu quân, hướng bàn, ngân hàng giao diện, save/load, repair vua bị chiếu | `core/vision.rs` + `imgops.rs` (Rust thuần, không cần OpenCV) | 4 test trên **ảnh fixture thật** (c3-knight, black-view, round-trip, từ chối FEN sai) |
| `capture/processor.py`, `realtime/*` | `core/processor.rs` | chạy qua server: calibrate → stabilizing → advanced → duplicate |
| `main.py` (FastAPI) | `duckchess-server` | gọi thử health/move/analyze/calibration/frame/pgn/ws |
| `desktop/pieces.py`, `play_tab.py`, `tactics_tab.py` (cơ bản) | `duckchess-desktop` | **biên dịch được, chưa chạy thử giao diện** (sandbox không có màn hình) |

## Đã thêm ở đợt 2 (đã kiểm chứng bằng test)

| Chức năng | Rust | Kiểm chứng |
|---|---|---|
| Tải / cài / xoá Stockfish (GitHub, đường dự phòng khi bị rate-limit, chặn path traversal) | `core/stockfish_install.rs`, nút trên thanh app, `/api/stockfish/*` | tải Stockfish sf_19 thật → phân tích → xoá |
| `locate_board`, `board_pattern_score` | `core/locate.rs` | ảnh toàn màn hình + vùng chọn rộng (ảnh thật) |
| `infer_highlighted_*`, `check_standard_start`, `looks_like_standard_start` | `core/highlight.rs` | ảnh thật, trùng kết quả pytest gốc |
| Vòng theo dõi: ổn định khung, tự hiệu chỉnh, ván mới, resync, sửa lượt theo ô tô sáng | `core/live.rs` | chuỗi ảnh thật (3 test) |
| Chụp màn hình (feature `capture`, crate `xcap`) | `core/capture.rs`, tab Theo dõi | **biên dịch được; chưa chạy thật (sandbox không có màn hình)** |

Tổng cộng 44 test pass: `cargo test --release -p duckchess-core`.

## CHƯA chuyển

1. `infer_opening_position`: tự hiệu chỉnh khi ván đã đi 1–4 nước đầu mà không cần FEN (hiện chỉ tự hiệu chỉnh ở thế khai cuộc chuẩn).
2. Realtime Elo, cửa sổ luôn nổi, cửa sổ "Đồng bộ", tự thu nhỏ cửa sổ khi đồng bộ.
3. Tab Chơi: premove, âm thanh nước đi, dán ảnh Ctrl+V, chọn quân phong cấp.
4. `/api/capture/local/*` trong server (trả 501; chức năng nằm trong app desktop).
5. Installer Inno Setup.
6. **Giao diện desktop và chụp màn hình chưa được chạy thử trên máy thật** — cần thử trên Windows.

## Khác biệt có chủ ý

- File hiệu chỉnh: JSON thay cho `.npz`.
- Hash khung hình trùng dùng `DefaultHasher` thay cho blake2b.
- API chụp màn hình cục bộ (`/api/capture/local/*`) trả 501 ở server; chức năng này thuộc ứng dụng desktop (chưa chuyển).
