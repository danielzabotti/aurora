pub mod antigravity;
pub mod claude;
pub mod gemini;

use crate::state::AuroraStore;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub fn start_watchers(
    store: Arc<Mutex<AuroraStore>>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
    shutdown: Arc<AtomicBool>,
) {
    antigravity::start_watcher(
        Arc::clone(&store),
        Arc::clone(&wakeup),
        Arc::clone(&shutdown),
    );
    claude::start_watcher(store, wakeup, shutdown);
}
