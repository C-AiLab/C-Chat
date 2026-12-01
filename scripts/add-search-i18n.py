#!/usr/bin/env python3
"""Add the `search` i18n section (global sidebar search bar) to both locales.

Keys:
  placeholder  — input placeholder
  searching    — spinner text while the debounced query is in flight
  noResults    — empty state (takes the typed {{query}})
  messages     — chat-history section header
  typeImage/typeFile/typePlugin — badges for non-text message hits
"""
import json
import sys

SECTIONS = {
    "zh-CN": {
        "placeholder": "搜索好友、群组、聊天记录、插件…",
        "searching": "搜索中…",
        "noResults": "没有找到“{{query}}”的相关结果",
        "messages": "聊天记录",
        "typeImage": "图片",
        "typeFile": "文件",
        "typePlugin": "插件",
    },
    "en-US": {
        "placeholder": "Search friends, groups, chats, plugins…",
        "searching": "Searching…",
        "noResults": "No results for “{{query}}”",
        "messages": "Chat history",
        "typeImage": "Image",
        "typeFile": "File",
        "typePlugin": "Plugin",
    },
}

for loc, section in SECTIONS.items():
    path = f"src/i18n/locales/{loc}.json"
    with open(path, encoding="utf-8") as f:
        data = json.load(f)
    data["search"] = section
    with open(path, "w", encoding="utf-8") as f:
        json.dump(data, f, ensure_ascii=False, indent=2)
        f.write("\n")
    print(f"{loc}: search section written ({len(section)} keys)")
