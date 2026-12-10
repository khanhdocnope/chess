//! API HTTP + WebSocket tương thích bản FastAPI (frontend React giữ nguyên).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{Method, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use duckchess_core::chessx::{parse_fen, STARTING_FEN};
use duckchess_core::config::{project_dir, Settings};
use duckchess_core::engine::StockfishService;
use duckchess_core::game::GameState;
use duckchess_core::imgops::Img;
use duckchess_core::processor::{FrameProcessor, RealtimeCoordinator};
use duckchess_core::vision::{Orientation, TemplateRecognizer};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

const MAX_ENCODED_IMAGE_BYTES: usize = 8 * 1024 * 1024;

struct App {
    settings: Settings,
    game: Arc<GameState>,
    engine: Arc<StockfishService>,
    coordinator: Arc<RealtimeCoordinator>,
    processor: Arc<FrameProcessor>,
    tx: broadcast::Sender<String>,
}
type S = Arc<App>;
type ApiResult = Result<Json<Value>, (StatusCode, Json<Value>)>;

fn err(code: StatusCode, msg: impl ToString) -> (StatusCode, Json<Value>) {
    (code, Json(json!({"detail": msg.to_string()})))
}
fn unprocessable(msg: impl ToString) -> (StatusCode, Json<Value>) {
    err(StatusCode::UNPROCESSABLE_ENTITY, msg)
}

fn decode_image_data(data: &str) -> Result<Img, String> {
    let payload = if data.starts_with("data:") { data.split_once(',').map(|x| x.1).unwrap_or("") } else { data };
    if payload.len() > MAX_ENCODED_IMAGE_BYTES * 2 {
        return Err("Ảnh vượt quá giới hạn 8 MB".into());
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|_| "Dữ liệu ảnh base64 không hợp lệ".to_string())?;
    if raw.len() > MAX_ENCODED_IMAGE_BYTES {
        return Err("Ảnh vượt quá giới hạn 8 MB".into());
    }
    Img::decode(&raw).map_err(|_| "Không đọc được ảnh JPEG/PNG".to_string())
}

fn valid_fen(f: &str) -> Result<(), (StatusCode, Json<Value>)> {
    parse_fen(f).map(|_| ()).map_err(|e| unprocessable(format!("FEN không hợp lệ: {e}")))
}

#[derive(Deserialize)]
struct AnalyzeReq { fen: String, #[serde(default = "d180")] movetime_ms: u64, #[serde(default = "d3")] multipv: u32 }
fn d180() -> u64 { 180 }
fn d3() -> u32 { 3 }
#[derive(Deserialize)]
struct ResetReq { #[serde(default = "start")] fen: String }
fn start() -> String { STARTING_FEN.into() }
#[derive(Deserialize)]
struct MoveReq { uci: String }
#[derive(Deserialize)]
struct FrameReq { image_data: String }
#[derive(Deserialize)]
struct CalibReq { image_data: String, #[serde(default = "start")] fen: String, #[serde(default = "white")] orientation: String }
fn white() -> String { "white".into() }

async fn health(State(s): State<S>) -> Json<Value> {
    Json(json!({
        "status": "ok", "version": duckchess_core::VERSION,
        "engine": s.engine.status(), "vision": s.processor.status(),
        "capture": capture_status(), "websocket_clients": s.tx.receiver_count(),
    }))
}

fn capture_status() -> Value {
    json!({"running": false, "region": null, "last_error": "Chụp màn hình cục bộ chạy trong ứng dụng desktop"})
}

async fn status(State(s): State<S>) -> Json<Value> {
    Json(json!({"position": s.game.snapshot(), "engine": s.engine.status(), "vision": s.processor.status(), "capture": capture_status()}))
}

async fn analyze(State(s): State<S>, Json(r): Json<AnalyzeReq>) -> ApiResult {
    valid_fen(&r.fen)?;
    if !(25..=10_000).contains(&r.movetime_ms) || !(1..=10).contains(&r.multipv) {
        return Err(unprocessable("movetime_ms hoặc multipv ngoài phạm vi"));
    }
    let c = s.coordinator.clone();
    tokio::task::spawn_blocking(move || c.analyze_now(&r.fen, Some(r.movetime_ms), Some(r.multipv)))
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .map(Json)
        .map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, e))
}

async fn reset_game(State(s): State<S>, Json(r): Json<ResetReq>) -> ApiResult {
    valid_fen(&r.fen)?;
    let snap = s.game.reset(&r.fen).map_err(|e| unprocessable(e))?;
    s.processor.reset_filter();
    s.coordinator.publish_state("manual_reset");
    s.coordinator.schedule_analysis(None, None);
    Ok(Json(serde_json::to_value(snap).unwrap()))
}

async fn apply_move(State(s): State<S>, Json(r): Json<MoveReq>) -> ApiResult {
    if !(4..=5).contains(&r.uci.len()) {
        return Err(unprocessable("uci phải dài 4–5 ký tự"));
    }
    let snap = s.game.apply_uci(&r.uci).map_err(|e| unprocessable(e))?;
    s.processor.reset_filter();
    s.coordinator.publish_state("manual_move");
    s.coordinator.schedule_analysis(None, None);
    Ok(Json(serde_json::to_value(snap).unwrap()))
}

async fn get_pgn(State(s): State<S>) -> Json<Value> {
    Json(json!({"pgn": s.game.pgn()}))
}

async fn calibrate(State(s): State<S>, Json(r): Json<CalibReq>) -> ApiResult {
    valid_fen(&r.fen)?;
    let ori = Orientation::parse(&r.orientation).ok_or_else(|| unprocessable("orientation phải là white hoặc black"))?;
    let p = s.processor.clone();
    let meta = tokio::task::spawn_blocking(move || {
        let img = decode_image_data(&r.image_data)?;
        p.calibrate(&img, &r.fen, ori)
    })
    .await
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?
    .map_err(|e| unprocessable(e))?;
    Ok(Json(json!({"status": "calibrated", "metadata": meta})))
}

async fn process_frame(State(s): State<S>, Json(r): Json<FrameReq>) -> ApiResult {
    let p = s.processor.clone();
    tokio::task::spawn_blocking(move || decode_image_data(&r.image_data).map(|img| p.ingest(&img, "browser")))
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .map(Json)
        .map_err(|e| unprocessable(e))
}

async fn stockfish_install(State(s): State<S>) -> ApiResult {
    let engine = s.engine.clone();
    let timeout = s.settings.update_check_timeout_sec.max(10.0);
    tokio::task::spawn_blocking(move || {
        let r = duckchess_core::stockfish_install::install(timeout, &|_| {});
        engine.reload();
        r
    })
    .await
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?
    .map(|p| Json(json!({"status": "installed", "path": p.display().to_string(), "engine": s.engine.status()})))
    .map_err(|e| err(StatusCode::BAD_GATEWAY, e))
}

async fn stockfish_remove(State(s): State<S>) -> ApiResult {
    s.coordinator.close();
    let removed = duckchess_core::stockfish_install::uninstall().map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    s.engine.reload();
    Ok(Json(json!({"status": if removed { "removed" } else { "nothing_to_remove" }, "engine": s.engine.status()})))
}

async fn not_in_server(_: State<S>) -> ApiResult {
    Err(err(StatusCode::NOT_IMPLEMENTED, "Chụp màn hình cục bộ chạy trong ứng dụng desktop (duckchess-desktop)"))
}

async fn ws_handler(ws: WebSocketUpgrade, State(s): State<S>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| ws_session(socket, s))
}

async fn ws_session(mut socket: WebSocket, s: S) {
    let mut rx = s.tx.subscribe();
    let hello = json!({"type": "hello", "position": s.game.snapshot(), "engine": s.engine.status(), "vision": s.processor.status()});
    if socket.send(Message::Text(hello.to_string())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(text) => if socket.send(Message::Text(text)).await.is_err() { break },
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(t))) if t == "ping" => {
                    if socket.send(Message::Text(json!({"type":"pong"}).to_string())).await.is_err() { break }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let settings = Settings::load();
    env_logger::Builder::new().parse_filters(&settings.log_level.to_lowercase()).init();
    let (tx, _) = broadcast::channel::<String>(256);
    let game = Arc::new(GameState::new());
    let engine = Arc::new(StockfishService::new(&settings));
    let txp = tx.clone();
    let publisher: duckchess_core::processor::Publisher = Arc::new(move |v: Value| {
        let _ = txp.send(v.to_string());
    });
    let coordinator = RealtimeCoordinator::new(&settings, game.clone(), engine.clone(), publisher);
    let recognizer = TemplateRecognizer::new(&settings.calibration_path).unwrap_or_else(|e| {
        log::warn!("{e}");
        TemplateRecognizer::new(std::path::Path::new("/nonexistent/none.json")).unwrap()
    });
    let processor = Arc::new(FrameProcessor::new(&settings, recognizer, game.clone(), coordinator.clone()));
    log::info!("ChessAI backend ready; Stockfish status: {:?}", engine.status());
    let state: S = Arc::new(App { settings: settings.clone(), game, engine, coordinator, processor, tx });

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list([
            "http://localhost:5173".parse().unwrap(),
            "http://127.0.0.1:5173".parse().unwrap(),
        ]))
        .allow_methods([Method::GET, Method::POST])
        .allow_headers(tower_http::cors::Any);

    let mut app = Router::new()
        .route("/api/health", get(health))
        .route("/api/status", get(status))
        .route("/api/analyze", post(analyze))
        .route("/api/game/reset", post(reset_game))
        .route("/api/game/move", post(apply_move))
        .route("/api/game/pgn", get(get_pgn))
        .route("/api/calibration", post(calibrate))
        .route("/api/capture/frame", post(process_frame))
        .route("/api/capture/monitors", get(not_in_server))
        .route("/api/capture/local/start", post(not_in_server))
        .route("/api/capture/local/stop", post(not_in_server))
        .route("/api/stockfish/install", post(stockfish_install))
        .route("/api/stockfish/remove", post(stockfish_remove))
        .route("/ws", get(ws_handler))
        .layer(cors)
        .with_state(state.clone());

    let dist = project_dir().join("frontend").join("dist");
    let dist = if dist.exists() { dist } else { std::path::PathBuf::from("frontend/dist") };
    if dist.exists() {
        app = app.fallback_service(ServeDir::new(&dist).fallback(ServeFile::new(dist.join("index.html"))));
    }

    let addr: SocketAddr = format!("{}:{}", settings.host, settings.port).parse()?;
    log::info!("Lắng nghe tại http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let st = state.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            st.coordinator.close();
        })
        .await?;
    let _ = &state.settings;
    Ok(())
}
