// One extension view, in an isolated frame.
//
// The isolation is the point:
//
//   * `sandbox="allow-scripts"` and nothing else — no `allow-same-origin`, so
//     the page runs on an opaque origin. It cannot read this window's DOM, its
//     storage, its cookies, or call `invoke`. A view is a tenant, not a roommate.
//   * Assets come from `ccasset` (the host protocol), which refuses disabled
//     packages, traversal and the manifest. `file://` never appears.
//   * The only conversation is postMessage, and the host filters by
//     `event.source`, so another frame on the page cannot impersonate it.
//
// The bridge is `v1` now (card 20): init / ready / resize / storage, plus the
// realtime band (`cc:net.*`), the chat service (`cc:chat.*`), the outbound
// proxy (`cc:http.*`) and the view's own log (`cc:log`). What each message
// means — fields, limits, error strings — is frozen in `docs/BRIDGE.md`; this
// file is the implementation, that file is the promise.

import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { listen } from '@tauri-apps/api/event';
import { api, type ExtDesktopStatus } from '../lib/api';
import { themePackFromCustom, themePackFromDeclared } from '../lib/themePack';
import { useAppStore } from '../stores/appStore';

export interface ExtensionViewProps {
  extensionId: string;
  viewId: string;
  /** Absolute URL built by the host (`ExtensionViewInfo.url`). */
  src: string;
  title: string;
  /** Header line, e.g. the extension name. Omit for a bare frame. */
  chrome?: string;
  /** Extra facts for `cc:init` (e.g. which chat a canvas view is opened in). */
  context?: Record<string, string>;
  /** Fill the container instead of honouring `cc:resize`. Used by the tab and
   *  canvas containers, where the host already owns the box. */
  fill?: boolean;
  /** Rooms this package declared. Sent in `cc:init`; the view may only join
   *  names from here (the backend refuses the rest). */
  rooms?: string[];
  /** Services the host will actually honour under the user's current grants
   *  (`storage`, `realtime`). A view can degrade instead of failing loudly. */
  services?: string[];
  /** Facts about the host itself the view may need to explain its own limits
   *  (卡 F 修正): today `{ closeToTray }`. Sent in `cc:init.host`, and again as
   *  `cc:host` whenever it changes while the frame is open — a package that
   *  only works resident must be able to say so, and must stop saying it the
   *  moment the user flips the switch. */
  host?: Record<string, unknown>;
}

/** What the backend emits for one inbound frame. */
interface ExtFrameEvent {
  extension_id: string;
  room: string;
  from: string;
  payload: string;
  at: string;
}

const MIN_H = 120;
const MAX_H = 900;

/** The contract this frame speaks, frozen in `docs/BRIDGE.md` (card 20).
 *  A view reads it from `cc:init`; v1 adds messages, never removes or reshapes
 *  one. Bump the number only when a message stops meaning what it meant. */
export const BRIDGE_VERSION = 1;

export default function ExtensionFrame({
  extensionId,
  viewId,
  src,
  title,
  chrome,
  context,
  fill,
  rooms,
  services,
  host,
}: ExtensionViewProps) {
  const { t, i18n } = useTranslation();
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const [height, setHeight] = useState<number | null>(null);
  const [ready, setReady] = useState(false);

  // Safe mode: a view that never reaches `cc:ready` within 10 s counts as a
  // startup failure. Three consecutive failures auto-disable the package
  // backend-side (so a broken extension cannot keep breaking the client).
  useEffect(() => {
    if (ready) return;
    const timer = setTimeout(() => {
      api.extReportFailure(extensionId).catch(() => {});
    }, 10000);
    return () => clearTimeout(timer);
  }, [ready, extensionId]);
  /** The package folder moved on disk while this view was open (card 13). */
  const [stale, setStale] = useState(false);
  /** Host-owned remote-collaboration bar state. The plugin cannot hide this:
   *  it lives outside the iframe and stops/revokes through host commands. */
  const [desktop, setDesktop] = useState<ExtDesktopStatus | null>(null);
  const desktopRelevant = (services ?? []).some((s) => s === 'screen' || s === 'input');
  /** Bumped to remount the iframe — React reloads an iframe when its key
   *  changes, which re-reads every asset through `ccasset`. */
  const [reloadKey, setReloadKey] = useState(0);
  /** 视图要读剪贴板、但手里没有票（卡 30）：就在这一层问，别让插件自己
   *  去设置页找一个它指不出来的按钮。 */
  const [clipAsk, setClipAsk] = useState(false);
  const clipRid = useRef<unknown>(null);
  /** Rooms this view actually opened, so unmount can close them. */
  const joined = useRef<Set<string>>(new Set());
  /** Latest granted services, read by the bridge listener without re-binding. */
  const servicesRef = useRef<string[]>(services ?? []);
  servicesRef.current = services ?? [];

  // Host-owned screen-share / remote-control bar poll. Only packages whose
  // L4 doors are open get polled, and only an active share or lease renders.
  useEffect(() => {
    if (!desktopRelevant) {
      setDesktop(null);
      return;
    }
    let alive = true;
    const tick = async () => {
      try {
        const status = await api.extDesktopStatus(extensionId);
        if (alive) setDesktop(status);
      } catch {
        // Package gone or backend shutting down: the bar simply disappears.
      }
    };
    void tick();
    const timer = window.setInterval(() => void tick(), 1500);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [desktopRelevant, extensionId]);

  useEffect(() => {
    setReady(false);
    // Leaving a view leaves its rooms. Backend `leave` is idempotent, so this
    // is safe even if the join never landed. Closing a view that holds the
    // remote-collaboration doors also drops any live screen share / control
    // lease: a share never outlives the frame that started it.
    return () => {
      const open = Array.from(joined.current);
      joined.current.clear();
      for (const room of open) {
        void api.extNetLeave(extensionId, room).catch(() => {});
      }
      if (servicesRef.current.some((s) => s === 'screen' || s === 'input')) {
        void api.extDesktopStop(extensionId).catch(() => {});
      }
    };
  }, [src, extensionId]);

  // "Save → see" (card 13): poll the package fingerprint. A watcher thread per
  // extension would be more machinery than a 2.5 s stat, and it costs nothing
  // while nobody is editing. When the folder moves, offer a reload — never yank
  // the frame out from under someone mid-keystroke.
  useEffect(() => {
    let alive = true;
    let baseline: string | null = null;
    const tick = async () => {
      try {
        const stamp = await api.extStamp(extensionId);
        if (!alive) return;
        if (baseline === null) {
          baseline = stamp;
        } else if (stamp !== baseline) {
          setStale(true);
        }
      } catch {
        // Package gone or unreadable: the frame will show its own error.
      }
    };
    void tick();
    const timer = window.setInterval(() => void tick(), 2500);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [extensionId, reloadKey]);

  // Frames arrive as one global event; each frame only forwards its own package.
  useEffect(() => {
    const pending = listen<ExtFrameEvent>('ext-frame', (ev) => {
      const p = ev.payload;
      if (p.extension_id !== extensionId) return;
      if (!joined.current.has(p.room)) return;
      frameRef.current?.contentWindow?.postMessage(
        { type: 'cc:net.event', room: p.room, from: p.from, payload: p.payload, at: p.at },
        '*',
      );
    });
    return () => {
      void pending.then((unlisten) => unlisten());
    };
  }, [extensionId]);

  useEffect(() => {
    const reply = (rid: unknown, payload: Record<string, unknown>) => {
      frameRef.current?.contentWindow?.postMessage(
        { type: 'cc:storage.result', rid, ...payload },
        '*',
      );
    };
    // Storage requests arrive as `cc:storage.*`. The extension id is NEVER
    // taken from the message — it comes from the prop, because a frame must
    // not be able to address another package's drawer.
    const handleStorage = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const key = typeof data.key === 'string' ? data.key : '';
      const value = typeof data.value === 'string' ? data.value : '';
      try {
        if (data.type === 'cc:storage.get') {
          reply(rid, { ok: true, value: await api.extStorageGet(extensionId, key) });
        } else if (data.type === 'cc:storage.set') {
          await api.extStorageSet(extensionId, key, value);
          reply(rid, { ok: true });
        } else if (data.type === 'cc:storage.delete') {
          reply(rid, { ok: true, existed: await api.extStorageDelete(extensionId, key) });
        } else if (data.type === 'cc:storage.keys') {
          reply(rid, { ok: true, keys: await api.extStorageKeys(extensionId) });
        }
      } catch (e) {
        // Backend refusals (quota, missing grant, disabled) are shown to the
        // view verbatim: it is the extension's own bug, and hiding it turns
        // into a silent data loss.
        reply(rid, { ok: false, error: String(e) });
      }
    };

    const handleNet = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const room = typeof data.room === 'string' ? data.room : '';
      const payload = typeof data.payload === 'string' ? data.payload : '';
      const replyNet = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:net.result', rid, ...body },
          '*',
        );
      };
      try {
        if (data.type === 'cc:net.join') {
          await api.extNetJoin(extensionId, room);
          joined.current.add(room);
          replyNet({ ok: true });
        } else if (data.type === 'cc:net.leave') {
          await api.extNetLeave(extensionId, room);
          joined.current.delete(room);
          replyNet({ ok: true });
        } else if (data.type === 'cc:net.send') {
          // `reached` matters: 0 is an error ("nobody is here"), never a
          // silent success the view could misread as "sent".
          replyNet({ ok: true, reached: await api.extNetSend(extensionId, room, payload) });
        }
      } catch (e) {
        replyNet({ ok: false, error: String(e) });
      }
    };

    // Card 18: one outbound request, decided by the host. The frame has no
    // network of its own (`connect-src 'none'`), so this is the only way out —
    // and the host re-checks the allowlist on every call, never trusting the
    // page's idea of what it may reach.
    const handleHttp = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const replyHttp = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:http.result', rid, ...body },
          '*',
        );
      };
      const url = typeof data.url === 'string' ? data.url : '';
      try {
        const answer = await api.extHttpRequest(extensionId, url, {
          method: typeof data.method === 'string' ? data.method : 'GET',
          headers:
            data.headers && typeof data.headers === 'object'
              ? (data.headers as Record<string, string>)
              : {},
          body: typeof data.body === 'string' ? data.body : undefined,
        });
        replyHttp({ ok: true, answer });
      } catch (e) {
        replyHttp({ ok: false, error: String(e) });
      }
    };

    // Card 23: one file the user picks in a native dialog. The view never learns
    // the path — it gets a handle, and the handle dies when the package does.
    const handleFile = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const replyBoard = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:file.result', rid, ...body },
          '*',
        );
      };
      try {
        if (data.type === 'cc:file.pick') {
          const purpose = typeof data.purpose === 'string' ? data.purpose : undefined;
          const picked = await api.extFilePick(extensionId, purpose);
          if (!picked) replyBoard({ ok: false, cancelled: true, error: 'the user cancelled' });
          else replyBoard({ ok: true, ...picked });
        } else if (data.type === 'cc:file.save') {
          const text = typeof data.text === 'string' ? data.text : '';
          const suggested = typeof data.suggestedName === 'string' ? data.suggestedName : undefined;
          const saved = await api.extFileSave(extensionId, text, suggested);
          if (!saved) replyBoard({ ok: false, cancelled: true, error: 'the user cancelled' });
          else replyBoard({ ok: true, ...saved });
        } else if (data.type === 'cc:file.read') {
          const handle = typeof data.handle === 'string' ? data.handle : '';
          const out = await api.extFileRead(extensionId, handle);
          replyBoard({ ok: true, ...out });
        }
      } catch (e) {
        replyBoard({ ok: false, error: String(e) });
      }
    };

    // Card 25: folders the user handed over. The view names a folder by alias
    // and a file by a path *relative to it*; the host resolves and fences.
    const handleDir = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const replyBoard = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:dir.result', rid, ...body },
          '*',
        );
      };
      const folder = typeof data.folder === 'string' ? data.folder : '';
      const path = typeof data.path === 'string' ? data.path : '';
      try {
        if (data.type === 'cc:dir.list') {
          const entries = await api.extDirList(extensionId, folder, path);
          replyBoard({ ok: true, entries });
        } else if (data.type === 'cc:dir.read') {
          const out = await api.extDirRead(extensionId, folder, path);
          replyBoard({ ok: true, ...out });
        } else if (data.type === 'cc:dir.write') {
          const text = typeof data.text === 'string' ? data.text : '';
          const out = await api.extDirWrite(extensionId, folder, path, text);
          replyBoard({ ok: true, ...out });
        }
      } catch (e) {
        replyBoard({ ok: false, error: String(e) });
      }
    };

    // Card 22: the system clipboard. Never silent — a successful write raises a
    // toast in the app, because the text is now readable by every other program.
    const handleClipboard = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const replyBoard = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:clipboard.result', rid, ...body },
          '*',
        );
      };
      const text = typeof data.text === 'string' ? data.text : '';
      try {
        if (data.type === 'cc:clipboard.get') {
          try {
            const out = await api.extClipboardRead(extensionId);
            replyBoard({ ok: true, ...out });
          } catch (e) {
            // 没票不是"异常"，是"还没问"。把问题放在这个视图自己头上，
            // 用户点一下就在这里读一次；插件拿到的仍然是同一条 rid 的结果。
            if (String(e).includes('has not allowed a clipboard read')) {
              clipRid.current = rid;
              setClipAsk(true);
              return;
            }
            throw e;
          }
        } else if (data.type === 'cc:clipboard.set') {
          const chars = await api.extClipboardWrite(extensionId, text);
          useAppStore.getState().showToast(t('extensions.clipboardWritten', { n: chars }), 'ok');
          replyBoard({ ok: true, chars });
        }
      } catch (e) {
        replyBoard({ ok: false, error: String(e) });
      }
    };

    // Card 21: one desktop notice. Text only — the title is the host's, so the
    // notice can never be dressed up as a message from a person or from C-Chat.
    const handleNotify = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const replyNotify = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:notify.result', rid, ...body },
          '*',
        );
      };
      const text = typeof data.text === 'string' ? data.text : '';
      try {
        if (data.type === 'cc:notify') {
          await api.extNotify(extensionId, text);
          replyNotify({ ok: true });
        }
      } catch (e) {
        replyNotify({ ok: false, error: String(e) });
      }
    };

    // The chat service: one message into the conversation this view was opened
    // in. Target and attribution come from the host, never from the frame.
    const handleChat = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const text = typeof data.text === 'string' ? data.text : '';
      const replyChat = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:chat.result', rid, ...body },
          '*',
        );
      };
      const chatId = context?.chatId;
      const chatType = context?.chatType;
      try {
        if (!chatId || !chatType) {
          throw new Error(t('extensions.noChatTarget'));
        }
        if (data.type === 'cc:chat.send') {
          const row = await api.extChatSend(extensionId, chatId, chatType, text);
          replyChat({ ok: true, id: row.id });
        } else if (data.type === 'cc:chat.sendMedia') {
          const handle = typeof data.handle === 'string' ? data.handle : '';
          await api.extChatSendMedia(extensionId, chatId, chatType, handle);
          replyChat({ ok: true });
        }
      } catch (e) {
        replyChat({ ok: false, error: String(e) });
      }
    };

    // Card 27: reading back the conversation on screen. Same target rule as
    // sending; the view never names a chat, so it cannot look elsewhere.
    const handleMessages = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const replyMessages = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:messages.result', rid, ...body },
          '*',
        );
      };
      const chatId = context?.chatId;
      const chatType = context?.chatType;
      try {
        if (!chatId || !chatType) {
          throw new Error(t('extensions.noChatTarget'));
        }
        const limit = typeof data.limit === 'number' ? data.limit : undefined;
        if (data.type === 'cc:messages.media') {
          const media = await api.extMessagesMedia(extensionId, chatId, chatType, limit);
          replyMessages({ ok: true, media });
        } else {
          const messages = await api.extMessagesRead(extensionId, chatId, chatType, limit);
          replyMessages({ ok: true, messages });
        }
      } catch (e) {
        replyMessages({ ok: false, error: String(e) });
      }
    };

    /** Card 16: a view with `ui:theme` granted may push a custom palette.
     *  Colours only — host validates hex, contrast and the backdrop token,
     *  derives the neutral palette, and keeps a clear only to its own pack. */
    const handleTheme = (data: Record<string, unknown>) => {
      const rid = data.rid;
      const replyTheme = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:theme.result', rid, ...body },
          '*',
        );
      };
      if (!servicesRef.current.includes('theme')) {
        replyTheme({ ok: false, error: 'ui:theme is not granted' });
        return;
      }
      const store = useAppStore.getState();
      if (data.type === 'cc:theme.clear') {
        const current = store.themePack;
        if (current && current.id !== extensionId) {
          replyTheme({ ok: false, error: 'the current theme belongs to another package' });
          return;
        }
        store.clearThemePack();
        replyTheme({ ok: true });
        return;
      }
      // A declared preset is applied by id, so it stays recognisable as that
      // preset (the extensions card highlights it) instead of becoming "custom".
      if (typeof data.preset === 'string') {
        const preset = data.preset;
        if (!/^[a-z0-9_-]{1,24}$/.test(preset)) {
          replyTheme({ ok: false, error: 'invalid preset id' });
          return;
        }
        api
          .listExtensions()
          .then((list) => {
            const ext = list.find((x) => x.id === extensionId);
            const th = ext?.themes?.find((t) => t.id === preset);
            if (!ext || ext.state !== 'enabled' || !th) {
              replyTheme({ ok: false, error: 'unknown theme preset' });
              return;
            }
            if (!th.reachable) {
              replyTheme({ ok: false, error: `theme preset is ${th.blocked || 'not reachable'}` });
              return;
            }
            useAppStore.getState().setThemePack(themePackFromDeclared(extensionId, th));
            replyTheme({ ok: true, packId: th.id, name: th.name });
          })
          .catch((e) => replyTheme({ ok: false, error: String(e) }));
        return;
      }
      const res = themePackFromCustom(extensionId, data, '自定义主题');
      if (!res.ok) {
        replyTheme({ ok: false, error: res.error });
        return;
      }
      store.setThemePack(res.pack);
      replyTheme({ ok: true, packId: res.pack.packId, name: res.pack.name });
    };

    /** Remote collaboration doors: screen capture + input control. Backend
     *  re-checks every L4 grant, session confirmation, lease token and limit;
     *  this handler only forwards the call and mirrors status to the bar. */
    const handleDesktop = async (data: Record<string, unknown>) => {
      const rid = data.rid;
      const replyDesktop = (body: Record<string, unknown>) => {
        frameRef.current?.contentWindow?.postMessage(
          { type: 'cc:desktop.result', rid, ...body },
          '*',
        );
      };
      try {
        if (data.type === 'cc:desktop.share') {
          if (typeof data.on !== 'boolean') throw new Error('`on` must be boolean');
          const status = await api.extDesktopShare(extensionId, data.on);
          setDesktop(status);
          replyDesktop({ ok: true, status });
        } else if (data.type === 'cc:desktop.capture') {
          const width = typeof data.width === 'number' ? data.width : undefined;
          const quality = typeof data.quality === 'number' ? data.quality : undefined;
          const shot = await api.extDesktopCapture(extensionId, width, quality);
          replyDesktop({ ok: true, ...shot });
        } else if (data.type === 'cc:desktop.grant') {
          const peer = typeof data.peer === 'string' ? data.peer : '';
          const label = typeof data.label === 'string' ? data.label : undefined;
          const seconds = typeof data.seconds === 'number' ? data.seconds : undefined;
          const lease = await api.extDesktopGrant(extensionId, peer, label, seconds);
          const status = await api.extDesktopStatus(extensionId);
          setDesktop(status);
          replyDesktop({ ok: true, lease, status });
        } else if (data.type === 'cc:desktop.revoke') {
          const status = await api.extDesktopRevoke(extensionId);
          setDesktop(status);
          replyDesktop({ ok: true, status });
        } else if (data.type === 'cc:desktop.stop') {
          const status = await api.extDesktopStop(extensionId);
          setDesktop(status);
          replyDesktop({ ok: true, status });
        } else if (data.type === 'cc:desktop.input') {
          const token = typeof data.token === 'string' ? data.token : '';
          if (!Array.isArray(data.events)) throw new Error('`events` must be an array');
          const ack = await api.extDesktopInput(
            extensionId,
            token,
            data.events as Array<Record<string, unknown>>,
          );
          replyDesktop({ ok: true, ...ack });
        } else if (data.type === 'cc:desktop.status') {
          const status = await api.extDesktopStatus(extensionId);
          setDesktop(status);
          replyDesktop({ ok: true, status });
        } else {
          replyDesktop({ ok: false, error: `unknown desktop action ${String(data.type)}` });
        }
      } catch (e) {
        replyDesktop({ ok: false, error: String(e) });
      }
    };

    const onMessage = (ev: MessageEvent) => {
      // Only this frame may talk to us.
      if (!frameRef.current || ev.source !== frameRef.current.contentWindow) return;
      const data = ev.data as Record<string, unknown> | null;
      if (!data || typeof data !== 'object') return;
      if (data.type === 'cc:ready') {
        setReady(true);
        api.extReportOk(extensionId).catch(() => {});
      } else if (data.type === 'cc:resize' && typeof data.height === 'number') {
        // A view may ask for room, within reason. It cannot ask for the window.
        setHeight(Math.min(MAX_H, Math.max(MIN_H, Math.round(data.height))));
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:storage.')) {
        void handleStorage(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:net.')) {
        void handleNet(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:http.')) {
        void handleHttp(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:chat.')) {
        void handleChat(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:messages.')) {
        void handleMessages(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:dir.')) {
        void handleDir(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:file.')) {
        void handleFile(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:clipboard.')) {
        void handleClipboard(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:notify.')) {
        void handleNotify(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:theme.')) {
        handleTheme(data);
      } else if (typeof data.type === 'string' && data.type.startsWith('cc:desktop.')) {
        void handleDesktop(data);
      } else if (data.type === 'cc:log') {
        // The developer's own log line (card 13). Best effort: a throttled or
        // refused line must never break the view that wrote it.
        const level = typeof data.level === 'string' ? data.level : 'info';
        const text = typeof data.text === 'string' ? data.text : '';
        if (text) void api.extLog(extensionId, level, text).catch(() => {});
      }
    };
    window.addEventListener('message', onMessage);
    return () => window.removeEventListener('message', onMessage);
  }, [extensionId, context?.chatId, context?.chatType, t]);

  // 调用方没给 host 事实的时候，自己问一次：插件在哪儿被打开都得读到同一个
  // 答案，不能因为宿主容器偷懒就让它以为"未驻留"。
  const [hostFacts, setHostFacts] = useState<Record<string, unknown> | undefined>(host);
  useEffect(() => {
    if (host) {
      setHostFacts(host);
      return;
    }
    let alive = true;
    api
      .getSetting('close_to_tray')
      .then((v) => {
        if (alive) setHostFacts({ closeToTray: v === '1' || v === 'true' });
      })
      .catch(() => {
        if (alive) setHostFacts({});
      });
    return () => {
      alive = false;
    };
  }, [host]);

  // 驻留开关被拨动之后，已经打开的视图不该还停在旧答案上。`cc:host` 是
  // `cc:init.host` 的增量版本：同样的字段，来得及。
  const hostJson = JSON.stringify(hostFacts ?? {});
  const hostRef = useRef(hostFacts);
  hostRef.current = hostFacts;
  const sentHost = useRef(hostJson);
  useEffect(() => {
    if (!ready || sentHost.current === hostJson) return;
    sentHost.current = hostJson;
    frameRef.current?.contentWindow?.postMessage(
      { type: 'cc:host', host: hostRef.current ?? {} },
      '*',
    );
  }, [hostJson, ready]);

  /** 回答视图刚才那次读剪贴板的请求：允许就补一张票再读一次，拒绝就明说。 */
  const settleClipboard = async (allow: boolean) => {
    const rid = clipRid.current;
    clipRid.current = null;
    setClipAsk(false);
    const post = (body: Record<string, unknown>) =>
      frameRef.current?.contentWindow?.postMessage(
        { type: 'cc:clipboard.result', rid, ...body },
        '*',
      );
    if (!allow) {
      post({ ok: false, error: 'the user declined the clipboard read' });
      return;
    }
    try {
      await api.extClipboardAllowRead(extensionId);
      const out = await api.extClipboardRead(extensionId);
      post({ ok: true, ...out });
    } catch (e) {
      post({ ok: false, error: String(e) });
    }
  };

  const sendInit = () => {
    const worn = useAppStore.getState().themePack;
    const toHex = (triplet?: string) => {
      if (!triplet) return null;
      const parts = triplet.split(' ').map(Number);
      if (parts.length !== 3 || parts.some((n) => !Number.isFinite(n))) return null;
      return `#${parts.map((n) => Math.max(0, Math.min(255, n)).toString(16).padStart(2, '0')).join('')}`;
    };
    frameRef.current?.contentWindow?.postMessage(
      {
        type: 'cc:init',
        bridge: BRIDGE_VERSION,
        extensionId,
        viewId,
        locale: i18n.language,
        rooms: rooms ?? [],
        services: services ?? [],
        host: hostFacts ?? {},
        theme: worn
          ? {
              id: worn.id,
              packId: worn.packId,
              name: worn.name,
              primary: toHex(worn.primaryRgb),
              accent: toHex(worn.accentRgb),
              surface: toHex(worn.surfaceRgb),
              ink: toHex(worn.inkRgb),
              dark: !!worn.dark,
              backdrop: worn.backdrop ?? '',
            }
          : null,
        ...(context ?? {}),
      },
      '*', // the frame is an opaque origin; '* ' is the only target that works
    );
  };

  return (
    <div className="flex flex-col min-h-0 flex-1">
      {chrome !== undefined && (
        <div className="flex items-center gap-1.5 px-2 py-1 text-[11px] text-text-secondary border-b">
          <span className="truncate">{chrome}</span>
          {!ready && <span className="opacity-60">· {t('extensions.loading')}</span>}
        </div>
      )}
      {clipAsk && (
        <div className="flex items-center justify-between gap-2 px-2 py-1 text-[11px] bg-primary/10 border-b border-primary/20">
          <span className="truncate">{t('extensions.clipboardAsked')}</span>
          <div className="flex items-center gap-1 shrink-0">
            <button
              className="btn-chip text-[10px] px-2 py-0.5"
              onClick={() => void settleClipboard(true)}
            >
              {t('extensions.clipboardAllowOnce')}
            </button>
            <button
              className="btn-chip text-[10px] px-2 py-0.5"
              onClick={() => void settleClipboard(false)}
            >
              {t('extensions.clipboardDeny')}
            </button>
          </div>
        </div>
      )}
      {stale && (
        <div className="flex items-center justify-between gap-2 px-2 py-1 text-[11px] bg-amber-500/12 border-b border-amber-600/30">
          <span className="truncate text-amber-800 dark:text-amber-200">
            {t('extensions.fileChanged')}
          </span>
          <button
            className="btn-chip text-[10px] px-2 py-0.5 shrink-0"
            onClick={() => {
              setStale(false);
              setReady(false);
              setReloadKey((k) => k + 1);
            }}
          >
            {t('extensions.reloadView')}
          </button>
        </div>
      )}
      {desktop && (desktop.active || desktop.controller) && (
        <div className="flex items-center gap-2 px-2 py-1 text-[11px] bg-red-600/15 border-b border-red-600/40">
          <span className="w-2 h-2 rounded-full bg-red-600 animate-pulse shrink-0" />
          <span className="truncate text-red-800 dark:text-red-200">
            {desktop.active &&
              t('extensions.desktopSharing', {
                time: `${Math.floor(desktop.expires_in / 60)}:${String(desktop.expires_in % 60).padStart(2, '0')}`,
              })}
            {desktop.controller &&
              `${desktop.active ? ' · ' : ''}${t('extensions.desktopController', {
                name: desktop.controller.label || desktop.controller.peer,
                time: `${Math.floor(desktop.controller.expires_in / 60)}:${String(desktop.controller.expires_in % 60).padStart(2, '0')}`,
              })}`}
          </span>
          <div className="ml-auto flex items-center gap-1 shrink-0">
            {desktop.controller && (
              <button
                className="btn-chip text-[10px] px-2 py-0.5"
                onClick={() => {
                  void api
                    .extDesktopRevoke(extensionId)
                    .then(setDesktop)
                    .catch(() => {});
                }}
              >
                {t('extensions.desktopRevoke')}
              </button>
            )}
            {desktop.active && (
              <button
                className="btn-chip text-[10px] px-2 py-0.5 text-red-700 dark:text-red-300"
                onClick={() => {
                  void api
                    .extDesktopStop(extensionId)
                    .then(setDesktop)
                    .catch(() => {});
                }}
              >
                {t('extensions.desktopStopShare')}
              </button>
            )}
          </div>
        </div>
      )}
      <iframe
        key={reloadKey}
        ref={frameRef}
        title={`${extensionId} · ${title}`}
        src={src}
        onLoad={sendInit}
        // Nothing but scripts: no same-origin, no forms, no popups, no top
        // navigation. The page cannot reach the app it lives in.
        sandbox="allow-scripts"
        referrerPolicy="no-referrer"
        className="w-full border-0 bg-transparent"
        style={{ height: fill ? '100%' : height ?? '100%' }}
      />
    </div>
  );
}
