//! Bridge for SSH keyboard-interactive authentication prompts (2FA, OTP).
//!
//! A session worker sends an `OutEvent::AuthPrompt` to the engine thread; the
//! pump calls the JS handler registered through `Ferry.onAuthPrompt`. The
//! worker waits on a oneshot channel that `Ferry.respondAuth` / `cancelAuth`
//! completes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use nsh_core::prelude::*;
use tokio::sync::oneshot;

thread_local! {
    static HANDLER: RefCell<Option<Callback<String>>> = RefCell::new(None);
}

static PENDING: OnceLock<Mutex<HashMap<u64, oneshot::Sender<Option<Vec<String>>>>>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn pending() -> &'static Mutex<HashMap<u64, oneshot::Sender<Option<Vec<String>>>>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn set_handler(listener: Callback<String>) {
    HANDLER.with(|h| *h.borrow_mut() = Some(listener));
}

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub fn register(id: u64) -> oneshot::Receiver<Option<Vec<String>>> {
    let (tx, rx) = oneshot::channel();
    if let Ok(mut map) = pending().lock() {
        map.insert(id, tx);
    }
    rx
}

pub fn finish(id: u64, responses: Option<Vec<String>>) {
    if let Ok(mut map) = pending().lock() {
        if let Some(tx) = map.remove(&id) {
            let _ = tx.send(responses);
        }
    }
}

/// Called on the engine thread by a session pump. Returns false when no JS
/// handler is registered; the pending waiter is cancelled in that case.
pub fn emit_prompt(payload: String) -> bool {
    let id = serde_json::from_str::<serde_json::Value>(&payload)
        .ok()
        .and_then(|v| v.get("id").and_then(|i| i.as_u64()));
    let delivered = HANDLER.with(|h| match h.borrow().as_ref() {
        Some(cb) => {
            cb.post(payload);
            true
        }
        None => false,
    });
    if !delivered {
        if let Some(id) = id {
            finish(id, None);
        }
    }
    delivered
}
