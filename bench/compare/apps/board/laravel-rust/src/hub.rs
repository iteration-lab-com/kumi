//! Who is watching which board. One `tokio::sync::broadcast` channel per board that has
//! watchers: a change is sent once and every open event stream of that board receives it.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::broadcast;

/// Changes a watcher may fall behind by before it is told to load the board again.
const CAPACITY: usize = 64;

/// A service of the application's container: handlers take it as `Inject<Hub>`.
#[derive(Default)]
pub struct Hub {
    boards: Mutex<HashMap<i64, broadcast::Sender<Arc<str>>>>,
}

impl Hub {
    pub fn subscribe(&self, board: i64) -> broadcast::Receiver<Arc<str>> {
        let mut boards = self.boards.lock().unwrap_or_else(PoisonError::into_inner);

        boards.entry(board).or_insert_with(|| broadcast::channel(CAPACITY).0).subscribe()
    }

    /// Send a change to every watcher of the board. A board nobody watches any more is forgotten.
    pub fn publish(&self, board: i64, change: Arc<str>) {
        let mut boards = self.boards.lock().unwrap_or_else(PoisonError::into_inner);

        if boards.get(&board).is_some_and(|watchers| watchers.send(change).is_err()) {
            boards.remove(&board);
        }
    }
}
