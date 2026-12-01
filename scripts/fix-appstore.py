#!/usr/bin/env python3
"""appStore.ts final fix (line-based): blocks 1/2 keep mine (drop master's
networkStatus field/state), block 3 keeps BOTH listeners, remove master's
standalone NETWORK_STATUS listener and orphan markers."""
import sys

P = "/home/z/my-project/mwt/src/stores/appStore.ts"
lines = open(P).read().split("\n")

# Block1 (interface): drop ours (doc + networkStatus field) -> keep theirs
i = next(n for n, l in enumerate(lines) if l.startswith("<<<<<<<"))
assert "networkStatus: NetworkStatus;" in lines[i + 2], lines[i + 1:i + 3]
assert lines[i + 3].startswith("======="), lines[i + 3]
del lines[i:i + 4]

# Block2 (state): drop ours (networkStatus initial state) -> keep theirs
i = next(n for n, l in enumerate(lines) if l.startswith("<<<<<<<"))
assert "networkStatus: 'reconnecting'" in lines[i + 1], lines[i + 1]
assert lines[i + 2].startswith("======="), lines[i + 2]
del lines[i:i + 3]

# Block3 (listeners): ours (privacy toast, unclosed) + close + blank, then theirs
i = next(n for n, l in enumerate(lines) if l.startswith("<<<<<<<"))
assert "privacyRejected" in lines[i + 1] + lines[i + 2], lines[i + 1:i + 3]
assert lines[i + 3].startswith("======="), lines[i + 3]
lines[i:i + 4] = [lines[i + 1], lines[i + 2], "  });", ""]

# Master's standalone NETWORK_STATUS listener block
i = next(n for n, l in enumerate(lines) if "EVENTS.networkStatus" in l)
assert lines[i].strip().startswith("listenEvent<NetworkStatus>"), lines[i]
assert "networkStatus: status" in lines[i + 1], lines[i + 1]
assert lines[i + 2].strip() == "});", lines[i + 2]
end = i + 3
if lines[end].strip() == "":
    end += 1
del lines[i:end]

# Orphan >>>>>>> markers
lines = [l for l in lines if not l.startswith(">>>>>>> baac8347")]

src = "\n".join(lines)
open(P, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("appStore markers left:", len(bad))
print("networkStatus refs:",
      [l.strip() for l in src.split("\n") if "networkStatus" in l] or "none")
print("privacyRejected listener:", "EVENTS.privacyRejected" in src)
print("netStatus listener:", "EVENTS.netStatus" in src)
print("mutedChats:", "mutedChats" in src, "| switching:", "switching: boolean" in src)
