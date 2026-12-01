#!/usr/bin/env python3
"""Texture (material) reassignment walkthrough — frosted is now ONLY on the
small floating elements (message bubbles, inputs, buttons); large panels and
cards are opaque in both modes, floating by shadow.

4 captures -> /tmp/render/tex-*.png (all with the mocked IPC layer):
  tex-01-chat-frosted   default texture: glass bubbles/input/buttons on the
                        ambient wash, opaque sidebar+strips
  tex-02-settings-frosted  settings modal: opaque card + blurred scrim
  tex-03-chat-solid     solid texture: same chat, zero glass anywhere
  tex-04-chat-dark      dark mode + frosted: glass bubbles, opaque panels
"""
import sys
import time

sys.path.insert(0, "/home/z/my-project/scripts")
from playwright.sync_api import sync_playwright

from visual_v2_check import BASE, MOCK_JS, login, shot


def open_chat_at_hit(page):
    """Global-search jump: opens Alice's chat scrolled to a hit message."""
    box = page.locator(".h-11 input.input-field")
    box.click()
    box.fill("骑行")
    page.wait_for_selector("[data-row]", timeout=8000)
    page.wait_for_timeout(300)
    page.locator("[data-row]", has_text="骑行服").first.click()
    # wait out the 1.6s search-flash pulse on the located row so the capture
    # shows the steady state, not a mid-flash blue rectangle
    page.wait_for_timeout(2200)


def run_mode(extra_ls: dict, name: str):
    """One browser context; extra_ls is written before the app loads."""
    with sync_playwright() as p:
        browser = p.chromium.launch()
        ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            locale="zh-CN",
            timezone_id="Asia/Shanghai",
        )
        page = ctx.new_page()
        page.on("console", lambda m: print("  MOCK_MISS:", m.text) if "MOCK_MISS" in m.text else None)
        ls = "".join(
            f"try{{localStorage.setItem('{k}','{v}')}}catch(e){{}};" for k, v in extra_ls.items()
        )
        page.add_init_script(MOCK_JS + ";\n" + ls)
        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        login(page)
        open_chat_at_hit(page)
        shot(page, name)
        ctx.close()
        browser.close()


def main():
    # 1+2: default (frosted) — chat first, then the settings modal on top
    with sync_playwright() as p:
        browser = p.chromium.launch()
        ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            locale="zh-CN",
            timezone_id="Asia/Shanghai",
        )
        page = ctx.new_page()
        page.on("console", lambda m: print("  MOCK_MISS:", m.text) if "MOCK_MISS" in m.text else None)
        page.add_init_script(MOCK_JS)
        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        login(page)
        open_chat_at_hit(page)
        shot(page, "tex-01-chat-frosted")
        page.get_by_title("设置").click()
        page.wait_for_selector(".card", timeout=8000)
        page.wait_for_timeout(500)
        shot(page, "tex-02-settings-frosted")
        # scroll the texture picker into view and capture its previews
        page.get_by_text("材质", exact=True).scroll_into_view_if_needed()
        page.wait_for_timeout(400)
        shot(page, "tex-05-texture-picker")
        ctx.close()
        browser.close()

    # 3: solid mode
    run_mode({"cchat-texture": "solid"}, "tex-03-chat-solid")
    # 4: dark + frosted
    run_mode({"cchat-dark": "1"}, "tex-04-chat-dark")
    print("DONE")


if __name__ == "__main__":
    main()
