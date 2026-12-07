"""Draws the cover art of the sample games in scripts/preview/library.toml (original artwork,
made here from shapes and gradients). The covers are committed; run this only to change them.

    python scripts/preview/make-covers.py      (needs Pillow and numpy; uses Windows' fonts)
"""

import math
import random
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

W, H = 600, 900
OUT = Path(__file__).parent / "covers"
FONTS = Path("C:/Windows/Fonts")


def font(name, size):
    return ImageFont.truetype(str(FONTS / name), size)


def gradient(top, bottom, h=H, w=W, curve=1.0):
    t = np.linspace(0, 1, h)[:, None] ** curve
    top, bottom = np.array(top, float), np.array(bottom, float)
    rows = top + (bottom - top) * t
    return Image.fromarray(np.repeat(rows[:, None, :], w, axis=1).astype(np.uint8).reshape(h, w, 3))


def glow(img, xy, radius, colour, strength=1.0):
    layer = Image.new("RGB", img.size, (0, 0, 0))
    d = ImageDraw.Draw(layer)
    x, y = xy
    d.ellipse([x - radius, y - radius, x + radius, y + radius], fill=colour)
    layer = layer.filter(ImageFilter.GaussianBlur(radius * 0.9))
    a = np.asarray(img, float) + np.asarray(layer, float) * strength
    return Image.fromarray(np.clip(a, 0, 255).astype(np.uint8))


def ridge(rng, y0, amp, rough, step=6):
    pts, y = [], y0
    for x in range(-step, W + 2 * step, step):
        y += rng.uniform(-rough, rough)
        y = y0 + max(-amp, min(amp, y - y0))
        pts.append((x, y))
    return pts + [(W + step, H), (-step, H)]


def finish(img, title, sub, colour, title_font="bahnschrift.ttf", size=86, y=None, shadow=(0, 0, 0), shade_k=200, sub_colour=(225, 225, 230)):
    # A darker band at the bottom so the title reads, film grain, and the title itself.
    shade = gradient((0, 0, 0), (0, 0, 0))
    mask = Image.fromarray((np.clip((np.linspace(-0.6, 1, H) ** 3), 0, 1) * shade_k)[:, None].repeat(W, 1).astype(np.uint8))
    img = Image.composite(shade, img, mask)
    grain = np.random.default_rng(7).normal(0, 6, (H, W, 1))
    img = Image.fromarray(np.clip(np.asarray(img, float) + grain, 0, 255).astype(np.uint8))
    d = ImageDraw.Draw(img)
    lines = title.split("\n")
    f = font(title_font, size)
    y = y if y is not None else H - 70 - len(lines) * (size + 4) - 40
    for line in lines:
        tw = d.textlength(line, font=f)
        layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
        ImageDraw.Draw(layer).text(((W - tw) / 2, y + 4), line, font=f, fill=shadow + (170,))
        img.paste(layer.filter(ImageFilter.GaussianBlur(6)), (0, 0), layer.filter(ImageFilter.GaussianBlur(6)))
        d = ImageDraw.Draw(img)
        d.text(((W - tw) / 2, y), line, font=f, fill=colour)
        y += size + 4
    fs = font("segoeuil.ttf", 26)
    sw = d.textlength(sub, font=fs)
    d.text(((W - sw) / 2, y + 14), sub, font=fs, fill=sub_colour)
    return img


def red_planet_racing():
    rng = random.Random(1)
    img = gradient((40, 8, 30), (255, 120, 60), curve=0.8)
    img = glow(img, (300, 420), 150, (255, 200, 120), 1.2)
    d = ImageDraw.Draw(img)
    d.ellipse([200, 320, 400, 520], fill=(255, 226, 170))
    for i, (y0, c) in enumerate([(520, (150, 40, 30)), (590, (110, 25, 25)), (680, (70, 14, 20))]):
        d.polygon(ridge(rng, y0, 40 - i * 8, 9), fill=c)
    # The track: two rails running to the horizon, and light trails.
    d.polygon([(300, 560), (310, 560), (520, 900), (80, 900)], fill=(45, 10, 18))
    for k in range(9):
        t = k / 9
        y = 560 + (900 - 560) * t**1.6
        hw = 5 + 215 * t**1.6
        d.line([(300 - hw * 0.15, y), (300 + hw * 0.15, y)], fill=(255, 200, 90), width=max(1, int(6 * t)))
    trails = Image.new("RGB", img.size)
    td = ImageDraw.Draw(trails)
    for x0, c in [(-40, (255, 60, 80)), (40, (80, 200, 255))]:
        td.line([(300 + x0 * 0.1, 565), (300 + x0 * 5.5, 900)], fill=c, width=10)
    img = Image.fromarray(np.clip(np.asarray(img, float) + np.asarray(trails.filter(ImageFilter.GaussianBlur(5)), float) * 1.5, 0, 255).astype(np.uint8))
    return finish(img, "RED PLANET\nRACING", "Grand Prix of Mars", (255, 244, 230), size=84, y=60, shade_k=60)


def hollow_keep():
    rng = random.Random(2)
    img = gradient((8, 18, 26), (70, 110, 96), curve=1.3)
    img = glow(img, (430, 220), 70, (210, 230, 200), 1.0)
    d = ImageDraw.Draw(img)
    d.ellipse([395, 185, 465, 255], fill=(236, 242, 225))
    for i, (y0, c) in enumerate([(470, (30, 58, 52)), (560, (20, 40, 36))]):
        d.polygon(ridge(rng, y0, 50, 12), fill=c)
    # The keep on its hill.
    k = (14, 26, 26)
    d.polygon([(150, 470), (300, 380), (450, 470), (450, 900), (150, 900)], fill=(18, 34, 32))
    d.rectangle([235, 250, 365, 470], fill=k)
    d.rectangle([205, 300, 255, 470], fill=k)
    d.rectangle([345, 300, 395, 470], fill=k)
    for x in (205, 345):
        d.polygon([(x - 6, 300), (x + 25, 245), (x + 56, 300)], fill=k)
    d.polygon([(228, 250), (300, 150), (372, 250)], fill=k)
    for x in range(235, 366, 26):
        d.rectangle([x, 238, x + 13, 252], fill=k)
    for wx, wy in [(292, 300), (292, 360), (222, 340), (362, 340)]:
        d.rectangle([wx, wy, wx + 14, wy + 22], fill=(255, 200, 110))
    img = glow(img, (300, 340), 60, (120, 80, 20), 0.6)
    # Fir trees in front, then mist.
    d = ImageDraw.Draw(img)
    for _ in range(60):
        x, y, s = rng.uniform(-20, W + 20), rng.uniform(560, 760), rng.uniform(40, 110)
        d.polygon([(x, y - s), (x - s * 0.3, y), (x + s * 0.3, y)], fill=(8, 20, 18))
    mist = gradient((0, 0, 0), (0, 0, 0))
    mist_mask = Image.new("L", img.size, 0)
    ImageDraw.Draw(mist_mask).rectangle([0, 520, W, 640], fill=90)
    img = Image.composite(Image.new("RGB", img.size, (150, 180, 170)), img, mist_mask.filter(ImageFilter.GaussianBlur(40)))
    return finish(img, "HOLLOW\nKEEP", "A tale of the last watch", (236, 242, 225), title_font="seguibl.ttf", size=92)


def starfall_tactics():
    rng = random.Random(3)
    img = gradient((6, 6, 26), (60, 30, 110), curve=1.1)
    d = ImageDraw.Draw(img)
    for _ in range(420):
        x, y, r = rng.uniform(0, W), rng.uniform(0, H), rng.choice([0.6, 0.8, 1, 1.2, 1.8])
        b = rng.randint(150, 255)
        d.ellipse([x - r, y - r, x + r, y + r], fill=(b, b, min(255, b + 20)))
    img = glow(img, (300, 900), 420, (90, 60, 200), 0.9)
    d = ImageDraw.Draw(img)
    d.ellipse([-300, 640, 900, 1640], fill=(20, 16, 54))
    img = glow(img, (300, 660), 80, (120, 160, 255), 0.5)
    streaks = Image.new("RGB", img.size)
    sd = ImageDraw.Draw(streaks)
    for _ in range(7):
        x, y, n = rng.uniform(60, 600), rng.uniform(40, 420), rng.uniform(120, 260)
        sd.line([(x, y), (x - n * 0.6, y + n)], fill=(255, 210, 140), width=3)
        sd.ellipse([x - n * 0.6 - 6, y + n - 6, x - n * 0.6 + 6, y + n + 6], fill=(255, 240, 200))
    img = Image.fromarray(np.clip(np.asarray(img, float) + np.asarray(streaks.filter(ImageFilter.GaussianBlur(2)), float) + np.asarray(streaks.filter(ImageFilter.GaussianBlur(10)), float), 0, 255).astype(np.uint8))
    # A hex grid on the planet: the tactics board.
    d = ImageDraw.Draw(img)
    for row in range(5):
        for col in range(9):
            cx, cy = col * 70 + (35 if row % 2 else 0) + 10, 700 + row * 60
            pts = [(cx + 32 * math.cos(math.radians(a)), cy + 20 * math.sin(math.radians(a))) for a in range(30, 390, 60)]
            d.polygon(pts, outline=(110, 120, 230))
    return finish(img, "STARFALL\nTACTICS", "Command the falling fleet", (230, 232, 255), size=88)


def lantern_bay():
    rng = random.Random(4)
    sky = gradient((24, 20, 60), (250, 150, 110), h=480, curve=1.2)
    sea = gradient((60, 40, 80), (12, 14, 36), h=420)
    img = Image.new("RGB", (W, H))
    img.paste(sky, (0, 0))
    img.paste(sea, (0, 480))
    img = glow(img, (300, 470), 120, (255, 160, 90), 0.9)
    d = ImageDraw.Draw(img)
    # Hills and a town along the shore.
    d.polygon(ridge(rng, 420, 30, 7), fill=(40, 28, 60))
    d.rectangle([0, 455, W, 480], fill=(30, 22, 48))
    lights = []
    for x in range(10, W, 34):
        h = rng.randint(20, 60)
        d.rectangle([x, 470 - h, x + 26, 482], fill=(26, 18, 40))
        if rng.random() < 0.7:
            lights.append((x + 13, 470 - h + 12))
    # Lanterns floating up, and their reflections.
    glows = Image.new("RGB", img.size)
    gd = ImageDraw.Draw(glows)
    for _ in range(26):
        x, y = rng.uniform(20, W - 20), rng.uniform(80, 440)
        s = rng.uniform(5, 11)
        gd.rounded_rectangle([x - s, y - s * 1.3, x + s, y + s * 1.3], radius=s * 0.5, fill=(255, 190, 90))
    for x, y in lights:
        gd.rectangle([x - 3, y - 3, x + 3, y + 3], fill=(255, 210, 120))
        for k in range(6):
            gd.line([(x - 6 + rng.uniform(-3, 3), 500 + k * 22), (x + 6 + rng.uniform(-3, 3), 500 + k * 22)], fill=(200, 140, 80), width=2)
    img = Image.fromarray(np.clip(np.asarray(img, float) + np.asarray(glows, float) * 0.9 + np.asarray(glows.filter(ImageFilter.GaussianBlur(12)), float) * 1.4, 0, 255).astype(np.uint8))
    d = ImageDraw.Draw(img)
    # A small boat.
    d.polygon([(230, 600), (370, 600), (350, 625), (250, 625)], fill=(14, 10, 24))
    d.line([(300, 600), (300, 520)], fill=(14, 10, 24), width=4)
    d.polygon([(302, 525), (302, 595), (350, 595)], fill=(20, 16, 34))
    img = glow(img, (300, 560), 14, (255, 190, 90), 1.4)
    return finish(img, "LANTERN\nBAY", "Light the way home", (255, 236, 210), title_font="seguibl.ttf", size=92)


def iron_orchard():
    rng = random.Random(5)
    img = gradient((18, 40, 48), (240, 140, 70), curve=1.6)
    img = glow(img, (300, 560), 160, (255, 170, 80), 0.8)
    d = ImageDraw.Draw(img)
    d.polygon(ridge(rng, 600, 20, 5), fill=(30, 36, 40))

    def tree(x, base, s, c):
        d.line([(x, base), (x, base - 140 * s)], fill=c, width=int(10 * s))
        for depth, (ang, ln) in enumerate([(-40, 90), (35, 80), (-70, 60), (70, 65), (-15, 70), (15, 75)]):
            y = base - (60 + depth * 14) * s
            ex = x + math.sin(math.radians(ang)) * ln * s
            ey = y - math.cos(math.radians(ang)) * ln * s
            d.line([(x, y), (ex, ey)], fill=c, width=max(2, int(5 * s)))
            r = 13 * s
            d.ellipse([ex - r, ey - r, ex + r, ey + r], outline=c, width=max(2, int(4 * s)))
            d.ellipse([ex - r * 0.35, ey - r * 0.35, ex + r * 0.35, ey + r * 0.35], fill=c)

    for x, s, c in [(110, 0.9, (40, 46, 50)), (490, 1.0, (40, 46, 50)), (300, 1.5, (16, 20, 24)), (40, 1.3, (16, 20, 24)), (570, 1.2, (16, 20, 24))]:
        tree(x, 760 if s > 1.1 else 640, s, c)
    d.rectangle([0, 740, W, H], fill=(12, 14, 18))
    for x in range(0, W, 40):
        d.line([(x, 740), (x + 20, 760)], fill=(40, 30, 26), width=3)
    return finish(img, "IRON\nORCHARD", "Grow steel. Harvest fire.", (255, 222, 190), size=92)


def paper_skies():
    rng = random.Random(6)
    img = gradient((120, 190, 240), (255, 214, 200), curve=0.9)
    img = glow(img, (450, 200), 90, (255, 250, 220), 0.7)
    d = ImageDraw.Draw(img)

    def cloud(x, y, s, c):
        for dx, dy, r in [(0, 0, 50), (45, 10, 40), (-45, 12, 38), (20, -25, 40), (-20, -20, 34)]:
            d.ellipse([x + (dx - r) * s, y + (dy - r) * s, x + (dx + r) * s, y + (dy + r) * s], fill=c)
        d.rectangle([x - 80 * s, y + 10 * s, x + 80 * s, y + 50 * s], fill=c)

    for y0, c in [(620, (236, 230, 246)), (700, (250, 246, 252)), (790, (255, 255, 255))]:
        for _ in range(6):
            cloud(rng.uniform(0, W), y0 + rng.uniform(-20, 20), rng.uniform(1.0, 1.6), c)
    for _ in range(3):
        cloud(rng.uniform(40, W - 40), rng.uniform(140, 360), rng.uniform(0.5, 0.8), (255, 255, 255))

    def plane(x, y, s, ang):
        pts = [(0, 0), (-90, -26), (-62, 0), (-90, 30)]
        a = math.radians(ang)
        tp = [(x + (px * math.cos(a) - py * math.sin(a)) * s, y + (px * math.sin(a) + py * math.cos(a)) * s) for px, py in pts]
        d.polygon([tp[0], tp[1], tp[2]], fill=(255, 255, 255))
        d.polygon([tp[0], tp[2], tp[3]], fill=(214, 220, 236))
        d.line([tp[0], tp[2]], fill=(170, 180, 205), width=2)

    for x, y, s, a in [(420, 330, 1.6, -18), (200, 210, 0.9, -8), (520, 520, 0.7, -25), (130, 430, 0.6, -12)]:
        for k in range(14):
            d.ellipse([x - 120 * s - k * 14 * s, y + 30 * s + k * 4 * s, x - 116 * s - k * 14 * s, y + 34 * s + k * 4 * s], fill=(255, 255, 255))
        plane(x, y, s, a)
    return finish(img, "PAPER\nSKIES", "Fold. Throw. Fly.", (44, 62, 120), title_font="seguibl.ttf", size=92, shadow=(255, 255, 255), shade_k=0, sub_colour=(70, 84, 130))


if __name__ == "__main__":
    OUT.mkdir(exist_ok=True)
    for name, make in [
        ("red-planet-racing", red_planet_racing),
        ("hollow-keep", hollow_keep),
        ("starfall-tactics", starfall_tactics),
        ("lantern-bay", lantern_bay),
        ("iron-orchard", iron_orchard),
        ("paper-skies", paper_skies),
    ]:
        make().save(OUT / f"{name}.jpg", quality=90)
        print("saved", name)
