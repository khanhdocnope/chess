"""Sua loi mojibake do PowerShell Get-Content/Set-Content lam hong UTF-8.

Moi byte UTF-8 goc bi doc nhu Windows-1252 roi ghi lai thanh UTF-8.
Script dao nguoc qua trinh do theo tung dong va chi ghi khi giai ma UTF-8 thanh cong.
"""
from __future__ import annotations

import pathlib
import sys


def byte_for(ch: str) -> bytes:
    o = ord(ch)
    if o < 256:
        return bytes([o])
    try:
        return ch.encode("cp1252")
    except UnicodeEncodeError:
        return ch.encode("utf-8")


def fix_line(line: str) -> str:
    raw = b"".join(byte_for(ch) for ch in line)
    try:
        out = raw.decode("utf-8")
    except UnicodeDecodeError:
        return line
    return out


MARKERS = ("Ã", "á»", "áº", "â€", "Æ°", "Ä‘", "á»‹", "á»‡", "áº¥")


def looks_corrupt(line: str) -> bool:
    return any(m in line for m in MARKERS)


def main() -> int:
    roots = [pathlib.Path("src")]
    changed = 0
    remaining = 0
    for root in roots:
        for path in root.rglob("*.rs"):
            text = path.read_text(encoding="utf-8-sig")
            lines = text.splitlines(keepends=True)
            fixed_lines = []
            file_changed = False
            for line in lines:
                if looks_corrupt(line):
                    new = fix_line(line)
                    if new != line:
                        file_changed = True
                    if looks_corrupt(new):
                        remaining += 1
                        print(f"CON: {path}: {new.rstrip()}")
                    fixed_lines.append(new)
                else:
                    fixed_lines.append(line)
            if file_changed:
                path.write_text("".join(fixed_lines), encoding="utf-8")
                changed += 1
                print(f"SUA: {path}")
    print(f"xong: {changed} file, {remaining} dong con loi")
    return 0 if remaining == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
