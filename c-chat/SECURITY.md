# Security Policy · 安全策略

> 最后扫描日期 / Last scan: **2026-09-17**
> 对应提交 / Commit: `b2851a7b3dc21b8e732a3eff7ce6b510ab57fc4f`

---

## 简体中文

### 当前安全状态

> 插件 / 扩展的安全模型（沙箱、权限词表、密钥红线、票据仪式）另见 [docs/plugin-dev/08-security.md](./docs/plugin-dev/08-security.md)。

| 范围 | 工具 | 结果 |
| --- | --- | --- |
| Rust 生产依赖 | `cargo-audit 0.22.2` | **0 漏洞** |
| Rust 代码质量 | `cargo clippy 0.1.98` | 0 错误 |
| 后端单元 / 网络集成测试 | `cargo test` | 18 / 18 通过 |
| 网络全矩阵（WSL 测试床，libp2p 0.57） | 集成测试 | **14 / 14 通过**（T1–T6 全覆盖） |
| 前端依赖 | `npm audit 11.17.0` | 见下方「已知可接受风险」 |

Rust 侧此前的 3 个 RUSTSEC 漏洞已通过升级 libp2p 0.56 → 0.57（hickory-proto 0.25.2 → 0.26）与 `cargo update`（rustls 0.23.43 → 0.23.45）完全消除：

- `RUSTSEC-2026-0118` — hickory-proto NSEC3 校验死循环（DoS）
- `RUSTSEC-2026-0119` — hickory-proto 编码路径 O(n²) CPU 耗尽
- `RUSTSEC-2026-0285` — rustls TLS 1.3 跨加密层握手（medium）

### 已知可接受风险（Accepted Risk）

| 依赖 | 公告 | 等级 | 影响面 | 处置 |
| --- | --- | --- | --- | --- |
| `esbuild` ≤ 0.24.2 | GHSA-67mh-4wv8-2f99 | moderate | **仅 dev server**（`vite dev` 期间的开发端口可被跨源请求读取响应）；不进入 Tauri 生产 EXE，发布版不可利用 | 暂缓 — 修复需升级 `vite@8`（破坏性变更），当前 `vite ^5.3.0` |
| `vite` ≤ 6.4.2 | GHSA-67mh-4wv8-2f99 | moderate | 同上（传递依赖 esbuild） | 同上 |

> 说明：`vite` / `esbuild` 均属 `devDependencies`，只在本地开发阶段运行，不会被打包进生产 `main.exe`。生产二进制不包含 Node.js 运行时，因此该风险面在生产环境中不可达。

### 扫描工具与漏洞库版本

| 工具 | 版本 | 说明 |
| --- | --- | --- |
| `cargo-audit` | 0.22.2 | 基于 RustSec Advisory Database |
| `npm audit` | 11.17.0（Node.js v24.19.0） | 基于 npm 官方漏洞库 |
| `cargo clippy` | 0.1.98（rustc 1.98.0） | 静态检查，非漏洞库 |
| Rust toolchain | 1.98.0 (2026-08-18) | stable |

### 漏洞报告

如发现安全问题，请通过 Gitee 仓库 Issue 私密报告，或联系维护者。请勿公开披露未修复的漏洞。

---

## English

### Current Security Status

> The plugin/extension security model (sandbox, permission vocabulary, key red lines, ticket ceremony) is documented separately in [docs/plugin-dev/08-security.md](./docs/plugin-dev/08-security.md) (Chinese).

| Scope | Tool | Result |
| --- | --- | --- |
| Rust production dependencies | `cargo-audit 0.22.2` | **0 vulnerabilities** |
| Rust code quality | `cargo clippy 0.1.98` | 0 errors |
| Backend unit / network integration tests | `cargo test` | 18 / 18 passed |
| Full network matrix (WSL testbed, libp2p 0.57) | integration tests | **14 / 14 passed** (T1–T6 fully covered) |
| Frontend dependencies | `npm audit 11.17.0` | see "Accepted Risk" below |

All three previously reported RUSTSEC advisories on the Rust side have been fully eliminated by upgrading libp2p 0.56 → 0.57 (hickory-proto 0.25.2 → 0.26) and `cargo update` (rustls 0.23.43 → 0.23.45):

- `RUSTSEC-2026-0118` — hickory-proto NSEC3 validation infinite loop (DoS)
- `RUSTSEC-2026-0119` — hickory-proto encoding path O(n²) CPU exhaustion
- `RUSTSEC-2026-0285` — rustls TLS 1.3 cross-encryption-layer handshake (medium)

### Known Accepted Risk

| Dependency | Advisory | Severity | Exposure | Handling |
| --- | --- | --- | --- | --- |
| `esbuild` ≤ 0.24.2 | GHSA-67mh-4wv8-2f99 | moderate | **Dev server only** (during `vite dev`); not shipped in the Tauri production EXE, not exploitable in a release build | Deferred — fix requires a breaking upgrade to `vite@8`; currently `vite ^5.3.0` |
| `vite` ≤ 6.4.2 | GHSA-67mh-4wv8-2f99 | moderate | Same as above (transitive esbuild) | Same as above |

> Note: `vite` / `esbuild` are `devDependencies` used only during local development and are not bundled into the production `main.exe`. The production binary contains no Node.js runtime, so this risk surface is unreachable in production.

### Scanner & Advisory Database Versions

| Tool | Version | Notes |
| --- | --- | --- |
| `cargo-audit` | 0.22.2 | RustSec Advisory Database |
| `npm audit` | 11.17.0 (Node.js v24.19.0) | npm advisory database |
| `cargo clippy` | 0.1.98 (rustc 1.98.0) | Static analysis, not an advisory DB |
| Rust toolchain | 1.98.0 (2026-08-18) | stable |

### Reporting a Vulnerability

Please report security issues privately via a Gitee repository issue or by contacting the maintainer. Do not publicly disclose unfixed vulnerabilities.
