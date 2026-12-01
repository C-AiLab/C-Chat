#!/usr/bin/env python3
"""Merge the P0-b plugins i18n nodes into zh-CN.json / en-US.json (idempotent:
existing keys keep their position, new keys are added, both locales get the
same key set). Also adds settings.navGeneral for the new settings nav."""

import json
import os

BASE = "/home/z/my-project/c-chat/src/i18n/locales"

PLUGINS_ZH = {
    "tabTitle": "插件与扩展",
    "title": "插件",
    "badge": "插件消息",
    "notificationText": "插件消息",
    "listTitle": "已安装插件",
    "installTitle": "安装插件",
    "install": "从文件安装…",
    "installFailed": "安装失败",
    "installed": "已安装",
    "empty": "尚未安装插件。将 .ccplugin 包拖到下方，或从文件选择。",
    "dropHere": "拖入 .ccplugin 插件包，或点击选择文件",
    "dropActive": "松开以安装",
    "manualHint": "或者将插件文件手动放入以下目录后重启（将按声明的全部权限自动安装）：",
    "copyPath": "点击复制路径",
    "settings": "设置",
    "toggleAria": "启用或停用",
    "uninstall": "卸载",
    "confirmUninstallTitle": "卸载插件",
    "confirmUninstallBody": "将删除该插件的文件、独立存储数据与授权记录，且不可恢复。",
    "cancel": "取消",
    "confirm": "确认安装",
    "grantTitle": "安装插件并授权",
    "grantHint": "该插件请求以下权限，请逐项确认（未勾选的权限运行时将被拒绝）：",
    "grantNone": "该插件未请求任何权限。",
    "actionFailed": "插件操作失败",
    "status": {
        "running": "运行正常",
        "unauthorized": "未完全授权",
        "suspended": "已停用",
        "faulted": "发生过故障",
        "quarantined": "已隔离",
        "invalid": "清单校验失败",
    },
    "state": {
        "enabled": "已启用",
        "disabled": "已停用",
        "quarantined": "已隔离（连续崩溃）",
    },
    "risk": {"high": "高风险", "medium": "中风险", "low": "低风险"},
    "permTitle": "权限管理",
    "presetTitle": "快捷预设",
    "preset": {
        "safe": "安全",
        "standard": "标准",
        "trusted": "完全信任",
        "custom": "自定义",
    },
    "presetDesc": {
        "safe": "高危权限全部拒绝",
        "standard": "读消息允许；发消息/网络需逐次确认",
        "trusted": "声明权限全部允许",
        "custom": "手动调节后的组合",
    },
    "trustedConfirmTitle": "完全信任该插件？",
    "trustedConfirmBody": "该插件声明的所有权限都将被允许，包括以你的名义发送消息。建议仅在信任插件作者时选择。",
    "tri": {"allow": "允许", "ask": "询问", "deny": "拒绝"},
    "triHint": "允许：直接执行；询问：每次调用弹窗确认，30 秒未响应自动拒绝；拒绝：一律拦截。",
    "notDeclared": "该插件未声明此权限",
    "perm": {
        "read_messages": "读取消息：订阅新消息事件",
        "send_messages": "以插件名义发送消息",
        "render_custom_message": "在聊天中渲染自定义消息卡片",
        "ui_chat_input_menu": "在输入区注入菜单入口（本版本未开放）",
        "storage": "独立配额键值存储（与核心数据物理隔离）",
        "access_network": "访问白名单网络（本版本未开放）",
    },
    "permDesc": {
        "read_messages": "插件可以读取进入聊天的新消息",
        "send_messages": "插件可以以自己的名义在聊天里发出卡片",
        "render_custom_message": "允许插件消息在聊天中渲染为卡片",
        "ui_chat_input_menu": "在聊天输入区增加插件菜单入口",
        "storage": "仅插件可访问的独立存储，与核心数据隔离",
        "access_network": "按白名单访问外部网络（本版本未开放）",
    },
    "ask": {
        "title": "插件权限请求",
        "body": "插件 {{name}} 正在尝试：{{perm}}",
        "timeoutHint": "{{seconds}} 秒未响应将自动拒绝",
        "deny": "拒绝",
        "allowOnce": "仅本次允许",
        "allowAlways": "始终允许",
    },
}

PLUGINS_EN = {
    "tabTitle": "Plugins & Extensions",
    "title": "Plugins",
    "badge": "Plugin message",
    "notificationText": "Plugin message",
    "listTitle": "Installed plugins",
    "installTitle": "Install plugins",
    "install": "Install from file…",
    "installFailed": "Installation failed",
    "installed": "Installed",
    "empty": "No plugins installed. Drop a .ccplugin package below, or browse for one.",
    "dropHere": "Drop a .ccplugin package here, or click to browse",
    "dropActive": "Release to install",
    "manualHint": "Or drop the plugin file into this folder and restart (auto-installed with all declared permissions):",
    "copyPath": "Click to copy the path",
    "settings": "Settings",
    "toggleAria": "Enable or disable",
    "uninstall": "Uninstall",
    "confirmUninstallTitle": "Uninstall plugin",
    "confirmUninstallBody": "This deletes the plugin's files, its isolated storage and all permission records. This cannot be undone.",
    "cancel": "Cancel",
    "confirm": "Confirm install",
    "grantTitle": "Install & grant permissions",
    "grantHint": "This plugin requests the permissions below — untick anything you refuse (refused permissions are denied at runtime):",
    "grantNone": "This plugin requests no permissions.",
    "actionFailed": "Plugin action failed",
    "status": {
        "running": "Running",
        "unauthorized": "Not fully authorized",
        "suspended": "Suspended",
        "faulted": "Faulted",
        "quarantined": "Quarantined",
        "invalid": "Manifest invalid",
    },
    "state": {
        "enabled": "Enabled",
        "disabled": "Disabled",
        "quarantined": "Quarantined (repeated faults)",
    },
    "risk": {"high": "High risk", "medium": "Medium risk", "low": "Low risk"},
    "permTitle": "Permissions",
    "presetTitle": "Quick presets",
    "preset": {
        "safe": "Safe",
        "standard": "Standard",
        "trusted": "Fully trusted",
        "custom": "Custom",
    },
    "presetDesc": {
        "safe": "All high-risk permissions denied",
        "standard": "Read allowed; send/network ask each time",
        "trusted": "Every declared permission allowed",
        "custom": "Your manual combination",
    },
    "trustedConfirmTitle": "Fully trust this plugin?",
    "trustedConfirmBody": "Every permission it declares will be allowed, including sending messages under your name. Only choose this if you trust the author.",
    "tri": {"allow": "Allow", "ask": "Ask", "deny": "Deny"},
    "triHint": "Allow: run directly. Ask: confirm each call in a dialog (auto-denied after 30s). Deny: always blocked.",
    "notDeclared": "Not declared by this plugin",
    "perm": {
        "read_messages": "Read messages: subscribe to new-message events",
        "send_messages": "Send messages as the plugin",
        "render_custom_message": "Render custom message cards in chats",
        "ui_chat_input_menu": "Inject a menu entry in the chat input (not enabled yet)",
        "storage": "Sandboxed key-value storage, isolated from core data",
        "access_network": "Access whitelisted network hosts (not enabled yet)",
    },
    "permDesc": {
        "read_messages": "The plugin sees new messages as they arrive in your chats",
        "send_messages": "The plugin can post cards into chats under its own name",
        "render_custom_message": "Plugin messages render as cards in the chat",
        "ui_chat_input_menu": "Adds a plugin entry to the chat input area",
        "storage": "Storage only this plugin can access, isolated from core data",
        "access_network": "Reach external hosts on a whitelist (not enabled yet)",
    },
    "ask": {
        "title": "Plugin permission request",
        "body": "Plugin {{name}} is trying to: {{perm}}",
        "timeoutHint": "Auto-denied after {{seconds}}s without an answer",
        "deny": "Deny",
        "allowOnce": "Allow once",
        "allowAlways": "Always allow",
    },
}


def deep_merge(dst: dict, src: dict) -> None:
    for k, v in src.items():
        if isinstance(v, dict) and isinstance(dst.get(k), dict):
            deep_merge(dst[k], v)
        else:
            dst[k] = v


def main() -> None:
    for fname, node in (("zh-CN.json", PLUGINS_ZH), ("en-US.json", PLUGINS_EN)):
        path = os.path.join(BASE, fname)
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
        plugins = data.setdefault("plugins", {})
        deep_merge(plugins, node)
        settings = data.setdefault("settings", {})
        if "navGeneral" not in settings:
            settings["navGeneral"] = "常规" if fname.startswith("zh") else "General"
        # Insert navGeneral right after the settings title for readability.
        with open(path, "w", encoding="utf-8") as f:
            json.dump(data, f, ensure_ascii=False, indent=2)
            f.write("\n")
        print(f"updated {path}: plugins has {len(plugins)} top-level keys")


if __name__ == "__main__":
    main()
