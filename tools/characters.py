#!/usr/bin/env python3
"""Writes the list of characters for the character picker.

  tools/dev python3 tools/characters.py

Only characters the default font can show are listed: `fc-query` tells which. Names come
from the Unicode database of Python.
"""
import subprocess
import unicodedata
from pathlib import Path

FONT = "/usr/share/fonts/dejavu/DejaVuSans.ttf"
OUT = Path(__file__).resolve().parent.parent / "crates/rde-apps/data/characters.txt"
GROUPS = {
    "punctuation": [(0x21, 0x2F), (0x3A, 0x40), (0x5B, 0x60), (0x7B, 0x7E), (0xA1, 0xBF), (0x2010, 0x2027),
                    (0x2030, 0x205E), (0x2100, 0x214F), (0x2E18, 0x2E2E)],
    "currency": [(0x24, 0x24), (0xA2, 0xA5), (0x20A0, 0x20BF)],
    "math": [(0xB1, 0xB1), (0xB2, 0xB3), (0xB9, 0xB9), (0xD7, 0xD7), (0xF7, 0xF7), (0x2070, 0x209C), (0x2150, 0x2189),
             (0x2200, 0x22FF), (0x27C5, 0x27EF), (0x2A00, 0x2AFF)],
    "arrows": [(0x2190, 0x21FF), (0x27F0, 0x27FF), (0x2900, 0x297F), (0x2B00, 0x2B1A)],
    "shapes": [(0x2300, 0x23FF), (0x2460, 0x2469), (0x2500, 0x25FF), (0x2776, 0x2793)],
    "symbols": [(0x2600, 0x2775), (0x2794, 0x27BE), (0x2B1F, 0x2B54)],
    "smileys": [(0x2639, 0x263B), (0x1F311, 0x1F318), (0x1F42D, 0x1F435), (0x1F600, 0x1F64F)],
    "latin": [(0x41, 0x5A), (0x61, 0x7A), (0xAA, 0xAA), (0xBA, 0xBA), (0xC0, 0x24F), (0x250, 0x2AF), (0x1E00, 0x1EFF)],
    "greek": [(0x370, 0x3FF), (0x1F00, 0x1FFF)],
    "cyrillic": [(0x400, 0x52F)],
    "hebrew": [(0x5B0, 0x5F4), (0xFB1D, 0xFB4F)],
}


def main():
    text = subprocess.run(["fc-query", "--format", "%{charset}", FONT], check=True, capture_output=True, text=True).stdout
    known = set()
    for part in text.split():
        first, _, last = part.partition("-")
        known.update(range(int(first, 16), int(last or first, 16) + 1))
    lines = []
    for group, ranges in GROUPS.items():
        lines.append(f"# {group}")
        for first, last in ranges:
            for code in range(first, last + 1):
                char = chr(code)
                name = unicodedata.name(char, "")
                if code in known and name and unicodedata.category(char)[0] not in "CZ":
                    lines.append(f"{char} {name.lower()}")
    OUT.parent.mkdir(exist_ok=True)
    OUT.write_text("\n".join(lines) + "\n")
    print(f"{len(lines) - len(GROUPS)} characters, {OUT.stat().st_size // 1024} KB")


main()
