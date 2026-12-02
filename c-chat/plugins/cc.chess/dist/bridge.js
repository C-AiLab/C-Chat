// 视图 ⇄ 宿主的最小桥。只实现这个插件真正用到的三条：storage、realtime、chat。
//
// 协议（docs/BRIDGE.md v1）：
//   宿主 → 视图：cc:init（一次）、cc:net.event（房间帧）
//   视图 → 宿主：cc:ready、cc:resize、cc:storage.*、cc:net.*、cc:chat.*
// 每个请求带自增 rid，宿主用同一个 rid 回 .result。
//
// 页面是 opaque origin（sandbox="allow-scripts"），所以 postMessage 的
// targetOrigin 只能是 '*'；也因为同一个原因，这里没有任何 localStorage 之外的
// 持久化手段——真正的落盘走宿主。
//
// 桥发不出去时不要假装成功：所有调用返回 { ok, ... }，调用方自己决定降级。

const CALL_TIMEOUT_MS = 8000;

export function connectBridge() {
  let nextRid = 0;
  const pending = new Map();
  const frameHandlers = new Set();
  let init = null;

  const initPromise = new Promise((resolve) => {
    const onInit = (d) => {
      init = d;
      resolve(d);
    };
    window.addEventListener('message', (ev) => {
      const d = ev.data;
      if (!d || typeof d !== 'object') return;

      if (d.type === 'cc:init') {
        onInit(d);
        return;
      }
      if (d.type === 'cc:net.event') {
        for (const fn of frameHandlers) {
          try {
            fn(d);
          } catch {
            /* 一个监听器坏了不能拖垮其它监听器 */
          }
        }
        return;
      }
      if (typeof d.rid === 'number' && pending.has(d.rid)) {
        const resolve = pending.get(d.rid);
        pending.delete(d.rid);
        resolve(d);
      }
    });
  });

  const request = (type, extra = {}) =>
    new Promise((resolve) => {
      const rid = ++nextRid;
      pending.set(rid, resolve);
      try {
        window.parent.postMessage({ type, rid, ...extra }, '*');
      } catch (e) {
        pending.delete(rid);
        resolve({ ok: false, error: String(e) });
      }
      window.setTimeout(() => {
        if (pending.has(rid)) {
          pending.delete(rid);
          resolve({ ok: false, error: 'timeout' });
        }
      }, CALL_TIMEOUT_MS);
    });

  // 告诉宿主：脚本起来了，可以发 cc:init 了（iframe onLoad 之后宿主才发）。
  const boot = () => {
    try {
      window.parent.postMessage({ type: 'cc:ready' }, '*');
    } catch {
      /* 宿主还没挂上 listener，无所谓：它 onLoad 时照样发 cc:init */
    }
  };

  const onFrame = (fn) => {
    frameHandlers.add(fn);
    return () => frameHandlers.delete(fn);
  };

  const api = {
    init: initPromise,
    boot,
    onFrame,
    get context() {
      return init ?? {};
    },
    get services() {
      return (init && Array.isArray(init.services) ? init.services : []) ?? [];
    },
    has(service) {
      return api.services.includes(service);
    },
    storage: {
      async get(key) {
        const r = await request('cc:storage.get', { key });
        return r.ok ? r.value : null;
      },
      async set(key, value) {
        return request('cc:storage.set', { key, value });
      },
      async del(key) {
        return request('cc:storage.delete', { key });
      },
      async keys() {
        const r = await request('cc:storage.keys');
        return r.ok ? r.keys ?? [] : [];
      },
    },
    net: {
      async join(room) {
        return request('cc:net.join', { room });
      },
      async leave(room) {
        return request('cc:net.leave', { room });
      },
      /** reached = 真的送到几个人；0 表示房间里没人，不是成功。 */
      async send(room, payload) {
        return request('cc:net.send', { room, payload });
      },
    },
    chat: {
      async send(text) {
        return request('cc:chat.send', { text });
      },
    },
    /** 只有拿了 clipboard:write 才会成功；拿不到就让调用方退回手动复制。 */
    clipboard: {
      async set(text) {
        return request('cc:clipboard.set', { text });
      },
    },
  };

  return api;
}
