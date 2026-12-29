"""Cuts the wordmark into single letters at its notches, for the intro in the app and on the website.

Neighbors overlap a little, so that no seam shows in the finished word.
"""
import re, sys
from pathlib import Path

root = Path(__file__).parent.parent
svg = (root / "ui/icons/wordmark.svg").read_text()
subs = re.findall(r"M[^M]*", re.search(r' d="([^"]*)"', svg)[1])
box = [(lambda n: (min(n[0::2]), max(n[0::2])))([float(x) for x in re.findall(r"-?\d+\.?\d*", s)]) for s in subs]

# Cuts between the letters: points from top to bottom, then how far the left and the right neighbor reach.
CUTS = {
    "ne": ([(77.1, 59.1), (79, 87.9)], 1, 7),
    "ev": ([(133, 45.7), (137.2, 62.9)], 2, 0.4),
    "ve": ([(206.2, 45.7), (197.3, 69.1)], 2, 4),
    "er": ([(259.3, 55.2), (257.4, 66.9), (256.4, 80.8), (254.6, 95.2)], 0.6, 0.6),
    "gap": ([(310, 30), (310, 80)], 0, 0),
    "hu": ([(379.6, 54.8), (382.5, 91.1)], 1, 3),
    "us": ([(444.1, 46.6), (443, 62.6), (441.7, 79.6), (438, 93.3)], 0.6, 0.6),
    "sh": ([(490.8, 71.5), (487.7, 95.5)], 2, 2),
}


def edge(cut, bulge):
    """From the very top to the very bottom along the cut, bulging sideways by `bulge` in the middle."""
    p = cut[0]
    line = [f"{p[0][0]} -20", f"L{p[0][0]} {p[0][1]}"]
    for a, b in zip(p, p[1:]):
        line.append(f"Q{(a[0] + b[0]) / 2 + 2 * bulge:.1f} {(a[1] + b[1]) / 2:.1f} {b[0]} {b[1]}")
    return " ".join(line + [f"L{p[-1][0]} 140"])


def back(cut, bulge):
    p = cut[0][::-1]
    line = [f"L{p[0][0]} 140", f"L{p[0][0]} {p[0][1]}"]
    for a, b in zip(p, p[1:]):
        line.append(f"Q{(a[0] + b[0]) / 2 + 2 * bulge:.1f} {(a[1] + b[1]) / 2:.1f} {b[0]} {b[1]}")
    return " ".join(line + [f"L{p[-1][0]} -20"])


LETTERS = [("n", None, "ne"), ("e1", "ne", "ev"), ("v", "ev", "ve"), ("e2", "ve", "er"), ("r", "er", "gap"),
           ("h1", "gap", "hu"), ("u", "hu", "us"), ("s", "us", "sh"), ("h2", "sh", None)]


def letters():
    for name, left, right in LETTERS:
        a = f"M{edge(CUTS[left], -CUTS[left][2])}" if left else "M0 -20 L0 140"
        b = back(CUTS[right], CUTS[right][1]) if right else "L570 140 L570 -20"
        x0 = min(p[0] for p in CUTS[left][0]) - CUTS[left][2] - 1 if left else 8
        x1 = max(p[0] for p in CUTS[right][0]) + CUTS[right][1] + 1 if right else 557.6
        shape = "".join(s for s, (lo, hi) in zip(subs, box) if hi > x0 and lo < x1)
        yield name, f"{a} {b}Z", shape, x0, x1


if __name__ == "__main__":
    for name, clip, shape, x0, x1 in letters():
        text = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x0:.1f} 8.7 {x1 - x0:.1f} 102.6"><clipPath id="c">'
                f'<path d="{clip}"/></clipPath><path clip-path="url(#c)" fill="#fff" fill-rule="evenodd" d="{shape}"/></svg>')
        (root / f"ui/icons/intro/{name}.svg").write_text(text, newline="\n")
        print(f'{{ image: @image-url("icons/intro/{name}.svg"), x: {x0 - 8:.1f}, width: {x1 - x0:.1f} }},')
    # The headphones in two halves: a straight piece of headband goes in between when they stretch.
    phones = re.search(r"<path.*?/>", (root / "ui/icons/mark-phones.svg").read_text(), re.S)[0]
    for name, x in (("phones-left", 0), ("phones-right", 627)):
        text = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x} 0 627 1254">{phones}</svg>'
        (root / f"ui/icons/intro/{name}.svg").write_text(text, newline="\n")
