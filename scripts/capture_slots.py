#!/usr/bin/env python3
"""Slot-region captures for bomb 6 (UI slot registry) acceptance.

Three screenshots of the exact regions the three Hyper slots carve:
  slots-toolbar-direct  chat header toolbar, direct chat (Alice)
  slots-msg-hover       message hover action bar (hover over a text row)
  slots-toolbar-group   chat header toolbar, group chat (mute + members)

Reuses the full mock harness from visual_v2_check. Run against the same
code twice (pre/post refactor) and pixel-compare with pixel_diff.py.

Usage: python3 capture_slots.py <outdir>     (writes <outdir>/slots-*.png)
"""
import sys
import time

sys.path.insert(0, "/home/z/my-project/scripts")
from playwright.sync_api import sync_playwright
from visual_v2_check import BASE, MOCK_JS, login, shot


def main(outdir):
    misses = []
    with sync_playwright() as p:
        browser = p.chromium.launch()
        ctx = browser.new_context(viewport={"width": 1280, "height": 800}, device_scale_factor=1)
        page = ctx.new_page()
        page.on("console", lambda m: misses.append(m.text) if "MOCK_MISS" in m.text else None)
        page.add_init_script(MOCK_JS)
        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        login(page)

        # Direct chat: click Alice in the sidebar friend list.
        page.get_by_text("Alice", exact=True).first.click()
        page.wait_for_timeout(600)
        shot(page, "slots-toolbar-direct")

        # Hover the last text message row -> action bar fades in.
        rows = page.locator("main .group")
        rows.last.hover()
        page.wait_for_timeout(450)
        shot(page, "slots-msg-hover")

        # Group chat: groups tab -> open the first group (role icon shares
        # the name's text node, so match by substring).
        page.get_by_role("button", name="群组", exact=True).click()
        page.wait_for_timeout(300)
        page.get_by_text("周末骑行群").first.click()
        page.wait_for_timeout(600)
        shot(page, "slots-toolbar-group")

        ctx.close()
        browser.close()

    if misses:
        print("MOCK MISSES:")
        for m in sorted(set(misses)):
            print("  " + m)
    else:
        print("no mock misses")
    print("DONE ->", outdir)


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "/tmp/render")
