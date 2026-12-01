# REPRO_AUDIT.md — 可复现构建审计报告（A0）

- 日期：2026-11-19 · 审计范围：`c-chat` @ commit `a555abc`
- 官方发布物：`c-chat-v0.9.0-win-x64.exe`（裸 `main.exe`，PE32+ x64 GUI）
  sha256 `6fb9ea8f2fb7351af093a13425735898bef0775d7f44216c2c017d6912eb42c1`
  （记录于 `my-project/scripts/prepare_v090_r3_exe.py:35`，发布于 Gitee `v0.9.0`）
- 结论先行：**前端子链同机双构建已实测逐字节一致；Windows 交叉链存在 4 项 P0 级不可复现缺口（工具链三未钉死 + 一项构建配方未入库），逐字节复现 v0.9.0 判定为不可达，建议以"配方 v1"从下个版本起建立哈希公示基线（A3 已落地：README / docs/REPRODUCIBLE_BUILD.md 公示，A3 提交构建 sha256 `df184d39…982d0`）。**

---

## 1. 构建链输入清单

| # | 输入 | 当前状态 | 证据 | 锁定? |
|---|------|----------|------|-------|
| 1 | rustc/cargo | rustup `stable` 浮动 | `scripts/env-rebuild-r5.sh:29`（`--default-toolchain stable`）；仓库无 `rust-toolchain.toml` | ✗ |
| 2 | 目标三元组 | `x86_64-pc-windows-msvc` | `my-project/scripts/xwin_round.sh:35` | ✓（固定） |
| 3 | cargo-xwin | `cargo install cargo-xwin` 无版本 | `xwin_round.sh:13` | ✗ |
| 4 | Windows SDK/CRT | cargo-xwin 默认下载，版本随其发布浮动 | `xwin_round.sh:13-14`（缓存 `~/.cache/cargo-xwin`） | ✗ |
| 5 | C 编译器 clang-cl + llvm-lib | Debian 13 镜像 llvm-19（官方构建时 19.1.7） | `xwin_round.sh:9-12`；`prepare_v090_r3_exe.py:10` | ✗（随 Debian 仓库浮动） |
| 6 | 链接器 | `rust-lld`（随 rustup 工具链走） | `xwin_round.sh:30` | ✗（同 #1） |
| 7 | Node/npm | 无 `.nvmrc`、`package.json` 无 `engines` | `package.json:1-36`（全文无 engines） | ✗ |
| 8 | Cargo.lock | 已提交，version=4，800 条 checksum | `src-tauri/Cargo.lock`；`.gitignore` 注释明确"IS committed for reproducible builds" | ✓ |
| 9 | package-lock.json | 已提交，lockfileVersion 3；vite 5.4.21 / esbuild 0.21.5 / typescript 5.9.3 | `package-lock.json:4,1906,3028` | ✓ |
| 10 | vite 构建 | target es2021/chrome100/safari13；esbuild minify；sourcemap 仅 `TAURI_DEBUG` | `vite.config.ts:16-20` | ✓（但见 N9） |
| 11 | tauri.conf.json | version 0.9.0 / identifier / `frontendDist: ../dist`；`bundle.targets: []`（不做安装包，产物=裸 exe） | `src-tauri/tauri.conf.json:3,6,27` | ✓ |
| 12 | Cargo release profile | `lto=true, strip=true, codegen-units=1, opt-level="z"` | `src-tauri/Cargo.toml:77-81` | ✓ |
| 13 | target rustflags | `+crt-static` | `src-tauri/.cargo/config.toml` | ✓（但见 N7：官方链接时另有未提交项） |
| 14 | 图标 | 仓库内已提交 png/ico/icns；`gen-icons.mjs` 为纯确定性生成器（无时间/随机输入），手动运行，不在构建链 | `src-tauri/icons/`、`scripts/gen-icons.mjs:130-138` | ✓ |
| 15 | build.rs / build-deps | 仅 `tauri_build::build()`；build-dependencies 仅 tauri-build，**无 vergen 等时间注入** | `src-tauri/build.rs:1-3`、`Cargo.toml:65-66` | ✓ |
| 16 | 前端环境变量注入面 | `src/` 中 `import.meta.env` 引用数 = **0**；无 `c-chat/.env`；`index.html` 无任何 CDN/外链 | 全文 rg 证实；`index.html:1-12` | ✓ |
| 17 | CI | **不存在**（全仓无 `.github`/workflows） | 仓库检查 | — |

## 2. 官方 v0.9.0 构建配方还原（复现基线知识）

以下配方散落在 `my-project/scripts/`（**不在 c-chat 仓库内，对外源码包不含**，源码包仅 `c-chat/` 105 个文件——`prepare_v090_r3_exe.py:97-100`）：

```
1. rustup（RUSTUP_DIST_SERVER=rsproxy.cn）+ stable + target x86_64-pc-windows-msvc   [xwin_round.sh:6-7]
2. ~/.cargo/config.toml: crates-io → sparse+https://rsproxy.cn/index/               [env-rebuild-r5.sh:35-44]
3. Debian 13 llvm-19 debs → ~/sysroot2（clang-cl、llvm-lib）                        [xwin_round.sh:9-12]
4. cargo install cargo-xwin（首构建下载 Windows SDK 到 ~/.cache/cargo-xwin）        [xwin_round.sh:13-14]
5. CC/CXX_x86_64_pc_windows_msvc=clang-cl；LINKER=rust-lld                          [xwin_round.sh:28-30]
6. 最终链接前在 src-tauri/.cargo/config.toml 临时追加：
     rustflags = ["-C","target-feature=+crt-static",
                  "-C","link-arg=<xwin>/sdk/lib/ucrt/x86_64/libucrt.lib"]
   （rustc crt-static 会 /NODEFAULTLIB:libucrt 而 cargo-xwin 加 -nodefaultlib:ucrt，
    双双饿死 UCRT 默认库 → 需显式文件输入；链接后 revert 再提交）                 [xwin_round.sh:16-23]
7. npm ci && npm run build（dist/ 必须先存在，tauri 上下文 codegen 要嵌入）         [xwin_round.sh:24]
8. cargo xwin build --release --target x86_64-pc-windows-msvc
   → target/x86_64-pc-windows-msvc/release/main.exe                                 [xwin_round.sh:35]
9. 产物 = 裸 main.exe 直接发布（不 bundle、不 zip）                                 [RELEASE_NOTES.md:8]
```

`scripts/repro_diff.sh --mode win` 已把第 5-8 步（含第 6 步的 libucrt 输入，改用环境变量注入、不改动任何文件）固化为可执行配方。

**第 6 步已正式入库（2026-11-19，N7 修复）**：`scripts/build_windows.sh` 是单构建官方配方入口——预检缺工具时逐项 `ENV_MISSING(E01-E07)` 可读报错 + exit 2；探测/配方自身故障 `RECIPE_FAULT(R01-R03)` + exit 1；构建步骤失败 `BUILD_FAILED(B01-B03)` + exit 3。libucrt 以 `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS` 显式输入——该环境变量会**完全覆盖** config.toml 的 target rustflags（非追加），故脚本自带 `+crt-static`，两文件头部有双向同步指针注释。dist 缺失时自动 `npm ci && npm run build`；构建命令 `cargo xwin build --release --locked`；规范环境与 repro_diff.sh 同一套（`unset TAURI_DEBUG`/`CARGO_INCREMENTAL=0`/`SOURCE_DATE_EPOCH`）。历史配方知识（镜像源、llvm-19 包清单、CRT-static pitfall 原理、典型报错、2026-11-13 revert 教训）全部并入脚本头部注释。上述"临时改写 config.toml 再回滚"的仪式自此不存在。

## 3. 非确定性源清单

优先级：P0 = 阻断跨机逐字节复现；P1 = 高概率造成差异；P2 = 待实测确认；P3 = 已知限制（不影响主产物承诺）。

| # | 级 | 非确定性源 | 证据 | 影响面 | 修复方向（A1/A2） |
|---|----|-----------|------|--------|------------------|
| N1 | **P0** | rustc/cargo 版本浮动；**官方构建所用版本无任何记录** | `env-rebuild-r5.sh:29`；仓库无 toolchain 钉死文件；全仓 rg 无 `rustc -V` 存档 | 全部 Rust 代码生成 | A1：`rust-toolchain.toml` 钉 channel+target；release 时记录工具链版本清单 |
| N2 | **P0** | cargo-xwin 版本未钉 | `xwin_round.sh:13` | SDK 获取行为、CRT 版本间接 | A1：`cargo install cargo-xwin --version <x>` 钉死 |
| N3 | **P0** | Windows SDK/CRT 版本未钉（libucrt.lib 内容直接进 exe） | `xwin_round.sh:13-14` | 链接产物字节 | A1：钉死 SDK 版本号并在配方中显式指定 |
| N4 | **P0** | clang-cl/llvm-lib 随 Debian 仓库浮动 | `xwin_round.sh:9-12`；官方为 19.1.7（`prepare_v090_r3_exe.py:10`） | 全部 C 代码（bundled sqlite3、argon2、image 等） | A1：记录并钉死确切包版本；提供版本核对（repro_build.sh 打印） |
| N5 | P1 | Node 未钉（esbuild 原生二进制已由 lock 锁定，风险低但需封口） | `package.json` 无 engines；无 `.nvmrc` | 构建工具行为 | A1：`.nvmrc` + engines |
| N6 | P1 | 构建未强制 `--locked`/`npm ci`（lock 可静默漂移） | `xwin_round.sh:35` 裸 `cargo xwin build` | 依赖图 | A1：构建脚本统一 `--locked` + `npm ci`（repro_diff.sh 已带头） |
| N7 | ~~**P0**~~ → **已修复 2026-11-19（配方入库 + 链接路径已验证）** | 最终链接配方未入库（历史状态）：libucrt 显式输入曾只存在于构建时临时改写的 config.toml，链接后回滚再提交 | 修复证据：`scripts/build_windows.sh` 入库；**A1 首跑已验证**：干净环境按仓库配方跑通全链（556 箱编译 + 链接）产出 PE32+ x64 GUI exe，29,208,064 B（27.85 MiB，官方 27.7 MiB 同量级），sha256 `78ec04d9…a12939`（见 §4/钉死清单） | 仓库自包含成立；与官方哈希不同属预期（工具链漂移 + remap 缺失，见 N8） | ✅ 已入库且链接路径已验证（2026-11-19） |
| N8 | ~~P1~~ → **已修复 2026-11-20（A2 阶段 1，跨路径双构建 PASS）**；**A3 补强：build_windows.sh 与 repro_diff.sh 统一 target 虚拟根** | 源码绝对路径嵌入 panic Location 常量（`strip=true` 不移除该类常量），仓库无 `--remap-path-prefix` | **路径源全量排查（基线产物 strings 实测，2026-11-20）**：① CARGO_HOME 依赖源码 `file!()` 982 处（wasmtime/iroh/h2/…）；② 隔离 target 目录名 4 处（cranelift-codegen build-script 生成代码的 panic 字符串，即 repro-1/repro-2 差异本体）；③ C 代码 `__FILE__` 0 处；④ workspace 自身源码 0 处；⑤ `CARGO_MANIFEST_DIR` 4 处全在 `#[cfg(test)]`（plugins/mod.rs:2077 起）不进 release；⑥ build.rs/vite 前端无路径注入（A0 fe 双构建一致） | **修复**：`build_windows.sh` `RECIPE_RUSTFLAGS` 与 `repro_diff.sh` `run_win()` 注入 `--remap-path-prefix`（workspace→`/cchat`、CARGO_HOME→`/cargo`、repro-N target→`/cchat/tgt`）；**顺序实测定则：rustc 尾部优先匹配，长前缀必须放最后**；**A3 统一**：build_windows.sh 追加第三条 remap（默认 target 目录→`/cchat/tgt`，与 repro_diff 同虚拟根），否则两个入口产出不同虚拟路径、不同哈希——repro_diff 验证的就不是“那个”产物 | ✅ 消除（2026-11-20 双构建 PASS，见 §4/§7；A3 统一后回归见 §4） |
| N9 | P1 | `TAURI_DEBUG` 改变前端产物形态（minify/sourcemap 双开关） | `vite.config.ts:18-19` | dist 内容 | A1：配方显式 `unset TAURI_DEBUG`（repro_diff.sh 已做） |
| N10 | P2 | `CARGO_INCREMENTAL` 未显式钉 0（release 默认关） | 构建脚本无该变量 | 构建稳定性 | A2：统一 export（repro_diff.sh 已做） |
| N11 | ~~P2~~ → **已消除（A1 实测）** | PE `TimeDateStamp`（rust-lld 对 PE 头时间戳的处理） | **实测证据（2026-11-19）**：双构建 A/B 的 PE TimeDateStamp 均为 `1795094832 (0x6afef930)`——两次链接相隔约 9 分钟仍同值，证明 rust-lld 遵循 `SOURCE_DATE_EPOCH`（repro_diff.sh 全程 export git commit time） | exe 头部字节已钉住 | ✅ 消除（归 §7 已消除栏） |
| N12 | P2 → **同机跨路径已证无差异（A2 实测 2026-11-20）**：双构建 PASS 间接证明 tauri-codegen 资产嵌入与 `-C metadata` 在同机跨路径场景不构成差异；跨机归因仍待验 | A2 双构建 PASS（§4）；跨机待 A2 阶段 2 / A3 | exe 内嵌资产布局 | 跨机双构建后用归因报告定位 |
| N13 | P2 | 构建期联网：crates/npm 均有锁+校验和（安全）；xwin SDK 下载版本浮动（归 N3）；rsproxy 为镜像（内容同源，仅可用性风险） | `Cargo.lock` 800 checksums；`package-lock` integrity；`env-rebuild-r5.sh:36-44` | 依赖内容（crates/npm 已可控） | A2：SDK 本地化；可选 vendor 离线化 |
| N14 | P3 | 插件包（.ccplugin/.ccext）用系统 zip 打包，内嵌文件 mtime | `scripts/build-game-ext.sh`、`build-sample-ext.sh` | 插件包产物（**不在主 exe 承诺范围内**） | 已知限制，公示文档注明 |
| N15 | P3 | `src-tauri/gen/schemas/windows-schema.json` 每次交叉构建重生成 | `.gitignore`（已忽略，不入库不入 exe） | 无 | 无需处理，记录在案 |
| N16 | ~~P2~~ → **已规范化（链接后处理，A2 实测 + 修复，2026-11-20）** | **rust-lld 无 /DEBUG 链接仍写入 stub CodeView debug 条目**：`RSDS` + GUID（前 8 字节每次链接随机、后 8 字节固定 ASCII `LLD PDB.`）+ age=1 + `main.pdb`——随机 GUID 是路径 remap 后双构建的**最后一处差异**（8 字节，A2 基线归因实测） | A2 基线双构建归因（0x016f7ed4 处 8B 差异，`RSDS` 后 GUID 前半） | exe 字节级一致性 | **修复**：`scripts/canon_pe_guid.py`（入库）按 stub 指纹（GUID 尾 == `LLD PDB.`）定位并以 sha256 常数替换 GUID；`build_windows.sh` 链接后、`repro_diff.sh` 捕获后各调用一次且 fail-loud（任一非零退出即构建失败）；**注意：N16 不是消除随机源，而是对 rust-lld stub GUID 的规范化后处理**（链接器行为未变，仍在写随机 GUID，patch 在链接后固定之）；若指纹不匹配工具 exit 非零（A3 fail-loud），防链接器行为漂移后静默失效 | ✅ stub GUID 已规范化（后处理；归 §7）——**patch 后产物功能验证待 Windows 实机，沙箱只做静态验证** |

**已排查确认干净（不存在）的项**：构建时间戳/git hash 注入（build.rs 平凡、无 vergen、前端 0 个 env 引用、无 .env）；构建期随机性进产物（`uuid` v4 仅运行时，staging token 仅运行时）；前端 CDN/外部资源（index.html 纯本地）；rollup CGU 并行差异（`codegen-units=1` 已消除）。

## 4. 实测记录（如实）

| 实验 | 命令 | 结果 |
|------|------|------|
| 语法检查 | `bash -n scripts/repro_diff.sh` | PASS |
| **前端双构建（同机）** | `scripts/repro_diff.sh --mode fe` | **PASS**：tree hash `d2676acbb80db5434d03d7cb68316b99406e66e552c0d9192175761ed15d0aa2` 两次一致（3 文件）；node v24.22.3 / vite 5.4.21 / esbuild 0.21.5 / TS 5.9.3；机器可读行 `REPRO_JSON={...}` 输出正常，exit 0 |
| Windows 交叉双构建 | `scripts/repro_diff.sh --mode win` | （历史记录，A1 前环境不具备）预检路径行为正确：`PREFLIGHT_FAIL: cargo not on PATH`，exit 2。**A1 已重建工具链并完整执行，见下方两行** |
| 官方 exe 本地副本核对 | — | download/ 下副本已随沙箱回收（gitignored 目录）；哈希以 `prepare_v090_r3_exe.py:35` 与 Gitee release 页为准，A3 的 repro_verify.sh 将实现下载+重建+比对 |
| **build_windows.sh 干净源码包验收（N7 修复验证）** | rsync 干净副本（排除 node_modules/dist/target，222 文件）→ `bash scripts/build_windows.sh` ×2 | **exit 2 路径 PASS**：两次均输出 `ENV_MISSING(E01): cargo not on PATH — install rustup stable …` + exit 2（交叉工具链随沙箱持久区回收，同上行），非"配方文件缺失"；真仓库双跑后 `git status --porcelain` 仅含交付物本身，脚本零文件改写；`bash -n` PASS |
| **A1 工具链重建** | rustup(rsproxy)+1.100.0+msvc target；`cargo install cargo-xwin --locked`（rsproxy sparse）；ustc 下载 llvm-19 五包（19.1.7-22+b1）+ libxml2-16（soname 依赖）解包 sysroot2；`cargo xwin cache xwin` 预热 SDK | 全部就位：rustc 1.100.0 / cargo-xwin 0.23.1 / clang-cl 19.1.7 (22+b1) / SDK 10.0.26100（缓存目录名实证）/ node v24.22.3 / npm 11.19.1。E01-E07 逐项过 | 
| **build_windows.sh 首跑（链接路径验证）** | `bash scripts/build_windows.sh`（两轮，556 箱编译 + 链接，约 13.5 分钟） | **PASS exit 0**：`== OK: main.exe sha256 78ec04d99a2dbc5b31c78a2d3c465c908f8c0e02260adc6c2bcbac59f3a12939 (29208064 bytes)`；`file` = `PE32+ executable for MS Windows 6.00 (GUI), x86-64, 9 sections`（与官方同形态）；唯一 warning 为良性 LNK4099（libcmt.lib 无 debug info，crt-static 正常现象）；哈希与官方 v0.9.0 不同**属预期**（工具链漂移 + N8 remap 缺失），大小/PE 头无异常 |
| **repro_diff.sh --mode win（双构建比对，A1 轮）** | `REPRO_WORK=… bash scripts/repro_diff.sh --mode win`（多轮断点续跑，工具调用时长限制） | **FAIL（有结论的不一致，exit 1）**：A=`702aaa6e…` vs B=`773b4ef6…`，大小全同 29,208,064 B；归因（内建 PE 报告）：① PE TimeDateStamp **相同**（`1795094832` 同值，N11 已被 SOURCE_DATE_EPOCH 钉住）；② 首差异字节在 `.rdata`：`"…target/repro-1/…"` vs `"…target/repro-2/…"`——**隔离 target 目录名嵌进了二进制**（cranelift build-script out 路径字符串）；③ strings 差异同源（repro-N 前缀路径）。**结论：N8（路径嵌入）是同机双构建不一致的唯一已证归因**；A2 修复方向 = `--remap-path-prefix` + 构建目录名规范化 |
| **A2 轮：环境重建（沙箱再次全量回收后）** | `scripts/a2-env.sh`（工作区根，五轨道：rust/llvm/npm/xwin/fetch，rsproxy+USTC，全部落 build-cache 持久区）+ `cargo xwin cache xwin` 重热 SDK | 与 A1 钉死清单完全一致：rustc/cargo 1.100.0（0ef1bc386）/ cargo-xwin 0.23.1 / clang-cl 19.1.7 (22+b1) / SDK 10.0.26100 / node v24.22.3 / vite 5.4.21；基线构建（无 remap）产出 29,208,064 B 与 A1 首跑**字节数完全一致**（哈希不同 = 路径差异本体，N8 再证） |
| **A2 轮：remap 顺序实验（关键实证）** | `rustc --remap-path-prefix=A=/VT --remap-path-prefix=B=/V` 双顺序交叉实验（/tmp/remaptest） | **rustc 尾部优先匹配：列表中最后一个匹配前缀生效**（order1 输出 `/V/x/a.rs`、order2 输出 `/VT/a.rs`）——首版 remap（repro-N 前缀放最前）不生效的直接原因；两脚本已按"短前缀在前、长前缀殿后"排列 |
| **repro_diff.sh --mode win（双构建比对，A2 轮）** | `REPRO_WORK=… bash scripts/repro_diff.sh --mode win`（remap + GUID canon 落地后，多轮断点续跑） | **PASS（exit 0）**：`REPRO_JSON={"mode":"win","result":"PASS","artifact":"main.exe","sha256":"9648af2561e98aed85479bc67d6abca453b8dbdd41545cdc4ffdd8b2ec0eeab3"}`——**repro-1/repro-2 两个不同目录的隔离全量构建逐字节一致**（29,122,048 B，比无 remap 基线小 86,016 B = 986 处路径字符串缩短量级）；产物 strings 复查：992 处 `/cargo/registry/...` canonical 路径、0 处机器本地路径残留（"home" 命中 17 处均为 iroh home relay/tauri ACL $HOME/brotli 字典误报）；GUID 已 canonical 化（`453c8360…`） |
| build_windows.sh --self-check | `bash scripts/build_windows.sh --self-check <exe>`（对首跑产物与 win-2 产物各一次） | 双双 rc=0：大小均在 20-35MB 带内、PE32+ x64 GUI、哈希对比行输出且标注"差异属预期，大小/PE 异常才是配方错误" |
| **A3：环境一键重建首装** | `scripts/setup_build_env.sh`（沙箱全量回收后，4 轮断点续跑；镜像实录：deb.debian.org 一次 HTTP/2 PROTOCOL_ERROR → `CCHAT_DEB_MIRROR=mirrors.ustc.edu.cn` 切换成功——镜像开关即为此设计） | **exit 0**：rustc/cargo 1.100.0 + 7 组件 + rust-lld 链接；cargo-xwin 0.23.1 `--locked`（编译安装 2m22s）；llvm 六包解包 sysroot（clang-cl 19.1.7 (22+b1) 可运行、llvm-lib 在位）；node v24.22.3 / npm 11.19.1 与 .nvmrc 一致；SDK 10.0.26100 预热（MSVC CRT 5m55s）；末尾 `build_windows.sh --preflight` **E01-E07 全过** |
| **A3：setup 幂等测试** | 紧接再跑一遍 `scripts/setup_build_env.sh`（计时） | **exit 0，全程 2.157s**：各步 "already present / have / skipping prewarm" 快速跳过，E01-E07 复验全过 |
| **A3：repro_build.sh 实跑** | `scripts/repro_build.sh`（干净构建：清 target/dist，两轮断点：556 箱编译 + LTO 链接） | **exit 0**：`REPRO_BUILD_JSON={"recipe":"v1",…,"sha256":"df184d395cb801740a682fad40debf833e9c91340e54b883ee7eecfcf1e982d0","size_bytes":29122048,…}`（29,122,048 B，与 A2 PASS 产物同字节数）；SOURCE_DATE_EPOCH=1795162920（A3 提交时间，自动取自 git HEAD）；windows-sdk 探测 10.0.26100（xwin DONE 清单）；canon patch 后 GUID=`453c8360…` |
| **A3：repro_verify.sh 全流程自验** | `scripts/repro_verify.sh <本地 H1 产物副本>`（内部再跑一次完整干净重建，两轮断点） | **PASS（exit 0）**：`REPRO_VERIFY_JSON={"recipe":"v1","result":"PASS","local_sha256":"df184d39…982d0","path_residue":"clean",…}`——第二次独立干净重建与 H1 逐字节一致；路径断言四项（/home/、/tmp/、workspace、build-cache）**0 命中**；正证据：990 处 `/cargo/registry/src/…` + 5 处 `/cchat/…` canonical 虚拟路径 |
| **A3：canon_pe_guid fail-loud 测试** | 合成 PE 单测四态（正常 stub→patch、指纹不匹配→拒绝、已 canonical→幂等、无 debug 目录→no-op）+ 真实产物重跑 | **13/13 全过**：指纹不匹配样本 exit 3 + stderr `LLD stub fingerprint mismatch, canon_pe_guid.py needs update` + 文件零写入（all-or-nothing）；真实 H1 重跑 `already canonical` exit 0 |
| **A3：repro_diff --mode win 回归（remap 统一后）** | `REPRO_WORK=… bash scripts/repro_diff.sh --mode win`（三轮断点；两构建隔离目录 repro-1/repro-2） | **PASS（exit 0）**：`REPRO_JSON={"mode":"win","result":"PASS","sha256":"df184d395cb801740a682fad40debf833e9c91340e54b883ee7eecfcf1e982d0"}`——且 **repro-1/repro-2 哈希与 repro_build（默认 target 目录）完全相同**：四个不同目录/入口的独立全量构建同哈希，A3 统一（target→`/cchat/tgt` 同虚拟根）实证成立 |
| **A3：build_windows.sh --self-check（H1）** | `--self-check <H1>` | rc=0：29,122,048 B 在 20-35MB 带内、PE32+ x64 GUI 9 sections、哈希对比行正常 |
| **A3.1：fresh clone 干净树验证（尾巴 2）** | `git clone <repo> /tmp/verify-clean && git checkout cc9a353` → 文档三命令：`setup_build_env.sh`（沙箱环境全回收后重建，两轮断点；指纹复核 rustc 1.100.0 `0ef1bc386` = A1/A2/A3 同一构建、SDK 10.0.26100、cargo-xwin 0.23.1、clang-cl 19.1.7 (22+b1)）/ `repro_build.sh`（两轮断点）/ `repro_verify.sh`（两轮断点，内含第二次干净重建） | **PASS（exit 0）**：克隆树（全新 `.git`、全新文件 mtime、无任何残留状态）构建 sha256 `df184d39…982d0` = cc9a353 公示哈希（29,122,048 B；SOURCE_DATE_EPOCH=1795162920 自动取自 HEAD）；`REPRO_VERIFY_JSON` result=PASS、路径断言四项 0 命中——构建位于 `/tmp` 下而产物零 `/tmp/` 残留，remap 覆盖实证；唯一"脏"文件 `gen/schemas/desktop-schema.json` 为 tauri codegen 的 touch-only 重写（0 行差异，非构建输入） |
| **A3.1：SOURCE_DATE_EPOCH 来源确认（尾巴 1）** | 三入口复核（build_windows.sh:240 / repro_build.sh:76 / repro_diff.sh:78） | 一致读 `git log -1 --pretty=%ct`，无硬编码、无需手动维护的 RECIPE_EPOCH 常数；绑定规则（amend 生成新提交时间→新哈希，tag 后禁 amend；源码包手设逃生口 + 大声播报）写入 docs/REPRODUCIBLE_BUILD.md §3；build_windows.sh 的 "informational until A2" 陈旧注释同步修正（纯注释，零行为变化） |
| **A3.1：--reuse-local 移除（尾巴 3）** | `repro_verify.sh` 参数面 + 全仓 grep | 按推荐项**移除**：v1 不给"更快但可能不一致"的选项——跳过重建等于验证空转；旧用法现显式报错说明原因（exit 2）；`--resume` 保留（断点续跑非捷径，cargo 指纹只复用字节相同产物）；全仓 grep 无残留引用；docs §1 注明"如未来重新引入，前提是先证与干净构建同哈希" |

## 5. 分阶段可达性判断（关键决策点，请确认）

- **阶段 1（同机 win 双构建一致）**：**已达成（A2 轮实测 PASS，2026-11-20）**：`repro_diff.sh --mode win` 在两个不同目录名（repro-1/repro-2）的隔离全量构建间产出**逐字节一致**的 main.exe（sha256 `9648af25…`，29,122,048 B，§4 验收行）。达成路径 = N8 remap（三前缀，尾部优先序）+ N16 GUID canonicalization；未采用解法 B（同路径串行）——测试严格性未降低，"跨路径一致"这一更强命题已证；**A3.1 补强（2026-11-20）**：fresh clone（全新 `.git`、全新 mtime）checkout `cc9a353` 后按文档三命令重建 = 公示哈希 `df184d39…982d0`（§4），"任何人 clone 即可复现"的发布者视角命题亦已证。
- **阶段 2（同配方跨机一致）**：需先完成 N1-N4 钉死 + N8 remap + N7 配方入库，之后用两台机器的归因报告收敛 N12。**已知阻塞（A3 实录）**：跨机一致未达成，原因是 registry 源名差异（`rsproxy.cn-<hash>` vs `index.crates.io-<hash>`，依赖源码路径以 `/cargo/registry/src/<源名>-<hash>/…` 形式进入产物）；需强制同源镜像或对该段追加 remap——列为阶段 2。
- **阶段 3（与官方 v0.9.0 逐字节一致）**：**判定不可达**，如实记录差距：
  1. 官方构建的 rustc / cargo-xwin / SDK 确切版本无记录（N1-N4）；
  2. 官方 exe 的最终链接用了**未提交**的 libucrt link-arg（N7）；
  3. 官方 exe 嵌有原沙箱绝对路径、无 remap（N8），原沙箱持久区已被回收，无法在原环境重建。
- **建议**：宣布 **"可复现配方 v1"**（= N1-N9 全部修复后的配方，随 A1/A2 落地），自下一个发布版起做"产物哈希 + 配方版本 + repro_verify.sh 命令"三件套公示；v0.9.0 在公示文档中标注"历史产物，配方 v0，逐字节复现已知不可达"。

## 6. A1 → A2 行动清单（待确认优先级后执行）

**A1 钉死工具链与依赖**
1. `rust-toolchain.toml`：channel + components + targets（`x86_64-pc-windows-msvc`、`wasm32-unknown-unknown`）；说明：官方构建版本不可考，钉"当前 stable"为新基线。
2. `.nvmrc` + `package.json.engines`（node >=24 <25）。
3. `c-chat/scripts/` 内新增正式构建入口（repro_build.sh 雏形）：`npm ci` → `npm run build` → `cargo xwin build --release --locked`，统一 `unset TAURI_DEBUG`、`CARGO_INCREMENTAL=0`、`SOURCE_DATE_EPOCH`。**已提前落地为 `scripts/build_windows.sh`（2026-11-19，N7 修复一并完成）**；A3 的 repro_build.sh 在其上叠加工具链版本核对与哈希公示输出。
4. cargo-xwin 与 Windows SDK 版本钉死（安装与调用参数写进配方脚本与文档，禁止 latest）。
5. 验收：同机两次 win 构建，repro_diff.sh `--mode win` 稳定运行（允许 FAIL，工具可用即验收）。

**A2 消除非确定性（每修一项跑一次 repro_diff.sh，结果记入下表"已消除"栏）**
1. `--remap-path-prefix`（N8）→ 目标：跨路径构建一致。**✅ 已完成 2026-11-20（三前缀 + 尾部优先序；连同 N16 GUID canon，`--mode win` 双构建 PASS，见 §4/§7）**。
2. PE TimeDateStamp 实测与处理（N11）。**✅ A1 已证消除（§7 首行）**。
3. SOURCE_DATE_EPOCH 消费方接入（当前无消费者，仅为占位）。**部分达成**：rust-lld 已实证消费它（N11/CV 条目 ts 同值），前端链无需；后续（A3+）如引入 embed mtime 类消费方再扩展。
4. 插件包 zip mtime 固定（N14，顺手项）。**未动（超出本轮范围，N14 为 P3 且不在主 exe 承诺内）**。
5. 每项修复前后差异对比（repro_diff.sh 归因输出）回填本文件 §7。**✅ 已回填（§7 两行：N8/N16）**。

## 7. 已消除栏（A2 执行时回填）

| 日期 | 修复项（对应 N#） | 修复前 sha256 | 修复后 sha256 | 差异归因摘要 |
|------|------------------|---------------|---------------|--------------|
| 2026-11-19 | N11：PE TimeDateStamp（经 `SOURCE_DATE_EPOCH`，rust-lld 遵循） | 双构建 A/B 各自不同时间戳（推定） | A=B 同值 `1795094832` | 两次链接隔约 9 分钟仍同值——时间戳通道已钉住（repro_diff.sh 全程 export git commit time） |
| 2026-11-19 | N1/N5/N6 工具链与锁（rust-toolchain.toml / .nvmrc / engines / --locked+npm ci） | 版本浮动 | 1.100.0 / 24.22.3 / 锁定 | 构建输入钉死（见 §8 钉死清单），消除漂移面 |
| 2026-11-20 | N8：路径嵌入（remap 三前缀：workspace→`/cchat`、CARGO_HOME→`/cargo`、repro-N target→`/cchat/tgt`；尾部优先序） | A1 轮 FAIL：A=`702aaa6e…` vs B=`773b4ef6…`（29,208,064 B，diff = repro-1/2 目录名 7 处 + GUID 8B） | （见下行，与 N16 合并验收） | 首版 remap（repro-N 前缀放最前）不生效——rustc 尾部优先匹配实证；倒序后 986 处路径全部 canonical 化 |
| 2026-11-20 | N16：rust-lld stub CV GUID（`scripts/canon_pe_guid.py`） | 与 N8 同一 FAIL（8B 随机 GUID 是路径外的唯一残留差异） | **PASS：A=B=`9648af2561e98aed85479bc67d6abca453b8dbdd41545cdc4ffdd8b2ec0eeab3`**（29,122,048 B） | N8 remap + N16 GUID canon 合并落地后双构建逐字节一致；`--self-check` 同步验证 PE32+ x64 GUI / 大小带内（§4） |

## 8. 钉死清单（A1 落地，2026-11-19）

| 组件 | 钉死版本 | 钉死位置 | 实证命令/输出 |
|------|---------|---------|----------------|
| rustc / cargo | **1.100.0**（`0ef1bc386 2026-11-09`） | `rust-toolchain.toml`（channel + rustfmt/clippy + msvc/wasm32 targets） | `rustc -V` → `rustc 1.100.0 (0ef1bc386 2026-11-09)`；在 c-chat 下 rustup 按 toml 自动安装/激活 |
| cargo-xwin | **0.23.1** | `scripts/build_windows.sh` `RECIPE_XWIN_VERSION`（E02 报错文案同步钉死安装命令，禁止 latest）；不匹配时醒目 WARNING | `cargo-xwin --version` → `cargo-xwin 0.23.1`（rsproxy sparse 安装 `cargo install cargo-xwin --locked`） |
| Windows SDK | **10.0.26100** | cargo-xwin 0.23.1 默认拉取（VS 17 channel manifest）；记录于 build_windows.sh 头部注释 | 缓存目录名 `~/.cache/cargo-xwin/xwin/sdk/lib/10.0.26100`；预热命令 `cargo xwin cache xwin`（4m1s） |
| clang-cl / llvm-lib | **19.1.7（deb 19.1.7-22+b1，Debian trixie）** | `scripts/build_windows.sh` 头部 Pinned-versions 注释（含五包名 + libxml2-16 soname 依赖） | `clang-cl --version` → `Debian clang version 19.1.7 (22+b1)` |
| rust-lld | **随 rustc 1.100.0 工具链** | 同 rust-toolchain.toml | `rust-lld --version`（1.100.0 内置） |
| Node / npm | **24.22.3 / 11.19.1**（engines `>=24 <25`） | `.nvmrc` + `package.json` engines | `node -v` → `v24.22.3` |
| 锁文件 | Cargo.lock（800 checksums）/ package-lock v3 | 仓库已提交；所有构建命令强制 `--locked` / `npm ci` | `git ls-files --error-unmatch src-tauri/Cargo.lock package-lock.json` 通过 |
| **环境一键重建** | **`scripts/setup_build_env.sh`（A3 入库）**：幂等、可续跑；从 A1/A2 沙箱重建配方提炼（原 a2-env.sh 等），剔除沙箱特化逻辑，落标准位置（~/.cargo、~/.rustup、~/.cchat-build-env、~/.cache/cargo-xwin）；收尾跑 `build_windows.sh --preflight`（E01-E07 全过才 exit 0） | `scripts/setup_build_env.sh` | 跑两遍：第二遍各步 "already present/have" 快速跳过且 E01-E07 全过（见 §4） |

**镜像源策略**：仓库与配方脚本不硬编码任何镜像；网络受限环境由使用者自行 `export RUSTUP_DIST_SERVER` / 配 crates 镜像（本 A1 轮用 rsproxy.cn + mirrors.ustc.edu.cn，内容同源）。B03 构建失败报错文案已区分"网络/镜像问题"与"工具链缺失"。

> **【重要声明】在首跑通过并记录之前，不得对外宣称仓库可完整构建 Windows 产物。**
> 首跑已于 2026-11-19 通过并记录（§4：PE32+ x64 GUI、27.85 MiB、sha256 `78ec04d9…a12939`）；此后任何配方变更（工具链/脚本/依赖升级）都必须重新首跑 + repro_diff 回归并回填本文件，否则上述宣称自动失效。
>
> **如实记录（A1 环境经验，供复现者参考）**：沙箱交叉构建中多次遇到 gitignored 目录（node_modules/dist）在磁盘高水位时被环境自动回收——工具链与缓存应置于仓库外持久区；`cargo xwin cache xwin` 为官方预热子命令；libxml2-16 是 clang-19 的运行时 soname 依赖；跨工具调用的构建需断点续跑（cargo fingerprint 天然支持，repro_diff.sh 已加 REPRO_WORK 持久续跑）。

---
*本报告为 A0 侦察产物，未改动任何业务代码、版本号、权限模型或 UI 行为；新增文件仅 `scripts/repro_diff.sh` 与本报告。2026-11-19 补充：`scripts/build_windows.sh` 入库 + `src-tauri/.cargo/config.toml` 注释指针（N7 修复），仅注释/文档/脚本，仍零业务代码改动。2026-11-19 A1 轮：`rust-toolchain.toml` / `.nvmrc` / `package.json` engines / 两脚本增强 / 本报告回填——仍零业务代码、零版本号改动。2026-11-20 A2 轮：`build_windows.sh` 与 `repro_diff.sh` 注入 `--remap-path-prefix`（N8）+ 新增 `scripts/canon_pe_guid.py`（N16）+ 本报告回填（N8/N12/N16、§4 三行、§5 阶段 1 判定 PASS、§7 两行）——仍零业务代码、零版本号改动。2026-11-20 A3 轮：新增 `scripts/setup_build_env.sh` / `scripts/repro_build.sh` / `scripts/repro_verify.sh` / `docs/REPRODUCIBLE_BUILD.md`，`canon_pe_guid.py` 加 fail-loud（指纹不匹配 exit 3），`build_windows.sh` 加 `--preflight` / PATH 自举 / esbuild 修复 / **remap 统一（第三条 target→`/cchat/tgt`）**，README 加可复现构建公示（sha256 `df184d39…982d0`，配方 v1）；实测见 §4 A3 七行——零业务代码、零版本号改动。2026-11-20 A3.1 轮：fresh clone 干净树验证 PASS（=公示哈希 `df184d39…982d0`）；SOURCE_DATE_EPOCH 来源确认（三入口同读 git HEAD 提交时间，绑定规则入 docs §3）；`--reuse-local` 自 repro_verify.sh 移除（v1 无跳过重建捷径）；docs 新增"入口无关性"（§4）与 fresh clone 实证；README 公示哈希显式钉到提交 `cc9a353`——仍零业务代码、零版本号改动。*
