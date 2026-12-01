# SEARCH_FTS5_DESIGN.md — 全局搜索 FTS5(trigram) 改造设计

- 触发：2026-11-21 搜索性能候选实验（候选 A–E 判定完毕；A「FTS5 全文索引」按判定移交设计流程 → 本文档）。
- 改造对象：`src-tauri/src/search/mod.rs:196-227` 的 `search_messages`（现状 `LIKE '%q%' ESCAPE '\'` + `ORDER BY id DESC LIMIT 30`）。
- 一句话结论：**trigram 分词器把 FTS5 原有的两大契约代价（子串语义丢失、中文失效）同时消解**，剩余代价只有磁盘约 +126%、一次性 rebuild 约 0.5s（5 万条）、单条写入 +0.26ms；实现必须采用两段式查询，禁止 JOIN 排序形状。
- 状态：设计定稿待批。批准后进入实现任务；本设计本身不改任何代码。

## 0. 判定记录（2026-11-21 实验，收编存档）

| 候选 | 判定 | 依据（含本仓库核实） |
| --- | --- | --- |
| C. 前端加防抖 | **REJECT（已存在）** | `src/components/GlobalSearchBar.tsx:74-90`：200ms `setTimeout` 防抖 + `genRef` 代际号丢弃过期响应，均已实现 |
| B. 给 content 建普通索引 | **REJECT（机制不可能）** | B-tree 索引对 `LIKE '%q%'` 中缀匹配无效（前导通配符使索引不可用） |
| A. 改 FTS5 全文索引 | **移交设计流程（本文档）** | 词级分词器下查询快约 90 倍但语义从子串变词；JOIN 排序写法实测慢 2 倍。trigram 修订版见 §1–§5 |
| D. 只搜最近 N 条消息 | **未授权（产品决策）** | 缩小可检索范围属产品决策，本设计不实现（§8） |
| E. 缓存重复查询 | **EVIDENCE_REQUIRED** | 未证明真实使用中存在重复 query；可选埋点方案见 §8 |

实验同时确认：LIKE 路径"从新往旧扫、够 30 条停"使**命中型查询恒定 <1ms**（本仓库复测 0.02–0.03ms，与 N 无关），无需也无法再优化；真正的最坏情形只有零命中/稀命中的全表扫描（实测 0.22–1.12 ms/千行，随 N 线性）。

## 1. 关键事实：trigram 分词器改写了候选 A 的契约面

### 1.1 引擎门槛已满足，不新增依赖

- trigram 分词器要求 SQLite ≥ 3.34。
- 本项目 `rusqlite 0.31`（`src-tauri/Cargo.toml:21`，`features=["bundled"]`）→ `libsqlite3-sys 0.28.0`（`src-tauri/Cargo.lock`），其 `build.rs` 的 bundled 构建块**无条件**传入 `-DSQLITE_ENABLE_FTS5`（同块还开启 FTS3/JSON1 等）。bundled 引擎为 3.45.x，高于门槛。
- 结论：FTS5 + trigram 开箱即用，**不改依赖、不改构建配置**。

### 1.2 语义实测（50 000 行基准库，引擎 SQLite 3.53.1）

| 查询 | trigram MATCH | unicode61 MATCH（原实验所测分词器） | LIKE（现状语义） |
| --- | --- | --- | --- |
| `orem`（词中子串） | **50 000** | 0 | 50 000 |
| `lorem` | 50 000 | 50 000 | 50 000 |
| `天气很好`（CJK 4 字） | **5 904** | 中文整段成单 token，失效 | 5 904 |
| `天气`（CJK 2 字） | 0（<3 字符无法成 3-gram，见 §5 回退） | — | 5 904 |
| `LOREM IPSUM DOLOR`（全大写） | 6 373（全大写查询词命中全小写正文） | — | 未单独计数（LIKE 默认 ASCII 折叠，理论同数） |
| `port-3`（仅存在于 file_name 列） | 372 | — | 372 |

结论：**原契约变化 ①（子串→词级）与 ②（中文失效）被 trigram 消解**。代价清单改写为：

- ① 子串语义：~~变词级~~ → **保留**（≥3 字符时与 LIKE 等价，含 CJK）
- ② 中文分词：~~需要分词方案~~ → **不需要**（3-gram 按字符切，文字无关）
- ③ 磁盘：~~+37%（u61 词索引实测）~~ → **+124%~139%（trigram 实测，§3）**
- ④ 查询形状：两段式硬约束不变（§2 陷阱数据 + §5 契约）
- ⑤ 新增：<3 字符查询回退 LIKE（§5），该路径最坏情形与现状完全一致，**无劣化**

## 2. 配对实验（trigram 两段式，2026-11-21）

方法论与原实验一致：同进程、同数据、交替采样、p50、两轮看漂移。基准脚本：`scripts/search-perf-bench-trigram.py`（语料为 lorem 模板句（单/双句，行长约 75–200 字符）+ 12% 中文行 + 12% 文件消息，复刻 `messages` 全列、两个二级索引与 WAL）。

**跨主机校准**：本机 LIKE 零命中为 0.22 ms/千行，原实验主机 0.78–1.12 ms/千行（绝对值约慢 3.5–5 倍）。比值类结论跨主机一致；绝对值读表时请记住这台更快。

### 2.1 关键读数（N=50 000，p50 ms，run1/run2）

| 查询 | LIKE（现状） | trigram 两段式 | 比值 |
| --- | --- | --- | --- |
| `absent_token_zzz`（零命中） | 11.010 / 10.901 | **0.036 / 0.034** | **306x** |
| `message`（几乎全命中） | 0.027 / 0.027 | 0.528 / 0.526 | LIKE 快 20x（绝对值仍 0.5ms） |
| `lorem ipsum`（几乎全命中） | 0.022 / 0.022 | 0.663 / 0.658 | 同上 |
| `天气很好`（CJK 命中 5 904 行） | — | 0.163 / 0.164 | — |
| `不存在的组合`（CJK 零命中） | — | 0.018 / 0.019 | — |
| `port-3`（file_name 稀命中） | — | 0.222 / 0.222 | — |
| `天气`（2 字，回退 LIKE） | 0.092 / 0.091 | — | 与现状同路径 |
| **JOIN 排序陷阱形状** | — | **32.832 / 32.463** | 比两段式慢 62x |

各 N 规模趋势（零命中 p50，两轮取均值）：LIKE 0.18 / 0.97 / 4.5 / 11.0 ms（1k/5k/20k/50k，线性）；trigram 两段式 0.009 / 0.014 / 0.022 / 0.035 ms（亚线性）。

### 2.2 陷阱形状的机制实锤（EQP）

- 两段式 stage1 计划：`SCAN message_fts VIRTUAL TABLE INDEX 192:M2` —— 无临时排序，`ORDER BY rowid DESC LIMIT 30` 由倒排索引原生反向扫描满足。
- 陷阱计划：`SCAN f VIRTUAL TABLE INDEX 0:M2 | SEARCH m USING INTEGER PRIMARY KEY (rowid=?) | USE TEMP B-TREE FOR ORDER BY` —— **全量匹配行回表后入临时 B-tree 排序，`LIMIT 30` 完全失效**。这就是高命中查询退化到 33ms（原实验主机 95–102ms）的机制。

### 2.3 命中型的诚实读数

高命中查询 FTS 反而比现状慢约 0.5ms（0.027 → 0.528ms）。这不是回归：命中型本就低于人类感知阈值，本设计的动机是**消除零命中/稀命中的最坏情形抖动**（打字停顿时 11–56ms 的卡顿），不是加速命中型。

## 3. 成本（实测）

| N | rebuild 耗时 | 磁盘（原库 → 加 trigram 索引） |
| --- | --- | --- |
| 20 000 | 188 ms | 5.4 MB → 12.9 MB（+139%） |
| 50 000 | 485–503 ms | 13.5 MB → 30.5 MB（+126%） |

- trigram 索引约为 u61 词索引（原实验 +31~37%）的 3 倍体积量级。trigram 体积对语料多样性不敏感（3-gram 空间有界），预算按 **+150% 上浮预留**。
- **写放大**：单条消息 INSERT 3µs → 262µs（50k 规模库，含三条触发器语句）。消息发送路径（加密/网络/落盘）远重于此，可接受。
- **批量规则（前瞻）**：若未来出现批量回放/导入路径，禁止带触发器逐条插入——先 `DROP TRIGGER` 三件套、批插后一次性 `rebuild`（5 万条 0.5s）。当前代码库只有单条插入路径（`src-tauri/src/messaging/mod.rs:194`），无此场景，规则先行立下。

## 4. Schema 与迁移（迁移 013）

沿用 `MIGRATIONS: &[(&str, &str)]` 注册模式（`src-tauri/src/db/mod.rs:138`，执行于 `run_migrations` `db/mod.rs:413`），新增条目 `("013_fts5_trigram_search", FTS5_TRIGRAM_SEARCH_SQL)`：

```sql
-- external content 表：只存 trigram 倒排，不复制正文
CREATE VIRTUAL TABLE IF NOT EXISTS message_fts USING fts5(
    content, file_name,
    content='messages', content_rowid='id',
    tokenize='trigram'
);
-- 一次性回填（升级时执行一次；5 万条约 0.5s，随库规模线性）
INSERT INTO message_fts(message_fts) VALUES('rebuild');

-- external content 表不自动同步，触发器三件套：
CREATE TRIGGER messages_fts_ai AFTER INSERT ON messages BEGIN
  INSERT INTO message_fts(rowid, content, file_name) VALUES (new.id, new.content, new.file_name);
END;
CREATE TRIGGER messages_fts_ad AFTER DELETE ON messages BEGIN
  INSERT INTO message_fts(message_fts, rowid, content, file_name)
  VALUES ('delete', old.id, old.content, old.file_name);
END;
CREATE TRIGGER messages_fts_au AFTER UPDATE OF content, file_name ON messages BEGIN
  INSERT INTO message_fts(message_fts, rowid, content, file_name)
  VALUES ('delete', old.id, old.content, old.file_name);
  INSERT INTO message_fts(rowid, content, file_name) VALUES (new.id, new.content, new.file_name);
END;
```

要点：

- **两列合表**：`content` 与 `file_name` 进同一 FTS 表，裸词 MATCH 天然覆盖现状 `content LIKE OR file_name LIKE` 的 OR 语义（`search/mod.rs:201`）。
- **召回自动正确**：召回语句 `UPDATE messages SET is_recalled = 1, content = '', ...`（`src-tauri/src/messaging/mod.rs:1481`）会触发 `messages_fts_au`，将 FTS 行同步为空正文——召回体从索引中消失，与 `WHERE is_recalled = 0` 过滤互为双保险。
- **删除触发器为前瞻**：消息行现不删除（`messaging/mod.rs:64` 注释），`ad` 为未来清库功能预留，成本为零。
- **升级体验**：迁移在启动时执行，5 万条库首次升级 +0.5s 一次性；50 万条约 5s（线性外推）。可接受，不做后台懒建（列为非目标）。
- **回滚**：`DROP TABLE message_fts` + 三触发器即可，LIKE 路径完全不动——天然可逆。

## 5. 查询契约（`search_messages` 改造规格）

```sql
-- stage 1：FTS 侧取最新 K 个 id（K 过取，见下）
SELECT rowid FROM message_fts
WHERE message_fts MATCH ?1          -- ?1 = '"<查询词>"'，见转义规则
ORDER BY rowid DESC LIMIT ?2;

-- stage 2：按 id 回表（30 个主键点查）
SELECT id, chat_id, chat_type, sender_username, content_type, content, file_name, timestamp
FROM messages WHERE id IN (…?…) AND is_recalled = 0
ORDER BY id DESC LIMIT 30;
```

硬规则：

1. **两段式，禁止 JOIN 排序形状**（`JOIN … ORDER BY m.id DESC LIMIT 30`）。§2.2 EQP 已实锤其 `USE TEMP B-TREE` 机制；实现须带回归守卫（§7 V3）。
2. **<3 字符回退**：查询去空白后不足 3 字符（`char::count` 按 Unicode 字符计）→ 走现状 LIKE 路径原样不动（含 `search/mod.rs:88` 的转义）。覆盖英文 1–2 字母与中文 2 字词；该路径命中型 <1ms、零命中最坏同现状。
3. **`is_recalled` 过取策略**：stage1 以 `LIMIT 64` 起步，stage2 过滤后不足 30 条则倍增上限重试（封顶 4096；召回行占比极低，常态一次成功）。
4. **MATCH 转义**：`'"' + q.replace('"', '""') + '"'`——短语字面量，用户输入按字面处理。现状 `ESCAPE '\'` 已把 `%`/`_` 转为字面量（`search/mod.rs:88`），两者语义一致，用户无感。
5. **snippet 高亮不变**：`snippet_around(&hay, query)`（`search/mod.rs:221`）照旧，与索引无关。
6. **范围**：只改 `search_messages`。friends/groups/plugins 三段小表全量可扫，维持 LIKE 不动。

## 6. 语义边界（诚实清单）

- **<3 字符**：回退 LIKE。中文双字词（如「天气」）走此路——命中型快，零命中最坏与今天完全一致（1–2 字符零命中的情形被 3-gram 下限挡在 FTS 外，不劣化也不改善）。
- **大小写**：trigram 做全 Unicode 大小写折叠（`LOREM` 命中 `lorem`，实测 6 373 行）；LIKE 默认仅 ASCII 折叠。对 CJK 无影响；带变音拉丁字母会**多**命中大小写变体——搜索体验上是改善，记录为已知差异。
- **变音符号**：trigram 折叠大小写但（据文档）不移除变音符（`é` ≠ `e`）——与 LIKE 行为一致；列入 V1 fixture 固化，防引擎版本行为漂移。
- **emoji/代理对**：trigram 按 Unicode 标量计数；bundled 3.45.x 已含相关修复。V1 fixture 加 emoji 消息用例。
- **多列命中合并**：两列合表后单查询即可命中任一列，与现状 OR 语义等价（`port-3` 实测 trigram 372 = LIKE 372）。

## 7. 验收标准

- **V0 引擎断言**：实现首步在真实 bundled 引擎上执行 `CREATE VIRTUAL TABLE probe USING fts5(x, tokenize='trigram')` 探测并记录 bundled 版本号（本设计的引擎证据来自 libsqlite3-sys 0.28.0 build.rs 源码级核实 + 本机 3.53.1 行为实测，产品引擎 3.45.x 仍需一次实测闭环）。
- **V1 语义 fixture**：§1.2 语义表逐行断言 + 变音符 + emoji 用例；基准脚本入库（`scripts/search-perf-bench-trigram.py`）。
- **V2 性能预算**：50k fixture 零命中两段式 p50 < 1ms（本机实测 0.036ms，按原实验主机 4x 折算 <0.15ms，预算留 5 倍余量）。
- **V3 陷阱守卫**：`EXPLAIN QUERY PLAN` 断言 stage1 无 `USE TEMP B-TREE`；陷阱形状作为负例测试留存。
- **V4 迁移**：旧库升级实测（rebuild 耗时入日志）+ 回滚演练（DROP 后搜索退回 LIKE 全量可用）。
- **V5 写路径回归**：消息发送/召回/提及套件全绿（触发器参与后无破坏；召回体从搜索消失断言）。

## 8. 开放决策（不阻塞本设计）

| 项 | 状态 |
| --- | --- |
| D. 只搜最近 N 条 | 产品决策，未授权；本设计不实现、不预留开关 |
| E. 重复查询缓存 | EVIDENCE_REQUIRED；如需证据，可另行批准一个不落盘的内存 query 计数器（隐私敏感，需单独评审） |
| 实现放行 | 本设计批准后开实现任务；迁移号 013、范围仅 `search_messages` |
