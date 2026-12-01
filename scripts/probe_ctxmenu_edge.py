#!/usr/bin/env python3
"""Context-menu EDGE probe (architect review, doubt #5).

Re-verifies the right-click menu clamping at the extremes the round-4
matrix missed: narrow viewports (the app has NO minWidth/minHeight in
tauri.conf.json, so users can shrink it freely), right-clicks on the
LAST message at the viewport's bottom-right, long menus, and whether
the fixed-position menu really positions against the viewport (a
transformed ancestor would turn `fixed` into a local containing block).

For every shot we record:
  - the menu's getBoundingClientRect and the viewport size,
  - overflow: how many px the menu sticks past each edge (0 = clamped),
  - left/top style vs rect (detects a non-viewport containing block),
  - the menu's item list.

Usage: python3 probe_ctxmenu_edge.py <outdir>
"""
import json
import sys

sys.path.insert(0, "/home/z/my-project/scripts")
from playwright.sync_api import sync_playwright

from visual_v2_check import BASE, MOCK_JS, login, shot

MENU_JS = """() => {
  const el = document.querySelector('.panel.fixed.z-50');
  if (!el) return null;
  const r = el.getBoundingClientRect();
  const items = [...el.querySelectorAll('button')].map(b => b.textContent.trim());
  const styleLeft = el.style.left, styleTop = el.style.top;
  // containing-block check: parse the clamped pixel coords out of the
  // inline style and compare with the measured rect origin.
  const px = s => (s.endsWith('px') ? parseFloat(s) : null);
  return {
    rect: {x: r.x, y: r.y, w: r.width, h: r.height, right: r.right, bottom: r.bottom},
    vw: window.innerWidth, vh: window.innerHeight,
    styleLeft, styleTop,
    styleOriginDelta: {dx: (px(styleLeft) ?? 0) - r.x, dy: (px(styleTop) ?? 0) - r.y},
    overflow: {
      right: Math.max(0, r.right - window.innerWidth),
      bottom: Math.max(0, r.bottom - window.innerHeight),
      left: Math.max(0, -r.x),
      top: Math.max(0, -r.y),
    },
    items,
  };
}"""

# (label, viewport, kind) — kind picks the right-click target.
# Viewport floor: the sidebar is w-72 (288px) + border, so below ~330px
# the chat pane has no width at all (layout fact, not a menu bug); the
# narrowest USEFUL chat widths start just above that.
CASES = [
    ("e04-mid-500-rightedge", (500, 400), "right"),
    ("e05-mid-480-mid", (480, 300), "mid"),
    ("e08-own-flat-600x240", (600, 240), "own"),   # own msg: long menu, flat window
    ("e09-own-500x330", (500, 330), "own"),        # own msg at the right edge
    ("e10-image-3item-500x330", (500, 330), "image"),  # image row: longer menu
]


def open_chat(page, w, h):
    page.wait_for_selector("input[type=password]", timeout=15000)
    login(page)
    page.get_by_text("Alice", exact=True).first.click()
    page.wait_for_timeout(600)
    # Shrink AFTER entering the chat — the real user path (the login/main
    # chrome reflows badly at 320px, which is not what we are probing).
    page.set_viewport_size({"width": w, "height": h})
    page.wait_for_timeout(250)
    # Jump to the newest messages so the last row is on-screen: scroll
    # every scrollable ancestor of the last row (scrollIntoView alone was
    # unreliable here after the viewport resize).
    page.evaluate(
        "() => { const rows = document.querySelectorAll('main .group');"
        " if (!rows.length) return;"
        " const last = rows[rows.length - 1];"
        " let el = last.parentElement;"
        " while (el) { if (el.scrollHeight > el.clientHeight + 4) el.scrollTop = el.scrollHeight; el = el.parentElement; }"
        " last.scrollIntoView({block: 'end'}); }"
    )
    page.wait_for_timeout(300)


def pick_target(page, kind):
    """Return (x, y) on the bubble's TEXT LEAF, inside the viewport.

    The context menu opens on right-clicks over the message bubble, not the
    row's empty padding — a click verified only against `.group` can land
    on blank space and legitimately not open a menu. Rows partially visible
    count (a 180px-tall window can never show a full 147px row): the click
    point is the intersection of the text leaf and the viewport.
    """
    rows = page.evaluate(
        """() => {
          const vw = window.innerWidth, vh = window.innerHeight;
          const out = [];
          for (const row of document.querySelectorAll('main .group')) {
            const rr = row.getBoundingClientRect();
            if (rr.width < 40 || rr.height < 12) continue;
            if (rr.bottom <= 0 || rr.top >= vh) continue; // fully off-screen
            // own rows are right-aligned (justify-end); others left-aligned
            const own = String(row.className).includes('justify-end');
            // deepest text leaves; keep the largest-area one (the body text)
            let best = null, bestArea = 0;
            for (const el of row.querySelectorAll('*')) {
              if (el.children.length !== 0) continue;
              const t = (el.textContent || '').trim();
              if (!t) continue;
              const r = el.getBoundingClientRect();
              if (r.width < 8 || r.height < 6) continue;
              const a = r.width * r.height;
              if (a > bestArea) { bestArea = a; best = r; }
            }
            if (!best) continue;
            // clip the text rect to the viewport — that's what the user sees
            const cx0 = Math.max(best.x, 0), cy0 = Math.max(best.y, 0);
            const cx1 = Math.min(best.right, vw), cy1 = Math.min(best.bottom, vh);
            if (cx1 - cx0 < 12 || cy1 - cy0 < 8) continue; // nothing visible
            out.push({x0: cx0, y0: cy0, x1: cx1, y1: cy1, own, img: !!row.querySelector('img')});
          }
          return out;
        }"""
    )
    if not rows:
        return None
    # Try rows from the chosen one backwards until one yields a clickable
    # point that elementFromPoint confirms is on the row content (the raw
    # intersection centre can sit under the header/composer chrome).
    if kind == "own":
        rows = [r for r in rows if r.get("own")]
        kind = "last"
    if kind == "image":
        rows = [r for r in rows if r.get("img")]
        kind = "last"
    if not rows:
        return None
    order = list(range(len(rows) - 1, -1, -1)) if kind == "last" else [
        len(rows) // 2, *range(len(rows) - 1, -1, -1)
    ]
    for idx in order:
        row = rows[idx]
        for fx in (0.5, 0.65, 0.35, 0.8, 0.2):
            x = row["x0"] + (row["x1"] - row["x0"]) * fx
            for fy in (0.5, 0.3, 0.7):
                y = row["y0"] + (row["y1"] - row["y0"]) * fy
                on_bubble = page.evaluate(
                    """([x, y]) => {
                         const el = document.elementFromPoint(x, y);
                         return !!el && !!el.closest('.group');
                       }""",
                    [x, y],
                )
                if on_bubble:
                    return x, y
    return None


def main(outdir):
    misses = []
    failures = []
    with sync_playwright() as p:
        browser = p.chromium.launch()
        for label, (w, h), kind in CASES:
            # Normal viewport while booting/login (the narrow chrome
            # reflow is not under test); open_chat shrinks afterwards.
            ctx = browser.new_context(viewport={"width": 1000, "height": 640}, device_scale_factor=1)
            page = ctx.new_page()
            page.on("console", lambda m: misses.append(m.text) if "MOCK_MISS" in m.text else None)
            page.add_init_script(MOCK_JS)
            page.goto(BASE)
            open_chat(page, w, h)
            if kind == "image":
                page.evaluate(
                    "() => { const rows = [...document.querySelectorAll('main .group')];"
                    " const withImg = rows.filter(r => r.querySelector('img'));"
                    " if (withImg.length) withImg[withImg.length - 1].scrollIntoView({block: 'center'}); }"
                )
                page.wait_for_timeout(250)
            if kind == "own":
                # scroll the last own (right-aligned) row into view first —
                # after the shrink the newest rows are the peer's
                page.evaluate(
                    "() => { const own = [...document.querySelectorAll('main .group.justify-end')];"
                    " if (own.length) own[own.length - 1].scrollIntoView({block: 'center'}); }"
                )
                page.wait_for_timeout(250)
            target = pick_target(page, kind)
            if target is None:
                print(f"{label}: NO MESSAGE ROWS — skipping")
                ctx.close()
                continue
            # scroll the target into view first (bottom rows may sit below fold)
            page.evaluate(
                "([x, y]) => { const el = document.elementFromPoint(x, y); el && el.scrollIntoView({block: 'nearest'}); }",
                target,
            )
            page.wait_for_timeout(120)
            target = pick_target(page, kind) or target
            # clamp the click itself inside the viewport
            cx = max(2, min(target[0], w - 2))
            cy = max(2, min(target[1], h - 2))
            page.mouse.click(cx, cy, button="right")
            page.wait_for_timeout(350)
            box = page.evaluate(MENU_JS)
            if box is None:
                print(f"{label}: MENU DID NOT OPEN (click at {cx},{cy})")
                failures.append(f"{label}: menu did not open")
                shot(page, label + "-no-menu")
                ctx.close()
                continue
            ov = box["overflow"]
            bad = ov["right"] > 0 or ov["bottom"] > 0 or ov["left"] > 0 or ov["top"] > 0
            delta = box["styleOriginDelta"]
            cb_bad = abs(delta["dx"]) > 1 or abs(delta["dy"]) > 1
            verdict = "OVERFLOW" if bad else ("CONTAINING_BLOCK?" if cb_bad else "OK")
            if bad or cb_bad:
                failures.append(
                    f"{label}: {verdict} overflow={ov} delta={delta} items={box['items']}"
                )
            print(f"{label}: {verdict}")
            print(f"  click=({cx},{cy}) rect={box['rect']} vw={box['vw']}x{box['vh']}")
            print(f"  overflow={ov} styleOriginDelta={delta}")
            print(f"  items({len(box['items'])})={box['items']}")
            shot(page, label)
            # close menu before next case
            page.keyboard.press("Escape")
            ctx.close()
        browser.close()

    if misses:
        print("MOCK MISSES:", sorted(set(misses)))
    print(json.dumps({"failures": failures}, ensure_ascii=False, indent=1))
    print("EDGE_DONE" if not failures else "EDGE_FAILED")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "/tmp/render")
