#!/usr/bin/env python3
"""Visual walkthrough of the v2 global search bar (window-top strip) and the
friend-request UI (8925d8a). Drives the real frontend (vite) in headless
chromium with a fully mocked Tauri IPC layer injected before page scripts.

13 captures -> /tmp/render/v2-*.png
  01 login            02 main idle (Ctrl K cap)   03 focused (cap hidden)
  04 searching pulse  05 results card (4 groups)  06 keyboard nav
  07 no results       08 jump-to-message flash    09 friend panel (requests)
  10 accept request   11 plugin hit -> settings   12 narrow viewport
  13 dark mode card
"""

import sys
import time

from playwright.sync_api import sync_playwright

OUT = "/tmp/render"
BASE = "http://localhost:5199"

MOCK_JS = r"""
(() => {
  // ---- mock dataset ------------------------------------------------------
  const ME = { username: 'Zed', peer_id: 'peer-zed-7f3a9c11', avatar_type: 'initials', avatar_data: 'Z' };

  let friends = [
    { peer_id: 'peer-alice-01aa', username: 'Alice',   avatar_type: 'initials', avatar_data: 'A', is_accepted: true,  is_incoming: false, online: true },
    { peer_id: 'peer-bob-02bb',   username: 'Bob',     avatar_type: 'initials', avatar_data: 'B', is_accepted: true,  is_incoming: false, online: false },
    { peer_id: 'peer-qixing-77',  username: '骑行侠',  avatar_type: 'initials', avatar_data: '骑', is_accepted: true,  is_incoming: false, online: true },
    { peer_id: 'peer-xiao-03cc',  username: '小小',    avatar_type: 'initials', avatar_data: '小', is_accepted: false, is_incoming: true,  online: true },
    { peer_id: 'peer-chenw-04dd', username: '陈伟',    avatar_type: 'initials', avatar_data: '陈', is_accepted: false, is_incoming: true,  online: false },
    { peer_id: 'peer-dave-05ee',  username: 'Dave',    avatar_type: 'initials', avatar_data: 'D', is_accepted: false, is_incoming: false, online: false },
    { peer_id: 'peer-9f2c-06ff',  username: '',        avatar_type: 'initials', avatar_data: '?', is_accepted: false, is_incoming: false, online: false },
  ];

  const groups = [
    { id: 1, name: '周末骑行群', announcement: '周六早八点河堤集合', topic: 'ride-weekend', my_role: 'owner', member_count: 5, history_sync_enabled: true, history_sync_limit: 200, disbanded: false, roster_version: 1 },
    { id: 2, name: '产品评审组', announcement: '', topic: 'group-review-02', my_role: 'member', member_count: 8, history_sync_enabled: false, history_sync_limit: 100, disbanded: false, roster_version: 1 },
  ];

  const T = (n, h, m) => `2026-11-${String(n).padStart(2, '0')}T${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}:00+08:00`;
  const THUMB = 'data:image/svg+xml;base64,' + btoa("<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80'><rect width='120' height='80' rx='8' fill='#3b82f6'/><path d='M0 60 L40 28 L80 52 L120 18' stroke='white' stroke-width='4' fill='none'/><circle cx='95' cy='60' r='9' fill='#fbbf24'/></svg>");

  const messages = [
    { id: 101, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'text', content: '下周的骑行活动定了吗？', timestamp: T(10, 9, 15), is_sent: false, delivery_state: 'sent' },
    { id: 102, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: ME.peer_id, sender_username: 'Zed', content_type: 'text', content: '定了，周六早上八点河堤集合', timestamp: T(10, 9, 22), is_sent: true, delivery_state: 'sent' },
    { id: 103, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'text', content: '好耶，路线还是走河堤那边的吗', timestamp: T(10, 9, 25), is_sent: false, delivery_state: 'sent' },
    { id: 104, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: ME.peer_id, sender_username: 'Zed', content_type: 'text', content: '对，河堤 → 湿地公园 → 老街，全程 32 公里', timestamp: T(10, 9, 31), is_sent: true, delivery_state: 'sent' },
    { id: 105, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'image', content: '/imgs/ride-map.png', file_name: '骑行路线图.png', file_size: 204800, thumbnail: THUMB, timestamp: T(10, 9, 40), is_sent: false, delivery_state: 'sent' },
    { id: 106, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'text', content: '看到了，就是这条！', timestamp: T(10, 9, 44), is_sent: false, delivery_state: 'sent' },
    { id: 107, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'text', content: '记得带头灯，天黑得早', timestamp: T(10, 10, 2), is_sent: false, delivery_state: 'sent' },
    { id: 108, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: ME.peer_id, sender_username: 'Zed', content_type: 'text', content: '收到，我多带一块电池', timestamp: T(10, 10, 5), is_sent: true, delivery_state: 'sent' },
    { id: 109, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: ME.peer_id, sender_username: 'Zed', content_type: 'text', content: '那周六见', timestamp: T(10, 10, 6), is_sent: true, delivery_state: 'sent' },
    { id: 110, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'text', content: '周六见！', timestamp: T(10, 10, 7), is_sent: false, delivery_state: 'sent' },
    { id: 111, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'text', content: '对了，骑行服我洗好了', timestamp: T(15, 20, 30), is_sent: false, delivery_state: 'sent' },
    { id: 201, chat_id: 'ride-weekend', chat_type: 'group', sender_peer_id: 'peer-qixing-77', sender_username: '骑行侠', content_type: 'text', content: '本周骑行集合点改到东门，不要走错', timestamp: T(12, 19, 3), is_sent: false, delivery_state: 'sent' },
    { id: 202, chat_id: 'ride-weekend', chat_type: 'group', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'text', content: '骑行结束后聚餐，AA 制，想吃火锅的举手', timestamp: T(12, 19, 20), is_sent: false, delivery_state: 'sent' },
  ];

  const plugins = [
    { id: 'cc-sample-echo', version: '0.1.0', state: 'enabled', name: { 'zh-CN': '回声插件', 'en-US': 'Echo' }, description: { 'zh-CN': '把收到的消息原样返回的演示插件', 'en-US': 'Demo plugin that echoes messages back' }, icon: '⚡', permissions: [], granted: [], grants: {}, granted_all: true, manifest_valid: true, message_types: [], installed_at: '2026-10-01T10:00:00+08:00', fault_note: '', tier: 1, ext_kind: 'plugin', has_native: false, has_ui_dist: false, native_running: false, crash_count: 0, fingerprints_intact: true, ui_takeover_active: false },
    { id: 'neon-fx', version: '1.2.0', state: 'enabled', name: { 'zh-CN': '霓虹特效', 'en-US': 'Neon FX' }, description: { 'zh-CN': '为聊天窗口添加霓虹灯特效的特权扩展', 'en-US': 'Privileged extension adding neon effects' }, icon: '🧩', permissions: ['ui:override'], granted: ['ui:override'], grants: { 'ui:override': 'allow' }, granted_all: true, manifest_valid: true, message_types: [], installed_at: '2026-11-01T10:00:00+08:00', fault_note: '', tier: 4, ext_kind: 'extension', has_native: true, has_ui_dist: true, native_running: true, crash_count: 0, fingerprints_intact: true, ui_takeover_active: false },
  ];

  // ---- global_search -----------------------------------------------------
  let firstSearch = true;
  const lc = (s) => (s || '').toLowerCase();
  function snippetAround(text, q) {
    const at = lc(text).indexOf(lc(q));
    if (at < 0) return text.slice(0, 46);
    const start = Math.max(0, at - 12);
    return (start > 0 ? '…' : '') + text.slice(start, start + 42);
  }
  function doSearch(q) {
    const res = { friends: [], groups: [], messages: [], plugins: [] };
    for (const f of friends) {
      if (lc(f.username).includes(lc(q)) || lc(f.peer_id).includes(lc(q)))
        res.friends.push({ peer_id: f.peer_id, username: f.username || f.peer_id.slice(0, 10), avatar_type: f.avatar_type, avatar_data: f.avatar_data, online: f.online });
    }
    for (const g of groups) {
      if (lc(g.name).includes(lc(q)) || lc(g.topic).includes(lc(q)))
        res.groups.push({ id: g.id, name: g.name, topic: g.topic, member_count: g.member_count });
    }
    for (const m of messages) {
      const hay = m.content_type === 'image' ? (m.file_name || m.content) : m.content;
      if (lc(hay).includes(lc(q)))
        res.messages.push({ id: m.id, chat_id: m.chat_id, chat_type: m.chat_type, sender_username: m.sender_username, content_type: m.content_type, snippet: snippetAround(hay, q), timestamp: m.timestamp });
    }
    for (const p of plugins) {
      const hay = [p.id, ...Object.values(p.name), ...Object.values(p.description)].map(lc).join('\n');
      if (hay.includes(lc(q)))
        res.plugins.push({ id: p.id, version: p.version, state: p.state, name: p.name, description: p.description, icon: p.icon, tier: p.tier, ext_kind: p.ext_kind });
    }
    return res;
  }

  // ---- IPC dispatch -------------------------------------------------------
  function handle(cmd, args) {
    args = args || {};
    switch (cmd) {
      case 'get_bootstrap': return { compliance_accepted: true, user_exists: true, peer_id: ME.peer_id, data_restored: false };
      case 'login': return { ...ME };
      case 'get_profile': return { ...ME };
      case 'get_my_peer_id': return ME.peer_id;
      case 'list_accounts': return [{ account_id: 'acc-1', created_at: '2026-09-01T08:00:00+08:00', has_user: true, username: 'Zed', avatar_type: 'initials', avatar_data: 'Z', is_active: true }];
      case 'get_net_status': return 'online';
      case 'get_relay_fallback_notice': return null;
      case 'get_friends': return friends.map((f) => ({ ...f }));
      case 'get_groups': return groups.map((g) => ({ ...g }));
      case 'respond_friend': {
        const f = friends.find((x) => x.peer_id === args.peerId);
        if (!f) throw new Error('no such friend');
        if (args.accept === true || args.accept === 'true') f.is_accepted = true;
        else friends = friends.filter((x) => x.peer_id !== args.peerId);
        return null;
      }
      case 'add_friend': {
        friends.push({ peer_id: args.peerId, username: '', avatar_type: 'initials', avatar_data: '?', is_accepted: false, is_incoming: false, online: false });
        return null;
      }
      case 'get_messages': {
        const rows = messages.filter((m) => m.chat_id === args.chatId);
        const off = args.offset || 0, lim = args.limit || 100;
        return rows.slice(off, off + lim);
      }
      case 'get_group_members': return [
        { peer_id: ME.peer_id, username: 'Zed', role: 'owner', joined_at: '2026-10-01T08:00:00+08:00' },
        { peer_id: 'peer-alice-01aa', username: 'Alice', role: 'member', joined_at: '2026-10-01T08:05:00+08:00' },
        { peer_id: 'peer-qixing-77', username: '骑行侠', role: 'member', joined_at: '2026-10-02T09:00:00+08:00' },
      ];
      case 'get_receipt_counts': return {};
      case 'get_message_telemetry': return null;
      case 'get_safety_code': return null;
      case 'global_search': {
        const res = doSearch(String(args.query || ''));
        if (firstSearch) { firstSearch = false; return new Promise((r) => setTimeout(() => r(res), 1400)); }
        return res;
      }
      case 'plugin_list': return plugins;
      case 'plugin_paths': return { root: '/plugins', inbox: '/plugins/inbox' };
      case 'get_setting_cmd': return null;
      case 'set_setting_cmd': return null;
      case 'get_discovered_peers': return [];
      case 'toggle_fold_messages': return 0;
      case 'execute_command': return null;
      case 'list_commands': return [];
      case 'plugin:event|listen': return 1;
      case 'plugin:event|unlisten': return null;
      case 'plugin:dialog|confirm': return true;
      case 'plugin:dialog|open': return null;
      case 'ext_security_status': return { safe_mode: false, abnormal_exits: 0, ui_takeover_active: null };
      case 'plugin:window|set_title': return null;
      default:
        if (cmd.startsWith('plugin:')) return null;
        console.warn('MOCK_MISS ' + cmd + ' ' + JSON.stringify(args));
        return null;
    }
  }

  // ---- __TAURI_INTERNALS__ -------------------------------------------------
  let cbSeq = 0;
  window.__CALLS = [];
  window.__TAURI_INTERNALS__ = {
    invoke: (cmd, args, options) => {
      window.__CALLS.push(cmd);
      try {
        return Promise.resolve(handle(cmd, args));
      } catch (e) {
        return Promise.reject(e);
      }
    },
    transformCallback: (cb, once) => {
      const id = ++cbSeq;
      return id; // listeners never fire in the mock
    },
    metadata: {
      currentWindow: { label: 'main' },
      currentWebview: { label: 'main' },
      currentWebviewWindow: { label: 'main' },
      windows: [], webviews: [],
    },
    plugins: {},
  };
  // default UI language (i18n detects navigator first, localStorage second)
  try { localStorage.setItem('cchat-lang', 'zh-CN'); } catch (e) {}
})();
"""


def shot(page, name):
    page.screenshot(path=f"{OUT}/{name}.png")
    print(f"  shot {name}")


def dbg(page, label):
    info = page.evaluate(
        """() => ({
        card: !!document.querySelector('.dropdown-pop'),
        rows: document.querySelectorAll('[data-row]').length,
        chatHead: (document.querySelector('main')?.innerText || '').split('\\n').slice(0,3).join('|'),
        msgs: document.querySelectorAll('[data-mid]').length,
        acceptBtns: [...document.querySelectorAll('button')].filter(b => b.textContent.trim() === '✓').length,
        flashEls: [...document.querySelectorAll('[class*=flash],[class*=jump]')].map(e => e.className.toString().slice(0,60)).slice(0,4),
        imgs: [...document.querySelectorAll('main img')].map(i => (i.complete && i.naturalWidth > 0 ? 'ok' : 'BAD') + ':' + i.src.slice(0, 30)),
        tailCalls: (window.__CALLS || []).slice(-10),
    })"""
    )
    print(f"  DBG[{label}] card={info['card']} rows={info['rows']} accept={info['acceptBtns']}")
    print(f"    chat={info['chatHead']!r} msgs={info['msgs']} flash={info['flashEls']} imgs={info['imgs']}")
    print(f"    calls={info['tailCalls']}")


def login(page):
    page.get_by_placeholder("在此输入密码").fill("123456")
    page.get_by_role("button", name="登录", exact=True).click()
    page.wait_for_selector("aside", timeout=8000)
    page.wait_for_timeout(700)


def main():
    misses = []
    with sync_playwright() as p:
        browser = p.chromium.launch()
        ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            locale="zh-CN",
            timezone_id="Asia/Shanghai",
        )
        page = ctx.new_page()
        page.on("console", lambda m: misses.append(m.text) if "MOCK_MISS" in m.text else None)
        page.add_init_script(MOCK_JS)

        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        page.wait_for_timeout(400)
        shot(page, "v2-01-login")

        login(page)
        shot(page, "v2-02-main-idle")  # strip idle: Ctrl K cap visible

        box = page.locator(".h-11 input.input-field")
        box.click()
        page.wait_for_timeout(250)
        shot(page, "v2-03-focused")  # cap hidden while focused

        box.fill("骑行")  # first search is artificially slow -> pulse state
        page.wait_for_timeout(320)
        shot(page, "v2-04-searching")

        page.wait_for_selector("[data-row]", timeout=8000)
        page.wait_for_timeout(400)
        shot(page, "v2-05-results")

        page.keyboard.press("ArrowDown")
        page.keyboard.press("ArrowDown")
        page.wait_for_timeout(200)
        shot(page, "v2-06-keyboard")

        box.fill("zzzqqq")
        page.wait_for_timeout(700)
        shot(page, "v2-07-no-results")

        box.fill("骑行")
        page.wait_for_selector("[data-row]", timeout=8000)
        page.wait_for_timeout(300)
        page.locator("[data-row]", has_text="骑行服").first.click()
        page.wait_for_timeout(150)
        dbg(page, "after-jump-click")
        page.wait_for_timeout(300)  # shot mid-flash (1.6s ease-out starts fading late)
        shot(page, "v2-08-jump-message")

        # friend panel: 2 incoming requests + 2 outgoing pending + 3 accepted
        page.wait_for_selector("text=待处理请求", timeout=4000)
        page.wait_for_timeout(200)
        shot(page, "v2-09-friend-panel")

        # accept 小小's request -> moves into the accepted list
        before = page.locator("button", has_text="✓").count()
        req_row = page.locator("div.flex.items-center.gap-2", has_text="小小").first
        dbg(page, "before-accept")
        req_row.locator("button").first.click()
        page.wait_for_timeout(400)
        dbg(page, "after-accept")
        page.wait_for_timeout(300)
        after = page.locator("button", has_text="✓").count()
        print(f"  accept buttons: {before} -> {after}")
        shot(page, "v2-10-accepted")

        # plugin hit -> settings opens on the plugins section
        page.locator(".h-11 input.input-field").fill("echo")
        page.wait_for_selector("[data-row]", timeout=8000)
        page.wait_for_timeout(300)
        page.locator("[data-row]", has_text="回声").first.click()
        page.wait_for_timeout(900)
        shot(page, "v2-11-plugin-settings")

        # narrow window: card must fit 92vw
        page.keyboard.press("Escape")
        ctx.close()
        ctx2 = browser.new_context(
            viewport={"width": 720, "height": 640}, locale="zh-CN", timezone_id="Asia/Shanghai"
        )
        page = ctx2.new_page()
        page.add_init_script(MOCK_JS)
        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        login(page)
        nb = page.locator(".h-11 input.input-field")
        nb.click()
        nb.fill("骑行")
        page.wait_for_selector("[data-row]", timeout=8000)
        page.wait_for_timeout(400)
        shot(page, "v2-12-narrow")
        ctx2.close()

        # dark mode card
        ctx3 = browser.new_context(
            viewport={"width": 1280, "height": 800}, locale="zh-CN", timezone_id="Asia/Shanghai"
        )
        page = ctx3.new_page()
        page.on("console", lambda m: misses.append(m.text) if "MOCK_MISS" in m.text else None)
        page.add_init_script(MOCK_JS + ";\ntry{localStorage.setItem('cchat-dark','1')}catch(e){}")
        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        login(page)
        db = page.locator(".h-11 input.input-field")
        db.click()
        db.fill("骑行")
        page.wait_for_selector("[data-row]", timeout=8000)
        page.wait_for_timeout(400)
        shot(page, "v2-13-dark")
        ctx3.close()
        browser.close()

    if misses:
        print("MOCK MISSES:")
        for m in sorted(set(misses)):
            print("  " + m)
    else:
        print("no mock misses")
    print("DONE")


if __name__ == "__main__":
    main()
