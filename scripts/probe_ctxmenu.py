#!/usr/bin/env python3
"""Context-menu probe (right-click bug investigation).

Right-clicks various message rows in the mocked chat and captures the
resulting menu state:
  ctx-01-own-text      right-click on own text row (mid-list)
  ctx-02-bottom-edge   right-click on the last row (viewport bottom clamp)
  ctx-03-outside-click after 01: click empty area -> menu must close
  ctx-04-escape        after 02: press Escape -> does it close?
  ctx-05-image-row     right-click the image message row
  ctx-06-recalled      right-click a recalled row (mock has none -> skip if absent)

Also dumps the menu's bounding box for off-screen/clipping checks.

Usage: python3 probe_ctxmenu.py <outdir>
"""
import sys

sys.path.insert(0, "/home/z/my-project/scripts")
from playwright.sync_api import sync_playwright
from visual_v2_check import BASE, MOCK_JS, login, shot


def menu_box(page):
    return page.evaluate(
        """() => {
        const el = document.querySelector('.panel.fixed.z-50');
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return { x: r.x, y: r.y, w: r.width, h: r.height,
                 vw: window.innerWidth, vh: window.innerHeight,
                 items: [...el.querySelectorAll('button')].map(b => b.textContent.trim()) };
    }"""
    )


def main(outdir):
    misses = []
    with sync_playwright() as p:
        browser = p.chromium.launch()
        ctx = browser.new_context(viewport={"width": 1000, "height": 640}, device_scale_factor=1)
        page = ctx.new_page()
        page.on("console", lambda m: misses.append(m.text) if "MOCK_MISS" in m.text else None)
        page.add_init_script(MOCK_JS)
        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        login(page)
        page.get_by_text("Alice", exact=True).first.click()
        page.wait_for_timeout(600)

        # What .group elements actually exist in main?
        print("group elems:", page.evaluate(
            "() => [...document.querySelectorAll('main .group')].map(e => e.className.slice(0, 40))"))

        # 01: own text row mid-list (msg 102)
        target = page.get_by_text("定了，周六早上八点河堤集合").first
        box = target.bounding_box()
        page.mouse.click(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2, button="right")
        page.wait_for_timeout(350)
        print("ctx-01 box:", menu_box(page))
        shot(page, "ctx-01-own-text")

        # 03: outside click closes it (click the header area)
        page.mouse.click(60, 90)
        page.wait_for_timeout(250)
        print("after outside click:", menu_box(page))
        shot(page, "ctx-03-outside-click")

        # 02: last own text row near the bottom edge (clamp path)
        target = page.get_by_text("对，河堤 → 湿地公园 → 老街，全程 32 公里").first
        box = target.bounding_box()
        cx, cy = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
        print("elementAtPoint:", page.evaluate(
            "([x,y]) => { const e = document.elementFromPoint(x,y); return e ? e.tagName + '.' + String(e.className).slice(0,50) : null; }",
            [cx, cy]))
        page.evaluate("() => { window.__hits = []; document.addEventListener('contextmenu', e => window.__hits.push(String(e.target.className).slice(0,40)), true); }")
        page.mouse.click(cx, cy, button="right")
        page.wait_for_timeout(100)
        print("contextmenu hits:", page.evaluate("() => window.__hits"))
        page.wait_for_timeout(250)
        print("ctx-02 box:", menu_box(page))
        shot(page, "ctx-02-bottom-edge")

        # 04: Escape
        page.keyboard.press("Escape")
        page.wait_for_timeout(250)
        print("after Escape:", menu_box(page))
        shot(page, "ctx-04-escape")

        # 05: image row (msg 105 is the last row) — already used by 02; use
        # right-click directly on the image element this time.
        img = page.locator("main img").first
        if img.count() > 0:
            ib = img.bounding_box()
            page.mouse.click(ib["x"] + 30, ib["y"] + 10, button="right")
            page.wait_for_timeout(350)
            print("ctx-05 box:", menu_box(page))
            shot(page, "ctx-05-image-row")

        ctx.close()
        browser.close()

    if misses:
        print("MOCK MISSES:", sorted(set(misses)))
    print("DONE")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "/tmp/render")
