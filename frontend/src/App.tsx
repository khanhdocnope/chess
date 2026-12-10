import { useCallback, useEffect, useRef, useState } from "react";
import { api, websocketUrl } from "./api";
import { AnalysisPanel } from "./components/AnalysisPanel";
import { ChessBoard } from "./components/ChessBoard";
import { ScreenCapture } from "./components/ScreenCapture";
import type { Analysis, Color, EngineStatus, Position } from "./types";

const START_FEN = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

const INITIAL_POSITION: Position = {
  fen: START_FEN,
  board_fen: START_FEN.split(" ")[0],
  turn: "white",
  fullmove_number: 1,
  halfmove_clock: 0,
  last_move: null,
  last_move_san: null,
  game_over: false,
  outcome: null,
};

interface StatusResponse {
  position: Position;
  engine: EngineStatus;
  vision: { calibrated: boolean };
}

export default function App() {
  const [position, setPosition] = useState<Position>(INITIAL_POSITION);
  const [fenInput, setFenInput] = useState(START_FEN);
  const [orientation, setOrientation] = useState<Color>("white");
  const [analysis, setAnalysis] = useState<Analysis | null>(null);
  const [engine, setEngine] = useState<EngineStatus | null>(null);
  const [calibrated, setCalibrated] = useState(false);
  const [connected, setConnected] = useState(false);
  const [recognitionText, setRecognitionText] = useState("Chưa nhận khung hình");
  const [notice, setNotice] = useState<{ text: string; error: boolean } | null>(null);
  const reconnectRef = useRef<number | null>(null);

  const showMessage = useCallback((text: string, error = false) => {
    setNotice({ text, error });
  }, []);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), notice.error ? 6500 : 3500);
    return () => window.clearTimeout(timer);
  }, [notice]);

  useEffect(() => {
    api<StatusResponse>("/api/status")
      .then((status) => {
        setPosition(status.position);
        setFenInput(status.position.fen);
        setEngine(status.engine);
        setCalibrated(status.vision.calibrated);
      })
      .catch((error) => showMessage(error instanceof Error ? error.message : "Backend chưa sẵn sàng", true));
  }, [showMessage]);

  useEffect(() => {
    let disposed = false;
    let socket: WebSocket | null = null;

    const connect = () => {
      socket = new WebSocket(websocketUrl());
      socket.addEventListener("open", () => setConnected(true));
      socket.addEventListener("message", (event) => {
        const message = JSON.parse(event.data) as Record<string, unknown>;
        if (message.type === "hello") {
          const helloPosition = message.position as Position;
          setPosition(helloPosition);
          setFenInput(helloPosition.fen);
          setEngine(message.engine as EngineStatus);
          const vision = message.vision as { calibrated?: boolean };
          setCalibrated(Boolean(vision.calibrated));
        } else if (message.type === "position") {
          const next = message.position as Position;
          setPosition(next);
          setFenInput(next.fen);
          setAnalysis(null);
        } else if (message.type === "analysis") {
          setAnalysis(message as unknown as Analysis);
          setEngine((current) => current ? { ...current, running: true } : current);
        } else if (message.type === "calibration") {
          setCalibrated(true);
          setRecognitionText("Đã hiệu chỉnh bộ nhận diện");
        } else if (message.type === "recognition") {
          const status = String(message.status ?? "unknown");
          const confidence = (message.recognition as { confidence?: number } | undefined)?.confidence;
          const suffix = confidence == null ? "" : ` · ${(confidence * 100).toFixed(1)}%`;
          const labels: Record<string, string> = {
            advanced: `Đã nhận nước ${message.san ?? message.move ?? ""}`,
            unchanged: "Vị trí không đổi",
            rejected: "Khung hình không tạo thành nước hợp lệ",
            ambiguous: "Vị trí nhận diện còn mơ hồ",
            low_confidence: "Độ tin cậy thấp",
          };
          setRecognitionText(`${labels[status] ?? status}${suffix}`);
        } else if (message.type === "engine_error") {
          showMessage(String(message.message ?? "Stockfish gặp lỗi"), true);
        }
      });
      socket.addEventListener("close", () => {
        setConnected(false);
        if (!disposed) reconnectRef.current = window.setTimeout(connect, 1500);
      });
      socket.addEventListener("error", () => socket?.close());
    };

    connect();
    return () => {
      disposed = true;
      if (reconnectRef.current != null) window.clearTimeout(reconnectRef.current);
      socket?.close();
    };
  }, [showMessage]);

  async function resetPosition() {
    try {
      const next = await api<Position>("/api/game/reset", {
        method: "POST",
        body: JSON.stringify({ fen: fenInput }),
      });
      setPosition(next);
      setAnalysis(null);
      showMessage("Đã cập nhật vị trí gốc");
    } catch (error) {
      showMessage(error instanceof Error ? error.message : "FEN không hợp lệ", true);
    }
  }

  async function analyzePosition() {
    try {
      setAnalysis(null);
      const result = await api<Analysis>("/api/analyze", {
        method: "POST",
        body: JSON.stringify({ fen: position.fen, movetime_ms: 180, multipv: 3 }),
      });
      setAnalysis(result);
    } catch (error) {
      showMessage(error instanceof Error ? error.message : "Không phân tích được vị trí", true);
    }
  }

  const engineLabel = !engine?.available
    ? "Thiếu Stockfish"
    : engine.running
      ? "Stockfish đang chạy"
      : "Stockfish sẵn sàng";

  return (
    <main className="app-shell">
      <header className="topbar">
        <div className="brand">
          <div className="brand-mark">C<span>A</span></div>
          <div>
            <strong>ChessAI</strong>
            <small>Real-time analyzer</small>
          </div>
        </div>
        <div className="system-status">
          <span className={`status-chip ${connected ? "ok" : "bad"}`}>
            <i /> {connected ? "Backend trực tuyến" : "Mất kết nối"}
          </span>
          <span className={`status-chip ${engine?.available ? "ok" : "warn"}`}>
            <i /> {engineLabel}
          </span>
          <span className={`status-chip ${calibrated ? "ok" : "neutral"}`}>
            <i /> {calibrated ? "Vision đã hiệu chỉnh" : "Chưa hiệu chỉnh"}
          </span>
        </div>
      </header>

      <div className="workspace">
        <div className="left-column">
          <ScreenCapture fen={fenInput} orientation={orientation} onMessage={showMessage} />

          <section className="panel setup-panel">
            <div className="panel-heading compact">
              <div>
                <span className="eyebrow">Thiết lập vị trí</span>
                <h2>FEN & hướng bàn</h2>
              </div>
            </div>
            <label className="field-label" htmlFor="fen">FEN của khung hiệu chỉnh</label>
            <textarea id="fen" value={fenInput} onChange={(event) => setFenInput(event.target.value)} rows={3} />
            <div className="setup-actions">
              <div className="segmented" aria-label="Hướng bàn cờ">
                <button className={orientation === "white" ? "selected" : ""} onClick={() => setOrientation("white")}>Trắng dưới</button>
                <button className={orientation === "black" ? "selected" : ""} onClick={() => setOrientation("black")}>Đen dưới</button>
              </div>
              <button className="button ghost" onClick={resetPosition}>Áp dụng FEN</button>
            </div>
          </section>
        </div>

        <section className="board-column">
          <div className="board-heading">
            <div>
              <span className="eyebrow">02 · Trạng thái hợp lệ</span>
              <h1>{position.turn === "white" ? "Trắng" : "Đen"} đến lượt</h1>
            </div>
            <button className="button compact-button" onClick={analyzePosition}>Phân tích ngay</button>
          </div>

          <ChessBoard
            boardFen={position.board_fen}
            orientation={orientation}
            bestMove={analysis?.best_move ?? null}
            lastMove={position.last_move}
          />

          <div className="position-strip">
            <div>
              <span>Vision</span>
              <strong>{recognitionText}</strong>
            </div>
            <div>
              <span>Nước cuối</span>
              <strong>{position.last_move_san ?? "—"}</strong>
            </div>
            <div>
              <span>Lượt</span>
              <strong>{position.fullmove_number}</strong>
            </div>
          </div>
        </section>

        <AnalysisPanel analysis={analysis} />
      </div>

      {notice && <div className={`toast ${notice.error ? "error" : "success"}`}>{notice.text}</div>}
    </main>
  );
}

