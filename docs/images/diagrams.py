"""Draws the README's diagrams as SVG files next to this script.

    python docs/images/diagrams.py

Each diagram is a dark card, like QS Launcher itself, so it reads on GitHub's light and dark
themes alike.
"""

from pathlib import Path
from xml.sax.saxutils import escape

OUT = Path(__file__).parent
FONT = "'Segoe UI', 'Segoe UI Variable', -apple-system, 'Helvetica Neue', Arial, sans-serif"
MONO = "'Cascadia Code', Consolas, 'SF Mono', Menlo, monospace"

BG, CARD, LINE, TEXT, DIM = "#0d1320", "#161e2e", "#2a3550", "#e8ecf4", "#93a0b8"
GREEN, BLUE, CYAN, INDIGO, AMBER, WIN, RED = "#3fb950", "#4c8dff", "#22c3d6", "#8b7cff", "#f5b83d", "#2b8ae6", "#ff6b6b"


class Svg:
    def __init__(self, w, h, title):
        self.w, self.h, self.parts = w, h, []
        self.title = title

    def add(self, s):
        self.parts.append(s)

    def text(self, x, y, s, size=15, fill=TEXT, weight=400, anchor="start", font=FONT, italic=False):
        style = ' font-style="italic"' if italic else ""
        self.add(
            f'<text x="{x}" y="{y}" font-family="{font}" font-size="{size}" font-weight="{weight}" '
            f'fill="{fill}" text-anchor="{anchor}"{style}>{escape(s)}</text>'
        )

    def box(self, x, y, w, h, fill=CARD, stroke=LINE, r=14, width=1.5, opacity=1):
        self.add(
            f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}" fill="{fill}" '
            f'fill-opacity="{opacity}" stroke="{stroke}" stroke-width="{width}"/>'
        )

    def node(self, x, y, w, h, title, sub=None, colour=BLUE, size=17):
        """A box with a coloured top edge, a title and an optional second line."""
        self.box(x, y, w, h, fill=CARD, stroke=colour, width=2)
        self.add(f'<rect x="{x + 1}" y="{y + 1}" width="{w - 2}" height="{h - 2}" rx="13" fill="url(#glow-{colour[1:]})"/>')
        cy = y + h / 2 + (size * 0.35 if not sub else -2)
        self.text(x + w / 2, cy, title, size=size, weight=600, anchor="middle")
        if sub:
            self.text(x + w / 2, cy + 22, sub, size=13, fill=DIM, anchor="middle")

    def arrow(self, d, colour=DIM, dashed=False, width=2):
        dash = ' stroke-dasharray="6 6"' if dashed else ""
        self.add(
            f'<path d="{d}" fill="none" stroke="{colour}" stroke-width="{width}"{dash} '
            f'marker-end="url(#arrow-{colour[1:]})" stroke-linecap="round" stroke-linejoin="round"/>'
        )

    def label(self, x, y, s, colour=DIM, anchor="middle", size=13):
        """Text on a small pill, for arrow labels."""
        w = len(s) * size * 0.56 + 18
        x0 = x - w / 2 if anchor == "middle" else (x if anchor == "start" else x - w)
        self.box(x0, y - size - 3, w, size + 12, fill=BG, stroke=LINE, r=(size + 12) / 2, width=1)
        self.text(x0 + w / 2, y + 1, s, size=size, fill=colour, anchor="middle")

    def save(self, name):
        colours = {GREEN, BLUE, CYAN, INDIGO, AMBER, WIN, RED, DIM, TEXT}
        defs = "".join(
            f'<marker id="arrow-{c[1:]}" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" '
            f'orient="auto-start-reverse"><path d="M0,1 L9,5 L0,9 z" fill="{c}"/></marker>'
            f'<linearGradient id="glow-{c[1:]}" x1="0" y1="0" x2="0" y2="1">'
            f'<stop offset="0" stop-color="{c}" stop-opacity="0.22"/><stop offset="0.6" stop-color="{c}" stop-opacity="0.04"/>'
            f'<stop offset="1" stop-color="{c}" stop-opacity="0"/></linearGradient>'
            for c in colours
        )
        svg = (
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{self.w}" height="{self.h}" viewBox="0 0 {self.w} {self.h}" '
            f'role="img" aria-label="{escape(self.title)}"><title>{escape(self.title)}</title><defs>{defs}</defs>'
            f'<rect width="{self.w}" height="{self.h}" rx="20" fill="{BG}"/>' + "".join(self.parts) + "</svg>"
        )
        (OUT / name).write_text(svg, encoding="utf-8")
        print("saved", name)


def heading(s, x, y, title, sub=None):
    s.text(x, y, title, size=20, weight=700)
    if sub:
        s.text(x, y + 24, sub, size=14, fill=DIM)


def lifecycle():
    s = Svg(1100, 470, "A game's life in QuickSwitch")
    heading(s, 36, 46, "A game's life", "It's never closed to switch away: it's paused in place, and its memory waits on disk.")
    bw, bh, y = 210, 92, 190
    px, fx, dx = 50, 445, 840
    s.node(px, y, bw, bh, "Playing", "full speed", GREEN)
    s.node(fx, y, bw, bh, "Frozen", "no CPU, no GPU, muted", BLUE)
    s.node(dx, y, bw, bh, "On disk", "RAM given back", CYAN)
    s.node(fx, 370, bw, 80, "Hibernated", "the PC is off", INDIGO)
    # Playing <-> Frozen
    s.arrow(f"M{px + bw + 6},{y + 34} L{fx - 8},{y + 34}", BLUE)
    s.label((px + bw + fx) / 2, y + 8, "Alt+F5 · Guide · sleep", BLUE)
    s.arrow(f"M{fx - 6},{y + bh - 26} L{px + bw + 8},{y + bh - 26}", GREEN)
    s.label((px + bw + fx) / 2, y + bh - 14, "Resume", GREEN)
    # Frozen -> On disk
    s.arrow(f"M{fx + bw + 6},{y + bh / 2} L{dx - 8},{y + bh / 2}", CYAN)
    s.label((fx + bw + dx) / 2, y + bh / 2 - 8, "RAM gets tight", CYAN)
    # On disk -> Playing, over the top
    s.arrow(f"M{dx + bw / 2},{y - 6} C{dx + bw / 2},{y - 70} {px + bw / 2},{y - 70} {px + bw / 2},{y - 8}", GREEN)
    s.label((px + dx + bw) / 2, y - 52, "Load the memory back, then resume", GREEN)
    # Frozen <-> Hibernated, On disk -> Hibernated
    s.arrow(f"M{fx + 70},{y + bh + 6} L{fx + 70},{362}", INDIGO)
    s.label(fx + 70, y + bh + 50, "Power off and keep my games", INDIGO, anchor="end")
    s.arrow(f"M{fx + bw - 70},{368} L{fx + bw - 70},{y + bh + 8}", BLUE)
    s.label(fx + bw - 70, y + bh + 50, "PC turned on", BLUE, anchor="start")
    s.arrow(f"M{dx + bw / 2},{y + bh + 6} L{dx + bw / 2},{410} L{fx + bw + 8},{410}", INDIGO, dashed=True)
    s.save("lifecycle.svg")


def freeze_resume():
    s = Svg(1100, 560, "Freezing and resuming, on Windows and Linux")
    heading(s, 36, 46, "Freezing and resuming", "The same steps on both systems, each done with the system's own tools.")
    steps = [
        ("Freeze", "Alt+F5 · Guide · sleep", BLUE, [
            ("Capture", "the last frame", "GDI BitBlt", "X11 GetImage"),
            ("Mute", "the game's sound", "WASAPI session", "PipeWire stream"),
            ("Suspend", "every process", "NtSuspendProcess", "cgroup freezer"),
            ("Move to disk", "its memory", "working-set trim", "memory.reclaim"),
        ]),
        ("Resume", "A · Alt+F6 · wake", GREEN, [
            ("Cover", "the screen with the frame", "full-screen picture", "full-screen picture"),
            ("Load back", "its memory", "PrefetchVirtualMemory", "MADV_WILLNEED"),
            ("Resume", "every process", "NtResumeProcess", "cgroup thaw"),
            ("Unmute", "and fade the cover", "WASAPI session", "PipeWire stream"),
        ]),
    ]
    top = 92
    for row, (name, how, colour, items) in enumerate(steps):
        y = top + row * 214
        s.box(28, y, 1044, 196, fill=CARD, stroke=LINE, r=16)
        s.text(52, y + 36, name, size=19, weight=700, fill=colour)
        s.text(52, y + 58, how, size=13, fill=DIM)
        for i, (t, sub, win, lin) in enumerate(items):
            x = 196 + i * 218
            s.box(x, y + 18, 196, 160, fill=BG, stroke=colour, r=12, width=1.6)
            s.add(f'<circle cx="{x + 24}" cy="{y + 44}" r="13" fill="{colour}"/>')
            s.text(x + 24, y + 49, str(i + 1), size=14, weight=700, fill=BG, anchor="middle")
            s.text(x + 46, y + 50, t, size=16, weight=600)
            s.text(x + 16, y + 78, sub, size=13, fill=DIM)
            s.add(f'<line x1="{x + 14}" y1="{y + 96}" x2="{x + 182}" y2="{y + 96}" stroke="{LINE}"/>')
            s.add(f'<rect x="{x + 14}" y="{y + 110}" width="8" height="8" rx="2" fill="{WIN}"/>')
            s.text(x + 30, y + 119, win, size=12.5, fill=TEXT, font=MONO)
            s.add(f'<rect x="{x + 14}" y="{y + 138}" width="8" height="8" rx="2" fill="{AMBER}"/>')
            s.text(x + 30, y + 147, lin, size=12.5, fill=TEXT, font=MONO)
            if i < 3:
                s.arrow(f"M{x + 198},{y + 98} L{x + 216},{y + 98}", colour, width=2)
    y = top + 2 * 214 - 4
    s.add(f'<rect x="196" y="{y}" width="8" height="8" rx="2" fill="{WIN}"/>')
    s.text(210, y + 8, "Windows", size=13, fill=DIM)
    s.add(f'<rect x="290" y="{y}" width="8" height="8" rx="2" fill="{AMBER}"/>')
    s.text(304, y + 8, "Linux", size=13, fill=DIM)
    s.text(1072 - 8, y + 8, "Each step is journaled first: a crash never leaves a game frozen.", size=13, fill=DIM, anchor="end")
    s.h = y + 30
    s.save("freeze-resume.svg")


def platform():
    s = Svg(1100, 600, "QuickSwitch's architecture on Windows and Linux")
    heading(s, 36, 46, "One engine, two systems", "The apps never call the operating system directly; a platform layer does.")
    # Apps
    apps = [("QuickSwitch", "tray app · Windows", BLUE), ("qs", "command line · both", BLUE), ("QS Launcher", "console mode · both", BLUE)]
    for i, (t, sub, c) in enumerate(apps):
        s.node(110 + i * 300, 96, 260, 76, t, sub, c)
        s.arrow(f"M{240 + i * 300},{176} L{240 + i * 300},{204}", DIM)
    # QS Launcher uses the engine too, not only the library.
    s.arrow("M770,176 L640,204", DIM)
    # Engine and library
    s.node(110, 210, 560, 76, "qs-engine", "freeze · resume · memory manager · sleep · journal", INDIGO)
    s.node(710, 210, 260, 76, "qs-library", "Steam · Epic · GOG · Lutris · Heroic", INDIGO)
    s.arrow(f"M390,290 L390,318", DIM)
    s.node(110, 324, 860, 56, "qs-platform: one interface for both systems", None, CYAN, size=16)
    # Backends
    cols = [
        ("Windows", WIN, 110, ["NtSuspendProcess", "SetProcessWorkingSetSizeEx", "PrefetchVirtualMemory", "WASAPI · GDI · Job Objects", "Hibernate · sleep events"]),
        ("Linux", AMBER, 550, ["cgroup v2 freezer", "memory.reclaim → swap", "process_madvise WILLNEED", "PipeWire · X11 · gamescope", "systemd scopes · logind"]),
    ]
    for name, c, x, items in cols:
        s.arrow(f"M{x + 210},{384} L{x + 210},{410}", c)
        s.box(x, 416, 420, 160, fill=CARD, stroke=c, r=16, width=2)
        s.text(x + 22, 446, name, size=18, weight=700, fill=c)
        for i, it in enumerate(items):
            yy = 472 + i * 22
            s.add(f'<circle cx="{x + 28}" cy="{yy - 4}" r="3" fill="{c}"/>')
            s.text(x + 40, yy, it, size=13.5, font=MONO)
    s.save("platform.svg")


def timings():
    s = Svg(1100, 300, "Time to freeze, move to disk and resume")
    heading(s, 36, 46, "Measured, not guessed", "Windows 11, a test game holding 313 MiB.  Shorter is better.")
    rows = [("Freeze", 13, BLUE), ("Move 313 MiB to disk", 80, CYAN), ("Resume", 20, GREEN)]
    x0, scale, y = 260, 6.6, 104
    for i, (name, ms, c) in enumerate(rows):
        yy = y + i * 54
        s.text(x0 - 18, yy + 25, name, size=15, anchor="end")
        s.box(x0, yy + 4, 100 * scale, 32, fill=CARD, stroke=CARD, r=8)
        s.add(f'<rect x="{x0}" y="{yy + 4}" width="{ms * scale}" height="32" rx="8" fill="{c}"/>')
        s.text(x0 + ms * scale + 12, yy + 26, f"{ms} ms", size=15, weight=700, fill=c)
    # A blink of an eye, for scale.
    bx = x0 + 100 * scale
    s.add(f'<line x1="{bx}" y1="{y - 6}" x2="{bx}" y2="{y + 160}" stroke="{DIM}" stroke-dasharray="4 5"/>')
    s.text(bx + 10, y + 8, "100 ms", size=13, fill=DIM)
    s.text(bx + 10, y + 26, "a blink", size=13, fill=DIM)
    s.text(bx + 10, y + 42, "of an eye", size=13, fill=DIM)
    s.save("timings.svg")


def linux_boot():
    s = Svg(1100, 300, "Booting into QS Launcher on Linux")
    heading(s, 36, 46, "Boot straight into games", "After sudo qs-launcher-setup, Linux starts like a console.")
    chain = [
        ("PC turns on", None, DIM),
        ("Display manager", "signs you in", INDIGO),
        ("gamescope", "the session", CYAN),
        ("QS Launcher", "home screen", BLUE),
        ("Your game", "Proton, Wine or native", GREEN),
    ]
    w, gap, y = 180, 34, 108
    for i, (t, sub, c) in enumerate(chain):
        x = 36 + i * (w + gap)
        s.node(x, y, w, 76, t, sub, c, size=16)
        if i < len(chain) - 1:
            s.arrow(f"M{x + w + 4},{y + 38} L{x + w + gap - 6},{y + 38}", c if c != DIM else INDIGO)
    lx, gx = 36 + 3 * (w + gap), 36 + 4 * (w + gap)
    s.arrow(f"M{gx + w / 2},{y + 82} C{gx + w / 2},{y + 130} {lx + w / 2},{y + 130} {lx + w / 2},{y + 84}", BLUE)
    s.label((lx + gx + w) / 2, y + 128, "Guide", BLUE)
    s.arrow(f"M{lx + 30},{y + 82} L{lx + 30},{y + 160} L{36 + w + gap + w / 2},{y + 160} L{36 + w + gap + w / 2},{y + 84}", INDIGO, dashed=True)
    s.label(36 + 2 * (w + gap) + w / 2, y + 166, "Return to desktop: the login screen", INDIGO)
    s.save("linux-boot.svg")


if __name__ == "__main__":
    lifecycle()
    freeze_resume()
    platform()
    timings()
    linux_boot()
