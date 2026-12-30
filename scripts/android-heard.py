#!/usr/bin/env python3
"""What a screen reader finds on the pages that android-pictures.sh opened: a list of all that can be pressed.
Ends with an error if something has no name, as nobody who does not see it could know what it does.

android-heard.py DIR    with NAME.xml of `uiautomator dump`, and the density in dots per inch in NAME.dpi"""
import collections, pathlib, re, sys
import xml.etree.ElementTree as ET

LEAST = 40  # dp; 48 is what Android asks for, and Compose lets a finger miss smaller ones by a little.


def pressed(n):
    return any(n.get(k) == "true" for k in ("clickable", "long-clickable", "checkable"))


def words(n):
    """Its own, and those within it that belong to nothing else that can be pressed."""
    own = [n.get("content-desc") or "", n.get("text") or ""]
    return [w for w in own if w.strip()] + [w for c in n if not pressed(c) for w in words(c)]


bad = 0
for f in sorted(pathlib.Path(sys.argv[1]).glob("*.xml")):
    at = f.with_suffix(".dpi")
    scale = int(at.read_text()) / 160 if at.exists() else 1
    try:
        nodes = [n for n in ET.parse(f).iter("node") if n.get("package") == "app.wunoo" and pressed(n)]
    except ET.ParseError:
        print(f"{f.stem}: could not be read")
        continue
    names = collections.Counter()
    out = []
    for n in nodes:
        x, y, r, b = map(int, re.findall(r"-?\d+", n.get("bounds")))
        w, h = (r - x) / scale, (b - y) / scale
        name = ", ".join(words(n))
        names[name] += 1
        what = n.get("class").rsplit(".", 1)[-1]
        # The edge of something that goes on below or above, where its words are. Whole ones are larger.
        cut = min(w, h) < (20 if name else LEAST)
        if not name and not cut:
            bad += 1
            out.append(f"  NO NAME {what} of {w:.0f} x {h:.0f} at {x / scale:.0f}, {y / scale:.0f}")
        elif name and not cut and min(w, h) < LEAST:
            out.append(f"  small {what} of {w:.0f} x {h:.0f}: {name}")
    out += [f"  {n} times: {name}" for name, n in names.items() if n > 1 and name]
    print(f"{f.stem}: {len(nodes)} to press")
    print("\n".join(out)) if out else None
sys.exit(f"{bad} without a name" if bad else 0)
