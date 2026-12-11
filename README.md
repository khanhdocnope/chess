# duckchess (Rust)

Bản chuyển sang Rust của duckchess (Python/PySide6/OpenCV): trợ lý phân tích cờ vua, chơi từ ảnh chụp và luyện chiến thuật.

## Cấu trúc

```text
crates/
├── duckchess-core/      # lõi: luật cờ (shakmaty), UCI Stockfish, nhận diện bàn cờ, dữ liệu học tập, cập nhật
├── duckchess-server/    # API HTTP + WebSocket (axum), tương thích frontend React cũ
└── duckchess-desktop/   # ứng dụng desktop (egui): Theo dõi · Chơi · Học & Chiến thuật
frontend/                # giao diện web phụ trợ (giữ nguyên, gọi /api và /ws)
scripts/                 # setup.sh, build-windows.ps1
```

## Chạy

```bash
# cần Rust >= 1.88 và Stockfish (PATH, CHESSAI_STOCKFISH_PATH hoặc tools/stockfish)
cargo run --release -p duckchess-desktop     # ứng dụng desktop
cargo run --release -p duckchess-server      # API tại http://127.0.0.1:8000
cargo test --release -p duckchess-core       # 44 test (có đối chiếu ảnh thật + Stockfish thật)
```

Biến môi trường giữ nguyên tiền tố `CHESSAI_*` (xem `backend/.env.example` bản gốc). File hiệu chỉnh nay là JSON
(`default.json`), không đọc được file `.npz` cũ — hãy hiệu chỉnh lại một lần.

Xem **PORTING_STATUS.md** để biết chính xác phần nào đã chuyển, phần nào còn lại.

## Stockfish

Nếu chưa có Stockfish, app hiện nút **Tải Stockfish** (lưu vào thư mục dữ liệu của app) và nút **Xóa Stockfish** để gỡ bản đã tải. Stockfish tự cài ngoài app không bị xoá.

## Bảng chỉ dẫn nổi

Trong tab *Theo dõi trực tiếp*, tick **📌 Bảng chỉ dẫn nổi** để mở cửa sổ phụ luôn nằm trên cùng, hiện thế cờ đang theo dõi cùng mũi tên gợi ý (★ tốt nhất, !! thiên tài). Kéo/đổi cỡ tuỳ ý; app tự bỏ qua cả cửa sổ chính và bảng nổi khi quét màn hình. Đừng thu nhỏ (minimize) cửa sổ chính: bảng nổi được cập nhật từ vòng lặp của cửa sổ chính.
