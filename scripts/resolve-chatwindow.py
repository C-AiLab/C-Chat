#!/usr/bin/env python3
"""Resolve ChatWindow.tsx: 12 blocks -> my structure + master's file
retry/cancel + delivery-state status; drop deep-link invite rendering."""
import sys

P = "/home/z/my-project/mwt/src/components/ChatWindow.tsx"
lines = open(P).read().split("\n")

def find_blocks():
    out, n = [], 0
    while n < len(lines):
        if lines[n].startswith("<<<<<<<"):
            m = n + 1
            while not lines[m].startswith("======="):
                m += 1
            q = m + 1
            while not lines[q].startswith(">>>>>>>"):
                q += 1
            out.append((n, m, q))
            n = q + 1
        else:
            n += 1
    return out

def take(idx, which):
    """Replace block idx with ours(0)/theirs(1)/custom list."""
    i, m, q = find_blocks()[idx]
    content = lines[i+1:m] if which == 0 else lines[m+1:q]
    lines[i:q+1] = content

def take_both(idx, head=0):
    """ours followed by theirs (or theirs followed by ours when head=1)."""
    i, m, q = find_blocks()[idx]
    if head == 0:
        content = lines[i+1:m] + lines[m+1:q]
    else:
        content = lines[m+1:q] + lines[i+1:m]
    lines[i:q+1] = content

assert len(find_blocks()) == 12, [b[0]+1 for b in find_blocks()]

# --- 0. stray master imports (deep-link invite + clipboard plugin) ----------
lines = [l for l in lines if not l.startswith("import { writeText } from '@tauri-apps/plugin-clipboard-manager';")]
lines = [l for l in lines if not l.startswith("import { extractInviteLinks } from '../lib/invite';")]
lines = [l for l in lines if not l.startswith("import InviteCard from './InviteCard';")]

# --- 1. imports: mine -------------------------------------------------------
take(0, 1)
# --- 2. ListItem/RECALL/fold helpers: mine ----------------------------------
take(0, 1)
# --- 3+4. MessageBubble props: merged --------------------------------------
MERGED_PROPS = """    onOpenImage,
    onCopyText,
    devMode,
    onOpenTelemetry,
    onRetryMessage,
    onRetryFile,
    onCancelFile,""".split("\n")
i, m, q = find_blocks()[0]
lines[i:q+1] = MERGED_PROPS
MERGED_TYPES = """    onOpenImage: (m: MessageRow) => void;
    /** Shared copy handler (hover bar + right-click menu use the same one). */
    onCopyText: (m: MessageRow) => void;
    devMode: boolean;
    onOpenTelemetry: (m: MessageRow) => void;
    /** Retry a failed text delivery (server-side pending->failed path). */
    onRetryMessage: (m: MessageRow) => void;
    /** Retry a failed outbound file transfer from the bubble. */
    onRetryFile: (m: MessageRow) => void;
    /** Cancel an in-flight outbound file transfer from the bubble. */
    onCancelFile: (m: MessageRow) => void;""".split("\n")
i, m, q = find_blocks()[0]
lines[i:q+1] = MERGED_TYPES
# --- 5. group class first: mine ---------------------------------------------
take(0, 1)
# --- 6. mention text render: mine -------------------------------------------
take(0, 1)

# --- 7. badge + hover bar: my structure + master's transfer actions ---------
BUBBLE = """            </>
          )}
          {badge && (
            <div
              className={`text-[11px] mt-1 font-medium flex items-center gap-2 ${
                own
                  ? badge === 'badgeFailed'
                    ? 'text-red-200'
                    : 'text-white/70'
                  : 'text-amber-500'
              }`}
            >
              <span>{t(`files.${badge}`)}</span>
              {own && fileInFlight && (
                <button
                  className="underline hover:no-underline"
                  onClick={(e) => {
                    e.stopPropagation();
                    onCancelFile(msg);
                  }}
                >
                  {t('files.cancel')}
                </button>
              )}
              {own && fileFailed && (
                <button
                  className={own ? 'text-red-200 underline hover:no-underline' : 'underline'}
                  onClick={(e) => {
                    e.stopPropagation();
                    onRetryFile(msg);
                  }}
                >
                  {t('files.retry')}
                </button>
              )}
            </div>
          )}
        </div>
        {/* Hover action bar — uniformly right-aligned under the bubble
            (self-end) no matter which side the bubble sits on:
            [time + status] [⧉ copy] [ℹ telemetry, dev mode only].
            opacity keeps the row's space reserved so nothing shifts on hover. */}
        <div
          className="flex select-none items-center gap-1 self-end pr-1 text-[11px]
                     text-text-secondary opacity-0 transition-opacity duration-150
                     group-hover:opacity-100"
        >
          {formatTime(msg.timestamp, t)}
          {own && delivery === 'failed' && (
            <button
              className="text-red-500 font-bold leading-none px-0.5 hover:text-red-600"
              title={t('files.retry')}
              onClick={(e) => {
                e.stopPropagation();
                if (msg.transfer_id) onRetryFile(msg);
                else onRetryMessage(msg);
              }}
            >
              !
            </button>
          )}
          {own && delivery !== 'failed' && (
            <span className={delivery === 'sent' ? '' : 'opacity-60'}>
              {delivery === 'sent' ? '✓' : '⏳'}
            </span>
          )}""".split("\n")
i, m, q = find_blocks()[0]
lines[i:q+1] = BUBBLE

# --- 8. failed send catch: mine ---------------------------------------------
take(0, 1)
# --- 9. handlers: mine (openImage/copyMsgText) + master retry/cancel ---------
HANDLERS = """  // Fullscreen preview: shows the original via the backend's read_image_data
  // (falls back to the embedded thumbnail when the file isn't local).
  const openImage = (m: MessageRow) => setLightbox(m);

  // Shared bubble-text copy (hover bar + right-click menu both land here;
  // feedback toast mirrors the settings copy button).
  const copyMsgText = async (m: MessageRow) => {
    try {
      await navigator.clipboard.writeText(m.content ?? '');
      showToast(t('common.copied'), 'ok');
    } catch {
      /* clipboard unavailable — ignore */
    }
  };

  const retryMessage = async (m: MessageRow) => {
    try {
      await api.retryMessage(m.id);
    } catch (e) {
      showToast(sendErrorText(e), 'err');
    }
  };

  const retryFile = async (m: MessageRow) => {
    if (!m.transfer_id) return;
    try {
      await api.retryFileTransfer(m.transfer_id);
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const cancelFile = async (m: MessageRow) => {
    if (!m.transfer_id) return;
    try {
      await api.abortFileTransfer(m.transfer_id);
      showToast(t('files.cancelled'), 'ok', 2000);
    } catch (e) {
      showToast(String(e), 'err');""".split("\n")
i, m, q = find_blocks()[0]
lines[i:q+1] = HANDLERS
# the common `}` + `};` closing after the block stays — retryMessage needed a
# closing `};` while cancelFile's `};` is the common tail: our replacement ends
# mid-function (catch arm open), matching the common tail `    }\n  };`.

# --- 10. ctx items: my copy entry + master's file cancel/retry --------------
CTX = """    // PC muscle memory (P2-5): right-click copy for plain-text bubbles.
    // Image/file rows hide the entry — there is no text payload to copy
    // (the file actions below cover them).
    if (m.content_type === 'text') {
      items.push({
        label: t('common.copy'),
        action: () => {
          void copyMsgText(m);
        },
      });
    }
    if (m.sender_peer_id === profile?.peer_id && m.transfer_id) {
      const inFlight =
        m.file_status === 'waiting' ||
        m.file_status === 'pending' ||
        m.file_status === 'accepted' ||
        m.file_status === 'active';
      const failed =
        m.file_status === 'failed' ||
        m.file_status === 'timeout' ||
        m.file_status === 'declined' ||
        m.file_status === 'cancelled';
      if (inFlight) items.push({ label: t('files.cancel'), action: () => cancelFile(m), danger: true });
      if (failed) items.push({ label: t('files.retry'), action: () => retryFile(m) });""".split("\n")
i, m, q = find_blocks()[0]
lines[i:q+1] = CTX

# --- 11. selection wrapper: mine --------------------------------------------
take(0, 1)
# --- 12. composer: mine -----------------------------------------------------
take(0, 1)

assert len(find_blocks()) == 0, [b[0]+1 for b in find_blocks()]
src = "\n".join(lines)

# --- cleanup: invite-link helpers inside MessageBubble ----------------------
src = src.replace("  const invites = isText ? extractInviteLinks(msg.content) : [];\n", "")
import re
src = re.sub(r"\n *const onlyInvite = invites\.length === 1 && msg\.content\.trim\(\) === invites\[0\]\.raw;\n", "\n", src)

# --- bubble(): add master's retry/cancel props -------------------------------
src = src.replace("""      onOpenTelemetry={setTelemetryMsg}
      receiptCount={""",
"""      onOpenTelemetry={setTelemetryMsg}
      onRetryMessage={retryMessage}
      onRetryFile={retryFile}
      onCancelFile={cancelFile}
      receiptCount={""")

open(P, "w").write(src)

bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("ChatWindow markers left:", len(bad))
for probe in ["onRetryFile", "onCancelFile", "delivery === 'failed'", "fileInFlight",
              "retryFileTransfer", "abortFileTransfer", "renderMentionText", "toggleSel",
              "onOpenTelemetry", "copyMsgText"]:
    print(probe, ":", src.count(probe))
for gone in ["InviteCard", "extractInviteLinks", "writeText", "onlyInvite", "onCopy="]:
    print(gone, "removed:", gone not in src)
print("isText refs:", src.count("isText"))
