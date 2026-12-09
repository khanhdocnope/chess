"""Extract puzzles/openings/glyph templates from the original Python sources into JSON assets for Rust."""
import json, sys, dataclasses
sys.stdout.reconfigure(encoding="utf-8", errors="replace")
from pathlib import Path

SRC = Path(r"D:\Dowload\chess\_src\duckchess-main\backend\app")
OUT = Path(r"D:\Dowload\chess\assets")
OUT.mkdir(parents=True, exist_ok=True)
sys.path.insert(0, str(SRC))

# --- tactics puzzles ---
import importlib.util
def load_mod(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod

tactics = load_mod("tactics_data", SRC / "desktop" / "tactics_data.py")
puzzles = [dataclasses.asdict(p) for p in tactics.TACTIC_PUZZLES]
for p in puzzles:
    p["solution"] = list(p["solution"])
print(f"puzzles: {len(puzzles)} categories={list(tactics.TACTIC_CATEGORIES)}")
(OUT / "puzzles.json").write_text(json.dumps(
    {"categories": list(tactics.TACTIC_CATEGORIES), "puzzles": puzzles}, ensure_ascii=False, indent=1), encoding="utf-8")

# --- openings ---
openings_mod = load_mod("openings", SRC / "desktop" / "openings.py")
def book_dump(lines_dict):
    out = {}
    for k, lines in lines_dict.items():
        out[k] = [list(l) for l in lines]
    return out

data = {
    "white": [{"label": l, "key": k} for l, k in openings_mod.WHITE_OPENINGS],
    "black": [{"label": l, "key": k} for l, k in openings_mod.BLACK_OPENINGS],
    "warning_keys": sorted(openings_mod.WARNING_OPENING_KEYS),
    "white_lines": book_dump(openings_mod._WHITE_BOOK_LINES),
    "black_lines": book_dump(openings_mod._BLACK_BOOK_LINES),
}
(OUT / "openings.json").write_text(json.dumps(data, ensure_ascii=False, indent=1), encoding="utf-8")
print(f"openings: white={len(data['white'])} black={len(data['black'])} wlines={len(data['white_lines'])} blines={len(data['black_lines'])}")

# verify all book lines legal with python-chess
import chess
def check(lines_dict, name):
    bad = 0
    for key, lines in lines_dict.items():
        for line in lines:
            b = chess.Board()
            for uci in line:
                m = chess.Move.from_uci(uci)
                if m not in b.legal_moves:
                    print(f"ILLEGAL {name}/{key}: {uci} in {' '.join(line)}"); bad += 1; break
                b.push(m)
    return bad
bad = check(openings_mod._WHITE_BOOK_LINES, "W") + check(openings_mod._BLACK_BOOK_LINES, "B")
print(f"illegal book moves: {bad}")

# verify puzzles legal
badp = 0
for p in puzzles:
    b = chess.Board(p["fen"])
    for uci in p["solution"]:
        m = chess.Move.from_uci(uci)
        if m not in b.legal_moves:
            print(f"ILLEGAL puzzle {p['id']}: {uci}"); badp += 1; break
        b.push(m)
print(f"illegal puzzles: {badp}")

# --- glyph templates from seguisym.ttf via PIL ---
from PIL import Image, ImageDraw, ImageFont
import numpy as np
font_path = r"C:\Windows\Fonts\seguisym.ttf"
font = ImageFont.truetype(font_path, 48)
# white: U+2654..U+2659, black: U+265A..U+265F  order K Q R B N P
order = "KQRBNP"
templates = {}
for color, base in (("white", 0x2654), ("black", 0x265A)):
    for i, role in enumerate(order):
        ch = chr(base + i)
        img = Image.new("L", (64, 64), 0)
        d = ImageDraw.Draw(img)
        bbox = d.textbbox((0, 0), ch, font=font)
        w, h = bbox[2]-bbox[0], bbox[3]-bbox[1]
        d.text(((64-w)//2 - bbox[0], (64-h)//2 - bbox[1]), ch, font=font, fill=255)
        small = np.asarray(img.resize((16, 16), Image.LANCZOS), dtype=np.float32) / 255.0
        templates[f"{color}_{role}"] = [round(float(v), 4) for v in small.flatten()]
        print(f"glyph {color}_{role} {ch} cover={float((small>0.1).mean()):.2f}")
(OUT / "glyph_templates.json").write_text(json.dumps({"size": 16, "templates": templates}, ensure_ascii=False), encoding="utf-8")
print("done ->", OUT)
