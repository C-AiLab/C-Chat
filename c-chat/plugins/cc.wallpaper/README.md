# 会话壁纸 · cc.wallpaper 0.3.0

每个会话一张自己的壁纸。壁纸有两个来源：**配方**（算出来的）和**我的图**（你拖进来的图，静的动的都行）。

## 它做什么

- **配方**：八张（极光、暮色、苔原、沙丘、宣纸、夜航、薄荷、樱灰），几 KB 一张，随便存。
- **我的图**：拖一张进来，或点一下选（jpg / png / webp / gif）。也能把之前导出的 `.svg` 拖回来，等于还原——动图还原回来还是动的。
- 三个旋钮对两个来源都生效：明暗、饱和、颗粒。配方是把 HSL 写回色标、把颗粒写进 SVG；照片是烘焙时用同样的 `ctx.filter` 和同一张噪点瓦片烤进像素——预览用 CSS 近似，导出/存盘用烘焙，两边参数一致。
- **按会话分开**：`bg:<chatId>`，换会话不会带上一个会话的选择（这条是测出来才补的，原来会静默继承）。
- **浅色自动换墨**：按壁纸平均亮度算 `data-tone`，白字在浅色图上自动变深，不靠盖遮罩去救——遮罩会把图糊掉。

## 照片为什么要压

宿主给扩展的抽屉很小，写在 `src-tauri/src/ext/storage.rs` 里：单个值 **32 KiB**、总共 **128 KiB**、最多 256 个键。一张手机照片是几 MB，塞不进去。

所以照片走两条路：

1. **存进抽屉**（「用这张」）：先烘成 1400 长边、质量优先的 JPEG，再量整条 JSON 的字节数，超过 30 KB 就往下压一档（先降质量到 0.62，再缩 20%）。实测一张 1200×1800 的图落成 **933×1400 / 约 24 KB**，整条记录 24,090 字节，进得去。**128 KB 总量意味着四五张就到顶**，满了会明确报错，不静默丢。
2. **导出**（「导出 SVG」）：烘到 1800 长边、质量 0.88，包进一段 `<svg><image href="data:..."/></svg>`（约 115 KB）。这是个能直接当 `background-image` 用的文件；下次拖回来就还原，连参数一起。

## 动图（GIF / 动态 WebP / APNG）

- 认：靠文件头判断，GIF 数图像描述符、WebP 找 `ANIM` 块、PNG 找 `acTL` 块，不靠扩展名。
- 预览：直接拿原图的 data URL 当 `background-image`，所以拖进来就是动的。
- **不做烘焙**：明暗、饱和、颗粒对它一律关掉。烘焙等于把动画压成一张静帧，那不如直接放图。
- 存：动图不能重编码（重编码就是重新压，动画就没了），所以原样量一次。进得去就存（实测一张 18 KB 的 GIF 落成 24,125 字节的记录），进不去就直说尺寸，不偷偷换成第一帧。
- 导出：`<svg><image href="data:image/gif;base64,..."/></svg>`。**这个 SVG 里的图仍然在动**——headless Chromium 里隔 400 ms 截两帧，CSS 背景和 SVG `<image>` 两处的像素都在变，不是靠想象。
- 宿主钩子那边同理：`image` 字段直接给 `background-image`，动图会自己播。

视频（mp4/webm）不行：`background-image` 只吃图片，要放视频得宿主开一个 `<video>` 槽，那是另一件事。

## 它做不到什么

聊天栏那一层背景由宿主画：`src/styles/globals.css` 的 `.canvas-wash` 两个 `radial-gradient`，颜色来自主题的 `--color-primary` / `--color-accent`。主题声明只有 `ThemeDecl { name, primary, accent }`，且 `deny_unknown_fields`、明确拒绝 `css` 字段——作者的理由：能搬像素的包就能藏权限开关。

所以**插件没法自己把图铺到消息后面**。这个包做完了画、选、按会话存、压缩、导出，缺的是宿主的一次读取。

## 接上只差宿主这几行

视图这侧不用改：`ChatWindow.tsx` 打开 canvas 视图时传的 context 里本来就有 `{ container:'canvas', chatId, chatType, chatName }`，`ExtensionFrame` 的 `key` 含 `activeChat.id`，换会话必然重挂、必然重新 `cc:init`。

宿主侧示意（不在本包里，也没动仓库）：

```tsx
// 配方记录里有 svg，照片记录里有 image —— 都是能直接当 background-image 的字符串
const [wall, setWall] = useState<string | null>(null);
useEffect(() => {
  if (!activeChat) return;
  let gone = false;
  api.extStorageGet('cc.wallpaper', `bg:${activeChat.id}`).then((raw) => {
    if (gone) return;
    try {
      const v = JSON.parse(raw || 'null');
      setWall(v?.image ?? v?.svg ?? null);
    } catch {
      setWall(null);
    }
  });
  return () => {
    gone = true;
  };
}, [activeChat?.id]);

// .canvas-wash 那一层
<div
  className="canvas-wash"
  style={
    wall
      ? {
          backgroundImage: `url("${
            wall.startsWith('data:') ? wall : `data:image/svg+xml;charset=utf-8,${encodeURIComponent(wall)}`
          }")`,
          backgroundSize: 'cover',
          backgroundPosition: 'center',
        }
      : undefined
  }
/>;
```

抽屉是宿主自己的表（`ExtensionFrame` 的 `handleStorage` 就是这么调的 `extStorageGet`），不新增权限面。

## 三条规矩（和 cc.glass 一致）

- **插件形态**：不动宿主源码、不写宿主配置；要铺到聊天后面那一步写在上面，没有偷偷夹带。
- **层分清楚**：壁纸是背景，不是材质。气泡和输入框才用玻璃（`backdrop-filter: blur` + 一道亮边），文字和按钮保持实色。
- **删了就干净**：所有状态只在 `cc.wallpaper` 自己的抽屉里。

## 验证过的

- `main --validate-extension`：通过。1 个视图（canvas）、3 个权限（`storage`、`ui:canvas`、`files:write:picked`）。
- 桥模拟（Playwright + 会回话的假宿主）跑通了全链路：
  - 照片：拖入 `sample.png` → 调明暗 94%、颗粒 10 → 用这张 → 抽屉里 `bg:c1` 是 **24,090 字节**；切到 c2 → 回到「配方」默认；切回 c1 → 回到「我的图」并还原 933×1400。
  - 导出 → 115,482 字节的 SVG（内含 `<image href="data:...">`）→ 清空后用这个 SVG 再拖回来 → 还原成功。
  - 动图：18 KB 的 `光带.gif` 存成 24,125 字节；导出 24,206 字节的 SVG；清空后拖回该 SVG，仍然是动图模式、三根滑块仍然锁着。
  - 超限：68 KB 的 GIF 被拒，提示「动图整条 90 KB，抽屉单值只有 32 KiB——用『导出』」，抽屉不被改动。
  - 配方链路同 0.1.0：c1 苔原、c2 暮色各存各的，chip 可单独清掉。
- 视觉：headless Chromium、`--force-device-scale-factor=2`，配方 / 拖图区 / 照片已设 / 从 SVG 还原 四个状态逐张看过。

## 装

`cc.wallpaper-0.3.0.ccext` → 设置 → 扩展 → 安装；或者把整个 `cc.wallpaper/` 放进 `<data>/extensions/`。打开任意会话的画布视图，标题是「壁纸」。

MIT。
