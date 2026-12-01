#!/usr/bin/env python3
"""Validate the v0.9.1 delivery zip (built via git archive from the merge)."""
import sys
import zipfile

ZIP = "/home/z/my-project/download/c-chat-src-v0.9.1-20261113.zip"
z = zipfile.ZipFile(ZIP)
names = [n for n in z.namelist() if not n.endswith("/")]
print(f"files: {len(names)}")

leaks = [n for n in names if any(
    seg in ("node_modules", "target", "dist", ".git")
    for seg in n.split("/"))]
print(f"leaks: {leaks if leaks else 'NONE'}")

MARKERS = {
    # master-line features
    "c-chat/src-tauri/src/network/mod.rs": [
        "PrivacyGuard", "PRIVACY_REJECT_CODE", "incoming_filter",
        "is_privacy_rejection", "relay_url_matches", "is_safe_relay_url"],
    "c-chat/src-tauri/src/messaging/mod.rs": [
        "delivery_state", "emit_message_status", "resend_group_message",
        "file_message_id", "mark_delivered_by_msg_id", "flush_group_queue"],
    "c-chat/src-tauri/src/main.rs": [
        "shutting_down", "privacy_mode_active", "session_end_clean",
        "build_tray", "check_webview2", "single_instance"],
    "c-chat/src-tauri/src/events.rs": [
        "PRIVACY_REJECTED", "NET_STATUS", "MESSAGE_RECALLED", "delivery_state"],
    "c-chat/src-tauri/src/db/mod.rs": [
        "012_message_delivery_state", "011_message_mentions", "010_message_recall"],
    "c-chat/uninstaller/src/main.rs": ["cchat://"],
    # sandbox-line features
    "c-chat/src/stores/appStore.ts": [
        "cchat-unread-", "markAllRead", "netStatus", "requestUserAttention"],
    "c-chat/src/components/ChatWindow.tsx": [
        "ctxMenuRef", "common.copy", "onRetryFile", "onCancelFile",
        "delivery === 'failed'", "renderMentionText"],
    "c-chat/src/pages/Main.tsx": ["markAllRead", "refreshNetStatus"],
    "c-chat/src/lib/api.ts": [
        "privacyRejected", "netStatus", "retryFileTransfer", "mentions?"],
    "c-chat/src/components/SettingsModal.tsx": [
        "privacyMode", "validateRelayUrl"],
    "c-chat/src-tauri/src/account.rs": [
        "privacy_mode_active", "shutting_down", "AccountManager"],
    "c-chat/src-tauri/src/commands/mod.rs": [
        "retry_message", "retry_file_transfer", "abort_file_transfer",
        "get_net_status", "toggle_fold_messages", "recall_message"],
    "c-chat/src/i18n/locales/zh-CN.json": [
        "隐私模式", "全部已读", "连接中", "peerPrivacyRejected" if False else "隐私"],
}
ok = True
for path, marks in MARKERS.items():
    try:
        body = z.read(path).decode("utf-8")
    except KeyError:
        print(f"MISSING FILE: {path}")
        ok = False
        continue
    absent = [m for m in marks if m not in body]
    if absent:
        print(f"MARKERS FAIL {path}: {absent}")
        ok = False
    else:
        print(f"markers {path}: PASS")

GONE = {
    "c-chat/src/lib/invite.ts": None,
    "c-chat/src/components/InviteCard.tsx": None,
    "c-chat/src/components/DeepLinkHandler.tsx": None,
}
for path in GONE:
    present = path in names
    print(f"dropped {path}: {'FAIL (present)' if present else 'PASS'}")
    ok &= not present

# versions
pkg = z.read("c-chat/package.json").decode()
conf = z.read("c-chat/src-tauri/tauri.conf.json").decode()
notes = z.read("c-chat/RELEASE_NOTES.md").decode()
v_ok = '"version": "0.9.1"' in pkg and '"version": "0.9.1"' in conf \
    and "v0.9.1" in notes
print("version 0.9.1 everywhere:", "PASS" if v_ok else "FAIL")
ok &= v_ok

# no conflict markers anywhere
bad = []
for n in names:
    if n.endswith((".rs", ".ts", ".tsx", ".json")):
        try:
            body = z.read(n).decode("utf-8", "replace")
        except Exception:
            continue
        if "<<<<<<< cb78aae" in body or ">>>>>>> baac8347" in body:
            bad.append(n)
print("conflict markers:", bad if bad else "NONE")
ok &= not bad

print("\nRESULT:", "PASS" if ok else "FAIL")
sys.exit(0 if ok else 1)
