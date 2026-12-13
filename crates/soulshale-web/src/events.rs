//! The server's status events for the page: each one a JSON object (`{"event": "<name>", …}`)
//! handed to the host (`soulshale_web.event`), which passes it to the runtime's `onEvent`. The
//! page shows progress, the address and the players from them instead of reading the log.

use std::sync::Arc;

use serde_json::{Value, json};
use soulshale_server::{EventSink, ServerEvent};

/// The callback the server sends its events to.
pub(crate) fn sink() -> EventSink {
    Arc::new(|event: &ServerEvent| {
        if let Some(value) = encode(event) {
            send(&value);
        }
    })
}

/// `stopped{code}`: the server ended (also after a failed start), sent by the shell itself.
pub(crate) fn stopped(code: u8) {
    send(&json!({"event": "stopped", "code": code}));
}

fn send(value: &Value) {
    soulshale_platform::embed::host_event(&value.to_string());
}

/// The JSON of `event`; `None` for events the page does not know yet.
fn encode(event: &ServerEvent) -> Option<Value> {
    Some(match event {
        ServerEvent::Starting { step, percent } => {
            json!({"event": "starting", "step": step, "percent": percent})
        }
        ServerEvent::Ready => json!({"event": "ready"}),
        ServerEvent::Tunnel {
            state,
            address,
            message,
        } => json!({
            "event": "tunnel",
            "state": state.name(),
            "address": address,
            "message": message,
        }),
        ServerEvent::Captcha { url } => json!({"event": "captcha", "url": url}),
        ServerEvent::Players { online, max, names } => {
            json!({"event": "players", "online": online, "max": max, "names": names})
        }
        ServerEvent::Saved {
            generation,
            flushed,
        } => json!({"event": "saved", "generation": generation, "flushed": flushed}),
        ServerEvent::Stopping => json!({"event": "stopping"}),
        ServerEvent::StorageFull { unwritten, message } => {
            json!({"event": "storage-full", "unwritten": unwritten, "message": message})
        }
        ServerEvent::StorageRecovered => json!({"event": "storage-ok"}),
        _ => return None,
    })
}
