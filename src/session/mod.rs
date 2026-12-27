//! Session registry, concurrency limits and lifecycle tracking.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use dashmap::DashMap;
use tokio_util::sync::CancellationToken;

pub const MAX_GLOBAL_SESSIONS: usize = 12;
pub const MAX_SESSIONS_PER_USER: usize = 6;

#[derive(Debug)]
pub struct SessionState {
    pub id: String,
    pub user_id: u32,
    pub cancel: CancellationToken,
    pub created_at: Instant,
    pub last_activity: Instant,
}

impl SessionState {
    pub fn touch(&mut self) {
        self.last_activity = Instant::now();
    }
}

#[derive(Debug, Default)]
pub struct SessionManager {
    sessions: DashMap<String, SessionState>,
    next_id: AtomicU64,
}

impl SessionManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    pub fn count_for_user(&self, user_id: u32) -> usize {
        self.sessions
            .iter()
            .filter(|entry| entry.value().user_id == user_id)
            .count()
    }

    /// Register a new session if global and per-user limits allow it.
    pub fn register(&self, user_id: u32) -> Option<SessionState> {
        if self.len() >= MAX_GLOBAL_SESSIONS
            || self.count_for_user(user_id) >= MAX_SESSIONS_PER_USER
        {
            return None;
        }
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let id = format!("s-{nanos:016x}-{seq:x}");
        let state = SessionState {
            id: id.clone(),
            user_id,
            cancel: CancellationToken::new(),
            created_at: now,
            last_activity: now,
        };
        self.sessions.insert(
            id,
            SessionState {
                id: state.id.clone(),
                user_id: state.user_id,
                cancel: state.cancel.clone(),
                created_at: state.created_at,
                last_activity: state.last_activity,
            },
        );
        Some(state)
    }

    pub fn remove(&self, id: &str) -> Option<SessionState> {
        self.sessions.remove(id).map(|(_, state)| state)
    }

    pub fn cancel_all(&self) {
        for entry in self.sessions.iter() {
            entry.value().cancel.cancel();
        }
    }
}
