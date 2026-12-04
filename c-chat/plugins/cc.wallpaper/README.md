# 会话壁纸 · cc.wallpaper 0.1.0

每个会话一张自己的壁纸。选配方、拧三个旋钮、设为本会话——别的会话不动。

## 它做什么

- 八张配方：极光、暮色、苔原、沙丘、宣纸、夜航、薄荷、樱灰。
- 三个旋钮：明暗、饱和、颗粒。前两个是改 HSL 再写回色标，不是给整张图叠一层 CSS 滤镜——滤镜不会跟着导出走，色标会。
- 「设为本会话」存在扩展自己的抽屉里，键是 `bg:<chatId>`；「设过的会话」列出全部并可以逐个清掉。
- 「导出 SVG」存的是**同一段字符串**：预览、抽屉里的缩略图、导出的文件，三处都是 `wallpaperSVG(recipe, spec)` 的输出，不存在看到一套导出另一套。

## 它做不到什么（先说清楚）

聊天栏那一层背景是宿主画的：`src/styles/globals.css` 里 `.canvas-wash` 的两个 `radial-gradient`，颜色取自主题的 `--color-primary` / `--color-accent`。宿主给插件的主题声明只有 `ThemeDecl { name, primary, accent }`，且 `deny_unknown_fields`、明确拒绝 `css` 字段——作者的理由写在注释里：能搬像素的包就能藏权限开关。

所以：**插件没法自己把图铺到消息后面。** 这个包里做完了"画、选、按会话存、导出"，缺的是宿主的一次读取。

## 接上只差宿主这几行

视图这一侧已经不需要改动：`ChatWindow.tsx` 打开 canvas 视图时传的 context 里就有 `{ container:'canvas', chatId, chatType, chatName }`，而 `ExtensionFrame` 的 `key` 含 `activeChat.id`，换会话必然重挂、必然重新 `cc:init`。所以"每个会话各一张"这件事，插件已经能正确认人。

差的是把抽屉里的图贴到 wash 上。宿主侧大致是这样（示意，不在本包里，也没动仓库）：

```tsx
// 读一次这个会话的壁纸；插件已经把 SVG 画好了，宿主只需要贴上去
const [wall, setWall] = useState<string | null>(null);
useEffect(() => {
  if (!activeChat) return;
  let gone = false;
  api
    .extStorageGet('cc.wallpaper', `bg:${activeChat.id}`)
    .then((raw) => {
      if (gone) return;
      try {
        setWall(JSON.parse(raw || 'null')?.svg ?? null);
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
          backgroundImage: `url("data:image/svg+xml;charset=utf-8,${encodeURIComponent(wall)}")`,
          backgroundSize: 'cover',
          backgroundPosition: 'center',
        }
      : undefined
  }
/>;
```

两个可以商量的点：

1. 不想让宿主解析 JSON 的话，插件可以额外写一个纯字符串键（比如 `bg.svg:<chatId>` = 裸 SVG），宿主取到就用。要不要多这一份，看宿主更愿意读什么。
2. 抽屉的读取走的是 `extStorageGet(extensionId, key)`——宿主本来就拥有这张表（`ExtensionFrame` 的 `handleStorage` 就是这么调的），不新增权限面。

## 为什么是 SVG，不是 PNG

`cc:file.save` 只收 `text` + `suggestedName`（见 `ExtensionFrame.tsx` 的 `handleFile`），存不了二进制；`<a download>` 在 `sandbox="allow-scripts"` 的 iframe 里也不可靠。所以壁纸本身就是一段字符串：能存抽屉、能当 `background-image`、能当文件导出，三件事共用一份数据。顺带的好处是矢量的，多大屏都不糊。

## 三条规矩（和 cc.glass 一致）

- **插件形态**：不写宿主配置、不动宿主源码；要铺到聊天后面那一步得宿主点头，写在上面，没有偷偷夹带。
- **层分清楚**：壁纸是背景，不是材质。气泡、输入框才用玻璃（`backdrop-filter: blur` + 一道亮边），文字和按钮保持实色。浅色壁纸会自动切成深墨（`data-tone="light"`），不靠盖一层遮罩去救可读性——遮罩会把图盖掉。
- **删了就干净**：所有状态只在 `cc.wallpaper` 自己的抽屉里，卸载插件等于没发生过。

## 验证过的

- `main --validate-extension`：通过。1 个视图（canvas）、3 个权限（`storage`、`ui:canvas`、`files:write:picked`），宿主会收。
- 桥模拟（Playwright + 一个会回话的假宿主）：`cc:init` c1 → 选苔原 → 存 `bg:c1`；切到 c2 → 界面回到默认那张（不会把上一个会话的选择带过来）；c2 选暮色、明暗调到 112% → 存 `bg:c2`；切回 c1 → 仍是苔原；导出得到 `wallpaper-c1.svg`（约 2.6 KB）；「用回默认」删掉 `bg:c1`；点 chip 上的 × 删掉 `bg:c2`。
- 视觉：headless Chromium、`--force-device-scale-factor=2`，预览区/浅色回退/会话 chip 三个状态逐张看过。

## 装

`cc.wallpaper-0.1.0.ccext` → 设置 → 扩展 → 安装；或者把整个 `cc.wallpaper/` 放进 `<data>/extensions/`。打开任意会话的画布视图，标题是「壁纸」。

MIT。
