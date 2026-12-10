# 助手代发（卡 H）

助手能替你发消息。这件事只在一种前提下成立：**每一条代发都留痕，且只能发给你
点名允许的人**。没有这个前提，一个聊天软件里的模型就等于一把对着通讯录的枪。

## 消息归属：`via`

`messages.via` 是这条消息的"起草人"，不是发送人。

| 值 | 含义 |
| --- | --- |
| `""` | 你自己敲的（默认，也是所有历史行迁移后的值） |
| `assistant` | 本地助手起草，以你的身份发出 |
| `ext:<id>` | 插件起草（插件路径暂未接，字段先留着） |

`sender_peer_id` 仍然是会话主人。收端也会看到 `via`（`ChatPayload.via`，
`skip_serializing_if = "Option::is_none"`），所以"谁写的"两边一致；普通消息
在线上一个字节都没多。

群消息的 `via` 只在本地落库。`GroupPayload` 是被签名的结构，加字段会让旧客户端
验签失败，所以群里只有本机能看出"这条是助手起草的"——这与代发的定位一致。

## 三道门

按顺序，任何一道不过就不发：

1. **收件人白名单**（`assistant_recipients`，JSON 数组）。**空 = 谁都不许**，
   不是"发给所有人"。助手自己会被自动剔除，重复项会去重。
2. **频率**：两条之间至少 2 秒，每分钟最多 20 条。进程内计数，重启即清零
   ——它是防"模型一次抽风刷屏"，不是防"长期滥用"。
3. **审计**：每条成功代发都写一行 `assistant_actions`（kind / peer / msg_id /
   正文前 80 字 / 时间）。写失败不影响发送，但会留一条 warn。

## 模型怎么按下去

`assistant/tools.rs` 在请求里声明一个 `send_message` 工具：

- **只有白名单非空时才声明**。让模型看得见一个必然失败的动作，它会反复试，
  然后把"发不出去"当成自己的失败讲给用户听。
- `to` 是枚举（白名单里的名字），不是自由文本。模型很擅长把"老王"编成一个
  像样的 peer id，枚举让"发给谁"在协议层就只能落在名单里。
- 工具失败是**结果**而不是异常：拒发、限流都变成一条 `role: "tool"` 的文本回给
  模型，由它解释，而不是让整轮回复挂掉、在聊天里留下一句"（模型调用失败）"。
- 一轮对话最多 3 次工具往返；工具中间消息只存在于本次请求，不落库。

## 代码锚点

- `src-tauri/src/assistant/tools.rs` — 声明、解析、执行、往返循环
- `src-tauri/src/assistant/llm.rs` — `Turn` 支持 `tool_calls` / `role: "tool"`；
  `complete_step` 是带工具的那次请求
- `src-tauri/src/assistant/mod.rs` — `send_as_user`（三道门）、`recent_actions`
- `src-tauri/src/messaging/mod.rs` — `send_direct_typed_via`、`send_group_typed_via`
- 前端：设置页「AI 助手 · 代发」勾选列表 + 最近代发；聊天气泡上的「AI 起草」角标

## 一个编译期陷阱

回包路径与发送路径在类型上首尾相接（回包 → 模型 → 代发 → 发送）。发送路径里
`tokio::spawn(on_user_message)` 要求 future 是 `Send`，而那个 future 又包含发送
路径自身，auto-trait 就绕成一个编译器无法判定的环，报 `future is not Send`。
解法是 `spawn_local_work`：独立线程 + current_thread 运行时，这个环不需要被证明。
