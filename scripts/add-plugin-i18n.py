#!/usr/bin/env python3
"""Add the `plugins` i18n section (zh-CN + en-US) to the locale files.

Keeps the original key order and JSON formatting style (2-space indent,
ensure_ascii=False so Chinese stays readable). Idempotent: re-running
replaces the `plugins` section with the current one.
"""
import json
import collections

PLUGINS_ZH = {
    "title": "插件",
    "badge": "插件消息",
    "notificationText": "插件消息",
    "install": "从文件安装…",
    "installFailed": "安装失败",
    "installed": "已安装",
    "empty": "尚未安装插件。点击「从文件安装…」选择一个 .ccplugin 包。",
    "uninstall": "卸载",
    "confirmUninstallTitle": "卸载插件",
    "confirmUninstallBody": "将删除该插件的文件、独立存储数据与授权记录，且不可恢复。",
    "cancel": "取消",
    "confirm": "确认安装",
    "grantTitle": "安装插件并授权",
    "grantHint": "该插件请求以下权限，请逐项确认（未勾选的权限运行时将被拒绝）：",
    "grantNone": "该插件未请求任何权限。",
    "actionFailed": "插件操作失败",
    "state": {
        "enabled": "已启用",
        "disabled": "已停用",
        "quarantined": "已隔离（连续崩溃）"
    },
    "risk": {
        "high": "高风险",
        "medium": "中风险",
        "low": "低风险"
    },
    "perm": {
        "read_messages": "读取消息：订阅新消息事件",
        "send_messages": "以插件名义发送消息",
        "render_custom_message": "在聊天中渲染自定义消息卡片",
        "ui_chat_input_menu": "在输入区注入菜单入口",
        "storage": "独立配额键值存储（与核心数据物理隔离）",
        "access_network": "访问白名单网络（本版本未开放）"
    }
}

PLUGINS_EN = {
    "title": "Plugins",
    "badge": "Plugin message",
    "notificationText": "Plugin message",
    "install": "Install from file…",
    "installFailed": "Install failed",
    "installed": "Installed",
    "empty": "No plugins installed. Use \"Install from file…\" to pick a .ccplugin package.",
    "uninstall": "Uninstall",
    "confirmUninstallTitle": "Uninstall plugin",
    "confirmUninstallBody": "This deletes the plugin's files, its sandboxed storage and all granted permissions. This cannot be undone.",
    "cancel": "Cancel",
    "confirm": "Install",
    "grantTitle": "Install plugin & grant",
    "grantHint": "This plugin requests the permissions below. Unticked ones will be denied at runtime:",
    "grantNone": "This plugin requests no permissions.",
    "actionFailed": "Plugin action failed",
    "state": {
        "enabled": "Enabled",
        "disabled": "Disabled",
        "quarantined": "Quarantined (repeated crashes)"
    },
    "risk": {
        "high": "High risk",
        "medium": "Medium risk",
        "low": "Low risk"
    },
    "perm": {
        "read_messages": "Read messages: subscribe to new-message events",
        "send_messages": "Send messages in the plugin's name",
        "render_custom_message": "Render custom message cards in chats",
        "ui_chat_input_menu": "Inject a menu entry in the chat input area",
        "storage": "Sandboxed key-value storage (physically separate from core data)",
        "access_network": "Allow-listed network access (not available in this version)"
    }
}

for path, section in [
    ("/home/z/my-project/c-chat/src/i18n/locales/zh-CN.json", PLUGINS_ZH),
    ("/home/z/my-project/c-chat/src/i18n/locales/en-US.json", PLUGINS_EN),
]:
    with open(path, encoding="utf-8") as f:
        data = json.load(f, object_pairs_hook=collections.OrderedDict)
    data["plugins"] = section
    with open(path, "w", encoding="utf-8") as f:
        json.dump(data, f, ensure_ascii=False, indent=2)
        f.write("\n")
    print("updated", path)
