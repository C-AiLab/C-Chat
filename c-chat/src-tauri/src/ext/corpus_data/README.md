# Vendored attack corpora

These lists are copied from public security projects and trimmed. They are
data, not code: the tests in `src/ext/corpus_published.rs` run every line
through the host's real surfaces.

| File | Source | License | Trim |
|---|---|---|---|
| `traversal.txt` | [`danielmiessler/SecLists`](https://github.com/danielmiessler/SecLists) — `Fuzzing/LFI/LFI-Jhaddix.txt`, `Fuzzing/LFI/LFI-linux-and-windows_by-1N3@CrowdShield.txt`, `Fuzzing/doble-uri-hex.txt` (via the Gitee mirror `gitee.com/mirrors/SecLists`) | MIT | first 400 unique non-comment lines, CRLF stripped |
| `naughty.txt` | same repo — `Fuzzing/big-list-of-naughty-strings.txt` | MIT | first 495 unique non-comment lines |

Trim rules: dedupe, drop blank and `#` comment lines, keep order, cap at the
size above so the repository stays small. Nothing is reworded — a corpus that
has been "cleaned up" stops being the corpus other people use.

To refresh: clone SecLists, rerun the same trim, and keep the row above honest
about which files and how many lines were taken.
