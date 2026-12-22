# C-Chat 扩展桥接契约 v1

> 冻结于 2026-12-01 · 主机 0.9.0 · 实现见 `src/components/ExtensionFrame.tsx`、`src-tauri/src/ext/`
>
> 这份文件是**承诺**，不是说明书。v1 里写下的消息名、字段名、字段类型、上限、拒绝前提，只要还是 v1 就不许改：加东西可以，改名、改形状、改含义不行。
> 你写的包如果按这份文件跑不通，那是主机的 bug，不是你的。

---

## 0 一句话

视图跑在一个**不透明源**的 `iframe` 里：`sandbox="allow-scripts"`，没有 `allow-same-origin`。它读不到宿主的 DOM、存储、cookie，也调不了 `invoke`。
两个世界之间只有 `postMessage` 这一条通道，而**每一次请求，宿主都在自己这一侧重新判一次权限**——包里写的"我允许过"从来不算数。

## 1 版本与协商

- 宿主在 `cc:init` 里给出 `bridge: 1`。这是唯一需要读的版本号。
- 只有**破坏性变更**才 +1：改消息名、改字段、收紧上限、改拒绝前提。
- 新增消息、新增可选字段**不** +1——所以"v1 的包"在 v1.x 上永远能跑。
- 包不需要声明自己要哪一版；读到 `bridge` 比自己的新，就少用自己不认识的东西。

## 2 传输

| 项 | 事实 |
|---|---|
| 包 → 宿主 | `window.parent.postMessage(msg, '*')` |
| 宿主 → 包 | `frame.contentWindow.postMessage(msg, '*')` |
| target 为什么是 `'*'` | 视图是不透明源，没有别的 target 可用；身份安全靠的是下面的 `event.source` 校验，不是 target |
| 宿主如何认人 | 只接受 `event.source === 该 iframe.contentWindow` 的消息。同页另一个 frame 冒充不了，宿主自己的脚本也冒充不了 |
| 载荷 | 必须是结构化克隆能过的：普通对象、数组、字符串、数字、布尔。函数、DOM 节点、Transferable 会被丢掉 |
| 资源 | 走 `ccasset` 协议：Windows/Android 上形如 `http://ccasset.localhost/<包id>/<入口>`，其它平台 `ccasset://localhost/<包id>/<入口>`。`file://` 永不出现；宿主拒绝路径穿越、拒绝未启用的包、拒绝直接读 `manifest.json` |
| 包自己的网络 | CSP 是 `default-src 'none'` … `connect-src 'none'`。`fetch` / `XHR` / `WebSocket` 一律失败。**出去只有一条路：`cc:http.request`** |

## 3 时序

```
iframe 载入 entry（ccasset）
   ↓ load
宿主 → cc:init                （rooms / services / context 只在这里给一次）
   ↓
视图 → cc:ready               （宿主这才停止显示「加载中」）
   ↓
任意方向的请求与推送
   ↓ 视图卸载（关画布 / 切会话 / 换视图）
宿主自动 leave 这个视图开过的所有房间
```

先发请求、后收 `cc:init` 技术上可以，但你不知道 `services`，多半会拿到 "not granted"。按顺序来。

## 4 视图 → 宿主

每条请求都必须带 `rid`（见 §6）。

### 4.1 `cc:ready`

```js
parent.postMessage({ type: 'cc:ready' }, '*');
```

### 4.2 `cc:resize`

```js
parent.postMessage({ type: 'cc:resize', height: 320 }, '*');
```

`height` 是数字，夹紧到 **120–900**。`canvas` / `tab` 容器里高度由宿主决定，这条被忽略。

### 4.3 存储：`cc:storage.*`

```js
// 读
parent.postMessage({ type: 'cc:storage.get', rid: 1, key: 'draft' }, '*');
// 写
parent.postMessage({ type: 'cc:storage.set', rid: 2, key: 'draft', value: '...' }, '*');
// 删
parent.postMessage({ type: 'cc:storage.delete', rid: 3, key: 'draft' }, '*');
// 列键
parent.postMessage({ type: 'cc:storage.keys', rid: 4 }, '*');
```

应答（`cc:storage.result`）：

| 请求 | 成功载荷 |
|---|---|
| `get` | `{ ok: true, value: string \| null }` |
| `set` | `{ ok: true }` |
| `delete` | `{ ok: true, existed: boolean }` |
| `keys` | `{ ok: true, keys: string[] }` |

上限：键名 ≤ **128 字节**、值 ≤ **32 KiB**、一个包 ≤ **256 个键**、总量 ≤ **128 KiB**；键名不能为空、不能含控制字符。
**包 id 不来自消息**，永远取这个 frame 自己的 id——一个视图无法寻址别人的抽屉。

### 4.4 实时：`cc:net.*`

```js
parent.postMessage({ type: 'cc:net.join',  rid: 1, room: 'lobby' }, '*');
parent.postMessage({ type: 'cc:net.send',  rid: 2, room: 'lobby', payload: '{"x":1}' }, '*');
parent.postMessage({ type: 'cc:net.leave', rid: 3, room: 'lobby' }, '*');
```

应答（`cc:net.result`）：`join`/`leave` 是 `{ ok: true }`；`send` 是 `{ ok: true, reached: number }`。

- `reached` 是这一帧实际投给了几个对端。**0 不是成功**，是"这会儿没人在"——别把它当已送达。
- 只能 join 清单里 `realtime.rooms` 声明过的名字，别的会被拒。房间 ≤ **4 个**，座位 ≤ **32**。
- `payload` 是字符串，≤ **2048 字节**（UTF-8）。发送 ≤ **30 帧/秒**，接收 ≤ **120 帧/秒**，超了丢帧不是报错。
- 房间是信道不是存储：没人在，消息就没了。

### 4.5 出口：`cc:http.request`

```js
parent.postMessage({
  type: 'cc:http.request',
  rid: 1,
  method: 'GET',
  url: 'https://api.example.com/zen',
  headers: { 'accept': 'text/plain' },   // 可选
  body: undefined,                        // 可选，字符串
}, '*');
```

应答（`cc:http.result`）：

```js
{ type: 'cc:http.result', rid: 1, ok: true, answer: {
    status: 200,
    content_type: 'text/plain',
    bytes: 1234,
    truncated: false,
    body: '…',          // 能当文本读时是解码后的文本
    body_base64: '…'    // 永远是原始字节
} }
```

硬规则（全部由宿主执行，包说什么都不改变）：

| 项 | 值 |
|---|---|
| 方法 | `GET` `POST` `PUT` `PATCH` `DELETE`，别的拒 |
| 能去哪 | 只有清单 `http.hosts` 里那几条（≤8 条），别的在**打开连接之前**就拒 |
| URL | ≤ 2048 字符；不许带凭据（`user:pass@`）；只 `http` / `https` |
| 请求头 | ≤ 16 个；名字只 `A-Za-z0-9-_`；值 ≤ 1024 且无控制字符；`host` `content-length` `connection` `transfer-encoding` `cookie` `set-cookie` `proxy-authorization` `upgrade` 属于宿主，禁设 |
| 请求体 | ≤ 256 KiB |
| 响应 | ≤ 1 MiB，超了截断并置 `truncated: true` |
| 跳转 | **不跟**。302/301 原样返回，要跟就自己再发一次 |
| 超时 | 10 秒 |
| 频率 | ≤ 60 次/分钟、≤ 16 MiB/分钟 |
| 审计 | 每次尝试（成或败）写一行，**query string 一定被剔除** |

### 4.6 聊天：`cc:chat.send`

```js
parent.postMessage({ type: 'cc:chat.send', rid: 1, text: '今天的榜单好了' }, '*');
```

应答（`cc:chat.result`）：`{ ok: true, id: 12345 }`。

- 只有 `canvas` 容器里、被打开在某个会话上的视图才有目标；`chatId` / `chatType` 由宿主从上下文给，**不读消息里的同名字段**。
- ≤ **500 字**，≤ **20 条/分钟**。
- 消息带包名归属：用户看得出这条是扩展发的，不会被误认为人打的。

### 4.7 日志：`cc:log`

```js
parent.postMessage({ type: 'cc:log', level: 'warn', text: 'no data yet' }, '*');
```

`level` 取 `debug` / `info` / `warn` / `error`，未知值落到 `info`。单行 ≤ **500 字**，换行被压平成空格。每个包在内存里留最近 **120 行**，设置页「开发者」里能看、能清。宿主丢弃也不会影响视图。

### 4.8 通知：`cc:notify`

```js
parent.postMessage({ type: 'cc:notify', rid: 1, text: '榜单已经更新' }, '*');
```

应答（`cc:notify.result`）：`{ ok: true }` / `{ ok: false, error }`。

- **标题不是你的。** 视图只给正文，通知标题永远是包自己的名字。所以一条通知不可能伪装成某人发的消息、伪装成 C-Chat 本身、或伪装成别的包。
- ≤ **200 字**；换行被压平成空格，控制字符被丢掉。
- ≤ **3 秒一条**、≤ **5 条/分钟**。
- 系统可能拒绝（关掉了通知、Linux 没有通知服务），那就 `ok:false`，理由原样给你。
- 宿主记账只记字数和标题，**不记正文**：用户在通知里看到的话，宿主不该再留一份。

这条消息是**加法**，`bridge` 仍然是 `1`。

### 4.9 剪贴板：`cc:clipboard.set`

```js
parent.postMessage({ type: 'cc:clipboard.set', rid: 2, text: '抄这段：abcdef' }, '*');
```

应答（`cc:clipboard.result`）：`{ ok: true, chars: 14 }` / `{ ok: false, error }`。

剪贴板是这个平台上唯一"写出去的东西立刻被**所有别的程序**读到"的地方，所以这一条比通知严得多：

- **只写不读。** 没有 `cc:clipboard.get`，`clipboard:read` 仍是 L4、仍关着。包永远不知道剪贴板里原来是什么。
- **每次都会告诉用户。** 写成功时宿主在应用里弹一条提示：「扩展改写了剪贴板（N 字），60 秒后自动恢复」。不静默改写，是不让"复制地址、粘贴成另一个地址"这种把戏有藏身之处。
- **会自己收回。** 60 秒后宿主再看一眼剪贴板：**只有内容仍然完全等于它写进去的那段**，才把原来的内容放回去。中间有人（用户、别的包、别的程序）写过任何东西，就不动——剪贴板不是包的。
- ≤ **8000 字**（是粘贴，不是传文件）；控制字符被丢掉，换行和制表符保留；首尾空白被裁掉。
- ≤ **1 秒一条**、≤ **10 条/分钟**。
- 宿主记账只记**字数**，**不记正文**：写进剪贴板的话，别的程序能读，宿主自己没必要再存一份。

这条消息也是**加法**，`bridge` 仍然是 `1`。

### 4.10 文件：`cc:file.pick` / `cc:file.read`

```js
// 请用户选一个文件
parent.postMessage({ type: 'cc:file.pick', rid: 3, purpose: '导入一份名单' }, '*');
// → { type: 'cc:file.result', rid: 3, ok: true, handle: 'f1', name: '名单.csv', size: 2048 }
// → { type: 'cc:file.result', rid: 3, ok: false, cancelled: true, error: 'the user cancelled' }

// 读它
parent.postMessage({ type: 'cc:file.read', rid: 4, handle: 'f1' }, '*');
// → { type: 'cc:file.result', rid: 4, ok: true, name: '名单.csv', size: 2048, text: '…' }
// → { type: 'cc:file.result', rid: 4, ok: false, error: 'too large: …' }
```

两条请求共用一个应答类型 `cc:file.result`，靠 `rid` 对应。

- **拿不到路径。** 应答里只有 `handle`、`name`、`size`。没有绝对路径、没有目录、没有"读我旁边那个文件"。`name` 只是文件名，用来显示。
- **`purpose` 会出现在对话框标题里**，最多 80 字，控制字符被丢掉；不填就写 `` Pick a file for `你的 id` ``。用户有权知道是谁在问。
- **选中 ≠ 永久可读。** 每个包最多同时留 **16 个 handle**；关掉扩展、卸载、重启应用，全部作废，再读要重新选。
- **只读文本，一次 ≤ 1 MiB。** 不是 UTF-8 就报错（`not a text file`）。大于 1 MiB 的文件在读的时候被拒；选的时候就超过 64 MiB 的，当场拒。
- **读也有额度**：**30 次/分钟**、**8 MiB/分钟**。
- **取消不是错误**：`ok:false, cancelled:true`。视图该安静地什么都不做。
- 宿主记账写 `` `2048 bytes from `名单.csv`` ``——**记字节数和文件名，不记内容**。

### 4.11 存文件：`cc:file.save`

```js
parent.postMessage(
  { type: 'cc:file.save', rid: 5, text: '……', suggestedName: '便签.txt' },
  '*',
);
// → { type: 'cc:file.result', rid: 5, ok: true, name: '便签.txt', size: 42 }
// → { type: 'cc:file.result', rid: 5, ok: false, cancelled: true, error: 'the user cancelled' }
```

- **位置由用户在「另存为」里选。** 视图只能给 `suggestedName`（去掉斜杠与控制字符，≤80 字），给不了路径。
- **覆盖是系统问的。** 目标已存在时，原生对话框先问用户要不要替换；宿主拿到的已经是"用户同意过"的答案。
- ≤ **2 MB** 文本；**10 次/分钟**。
- **落盘是原子的**：先写同目录下的临时文件再改名，中途崩掉只会留下旧文件，不会留下半截新文件。拒绝写符号链接（防止把写入引到别处）、拒绝写只读文件、拒绝写目录。
- 记账写 `` `42 bytes into `便签.txt`` ``，**不记内容**。

这也是**加法**，`bridge` 仍然是 `1`。

### 4.12 文件夹：`cc:dir.list` / `cc:dir.read`

```js
parent.postMessage({ type: 'cc:dir.list', rid: 6, folder: 'd1', path: '' }, '*');
// → { type: 'cc:dir.result', rid: 6, ok: true, entries: [{ name: 'a.txt', dir: false, size: 12 }, …] }

parent.postMessage({ type: 'cc:dir.read', rid: 7, folder: 'd1', path: 'sub/a.txt' }, '*');
// → { type: 'cc:dir.result', rid: 7, ok: true, name: 'a.txt', size: 12, text: '…' }
```

- **`folder` 是代号，不是路径。** 用户把哪个文件夹交给这个包，它就有哪个代号（`d1`、`d2`…，按提交的先后）。代号只在这一个包里有意义；换一个包，同样的 `d1` 什么都不指。
- **`path` 是相对那个文件夹的路径**，用 `/` 分隔，`''` 表示根本身。有没有爬出去由宿主判：`..`、绝对路径、指向外面的软链接，三种都会被 `canonicalize` 抓到，然后回 `that path is outside the folder`。
- **列目录不列隐藏项、不列软链接**，一层最多 **500 条**，文件夹排前面。
- **读文件**：只读纯文本、≤ **1 MiB**，和"你选的文件"共用同一份额度（**30 次/分钟**、**8 MiB/分钟**）。
- 用户收回文件夹的那一刻，这个代号就作废（`unknown folder …`）。

### 4.15.1 发一张图：`cc:chat.sendMedia`

```js
// 先让用户自己选一张（cc:file.pick，需要 files:read:picked），拿到 handle
parent.postMessage({ type: 'cc:chat.sendMedia', rid: 12, handle: 'f1' }, '*');
// → { type: 'cc:chat.result', rid: 12, ok: true }
```

- **图必须是用户选的。** `handle` 只能来自 `cc:file.pick`；不是本包选出来的句柄一律 `unknown handle`。扩展始终拿不到路径，宿主自己读字节。
- **只发图片**（png / jpg / jpeg / webp / gif / bmp），最多 **8 MB**，**5 秒一张、每分钟 6 张**。文本走 `cc:chat.send`，这里不接受文字参数。
- **会话还是视图所在的那个**，`direct` 要是好友、`group` 要是你在的群，与发文字同一套判断。
- 气泡由宿主生成（含缩略图），账本记一条 `chat:send-media`，只写字节数和会话，不写文件名。

加法，`bridge` 仍然是 `1`。

### 4.12.1 读剪贴板：`cc:clipboard.get`

```js
parent.postMessage({ type: 'cc:clipboard.get', rid: 11 }, '*');
// → { type: 'cc:clipboard.result', rid: 11, ok: true, text: '…', chars: 12, truncated: false }
// → { type: 'cc:clipboard.result', rid: 11, ok: false, error: 'the user has not allowed a clipboard read just now' }
```

- **权限不够，人也没有点头的时候，什么都不会发生。** 需要 `clipboard:read` 是 `allow`，**并且**用户在设置里点过「允许读一次」——那一按生成一张票，**60 秒内有效、读一次就作废**。
- **不是常开开关。** 允许之后，之后的每一次复制都不会自动被读；每次读都要重新点。
- **只读文字**，最多 **8000 字**，超出截断并在 `truncated` 里说。账本只记字数，不记内容。
- 失败信息是给视图转述给人的：`the user has not allowed a clipboard read just now` 的意思是"去设置里点一下"。

加法，`bridge` 仍然是 `1`。

### 4.13 往文件夹里写：`cc:dir.write`

```js
parent.postMessage(
  { type: 'cc:dir.write', rid: 8, folder: 'd1', path: 'notes/今日.txt', text: '内容' },
  '*',
);
// → { type: 'cc:dir.result', rid: 8, ok: true, name: '今日.txt', size: 6 }
```

- **同一个代号，多一个开关。** 文件夹行上记着 `read` 还是 `write`：用户在设置里把某个已交的文件夹"允许写入"，那一行就地升级，代号不变。所以 `cc:dir.write` 用的 `folder` 和 `cc:dir.list` / `cc:dir.read` 一模一样。
- **门是两把锁**：权限 `files:write:common` 得是 `allow`，那个文件夹行也得是 `write`。少一把就回错，不会默默降级。
- **围栏和读一样**：解析父目录再拼文件名，`..` / 绝对路径 / 指到外面的软链接都出不去。目标若是目录、软链接、只读文件，直接拒绝。
- **原子落盘**：先在同目录写 `.<name>.cc-tmp-<pid>`，再 rename 盖过去。中途崩，旧文件还是完整的。
- **限额**：只写文本，≤ **2 MiB**，和"另存为"共用 **10 次/分钟**。
- 新建文件是允许的（父目录必须在文件夹内且存在）；但 `''`、`sub/` 这种没有文件名的路径不是一次保存。

加法，`bridge` 仍然是 `1`。

### 4.14 读回当前会话：`cc:messages.read`

```js
parent.postMessage({ type: 'cc:messages.read', rid: 9, limit: 30 }, '*');
// → { type: 'cc:messages.result', rid: 9, ok: true, messages: [
//      { from: '小林', text: '晚上吃什么', time: '2026-12-02T10:01:00Z', mine: false },
//      { from: '我',   text: '都行',       time: '2026-12-02T10:01:30Z', mine: true }
//   ] }
```

- **会话由宿主给，不由视图选。** 就是视图被打开时所在的那个会话；`direct` 要是好友，`group` 要是你在的群。没有"列出我所有会话"，也没有搜索。
- **只有文字。** 图片、文件、语音、自定义类型一律不在返回里；已撤回的消息也不在。
- **一次一扇窗，不是一个档案馆**：最新 **30** 条、合计 **4000 字**、每条最多 1000 字（超出截断加 `…`）、**1 秒一次 / 10 次每分钟**。`limit` 会被夹到 30 以内。
- **按时间正序返回**，视图从上往下渲染即可。
- **`from` 是显示名**，自己发的写 `我`；不给对方 ID，视图没法拿它去寻址。
- **权限名是新的，不是旧名的升级。** 旧名 `read:messages` 一直说的是"只收新消息事件、读不到历史"，所以历史读取要用 `read:messages:text` 再问一次。

加法，`bridge` 仍然是 `1`。

### 4.14.1 权限名的细分：`send:messages:text`

`cc:chat.send` 的行为一个字没变，但清单里可以只写 `send:messages:text`——它只承诺"发一行文字"，不承诺图片、文件或自定义消息。宿主对两个名字的判断完全一致（`services_for` 与 `ext::chat::check_service` 都认），因为它们描述的能力本来就一样，只是新名字更诚实。

加法，`bridge` 仍然是 `1`。

### 4.15 这个会话里的图片：`cc:messages.media`

```js
parent.postMessage({ type: 'cc:messages.media', rid: 10, limit: 20 }, '*');
// → { type: 'cc:messages.result', rid: 10, ok: true, media: [
//      { kind: 'image', name: '照片.png', size: 12033, thumb: 'data:image/png;base64,…',
//        time: '2026-12-02T12:00:00Z', mine: false },
//      { kind: 'file',  name: '周报.pdf', size: 40211, thumb: null, time: '…', mine: true }
//   ] }
```

- **同一个会话、同一套窗口**：还是视图所在的那个会话，最新 **20** 条，合计 **256 KiB** 的缩略图，频率与文字共用（1 秒一次 / 10 次每分钟）。
- **只有缩略图。** `thumb` 是聊天记录里本来就存着的那张（≤ 64 KiB base64），图片消息才有；文件消息永远 `null`，只给名字和大小。
- **不给路径、不给 transfer id、不给原图。** 想要原图，用 `cc:file.pick` 让用户自己选。
- 权限是独立的一项 `read:messages:media`；文字那项不会顺带打开它。

加法，`bridge` 仍然是 `1`。

### 4.16 主题：`cc:theme.apply` / `cc:theme.clear`

需要 `ui:theme`（服务名 `theme`）。视图只能交颜色和一个闭集夜空名字，不能交 CSS。

```js
// 套用清单里声明过的预设（packId 保持为该预设 slug，扩展卡片能认出它）
parent.postMessage({ type: 'cc:theme.apply', rid: 11, preset: 'meteor' }, '*');
// → { type: 'cc:theme.result', rid: 11, ok: true, packId: 'meteor', name: '流星' }

// 或者交一套自定义配色；surface/ink 必须成对且对比度 ≥ 4.5:1
parent.postMessage({
  type: 'cc:theme.apply', rid: 12, name: '自定义',
  primary: '#10a37f', accent: '#8ab4ff',
  surface: '#0b0d10', ink: '#e6e8eb', backdrop: 'meteor'
}, '*');
// → { type: 'cc:theme.result', rid: 12, ok: true, packId: 'custom', name: '自定义' }

// 取下自己当前套用的主题；别的包正穿着时拒绝
parent.postMessage({ type: 'cc:theme.clear', rid: 13 }, '*');
// → { type: 'cc:theme.result', rid: 13, ok: true }
```

- 颜色只收 `#RGB` / `#RRGGBB`；`backdrop` 只收 `stars` / `meteor` / 空串；`name` 最多 16 字。
- 中性色板（背景加深、次级文字、边框）由宿主按背景/文字色推导，视图不能指定。
- 失败回复 `{ type: 'cc:theme.result', rid, ok: false, error }`：未授权 `ui:theme is not granted`、未知预设 `unknown theme preset`、对比度不足等。

### 4.17 本机桌面协作：`cc:desktop.*`

需要 `screen:capture`（服务名 `screen`）或 `input:control`（服务名 `input`）。这两扇门是宿主级通用 L4 动词，默认拒绝；即使扩展卡片里已选「允许」，**每次**开始共享、每次授权控制仍由宿主强制弹一次确认（没有「总是允许」）。当前宿主只在 Windows 上实现截屏与键鼠注入，其他平台返回明确的「不支持」错误。

```js
// 开始/停止整个屏幕共享（每次开始都要宿主确认；上限 30 分钟）
parent.postMessage({ type: 'cc:desktop.share', rid: 21, on: true }, '*');
// → { type: 'cc:desktop.result', rid: 21, ok: true, status: { active: true, expires_in: 1800, controller: null, supported: true } }

// 取一帧 JPEG（共享必须处于活跃状态；宿主限速 ≥180ms 一帧）
parent.postMessage({ type: 'cc:desktop.capture', rid: 22, width: 960, quality: 45 }, '*');
// → { ok: true, jpeg_base64: '…', width: 960, height: 540, bytes: 41234, at: 1733000000123 }

// 授权一位访客控制键鼠（每次都要宿主确认；默认 120 秒，夹紧 15–300 秒；同时只能一个控制者）
parent.postMessage({ type: 'cc:desktop.grant', rid: 23, peer: 'peer-id', label: '小明', seconds: 120 }, '*');
// → { ok: true, lease: { token: '…', peer: 'peer-id', label: '小明', expires_in: 120 }, status: {…} }

// 收回控制租约（保持共享）/ 停止共享并收回租约 / 查询状态
parent.postMessage({ type: 'cc:desktop.revoke', rid: 24 }, '*');
parent.postMessage({ type: 'cc:desktop.stop', rid: 25 }, '*');
parent.postMessage({ type: 'cc:desktop.status', rid: 26 }, '*');
// → { ok: true, status: { active, expires_in, controller: { peer, label, expires_in } | null, supported } }

// 在租约下注入一批输入（最多 32 个事件/批，文本最多 1200 字，最多 20 批/秒）
parent.postMessage({
  type: 'cc:desktop.input', rid: 27, token: '…',
  events: [
    { t: 'move', x: 0.5, y: 0.25 },
    { t: 'click', x: 0.5, y: 0.25, button: 'left' },
    { t: 'wheel', dy: -3 },
    { t: 'key', key: 'ctrl+v' },
    { t: 'text', text: 'hello' }
  ]
}, '*');
// → { ok: true, accepted: 5, lease_expires_in: 110 }
```

坐标 `x` / `y` 是主屏幕归一化坐标（0–1）；`click` 的 `button` 取 `left` / `right` / `middle`。`key` 支持常用单键与 Ctrl/Shift/Alt 组合（例如 `enter`、`esc`、`ctrl+c`、`ctrl+shift+z`）。将指针移到左上角（`x ≤ 0.008` 且 `y ≤ 0.008`）会立即吊销租约，该批事件不会注入。

宿主在 `ExtensionFrame` 的 iframe 之外渲染红色控制条（共享中显示到期时间，可一键「停止共享 / 收回控制」），插件无法隐藏或伪造。关闭视图、停用插件、收回权限、切换/删除账号都会立刻清理共享与租约。审计动作：`desktop-share-start/stop`、`desktop-control-grant/revoke/denied`、`desktop-input`（输入审计每秒最多一条，不记录输入文字）。该组消息是加法，`bridge` 仍为 `1`。

## 5 宿主 → 视图

### 5.1 `cc:init`

```js
{
  type: 'cc:init',
  bridge: 1,
  extensionId: 'cc.notes',
  viewId: 'panel',
  locale: 'zh-CN',

  rooms: ['lobby'],                    // 已经声明过的房间 id
  services: ['storage', 'realtime'],   // 现在真的能用的服务：同上，另加 clipboard / files / theme / screen / input
  host: { closeToTray: false },        // 宿主自身的事实，今天只有这一项
  theme: { id: 'cc.themes', packId: 'meteor', name: '流星',
           primary: '#10a37f', accent: '#8ab4ff',
           surface: '#0b0d10', ink: '#e6e8eb', dark: true, backdrop: 'meteor' }, // 没穿主题时为 null

  // 容器上下文，视容器而定：
  container: 'canvas',
  chatId: '…', chatType: 'direct', chatName: '…'
}
```

`services` 是**宿主当下真能给什么**，来自用户的授权，不是清单的愿望：
`[]` 表示暂时什么都不行——视图应当降级显示，而不是弹一个红色错误。

`host.closeToTray` 是"关窗口后进程还活着吗"。它**不是**权限，读它不需要声明任何东西；
不在 `cc:init` 里也不代表"关着"，而是**不知道**——包应当把不知道当成"可能没开"，把
依赖讲清楚（例如「当前未驻留后台，定时任务不会执行」），而不是静默地什么都不做。
这条提示归作者写，宿主不代劳。

开关被拨动后，宿主会给已打开的视图补发一条：

```js
{ type: 'cc:host', host: { closeToTray: true } }
```

字段与 `cc:init.host` 相同，整体替换，不是增量合并。

### 5.2 四种应答

`cc:storage.result`、`cc:net.result`、`cc:http.result`、`cc:chat.result`、`cc:notify.result`、`cc:clipboard.result`、`cc:file.result`、`cc:dir.result` 同一个形状：

```js
{ type: 'cc:net.result', rid: 2, ok: false, error: 'rate limit: 60 requests per minute' }
```

- `rid` 原样回显；
- 成功 `ok: true` + 各自的载荷；
- 失败 `ok: false, error: string`。`error` 是给人读的英文短句，形如 `` `cc.notes` is not enabled ``、`` permission `http` is not granted ``、`rate limit: 60 requests per minute`。可以直接显示给用户。

### 5.3 `cc:net.event`

```js
{ type: 'cc:net.event', room: 'lobby', from: 'peer-id', payload: '…', at: 1733000000123 }
```

只推给 join 过该房间的视图；`from` 是对端标识，同一对端稳定不变。

## 6 `rid` 规则

自己生成，每次请求唯一，并发不复用。宿主不解析、只回显。
**没有 `rid` 的请求不会被处理**——回复找不到落点，等于没发。

## 7 上限总表

| 面 | 上限 |
|---|---|
| 存储 | 键 128 B · 值 32 KiB · 256 键 · 总 128 KiB |
| 房间 | 4 个/包 · 32 座/间 |
| 帧 | 2048 B · 发 30 帧/s · 收 120 帧/s |
| 出口 | 8 host · 2048 字符 URL · 16 头 · 256 KiB 请求体 · 1 MiB 响应 · 10 s · 60 次/分 · 16 MiB/分 |
| 聊天 | 500 字 · 20 条/分 |
| 通知 | 200 字 · 3 秒间隔 · 5 条/分 |
| 剪贴板 | 8000 字 · 1 秒间隔 · 10 次/分 · 60 秒后收回 |
| 文件读 | 16 个 handle/包 · 1 MiB/次读取 · 30 次/分 · 8 MiB/分 · 选时上限 64 MiB |
| 文件写 | 2 MiB/次 · 10 次/分 · 只写用户当场指定的那一个文件 |
| 文件夹 | 8 个/包 · 一层 500 条 · 相对路径且必须留在文件夹里 · 读取额度与文件读共用 |
| 日志 | 500 字/行 · 120 行/包 |
| 桌面共享 | 每次开始都确认 · 最长 30 分钟 · 截屏 ≥180 ms/帧 · 宽 480–1600 · JPEG 质量 25–75 · 单帧 ≤1.6 MiB |
| 键鼠控制 | 每次授权都确认 · 15–300 秒（默认 120）· 同时 1 人 · 20 批/秒 · 32 事件/批 · 文本 1200 字/批 · 左上角紧急停止 |
| 视图高度 | 120–900 px（`canvas`/`tab` 容器忽略） |

## 8 权限与可达性

| 清单里的权限 | 打开的服务 | 用户没答应时 |
|---|---|---|
| `storage` | `services` 里有 `storage` | `cc:storage.*` 一律 `{ok:false}` |
| `access:network` + 声明了房间 | `realtime` | `cc:net.*` 被拒，房间不可达 |
| `send:messages` | `chat` | `cc:chat.send` 被拒 |
| `http` + `http.hosts` | `http` | 连接都不开 |
| `notify` | `services` 里有 `notify` | `cc:notify` 被拒，系统一条通知都不会弹 |
| `clipboard:write` | `services` 里有 `clipboard` | `cc:clipboard.set` 被拒，剪贴板一个字节都不动 |
| `files:read:picked` | `services` 里有 `files` | 连文件对话框都不弹，`cc:file.*` 一律被拒 |
| `files:write:picked` | 同上 | `cc:file.save` 被拒，一个字节都不落盘 |
| `files:read:common` | `services` 里有 `files`，且用户交过文件夹 | `cc:dir.*` 被拒；允许了但没交文件夹，同样什么都读不到 |
| `screen:capture` | `services` 里有 `screen` | `cc:desktop.share` / `capture` 被拒；即使已允许，开始共享仍需宿主当场确认 |
| `input:control` | `services` 里有 `input` | `cc:desktop.grant` / `input` 被拒；即使已允许，每次授权仍需宿主当场确认 |

`compat: ["localStorage"]` 是例外：它需要同时声明 `storage`，否则清单直接不合格。

## 9 `host.min_version` 的真相

它**只是声明**，不是闸门：今天的宿主不会因为它拒绝安装或拒绝运行。别用它做兼容分支——兼容看 `cc:init.bridge`。
`--validate-extension` 会把它和当前版本比一下并提示，仅此而已。

## 10 什么算破坏性变更（v1 里不许做）

- 改消息名、字段名、字段类型、字段语义；
- 收紧已有上限（放宽可以）；
- 把「总是有的字段」变成「有时没有」；
- 改拒绝的**前提**（同样是缺授权，不能今天还报 `not granted`、明天变成别的话）；
- 改 `rid` 回显规则；
- 在视图没请求时主动推一种 v1 没列的新消息。

要动这些，就发 v2，并在 `cc:init.bridge` 里说 2；v1 的包按 v1 继续跑。

## 11 自检三件套

1. **命令行校验**

   ```
   c-chat --validate-extension <包目录>
   c-chat --validate-extension <包目录> --json
   c-chat --validate-extension <包目录> --report check.txt
   ```

   它跑的是安装器**同一套** `Manifest::parse`，再核对「声明的入口是不是真在文件夹里」。退出码：`0` 收、`1` 拒、`2` 参数错。
   Windows 的 release 版会 attach 到启动它的控制台；从快捷方式启动没有控制台时，用 `--report <文件>`。

2. **视图自己的日志**：`cc:log` → 设置页「开发者」面板（最近 120 行，带等级）。被拒绝的请求也会以 `{ok:false}` 回到你的页面，别吞掉 `error`。

3. **存盘即见**：宿主每 2.5 秒比一次包指纹，变了在视图上方给一条「文件已改 · 重新载入」。不用重启应用。

目前**没有**独立的 mock 主机。最省事的本地回路是：debug 版应用 + 一个最小包（`panel.html` 只做 `parent.postMessage`），改完存盘、点重新载入。

## 12 v1 明确不做

- **wasm guest 没有桥**。沙箱的立场是零 host import；`cc:*` 只有页面能用。
- 视图摸不到 DOM、剪贴板、文件选择器、系统通知。
- 没有流式响应、没有上传分片、没有 cookie jar、不跟跳转。
- 没有跨包消息：两个扩展互相说不了话。
- 没有运行时改材质。主题是清单里两个颜色，模糊/半透明/阴影属于宿主。
