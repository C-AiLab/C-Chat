# 最小可用的 v2 扩展

一个文件夹，两份文件，没有构建步骤。

```
cc.sample.notes/
  manifest.json   ← 唯一清单
  panel.html      ← 侧栏面板的入口
```

试一下：把这个文件夹整个复制到数据目录下的 `extensions/`（与 `profiles/`、`logs/` 同级），
打开设置 → 扩展，它会出现并处于“已停用”。它的 `storage` 权限初始是“未决”，
必须先选“允许”或“拒绝”，才能启用。

要点：

- 文件夹名必须等于 `manifest.id`（`cc.sample.notes`），否则会显示为“无法运行”。
- `container` 只能是 `sidebar` / `tab` / `canvas`；写 `window` 会被拒绝并说明原因。
- 权限只能取宿主已知的 8 项，清单不能自定风险等级。
- 现在还没有视图桥（卡 5）：面板能声明、能被列出，内容渲染要等宿主容器落地。
