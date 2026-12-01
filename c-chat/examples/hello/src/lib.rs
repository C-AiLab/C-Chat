//! cc.example.hello — the smallest complete C-Chat plugin.
//!
//! Behavior: when someone else sends a *text* message in any chat this
//! plugin is subscribed to, it replies with a one-row card. That is the
//! whole plugin — everything else is ignored. It is the teaching twin of
//! `plugins/cc-sample-echo` (same contract, minimal surface).
//!
//! Things this example deliberately does NOT use, to stay minimal:
//!   * `storage` (KV store) — the echo sample shows it;
//!   * `on_action` button handling — see the echo sample;
//!   * `render:custom_message` — NOT needed for cards: rendering is
//!     driven by the `plugin:` content_type prefix the host stamps on
//!     every send, not by that permission (see docs/plugin-dev/04-host-api.md).

wit_bindgen::generate!({
    path: "wit",
    world: "plugin",
});

use crate::cc::plugin::host;
use serde_json::{json, Value};

struct Hello;

impl Guest for Hello {
    fn on_load(_ctx: String) -> Result<(), String> {
        // Nothing to prepare. The ctx JSON shape is documented in the WIT:
        // {"plugin_id":"...","host_version":"..."} — we don't need it here.
        Ok(())
    }

    fn handle_event(event: String) -> Result<Option<String>, String> {
        // All cross-boundary data is JSON-in-string (see wit/plugin.wit).
        let ev: Value = serde_json::from_str(&event)
            .map_err(|e| format!("bad event json: {e}"))?;

        // Only react to new TEXT messages from other people.
        if ev.get("kind").and_then(Value::as_str) != Some("message:new") {
            return Ok(None);
        }
        if ev.get("from_self").and_then(Value::as_bool).unwrap_or(false) {
            return Ok(None);
        }
        if ev.get("content_type").and_then(Value::as_str) != Some("text") {
            return Ok(None);
        }
        let chat_id = ev.get("chat_id").and_then(Value::as_str).unwrap_or("");
        let chat_type = ev.get("chat_type").and_then(Value::as_str).unwrap_or("direct");
        let content = ev.get("content").and_then(Value::as_str).unwrap_or("");
        if chat_id.is_empty() {
            return Ok(None);
        }

        // A card directive: title + rows, `text`/`button` rows only.
        // The type MUST be declared in plugin.json message_types, or the
        // host rejects the send with "unknown_type".
        let payload = json!({
            "type": "cc.example.hello/card",
            "content": {
                "card": {
                    "title": "Hello",
                    "rows": [
                        { "type": "text", "text": format!("你好！收到：{content}") }
                    ]
                }
            }
        });
        host::send_message(chat_id, chat_type, &payload.to_string()).map(|_| ())?;
        Ok(None)
    }

    fn on_action(_action: String) -> Result<Option<String>, String> {
        // No interactive buttons in this example; a card button tap would
        // arrive here as {"id":"...","data":{...},"chat_id","chat_type"}.
        Ok(None)
    }
}

export!(Hello);
