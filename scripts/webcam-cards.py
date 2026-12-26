#!/usr/bin/env python3
"""Draws what the programs of a computer see in place of a phone's camera while it shows nothing."""
import pathlib
from PIL import Image, ImageDraw, ImageFont

root = pathlib.Path(__file__).resolve().parent.parent
to = root / "crates/wunoo-desktop/ui/webcam"
NIGHT, PALE, MARIGOLD, ON, SLATE = "#0d1022", "#c3c8e2", "#ffb524", "#2a1c00", "#272c54"
S = 3  # Drawn larger, so that edges are smooth.


def font(name, size):
    return ImageFont.truetype(root / f"assets/fonts/FamiljenGrotesk-{name}.ttf", size * S)


def card(name, title, text, on):
    i = Image.new("RGB", (1280 * S, 720 * S), NIGHT)
    d = ImageDraw.Draw(i)
    # The same sign as everywhere else for something that is on another device.
    side, top = 132, 196
    x = 640 - side / 2
    d.rounded_rectangle([x * S, top * S, (x + side) * S, (top + side) * S], 40 * S, MARIGOLD if on else SLATE)
    ink, u = ON if on else PALE, side / 24 / 2 * S
    ox, oy = 640 * S - 12 * u, (top + side / 2) * S - 12 * u
    p = lambda x, y: (ox + x * u, oy + y * u)
    line = round(2 * u)
    d.rounded_rectangle([*p(1.5, 5), *p(16, 19)], 3.5 * u, outline=ink, width=line)
    lens = [p(15, 10.8), p(21.5, 7.5), p(21.5, 16.5), p(15, 13.2)]
    d.line(lens, ink, line, joint="curve")
    for c in lens[1:3]:
        d.ellipse([c[0] - line / 2, c[1] - line / 2, c[0] + line / 2, c[1] + line / 2], ink)
    d.text((640 * S, 416 * S), title, "#ffffff", font("Bold", 58), "mm")
    d.text((640 * S, 482 * S), text, PALE, font("Regular", 31), "mm")
    i = i.resize((1280, 720), Image.LANCZOS).quantize(64, dither=Image.Dither.NONE)
    i.save(to / f"{name}.png", optimize=True)


card("asks", "Say yes on your phone", "It asks whether this computer may use its camera.", True)
card("away", "No phone within reach", "Open Wunoo on the phone whose camera you want here.", False)
card("over", "Your phone's camera is off", "Turn it on again in Wunoo.", False)
card("lost", "One moment", "The link to your phone broke off. Its camera comes back by itself.", False)
