//! What the AIs working on a reply are doing right now, so the app can show it.

use std::{future::Future, sync::Arc};

/// Told which AI did something, and what.
pub type Sink = Arc<dyn Fn(&str, &str) + Send + Sync>;

tokio::task_local! { static WATCHER: (String, Sink); }

/// Whoever is listening here. Hand it to work that runs as its own task.
pub fn sink() -> Option<Sink> {
    WATCHER.try_with(|(_, sink)| sink.clone()).ok()
}

/// Runs `work` as the AI `who`, telling `sink` what it does.
pub async fn watched<F: Future>(sink: Option<Sink>, who: &str, work: F) -> F::Output {
    match sink {
        Some(sink) => WATCHER.scope((who.to_owned(), sink), work).await,
        None => work.await,
    }
}

/// Notes what the AI at work is doing. Does nothing when nobody is listening.
pub fn say(what: &str) {
    let _ = WATCHER.try_with(|(who, sink)| sink(who, what));
}
