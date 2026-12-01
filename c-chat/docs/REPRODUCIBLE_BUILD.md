# 可复现构建（Reproducible Builds）

**一句话**：任何人拿同一份源码 + 同一套配方（recipe v1），在任何 Debian 13 x86_64 机器上都能重建出**同一个 SHA-256** 的 `main.exe`——发布的产物不再需要"信任"，可以验证。

- 配方版本：**v1**（自引入本文件的提交起生效；此前 v0.9.0 见"已知限制"第 4 条）
- 机器可读输出：`repro_build.sh` / `repro_verify.sh` 的最后一行（`REPRO_BUILD_JSON=` / `REPRO_VERIFY_JSON=`）供 CI 与第三方解析
- 审计底稿：[REPRO_AUDIT.md](../REPRO_AUDIT.md)（非确定性源清单 N1-N16、实测记录、钉死清单）

---

## 1. 快速复现（三条命令）

```bash
git clone <本仓库> && cd c-chat

# ① 装配钉死工具链（幂等、可续跑；已就绪时几秒内通过）
scripts/setup_build_env.sh

# ② 干净重建（清 target/dist → 官方配方 → 打印 SHA-256 与全部工具链版本）
scripts/repro_build.sh

# ③ 拿你想要验证的官方产物做比对（重跑一次完整重建 + 差异归因 + 路径残留断言）
scripts/repro_verify.sh <官方发布的main.exe路径>
```

- 网络受限环境：`RUSTUP_DIST_SERVER` / `CCHAT_DEB_MIRROR` / `CCHAT_CARGO_INDEX_MIRROR` 三个开关指向任一内容相同的镜像（见 `setup_build_env.sh` 头部注释）；镜像只影响可用性，不影响产物内容。
- 构建中途中断（超时/断网）后：重跑时给 `repro_build.sh` 加 `--resume`，从 cargo 断点继续，产物与从头构建一致。
- v1 没有"跳过重建"的捷径：`repro_verify.sh` 的本地侧**一律现场干净重建**再比对（旧参数 `--reuse-local` 已于 A3.1 移除——拿着现成 exe"验证"等于没有验证；`--resume` 是断点续跑而非捷径，cargo 指纹只复用字节相同的先前产物；如未来重新引入跳过类选项，前提是先证明其与干净构建同哈希）。
- 时间戳：`repro_build.sh` 默认取 **git HEAD 提交时间** 作为 `SOURCE_DATE_EPOCH`（PE 时间戳由此钉住，所以哈希与"哪个提交"绑定）。从无 `.git` 的源码包构建时，请手动 `export SOURCE_DATE_EPOCH=<该发布提交的时间戳>`。

## 2. 依赖版本表（v1 钉死清单）

全部由 `scripts/setup_build_env.sh` 自动装配并在结尾用 `build_windows.sh --preflight`（E01-E07）核对；升级任何一项都构成新配方版本，必须重新公示哈希。

| 组件 | 钉死版本 | 钉死位置 | 核对命令 |
|------|---------|---------|---------|
| rustc / cargo | **1.100.0**（0ef1bc386 2026-11-09） | `rust-toolchain.toml` | `rustc -V` |
| rust 组件（7 件） | rustc、cargo、host std、msvc std、wasm32 std、rustfmt、clippy | `rust-toolchain.toml` | `rustup toolchain list -v` |
| cargo-xwin | **0.23.1**（`--locked` 安装，禁止 latest） | `setup_build_env.sh` 步骤 2 / `build_windows.sh` E02 | `cargo-xwin --version` |
| Windows SDK / CRT | **10.0.26100**（cargo-xwin 0.23.1 按 VS 17 channel 拉取） | `~/.cache/cargo-xwin` 缓存目录名 | `repro_build.sh` 输出 `windows_sdk` |
| clang-cl / llvm-lib | **19.1.7**（Debian trixie deb `19.1.7-22+b1`，llvm-19 五包 + libxml2-16） | `setup_build_env.sh` 步骤 3（精确 deb 文件名） | `clang-cl --version` |
| rust-lld | 随 rust 1.100.0 工具链（`setup_build_env.sh` 符号链接进 `~/.cargo/bin`） | 同 rust-toolchain.toml | `rust-lld --version` |
| Node / npm | **24.22.3 / 11.19.1** | `.nvmrc` + `package.json` engines（>=24 <25） | `node -v` |
| Rust 依赖 | `src-tauri/Cargo.lock`（800 checksums，构建强制 `--locked`） | 仓库已提交 | `cargo build --locked` |
| 前端依赖 | `package-lock.json`（lockfileVersion 3；vite 5.4.21 / esbuild 0.21.5 / TS 5.9.3） | 仓库已提交（构建强制 `npm ci`） | `npm ci` |

## 3. 产物与公示

- 官方产物 = 裸 `main.exe`（PE32+ x64 GUI，不打包安装器）。
- 每个发布提交公示三件套：**产物 SHA-256 + 配方版本 + 验证命令**（见 [README](../README.md) "可复现构建"小节）。
- 哈希与提交绑定（`SOURCE_DATE_EPOCH` = 提交时间）：同一提交、同一配方 → 同一哈希。
- 机器可读行示例：
  `REPRO_BUILD_JSON={"recipe":"v1","result":"OK","sha256":"…","size_bytes":…,"rustc":"…",…}`
  `REPRO_VERIFY_JSON={"recipe":"v1","result":"PASS","reference_sha256":"…","local_sha256":"…","path_residue":"clean"}`

### 哈希与提交时间的绑定规则（SOURCE_DATE_EPOCH 的来源）

- **来源**：`SOURCE_DATE_EPOCH` 不是硬编码、也没有需要每版手动对齐的 `RECIPE_EPOCH` 常数——三个构建入口（`build_windows.sh`、`repro_build.sh`、`repro_diff.sh`）各自独立执行**同一条读取**：`git log -1 --pretty=%ct`（当前 HEAD 提交时间）。
- **绑定后果**：提交时间属于提交本身，**amend / rebase 会生成新的提交时间，从而改变公示哈希**。发布（打 tag）之后**不要 amend tag 指向的提交**；确需改动，必须重建、重验、重公示三件套，并视为新版本。
- **跨机可比**：任何人在任何路径克隆同一提交，读到的都是同一时间戳 → 同一 `SOURCE_DATE_EPOCH` → 哈希可比（A3.1 fresh clone 实测，见第 5 节第 1 条）。
- **逃生口（显式且大声）**：从无 `.git` 的源码包构建时，手动 `export SOURCE_DATE_EPOCH=<该发布提交的时间戳>`；`repro_build.sh` 对预设值显式播报 `pre-set by caller` 并写入 `REPRO_BUILD_JSON`，防止拿着过期 epoch 重建。
- **混用警告**：手动预设值优先于 git 读取；一侧手设、另一侧读 git 会得到不同 PE TimeDateStamp、哈希不可比——`repro_verify.sh` 的归因输出会直接指出这一点。

## 4. 入口无关性

无论通过 `scripts/build_windows.sh`、`scripts/repro_build.sh` 还是 `scripts/repro_diff.sh` 构建，只要遵循本配方 v1 的 remap 规则（三前缀：workspace→`/cchat`、CARGO_HOME→`/cargo`、target→`/cchat/tgt`，尾部优先匹配）和 patch 规则（`canon_pe_guid.py` 对 rust-lld stub GUID 的规范化，指纹不匹配即 fail-loud），产物哈希一致。

这是"可复现"的强形式：**不依赖特定构建入口**。实测：A3 四个独立全量构建（默认 target 目录 ×2 + 隔离目录 ×2，跨 `repro_build.sh` / `repro_diff.sh` 两入口）同哈希 `df184d39…982d0`；A3.1 再证 fresh clone 后同哈希（第 5 节第 1 条）。

两个"不是另一个入口"的东西，先说清：
- `--resume`：同一入口的中断恢复，cargo 指纹只复用字节相同的先前产物，不改变产物内容；
- `SOURCE_DATE_EPOCH` 手动预设：会改变 PE 时间戳，属第 3 节绑定规则里的故意版本绑定行为，不是入口差异。

## 5. 已知限制（诚实清单）

1. **同机跨路径一致已证；fresh clone 一致已证（A3.1）；跨机一致未达成（阶段 2）**。A2 实测同机两个不同输出目录的隔离双构建逐字节一致；A3 四构建（默认 + 隔离目录）同哈希；A3.1 实测 **fresh `git clone`（全新 `.git`、全新文件 mtime、无任何残留状态）到 `/tmp/verify-clean` 并 checkout 发布提交后**，按第 1 节三命令重建得到与公示一致的 `df184d39…982d0`（二次重建经 `repro_verify.sh` PASS、路径断言 0 命中；构建位于 `/tmp` 下而产物零 `/tmp/` 残留，remap 覆盖实证）。但不同机器若使用不同 registry 镜像，依赖源码路径会以 `/cargo/registry/src/<源名>-<hash>/…` 形式进入产物——`rsproxy.cn-<hash>` 与 `index.crates.io-<hash>` 不同，产物哈希即不同（差异仅在路径字符串，可由 `repro_verify.sh` 归因输出直接看到）。解决方向：强制同源镜像或对该段追加 remap，列为阶段 2。
2. **N16 是后处理规范化，不是消除 rust-lld 的随机行为**。rust-lld 在无 `/DEBUG` 链接时仍写入随机 stub CodeView GUID；`scripts/canon_pe_guid.py` 在链接后按 stub 指纹（GUID 尾 == `LLD PDB.`）定位并替换为固定常数。若未来链接器行为变化导致指纹不匹配，工具**fail-loud**（exit 非零），构建随之失败，不会静默退回不可复现状态。
3. **patch 后产物的功能验证待 Windows 实机**。沙箱/CI 侧只做静态验证（PE 结构、大小、哈希、双构建一致性）；GUID 后处理对 Windows 运行时的影响需在真实 Windows 上启动验证后，才可将"功能等价"写入承诺。
4. **v0.9.0 官方 exe 不可复现**：其构建时工具链版本无记录、最终链接配方未入库、原构建环境已被回收（REPRO_AUDIT.md §5 阶段 3 判定）。可复现承诺自配方 v1 起生效；v0.9.0 在公示中标注为"历史产物，配方 v0，逐字节复现已知不可达"。
5. **插件包（.ccplugin/.ccext）不在主 exe 承诺范围内**（zip 内嵌 mtime，REPRO_AUDIT.md N14）。

## 6. 构建不一致时怎么报告

1. **复现**：在报告里贴出你跑的三条命令与完整输出（必须包含 `REPRO_BUILD_JSON=` / `REPRO_VERIFY_JSON=` 行），以及操作系统版本与 CPU 架构。
2. **证据**：
   - 两端 SHA-256（你的本地重建 vs 公示哈希）；
   - `repro_verify.sh` 的归因输出（PE TimeDateStamp、差异字节所在 PE 段、只出现在一侧的 strings、registry 源名计数）；
   - `scripts/build_windows.sh --self-check <exe>` 的输出（大小带 / PE 形态）；
   - `repro_build.sh` 打印的全部工具链版本。
3. **去处**：仓库的 Issue 区（Gitee/GitHub 均可），标题带 `[repro]` 与产物版本号。已知限制清单里的问题（如第 1 条镜像源名差异）会先按归因结果归类，不属于新缺陷。

## 7. 为什么有些路径不做 remap

`--remap-path-prefix` 的目标只有一个：抹掉**构建机器的巧合**（工作区在哪、target 目录叫什么、CARGO_HOME 在哪）。它不是万能橡皮擦：

- **密钥、凭据、令牌**——如果这类内容出现在产物里，remap 掉路径毫无意义，那是泄密事件，必须人工审查根因并轮换密钥，绝不允许"remap 一下当作没发生"。
- **业务逻辑中的路径**（运行时数据目录、用户主目录约定等）是产品行为的一部分，不是构建非确定性来源，不做 remap。
- **未入清单的新路径前缀**（构建机上出现 workspace/target/CARGO_HOME 之外的新绝对路径）= 新的非确定性源，正确动作是先用 `repro_diff.sh --mode win` 的归因输出定位它为什么出现，再决定是消除注入还是纳入 remap 清单——而不是条件反射地加一条 remap 把警告藏起来。

当前配方 remap 三前缀：workspace → `/cchat`、CARGO_HOME → `/cargo`、target 目录 → `/cchat/tgt`（尾部优先匹配规则见 `scripts/build_windows.sh` 注释）。
