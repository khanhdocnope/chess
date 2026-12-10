import type { Analysis, Evaluation } from "../types";

function formatEvaluation(evaluation: Evaluation | null): string {
  if (!evaluation) return "—";
  if (evaluation.type === "mate") return evaluation.value > 0 ? `M${evaluation.value}` : `−M${Math.abs(evaluation.value)}`;
  const pawns = evaluation.value / 100;
  return `${pawns >= 0 ? "+" : ""}${pawns.toFixed(2)}`;
}

export function AnalysisPanel({ analysis }: { analysis: Analysis | null }) {
  return (
    <section className="panel analysis-panel">
      <div className="panel-heading">
        <div>
          <span className="eyebrow">03 · Stockfish</span>
          <h2>Phân tích</h2>
        </div>
        {analysis && <span className="latency">{analysis.latency_ms} ms</span>}
      </div>

      <div className="best-move-card">
        <span>Nước tốt nhất</span>
        <strong>{analysis?.san ?? "—"}</strong>
        <code>{analysis?.best_move ?? "Đang chờ vị trí"}</code>
        <div className="evaluation">{formatEvaluation(analysis?.evaluation ?? null)}</div>
      </div>

      <div className="engine-meta">
        <span>Depth <strong>{analysis?.depth ?? "—"}</strong></span>
        <span>Nodes <strong>{analysis?.nodes?.toLocaleString("vi-VN") ?? "—"}</strong></span>
      </div>

      <div className="variations">
        <span className="section-label">Các phương án</span>
        {analysis?.lines?.length ? (
          analysis.lines.map((line) => (
            <div className="variation" key={line.rank}>
              <span className="variation-rank">{line.rank}</span>
              <strong>{line.san ?? line.move}</strong>
              <span className="variation-pv">{line.pv.slice(0, 7).join(" ")}</span>
              <span className="variation-score">{formatEvaluation(line.evaluation)}</span>
            </div>
          ))
        ) : (
          <div className="empty-analysis">Kết quả sẽ xuất hiện sau khi Stockfish nhận được vị trí.</div>
        )}
      </div>
    </section>
  );
}

