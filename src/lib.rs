//! DuckChess (Rust) — thư viện lõi: luật cờ (shakmaty), Stockfish UCI + engine dự phòng,
//! sách khai cuộc, 46 puzzle chiến thuật, nhận diện bàn cờ từ ảnh/màn hình, chụp màn hình,
//! âm thanh, cập nhật từ GitHub Releases và máy chủ web API (axum).

pub mod builtin_engine;
pub mod capture;
pub mod config;
pub mod engine;
pub mod game;
pub mod openings;
pub mod sounds;
pub mod tactics;
pub mod updater;
pub mod vision;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
