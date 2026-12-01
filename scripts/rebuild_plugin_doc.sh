#!/bin/bash
# One-shot rebuild + full post-processing chain for the plugin design doc.
set -e
DOC="/home/z/my-project/download/C-Chat插件系统架构设计-v0.1.docx"
DOCX_SCRIPTS=/home/z/my-project/skills/docx/scripts

cd /home/z/my-project/scripts
node plugin_doc_part2.js
python3 "$DOCX_SCRIPTS/add_toc_placeholders.py" "$DOC" --auto > /dev/null
python3 fix_toc_dup.py
python3 patch_plugin_doc_footers.py
python3 "$DOCX_SCRIPTS/postcheck.py" "$DOC" 2>&1 | tail -4
