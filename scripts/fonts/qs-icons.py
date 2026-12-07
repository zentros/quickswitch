"""Builds QS Launcher's fallback icon font: Fluent UI System Icons (MIT) glyphs placed at the
Segoe Fluent Icons code points the launcher uses, so the UI code is the same with either font.

Usage (needs fonttools): python qs-icons.py FluentSystemIcons-Regular.ttf FluentSystemIcons-Regular.json out.ttf
Both inputs are in github.com/microsoft/fluentui-system-icons/tree/main/fonts."""
import json, sys
from fontTools.ttLib import TTFont
from fontTools import subset
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen

SEGOE_TO_FLUENT = {
    0xE7E8: "power", 0xE713: "settings", 0xE768: "play", 0xE80F: "home", 0xE711: "dismiss",
    0xE8AB: "arrow_swap", 0xE7F4: "tv", 0xE708: "weather_moon", 0xE72C: "arrow_clockwise",
    0xE70F: "edit", 0xE895: "arrow_sync", 0xE74E: "save", 0xE7FC: "games", 0xE8A7: "window_new",
    0xE7F8: "laptop", 0xE8F1: "library", 0xE721: "search", 0xE896: "arrow_download",
    0xE767: "speaker_2", 0xE74F: "speaker_mute", 0xE7F5: "speaker_1", 0xE706: "brightness_high",
    0xE962: "cursor_click", 0xE750: "backspace",
    0xE734: "star", 0xE74D: "delete", 0xED1A: "eye_off", 0xE7B3: "eye", 0xE765: "keyboard",
    0xE90F: "wrench", 0xE946: "info", 0xE930: "checkmark_circle",
    0xE8B7: "folder", 0xE74A: "arrow_up", 0xE710: "add",
    **{0xE850 + i: f"battery_{i}" for i in range(10)}, 0xE83F: "battery_10",
}

src, names, out = sys.argv[1:4]
codes = json.load(open(names))
font = TTFont(src)
cmap = font.getBestCmap()
glyph_of = {}
for segoe, name in SEGOE_TO_FLUENT.items():
    cp = codes[f"ic_fluent_{name}_24_regular"]
    glyph_of[segoe] = cmap[cp]

opts = subset.Options()
opts.layout_features = []
opts.name_IDs = ["*"]
opts.notdef_outline = True
s = subset.Subsetter(opts)
s.populate(glyphs=sorted(set(glyph_of.values())))
s.subset(font)

# Fluent draws a 24-unit icon in a box 0.833 em wide, centred at (0.4167, 0.5) em; Segoe Fluent
# Icons fill the whole em, centred at (0.5, 0.5). Scale by 1.2 about the box centre so icons come
# out the same size and in the same place as Segoe's.
upem = font["head"].unitsPerEm
k = 1.2
cx, cy = 0.4167 * upem, 0.5 * upem
glyphs = font.getGlyphSet()
glyf = font["glyf"]
for name in set(glyph_of.values()):
    pen = TTGlyphPen(glyphs)
    glyphs[name].draw(TransformPen(pen, (k, 0, 0, k, upem / 2 - k * cx, upem / 2 - k * cy)))
    glyf[name] = pen.glyph()
    font["hmtx"][name] = (upem, glyf[name].xMin if hasattr(glyf[name], "xMin") else 0)
font["OS/2"].usWinAscent, font["OS/2"].usWinDescent = upem, 0

for table in font["cmap"].tables:
    if table.isUnicode():
        table.cmap = dict(glyph_of)
for rec in font["name"].names:
    if rec.nameID in (1, 3, 4, 6, 16):
        rec.string = "QS Icons" if rec.nameID != 6 else "QSIcons"
font.save(out)
print("glyphs", len(glyph_of), "->", out)
