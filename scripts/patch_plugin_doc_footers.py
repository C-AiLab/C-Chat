#!/usr/bin/env python3
"""Post-process the plugin design docx per toc.md:
1. Map each section's footerReference -> footer file, patch PAGE instrText
   with the section's format switch (ROMAN for front matter, arabic for body).
2. Remove empty <w:pgNumType/> emitted for the cover section.
"""
import re
import sys
import zipfile
import shutil
import os

path = "/home/z/my-project/download/C-Chat插件系统架构设计-v0.1.docx"
tmp = path + ".tmp"

zin = zipfile.ZipFile(path, "r")
doc_xml = zin.read("word/document.xml").decode("utf-8")
rels_xml = zin.read("word/_rels/document.xml.rels").decode("utf-8")

# rel id -> footer target
rel_map = dict(re.findall(r'<Relationship[^>]*Id="([^"]+)"[^>]*Target="(footer\d+\.xml)"', rels_xml))
if not rel_map:  # attribute order may differ
    rel_map = {}
    for m in re.finditer(r"<Relationship\b[^>]*/>", rels_xml):
        tag = m.group(0)
        rid = re.search(r'Id="([^"]+)"', tag)
        tgt = re.search(r'Target="(footer\d+\.xml)"', tag)
        if rid and tgt:
            rel_map[rid.group(1)] = tgt.group(1)

# sectPr blocks in order; capture pgNumType fmt + footerReference ids
sects = re.findall(r"<w:sectPr\b.*?</w:sectPr>", doc_xml, re.S)
print(f"sections found: {len(sects)}")

footer_fmt = {}  # footer file -> "ROMAN" | "arabic"
for s in sects:
    fmt = None
    m = re.search(r'<w:pgNumType[^>]*w:fmt="([^"]+)"', s)
    if m:
        fmt = {"upperRoman": "ROMAN", "lowerRoman": "roman", "decimal": "arabic"}.get(m.group(1), None)
    for rid in re.findall(r'<w:footerReference[^>]*r:id="([^"]+)"', s):
        f = rel_map.get(rid)
        if f and fmt:
            footer_fmt[f] = fmt
            print(f"  {f} -> {fmt}")

# strip empty pgNumType (cover section)
new_doc_xml = doc_xml.replace("<w:pgNumType/>", "")

with zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as zout:
    for item in zin.infolist():
        data = zin.read(item.filename)
        if item.filename == "word/document.xml":
            data = new_doc_xml.encode("utf-8")
        elif item.filename.startswith("word/footer") and item.filename.endswith(".xml"):
            name = item.filename.split("/")[-1]
            fmt = footer_fmt.get(name)
            if fmt:
                xml = data.decode("utf-8")
                xml2 = re.sub(
                    r"(<w:instrText[^>]*>)\s*PAGE\s*(</w:instrText>)",
                    rf"\1 PAGE \\* {fmt} \\* MERGEFORMAT \2",
                    xml,
                )
                if xml2 != xml:
                    print(f"  patched {name}: PAGE -> PAGE \\* {fmt}")
                data = xml2.encode("utf-8")
        zout.writestr(item, data)
zin.close()
shutil.move(tmp, path)
print("done")
