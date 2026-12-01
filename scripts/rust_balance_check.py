#!/usr/bin/env python3
"""Rust-aware delimiter balance scanner.

Handles: // line comments, /* */ block comments (nested), normal and byte
strings with escapes, char literals, raw strings (r/br + any number of #).
A file is BALANCED when the running depth of {} () [] returns to 0 at EOF
and never goes negative. Delimiters inside comments/strings are ignored.
"""
import sys


def scan(path: str) -> bool:
    s = open(path, encoding="utf-8").read()
    i, n = 0, len(s)
    depth = {"(": 0, "[": 0, "{": 0}
    pairs = {")": "(", "]": "[", "}": "{"}
    line = 1
    problems = []
    while i < n:
        c = s[i]
        if c == "\n":
            line += 1
            i += 1
            continue
        # line comment
        if c == "/" and i + 1 < n and s[i + 1] == "/":
            while i < n and s[i] != "\n":
                i += 1
            continue
        # block comment (nested)
        if c == "/" and i + 1 < n and s[i + 1] == "*":
            level = 1
            i += 2
            while i < n and level:
                if s.startswith("/*", i):
                    level += 1
                    i += 2
                elif s.startswith("*/", i):
                    level -= 1
                    i += 2
                else:
                    if s[i] == "\n":
                        line += 1
                    i += 1
            continue
        # raw strings: r#..#  / br#..# / r"".."" with N hashes
        if c in ("r", "b") and i + 1 < n:
            prefix = ""
            j = i
            while j < n and s[j] in ("r", "b"):
                prefix += s[j]
                j += 1
            if prefix in ("r", "br", "b") and j < n and s[j] == '"':
                if prefix == "b":  # plain byte string
                    i = j + 1
                    while i < n:
                        if s[i] == "\\":
                            i += 2
                            continue
                        if s[i] == '"':
                            i += 1
                            break
                        if s[i] == "\n":
                            line += 1
                        i += 1
                    continue
                j += 1  # past opening quote
                hashes = 0
                while j < n and s[j] == "#":  # not typical, quotes come first
                    break
                # raw string is r"..." or r#"..."#; hashes AFTER quote
                hashes = 0
                k = j
                while k < n and s[k] == "#":
                    hashes += 1
                    k += 1
                close = '"' + "#" * hashes
                end = s.find(close, k)
                if end == -1:
                    problems.append(f"line {line}: unterminated raw string")
                    break
                seg = s[k:end]
                line += seg.count("\n")
                i = end + len(close)
                continue
        # normal string
        if c == '"':
            i += 1
            while i < n:
                if s[i] == "\\":
                    i += 2
                    continue
                if s[i] == '"':
                    i += 1
                    break
                if s[i] == "\n":
                    line += 1  # Rust string literals may span lines
                i += 1
            continue
        # char literal (also skips lifetimes safely: 'a has no pair)
        if c == "'":
            if i + 1 < n and s[i + 1] == "\\":
                i += 4  # '\n' '\0' etc.
                continue
            if i + 2 < n and s[i + 2] == "'":
                i += 3  # 'x' '(' etc.
                continue
            i += 1  # lifetime: skip just the quote
            continue
        if c in depth:
            depth[c] += 1
            i += 1
            continue
        if c in pairs:
            depth[pairs[c]] -= 1
            if depth[pairs[c]] < 0:
                problems.append(f"line {line}: negative depth for {pairs[c]}")
            i += 1
            continue
        i += 1
    if any(depth.values()):
        problems.append(f"EOF: unbalanced {depth}")
    if problems:
        print(f"{path}: FAIL — " + "; ".join(problems))
        return False
    print(f"{path}: balanced ({{}} [] () all return to 0, never negative)")
    return True


if __name__ == "__main__":
    ok = all(scan(p) for p in sys.argv[1:])
    sys.exit(0 if ok else 1)
