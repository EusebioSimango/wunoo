#!/usr/bin/env python3
"""Turns the desktop's SVG icons into Android vector drawables, so both apps draw
the same shapes. Handles only what those icons use."""
import pathlib, re, xml.etree.ElementTree as ET
root = pathlib.Path(__file__).resolve().parent.parent
src = root / "crates/wunoo-desktop/ui/icons"
dst = root / "apps/android/app/src/main/res/drawable"
def path(e):
    g = lambda k, d=0: float(e.get(k, d)); t = e.tag.split("}")[1]
    if t == "path": return re.sub(r"(?<=[a-zA-Z0-9])(-)", r" \1", e.get("d"))
    if t == "circle":
        r = g("r"); return f"M{g('cx')-r},{g('cy')} a{r},{r} 0 1,0 {2*r},0 a{r},{r} 0 1,0 {-2*r},0z"
    x, y, w, h, r = g("x"), g("y"), g("width"), g("height"), g("rx")
    return (f"M{x+r},{y} h{w-2*r} a{r},{r} 0 0 1 {r},{r} v{h-2*r} a{r},{r} 0 0 1 {-r},{r} "
            f"h{-(w-2*r)} a{r},{r} 0 0 1 {-r},{-r} v{-(h-2*r)} a{r},{r} 0 0 1 {r},{-r}z")
for f in sorted(src.glob("*.svg")):
    svg = ET.parse(f).getroot(); stroke = svg.get("stroke")
    out = ['<vector xmlns:android="http://schemas.android.com/apk/res/android" android:width="24dp" android:height="24dp" android:viewportWidth="24" android:viewportHeight="24">']
    for e in svg:
        style = ('android:strokeColor="#FFF" android:strokeWidth="2" android:strokeLineCap="round" android:strokeLineJoin="round"'
                 if stroke else 'android:fillColor="#FFF"')
        out.append(f'    <path {style} android:pathData="{path(e)}"/>')
    (dst / f"ic_{f.stem}.xml").write_text("\n".join(out + ["</vector>", ""]))
