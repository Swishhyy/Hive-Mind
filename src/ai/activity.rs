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

/// Provider-reported figures only. A missing amount is different from a free call.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Totals {
    pub tokens: u64,
    pub reports: u64,
    pub cost_usd: f64,
    pub prices: u64,
    pub calls: u64,
    pub agent_ms: u64,
}

pub type Meter = Arc<std::sync::Mutex<Totals>>;
tokio::task_local! { static METER: Meter; }

pub fn meter() -> Option<Meter> { METER.try_with(Clone::clone).ok() }

pub async fn measured<F: Future>(meter: Option<Meter>, work: F) -> F::Output {
    match meter { Some(m) => METER.scope(m, work).await, None => work.await }
}

pub fn duration(elapsed: std::time::Duration) {
    let _ = METER.try_with(|m| {
        let mut t = m.lock().unwrap_or_else(|e| e.into_inner());
        t.calls += 1;
        t.agent_ms += elapsed.as_millis() as u64;
    });
}

pub fn usage(value: &serde_json::Value) {
    let _ = METER.try_with(|m| {
        let mut t = m.lock().unwrap_or_else(|e| e.into_inner());
        let u = &value["usage"];
        let sum = |a: &serde_json::Value, b: &serde_json::Value| {
            Some(a.as_u64()?.saturating_add(b.as_u64()?))
        };
        let tokens = u["total_tokens"].as_u64()
            .or_else(|| sum(&u["input_tokens"], &u["output_tokens"]))
            .or_else(|| sum(&value["prompt_eval_count"], &value["eval_count"]));
        if let Some(n) = tokens {
            t.tokens = t.tokens.saturating_add(n);
            t.reports += 1;
        }
        if let Some(cost) = value["total_cost_usd"].as_f64().filter(|n| *n >= 0.0) {
            t.cost_usd += cost;
            t.prices += 1;
        }
    });
}

#[tokio::test]
async fn totals_prefer_actual_totals_and_do_not_invent_prices() {
    let m = Meter::default();
    measured(Some(m.clone()), async {
        usage(&serde_json::json!({"usage":{"total_tokens":90,"input_tokens":30,"output_tokens":20}}));
        usage(&serde_json::json!({"usage":{"input_tokens":4,"output_tokens":6},"total_cost_usd":0.25}));
        usage(&serde_json::json!({}));
    }).await;
    let t = m.lock().unwrap();
    assert_eq!((t.tokens,t.reports,t.prices,t.cost_usd), (100,2,1,0.25));
}
