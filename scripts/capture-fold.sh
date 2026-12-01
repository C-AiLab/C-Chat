#!/bin/bash
# One-shot capture of the message-folding UI in four states.
set -e
cd /home/z/my-project/c-chat

npx vite --port 5199 --strictPort > /tmp/vite.log 2>&1 &
VITE_PID=$!

for i in $(seq 1 30); do
  curl -s -o /dev/null http://localhost:5199/screenshot.html && break
  sleep 0.5
done

mkdir -p /tmp/render
rm -f /tmp/render/fold-*.png

agent-browser set viewport 960 760
agent-browser open http://localhost:5199/screenshot.html
agent-browser wait --text "已折叠"
agent-browser wait 500
# State 1: two fold bars among normal messages
agent-browser screenshot /tmp/render/fold-1-bars.png

# State 2: expand the first folded run in place (bar reads 收起)
agent-browser find text "已折叠 3 条消息，点击展开" click
agent-browser wait 500
agent-browser screenshot /tmp/render/fold-2-expanded.png

# Collapse again, then enter multi-select from the header
agent-browser find text "收起" click
agent-browser wait 400
agent-browser find text "多选" click
agent-browser wait 400
agent-browser screenshot /tmp/render/fold-3-selectmode.png

# Select two messages then press the fold action
agent-browser find text "早上好！" click
agent-browser find text "上午十点，别迟到" click
agent-browser wait 200
agent-browser screenshot /tmp/render/fold-3-selected.png
agent-browser find text "折叠选中" click
agent-browser wait 600
agent-browser screenshot /tmp/render/fold-4-folded.png

agent-browser close
kill $VITE_PID 2>/dev/null
ls -la /tmp/render/
