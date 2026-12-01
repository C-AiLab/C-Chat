wit_bindgen::generate!({
    path: "wit",
    world: "plugin",
});

use crate::cc::plugin::host;
use serde_json::{json, Value};

struct Hello;

impl Guest for Hello {
    fn on_load(_ctx: String) -> Result<(), String> {
        Ok(())
    }

    fn handle_event(event: String) -> Result<Option<String>, String> {
        let ev: Value = serde_json::from_str(&event)
            .map_err(|e| format!("bad event json: {e}"))?;

        // 只回应别人的文本消息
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
        Ok(None)
    }
}

export!(Hello);
