#!/bin/bash
# One-shot capture of the theme-color + texture feature across key states.
# Vite and the browser must live inside this single call because the
# sandbox reaps background processes when the shell call ends.
set -e
cd /home/z/my-project/c-chat

npx vite --port 5199 --strictPort > /tmp/vite.log 2>&1 &
VITE_PID=$!

for i in $(seq 1 30); do
  curl -s -o /dev/null http://localhost:5199/screenshot.html && break
  sleep 0.5
done

mkdir -p /tmp/render
rm -f /tmp/render/theme-*.png

agent-browser set viewport 960 760
agent-browser open http://localhost:5199/screenshot.html
# The browser profile persists between runs: drop stale prefs so every run
# starts from the defaults (light + blue + frosted).
agent-browser eval "localStorage.clear(); location.reload()"
agent-browser wait --text "你好"
agent-browser wait 400
# 1. Login page — default blue + frosted (translucent dropdown comes later)
agent-browser screenshot /tmp/render/theme-1-login-blue-frosted.png

# Log in (any password passes in the mock)
agent-browser find placeholder "在此输入密码" fill "123456"
agent-browser find text "登录" click
agent-browser wait --text "好友"
agent-browser wait 400
# Open Alice chat so the message area is populated
agent-browser find text "Alice" click
agent-browser wait --text "看到了"
agent-browser wait 400
# 2. Main — blue frosted sidebar over the ambient wash
agent-browser screenshot /tmp/render/theme-2-main-blue-frosted.png

# Open settings and scroll to the Appearance block
agent-browser find text "⚙️" click
agent-browser wait --text "外观"
agent-browser wait 400
# 3. Settings modal — swatches + texture preview cards
agent-browser screenshot /tmp/render/theme-3-settings-appearance.png

# 4. Switch to purple (aria-label 紫色) — whole app recolors live
agent-browser find role button click --name "紫色"
agent-browser wait 500
agent-browser screenshot /tmp/render/theme-4-purple.png

# Close settings, capture the recolored main UI
agent-browser find role button click --name "关闭"
agent-browser wait 500
agent-browser screenshot /tmp/render/theme-5-main-purple-frosted.png

# 6. Gray theme + solid texture, then dark mode on top of it
agent-browser find text "⚙️" click
agent-browser wait --text "外观"
agent-browser wait 300
agent-browser find role button click --name "灰色"
agent-browser wait 300
agent-browser find text "纯色" click
agent-browser wait 500
agent-browser screenshot /tmp/render/theme-6-gray-solid-light.png

# Dark mode toggle (外观 block is above 通知显示消息内容)
agent-browser find role button click --name "深色模式"
agent-browser wait 500
agent-browser screenshot /tmp/render/theme-7-gray-solid-dark.png

agent-browser find role button click --name "关闭"
agent-browser wait 400
# 8. Reload — theme/texture/dark prefs must survive (stored in localStorage);
#    the mock backend has no session, so log in again first.
agent-browser reload
agent-browser wait --text "你好"
agent-browser find placeholder "在此输入密码" fill "123456"
agent-browser find text "登录" click
agent-browser wait --text "好友"
agent-browser find text "Alice" click
agent-browser wait --text "看到了"
agent-browser wait 400
agent-browser screenshot /tmp/render/theme-8-persist-after-reload.png

agent-browser close
kill $VITE_PID 2>/dev/null
ls -la /tmp/render/
