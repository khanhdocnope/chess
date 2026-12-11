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

| Bỏ qua cửa sổ của chính app khi quét (che vùng cửa sổ + khung xem trước màn hình: xanh = bàn đang theo dõi, đỏ = vùng bị bỏ qua) | `core/live.rs` (`ExclRect`, `Preview`), tab Theo dõi | test bàn cờ mồi + chạy app thật trong Xvfb với 2 bàn cờ |
| Giao diện: theme tối, font DejaVu dự phòng cho tiếng Việt có dấu, sửa bố cục danh sách puzzle | `desktop/main.rs`, `tactics_tab.rs` | chạy app thật trong Xvfb và chụp ảnh 3 tab |

| Bảng cờ chỉ dẫn nổi (cửa sổ phụ luôn trên cùng: bàn cờ, mũi tên gợi ý, đánh giá, danh sách nước; tự bị loại khỏi vùng quét) | `desktop/float_board.rs` | chạy app thật trong Xvfb + openbox: cả hai cửa sổ đều hiện khung đỏ trong ảnh xem trước |

Tổng cộng 45 test pass: `cargo test --release -p duckchess-core`.

## CHƯA chuyển

1. `infer_opening_position`: tự hiệu chỉnh khi ván đã đi 1–4 nước đầu mà không cần FEN (hiện chỉ tự hiệu chỉnh ở thế khai cuộc chuẩn).
2. Realtime Elo, cửa sổ luôn nổi, cửa sổ "Đồng bộ", tự thu nhỏ cửa sổ khi đồng bộ.
3. Tab Chơi: premove, âm thanh nước đi, dán ảnh Ctrl+V, chọn quân phong cấp.
4. `/api/capture/local/*` trong server (trả 501; chức năng nằm trong app desktop).
5. Installer Inno Setup.
6. Giao diện đã chạy thử trong màn hình ảo Linux (Xvfb), **chưa thử trên Windows/macOS thật**. Việc tính vùng cửa sổ app theo DPI trên Windows và macOS chưa được kiểm chứng. Trên Wayland không lấy được vị trí cửa sổ nên app sẽ cảnh báo.

## Kiểm thử nhiều giao diện bàn cờ

`cargo run --release --example theme_check -- <thư mục theme>`: 11 giao diện tổng hợp (nâu Lichess, xanh Chess.com, xanh dương, tím, xám, tương phản cao, nền tối, vân gỗ nhiễu, 2 bộ quân màu khác, bộ quân bóng phẳng) × 6 phép thử (hiệu chỉnh, đọc 2 nước, đọc thế giữa ván, góc nhìn Đen, dò bàn trong ảnh màn hình 1920×1080, theo dõi trực tiếp tự hiệu chỉnh) = **66/66 đạt**.
Lưu ý: đây là ảnh tổng hợp từ cùng bộ SVG quân của dự án, **không thay thế** việc thử trên trang cờ thật (Chess.com, Lichess…) với bộ quân thật của từng trang.

### Giao diện thật do người dùng cung cấp (2 ảnh Chess.com)

`tests/user_themes.rs`: bộ quân giả tưởng nền xanh có vân nứt và bộ xanh dương – trắng. Cả hai: dò bàn, nhận ra thế khai cuộc, tự hiệu chỉnh (tin cậy 1.00), bám e2e4 e7e5 rồi d2d4 trên ảnh màn hình 1920×1080 nền tối và nền sáng, và đổi giao diện giữa chừng (phát hiện ván mới). **Hạn chế:** chỉ có thế khai cuộc thật; các thế sau nước đi được tạo bằng cách hoán đổi ô trong chính ảnh, nên chưa có ô tô sáng nước cuối và chưa có góc nhìn Đen thật của hai giao diện này.

## Cải tiến so với Python (khác biệt có chủ ý)

`locate_board` bản gốc có thể lệch đúng một hàng ô khi bàn cờ nằm trên nền trang sáng (8/11 theme tổng hợp lệch; Rust trước khi sửa cho kết quả y hệt Python). Đã thêm `refine_shift`: nếu một cạnh ngoài không còn xen kẽ sáng–tối (đang phủ lên nền trang), dịch vùng ±1 ô. Không làm hỏng các ảnh thật (45 test vẫn pass).

## Hạn chế đã biết (đã so sánh trực tiếp với Python)

`locate_board` có thể lệch đúng một hàng ô khi bàn nhỏ (~550 px) nằm trên nền phẳng một màu (ảnh tổng hợp). Bản Python gốc cho cùng kết quả (959,188 thay vì 960,120). Với bàn ≥ 800 px, kể cả màn hình 4K, vùng dò đúng. Trên trang web thật (nền có nội dung) ít gặp hơn.

## Khác biệt có chủ ý

- File hiệu chỉnh: JSON thay cho `.npz`.
- Hash khung hình trùng dùng `DefaultHasher` thay cho blake2b.
- API chụp màn hình cục bộ (`/api/capture/local/*`) trả 501 ở server; chức năng này thuộc ứng dụng desktop (chưa chuyển).
