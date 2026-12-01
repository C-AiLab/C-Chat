#!/usr/bin/env python3
"""Quantify how visible the frosted treatment is: diff the frosted vs solid
chat captures, then sample key element colors in each."""
from PIL import Image

F = "/tmp/render/tex-01-chat-frosted.png"
S = "/tmp/render/tex-03-chat-solid.png"

a = Image.open(F).convert("RGB")
b = Image.open(S).convert("RGB")
W, H = a.size
pa, pb = a.load(), b.load()

# 1) diff map summary in a coarse grid (8x5 cells)
print(f"size {W}x{H}  grid diff (mean abs RGB diff per cell):")
cw, ch = W // 16, H // 10
rows = []
for gy in range(10):
    row = []
    for gx in range(16):
        tot = n = 0
        for y in range(gy * ch, (gy + 1) * ch, 4):
            for x in range(gx * cw, (gx + 1) * cw, 4):
                ca, cb = pa[x, y], pb[x, y]
                tot += sum(abs(ca[i] - cb[i]) for i in range(3))
                n += 1
        row.append(int(tot / max(n, 1) / 3))
    rows.append(row)
for r in rows:
    print(" ".join(f"{v:3d}" for v in r))

# 2) sample points: bottom composer (input/send) + mid chat (bubbles)
def px(img, x, y):
    return img.load()[x, y]

pts = {
    "input-center (640,776)": (640, 776),
    "send-btn (~1180,776)": (1180, 776),
    "chat-mid-right (900,400)": (900, 400),
    "chat-mid-left (380,400)": (380, 400),
    "top-strip (640,20)": (640, 20),
    "chat-top-right (1100,120)": (1100, 120),
    "sidebar (150,400)": (150, 400),
}
print("\nsample colors  frosted -> solid")
for label, (x, y) in pts.items():
    print(f"  {label:28s} {px(a,x,y)} -> {px(b,x,y)}")
