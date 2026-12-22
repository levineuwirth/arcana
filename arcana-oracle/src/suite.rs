// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Running every scenario, and turning what happened into an outcome.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, Once};
use std::time::Duration;

use arcana_core::registry::CardRegistry;

use crate::game::{self, Stop};
use crate::scenario::{Parsed, Scenario};

/// How long one scenario may run. It exists to end a hang: every scenario
/// takes well under a second, so a slow machine cannot change an outcome.
const LIMIT: Duration = Duration::from_secs(60);

/// The engine recurses deeply in an unoptimized build.
const STACK: usize = 64 << 20;

const THREAD: &str = "oracle-scenario";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    /// Every assertion was checked and held.
    Pass,
    /// Nothing failed, but something could not be checked.
    Partial,
    Fail,
    Prompt,
    Unsupported,
    Panic,
    Timeout,
}

impl Outcome {
    pub const ALL: [Outcome; 7] = [
        Outcome::Pass, Outcome::Partial, Outcome::Fail, Outcome::Prompt, Outcome::Unsupported,
        Outcome::Panic, Outcome::Timeout,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Outcome::Pass => "pass",
            Outcome::Partial => "partial",
            Outcome::Fail => "fail",
            Outcome::Prompt => "prompt",
            Outcome::Unsupported => "unsupported",
            Outcome::Panic => "panic",
            Outcome::Timeout => "timeout",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.name() == name)
    }
}

#[derive(Clone, Debug)]
pub struct Ran {
    pub file: String,
    pub id: String,
    pub outcome: Outcome,
    /// Why, on one line. Empty for a pass.
    pub detail: String,
}

/// The scenarios whose every card is in `registry`.
pub fn select(all: Vec<Scenario>, registry: &CardRegistry) -> Vec<Scenario> {
    all.into_iter()
        .filter(|s| s.cards.iter().all(|c| registry.card_id_by_name(c).is_some()))
        .collect()
}

/// Runs `scenarios` on as many workers as there are cores, and returns what
/// happened in their order.
pub fn run(scenarios: Vec<Scenario>, registry: &Arc<CardRegistry>) -> Vec<Ran> {
    quiet_scenario_panics();
    let scenarios = Arc::new(scenarios);
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(scenarios.len()));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= scenarios.len() { return; }
                let ran = run_one(&scenarios, i, registry);
                done.lock().expect("no worker panics").push((i, ran));
            });
        }
    });
    let mut done = done.into_inner().expect("no worker panics");
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, ran)| ran).collect()
}

/// A panic or a hang is this scenario's outcome. A thread that hangs is left
/// behind and ends with the process.
fn run_one(scenarios: &Arc<Vec<Scenario>>, i: usize, registry: &Arc<CardRegistry>) -> Ran {
    let (tx, rx) = mpsc::channel();
    let (theirs, registry) = (Arc::clone(scenarios), Arc::clone(registry));
    std::thread::Builder::new().name(THREAD.into()).stack_size(STACK).spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(|| outcome(&theirs[i], &registry)))
            .unwrap_or_else(|e| {
                let why = e.downcast_ref::<String>().cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()));
                (Outcome::Panic, why.unwrap_or_default())
            });
        let _ = tx.send(result);
    }).expect("a thread to run in");
    let (outcome, detail) = rx.recv_timeout(LIMIT)
        .unwrap_or_else(|_| (Outcome::Timeout, format!("no end in {} s", LIMIT.as_secs())));
    let s = &scenarios[i];
    Ran {
        file: s.file.clone(),
        id: s.id.clone(),
        outcome,
        detail: detail.split_whitespace().collect::<Vec<_>>().join(" "),
    }
}

fn outcome(s: &Scenario, registry: &CardRegistry) -> (Outcome, String) {
    let script = match &s.parsed {
        Parsed::Ready(script) => script,
        Parsed::Unsupported(why) => return (Outcome::Unsupported, why.clone()),
    };
    match game::play(script, registry) {
        Ok(checked) if checked.unchecked.is_empty() => (Outcome::Pass, String::new()),
        Ok(checked) => (Outcome::Partial,
            checked.unchecked.into_iter().collect::<Vec<_>>().join(", ")),
        Err((at, Stop::Fail(why))) => (Outcome::Fail, format!("{at}: {why}")),
        Err((at, Stop::Prompt(what))) => (Outcome::Prompt, format!("{at}: {what}")),
        Err((at, Stop::Unsupported(what))) => (Outcome::Unsupported, format!("{at}: {what}")),
    }
}

/// Keeps a scenario's panic out of the log, where its outcome already says
/// it. Panics elsewhere print as usual.
fn quiet_scenario_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() != Some(THREAD) { usual(info); }
        }));
    });
}
