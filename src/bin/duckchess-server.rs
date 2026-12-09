//! DuckChess web API server — port FastAPI bản gốc sang axum.
//!
//! Chạy: `duckchess-server` (mặc định 127.0.0.1:8000, đổi bằng CHESSAI_HOST/CHESSAI_PORT).
//! Endpoint: /api/health, /api/status, /api/analyze, /api/game/reset, /api/game/move,
//! /api/game/pgn, /api/calibration, /api/capture/frame, /api/capture/monitors,
//! /api/capture/local/start|stop, /ws.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use duckchess::capture::{self, ScreenRegion};
use duckchess::config::{calibration_path, Settings};
use duckchess::engine::Engine;
use duckchess::game::{parse_fen, GameState, STARTING_FEN};
use duckchess::vision::{self, Recognizer, StableFilter};
use image::DynamicImage;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tokio::sync::broadcast;

struct CaptureTask {
    stop: Arc<AtomicBool>,
    handle: tokio::task::JoinHandle<()>,
    region: ScreenRegion,
    fps: u32,
}

#[derive(Clone)]
struct AppState {
    settings: Settings,
    game: Arc<Mutex<GameState>>,
    engine: Arc<Engine>,
    recognizer: Arc<Mutex<Recognizer>>,
    filter: Arc<Mutex<StableFilter>>,
    tx: broadcast::Sender<String>,
    capture: Arc<Mutex<Option<CaptureTask>>>,
}

impl AppState {
    fn vision_status(&self) -> Value {
        let rec = self.recognizer.lock().map(|r| {
            json!({
                "calibrated": r.calibrated,
                "orientation_white": r.orientation_white,
                "class_count": r.class_count(),
                "sample_count": r.sample_count(),
            })
        });
        rec.unwrap_or_else(|_| json!({"calibrated": false}))
    }

    fn capture_status(&self) -> Value {
        let guard = self.capture.lock().ok();
        match guard.as_ref().and_then(|g| g.as_ref()) {
            Some(task) => json!({
                "running": !task.handle.is_finished(),
                "region": task.region,
                "fps": task.fps,
                "last_error": null,
            }),
            None => json!({"running": false, "region": null, "last_error": null}),
        }
    }

    fn publish(&self, value: &Value) {
        let text = value.to_string();
        let _ = self.tx.send(text);
    }

    fn snapshot_value(&self) -> Value {
        match self.game.lock() {
            Ok(g) => serde_json::to_value(g.snapshot()).unwrap_or(Value::Null),
            Err(_) => Value::Null,
        }
    }
}

fn err(status: StatusCode, detail: impl Into<String>) -> Response {
    (status, Json(json!({"detail": detail.into()}))).into_response()
}

/// Đường xử lý ảnh dùng chung cho /frame và vòng chụp màn hình cục bộ.
/// Trả về JSON mô tả kết quả (status: stabilizing|duplicate|not_calibrated|not_found|
/// unchanged|advanced|rejected|ambiguous|error).
fn process_image(state: &AppState, image: DynamicImage) -> Value {
    let rgb = image.to_rgb8();
    {
        let mut filter = match state.filter.lock() {
            Ok(f) => f,
            Err(_) => return json!({"status": "error", "detail": "filter lock"}),
        };
        if filter.ingest(&rgb).is_none() {
            return json!({"status": "stabilizing"});
        }
    }
    // Nhận diện (định vị bàn cờ trong ảnh rồi crop).
    let recognition = {
        let rec = match state.recognizer.lock() {
            Ok(r) => r,
            Err(_) => return json!({"status": "error", "detail": "recognizer lock"}),
        };
        if !rec.calibrated {
            return json!({"status": "not_calibrated", "detail": "Hãy hiệu chỉnh từ vị trí đã biết"});
        }
        match rec.recognize_full(&DynamicImage::ImageRgb8(rgb)) {
            Some((r, _region)) => r,
            None => return json!({"status": "not_found", "detail": "Không tìm thấy bàn cờ trong ảnh"}),
        }
    };

    let mut game = match state.game.lock() {
        Ok(g) => g,
        Err(_) => return json!({"status": "error", "detail": "game lock"}),
    };

    // Ưu tiên khớp bố trí quân; nếu bị từ chối thì thử khớp ô có quân.
    let result = game.reconcile_piece_placement(
        &recognition.board_fen,
        2,
        recognition.highlighted,
        3,
    );
    let result = match result {
        Ok(r) if r.status == "rejected" || r.status == "ambiguous" => {
            match game.reconcile_occupancy(
                recognition.occupied,
                recognition.highlighted,
                Some(&recognition.board_fen),
                4,
                3,
                Some(250.0),
                1,
            ) {
                Ok(r2) => r2,
                Err(_) => r,
            }
        }
        Ok(r) => r,
        Err(e) => {
            return json!({"status": "error", "detail": e, "board_fen": recognition.board_fen});
        }
    };

    let snap = serde_json::to_value(&result.snapshot).unwrap_or(Value::Null);
    let out = json!({
        "status": result.status,
        "detail": result.detail,
        "move": result.move_uci,
        "move_san": result.move_san,
        "moves": result.moves_uci,
        "moves_san": result.moves_san,
        "board_fen": recognition.board_fen,
        "confidence": recognition.confidence,
        "position": snap,
    });
    drop(game);
    if result.status == "advanced" {
        state.publish(&json!({"type": "state", "position": out["position"].clone()}));
    }
    out
}

fn board_crop_of(image: &DynamicImage) -> image::RgbImage {
    match vision::locate_board(image) {
        Some(region) => vision::crop_region(image, &region),
        None => image.to_rgb8(),
    }
}

// ---------------------------------------------------------------- handlers

async fn health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "version": duckchess::VERSION,
        "engine": state.engine.status(),
        "vision": state.vision_status(),
        "capture": state.capture_status(),
    }))
}

async fn status(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "position": state.snapshot_value(),
        "engine": state.engine.status(),
        "vision": state.vision_status(),
        "capture": state.capture_status(),
    }))
}

#[derive(Debug, Deserialize)]
struct AnalyzeRequest {
    fen: String,
    #[serde(default)]
    movetime_ms: Option<u32>,
    #[serde(default)]
    multipv: Option<u32>,
}

async fn analyze(State(state): State<AppState>, Json(req): Json<AnalyzeRequest>) -> Result<Json<Value>, Response> {
    if let Err(e) = parse_fen(&req.fen) {
        return Err(err(StatusCode::UNPROCESSABLE_ENTITY, e));
    }
    let engine = state.engine.clone();
    let fen = req.fen.clone();
    let movetime = req.movetime_ms.unwrap_or(state.settings.default_movetime_ms).clamp(25, 10_000);
    let multipv = req.multipv.unwrap_or(state.settings.default_multipv).clamp(1, 10);
    let result = tokio::task::spawn_blocking(move || engine.analyze(&fen, movetime, multipv, None)).await;
    match result {
        Ok(Ok(r)) => Ok(Json(serde_json::to_value(r).unwrap_or(Value::Null))),
        Ok(Err(e)) => Err(err(StatusCode::SERVICE_UNAVAILABLE, e)),
        Err(e) => Err(err(StatusCode::INTERNAL_SERVER_ERROR, format!("engine task: {e}"))),
    }
}

#[derive(Debug, Deserialize)]
struct ResetRequest {
    #[serde(default = "default_starting_fen")]
    fen: String,
}

fn default_starting_fen() -> String {
    STARTING_FEN.to_string()
}

async fn reset_game(State(state): State<AppState>, Json(req): Json<ResetRequest>) -> Result<Json<Value>, Response> {
    let snap = {
        let mut game = state.game.lock().map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "game lock"))?;
        game.reset(&req.fen).map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, e))?
    };
    if let Ok(mut f) = state.filter.lock() {
        f.reset();
    }
    let value = serde_json::to_value(&snap).unwrap_or(Value::Null);
    state.publish(&json!({"type": "state", "source": "manual_reset", "position": value.clone()}));
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
struct MoveRequest {
    uci: String,
}

async fn apply_move(State(state): State<AppState>, Json(req): Json<MoveRequest>) -> Result<Json<Value>, Response> {
    if !(4..=5).contains(&req.uci.len()) {
        return Err(err(StatusCode::UNPROCESSABLE_ENTITY, "UCI phải có độ dài 4–5"));
    }
    let snap = {
        let mut game = state.game.lock().map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "game lock"))?;
        game.apply_uci(&req.uci).map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, e))?
    };
    if let Ok(mut f) = state.filter.lock() {
        f.reset();
    }
    let value = serde_json::to_value(&snap).unwrap_or(Value::Null);
    state.publish(&json!({"type": "state", "source": "manual_move", "position": value.clone()}));
    Ok(Json(value))
}

async fn get_pgn(State(state): State<AppState>) -> Json<Value> {
    let pgn = state.game.lock().map(|g| g.pgn()).unwrap_or_default();
    Json(json!({"pgn": pgn}))
}

#[derive(Debug, Deserialize)]
struct CalibrationRequest {
    image_data: String,
    #[serde(default = "default_starting_fen")]
    fen: String,
    #[serde(default = "default_true")]
    orientation_white: bool,
}

fn default_true() -> bool {
    true
}

async fn calibrate(State(state): State<AppState>, Json(req): Json<CalibrationRequest>) -> Result<Json<Value>, Response> {
    if let Err(e) = parse_fen(&req.fen) {
        return Err(err(StatusCode::UNPROCESSABLE_ENTITY, e));
    }
    let image = vision::decode_image_data(&req.image_data)
        .map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    let crop = board_crop_of(&image);
    let fen = req.fen.clone();
    let white = req.orientation_white;
    let recognizer = state.recognizer.clone();
    let path = calibration_path();
    let meta = tokio::task::spawn_blocking(move || {
        let mut rec = recognizer.lock().map_err(|_| "recognizer lock".to_string())?;
        rec.calibrate(&crop, &fen, white);
        let _ = rec.save(&path);
        Ok::<Value, String>(json!({
            "calibrated": rec.calibrated,
            "orientation_white": rec.orientation_white,
            "class_count": rec.class_count(),
            "sample_count": rec.sample_count(),
            "fen": fen,
        }))
    })
    .await
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("calibrate task: {e}")))?
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    {
        let mut game = state.game.lock().map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "game lock"))?;
        game.reset(&req.fen).map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    }
    if let Ok(mut f) = state.filter.lock() {
        f.reset();
    }
    state.publish(&json!({"type": "calibration", "calibrated": true, "metadata": meta.clone(), "position": state.snapshot_value()}));
    Ok(Json(json!({"status": "calibrated", "metadata": meta})))
}

#[derive(Debug, Deserialize)]
struct EncodedFrameRequest {
    image_data: String,
}

async fn process_frame(State(state): State<AppState>, Json(req): Json<EncodedFrameRequest>) -> Result<Json<Value>, Response> {
    let image = vision::decode_image_data(&req.image_data)
        .map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    let st = state.clone();
    let out = tokio::task::spawn_blocking(move || process_image(&st, image))
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("process task: {e}")))?;
    Ok(Json(out))
}

async fn list_monitors() -> Result<Json<Value>, Response> {
    let monitors = tokio::task::spawn_blocking(capture::list_monitors)
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("monitors task: {e}")))?
        .map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, format!("Không đọc được danh sách màn hình: {e}")))?;
    Ok(Json(json!({"monitors": monitors})))
}

#[derive(Debug, Deserialize)]
struct LocalCaptureConfig {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    #[serde(default = "default_fps")]
    fps: u32,
}

fn default_fps() -> u32 {
    10
}

async fn stop_capture_task(state: &AppState) {
    let task = {
        let mut guard = match state.capture.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        guard.take()
    };
    if let Some(task) = task {
        task.stop.store(true, Ordering::Relaxed);
        let _ = task.handle.await;
    }
}

async fn start_local_capture(
    State(state): State<AppState>,
    Json(req): Json<LocalCaptureConfig>,
) -> Result<Json<Value>, Response> {
    if req.width < 160 || req.height < 160 {
        return Err(err(StatusCode::UNPROCESSABLE_ENTITY, "Vùng chụp tối thiểu 160×160"));
    }
    stop_capture_task(&state).await;
    if let Ok(mut f) = state.filter.lock() {
        f.reset();
    }
    let region = ScreenRegion::new(req.left, req.top, req.width.min(4096), req.height.min(4096));
    let fps = req.fps.clamp(1, 30);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_task = stop.clone();
    let st = state.clone();
    let handle = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis((1000.0 / fps as f64) as u64).max(Duration::from_millis(33)));
        loop {
            if stop_task.load(Ordering::Relaxed) {
                break;
            }
            ticker.tick().await;
            if stop_task.load(Ordering::Relaxed) {
                break;
            }
            let region_copy = region;
            let grabbed = tokio::task::spawn_blocking(move || capture::grab_region(&region_copy)).await;
            if let Ok(Ok(rgb)) = grabbed {
                let st2 = st.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    process_image(&st2, DynamicImage::ImageRgb8(rgb))
                })
                .await;
            }
        }
    });
    {
        let mut guard = state.capture.lock().map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "capture lock"))?;
        *guard = Some(CaptureTask { stop, handle, region, fps });
    }
    Ok(Json(state.capture_status()))
}

async fn stop_local_capture(State(state): State<AppState>) -> Json<Value> {
    stop_capture_task(&state).await;
    Json(state.capture_status())
}

async fn websocket(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(mut socket: WebSocket, state: AppState) {
    let mut rx = state.tx.subscribe();
    let hello = json!({
        "type": "hello",
        "position": state.snapshot_value(),
        "engine": state.engine.status(),
        "vision": state.vision_status(),
    });
    if socket.send(Message::Text(hello.to_string().into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if text.trim() == "ping" {
                            if socket.send(Message::Text("pong".into())).await.is_err() { break; }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            broadcast = rx.recv() => {
                match broadcast {
                    Ok(text) => {
                        if socket.send(Message::Text(text.into())).await.is_err() { break; }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

async fn cors_middleware(req: axum::http::Request<axum::body::Body>, next: Next) -> Response {
    if req.method() == Method::OPTIONS {
        return (
            StatusCode::NO_CONTENT,
            [
                ("Access-Control-Allow-Origin", "http://localhost:5173"),
                ("Access-Control-Allow-Methods", "GET, POST, OPTIONS"),
                ("Access-Control-Allow-Headers", "Content-Type"),
            ],
        )
            .into_response();
    }
    let mut resp = next.run(req).await;
    if let Ok(v) = HeaderValue::from_str("http://localhost:5173") {
        resp.headers_mut().insert("Access-Control-Allow-Origin", v);
    }
    resp
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("duckchess-server — DuckChess web API (axum)");
        println!("Biến môi trường: CHESSAI_HOST (127.0.0.1), CHESSAI_PORT (8000)");
        return;
    }
    let settings = Settings::from_env();
    let engine = Arc::new(Engine::new(&settings, None));
    let (tx, _) = broadcast::channel::<String>(64);
    let state = AppState {
        filter: Arc::new(Mutex::new(StableFilter::new(settings.stable_frames, settings.stable_threshold))),
        recognizer: Arc::new(Mutex::new(Recognizer::load(&calibration_path()))),
        game: Arc::new(Mutex::new(GameState::default())),
        engine,
        settings: settings.clone(),
        tx,
        capture: Arc::new(Mutex::new(None)),
    };

    let app = Router::new()
        .route("/api/health", get(health))
        .route("/api/status", get(status))
        .route("/api/analyze", post(analyze))
        .route("/api/game/reset", post(reset_game))
        .route("/api/game/move", post(apply_move))
        .route("/api/game/pgn", get(get_pgn))
        .route("/api/calibration", post(calibrate))
        .route("/api/capture/frame", post(process_frame))
        .route("/api/capture/monitors", get(list_monitors))
        .route("/api/capture/local/start", post(start_local_capture))
        .route("/api/capture/local/stop", post(stop_local_capture))
        .route("/ws", get(websocket))
        .layer(middleware::from_fn(cors_middleware))
        .with_state(state);

    let addr = format!("{}:{}", settings.host, settings.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|e| panic!("Không bind được {addr}: {e}"));
    println!("DuckChess server đang lắng nghe tại http://{addr} (engine: xem /api/status)");
    axum::serve(listener, app).await.expect("server kết thúc bất thường");
}
