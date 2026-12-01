#!/usr/bin/env python3
"""Debug why the context menu did not open on the e04 case (500x400)."""
import sys

sys.path.insert(0, "/home/z/my-project/scripts")
from playwright.sync_api import sync_playwright

from visual_v2_check import BASE, MOCK_JS, login


def main():
    with sync_playwright() as p:
        browser = p.chromium.launch()
        ctx = browser.new_context(viewport={"width": 1000, "height": 640}, device_scale_factor=1)
        page = ctx.new_page()
        page.add_init_script(MOCK_JS)
        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        login(page)
        page.get_by_text("Alice", exact=True).first.click()
        page.wait_for_timeout(600)
        page.set_viewport_size({"width": 500, "height": 400})
        page.wait_for_timeout(250)
        page.evaluate(
            "() => { const rows = document.querySelectorAll('main .group');"
            " if (rows.length) rows[rows.length - 1].scrollIntoView({block: 'end'}); }"
        )
        page.wait_for_timeout(200)

        rows = page.evaluate(
            """() => [...document.querySelectorAll('main .group')].map(e => {
                 const r = e.getBoundingClientRect();
                 return {x: r.x, y: r.y, w: r.width, h: r.height,
                         text: (e.textContent || '').slice(0, 18)};
               })"""
        )
        print("rows:", rows)

        # listen for contextmenu + auxclick
        page.evaluate(
            "() => { window.__ev = [];"
            " for (const t of ['contextmenu','mousedown','mouseup'])"
            "   document.addEventListener(t, e => window.__ev.push(t + '@' + (e.target.className || '').toString().slice(0, 30) + ' btn=' + e.button), true); }"
        )
        mid = rows[len(rows) // 2]
        cx, cy = mid["x"] + mid["w"] * 0.82, mid["y"] + mid["h"] * 0.5
        print("click at", cx, cy, "text=", mid.get("text"))
        page.mouse.click(cx, cy, button="right")
        page.wait_for_timeout(400)
        print("events:", page.evaluate("() => window.__ev"))
        panels = page.evaluate(
            "() => [...document.querySelectorAll('.panel')].map(e => e.className.slice(0, 60))"
        )
        print("panels:", panels)
        # also try the plain vanilla right-click on the LAST row center
        last = rows[-1]
        page.keyboard.press("Escape")
        page.wait_for_timeout(150)
        page.mouse.click(last["x"] + last["w"] / 2, last["y"] + last["h"] / 2, button="right")
        page.wait_for_timeout(400)
        print("events2:", page.evaluate("() => window.__ev.length"))
        print("panels2:", page.evaluate("() => [...document.querySelectorAll('.panel')].map(e => e.className.slice(0, 60))"))
        ctx.close()
        browser.close()


if __name__ == "__main__":
    main()
