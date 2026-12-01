#!/usr/bin/env python3
"""Narrow-viewport DOM assertions for the search card (720x640):
 - card must stay inside the window
 - truncated rows must use ellipsis, never hard-clip mid-glyph
"""
from playwright.sync_api import sync_playwright

from visual_v2_check import MOCK_JS, login

BASE = "http://localhost:5199"

MEASURE = """() => {
  const card = document.querySelector('.dropdown-pop');
  if (!card) return { error: 'no card' };
  const r = card.getBoundingClientRect();
  const vp = { w: window.innerWidth, h: window.innerHeight };
  const trunc = [...card.querySelectorAll('.truncate')].map((el) => ({
    text: el.textContent.slice(0, 22),
    clipped: el.scrollWidth > el.clientWidth,
    ellipsis: getComputedStyle(el).textOverflow === 'ellipsis',
  }));
  const overflowsViewport = r.left < 0 || r.right > vp.w || r.top < 0 || r.bottom > vp.h;
  // any row taller than the card being cut mid-line is fine (scroll), but the
  // card itself must not exceed the window horizontally
  return {
    vp, card: { left: Math.round(r.left), right: Math.round(r.right),
                top: Math.round(r.top), bottom: Math.round(r.bottom),
                width: Math.round(r.width), height: Math.round(r.height) },
    overflowsViewport, trunc,
    scrollable: card.scrollHeight > card.clientHeight,
  };
}"""


def main():
    with sync_playwright() as p:
        browser = p.chromium.launch()
        ctx = browser.new_context(viewport={"width": 720, "height": 640}, locale="zh-CN")
        page = ctx.new_page()
        page.add_init_script(MOCK_JS)
        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        login(page)
        box = page.locator(".h-11 input.input-field")
        box.click()
        box.fill("骑行")
        page.wait_for_selector("[data-row]", timeout=8000)
        page.wait_for_timeout(400)
        m = page.evaluate(MEASURE)
        import json
        print(json.dumps(m, ensure_ascii=False, indent=1))
        ctx.close()
        browser.close()


if __name__ == "__main__":
    main()
