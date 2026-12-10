//! Cầu nối giữa giao diện và Stockfish: mỗi yêu cầu chạy ở thread riêng, kết quả trả qua kênh mpsc.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

use duckchess_core::engine::{Analysis, StockfishService};

pub struct Analyzer {
    pub engine: Arc<StockfishService>,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
}

impl Analyzer {
    pub fn new(engine: Arc<StockfishService>) -> Self {
        Self { engine, cancel: Mutex::new(None) }
    }

    /// Huỷ phân tích cũ rồi chạy phân tích mới; `ctx` được đánh thức khi có kết quả.
    pub fn request(&self, ctx: &eframe::egui::Context, fen: String, movetime_ms: u64, multipv: u32, elo: Option<i32>) -> Receiver<Result<Analysis, String>> {
        let flag = Arc::new(AtomicBool::new(false));
        if let Some(old) = self.cancel.lock().unwrap().replace(flag.clone()) {
            old.store(true, Ordering::SeqCst);
            self.engine.stop_active_analysis();
        }
        let (tx, rx) = channel();
        let engine = self.engine.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = engine.analyze_sync(&fen, Some(movetime_ms), Some(multipv), Some(&flag), elo).map_err(|e| e.to_string());
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        rx
    }

    pub fn cancel(&self) {
        if let Some(old) = self.cancel.lock().unwrap().take() {
            old.store(true, Ordering::SeqCst);
            self.engine.stop_active_analysis();
        }
    }
}
