//! Diagnostics: structured logging and a bounded in-memory event ring.
//!
//! Never log keystrokes, passwords, private keys or terminal output.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde::Serialize;

const DEFAULT_CAPACITY: usize = 200;

#[derive(Debug, Clone, Serialize)]
pub struct DiagEvent {
    pub uid: Option<u32>,
    pub session_id: Option<String>,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct EventLog {
    events: Mutex<VecDeque<DiagEvent>>,
}

impl EventLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, event: DiagEvent) {
        if let Ok(mut events) = self.events.lock() {
            if events.len() >= DEFAULT_CAPACITY {
                events.pop_front();
            }
            events.push_back(event);
        }
    }

    pub fn recent(&self) -> Vec<DiagEvent> {
        self.events
            .lock()
            .map(|events| events.iter().cloned().collect())
            .unwrap_or_default()
    }
}

pub fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}
