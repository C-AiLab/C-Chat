#!/usr/bin/env python3
"""Visual check of the squad-invite card (the game plugin's "new message
format") in the real chat window. Reuses the visual_v2_check.py mock-IPC
harness; injects three game-plugin messages into Alice's DM:
  - an OWN squad-invite card (sender = me)
  - a RECEIVED squad-invite card (sender = Alice)
  - a game chat card reply
Then screenshots the bubbles and the join-button interaction.

Run with vite dev already listening on :5199.
"""

import sys

from playwright.sync_api import sync_playwright

OUT = "/tmp/render"
BASE = "http://localhost:5199"

MOCK_JS = r"""
(() => {
  const ME = { username: 'Zed', peer_id: 'peer-zed-7f3a9c11', avatar_type: 'initials', avatar_data: 'Z' };
  let friends = [
    { peer_id: 'peer-alice-01aa', username: 'Alice', avatar_type: 'initials', avatar_data: 'A', is_accepted: true, is_incoming: false, online: true },
  ];
  const groups = [];
  const T = (n, h, m) => `2026-11-${String(n).padStart(2, '0')}T${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}:00+08:00`;

  const INVITE = (host, players) => JSON.stringify({
    card: {
      style: 'squad-invite',
      mode: '示例射击扩展', map: '零号大坝', host, players, max: 4,
      note: host + ' 的小队', rid: '7KQ2',
      rows: [ { type: 'button', id: 'join_squad', label: '加入小队', style: 'primary' } ],
    },
  });
  const CHATMSG = (t) => JSON.stringify({ card: { rows: [ { type: 'text', text: t } ] } });

  const messages = [
    { id: 120, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: ME.peer_id, sender_username: 'Zed', content_type: 'plugin:cc.game.demo/chat', content: CHATMSG('收到，马上上线'), timestamp: T(15, 20, 52), is_sent: true, delivery_state: 'sent' },
    { id: 119, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'plugin:cc.game.demo/squad-invite', content: INVITE('Alice', 2), timestamp: T(15, 20, 40), is_sent: false, delivery_state: 'sent' },
    { id: 118, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: ME.peer_id, sender_username: 'Zed', content_type: 'plugin:cc.game.demo/squad-invite', content: INVITE('Zed', 1), timestamp: T(15, 20, 20), is_sent: true, delivery_state: 'sent' },
    { id: 101, chat_id: 'peer-alice-01aa', chat_type: 'direct', sender_peer_id: 'peer-alice-01aa', sender_username: 'Alice', content_type: 'text', content: '晚上来一局示例射击扩展？', timestamp: T(15, 20, 10), is_sent: false, delivery_state: 'sent' },
  ];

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
      case 'get_groups': return groups;
      case 'get_messages': {
        const rows = messages.filter((m) => m.chat_id === args.chatId);
        const off = args.offset || 0, lim = args.limit || 100;
        return rows.slice(off, off + lim);
      }
      case 'get_receipt_counts': return {};
      case 'get_message_telemetry': return null;
      case 'get_safety_code': return null;
      case 'global_search': {
        const q = String(args.query || '').toLowerCase();
        const res = { friends: [], groups: [], messages: [], plugins: [] };
        for (const f of friends)
          if (f.username.toLowerCase().includes(q)) res.friends.push({ peer_id: f.peer_id, username: f.username, avatar_type: f.avatar_type, avatar_data: f.avatar_data, online: f.online });
        return res;
      }
      case 'plugin_ui_action': return { ok: true, delivered: 'takeover' };
      case 'plugin_list': return [];
      case 'plugin_paths': return { root: '/plugins', inbox: '/plugins/inbox' };
      case 'get_setting_cmd': return null;
      case 'set_setting_cmd': return null;
      case 'get_discovered_peers': return [];
      case 'execute_command': return null;
      case 'list_commands': return [];
      case 'ext_security_status': return { safe_mode: false, abnormal_exits: 0, ui_takeover_active: null };
      default:
        if (cmd.startsWith('plugin:')) return null;
        console.warn('MOCK_MISS ' + cmd + ' ' + JSON.stringify(args));
        return null;
    }
  }

  let cbSeq = 0;
  window.__CALLS = [];
  window.__TAURI_INTERNALS__ = {
    invoke: (cmd, args, options) => {
      window.__CALLS.push(cmd);
      try { return Promise.resolve(handle(cmd, args)); } catch (e) { return Promise.reject(e); }
    },
    transformCallback: (cb, once) => ++cbSeq,
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' }, currentWebviewWindow: { label: 'main' }, windows: [], webviews: [] },
    plugins: {},
  };
  try { localStorage.setItem('cchat-lang', 'zh-CN'); } catch (e) {}
})();
"""


def shot(page, name):
    page.screenshot(path=f"{OUT}/{name}.png")
    print(f"  shot {name}")


def main():
    misses = []
    with sync_playwright() as p:
        browser = p.chromium.launch()
        ctx = browser.new_context(
            viewport={"width": 1280, "height": 800}, locale="zh-CN", timezone_id="Asia/Shanghai"
        )
        page = ctx.new_page()
        page.on("console", lambda m: misses.append(m.text) if "MOCK_MISS" in m.text else None)
        page.add_init_script(MOCK_JS)

        page.goto(BASE)
        page.wait_for_selector("input[type=password]", timeout=15000)
        page.get_by_placeholder("在此输入密码").fill("123456")
        page.get_by_role("button", name="登录", exact=True).click()
        page.wait_for_selector("aside", timeout=8000)
        page.wait_for_timeout(700)

        # Open Alice's DM via the sidebar friend entry.
        page.locator("aside").get_by_text("Alice", exact=True).first.click()
        page.wait_for_selector("[data-mid]", timeout=8000)
        page.wait_for_timeout(500)
        # Full-page capture: every message regardless of the viewport fold.
        page.screenshot(path=f"{OUT}/sq-01-chat-invites.png", full_page=True)
        print("  shot sq-01-chat-invites (full page)")

        # The received invite card: badge + count pill + join button.
        info = page.evaluate(
            """() => {
              const btns = [...document.querySelectorAll('button')].filter(b => b.textContent.trim() === '加入小队');
              const badges = [...document.querySelectorAll('main div')].filter(d => d.textContent.trim() === '小队邀请').length;
              return { joinButtons: btns.length, badges, msgs: document.querySelectorAll('[data-mid]').length };
            }"""
        )
        print(f"  cards: joinButtons={info['joinButtons']} badges={info['badges']} msgs={info['msgs']}")

        # Tap the join button on the RECEIVED invite (the last one).
        page.get_by_role("button", name="加入小队").last.click()
        page.wait_for_timeout(400)
        shot(page, "sq-02-join-tapped")
        ctx.close()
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
