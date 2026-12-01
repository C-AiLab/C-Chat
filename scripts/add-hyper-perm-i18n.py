#!/usr/bin/env python3
"""Inject the hyperPerm (Hyper-Extension permission center, face B) i18n
namespace into both locale files.

Adds a NEW top-level `hyperPerm` object; touches no existing key
(plugins.tabTitle and friends keep their values — SettingsModal and
GlobalSearchBar share them).
"""
import collections
import json

FILES = {
    'zh-CN': 'src/i18n/locales/zh-CN.json',
    'en-US': 'src/i18n/locales/en-US.json',
}

ZH = {
    'tabPlugins': '普通插件',
    'tabHyper': 'Hyper 扩展',
    'intro': '此处列出附带 hyper.json 能力清单的扩展包（只读展示）。清单通过宿主校验后按声明呈现；实际放行由宿主在每次调用时强制执行。',
    'emptyTitle': '暂无 Hyper 扩展',
    'emptyBody': '已安装的包若附带 hyper.json 清单，会在此列出其声明的能力。',
    'stateEnabled': '已启用',
    'stateDisabled': '已停用',
    'toggleAria': '启用或停用该 Hyper 扩展',
    'invalidTitle': '清单无效',
    'invalidNote': '无法启用：该包的 hyper.json 未通过宿主校验。',
    'invalidReasonLabel': '原因',
    'capNone': '未声明任何能力',
    'capShell': '接管界面',
    'capOutbound': '拦截出站消息',
    'capInbound': '拦截入站消息',
    'capUiSlots': '注入界面区域',
    'capReadMessages': '读取消息',
    'capSendMessages': '发送消息',
    'capStorage': '扩展存储',
    'capNetwork': '网络路径',
    'riskShell': '该扩展将替换整个主界面，你看到的一切内容都经由它渲染。',
    'riskOutbound': '你发出的每条消息在加密送出前都会先经过该扩展。',
    'riskInbound': '你收到的每条消息在显示前都会先经过该扩展。',
    'riskUiSlots': '该扩展的代码会出现在它声明的界面区域中。',
    'riskReadMessages': '该扩展可以读取你收到的消息。',
    'riskSendMessages': '该扩展可以以你的身份发送消息。',
    'riskStorage': '该扩展可读写自己的持久存储。',
    'riskNetwork': '该扩展声明的网络能力可能改变消息的传输路径。',
    'confirmTitle': '启用 Hyper 扩展',
    'confirmBody': '启用后，宿主将按该扩展 hyper.json 声明的清单放行以下能力。请逐项确认：',
    'confirmNote': '此弹窗只呈现清单内容；实际放行由宿主在每次调用时按清单强制执行。',
    'ack': '我已了解上述风险，确认启用',
    'enable': '确认启用',
    'cancel': '取消',
}

EN = {
    'tabPlugins': 'Regular plugins',
    'tabHyper': 'Hyper extensions',
    'intro': 'Packages shipping a hyper.json capability manifest, shown read-only. The manifest is rendered as validated by the host; every call is still gated server-side.',
    'emptyTitle': 'No Hyper extensions yet',
    'emptyBody': 'Installed packages that ship a hyper.json manifest will list their declared capabilities here.',
    'stateEnabled': 'Enabled',
    'stateDisabled': 'Disabled',
    'toggleAria': 'Enable or disable this Hyper extension',
    'invalidTitle': 'Invalid manifest',
    'invalidNote': 'Cannot enable: the package\u2019s hyper.json failed host validation.',
    'invalidReasonLabel': 'Reason',
    'capNone': 'No capabilities declared',
    'capShell': 'Take over the interface',
    'capOutbound': 'Intercept outbound messages',
    'capInbound': 'Intercept inbound messages',
    'capUiSlots': 'Inject into UI slots',
    'capReadMessages': 'Read messages',
    'capSendMessages': 'Send messages',
    'capStorage': 'Extension storage',
    'capNetwork': 'Network paths',
    'riskShell': 'The extension replaces the entire main interface — everything you see is rendered through it.',
    'riskOutbound': 'Every message you send passes through this extension before it is encrypted and delivered.',
    'riskInbound': 'Every message you receive passes through this extension before it is shown.',
    'riskUiSlots': 'The extension\u2019s code appears inside the UI slots it declares.',
    'riskReadMessages': 'The extension can read your incoming messages.',
    'riskSendMessages': 'The extension can send messages as you.',
    'riskStorage': 'The extension can read and write its own persistent storage.',
    'riskNetwork': 'The declared network capability may change how your messages travel.',
    'confirmTitle': 'Enable Hyper extension',
    'confirmBody': 'Once enabled, the host will allow exactly the capabilities declared in this hyper.json. Confirm each item:',
    'confirmNote': 'This dialog only relays the manifest; enforcement happens on every host call, fail-closed.',
    'ack': 'I understand the risks above — enable this extension',
    'enable': 'Confirm enable',
    'cancel': 'Cancel',
}

for locale, path in FILES.items():
    with open(path, encoding='utf-8') as f:
        data = json.load(f, object_pairs_hook=collections.OrderedDict)
    data['hyperPerm'] = collections.OrderedDict(
        sorted((ZH if locale == 'zh-CN' else EN).items())
    )
    with open(path, 'w', encoding='utf-8') as f:
        json.dump(data, f, ensure_ascii=False, indent=2)
        f.write('\n')
    print(f'{locale}: hyperPerm namespace written to {path}')
