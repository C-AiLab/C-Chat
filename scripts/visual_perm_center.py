#!/usr/bin/env python3
"""Visual + behavioural check for the 扩展权限中心 (extension permission
center) — the read-only aggregation UI over the two permission faces.

  Face A (普通插件 tab): PluginsSettings embedded verbatim (L1-L3 plugins
  + L4 .ccext extensions, plugin.json + PluginState grants).
  Face B (Hyper 扩展 tab): packages shipping a hyper.json — red/orange
  warning cards, capability chips, checkbox-gated enable confirmation.

Two modes:
  BASELINE=1  pre-change capture: settings plugins section + the L4 card
              ELEMENT screenshot (the embedding must not change it).
  (default)   the five scenarios:
    S1  permission center open, 普通插件 tab default, L4 element shot
    S2  Hyper tab: 3 cards (valid t1 / valid rich t4 / invalid t1)
    S3  tier-4 enable -> confirm modal; confirm DISABLED before the ack
    S4  ack checked -> confirm enabled -> click -> ext_set_enabled fired,
        toggle turns on; then tier-1 disable -> plugin_set_enabled fired
    S5  invalid card: toggle disabled + reason visible; empty-state mode

Drives the real frontend (vite :5199) in headless chromium with a fully
mocked Tauri IPC layer injected before page scripts. Captures -> /tmp/render.
"""

import os
import sys

from playwright.sync_api import sync_playwright

OUT = "/tmp/render"
BASE = "http://localhost:5199"
BASELINE = os.environ.get("BASELINE", "") == "1"

MOCK_JS = r"""
(() => {
  // ---- mock dataset ------------------------------------------------------
  const ME = { username: 'Zed', peer_id: 'peer-zed-7f3a9c11', avatar_type: 'initials', avatar_data: 'Z' };

  let friends = [
    { peer_id: 'peer-alice-01aa', username: 'Alice',   avatar_type: 'initials', avatar_data: 'A', is_accepted: true,  is_incoming: false, online: true },
    { peer_id: 'peer-bob-02bb',   username: 'Bob',     avatar_type: 'initials', avatar_data: 'B', is_accepted: true,  is_incoming: false, online: false },
    { peer_id: 'peer-qixing-77',  username: '骑行侠',  avatar_type: 'initials', avatar_data: '骑', is_accepted: true,  is_incoming: false, online: true },
  ];

  const groups = [
    { id: 1, name: '周末骑行群', announcement: '周六早八点河堤集合', topic: 'ride-weekend', my_role: 'owner', member_count: 5, history_sync_enabled: true, history_sync_limit: 200, disbanded: false, roster_version: 1 },
  ];

  const T = (n, h, m) => `2026-11-${String(n).padStart(2, '0')}T${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}:00+08:00`;

  const messages = [
    { id: 101, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'text', content: '下周的骑行活动定了吗？', timestamp: T(10, 9, 15), is_sent: false, delivery_state: 'sent' },
    { id: 102, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: ME.peer_id, sender_username: 'Zed', content_type: 'text', content: '定了，周六早上八点河堤集合', timestamp: T(10, 9, 22), is_sent: true, delivery_state: 'sent' },
  ];

  // plugin_list rows. `hyper` is the NEW read-only relay field (face B):
  //   null                          -> package presents no hyper.json
  //   {kind:'valid', manifest}      -> parsed+validated hyper.json
  //   {kind:'invalid', reason}      -> present but failed the kernel gate
  const plugins = [
    { id: 'cc-sample-echo', version: '0.1.0', state: 'enabled', name: { 'zh-CN': '回声插件', 'en-US': 'Echo' }, description: { 'zh-CN': '把收到的消息原样返回的演示插件', 'en-US': 'Demo plugin that echoes messages back' }, icon: '⚡', permissions: [], granted: [], grants: {}, granted_all: true, manifest_valid: true, message_types: [], installed_at: '2026-10-01T10:00:00+08:00', fault_note: '', tier: 1, ext_kind: 'plugin', has_native: false, has_ui_dist: false, native_running: false, crash_count: 0, fingerprints_intact: true, ui_takeover_active: false,
      hyper: { kind: 'valid', manifest: { id: 'cc.sample.echo', name: { 'zh-CN': '超级回声板', 'en-US': 'Hyper Echo Pad' }, version: '0.1.0', api: '1', min_host: '0.9.0', entry: 'shell/index.html', permissions: ['read:messages', 'storage'], shell: false, pipelines: { outbound: true, inbound: false }, ui_slots: [] } } },
    { id: 'neon-fx', version: '1.2.0', state: 'disabled', name: { 'zh-CN': '霓虹特效', 'en-US': 'Neon FX' }, description: { 'zh-CN': '为聊天窗口添加霓虹灯特效的特权扩展', 'en-US': 'Privileged extension adding neon effects' }, icon: '🧩', permissions: ['ui:override'], granted: ['ui:override'], grants: { 'ui:override': 'allow' }, granted_all: true, manifest_valid: true, message_types: [], installed_at: '2026-11-01T10:00:00+08:00', fault_note: '', tier: 4, ext_kind: 'extension', has_native: true, has_ui_dist: true, native_running: false, crash_count: 0, fingerprints_intact: true, ui_takeover_active: false,
      hyper: { kind: 'valid', manifest: { id: 'neon.fx.hyper', name: { 'zh-CN': '霓虹全能板', 'en-US': 'Neon HyperPad' }, version: '1.2.0', api: '1', min_host: '0.9.0', entry: 'shell/index.html', permissions: ['read:messages', 'send:messages', 'storage', 'access:network'], shell: true, pipelines: { outbound: true, inbound: true }, ui_slots: ['chat.toolbar.extra', 'window.titlebar.center'] } } },
    { id: 'broken-hyper', version: '0.3.0', state: 'disabled', name: { 'zh-CN': '破损清单演示', 'en-US': 'Broken manifest demo' }, description: { 'zh-CN': 'hyper.json 未通过校验的演示包', 'en-US': 'Demo package whose hyper.json fails validation' }, icon: '❓', permissions: [], granted: [], grants: {}, granted_all: true, manifest_valid: true, message_types: [], installed_at: '2026-11-05T10:00:00+08:00', fault_note: '', tier: 1, ext_kind: 'plugin', has_native: false, has_ui_dist: false, native_running: false, crash_count: 0, fingerprints_intact: true, ui_takeover_active: false,
      hyper: { kind: 'invalid', reason: 'unknown permission "crypto:keys" (known: ["read:messages", "send:messages", "storage", "access:network"])' } },
    { id: 'plain-helper', version: '2.0.0', state: 'enabled', name: { 'zh-CN': '翻译助手', 'en-US': 'Translate Helper' }, description: { 'zh-CN': '没有 hyper.json 的普通插件', 'en-US': 'A plain plugin without hyper.json' }, icon: '🌐', permissions: [], granted: [], grants: {}, granted_all: true, manifest_valid: true, message_types: [], installed_at: '2026-11-06T10:00:00+08:00', fault_note: '', tier: 1, ext_kind: 'plugin', has_native: false, has_ui_dist: false, native_running: false, crash_count: 0, fingerprints_intact: true, ui_takeover_active: false,
      hyper: null },
  ];

  function setPluginEnabled(id, enabled) {
    const p = plugins.find((x) => x.id === id);
    if (p) p.state = enabled ? 'enabled' : 'disabled';
  }

  // ---- global_search -----------------------------------------------------
  let firstSearch = true;
  const lc = (s) => (s || '').toLowerCase();
  function doSearch(q) {
    const res = { friends: [], groups: [], messages: [], plugins: [] };
    for (const f of friends) {
      if (lc(f.username).includes(lc(q)) || lc(f.peer_id).includes(lc(q)))
        res.friends.push({ peer_id: f.peer_id, username: f.username, avatar_type: f.avatar_type, avatar_data: f.avatar_data, online: f.online });
    }
    for (const g of groups) {
      if (lc(g.name).includes(lc(q)) || lc(g.topic).includes(lc(q)))
        res.groups.push({ id: g.id, name: g.name, topic: g.topic, member_count: g.member_count });
    }
    for (const m of messages) {
      if (lc(m.content).includes(lc(q)))
        res.messages.push({ id: m.id, chat_id: m.chat_id, chat_type: m.chat_type, sender_username: m.sender_username, content_type: m.content_type, snippet: m.content.slice(0, 46), timestamp: m.timestamp });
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
      case 'get_messages': {
        const rows = messages.filter((m) => m.chat_id === args.chatId);
        const off = args.offset || 0, lim = args.limit || 100;
        return rows.slice(off, off + lim);
      }
      case 'get_group_members': return [
        { peer_id: ME.peer_id, username: 'Zed', role: 'owner', joined_at: '2026-10-01T08:00:00+08:00' },
      ];
      case 'get_receipt_counts': return {};
      case 'get_message_telemetry': return null;
      case 'get_safety_code': return null;
      case 'global_search': {
        const res = doSearch(String(args.query || ''));
        if (firstSearch) { firstSearch = false; return new Promise((r) => setTimeout(() => r(res), 900)); }
        return res;
      }
      case 'plugin_list': {
        // Empty-state mode: strip every hyper view (no face-B rows).
        try {
          if (localStorage.getItem('cchat-mock-no-hyper') === '1')
            return plugins.map((p) => ({ ...p, hyper: null }));
        } catch (e) {}
        return plugins.map((p) => ({ ...p }));
      }
      case 'plugin_set_enabled': setPluginEnabled(String(args.pluginId), !!args.enabled); return null;
      case 'ext_set_enabled': setPluginEnabled(String(args.extId), !!args.enabled); return null;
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


def login(page):
    page.get_by_placeholder("在此输入密码").fill("123456")
    page.get_by_role("button", name="登录", exact=True).click()
    page.wait_for_selector("aside", timeout=8000)
    page.wait_for_timeout(700)


def open_plugins_settings(page):
    """Global-search a plugin hit -> settings opens on the plugins section
    (works both pre-change and post-change)."""
    box = page.locator(".h-11 input.input-field")
    box.click()
    box.fill("echo")
    page.wait_for_selector("[data-row]", timeout=8000)
    page.wait_for_timeout(300)
    page.locator("[data-row]", has_text="回声").first.click()
    # PluginsSettings mounted == the dashed install drop zone is present.
    page.wait_for_selector('button[class*="border-dashed"]', timeout=8000)
    page.wait_for_timeout(400)


L4_CARD = 'div.rounded-xl[class*="border-red-500/30"]'


def calls(page):
    return page.evaluate("() => window.__CALLS || []")


def main():
    os.makedirs(OUT, exist_ok=True)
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
        page.wait_for_timeout(300)
        login(page)
        open_plugins_settings(page)

        if BASELINE:
            # ---- pre-change baseline: the L4 card element, verbatim --------
            shot(page, "perm-base-settings")
            card = page.locator(L4_CARD).first
            card.scroll_into_view_if_needed()
            card.screenshot(path=f"{OUT}/perm-base-l4card.png")
            print("  shot perm-base-l4card (element)")
            assert page.locator(L4_CARD).count() == 1, "expected exactly one L4 card"
            ctx.close()
            browser.close()
            print("BASELINE DONE")
            return

        # ---- S1: permission center, 普通插件 tab default -------------------
        assert page.locator('[data-perm-tab="plugins"]').count() == 1, "inner plugins tab missing"
        assert page.locator('[data-perm-tab="hyper"]').count() == 1, "inner hyper tab missing"
        shot(page, "perm-s1-plugins-tab")
        card = page.locator(L4_CARD).first
        card.scroll_into_view_if_needed()
        card.screenshot(path=f"{OUT}/perm-s1-l4card.png")
        print("  shot perm-s1-l4card (element)")
        # S1b: the settings modal scrolls — the install drop zone (pushed
        # below the fold by the new inner tab bar) must stay reachable.
        modal = page.locator('div.max-w-md[class*="max-h-[85vh]"]')
        modal.evaluate("el => { el.scrollTop = el.scrollHeight; }")
        page.wait_for_timeout(300)
        assert page.locator('button[class*="border-dashed"]').is_visible(), \
            "install drop zone must be reachable by scrolling the modal"
        shot(page, "perm-s1b-modal-scrolled")

        # ---- S2: Hyper tab, three cards ------------------------------------
        page.locator('[data-perm-tab="hyper"]').click()
        page.wait_for_selector("[data-hyper-card]", timeout=8000)
        assert page.locator("[data-hyper-card]").count() == 3, "expected 3 hyper cards"
        page.wait_for_timeout(300)
        shot(page, "perm-s2-hyper-tab")

        # ---- S3: tier-4 enable -> confirm modal, gate LOCKED before ack ----
        page.locator('[data-hyper-card="neon-fx"] [data-hyper-toggle]').click()
        page.wait_for_selector("[data-hyper-confirm-modal]", timeout=8000)
        page.wait_for_timeout(200)
        shot(page, "perm-s3-confirm-modal")
        confirm = page.locator("[data-hyper-confirm]")
        assert confirm.is_disabled(), "GATE FAILURE: confirm enabled before the ack checkbox"
        assert page.locator("[data-hyper-confirm-modal]").inner_text().find("crypto") == -1, \
            "invalid hyper package must never reach the enable modal"
        # S3b: the modal body scrolls — the ack checkbox and the buttons
        # (below 8 capability cards) must be reachable and visible.
        body = page.locator("[data-hyper-confirm-modal] div.card")
        body.evaluate("el => { el.scrollTop = el.scrollHeight; }")
        page.wait_for_timeout(300)
        assert page.locator("[data-hyper-ack]").is_visible(), "ack checkbox must be reachable"
        assert confirm.is_visible(), "confirm button must be reachable"
        shot(page, "perm-s3b-modal-scrolled")
        body.evaluate("el => { el.scrollTop = 0; }")
        page.wait_for_timeout(200)

        # ---- S4: ack -> confirm -> ext_set_enabled fired, toggle on --------
        page.locator("[data-hyper-ack]").check()
        assert not confirm.is_disabled(), "GATE FAILURE: confirm still disabled after ack"
        confirm.click()
        page.wait_for_selector("[data-hyper-confirm-modal]", state="detached", timeout=8000)
        page.wait_for_timeout(500)
        assert "ext_set_enabled" in calls(page), "tier-4 enable must call ext_set_enabled"
        cls = page.locator('[data-hyper-card="neon-fx"] [data-hyper-toggle]').get_attribute("class")
        assert cls and "bg-primary" in cls, "toggle must turn on after confirm"
        shot(page, "perm-s4-tier4-enabled")

        # tier-1 DISABLE: direct call (no consent modal for stopping)
        page.locator('[data-hyper-card="cc-sample-echo"] [data-hyper-toggle]').click()
        page.wait_for_timeout(500)
        assert "plugin_set_enabled" in calls(page), "tier-1 toggle must call plugin_set_enabled"
        assert page.locator("[data-hyper-confirm-modal]").count() == 0, "disable must not open the modal"
        shot(page, "perm-s4b-tier1-disabled")

        # ---- S5: invalid card — disabled toggle + visible reason -----------
        broken = page.locator('[data-hyper-card="broken-hyper"]')
        assert page.locator('[data-hyper-card="broken-hyper"] [data-hyper-toggle]').is_disabled(), \
            "invalid manifest must disable the toggle"
        reason = page.locator("[data-hyper-invalid-reason]").inner_text()
        assert "crypto:keys" in reason, f"reason not shown on the card: {reason!r}"
        broken.scroll_into_view_if_needed()
        broken.screenshot(path=f"{OUT}/perm-s5-invalid-card.png")
        print("  shot perm-s5-invalid-card (element)")
        ctx.close()

        # ---- S5b: empty state (no package ships a hyper.json) --------------
        ctx2 = browser.new_context(
            viewport={"width": 1280, "height": 800}, locale="zh-CN", timezone_id="Asia/Shanghai"
        )
        page = ctx2.new_page()
        page.on("console", lambda m: misses.append(m.text) if "MOCK_MISS" in m.text else None)
        page.add_init_script(MOCK_JS + ";\ntry{localStorage.setItem('cchat-mock-no-hyper','1')}catch(e){}")
        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        login(page)
        open_plugins_settings(page)
        page.locator('[data-perm-tab="hyper"]').click()
        page.wait_for_timeout(400)
        assert page.locator("[data-hyper-card]").count() == 0, "no hyper rows expected"
        assert page.locator("[data-hyper-empty]").count() == 1, "graceful empty state missing"
        shot(page, "perm-s5b-empty-state")
        ctx2.close()
        browser.close()

    if misses:
        print("MOCK MISSES:")
        for m in sorted(set(misses)):
            print("  " + m)
        sys.exit(1)
    print("ALL SCENARIOS DONE")


if __name__ == "__main__":
    main()
