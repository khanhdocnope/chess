export type Color = "white" | "black";

export interface Position {
  fen: string;
  board_fen: string;
  turn: Color;
  fullmove_number: number;
  halfmove_clock: number;
  last_move: string | null;
  last_move_san: string | null;
  game_over: boolean;
  outcome: string | null;
}

export interface Evaluation {
  type: "cp" | "mate";
  value: number;
}

export interface AnalysisLine {
  rank: number;
  move: string | null;
  san: string | null;
  evaluation: Evaluation | null;
  depth: number | null;
  nodes: number | null;
  nps: number | null;
  pv: string[];
}

export interface Analysis {
  type: "analysis";
  analysis_id: string;
  fen: string;
  best_move: string | null;
  san: string | null;
  evaluation: Evaluation | null;
  depth: number | null;
  nodes: number | null;
  pv: string[];
  lines: AnalysisLine[];
  latency_ms: number;
}

export interface EngineStatus {
  available: boolean;
  running: boolean;
  path: string | null;
  threads: number;
  hash_mb: number;
}

