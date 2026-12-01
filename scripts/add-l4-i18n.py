#!/usr/bin/env python3
"""Inject the L4 privileged-extension i18n keys into both locale files.

Idempotent: existing keys are overwritten, missing ones inserted at the
end of the `plugins` object (and `common` where needed), preserving the
rest of the file's key order.
"""
import json
import collections

FILES = {
    'zh-CN': 'src/i18n/locales/zh-CN.json',
    'en-US': 'src/i18n/locales/en-US.json',
}

ZH = {
    'risk': {'critical': '极危险'},
    'perm': {
        'native_fs': '直接访问文件系统（绕过沙箱）',
        'native_lib': '加载并执行原生动态库（.so/.dll）',
        'ui_override': '接管整个界面（替换原生 UI）',
    },
    'permDesc': {
        'native_fs': '扩展可任意读写账户数据目录之外的文件。',
        'native_lib': '原生库在独立子进程中加载，崩溃会带崩子进程，连续两次后自动停用。',
        'ui_override': '激活后，C-Chat 的整个界面将被扩展自带的前端替换。',
    },
    'riskWarn': {
        'read_messages': '该插件可以读取您的聊天记录。',
        'send_messages': '该插件可以以您的身份发送消息。',
        'render_custom_message': '该插件可以在聊天中插入内容。',
        'ui_chat_input_menu': '该插件可以在输入区加入菜单入口。',
        'storage': '允许保存少量本地数据。',
        'access_network': '该插件可以向外部网络发送数据。',
        'native_fs': '极度危险！该扩展可以访问您的文件系统。',
        'ui_override': '极度危险！该扩展可以接管整个软件界面。',
        'native_lib': '极度危险！该扩展可以在您的电脑上执行任意代码！',
        'criticalGeneric': '极度危险！该操作可能导致电脑被控制。',
    },
    'extGrant': {
        'native_fs': '允许扩展直接访问文件系统',
        'ui_override': '允许扩展接管整个界面',
        'native_lib': '允许扩展执行原生代码',
    },
    'critical': {
        'header': '极度危险的操作',
        'subheader': 'EXTREMELY DANGEROUS',
        'ack': '我已知晓该操作可能导致电脑被控制',
        'passwordLabel': '输入账户密码以确认',
        'passwordPlaceholder': '账户密码',
        'ticketHint': '密码仅用于本次验证，生成 5 分钟内有效的一次性授权票据；本操作将被记录到安全审计日志。',
        'cancel': '暂不授权',
        'confirm': '确认授权',
        'verifying': '正在验证…',
        'wrongPassword': '密码错误，请重试。',
        'lockout': '尝试过于频繁，请 60 秒后再试。',
        'presetTitle': '完全信任该扩展？',
        'presetBody': '受信任预设会把所有权限（包括 {{perms}}）设为允许。该扩展将可以接管软件或执行任意代码。',
    },
    'ext': {
        'warnTitle': '即将安装特权扩展',
        'warnBody': '“{{name}}”拥有完全接管 C-Chat 的权限。它可能窃取您的密钥或执行任意代码。',
        'warnUiDist': '该扩展包含完整前端：激活后可替换 C-Chat 原生界面。',
        'warnNative': '该扩展包含 {{count}} 个原生动态库：安装后将在独立进程中执行机器码。',
        'warnFs': '该扩展请求文件系统权限：可读写账户目录之外的文件。',
        'fingerprintsTitle': '已记录 {{count}} 个文件的 SHA-256 指纹',
        'fingerprintsMore': '以及另外 {{count}} 个文件…',
        'warnEscapeHint': '逃生通道：接管界面后可按 Ctrl+Alt+Shift+Esc、使用系统托盘菜单“紧急停用所有扩展”，或按住 Shift 启动进入安全模式。',
        'warnCancel': '取消安装',
        'warnContinue': '我已阅读并知晓风险，继续',
        'pwTitle': '验证账户密码',
        'pwBody': '安装特权扩展“{{name}}”需要验证您的账户密码。这用于向 C-Chat 证明是您本人授权这些危险权限。',
        'pwPlaceholder': '账户密码',
        'pwVerify': '验证并继续',
        'grantTitle': '权限授权面板',
        'criticalPresent': '该扩展请求 {{count}} 项极危险权限。任何一项设为“允许”都需要再次确认。',
        'grantHint': '所有权限默认从安全状态开始：极危险=拒绝、高风险=询问、其余=允许。您可以把单项调得更宽松，但每次放宽都需要明确确认。',
        'ticketExpired': '授权票据已过期，请重新验证密码。',
        'reverify': '重新验证',
        'installing': '正在安装…',
        'confirmInstall': '确认安装扩展',
        'installedToast': '扩展已安装（保持停用状态，需在卡片上手动启用）',
    },
    'extCard': {
        'badge': '特权扩展',
        'nativeRunning': '原生宿主运行中',
        'nativeStopped': '原生宿主未运行',
        'crashes': '崩溃 {{count}} 次',
        'intact': '指纹校验通过',
        'tampered': '文件已被篡改',
        'takeoverActive': '界面接管中',
        'startNative': '启动原生库',
        'takeUi': '接管界面',
        'kill': '紧急停用',
        'criticalAskDenied': '极危险权限需要输入账户密码确认——请在弹窗中完成授权。',
        'permissionDenied': '操作被拒绝：未获授权。',
        'safeModeBlocked': '当前处于安全模式，特权扩展不可启动。',
    },
    'safeMode': {
        'title': '安全模式运行中 —— 所有特权扩展已禁用',
        'body': '检测到连续 {{count}} 次非正常退出，C-Chat 已强制进入安全模式以保护您的数据。',
        'hint': '正常退出一次后自动恢复。如需强制进入安全模式：启动时按住 Shift、使用托盘菜单“安全模式重启”，或添加 --safe-mode 启动参数。',
    },
    'ask': {
        'criticalTitle': '极危险权限请求',
        'criticalConfirm': '确认授权',
        'criticalDeny': '暂不授权',
    },
}

EN = {
    'risk': {'critical': 'CRITICAL'},
    'perm': {
        'native_fs': 'Direct file system access (outside the sandbox)',
        'native_lib': 'Load and execute native libraries (.so/.dll)',
        'ui_override': 'Take over the entire interface',
    },
    'permDesc': {
        'native_fs': 'The extension can read and write files beyond your account data directory.',
        'native_lib': 'Native libraries run in a separate subprocess; two crashes auto-disable the extension.',
        'ui_override': 'Once active, the entire C-Chat interface is replaced by the extension frontend.',
    },
    'riskWarn': {
        'read_messages': 'This plugin can read your chat history.',
        'send_messages': 'This plugin can send messages as you.',
        'render_custom_message': 'This plugin can insert content into your chats.',
        'ui_chat_input_menu': 'This plugin can add menu entries to the chat input.',
        'storage': 'Allows storing a small amount of local data.',
        'access_network': 'This plugin can send data to external networks.',
        'native_fs': 'EXTREMELY DANGEROUS! This extension can access your file system.',
        'ui_override': 'EXTREMELY DANGEROUS! This extension can take over the entire application.',
        'native_lib': 'EXTREMELY DANGEROUS! This extension can execute arbitrary code on your machine!',
        'criticalGeneric': 'EXTREMELY DANGEROUS! This action may hand control of your computer to others.',
    },
    'extGrant': {
        'native_fs': 'Allow the extension to access the file system',
        'ui_override': 'Allow the extension to take over the interface',
        'native_lib': 'Allow the extension to execute native code',
    },
    'critical': {
        'header': 'Extremely dangerous action',
        'subheader': 'EXTREMELY DANGEROUS',
        'ack': 'I understand this action may let others take control of my computer',
        'passwordLabel': 'Enter your account password to confirm',
        'passwordPlaceholder': 'Account password',
        'ticketHint': 'The password is only verified for this action and mints a one-time ticket valid for 5 minutes; the action is written to the security audit log.',
        'cancel': 'Not now',
        'confirm': 'Confirm authorization',
        'verifying': 'Verifying…',
        'wrongPassword': 'Wrong password, try again.',
        'lockout': 'Too many attempts — wait 60 seconds.',
        'presetTitle': 'Fully trust this extension?',
        'presetBody': 'The trusted preset allows every permission (including {{perms}}). The extension will be able to take over the app or run arbitrary code.',
    },
    'ext': {
        'warnTitle': 'About to install a privileged extension',
        'warnBody': '"{{name}}" has the power to completely take over C-Chat. It may steal your keys or execute arbitrary code.',
        'warnUiDist': 'Ships a complete frontend: once active it can replace the native C-Chat interface.',
        'warnNative': 'Ships {{count}} native library(ies): machine code executing in a separate process.',
        'warnFs': 'Requests file system access: files outside your account directory can be touched.',
        'fingerprintsTitle': '{{count}} SHA-256 fingerprints recorded',
        'fingerprintsMore': '{{count}} more files…',
        'warnEscapeHint': 'Escape hatches: after a takeover press Ctrl+Alt+Shift+Esc, use the tray item "emergency stop", or hold Shift at startup for safe mode.',
        'warnCancel': 'Cancel',
        'warnContinue': 'I have read and understood — continue',
        'pwTitle': 'Verify your account password',
        'pwBody': 'Installing the privileged extension "{{name}}" requires your account password — proof to C-Chat that you personally authorize these dangerous powers.',
        'pwPlaceholder': 'Account password',
        'pwVerify': 'Verify and continue',
        'grantTitle': 'Permission grant panel',
        'criticalPresent': 'This extension requests {{count}} CRITICAL permission(s). Setting any of them to Allow requires an extra confirmation.',
        'grantHint': 'Every permission starts from its safe state: critical=deny, high=ask, the rest=allow. Loosening any item requires an explicit confirmation.',
        'ticketExpired': 'The authorization ticket expired — please verify your password again.',
        'reverify': 'Re-verify',
        'installing': 'Installing…',
        'confirmInstall': 'Confirm install',
        'installedToast': 'Extension installed (stays disabled — enable it on its card)',
    },
    'extCard': {
        'badge': 'PRIVILEGED EXT',
        'nativeRunning': 'Native host running',
        'nativeStopped': 'Native host stopped',
        'crashes': '{{count}} crash(es)',
        'intact': 'Fingerprints intact',
        'tampered': 'Payload tampered',
        'takeoverActive': 'UI takeover active',
        'startNative': 'Start native libs',
        'takeUi': 'Take over UI',
        'kill': 'Emergency stop',
        'criticalAskDenied': 'Critical permissions need your account password — complete the authorization in the dialog.',
        'permissionDenied': 'Refused: not authorized.',
        'safeModeBlocked': 'Safe mode is active — privileged extensions cannot start.',
    },
    'safeMode': {
        'title': 'Running in SAFE MODE — all privileged extensions disabled',
        'body': 'C-Chat detected {{count}} consecutive abnormal exits and forced safe mode to protect your data.',
        'hint': 'One clean exit clears it. To force safe mode: hold Shift at startup, use the tray item, or launch with --safe-mode.',
    },
    'ask': {
        'criticalTitle': 'CRITICAL permission request',
        'criticalConfirm': 'Confirm authorization',
        'criticalDeny': 'Not now',
    },
}

# Text adjustments for existing keys (both package types now installable).
TWEAKS = {
    'zh-CN': {
        'plugins.dropHere': '拖入 .ccplugin 插件包或 .ccext 特权扩展包，或点击选择文件',
        'plugins.installTitle': '安装插件与扩展',
        'plugins.empty': '尚未安装插件或扩展。将 .ccplugin / .ccext 包拖到下方，或从文件选择。',
        'plugins.tabTitle': '插件与扩展',
    },
    'en-US': {
        'plugins.dropHere': 'Drop a .ccplugin plugin or .ccext extension package here, or click to browse',
        'plugins.installTitle': 'Install plugins & extensions',
        'plugins.empty': 'No plugins or extensions yet. Drop a .ccplugin / .ccext package below, or pick a file.',
        'plugins.tabTitle': 'Plugins & extensions',
    },
}

for locale, path in FILES.items():
    with open(path, encoding='utf-8') as f:
        data = json.load(f, object_pairs_hook=collections.OrderedDict)
    plugins = data.setdefault('plugins', collections.OrderedDict())

    def merge(target, additions):
        for key, value in additions.items():
            if isinstance(value, dict):
                bucket = target.setdefault(key, collections.OrderedDict())
                if not isinstance(bucket, dict):
                    bucket = target[key] = collections.OrderedDict()
                merge(bucket, value)
            else:
                target[key] = value

    merge(plugins, ZH if locale == 'zh-CN' else EN)

    for dotted, value in TWEAKS[locale].items():
        node = data
        keys = dotted.split('.')
        for k in keys[:-1]:
            node = node.setdefault(k, collections.OrderedDict())
        node[keys[-1]] = value

    with open(path, 'w', encoding='utf-8') as f:
        json.dump(data, f, ensure_ascii=False, indent=2)
        f.write('\n')
    print(f'{locale}: injected L4 keys into {path}')
