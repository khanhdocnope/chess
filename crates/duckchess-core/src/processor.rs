//! Điều phối thời gian thực: lọc khung hình ổn định → nhận diện → đẩy ván cờ → lên lịch Stockfish.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{json, Value};

use crate::config::Settings;
use crate::engine::{EngineError, StockfishService};
use crate::game::GameState;
use crate::imgops::{resize_area, Img};
use crate::vision::{Orientation, TemplateRecognizer, VisionError};

pub type Publisher = Arc<dyn Fn(Value) + Send + Sync>;

/// Nối trạng thái ván, Stockfish và các client (WebSocket / giao diện desktop).
pub struct RealtimeCoordinator {
    pub game: Arc<GameState>,
    pub engine: Arc<StockfishService>,
    publisher: Publisher,
    generation: AtomicU64,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
    defaults: (u64, u32),
}

impl RealtimeCoordinator {
    pub fn new(cfg: &Settings, game: Arc<GameState>, engine: Arc<StockfishService>, publisher: Publisher) -> Arc<Self> {
        Arc::new(Self {
            game,
            engine,
            publisher,
            generation: AtomicU64::new(0),
            cancel: Mutex::new(None),
            defaults: (cfg.default_movetime_ms, cfg.default_multipv),
        })
    }

    pub fn publish(&self, v: Value) {
        (self.publisher)(v);
    }

    pub fn publish_state(&self, source: &str) {
        self.publish(json!({"type": "position", "source": source, "position": self.game.snapshot()}));
    }

    pub fn analyze_now(&self, fen: &str, movetime_ms: Option<u64>, multipv: Option<u32>) -> Result<Value, EngineError> {
        let a = self.engine.analyze_sync(fen, movetime_ms, multipv, None, None)?;
        Ok(serde_json::to_value(a).unwrap_or(Value::Null))
    }

    /// Huỷ phân tích cũ và chạy phân tích mới cho thế cờ hiện tại.
    pub fn schedule_analysis(self: &Arc<Self>, movetime_ms: Option<u64>, multipv: Option<u32>) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let flag = Arc::new(AtomicBool::new(false));
        if let Some(old) = self.cancel.lock().unwrap().replace(flag.clone()) {
            old.store(true, Ordering::SeqCst);
            self.engine.stop_active_analysis();
        }
        let this = self.clone();
        std::thread::Builder::new()
            .name(format!("stockfish-analysis-{generation}"))
            .spawn(move || {
                let snap = this.game.snapshot();
                let r = this.engine.analyze_sync(
                    &snap.fen,
                    Some(movetime_ms.unwrap_or(this.defaults.0)),
                    Some(multipv.unwrap_or(this.defaults.1)),
                    Some(&flag),
                    None,
                );
                match r {
                    Ok(a) => {
                        if generation == this.generation.load(Ordering::SeqCst) && this.game.snapshot().fen == snap.fen {
                            this.publish(serde_json::to_value(a).unwrap_or(Value::Null));
                        }
                    }
                    Err(EngineError::Cancelled) => {}
                    Err(e) => {
                        if generation == this.generation.load(Ordering::SeqCst) {
                            this.publish(json!({"type": "engine_error", "message": e.to_string(), "fen": snap.fen}));
                        }
                    }
                }
            })
            .ok();
        generation
    }

    pub fn close(&self) {
        if let Some(f) = self.cancel.lock().unwrap().take() {
            f.store(true, Ordering::SeqCst);
        }
        self.engine.close();
    }
}

struct FilterState {
    candidate: Option<Vec<f32>>,
    candidate_frame: Option<Img>,
    stable_count: u32,
    last_digest: Option<u64>,
    frames_received: u64,
    frames_processed: u64,
    last_result: Option<Value>,
}

/// Chống rung khung hình, nhận diện bàn cờ ổn định và đẩy ván tiến bằng nước đi hợp lệ.
pub struct FrameProcessor {
    cfg: Settings,
    pub recognizer: Mutex<TemplateRecognizer>,
    game: Arc<GameState>,
    coordinator: Arc<RealtimeCoordinator>,
    state: Mutex<FilterState>,
}

fn gray96(img: &Img) -> Vec<f32> {
    let src: Vec<f32> = img.px.iter().flat_map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect();
    let small = resize_area(&src, img.w, img.h, 3, 96, 96);
    small
        .chunks_exact(3)
        .map(|c| ((c[0] * 4899.0 + c[1] * 9617.0 + c[2] * 1868.0) / 16384.0).round())
        .collect()
}

impl FrameProcessor {
    pub fn new(cfg: &Settings, recognizer: TemplateRecognizer, game: Arc<GameState>, coordinator: Arc<RealtimeCoordinator>) -> Self {
        Self {
            cfg: cfg.clone(),
            recognizer: Mutex::new(recognizer),
            game,
            coordinator,
            state: Mutex::new(FilterState { candidate: None, candidate_frame: None, stable_count: 0, last_digest: None, frames_received: 0, frames_processed: 0, last_result: None }),
        }
    }

    pub fn reset_filter(&self) {
        let mut s = self.state.lock().unwrap();
        s.candidate = None;
        s.candidate_frame = None;
        s.stable_count = 0;
        s.last_digest = None;
    }

    pub fn calibrate(&self, image: &Img, fen: &str, orientation: Orientation) -> Result<Value, String> {
        let meta = {
            let mut r = self.recognizer.lock().unwrap();
            r.calibrate(image, fen, orientation).map_err(|e: VisionError| e.to_string())?
        };
        let snap = self.game.reset(fen).map_err(|e| e.to_string())?;
        self.reset_filter();
        self.coordinator.publish(json!({"type": "calibration", "calibrated": true, "metadata": meta, "position": snap}));
        self.coordinator.publish_state("calibration");
        self.coordinator.schedule_analysis(None, None);
        Ok(meta)
    }

    pub fn ingest(&self, image: &Img, source: &str) -> Value {
        let started = Instant::now();
        let reconciliation;
        let result;
        {
            let mut s = self.state.lock().unwrap();
            s.frames_received += 1;
            let rec = self.recognizer.lock().unwrap();
            if !rec.calibrated() {
                return json!({"status": "not_calibrated", "detail": "Hãy hiệu chỉnh từ vị trí đã biết"});
            }
            let gray = gray96(image);
            let Some(cand) = s.candidate.clone() else {
                s.candidate = Some(gray);
                s.candidate_frame = Some(image.clone());
                s.stable_count = 1;
                return json!({"status": "stabilizing", "stable_frames": 1});
            };
            let diffs: Vec<f32> = gray.iter().zip(&cand).map(|(a, b)| (a - b).abs()).collect();
            let difference = diffs.iter().sum::<f32>() as f64 / diffs.len() as f64;
            let mut max_tile = 0f64;
            for ty in 0..8 {
                for tx in 0..8 {
                    let mut sum = 0f64;
                    for y in 0..12 {
                        for x in 0..12 {
                            sum += diffs[(ty * 12 + y) * 96 + tx * 12 + x] as f64;
                        }
                    }
                    max_tile = max_tile.max(sum / 144.0);
                }
            }
            let tile_threshold = 2.5f64.max(self.cfg.stable_threshold * 1.8);
            if difference <= self.cfg.stable_threshold && max_tile <= tile_threshold {
                s.stable_count += 1;
                s.candidate_frame = Some(image.clone());
            } else {
                s.candidate = Some(gray);
                s.candidate_frame = Some(image.clone());
                s.stable_count = 1;
                return json!({"status": "stabilizing", "stable_frames": 1, "difference": (difference * 1000.0).round() / 1000.0});
            }
            if s.stable_count < self.cfg.stable_frames {
                return json!({"status": "stabilizing", "stable_frames": s.stable_count, "difference": (difference * 1000.0).round() / 1000.0});
            }
            let mut h = DefaultHasher::new();
            for g in &cand { (*g as i32).hash(&mut h); }
            let digest = h.finish();
            if Some(digest) == s.last_digest {
                return json!({"status": "duplicate", "stable_frames": s.stable_count});
            }
            let frame = s.candidate_frame.clone().unwrap();
            s.last_digest = Some(digest);
            s.frames_processed += 1;

            let recognition = match rec.recognize(&frame) {
                Ok(r) => r,
                Err(e) => {
                    let r = json!({"status": "recognition_error", "detail": e.to_string()});
                    s.last_result = Some(r.clone());
                    return r;
                }
            };
            let rc = match self.game.reconcile_piece_placement(&recognition.board_fen, 0, None, 2) {
                Ok(r) => r,
                Err(e) => return json!({"status": "recognition_error", "detail": e.to_string()}),
            };
            if recognition.confidence < self.cfg.min_recognition_confidence && rc.status != "advanced" && rc.status != "unchanged" {
                let r = json!({"status": "low_confidence", "confidence": recognition.confidence, "detail": "Độ tin cậy nhận diện dưới ngưỡng"});
                s.last_result = Some(r.clone());
                return r;
            }
            result = json!({
                "status": rc.status,
                "recognition": recognition,
                "position": rc.snapshot,
                "move": rc.move_uci,
                "san": rc.move_san,
                "moves": rc.moves_uci,
                "sans": rc.moves_san,
                "detail": rc.detail,
                "processing_ms": (started.elapsed().as_secs_f64() * 10_000.0).round() / 10.0,
                "source": source,
            });
            s.last_result = Some(result.clone());
            reconciliation = rc.status;
        }
        let mut payload = result.clone();
        payload["type"] = json!("recognition");
        self.coordinator.publish(payload);
        if reconciliation == "advanced" {
            self.coordinator.publish_state("vision");
            self.coordinator.schedule_analysis(None, None);
        }
        result
    }

    pub fn status(&self) -> Value {
        let s = self.state.lock().unwrap();
        let r = self.recognizer.lock().unwrap();
        json!({
            "calibrated": r.calibrated(),
            "orientation": r.orientation().as_str(),
            "frames_received": s.frames_received,
            "frames_processed": s.frames_processed,
            "stable_frames": s.stable_count,
            "last_result": s.last_result,
        })
    }
}
