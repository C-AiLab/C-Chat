#!/usr/bin/env node
// Scaffold a v2 extension package (card 13).
//
//   node tools/new-extension.mjs cc.my.tool
//   node tools/new-extension.mjs cc.my.tool --out D:\some\folder
//
// Zero dependencies, one file, no build step: the output is exactly what the
// host loads. It writes a package that already speaks the bridge — `cc:init`,
// `cc:log`, `cc:storage.*` — so the first thing an author sees when they open
// it is their own log line, not a blank rectangle.

import { mkdirSync, writeFileSync, existsSync } from 'node:fs';
import { join, resolve } from 'node:path';

const ID_RE = /^[a-z][a-z0-9._-]{1,63}$/;

function usage(message) {
  if (message) console.error(`\n  ${message}\n`);
  console.error(`  usage: node tools/new-extension.mjs <id> [--out <dir>] [--name <显示名>]`);
  console.error(`  ids look like cc.my.tool (lowercase, dots/dashes, 2–64 chars)\n`);
  process.exit(1);
}

const args = process.argv.slice(2);
const id = args.find((a) => !a.startsWith('--'));
if (!id) usage('missing extension id');
if (!ID_RE.test(id)) usage(`"${id}" is not a valid id (lowercase letters, digits, . _ -, must start with a letter)`);

const flag = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : fallback;
};
const outRoot = resolve(flag('out', process.cwd()));
const displayName = flag('name', id.replace(/^cc\./, ''));
const dir = join(outRoot, id);

if (existsSync(join(dir, 'manifest.json')) || existsSync(join(dir, 'index.html'))) {
  usage(`refusing to overwrite ${dir} — it already has a manifest.json or index.html`);
}

mkdirSync(dir, { recursive: true });

const manifest = {
  // The one required version field: this host understands schema 2 only.
  manifest_version: 2,
  id,
  name: displayName,
  version: '0.1.0',
  description: '由 new-extension 脚手架生成的最小扩展。',
  author: '',
  permissions: [],
  views: [
    {
      id: 'main',
      title: displayName,
      container: 'tab',
      entry: 'index.html',
      description: '工作区页签里的一个视图。',
    },
  ],
};

writeFileSync(join(dir, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`, 'utf8');

writeFileSync(
  join(dir, 'index.html'),
  `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>${displayName}</title>
<style>
  :root { color-scheme: light dark; }
  body { margin: 0; font: 14px/1.6 system-ui, -apple-system, "Segoe UI", sans-serif; padding: 20px; }
  h1 { font-size: 18px; margin: 0 0 4px; }
  .muted { opacity: .6; font-size: 12px; }
  .row { display: flex; gap: 8px; flex-wrap: wrap; margin: 12px 0; }
  button { font: inherit; padding: 6px 12px; border-radius: 10px; border: 1px solid rgba(127,127,127,.4);
           background: rgba(127,127,127,.12); cursor: pointer; }
  button:hover { background: rgba(127,127,127,.2); }
  pre { background: rgba(127,127,127,.12); padding: 10px; border-radius: 10px; white-space: pre-wrap; word-break: break-word; }
</style>
</head>
<body>
  <h1>${displayName}</h1>
  <div class="muted">宿主给的服务：<span id="services">（还没收到 cc:init）</span></div>
  <div class="row">
    <button id="log">写一条日志</button>
    <button id="save">存一下（需要 storage）</button>
    <button id="load">读回来</button>
  </div>
  <pre id="out">点任意按钮试试。</pre>

<script>
  // The host never hands the package its own id: it is bound to this frame,
  // and every bridge call re-checks the package's state and grants.
  var services = [];
  var out = document.getElementById('out');
  function say(line) { out.textContent = line + '\\n' + out.textContent; }

  window.addEventListener('message', function (ev) {
    var d = ev.data || {};
    if (d.type === 'cc:init') {
      services = d.services || [];
      document.getElementById('services').textContent = services.length ? services.join('、') : '（这个包没有任何授权）';
      parent.postMessage({ type: 'cc:ready' }, '*');
    } else if (d.type === 'cc:storage.result') {
      say(d.ok ? ('存储返回：' + JSON.stringify(d.value ?? d.existed ?? null)) : ('存储拒绝：' + d.error));
    }
  });

  var rid = 0;
  document.getElementById('log').onclick = function () {
    parent.postMessage({ type: 'cc:log', level: 'info', text: '你好，宿主。现在是 ' + new Date().toLocaleTimeString() }, '*');
    say('日志已发给宿主 — 到 设置 → 扩展 → 看它自己的日志 里读。');
  };
  document.getElementById('save').onclick = function () {
    parent.postMessage({ type: 'cc:storage.set', rid: ++rid, key: 'hello.at', value: new Date().toISOString() }, '*');
    say('存储写入请求已发出…');
  };
  document.getElementById('load').onclick = function () {
    parent.postMessage({ type: 'cc:storage.get', rid: ++rid, key: 'hello.at' }, '*');
    say('存储读取请求已发出…');
  };

  // Views inside a sidebar may ask for height; tabs and canvases own their box.
  parent.postMessage({ type: 'cc:resize', height: document.body.scrollHeight }, '*');
</script>
</body>
</html>
`,
  'utf8',
);

writeFileSync(
  join(dir, 'README.md'),
  `# ${displayName}

一个 v2 扩展包（${id}）。没有构建步骤，\`index.html\` 就是视图。

## 跑起来

1. 把整个 \`${id}/\` 文件夹放进扩展目录（设置 → 扩展 → 打开扩展目录）。
2. 在设置里点“刷新”，卡片出现后点“启用”。
3. 因为视图声明在 \`tab\` 容器里，启用后会多一个页签。
4. 改完 \`index.html\` 保存，页签上会出现“文件刚被改过 · 重新加载”。

## 桥（postMessage）

| 发出去 | 意思 |
| --- | --- |
| \`{type:'cc:ready'}\` | 我准备好了（宿主会回 \`cc:init\`） |
| \`{type:'cc:resize', height}\` | 侧栏视图请求高度（120–900） |
| \`{type:'cc:log', level, text}\` | 写进这个包自己的日志（设置页可看） |
| \`{type:'cc:storage.set', rid, key, value}\` | 写自己的抽屉（需要 \`storage\` 且用户点了允许） |
| \`{type:'cc:storage.get', rid, key}\` | 读回来 |
| \`{type:'cc:storage.delete', rid, key}\` / \`keys\` | 删 / 列 |

| 收到 | 意思 |
| --- | --- |
| \`cc:init {extensionId, viewId, locale, rooms, services}\` | 首帧：你是谁、这边能调用什么 |
| \`cc:storage.result {rid, ok, value?, error?}\` | 上面对应的回答 |
| \`cc:net.result\` / \`cc:net.event\` | 实时信道（声明了 \`realtime.rooms\` 才有） |
| \`cc:chat.result\` | 写聊天（声明了 \`send:messages\` 才有） |

## 想加权限

改 \`manifest.json\` 的 \`permissions\`，然后在设置里逐项答。名字必须来自宿主白名单，写错的话卡片会直接报“有这一版不认识的权限”。
`,
  'utf8',
);

console.log(`\n  已生成 ${dir}`);
console.log(`  下一步：把整个文件夹放进 设置 → 扩展 → 打开扩展目录 里，点刷新、启用。\n`);
