#!/bin/bash
# One-shot screenshot capture of the Login chevron in both states.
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
rm -f /tmp/render/login-*.png

agent-browser set viewport 900 700
agent-browser open http://localhost:5199/screenshot.html
agent-browser wait --text "你好"
agent-browser wait 500
agent-browser screenshot /tmp/render/login-collapsed.png

# Click the chevron (aria-label 选择账户) → expands, chevron rotates down
agent-browser find role button click --name "选择账户"
agent-browser wait 700
agent-browser screenshot /tmp/render/login-expanded.png

# Click away (scrim) → collapses back, chevron rotates up
agent-browser mouse move 450 120
agent-browser mouse down left
agent-browser mouse up left
agent-browser wait 700
agent-browser screenshot /tmp/render/login-recollapsed.png

agent-browser close
kill $VITE_PID 2>/dev/null
ls -la /tmp/render/
