import type { Color } from "../types";

const PIECES: Record<string, string> = {
  K: "♔",
  Q: "♕",
  R: "♖",
  B: "♗",
  N: "♘",
  P: "♙",
  k: "♚",
  q: "♛",
  r: "♜",
  b: "♝",
  n: "♞",
  p: "♟",
};

function expandBoardFen(boardFen: string): string[] {
  const squares: string[] = [];
  for (const rank of boardFen.split("/")) {
    for (const token of rank) {
      if (/\d/.test(token)) {
        squares.push(...Array(Number(token)).fill(""));
      } else {
        squares.push(token);
      }
    }
  }
  return squares.length === 64 ? squares : Array(64).fill("");
}

function indexToSquare(index: number): string {
  const row = Math.floor(index / 8);
  const col = index % 8;
  return `${"abcdefgh"[col]}${8 - row}`;
}

function arrowCoordinates(move: string | null, orientation: Color) {
  if (!move || move.length < 4) return null;
  const point = (square: string) => {
    const file = square.charCodeAt(0) - 97;
    const rank = Number(square[1]) - 1;
    if (orientation === "white") return { x: file + 0.5, y: 7 - rank + 0.5 };
    return { x: 7 - file + 0.5, y: rank + 0.5 };
  };
  return { from: point(move.slice(0, 2)), to: point(move.slice(2, 4)) };
}

interface Props {
  boardFen: string;
  orientation: Color;
  bestMove: string | null;
  lastMove: string | null;
}

export function ChessBoard({ boardFen, orientation, bestMove, lastMove }: Props) {
  const natural = expandBoardFen(boardFen);
  const indexes = Array.from({ length: 64 }, (_, index) =>
    orientation === "white" ? index : 63 - index,
  );
  const arrow = arrowCoordinates(bestMove, orientation);
  const lastSquares = lastMove ? [lastMove.slice(0, 2), lastMove.slice(2, 4)] : [];

  return (
    <div className="board-shell">
      <div className="chess-board" aria-label="Bàn cờ hiện tại">
        {indexes.map((naturalIndex, visualIndex) => {
          const row = Math.floor(visualIndex / 8);
          const col = visualIndex % 8;
          const square = indexToSquare(naturalIndex);
          const piece = natural[naturalIndex];
          return (
            <div
              className={`square ${(row + col) % 2 ? "dark" : "light"} ${
                lastSquares.includes(square) ? "last" : ""
              }`}
              key={square}
              data-square={square}
            >
              {col === 0 && <span className="rank-label">{square[1]}</span>}
              {row === 7 && <span className="file-label">{square[0]}</span>}
              {piece && (
                <span className={`piece ${piece === piece.toUpperCase() ? "white-piece" : "black-piece"}`}>
                  {PIECES[piece]}
                </span>
              )}
            </div>
          );
        })}
        {arrow && (
          <svg className="move-arrow" viewBox="0 0 8 8" preserveAspectRatio="none">
            <defs>
              <marker id="arrowhead" markerWidth="0.55" markerHeight="0.55" refX="0.44" refY="0.275" orient="auto">
                <polygon points="0 0, 0.55 0.275, 0 0.55" fill="currentColor" />
              </marker>
            </defs>
            <line
              x1={arrow.from.x}
              y1={arrow.from.y}
              x2={arrow.to.x}
              y2={arrow.to.y}
              markerEnd="url(#arrowhead)"
            />
          </svg>
        )}
      </div>
    </div>
  );
}

