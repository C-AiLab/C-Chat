// Desktop notifications for messages received while the window is not visible.
//
// The window is considered "visible" only when it is neither minimized nor
// unfocused. Full occlusion detection is not exposed by Tauri, so being
// unfocused/minimized is used as the trigger (per the product spec's fallback).
//
// Click-to-open: desktop notification clicks are not observable (the plugin's
// Actions API is mobile-only). Instead, the most recent chat that produced a
// notification while hidden is remembered; when the window next regains focus
// (which is what clicking the notification does on desktop) the app switches
// to that conversation.

import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from '@tauri-apps/plugin-notification';

let permission: boolean | null = null;

async function ensurePermission(): Promise<boolean> {
  if (permission !== null) return permission;
  try {
    let granted = await isPermissionGranted();
    if (!granted) {
      const result = await requestPermission();
      granted = result === 'granted';
    }
    permission = granted;
  } catch {
    permission = false;
  }
  return permission;
}

/** Whether the main window is currently minimized or unfocused. */
export async function windowHidden(): Promise<boolean> {
  try {
    const w = getCurrentWindow();
    const [minimized, focused] = await Promise.all([w.isMinimized(), w.isFocused()]);
    return minimized || !focused;
  } catch {
    // Fail safe: if we cannot tell, assume visible so we never spam.
    return false;
  }
}

/** Send a native notification (no-op if permission is unavailable). */
export async function notify(title: string, body: string): Promise<void> {
  try {
    if (!(await ensurePermission())) return;
    await sendNotification({ title, body });
  } catch {
    /* notifications are best-effort */
  }
}
