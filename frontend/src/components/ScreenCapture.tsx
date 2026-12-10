import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { Color } from "../types";

interface Selection {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface Props {
  fen: string;
  orientation: Color;
  onMessage: (message: string, isError?: boolean) => void;
}

const DEFAULT_SELECTION: Selection = { x: 0.2, y: 0.05, width: 0.6, height: 0.6 };

function videoContentRect(video: HTMLVideoElement) {
  const boxWidth = video.clientWidth;
  const boxHeight = video.clientHeight;
  if (!video.videoWidth || !video.videoHeight || !boxWidth || !boxHeight) {
    return { x: 0, y: 0, width: boxWidth, height: boxHeight };
  }
  const scale = Math.min(boxWidth / video.videoWidth, boxHeight / video.videoHeight);
  const width = video.videoWidth * scale;
  const height = video.videoHeight * scale;
  return { x: (boxWidth - width) / 2, y: (boxHeight - height) / 2, width, height };
}

export function ScreenCapture({ fen, orientation, onMessage }: Props) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const overlayRef = useRef<HTMLCanvasElement>(null);
  const streamRef = useRef<MediaStream | null>(null);
  const sendingRef = useRef(false);
  const selectionRef = useRef<Selection>(DEFAULT_SELECTION);
  const dragStartRef = useRef<{ x: number; y: number } | null>(null);
  const [selection, setSelection] = useState<Selection>(DEFAULT_SELECTION);
  const [sharing, setSharing] = useState(false);
  const [running, setRunning] = useState(false);

  useEffect(() => {
    selectionRef.current = selection;
  }, [selection]);

  const drawOverlay = useCallback(() => {
    const canvas = overlayRef.current;
    const video = videoRef.current;
    if (!canvas || !video) return;
    const width = video.clientWidth;
    const height = video.clientHeight;
    if (!width || !height) return;
    const ratio = window.devicePixelRatio || 1;
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
    canvas.style.width = `${width}px`;
    canvas.style.height = `${height}px`;
    const context = canvas.getContext("2d");
    if (!context) return;
    context.scale(ratio, ratio);
    context.fillStyle = "rgba(5, 7, 5, 0.48)";
    context.fillRect(0, 0, width, height);
    const videoRect = videoContentRect(video);
    const rect = selectionRef.current;
    const x = videoRect.x + rect.x * videoRect.width;
    const y = videoRect.y + rect.y * videoRect.height;
    const w = rect.width * videoRect.width;
    const h = rect.height * videoRect.height;
    context.clearRect(x, y, w, h);
    context.strokeStyle = "#d9ff61";
    context.lineWidth = 2;
    context.strokeRect(x, y, w, h);
    context.fillStyle = "#d9ff61";
    context.font = "600 12px system-ui";
    context.fillText("VÙNG BÀN CỜ", x + 8, y + 18);
  }, []);

  useEffect(() => {
    drawOverlay();
    window.addEventListener("resize", drawOverlay);
    return () => window.removeEventListener("resize", drawOverlay);
  }, [drawOverlay, selection, sharing]);

  const stopShare = useCallback(() => {
    setRunning(false);
    streamRef.current?.getTracks().forEach((track) => track.stop());
    streamRef.current = null;
    if (videoRef.current) videoRef.current.srcObject = null;
    setSharing(false);
  }, []);

  useEffect(() => stopShare, [stopShare]);

  async function startShare() {
    try {
      const stream = await navigator.mediaDevices.getDisplayMedia({
        video: { frameRate: { ideal: 15, max: 30 } },
        audio: false,
      });
      streamRef.current = stream;
      const video = videoRef.current;
      if (!video) return;
      video.srcObject = stream;
      await video.play();
      const sourceWidth = video.videoWidth || 640;
      const sourceHeight = video.videoHeight || 360;
      const side = Math.min(sourceWidth, sourceHeight) * 0.82;
      const next = {
        x: (sourceWidth - side) / 2 / sourceWidth,
        y: (sourceHeight - side) / 2 / sourceHeight,
        width: side / sourceWidth,
        height: side / sourceHeight,
      };
      setSelection(next);
      stream.getVideoTracks()[0].addEventListener("ended", stopShare);
      setSharing(true);
      onMessage("Đã chia sẻ màn hình. Kéo một khung vuông sát bốn cạnh bàn cờ.");
    } catch (error) {
      onMessage(error instanceof Error ? error.message : "Không thể chia sẻ màn hình", true);
    }
  }

  function captureFrame(): string | null {
    const video = videoRef.current;
    if (!video || video.readyState < HTMLMediaElement.HAVE_CURRENT_DATA) return null;
    const rect = selectionRef.current;
    const canvas = document.createElement("canvas");
    canvas.width = 576;
    canvas.height = 576;
    const context = canvas.getContext("2d");
    if (!context) return null;
    context.drawImage(
      video,
      rect.x * video.videoWidth,
      rect.y * video.videoHeight,
      rect.width * video.videoWidth,
      rect.height * video.videoHeight,
      0,
      0,
      canvas.width,
      canvas.height,
    );
    return canvas.toDataURL("image/jpeg", 0.88);
  }

  async function calibrate() {
    const imageData = captureFrame();
    if (!imageData) {
      onMessage("Chưa có khung hình để hiệu chỉnh", true);
      return;
    }
    try {
      setRunning(false);
      await api("/api/calibration", {
        method: "POST",
        body: JSON.stringify({ image_data: imageData, fen, orientation }),
      });
      onMessage("Hiệu chỉnh thành công. Có thể bắt đầu phân tích.");
    } catch (error) {
      onMessage(error instanceof Error ? error.message : "Hiệu chỉnh thất bại", true);
    }
  }

  useEffect(() => {
    if (!running) return;
    const timer = window.setInterval(async () => {
      if (sendingRef.current) return;
      const imageData = captureFrame();
      if (!imageData) return;
      sendingRef.current = true;
      try {
        await api("/api/capture/frame", {
          method: "POST",
          body: JSON.stringify({ image_data: imageData }),
        });
      } catch (error) {
        onMessage(error instanceof Error ? error.message : "Không gửi được khung hình", true);
        setRunning(false);
      } finally {
        sendingRef.current = false;
      }
    }, 125);
    return () => window.clearInterval(timer);
  }, [running, onMessage]);

  function pointerPosition(event: React.PointerEvent<HTMLCanvasElement>) {
    const canvasRect = event.currentTarget.getBoundingClientRect();
    const video = videoRef.current;
    const content = video ? videoContentRect(video) : { x: 0, y: 0, width: canvasRect.width, height: canvasRect.height };
    return {
      x: Math.max(0, Math.min(content.width, event.clientX - canvasRect.left - content.x)),
      y: Math.max(0, Math.min(content.height, event.clientY - canvasRect.top - content.y)),
      width: content.width,
      height: content.height,
    };
  }

  function onPointerDown(event: React.PointerEvent<HTMLCanvasElement>) {
    const point = pointerPosition(event);
    dragStartRef.current = { x: point.x, y: point.y };
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function onPointerMove(event: React.PointerEvent<HTMLCanvasElement>) {
    const start = dragStartRef.current;
    if (!start) return;
    const point = pointerPosition(event);
    const dx = point.x - start.x;
    const dy = point.y - start.y;
    const side = Math.max(24, Math.min(Math.abs(dx), Math.abs(dy)));
    const x = dx >= 0 ? start.x : start.x - side;
    const y = dy >= 0 ? start.y : start.y - side;
    const clampedX = Math.max(0, Math.min(point.width - side, x));
    const clampedY = Math.max(0, Math.min(point.height - side, y));
    setSelection({
      x: clampedX / point.width,
      y: clampedY / point.height,
      width: side / point.width,
      height: side / point.height,
    });
  }

  function onPointerUp(event: React.PointerEvent<HTMLCanvasElement>) {
    dragStartRef.current = null;
    event.currentTarget.releasePointerCapture(event.pointerId);
  }

  return (
    <section className="panel capture-panel">
      <div className="panel-heading">
        <div>
          <span className="eyebrow">01 · Nguồn hình</span>
          <h2>Chọn bàn cờ</h2>
        </div>
        <span className={`live-dot ${running ? "active" : ""}`}>{running ? "LIVE" : "IDLE"}</span>
      </div>

      <div className={`capture-stage ${sharing ? "sharing" : "empty"}`}>
        <video ref={videoRef} muted playsInline onLoadedMetadata={drawOverlay} />
        <canvas
          ref={overlayRef}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
        />
        {!sharing && (
          <div className="capture-placeholder">
            <span className="capture-icon">⌗</span>
            <strong>Chưa có nguồn hình</strong>
            <small>Chia sẻ cửa sổ đang hiển thị bàn cờ</small>
          </div>
        )}
      </div>

      <div className="button-row">
        {!sharing ? (
          <button className="button primary" onClick={startShare}>Chia sẻ màn hình</button>
        ) : (
          <button className="button ghost" onClick={stopShare}>Dừng chia sẻ</button>
        )}
        <button className="button ghost" onClick={calibrate} disabled={!sharing}>Hiệu chỉnh</button>
        <button
          className={`button ${running ? "danger" : "accent"}`}
          onClick={() => setRunning((value) => !value)}
          disabled={!sharing}
        >
          {running ? "Dừng phân tích" : "Bắt đầu phân tích"}
        </button>
      </div>
      <p className="hint">Kéo chuột để tạo vùng vuông chỉ chứa 8×8 ô. Khi hiệu chỉnh, bàn cờ phải khớp với FEN bên dưới.</p>
    </section>
  );
}

