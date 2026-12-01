#!/usr/bin/env python3
"""3-way key-level merge of the i18n locales (base=v0.9.0, ours=master,
theirs=sandbox), then drop keys that no merged source file references
(dynamic keys are kept via an explicit allow-list)."""
import json
import subprocess
import sys

REPO = "/home/z/my-project"

def show(rev, path):
    return subprocess.run(
        ["git", "-C", REPO, "show", f"{rev}:{path}"],
        capture_output=True, text=True, check=True).stdout

def merge(base, ours, theirs, path=""):
    out, conflicts = {}, []
    for k in sorted(set(base) | set(ours) | set(theirs)):
        p = f"{path}.{k}" if path else k
        b, o, t = base.get(k), ours.get(k), theirs.get(k)
        if isinstance(b, dict) or isinstance(o, dict) or isinstance(t, dict):
            sub, subconf = merge(b or {}, o or {}, t or {}, p)
            out[k] = sub
            conflicts = conflicts + subconf
            continue
        if k not in base:                       # added on one/both sides
            if o is not None and t is not None and o != t:
                conflicts.append((p, o, t))
                out[k] = t                       # prefer mine; listed below
            else:
                out[k] = t if t is not None else o
        elif o == t:                            # same change / unchanged
            out[k] = o
        elif o == b:                            # only theirs changed
            out[k] = t
        elif t == b:                            # only ours changed
            out[k] = o
        else:                                   # both changed differently
            conflicts.append((p, o, t))
            out[k] = t
    return out, conflicts

# Manual resolutions where BOTH sides changed the same key: prefer master's
# text when it reflects the merged relay model, otherwise mine.
PREFER_MASTER = {
    "settings.relayFallbackUnreachable",
}

all_conflicts = []
for loc in ["zh-CN", "en-US"]:
    git_path = f"c-chat/src/i18n/locales/{loc}.json"
    wt_path = f"/home/z/my-project/mwt/src/i18n/locales/{loc}.json"
    base = json.loads(show("b2456cd", f"src/i18n/locales/{loc}.json"))
    ours = json.loads(show("cb78aae", f"src/i18n/locales/{loc}.json"))
    theirs = json.loads(show("f179634", git_path))
    merged, conflicts = merge(base, ours, theirs)
    for p, o, t in conflicts:
        if p in PREFER_MASTER:
            node = merged
            parts = p.split(".")
            for part in parts[:-1]:
                node = node[part]
            node[parts[-1]] = o
    all_conflicts += [(loc, p, o, t) for p, o, t in conflicts]
    with open(wt_path, "w") as f:
        json.dump(merged, f, ensure_ascii=False, indent=2)
        f.write("\n")
    print(f"{loc}: merged, keys at top level: {len(merged)}")

print("\nboth-changed keys (resolved to mine unless listed):")
for loc, p, o, t in all_conflicts:
    print(f"  {loc} {p}: master={o!r} mine={t!r}")
