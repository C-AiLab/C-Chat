#!/usr/bin/env python3
"""Resolve conflicts in small files: events.rs (1 block)."""
import sys

P = "/home/z/my-project/mwt/src-tauri/src/events.rs"
src = open(P).read()

OLD = """<<<<<<< cb78aae
/// Real transport connectivity pushed from the network loop:
/// payload is the string "online" | "reconnecting" | "offline".
pub const NETWORK_STATUS: &str = "network-status";
=======
/// A message was recalled"""
NEW = """/// A peer refused our connection because its privacy mode forbids relayed
/// traffic. The payload is the peer id (string).
pub const PRIVACY_REJECTED: &str = "privacy-rejected";
/// A message was recalled"""

if OLD not in src:
    sys.exit("events.rs: pattern not found")
src = src.replace(OLD, NEW)
# drop the orphan >>>>>>> marker line the pattern above leaves behind
lines = [l for l in src.split("\n") if not l.startswith(">>>>>>> baac8347")]
src = "\n".join(lines)
open(P, "w").write(src)

bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("events.rs markers left:", len(bad))
for probe in ["PRIVACY_REJECTED", "NET_STATUS", "delivery_state"]:
    print(probe, "present:", probe in src)
print("NETWORK_STATUS left:", "NETWORK_STATUS" in src)
