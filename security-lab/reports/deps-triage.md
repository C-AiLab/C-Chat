# 依赖漏洞判定（2026-12-12）

扫描出 72 个漏洞、25 个包版本。下面只回答一个问题：**哪些能被"不受信输入"真的碰到。**
结论：4 组要处理，其余是本平台用不到、或只在开发机生效。

## 必须处理——输入来自别人

| 包 | 关键几条 | 我们的不可信输入从哪来 | 判定 |
|---|---|---|---|
| `zip 2.4.2` + `zstd 0.13.3`（zip 的 zstd 解码） | 6 + 12 条：Zip Cloaking 任意文件覆盖、符号链接越界、AES HMAC 绕过、SUID 保留；zstd 一串 UAF/OOB | `install_extension_zip`：用户装的 `.zip` 本身就是不可信输入 | **最高**。现有缓解：按中央目录索引逐条读、目标路径自己按段拼、拒绝符号链接、单文件与总量双上限。挡不住的是解码器自身的内存破坏 |
| `wasmtime 50.0.3` | 16 条：guest 触发宿主 panic、内存破坏、栈溢出、bulk memory 缺 Spectre 隔离 | 插件的 `logic` 是别人写的 wasm | **高**。fuel 与内存上限只挡 DoS，挡不住 `GHSA-m52w` 那类内存破坏 |
| `rustls-webpki 0.103.15` / `webpki-roots 1.0.9` | 证书链可能接受不受信的中间证书 | 所有 HTTPS：模型接口、插件 http 代理 | **高**（MITM 面）。`rustls 0.23.45` 那 4 条里，Brotli 证书解压 1 GiB 是恶意服务器打我们，中等 |
| `serde_json 1.0.151` | `RUSTSEC-2026-0650` 嵌套 `Value` 栈溢出；`0649` `RawValue` 跳过校验 | `manifest.json` 来自包 | 中。栈溢出 = 进程崩溃；我们不用 `RawValue` |

## 本机 / 本平台用不到

- `curve25519-dalek 4.1.3 / 5.0.0` AVX-512 标量乘错误：本机 i7-8565U 没有 AVX-512，不走那条后端。换到支持 AVX-512 的机器才成立。
- `glib 0.18.5`：Linux GTK 栈，Windows 用 WebView2。
- `cookie 0.18.2`：fork 后 nonce 重复，本进程不 fork。
- `tokio` `AsyncFd`：没用到该 API。
- `heapless 0.7.17`：经 `postcard → cranelift → wasmtime`，是编译器内部的数据结构，不是包输入。
- `ctutils 0.4.2`：iroh 的常量时间掩码，属时序侧信道，需要本地测量条件才可利用。

## 只在开发机

`vite 5.4.21`（7 条）`esbuild` `postcss-selector-parser` `source-map-js` `i18next`：都不进安装包。vite 的 `launch-editor` 三条与 UNC 路径 NTLM 泄漏，只在你跑 `npm run dev` 并点开被构造的链接时成立。

## 下一步，按性价比

1. 升 `zip`（连带 `zstd`）——一条命令，但要重跑现成的 15 条恶意样本与 install 单测，确认"该拒的还拒"。
2. 升 `wasmtime`，升级后重跑 logic 与 fuel 上限相关测试。
3. 升 `rustls` 家族，升级后确认 iroh 握手与模型接口都正常。
4. 升 `serde_json`（API 稳定，顺手做）。

四步都需要联网拉 crates.io 索引，且每步后跑一次全量 `cargo test`；这一步没有做，因为它会同时改动四个地基依赖，值得单独一轮。
