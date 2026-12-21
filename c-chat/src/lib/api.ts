// Typed wrappers around Tauri IPC (invoke + events)

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

// ---------------------------------------------------------------------------
// Shared types (mirror the Rust structs)
// ---------------------------------------------------------------------------

export interface BootstrapInfo {
  compliance_accepted: boolean;
  user_exists: boolean;
  peer_id: string;
  data_restored: boolean;
}

export interface ProfileInfo {
  username: string;
  avatar_type: string;
  avatar_data: string;
  peer_id: string;
}

export interface FriendRow {
  peer_id: string;
  username: string;
  avatar_type: string;
  avatar_data: string;
  is_accepted: boolean;
  is_incoming: boolean;
  online: boolean;
  /**
   * How the peer is reachable right now: `direct` (hole punch worked),
   * `relay` (traffic goes through a relay), `failed` (they were reachable and
   * the last dial failed) or `offline`. Read from the transport, never stored.
   */
  link: 'direct' | 'relay' | 'failed' | 'offline';
  /**
   * `friend` for a real peer, `assistant` for the account's own local AI
   * assistant. The assistant is a real accepted friend row (that is what makes
   * every chat feature work on it), so this field is the only thing that tells
   * the two apart — it drives the badge and hides actions that would need a
   * remote process to answer.
   */
  kind: 'friend' | 'assistant';
}

/** Public half of the assistant's model config (卡 C). The key itself never
 *  leaves the backend: `has_key` only says whether one is sealed on disk. */
export interface AssistantConfig {
  base_url: string;
  model: string;
  has_key: boolean;
  /** 三样都齐且 key 解得开——后端与前端共用这把尺子，false 时先引导去设置。 */
  ready: boolean;
}

/** A scheduled request to the local assistant (卡 B). */
export interface AssistantTask {
  id: number;
  task_id: string;
  title: string;
  /** peer id for direct chats, topic for groups — same id `messages.chat_id` uses. */
  chat_id: string;
  chat_type: 'direct' | 'group';
  prompt: string;
  /** `daily:HH:MM` or `once:<RFC3339>`. */
  schedule: string;
  next_run_at: string;
  last_run_at: string | null;
  /**
   * `pending` is the persisted "missed more than one run while the app was
   * closed" state: nothing is auto-caught-up, the user decides. It survives a
   * restart, which is exactly why the modal can be shown on launch.
   */
  state: 'active' | 'pending' | 'paused' | 'done';
  /** How many runs were missed while pending. */
  missed: number;
}

export interface GroupRow {
  id: number;
  name: string;
  announcement: string;
  topic: string;
  my_role: 'owner' | 'admin' | 'member';
  member_count: number;
  history_sync_enabled: boolean;
  history_sync_limit: number;
  disbanded: boolean;
  roster_version: number;
}

export interface MemberRow {
  peer_id: string;
  username: string;
  role: 'owner' | 'admin' | 'member';
  joined_at: string;
}

export interface InviteCodeRow {
  code: string;
  created_by: string;
  issued_at: string;
  expires_at: string;
  max_uses: number;
  used: number;
  revoked: boolean;
  active: boolean;
}

/** One row of `assistant_actions`: who the assistant sent something to, and when. */
export interface AssistantActionRow {
  kind: string;
  peer_id: string;
  peer_name: string;
  msg_id: string;
  summary: string;
  at: string;
}

/**
 * 卡 J：助手能用的一条插件工具。`blocked` + `reason` 就是全部事实——前端不做
 * 推断，也就不可能推断错。`id` 形如 `pkgid:toolname`。
 */
export interface AgentToolInfo {
  id: string;
  package_id: string;
  package_name: string;
  name: string;
  description: string;
  checked: boolean;
  /** '' | 'not-enabled' | 'missing-prerequisite' | 'needs-grant' */
  blocked: string;
  /** 具体是哪一环不可用（English detail，面板按 blocked 配一句人话）。 */
  reason: string;
}

export interface MessageRow {
  id: number;
  chat_id: string;
  chat_type: string;
  sender_peer_id: string;
  sender_username: string;
  content_type: string;
  content: string;
  file_name?: string;
  file_size?: number;
  thumbnail?: string;
  timestamp: string;
  is_sent: boolean;
  /** "pending" | "sent" | "failed" */
  delivery_state?: string;
  /** Who drafted it: "" (the human) · "assistant" · "ext:<id>". */
  via?: string;
  msg_id?: string;
  transfer_id?: string;
  file_status?: string | null;
  transfer_path?: string | null;
  /** UI-only fold flag: the message hides behind a placeholder bar. */
  is_folded?: boolean;
  /** Recall flag: the bubble renders as a compact gray notice; the content
   *  has been cleared server-side (rows are never deleted). */
  is_recalled?: boolean;
  /** RFC3339 stamp of when the message was recalled. */
  recalled_at?: string | null;
  /** Transient send-time hint (never persisted): true when a direct message
   *  was dispatched while the peer was unreachable — it sits in the offline
   *  queue and is delivered once the peer comes back online. */
  queued?: boolean;
  /** `metadata.mentions`: @-mentioned Peer IDs (canonical hex) and/or the
   *  "all" sentinel (@所有人). Drives bubble highlighting and the
   *  mute-bypassing high-priority desktop notification. */
  mentions?: string[];
  /** Quoted reply snapshot (None when not a reply). */
  reply_to?: { msg_id: string; sender: string; content: string } | null;
  /** True after the author edited the text. */
  is_edited?: boolean;
  edited_at?: string | null;
}

/** Result of `check_update` (Gitee latest release check). */
export interface UpdateInfo {
  current: string;
  latest: string;
  url: string;
  notes: string;
  has_update: boolean;
}

/** One entry of `list_commands` — native (Rust core) or plugin-declared. */
export interface SlashCommand {
  /** Bare name, no leading `/` ("ping"). */
  name: string;
  /** "native" | "plugin" — different glyphs in the command popover. */
  kind: 'native' | 'plugin';
  /** Owning plugin id (plugin commands only). */
  plugin_id?: string | null;
  /** Manifest icon (emoji) for plugin commands. */
  icon?: string | null;
  /** Localized description ("zh-CN"/"en-US" keys). */
  description: Record<string, string>;
  /** Optional usage hint ("@user [reason]"). */
  args_hint?: string | null;
}

/** `execute_command` result. `note` is an i18n key ("" = silent);
 * `reload` → refetch the chat's messages (fold flags changed). */
export interface CommandOutcome {
  ok: boolean;
  note: string;
  reload: boolean;
}

export interface DiscoveredPeer {
  peer_id: string;
  username: string;
  avatar_type: string;
  avatar_data: string;
}

// -- Global search (sidebar search bar) --------------------------------------

/** One friend section hit of `global_search`. */
export interface FriendSearchHit {
  peer_id: string;
  username: string;
  avatar_type: string;
  avatar_data: string;
  online: boolean;
}

/** One group section hit of `global_search`. */
export interface GroupSearchHit {
  id: number;
  name: string;
  topic: string;
  member_count: number;
}

/** One chat-history hit of `global_search` — `id` is the local message row
 *  id the UI jumps to; `snippet` is a bounded excerpt around the match. */
export interface MessageSearchHit {
  id: number;
  chat_id: string;
  chat_type: string;
  sender_username: string;
  content_type: string;
  snippet: string;
  timestamp: string;
}

/** `global_search` result: three independent sections, each already capped
 *  server-side (friends 8 / groups 8 / messages 30). (The plugins facet
 *  was removed with the plugin subsystem — docs/PLUGIN_EXCISION.md.) */
export interface GlobalSearchResults {
  friends: FriendSearchHit[];
  groups: GroupSearchHit[];
  messages: MessageSearchHit[];
}

/** Dev-mode wire metadata for one message (in-memory backend cache).
 *  `transport`: lan | direct | relay | gossip | queued | unknown. */
export interface MessageTelemetry {
  msg_id: string;
  direction: 'sent' | 'received';
  sender: string;
  receiver: string;
  transport: string;
  size_bytes: number;
  latency_ms: number | null;
  encryption: string;
  timestamp: string;
}

export interface TransferInfo {
  id: string;
  peer_id: string;
  file_name: string;
  file_size: number;
  transferred: number;
  direction: string;
  status: string;
}

export interface FileProgress {
  transfer_id: string;
  transferred: number;
  total: number;
  direction: string;
}

export interface PendingOffer {
  transfer_id: string;
  peer_id: string;
  file_name: string;
  file_size: number;
  message_id: number;
}

export interface FileStatusInfo {
  message_id: number;
  transfer_id: string;
  status: string; // pending | waiting | accepted | active | declined | failed | timeout | completed | cancelled
  path?: string | null;
  label?: string | null;
}

export interface SafetyCodeInfo {
  peer_id: string;
  username: string;
  code: string;
}

export interface RestoreOutcome {
  status: 'confirm' | 'ready';
}

// .ccconfig portable environment packages (B1) --------------------------------

export interface ExportConfigOutcome {
  settings_count: number;
  plugins_count: number;
  ui_prefs_count: number;
  dropped_ui_keys: number;
  encrypted: boolean;
  path: string;
}

export interface SettingDiff {
  key: string;
  old_value: string | null;
  new_value: string;
}

export interface PluginPlanItem {
  id: string;
  version: string;
  tier: number;
  ext_kind: string;
  package_state: string;
  state_after: string;
  note: string;
}

export interface PluginConflict {
  id: string;
  local_version: string;
  package_version: string;
  local_state: string;
  package_state: string;
  version_mismatch: boolean;
  state_after: string;
  note: string;
}

export interface SkippedSection {
  name: string;
  reason: 'schema_too_new' | 'unknown_section' | 'missing_from_payload';
}

export interface ImportSummary {
  format_version: number;
  generator: string;
  encrypted: boolean;
  settings: SettingDiff[];
  ui_prefs: string[];
  plugins_new: PluginPlanItem[];
  plugins_conflicts: PluginConflict[];
  l4_reauth: string[];
  awaiting_package: string[];
  skipped_sections: SkippedSection[];
  warnings: string[];
  compliance_reconfirmation: boolean;
}

export interface ImportPreview {
  token: string;
  summary: ImportSummary;
}

export interface ReconfirmItem {
  kind: 'compliance' | 'l4_plugin';
  id: string;
}

export interface ApplyConfigOutcome {
  settings_applied: number;
  plugins_written: string[];
  plugins_skipped: string[];
  l4_reauth: string[];
  awaiting_package: string[];
  /** Whitelisted ui prefs; the frontend writes them to localStorage. */
  ui_prefs: Record<string, string>;
  reconfirm_items: ReconfirmItem[];
  restart_hint: boolean;
}

// Multi-account --------------------------------------------------------------

export interface AccountInfo {
  account_id: string;
  created_at: string;
  /** Completed first-run setup (a user row exists). */
  has_user: boolean;
  username?: string | null;
  avatar_type?: string | null;
  avatar_data?: string | null;
  /** The account currently active in the app. */
  is_active: boolean;
}

export interface AccountSwitchPhase {
  phase: 'preparing' | 'teardown' | 'done' | 'failed';
  account_id: string;
  profile?: ProfileInfo | null;
  error?: string | null;
}

// v2 extensions (card 2) -----------------------------------------------------

export interface ExtensionViewInfo {
  id: string;
  title: string;
  /** sidebar | tab | canvas — the only three containers that exist. */
  container: 'sidebar' | 'tab' | 'canvas';
  entry: string;
  description: string;
  /** Absolute `ccasset` URL, built by the host (platform spelling included). */
  url: string;
}

export interface ExtensionPermissionInfo {
  name: string;
  /** Static, code-side grading: low | medium | high | critical. */
  risk: 'low' | 'medium' | 'high' | 'critical';
  state: 'allow' | 'ask' | 'deny' | 'restricted';
  /** Rung of the radius ladder: l1 … l4 (null = the ladder does not know it). */
  layer: 'l1' | 'l2' | 'l3' | 'l4' | null;
  /** What a fresh install of this permission starts as — host policy. */
  default_state: 'allow' | 'ask' | 'deny';
  /**
   * `true` when `ask` here means "ask before every call". Host-chrome doors
   * (panel, theme, commands) have no act to interrupt, so they are green/red
   * only and get no amber choice in the card.
   */
  each_time: boolean;
  /**
   * `true` when this door can be held at `restricted` — the host only offers
   * the state where it has something to hold it to (a host for http, a
   * conversation for send:messages).
   */
  can_restrict?: boolean;
  /** The circle attached to a restricted grant (hosts, or conversation ids). */
  scopes?: string[];
  /** `true` when developer mode is currently turning this door's `ask` into a
   *  local allow (`state` stays what the user chose). Only ever set for doors
   *  on the backend's fixed editable list. */
  dev_override?: boolean;
}

/** 卡 G：一个 UI 贡献点（宿主已解析好的样子）。 */
export interface ExtensionContributionInfo {
  slot: 'chat.header' | 'settings.section' | string;
  view: string;
  title: string;
  url: string;
  reachable: boolean;
  /** not-enabled | needs-grant | '' */
  blocked: string;
}

/** 卡 F 修正：插件对宿主偏好的一条建议。只读，宿主不据此改任何设置。 */
export interface ExtensionRecommendationInfo {
  key: string;
  reason: string;
}

export interface ExtensionCommandInfo {
  id: string;
  title: string;
  description: string;
}

/** The wasm half of an extension (card 4). Absent = pure view extension. */
export interface ExtensionLogicInfo {
  entry: string;
  /** Events this extension receives (host keeps the list short on purpose). */
  events: string[];
  commands: ExtensionCommandInfo[];
}

export interface ExtChatResult {
  id: number;
  chat_id: string;
  content: string;
  [k: string]: unknown;
}

/** One line a view wrote through the `cc:log` bridge (card 13). */
export interface ExtLogLine {
  /** Epoch milliseconds. */
  at: number;
  level: 'debug' | 'info' | 'warn' | 'error' | string;
  text: string;
}

export interface ExtensionInfo {
  id: string;
  name: string;
  version: string;
  description: string;
  author: string;
  /** SPDX-ish label from the manifest; empty when the package names none. */
  license: string;
  /** Whether a LICENSE file really ships — the label above is only a claim. */
  license_file: boolean;
  /** README.md, trimmed by the host. Empty when the package ships none. */
  readme: string;
  state: 'enabled' | 'disabled' | 'fault';
  /** Empty unless state === 'fault'. */
  fault_note: string;
  views: ExtensionViewInfo[];
  permissions: ExtensionPermissionInfo[];
  contributions?: ExtensionContributionInfo[];
  recommendations?: ExtensionRecommendationInfo[];
  logic: ExtensionLogicInfo | null;
  /** Rooms this package declared for the realtime band (empty = no channel). */
  realtime?: string[];
  /**
   * Card 14: the same rooms as registry entries. The host, not the package,
   * decides what is shown and whether a room can actually be opened.
   */
  rooms?: ExtensionRoomInfo[];
  /**
   * Card 15: the slash commands this package adds to the composer, with the
   * trigger the user actually types and whether it would run right now.
   */
  commands?: ExtensionCommandInfo[];
  /** Card 16: the theme pack this package ships, if any. Colours only. */
  theme?: ExtensionThemeInfo | null;
  /**
   * Card 18: the hosts this package may reach, if any. Present only when the
   * manifest declared `http.hosts`; `reachable` is the honest bit (on + granted).
   */
  http?: ExtensionHttpInfo | null;
  /** Host services live under the current grants
   *  (`storage`, `realtime`, `chat`, `http`, `notify`). */
  services?: string[];
  /**
   * Card 36: the host's whole permission ladder (L1→L4), independent of what
   * this package asked for. `permissions` above stays the ask; this is the
   * catalogue, so a card can show the four asks as four asks rather than as
   * the whole system.
   */
  catalog?: ExtensionCatalogRow[];
}

/** One door in the host's catalogue, for reading — not a switch. */
export interface ExtensionCatalogRow {
  name: string;
  /** `l1` | `l2` | `l3` | `l4`. */
  layer: string;
  /** `low` | `medium` | `high` | `critical`. */
  risk: string;
  /** Same meaning as on a declared row: `false` = green/red only. */
  each_time: boolean;
}

/** One line of the command registry (card 15). */
export interface ExtensionCommandInfo {  /** Bare name after the `/`. */
  id: string;
  /** What the composer shows, e.g. `/echo`. */
  trigger: string;
  title: string;
  description: string;
  /** False when the package is off. */
  reachable: boolean;
  /** `not-enabled` | '' */
  blocked: string;
}

export interface ExtensionRoomInfo {
  id: string;
  /** Display label — the declared title, or the id when none was given. */
  title: string;
  /** Seats the host honours. */
  seats: number;
  /** True when the package supplied a title and/or a seat count. */
  detailed: boolean;
  /** False when the package is off or the network door is shut. */
  reachable: boolean;
  /** `not-enabled` | `needs-network` | '' */
  blocked: string;
}

/** A theme pack as the host indexes it (card 16). Colours only: no CSS, no
 *  radius, no material. `*_rgb` is already in the stylesheet's triplet form. */
export interface ExtensionThemeInfo {
  /** Chip label — the declared name, or the package's own name. */
  name: string;
  /** `#rrggbb`, for the swatch. */
  primary: string;
  accent: string;
  /** `47 109 246` — feed straight into `--color-primary`. */
  primary_rgb: string;
  accent_rgb: string;
  /** False when the package is off. */
  reachable: boolean;
  /** `not-enabled` | '' */
  blocked: string;
}

/** One line of the outbound allowlist (card 18). */
export interface ExtensionHttpInfo {
  /** Parsed and re-spelled by the host: `https://api.example.com`, `*.x.dev`. */
  hosts: string[];
  /** True only when the package is on *and* the user granted `http`. */
  reachable: boolean;
  /** `not-enabled` | `needs-grant` | '' */
  blocked: string;
}

/** One line of the host's ledger, as the card shows it (card 19). */
/** Card 25: one folder the user handed to one extension. */
export interface ExtensionFolder {
  /** `d3` — what the package uses; meaningless outside this package. */
  alias: string;
  /** Absolute path, shown to the user in settings only. */
  path: string;
  name: string;
  mode: string;
}

/** 卡 K: one program the user registered. */
export interface LaunchTarget {
  id: number;
  name: string;
  path: string;
  args: string[];
  cwd: string;
  added_at: string;
  size: number;
  mtime: number;
  last_exit: number | null;
  last_run_at: string;
}

/** 卡 K: one run of one registered program. */
export interface LaunchRun {
  id: number;
  target_id: number;
  name: string;
  started_at: string;
  ended_at: string;
  exit_code: number | null;
  running: boolean;
}

export interface LaunchState {
  targets: LaunchTarget[];
  runs: LaunchRun[];
}

export interface ExtensionAuditLine {
  /** UTC `YYYY-MM-DD HH:MM:SS`, as SQLite wrote it. */
  at: string;
  /** `enable` / `install` / `net-request` / `chat-send` / `uninstall` … */
  action: string;
  /** The sentence the host wrote when it happened. */
  detail: string;
}

/** What a proxied request answers with (card 18). One of body/body_base64. */
export interface HttpAnswer {
  status: number;
  content_type: string;
  bytes: number;
  truncated: boolean;
  body: string;
  body_base64: string;
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

export const api = {
  getBootstrap: () => invoke<BootstrapInfo>('get_bootstrap'),
  acceptCompliance: () => invoke<void>('accept_compliance'),
  setupUser: (username: string, password: string, avatarType: string, avatarData: string) =>
    invoke<ProfileInfo>('setup_user', { username, password, avatarType, avatarData }),
  login: (password: string) => invoke<ProfileInfo>('login', { password }),
  getProfile: () => invoke<ProfileInfo>('get_profile'),
  updateAvatar: (avatarType: string, avatarData: string) =>
    invoke<ProfileInfo>('update_avatar', { avatarType, avatarData }),
  getMyPeerId: () => invoke<string>('get_my_peer_id'),

  addFriend: (peerId: string) => invoke<void>('add_friend', { peerId }),
  respondFriend: (peerId: string, accept: boolean) =>
    invoke<void>('respond_friend', { peerId, accept }),
  getFriends: () => invoke<FriendRow[]>('get_friends'),
  getAssistantRecipients: () => invoke<string[]>('get_assistant_recipients'),
  setAssistantRecipients: (peers: string[]) =>
    invoke<string[]>('set_assistant_recipients', { peers }),
  getAssistantActions: (limit?: number) =>
    invoke<AssistantActionRow[]>('get_assistant_actions', { limit: limit ?? null }),
  // Global sidebar search: friends / groups / chat history / plugins+extensions.
  globalSearch: (query: string) =>
    invoke<GlobalSearchResults>('global_search', { query }),
  removeFriend: (peerId: string) => invoke<void>('remove_friend', { peerId }),
  getDiscoveredPeers: () => invoke<DiscoveredPeer[]>('get_discovered_peers'),

  // Local assistant (卡 A/B). The assistant is a normal accepted friend row with
  // `kind: 'assistant'`, so nothing here is about identity — only about the
  // pieces that genuinely live outside the message table.
  assistantJoinGroup: (groupId: number) =>
    invoke<void>('assistant_join_group', { groupId }),
  getAssistantTasks: () => invoke<AssistantTask[]>('get_assistant_tasks'),
  createAssistantTask: (args: {
    title: string;
    chatId: string;
    chatType: 'direct' | 'group';
    prompt: string;
    schedule: string;
  }) => invoke<AssistantTask>('create_assistant_task', args),
  assistantTaskAction: (taskId: string, action: 'run' | 'skip' | 'pause' | 'resume' | 'delete') =>
    invoke<void>('assistant_task_action', { taskId, action }),
  assistantSkipAllTasks: () => invoke<void>('assistant_skip_all_tasks'),
  getAssistantConfig: () => invoke<AssistantConfig>('get_assistant_config'),
  /** `apiKey: null` keeps the stored key; `''` clears it. */
  setAssistantConfig: (baseUrl: string, model: string, apiKey: string | null) =>
    invoke<void>('set_assistant_config', { baseUrl, model, apiKey }),
  clearAssistantKey: () => invoke<void>('clear_assistant_key'),
  /** 卡 D：拿已保存的配置真发一次请求，回来的是一行"回复 + 耗时"。 */
  testAssistantConnection: () => invoke<string>('test_assistant_connection'),
  /** 卡 F：关窗是否驻留托盘。写库并同步托盘菜单的勾。 */
  setCloseToTray: (on: boolean) => invoke<void>('set_close_to_tray', { on }),
  /** 卡 J：助手会话右侧面板的工具表。 */
  getAgentTools: () => invoke<AgentToolInfo[]>('get_agent_tools'),
  /** 整表替换勾选。返回清洗后的结果，前端应当用它覆盖本地状态。 */
  setAgentTools: (ids: string[]) => invoke<AgentToolInfo[]>('set_agent_tools', { ids }),
  /** 宿主自己的复制。走 Rust 的剪贴板，不走 WebView 的 —— 后者会静默失败。 */
  copyText: (text: string) => invoke<number>('copy_text', { text }),
  /** 宿主自己的粘贴：读剪贴板此刻的文字（用户按 Ctrl+V 就是授权）。 */
  readClipboard: () => invoke<string>('read_clipboard'),

  createGroup: (name: string) => invoke<GroupRow>('create_group', { name }),
  issueInviteCode: (groupId: number, ttlHours: number, maxUses: number) =>
    invoke<InviteCodeRow>('issue_invite_code', { groupId, ttlHours, maxUses }),
  revokeInviteCode: (groupId: number, code: string) =>
    invoke<void>('revoke_invite_code', { groupId, code }),
  listInviteCodes: (groupId: number) => invoke<InviteCodeRow[]>('list_invite_codes', { groupId }),
  joinGroup: (inviteCode: string, targetPeerId?: string) =>
    invoke<GroupRow>('join_group_by_code', { inviteCode, targetPeerId: targetPeerId ?? null }),
  getGroups: () => invoke<GroupRow[]>('get_groups'),
  getGroupMembers: (groupId: number) => invoke<MemberRow[]>('get_group_members', { groupId }),
  setMemberRole: (groupId: number, peerId: string, role: 'admin' | 'member') =>
    invoke<void>('set_member_role', { groupId, peerId, role }),
  transferOwnership: (groupId: number, peerId: string) =>
    invoke<void>('transfer_ownership', { groupId, peerId }),
  updateGroupMeta: (groupId: number, name?: string, announcement?: string) =>
    invoke<void>('update_group_meta', { groupId, name, announcement }),
  removeMember: (groupId: number, peerId: string) =>
    invoke<void>('remove_member', { groupId, peerId }),
  setHistoryPolicy: (groupId: number, enabled: boolean, limit: number) =>
    invoke<void>('set_history_policy', { groupId, enabled, limit }),
  disbandGroup: (groupId: number) => invoke<void>('disband_group', { groupId }),
  leaveGroup: (groupId: number) => invoke<void>('leave_group', { groupId }),
  getReceiptCounts: (chatId: string) => invoke<[string, number][]>('get_receipt_counts', { chatId }),

  sendMessage: (
    chatId: string,
    chatType: string,
    content: string,
    mentions?: string[],
    replyTo?: number | null,
  ) => invoke<MessageRow>('send_message', { chatId, chatType, content, mentions, replyTo: replyTo ?? null }),
  editMessage: (messageId: number, content: string) =>
    invoke<MessageRow>('edit_message', { messageId, content }),
  exportChatZip: (chatId: string, chatName: string, destPath: string) =>
    invoke<string>('export_chat_zip', { chatId, chatName, destPath }),
  sendPastedImage: (chatId: string, chatType: string, dataBase64: string, ext: string) =>
    invoke<TransferInfo>('send_pasted_image', { chatId, chatType, dataBase64, ext }),
  // Copy a text message into another conversation as a forward card.
  forwardMessage: (messageId: number, chatId: string, chatType: string) =>
    invoke<MessageRow>('forward_message', { messageId, chatId, chatType }),
  retryMessage: (messageId: number) =>
    invoke<MessageRow>('retry_message', { messageId }),
  getMessages: (chatId: string, limit = 100, offset = 0) =>
    invoke<MessageRow[]>('get_messages', { chatId, limit, offset }),
  // UI-only: batch-fold/unfold messages; rows are never deleted.
  toggleFoldMessages: (messageIds: number[], isFolded: boolean) =>
    invoke<number>('toggle_fold_messages', { messageIds, isFolded }),
  // Recall one of our own messages (2-minute window, backend-enforced).
  recallMessage: (messageId: number) =>
    invoke<void>('recall_message', { messageId }),
  // Fullscreen image preview: the backend reads the local file (receivers
  // must have downloaded it) and returns a data: URL — no webview file-scope
  // widening. Errors mean "fall back to the bubble thumbnail".
  readImageData: (messageId: number) =>
    invoke<string>('read_image_data', { messageId }),

  getMessageTelemetry: (msgId: string) =>
    invoke<MessageTelemetry | null>('get_message_telemetry', { msgId }),

  // Real network status of the iroh endpoint (P2-2): the Rust watcher also
  // pushes the same value as the `net-status` event — this call catches up
  // with whatever was decided before the listeners were registered.
  getNetStatus: () => invoke<string>('get_net_status'),

  // -- Slash commands ("/" composer routing) -----------------------------
  listCommands: () => invoke<SlashCommand[]>('list_commands'),
  executeCommand: (command: string, args: string, chatId: string) =>
    invoke<CommandOutcome>('execute_command', { command, args, chatId }),

  sendFile: (peerId: string, filePath: string) =>
    invoke<TransferInfo>('send_file', { peerId, filePath }),
  sendGroupFile: (chatId: string, filePath: string) =>
    invoke<TransferInfo>('send_group_file', { chatId, filePath }),
  retryFileTransfer: (transferId: string) =>
    invoke<TransferInfo>('retry_file_transfer', { transferId }),
  abortFileTransfer: (transferId: string) =>
    invoke<void>('abort_file_transfer', { transferId }),
  acceptFileTransfer: (transferId: string, destPath: string) =>
    invoke<void>('accept_file_transfer', { transferId, destPath }),
  declineFileTransfer: (transferId: string) =>
    invoke<void>('decline_file_transfer', { transferId }),

  getSafetyCode: (peerId: string) => invoke<string>('get_safety_code', { peerId }),
  getSetting: (key: string) => invoke<string | null>('get_setting_cmd', { key }),
  setSetting: (key: string, value: string) => invoke<void>('set_setting_cmd', { key, value }),
  /** Developer mode switch: per-account, per-machine (active profile's
   *  settings table), never synced or exported. */
  getDevMode: () => invoke<boolean>('get_dev_mode'),
  setDevMode: (on: boolean) => invoke<boolean>('set_dev_mode', { on }),
  getRelayFallbackNotice: () =>
    invoke<{ reason: string } | null>('get_relay_fallback_notice'),

  exportBackup: (
    destPath: string,
    password: string,
    includeEnv = false,
    uiPrefsJson = '{}',
  ) => invoke<void>('export_backup', { destPath, password, includeEnv, uiPrefsJson }),
  restoreBackup: (path: string, password: string, overwrite: boolean) =>
    invoke<RestoreOutcome>('restore_backup', { path, password, overwrite }),
  backupLocalNow: () => invoke<string>('backup_local_now'),
  autoBackupIfDue: () => invoke<string | null>('auto_backup_if_due'),
  checkUpdate: () => invoke<UpdateInfo>('check_update'),
  setTrayUnread: (count: number) => invoke<void>('set_tray_unread', { count }),
  cancelRestore: () => invoke<void>('cancel_restore'),
  finishRestore: () => invoke<void>('finish_restore'),
  /** Path of the `.ccconfig` a restored backup carried, if any (card 1).
   *  Optional second step: feed it to `previewConfigImport` like any package. */
  pendingRestoreEnv: () => invoke<string | null>('pending_restore_env'),

  // -- .ccconfig portable environment packages (B1) -------------------------
  /** Export the environment (settings + plugin manifest/grants + ui prefs).
   *  `uiPrefsJson` is the JSON object the frontend collected from the
   *  localStorage whitelist; `password` switches to the encrypted envelope. */
  exportConfig: (uiPrefsJson: string, destPath: string, password?: string | null) =>
    invoke<ExportConfigOutcome>('export_config', { uiPrefsJson, destPath, password: password ?? null }),
  /** Parse + validate + compute the import plan. ZERO writes; returns a
   *  one-shot token for apply. */
  previewConfigImport: (path: string, password?: string | null, targetAccountId?: string | null) =>
    invoke<ImportPreview>('preview_config_import', { path, password: password ?? null, targetAccountId: targetAccountId ?? null }),
  /** Apply the previewed plan (single SQLite transaction, all-or-nothing).
   *  Existing plugins are skipped unless their id is in overwritePluginIds. */
  applyConfigImport: (token: string, overwritePluginIds: string[]) =>
    invoke<ApplyConfigOutcome>('apply_config_import', { token, overwritePluginIds }),
  cancelConfigImport: (token: string) => invoke<void>('cancel_config_import', { token }),

  // -- v2 extension registry (card 2) ----------------------------------------
  /** Indexed view over <data root>/extensions. Mutations return the fresh
   *  list, so the screen never describes a state the host does not have. */
  listExtensions: () => invoke<ExtensionInfo[]>('list_extensions'),
  /** Card 7: the user-facing door. `replace` only after the UI asked. */
  installExtensionZip: (path: string, replace = false) =>
    invoke<ExtensionInfo[]>('install_extension_zip', { path, replace }),
  /** Absolute path of <data root>/extensions, for "open folder". */
  extensionsDir: () => invoke<string>('extensions_dir'),
  setExtensionEnabled: (id: string, enabled: boolean) =>
    invoke<ExtensionInfo[]>('set_extension_enabled', { id, enabled }),
  /** Card 17: folder + grants + drawer, gone. Refused while enabled. */
  uninstallExtension: (id: string) => invoke<ExtensionInfo[]>('uninstall_extension', { id }),
  /** Card 19: the last few things the host did on this package's behalf. */
  extensionAudit: (id: string, limit = 5) =>
    invoke<ExtensionAuditLine[]>('extension_audit', { id, limit }),
  extReportFailure: (id: string) => invoke<boolean>('ext_report_failure', { id }),
  extReportOk: (id: string) => invoke<void>('ext_report_ok', { id }),
  extRevokeAll: (id: string) => invoke<ExtensionInfo[]>('ext_revoke_all', { id }),
  /**
   * Card 18: one request, through the host. `id` is the frame's own package,
   * supplied by ExtensionFrame — never by the page.
   */
  extHttpRequest: (
    id: string,
    url: string,
    opts: { method?: string; headers?: Record<string, string>; body?: string } = {},
  ) =>
    invoke<HttpAnswer>('ext_http_request', {
      id,
      url,
      method: opts.method ?? 'GET',
      headers: opts.headers ?? {},
      body: opts.body,
    }),
  setExtensionPermission: (
    id: string,
    permission: string,
    state: 'allow' | 'ask' | 'deny' | 'restricted',
  ) => invoke<ExtensionInfo[]>('set_extension_permission', { id, permission, state }),
  /** 卡 E：圈定/取消一个范围项（域名或会话）。 */
  setExtensionScope: (id: string, permission: string, scope: string, present: boolean) =>
    invoke<ExtensionInfo[]>('set_extension_scope', { id, permission, scope, present }),
  /** Card 37: answer an `ask` door at the moment it was called. */
  answerPermissionAsk: (id: number, verdict: 'allow' | 'always' | 'deny') =>
    invoke<void>('answer_permission_ask', { id, verdict }),
  /** Per-extension drawer (card 6). Quota + grant are enforced backend-side. */
  extStorageGet: (id: string, key: string) =>
    invoke<string | null>('ext_storage_get', { id, key }),
  extStorageSet: (id: string, key: string, value: string) =>
    invoke<void>('ext_storage_set', { id, key, value }),
  extStorageDelete: (id: string, key: string) =>
    invoke<boolean>('ext_storage_delete', { id, key }),
  extStorageKeys: (id: string) => invoke<string[]>('ext_storage_keys', { id }),
  /** Card 8: the realtime band. A view opens a declared room, sends frames,
   *  and receives them as `ext-frame` events. Nothing here is stored. */
  extNetJoin: (id: string, room: string) => invoke<void>('ext_net_join', { id, room }),
  extNetLeave: (id: string, room: string) => invoke<void>('ext_net_leave', { id, room }),
  extNetSend: (id: string, room: string, payload: string) =>
    invoke<number>('ext_net_send', { id, room, payload }),
  // One message from a view into the conversation it was opened in. The
  // backend adds the package's name, checks the target and rate limit — a
  // view cannot fake attribution or address an arbitrary chat.
  extChatSend: (id: string, chatId: string, chatType: string, text: string) =>
    invoke<ExtChatResult>('ext_chat_send', { id, chatId, chatType, text }),
  /** Card 21: one desktop notice. The title is always the package's own name —
   *  a view supplies text only, so a notice cannot pose as a person or as the app. */
  extNotify: (id: string, text: string) => invoke<void>('ext_notify', { id, text }),
  /** Card 22: put text on the system clipboard. Returns the character count;
   *  the host takes the text back after a minute unless something replaced it. */
  extClipboardWrite: (id: string, text: string) =>
    invoke<number>('ext_clipboard_write', { id, text }),
  /** Card 23: ask the user for one file in a native dialog. Resolves to a
   *  handle the view can read, or null if the user cancelled. */
  extFilePick: (id: string, purpose?: string) =>
    invoke<{ handle: string; name: string; size: number } | null>('ext_file_pick', {
      id,
      purpose: purpose ?? null,
    }),
  /** Card 23: read one picked file as text (≤ 1 MiB, UTF-8 only). */
  extFileRead: (id: string, handle: string) =>
    invoke<{ name: string; size: number; text: string }>('ext_file_read', { id, handle }),
  /** Card 24: write text to a destination the user names in a save dialog. */
  extFileSave: (id: string, text: string, suggestedName?: string) =>
    invoke<{ name: string; size: number } | null>('ext_file_save', {
      id,
      text,
      suggestedName: suggestedName ?? null,
    }),
  /** Card 31: send a picture the user picked into the conversation on screen.
   *  The handle comes from `cc:file.pick`; the host reads the bytes. */
  extChatSendMedia: (id: string, chatId: string, chatType: string, handle: string) =>
    invoke<unknown>('ext_chat_send_media', { id, chatId, chatType, handle }),
  /** Card 30: the user allows exactly one clipboard read, valid for a minute.
   *  Returns the ticket's lifetime in seconds. */
  extClipboardAllowRead: (id: string) =>
    invoke<number>('ext_clipboard_allow_read', { id }),
  /** Card 30: spend that ticket on one read. Text only, 8000 chars. */
  extClipboardRead: (id: string) =>
    invoke<{ text: string; chars: number; truncated: boolean }>('ext_clipboard_read', {
      id,
    }),
  /** Card 27: the newest text messages of the conversation this view is in.
   *  Text only, newest thirty, one conversation — never a search. */
  extMessagesRead: (id: string, chatId: string, chatType: string, limit?: number) =>
    invoke<
      Array<{ from: string; text: string; time: string; mine: boolean }>
    >('ext_messages_read', { id, chatId, chatType, limit: limit ?? 30 }),
  /** Card 28: pictures and files already shown in this conversation. Thumbnails
   *  only — full-size bytes still need the user to pick the file. */
  extMessagesMedia: (id: string, chatId: string, chatType: string, limit?: number) =>
    invoke<
      Array<{
        kind: string;
        name: string;
        size: number;
        thumb: string | null;
        time: string;
        mine: boolean;
      }>
    >('ext_messages_media', { id, chatId, chatType, limit: limit ?? 20 }),
  /** Card 25: folders this package may reach. Paths are for the settings UI;
   *  the view only ever sees the aliases. */
  extFolderList: (id: string) => invoke<ExtensionFolder[]>('ext_folder_list', { id }),
  extFolderAdd: (id: string) => invoke<ExtensionFolder | null>('ext_folder_add', { id }),
  extFolderRemove: (id: string, alias: string) =>
    invoke<void>('ext_folder_remove', { id, alias }),
  /** Card 25: one level of a handed-over folder, and one text file inside it. */
  extDirList: (id: string, folder: string, path: string) =>
    invoke<Array<{ name: string; dir: boolean; size: number }>>('ext_dir_list', {
      id,
      folder,
      path,
    }),
  extDirRead: (id: string, folder: string, path: string) =>
    invoke<{ name: string; size: number; text: string }>('ext_dir_read', { id, folder, path }),
  /** Card 26: write one text file inside a writable folder (atomic, 2 MB). */
  extDirWrite: (id: string, folder: string, path: string, text: string) =>
    invoke<{ name: string; size: number }>('ext_dir_write', { id, folder, path, text }),
  /** Card 26: upgrade one handed-over folder to writable, by picking it again. */
  extFolderMakeWritable: (id: string, alias: string) =>
    invoke<ExtensionFolder | null>('ext_folder_make_writable', { id, alias }),
  /** Card 13: a view's own log, kept in a bounded in-memory ring per package.
   *  The bridge refuses lines from packages that are not enabled. */
  extLog: (id: string, level: string, text: string) =>
    invoke<void>('ext_log', { id, level, text }),
  extLogs: (id: string) => invoke<ExtLogLine[]>('ext_logs', { id }),
  extLogsClear: (id: string) => invoke<void>('ext_logs_clear', { id }),
  /** Fingerprint of the package folder. Changes when the author saves; the
   *  frame polls this and offers a reload instead of making them restart. */
  extStamp: (id: string) => invoke<string>('ext_stamp', { id }),

  // 卡 K: 外部程序。宿主能力，插件没有入口。
  /** 登记过的程序 + 最近一次运行结果。 */
  launchTargets: () => invoke<LaunchTarget[]>('launch_targets'),
  /** 打开系统文件选择器，只挑 .exe；取消返回 null。 */
  launchPick: () => invoke<{ path: string; name: string } | null>('launch_pick'),
  launchAdd: (name: string, path: string, args?: string[]) =>
    invoke<LaunchTarget[]>('launch_add', { name, path, args: args ?? [] }),
  launchRemove: (id: number) => invoke<LaunchTarget[]>('launch_remove', { id }),
  /** 起进程并立刻返回 run_id；退出码稍后写回库里。 */
  launchRun: (id: number) => invoke<number>('launch_run', { id }),
  launchStop: (runId: number) => invoke<void>('launch_stop', { runId }),
  launchState: () => invoke<LaunchState>('launch_state'),
  launchLog: (runId: number, lines?: number) =>
    invoke<string>('launch_log', { runId, lines: lines ?? 200 }),
  launchLogDir: () => invoke<string>('launch_log_dir'),

  listAccounts: () => invoke<AccountInfo[]>('list_accounts'),
  // Registration takes nickname + password + avatar only; the backend
  // generates the internal account id (folder name) on its own.
  createAccount: (nickname: string, password: string, avatarType: string, avatarData: string) =>
    invoke<AccountInfo>('create_account', { nickname, password, avatarType, avatarData }),
  switchAccount: (accountId: string, password: string) =>
    invoke<void>('switch_account', { accountId, password }),
  /** Permanently delete one account: typed nickname + password, both required.
   *  Refused for the last remaining account (an app with no account cannot start). */
  deleteAccount: (accountId: string, password: string, confirmNickname: string) =>
    invoke<void>('delete_account', { accountId, password, confirmNickname }),

};

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

export const EVENTS = {
  newMessage: 'new-message',
  messageStatus: 'message-status',
  friendRequest: 'friend-request',
  friendAccepted: 'friend-accepted',
  friendRejected: 'friend-rejected',
  friendRemoved: 'friend-removed',
  peerOnline: 'peer-online',
  peerOffline: 'peer-offline',
  /** The path verdict for a peer changed (relay → direct, or → failed). */
  peerLink: 'peer-link',
  peerDiscovered: 'peer-discovered',
  connectFailed: 'connect-failed',
  privacyRejected: 'privacy-rejected',
  netStatus: 'net-status',
  fileProgress: 'file-progress',
  transferStart: 'transfer-start',
  transferComplete: 'transfer-complete',
  transferFailed: 'transfer-failed',
  fileOffer: 'file-offer',
  fileStatus: 'file-status',
  safetyCode: 'safety-code',
  groupRosterUpdated: 'group-roster-updated',
  groupMetaUpdated: 'group-meta-updated',
  groupCodesUpdated: 'group-codes-updated',
  groupDisbanded: 'group-disbanded',
  groupRemoved: 'group-removed',
  groupReceipt: 'group-receipt',
  messageRecalled: 'message-recalled',
  messageUpdated: 'message-updated',
  accountSwitched: 'account-switched',
  lanPeerFound: 'lan-peer-found',
  lanPeerLost: 'lan-peer-lost',
} as const;

export function listenEvent<T>(event: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(event, (e) => handler(e.payload));
}
