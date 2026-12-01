#!/usr/bin/env python3
"""Resolve api.ts conflicts (5 blocks)."""
import sys

P = "/home/z/my-project/mwt/src/lib/api.ts"
src = open(P).read()

def resolve(old, new):
    global src
    if old not in src:
        sys.exit(f"pattern not found:\n{old[:120]}")
    src = src.replace(old, new)

# 1. drop master's NetworkStatus type; keep my telemetry interface
resolve("""<<<<<<< cb78aae
export type NetworkStatus = 'online' | 'reconnecting' | 'offline';
=======
""", "")

# 2. sendMessage with mentions (mine) + retryMessage (both lines) ;
#    drop master's getNetworkStatus (my line has getNetStatus -> get_net_status)
resolve("""<<<<<<< cb78aae
  sendMessage: (chatId: string, chatType: string, content: string) =>
    invoke<MessageRow>('send_message', { chatId, chatType, content }),
  retryMessage: (messageId: number) =>
    invoke<MessageRow>('retry_message', { messageId }),
  getNetworkStatus: () => invoke<NetworkStatus>('get_network_status'),
=======
  sendMessage: (chatId: string, chatType: string, content: string, mentions?: string[]) =>
    invoke<MessageRow>('send_message', { chatId, chatType, content, mentions }),
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""  sendMessage: (chatId: string, chatType: string, content: string, mentions?: string[]) =>
    invoke<MessageRow>('send_message', { chatId, chatType, content, mentions }),
  retryMessage: (messageId: number) =>
    invoke<MessageRow>('retry_message', { messageId }),""")

# 3. keep master's transfer retry/abort (hardening feature); getTransfers stays
#    deleted (P2-4 dead code: the backend command is gone too)
resolve("""<<<<<<< cb78aae
  retryFileTransfer: (transferId: string) =>
    invoke<TransferInfo>('retry_file_transfer', { transferId }),
  abortFileTransfer: (transferId: string) =>
    invoke<void>('abort_file_transfer', { transferId }),
  getTransfers: () => invoke<TransferInfo[]>('get_transfers'),
=======
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""  retryFileTransfer: (transferId: string) =>
    invoke<TransferInfo>('retry_file_transfer', { transferId }),
  abortFileTransfer: (transferId: string) =>
    invoke<void>('abort_file_transfer', { transferId }),""")

# 4. EVENTS: keep both privacyRejected (master) and netStatus (mine)
resolve("""<<<<<<< cb78aae
  privacyRejected: 'privacy-rejected',
=======
  netStatus: 'net-status',
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""  privacyRejected: 'privacy-rejected',
  netStatus: 'net-status',""")

# 5. EVENTS: keep my line's events; drop master's networkStatus alias
resolve("""<<<<<<< cb78aae
  networkStatus: 'network-status',
=======
  messageRecalled: 'message-recalled',
  accountSwitched: 'account-switched',
  lanPeerFound: 'lan-peer-found',
  lanPeerLost: 'lan-peer-lost',
  pluginRegistryChanged: 'plugin-registry-changed',
  pluginPermissionRequest: 'plugin-permission-request',
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""  messageRecalled: 'message-recalled',
  accountSwitched: 'account-switched',
  lanPeerFound: 'lan-peer-found',
  lanPeerLost: 'lan-peer-lost',
  pluginRegistryChanged: 'plugin-registry-changed',
  pluginPermissionRequest: 'plugin-permission-request',""")

lines = [l for l in src.split("\n") if not l.startswith(">>>>>>> baac8347")]
src = "\n".join(lines)
open(P, "w").write(src)

bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("api.ts markers left:", len(bad))
for probe in ["getNetStatus", "privacyRejected", "netStatus: 'net-status'",
              "retryMessage", "retryFileTransfer", "abortFileTransfer", "mentions"]:
    print(f"{probe}: {'OK' if probe in src else 'MISSING'}")
for gone in ["getTransfers", "NetworkStatus", "networkStatus", "getNetworkStatus"]:
    print(f"{gone} removed: {'OK' if gone not in src else 'STILL PRESENT'}")
