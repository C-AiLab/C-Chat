#!/usr/bin/env python3
"""z-ai vision acceptance review of the texture reassignment captures.

Frosted mode glassifies ONLY small floating elements (bubbles, inputs,
buttons); panels/cards are opaque in both modes and float by shadow.
"""
import json
import subprocess
import sys

IMGS = "/tmp/render"

CHECKS = {
    "tex-01-chat-frosted.png": (
        "聊天应用主界面截图（材质=磨砂模式）。设计规则：磨砂玻璃只用于悬浮在主页面上的小元素"
        "（消息气泡、输入框、按钮）；大面板/卡片一律纯色不透明；聊天区背景本身带有主题色光晕渐变"
        "（浅蓝/淡紫的径向光晕），这是主页面背景的预期设计，不是面板破损。请核对："
        "1) 右侧自己的蓝色消息气泡是否呈半透明玻璃感（比纯实心蓝更浅、隐约透出背景光晕，"
        "并带顶部高光边缘）；"
        "2) 左侧对方白色气泡是否呈浅色磨砂（允许较淡：细微的背景色调透入、高光边缘或细边框，"
        "只要不是明显实心色块即可）；"
        "3) 左侧好友侧栏和顶部搜索栏是否为纯色不透明实心面板；"
        "4) 底部消息输入框是否呈半透明（隐约透出背景光晕），发送按钮是否呈半透明浅蓝；"
        "5) 蓝色气泡上白色文字是否清晰可读；"
        "6) 有无布局破损、重叠、溢出或乱码。逐项给出 通过/不通过 及一句描述。"
    ),
    "tex-02-settings-frosted.png": (
        "同一应用的设置对话框截图（材质=磨砂模式）。设计规则：大卡片纯色不透明、靠投影悬浮，"
        "磨砂只给小元素。请核对：1) 对话框卡片是否纯色不透明（背后的界面内容不会透过卡片隐约可见），"
        "并带明显投影；2) 卡片外围的背景是否被整体压暗；3) 对话框内页签、开关、文字是否清晰正常；"
        "4) 有无布局破损或异常。逐项给出 通过/不通过 及一句描述。"
    ),
    "tex-03-chat-solid.png": (
        "同一聊天界面截图（材质=纯色模式）。设计规则：纯色模式下一切元素都不透明、零磨砂；"
        "但聊天区页面背景本身的主题色光晕渐变仍保留（这是主页面背景，非元素材质，属预期设计）。"
        "请核对：1) 右侧蓝色气泡与左侧白色气泡是否完全不透明实心；"
        "2) 底部输入框与发送按钮是否实心不透明；"
        "3) 侧栏/顶栏仍为纯色面板；"
        "4) 整体有无布局破损或异常。逐项给出 通过/不通过 及一句描述。"
    ),
    "tex-04-chat-dark.png": (
        "深色模式+磨砂材质的聊天界面截图。请核对：1) 右侧自己的蓝色气泡是否呈带透明感的玻璃蓝"
        "（顶部高光边缘、非完全不透明实心蓝），左侧对方气泡是否呈深色磨砂玻璃，浅色文字仍清晰可读；"
        "2) 侧栏与顶栏是否为纯色深色不透明面板；"
        "3) 深色下有无刺眼白块、文字不可读或其他异常。逐项给出 通过/不通过 及一句描述。"
    ),
    "v2-05-results.png": (
        "全局搜索结果下拉卡片截图。设计规则：下拉卡片属大卡片，应纯色不透明+投影悬浮。请核对："
        "1) 卡片是否纯色不透明（不透出卡片下方的内容）；2) 卡片是否有清晰投影（悬浮感）；"
        "3) 卡片内各节内容（好友/群组/聊天记录，插件节如有则一并）是否完整、关键词高亮是否正常；"
        "4) 有无溢出、重叠或乱码。逐项给出 通过/不通过 及一句描述。"
    ),
    "v2-11-plugin-settings.png": (
        "设置对话框（插件与扩展页）截图。请核对：1) 对话框卡片是否纯色不透明并带投影；"
        "2) 插件条目（回声插件等）是否完整可见；3) 有无明显空白区块、报错文本或布局破损。"
        "逐项给出 通过/不通过 及一句描述。"
    ),
    "v2-13-dark.png": (
        "深色模式下的搜索结果卡片截图。请核对：1) 顶部搜索栏与结果卡片是否为纯色深色不透明面板；"
        "2) 深色下文字与关键词高亮是否清晰；3) 有无异常白块或布局破损。"
        "逐项给出 通过/不通过 及一句描述。"
    ),
}


def main():
    only = sys.argv[1:] or list(CHECKS)
    for name in only:
        prompt = (
            "你是一名严格的 UI 验收测试员。只允许用中文短段/短列表回答核对结论，"
            "严禁输出任何 HTML/CSS/JS 代码或任何代码块。逐项给出 通过/不通过 及一句描述。\n"
            + CHECKS[name]
        )
        out = f"{IMGS}/r-tex-{name}.json"
        r = subprocess.run(
            ["z-ai", "vision", "-i", f"{IMGS}/{name}", "-p", prompt, "-o", out],
            capture_output=True, text=True, timeout=180,
        )
        try:
            data = json.load(open(out))
            content = data.get("content") or data.get("choices", [{}])[0].get("message", {}).get("content", "")
            print(f"===== {name} =====")
            print(content.strip()[:1200])
            print()
        except Exception as e:
            print(f"===== {name} ===== FAILED rc={r.returncode} {e}")
            print(r.stdout[-400:], r.stderr[-400:])


if __name__ == "__main__":
    main()
