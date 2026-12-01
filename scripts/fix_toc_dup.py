#!/usr/bin/env python3
"""Remove the duplicated first TOC entry while preserving the TOC field
structure.

The placeholder script puts the TOC field chars (begin + instrText +
separate) and a hyperlink entry for the first heading into ONE paragraph,
then also emits a plain-text entry for the same heading. Fix: delete that
paragraph, then re-inject the three field-control runs into the head of the
following plain-entry paragraph, so the field wraps all plain entries.
"""
import re
import zipfile
import shutil

path = "/home/z/my-project/download/C-Chat插件系统架构设计-v0.1.docx"
tmp = path + ".tmp"

zin = zipfile.ZipFile(path, "r")
doc_xml = zin.read("word/document.xml").decode("utf-8")

# Locate the paragraph that holds both the TOC field opening and the _Toc1 hyperlink.
para_pat = re.compile(
    r'<w:p>(?:(?!<w:p[ >]).)*?<w:instrText[^>]*>TOC [^<]*</w:instrText>(?:(?!</w:p>).)*?w:anchor="_Toc1"(?:(?!</w:p>).)*?</w:p>',
    re.S,
)
m = para_pat.search(doc_xml)
if not m:
    print("field+hyperlink paragraph NOT found — nothing to do")
    zin.close()
    raise SystemExit(0)

para = m.group(0)
# Sanity: it must contain begin, separate and the PAGEREF hyperlink.
for needle in ('w:fldCharType="begin"', 'w:fldCharType="separate"', "PAGEREF _Toc1"):
    assert needle in para, f"unexpected structure: missing {needle}"

# Extract the three field-control runs (begin / instrText TOC / separate).
runs = re.findall(r'<w:r>(?:(?!</w:r>).)*?(?:w:fldCharType="(?:begin|separate)"|>TOC [^<]*</w:instrText>)(?:(?!</w:r>).)*?</w:r>', para, re.S)
runs = [x for x in runs if ("fldChar" in x) or ("instrText" in x)]
assert len(runs) >= 3, f"expected >=3 field runs, got {len(runs)}"
field_head = "".join(runs)
# Drop the trailing hyperlink-only runs is implicit: runs only match fldChar/instrText.

# Delete the whole paragraph.
doc_xml = doc_xml[: m.start()] + doc_xml[m.end():]

# Inject field head into the NEXT paragraph (first plain entry) after its pPr.
next_para = re.compile(r'<w:p>(<w:pPr>(?:(?!</w:pPr>).)*?</w:pPr>)', re.S).search(doc_xml, m.start())
if not next_para:
    print("ERROR: next paragraph not found")
    zin.close()
    raise SystemExit(1)
inject_at = next_para.end(1)
doc_xml = doc_xml[:inject_at] + field_head + doc_xml[inject_at:]

# Strip any stray nested-PAGEREF run that may have been swept into field_head
# (the placeholder hyperlink carried an empty-result PAGEREF _Toc1 field).
doc_xml, n_pr = re.subn(
    r'<w:r>(?:(?!</w:r>).)*?PAGEREF _Toc\d+(?:(?!</w:r>).)*?</w:r>',
    "",
    doc_xml,
    flags=re.S,
)
print(f"stripped {n_pr} stray PAGEREF run(s)")
print("field runs preserved & re-injected; duplicate hyperlink entry removed")

with zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as zout:
    for item in zin.infolist():
        data = zin.read(item.filename)
        if item.filename == "word/document.xml":
            data = doc_xml.encode("utf-8")
        zout.writestr(item, data)
zin.close()
shutil.move(tmp, path)
print("done")
