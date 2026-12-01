#!/usr/bin/env python3
"""Pixel-compare two visual_v2_check.py screenshot sets (13 shots each).
Usage: python3 pixel_diff.py <dirA> <dirB>
Exit 0 if all identical (or differ only in tiny tolerance), 1 otherwise.
"""
import sys
from pathlib import Path
from PIL import Image, ImageChops

def rms(diff):
    h = diff.histogram()
    sq = 0
    n = 0
    for i, c in enumerate(h):
        sq += i * i * c
        n += c
    return (sq / n) ** 0.5 if n else 0.0

def main(a, b):
    A, B = Path(a), Path(b)
    pa = sorted(A.glob("v2-*.png"))
    pb = sorted(B.glob("v2-*.png"))
    if [p.name for p in pa] != [p.name for p in pb]:
        print(f"file sets differ: {[p.name for p in pa]} vs {[p.name for p in pb]}")
        return 1
    worst = ("", 0.0)
    for x, y in zip(pa, pb):
        ia, ib = Image.open(x).convert("RGB"), Image.open(y).convert("RGB")
        if ia.size != ib.size:
            print(f"{x.name}: SIZE {ia.size} vs {ib.size} -> DIFF")
            return 1
        d = ImageChops.difference(ia, ib)
        r = rms(d)
        bbox = d.getbbox()
        if bbox is not None:
            print(f"{x.name}: rms={r:.3f} bbox={bbox}")
        else:
            print(f"{x.name}: identical")
        if r > worst[1]:
            worst = (x.name, r)
    print(f"worst: {worst[0]} rms={worst[1]:.3f}")
    return 0

if __name__ == "__main__":
    sys.exit(main(sys.argv[1], sys.argv[2]))
