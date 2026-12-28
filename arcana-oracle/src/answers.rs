// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A step's `choices`: what each player answers when the engine asks.
//!
//! A scenario describes an answer by its meaning (`sacrifice: [cub]`) and
//! says nothing of prompts. The engine asks in its own shapes, so
//! [`crate::game`] takes from here whatever fits the prompt it is shown. An
//! answer the engine never asks for is left over, and the step that gave it
//! is then not fully checked.

use std::collections::VecDeque;

use serde_yaml_ng::{Mapping, Value};

use crate::scenario::PLAYERS;

/// Answers that name cards to pick, in the order they are tried.
pub const PICKS: [&str; 5] = ["sacrifice", "discard", "return", "search", "choose"];

const KNOWN: [&str; 20] = [
    "trigger_targets", "trigger_order", "may", "pay_cost", "choose", "discard", "sacrifice",
    "return", "search", "color", "scry", "surveil", "library_order", "damage", "new_targets",
    "mode", "casts", "starting_player", "mulligans", "bottom",
];

/// What one player will answer during one step.
#[derive(Clone, Debug, Default)]
pub struct Answers {
    given: Vec<(String, Value)>,
    /// Answers that must be refused, by key.
    refused: Vec<(String, Value)>,
    /// The search named its cards, and all of them have been found.
    pub search_is_over: bool,
}

/// One entry of `trigger_targets`.
#[derive(Clone, Debug)]
pub struct TriggerTargets {
    pub trigger: String,
    /// 1-based, as printed.
    pub mode: Option<usize>,
    pub targets: Vec<String>,
    /// Which of the card's abilities, by its line of text.
    pub line: Option<u64>,
}

/// One entry of `trigger_order`, and of what a `trigger_targets` entry says
/// about which ability it is for.
#[derive(Clone, Debug)]
pub struct Waiting {
    pub trigger: String,
    pub line: Option<u64>,
    /// What it triggered on.
    pub on: Option<String>,
}

/// A card for the bottom of a library: a label, or a card of this name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Label(String),
    Named(String),
}

/// Every answer must be of a kind and shape [`Answers`] can give.
pub fn check(choices: &Mapping) -> Result<(), String> {
    for (who, c) in choices {
        if !who.as_str().is_some_and(|w| PLAYERS.contains(&w)) { return Err("choices".into()); }
        let c = c.as_mapping().ok_or("choices")?;
        for (k, v) in c {
            match k.as_str().ok_or("choices")? {
                "illegal" => for (k, v) in v.as_mapping().ok_or("choices.illegal")? {
                    check_one(k.as_str().ok_or("choices.illegal")?, v)
                        .map_err(|e| format!("choices.illegal.{e}"))?;
                },
                k => check_one(k, v).map_err(|e| format!("choices.{e}"))?,
            }
        }
    }
    Ok(())
}

fn check_one(k: &str, v: &Value) -> Result<(), String> {
    if !KNOWN.contains(&k) { return Err(k.into()); }
    let ok = match k {
        "choose" | "discard" | "sacrifice" | "return" | "search" | "library_order"
            | "new_targets" => labels(v).is_some(),
        "may" => v.is_bool() || v.as_sequence().is_some_and(|a| a.iter().all(Value::is_bool)),
        "pay_cost" => v.is_bool(),
        "color" => v.is_string(),
        "mode" => v.is_u64(),
        "scry" | "surveil" => v.as_mapping()
            .is_some_and(|m| m.values().all(|x| labels(x).is_some())),
        "damage" => v.as_mapping().is_some_and(|m| m.iter().all(|(k, to)| k.is_string()
            && to.as_mapping().is_some_and(|to| to.iter().all(|(k, n)| k.is_string() && n.is_u64())))),
        "trigger_targets" => v.as_sequence().is_some_and(|a| a.iter().all(|e| trigger(e).is_some())),
        // Only a plain cast, or none.
        "casts" => v.as_sequence().is_some_and(|a| a.iter().all(|e| cast(e).is_some())),
        "starting_player" => v.as_str().is_some_and(|p| PLAYERS.contains(&p)),
        "mulligans" => v.is_u64(),
        // One list for each mulligan, and nothing for a mulligan of which an
        // `illegal` says nothing.
        "bottom" => v.as_sequence().is_some_and(|a| a.iter().all(|r| r.is_null() || picks(r).is_some())),
        "trigger_order" => v.as_sequence().is_some_and(|a| a.iter().all(|e| waiting(e).is_some())),
        _ => unreachable!("KNOWN is matched above"),
    };
    if ok { Ok(()) } else { Err(format!("{k} of this shape")) }
}

/// A list of labels, or one label standing for a list of one.
fn labels(v: &Value) -> Option<Vec<String>> {
    match v {
        Value::String(s) => Some(vec![s.clone()]),
        Value::Sequence(a) => a.iter().map(|x| x.as_str().map(str::to_string)).collect(),
        _ => None,
    }
}

/// One mulligan's cards for the bottom, each a label or
/// `{ match: { name: … } }`.
fn picks(v: &Value) -> Option<Vec<Pick>> {
    v.as_sequence()?.iter().map(|x| match x {
        Value::String(l) => Some(Pick::Label(l.clone())),
        _ => {
            let only = |v: &Value, k: &str| v.as_mapping().filter(|m| m.len() == 1)?.get(k).cloned();
            Some(Pick::Named(only(&only(x, "match")?, "name")?.as_str()?.to_string()))
        }
    }).collect()
}

/// A label, or a mapping. `from`, the card that gave it the ability, is not
/// read.
fn waiting(e: &Value) -> Option<Waiting> {
    if let Some(l) = e.as_str() { return Some(Waiting { trigger: l.into(), line: None, on: None }); }
    let m = e.as_mapping()?;
    Some(Waiting {
        trigger: m.get("trigger")?.as_str()?.to_string(),
        line: m.get("line").and_then(Value::as_u64),
        on: m.get("for").and_then(Value::as_str).map(str::to_string),
    })
}

fn trigger(e: &Value) -> Option<TriggerTargets> {
    let m = e.as_mapping()?;
    // Arcana does not keep lines. An order of the card's abilities says which
    // is which, and otherwise entries for one source are taken in order.
    if m.keys().any(|k| !matches!(k.as_str(), Some("trigger" | "line" | "mode" | "targets"))) {
        return None;
    }
    Some(TriggerTargets {
        trigger: m.get("trigger")?.as_str()?.to_string(),
        mode: match m.get("mode") { None => None, Some(n) => Some(n.as_u64()? as usize) },
        targets: match m.get("targets") { None => Vec::new(), Some(t) => labels(t)? },
        line: m.get("line").and_then(Value::as_u64),
    })
}

fn cast(e: &Value) -> Option<(String, Option<Vec<String>>)> {
    let m = e.as_mapping()?;
    if m.keys().any(|k| !matches!(k.as_str(), Some("card" | "targets"))) { return None; }
    let targets = match m.get("targets") { None => None, Some(t) => Some(labels(t)?) };
    Some((m.get("card")?.as_str()?.to_string(), targets))
}

impl Answers {
    /// The answers `player` gives in a step whose `choices` are `all`.
    pub fn of(all: &Mapping, player: &str) -> Self {
        let mut out = Self::default();
        for (k, v) in all.get(player).and_then(Value::as_mapping).into_iter().flatten() {
            let k = k.as_str().expect("checked when parsed");
            if k == "illegal" {
                for (k, v) in v.as_mapping().expect("checked when parsed") {
                    out.refused.push((k.as_str().expect("checked when parsed").into(), v.clone()));
                }
            } else {
                out.given.push((k.into(), v.clone()));
            }
        }
        out
    }

    /// The keys of answers, given or refused, that were never asked for.
    pub fn left(&self) -> impl Iterator<Item = &str> {
        self.given.iter().chain(&self.refused).map(|(k, _)| k.as_str())
    }

    pub fn has(&self, k: &str) -> bool { self.given.iter().any(|(g, _)| g == k) }

    fn get(&self, k: &str) -> Option<&Value> {
        self.given.iter().find(|(g, _)| g == k).map(|(_, v)| v)
    }

    fn drop_given(&mut self, k: &str) { self.given.retain(|(g, _)| g != k); }

    /// The answer that must be refused, once.
    fn take_refused(&mut self, k: &str) -> Option<Value> {
        let i = self.refused.iter().position(|(g, _)| g == k)?;
        Some(self.refused.remove(i).1)
    }

    pub fn labels(&self, k: &str) -> Option<Vec<String>> { self.get(k).and_then(labels) }

    pub fn refused_labels(&mut self, k: &str) -> Option<Vec<String>> {
        self.take_refused(k).as_ref().and_then(labels)
    }

    /// `labels` have been used: what is left of the answer waits for the
    /// next question, since the engine may ask for cards one at a time.
    pub fn use_labels(&mut self, k: &str, used: &[String]) {
        let Some(all) = self.labels(k) else { return };
        let mut used: VecDeque<_> = used.iter().collect();
        let rest: Vec<Value> = all.into_iter().filter(|l| {
            if used.front() == Some(&l) { used.pop_front(); false } else { true }
        }).map(Value::String).collect();
        self.drop_given(k);
        if k == "search" { self.search_is_over = rest.is_empty(); }
        if !rest.is_empty() { self.given.push((k.into(), Value::Sequence(rest))); }
    }

    /// Yes or no, from `may` (or the next of a list of them).
    pub fn may(&mut self) -> Option<bool> {
        match self.get("may")?.clone() {
            Value::Bool(b) => { self.drop_given("may"); Some(b) }
            Value::Sequence(a) => {
                self.drop_given("may");
                let (first, rest) = a.split_first()?;
                if !rest.is_empty() {
                    self.given.push(("may".into(), Value::Sequence(rest.to_vec())));
                }
                first.as_bool()
            }
            _ => None,
        }
    }

    /// Drops a lone `may: true`: the pick just made said as much.
    pub fn use_plain_yes(&mut self) {
        if self.get("may") == Some(&Value::Bool(true)) { self.drop_given("may"); }
    }

    pub fn starting_player(&mut self) -> Option<String> {
        let p = self.get("starting_player")?.as_str().map(str::to_string);
        self.drop_given("starting_player");
        p
    }

    /// Whether to take another mulligan: yes until `mulligans` of them are
    /// declared, then no, once. A player asked again has no answer.
    pub fn mulligan(&mut self) -> Option<bool> {
        let left = self.get("mulligans")?.as_u64()?;
        self.drop_given("mulligans");
        if left > 0 { self.given.push(("mulligans".into(), (left - 1).into())); }
        Some(left > 0)
    }

    /// The next mulligan's cards for the bottom: those that must be refused,
    /// if any, and those to put there. `None` when `bottom` is not given.
    pub fn bottom(&mut self) -> Option<(Option<Vec<Pick>>, Vec<Pick>)> {
        let take = |all: &mut Vec<(String, Value)>| {
            let i = all.iter().position(|(g, _)| g == "bottom")?;
            let mut rounds = all.remove(i).1.as_sequence()?.clone();
            if rounds.is_empty() { return None; }
            let first = rounds.remove(0);
            if !rounds.is_empty() { all.push(("bottom".into(), Value::Sequence(rounds))); }
            Some(first)
        };
        let refused = take(&mut self.refused).as_ref().and_then(picks);
        Some((refused, picks(&take(&mut self.given)?)?))
    }

    pub fn pay_cost(&mut self) -> Option<bool> {
        let b = self.get("pay_cost")?.as_bool();
        self.drop_given("pay_cost");
        b
    }

    pub fn refused_pay_cost(&mut self) -> Option<bool> { self.take_refused("pay_cost")?.as_bool() }

    pub fn color(&mut self) -> Option<String> {
        let c = self.get("color")?.as_str().map(str::to_string);
        self.drop_given("color");
        c
    }

    pub fn refused_color(&mut self) -> Option<String> {
        self.take_refused("color")?.as_str().map(str::to_string)
    }

    pub fn mode(&mut self) -> Option<usize> {
        let m = self.get("mode")?.as_u64().map(|n| n as usize);
        self.drop_given("mode");
        m
    }

    pub fn refused_mode(&mut self) -> Option<usize> {
        self.take_refused("mode")?.as_u64().map(|n| n as usize)
    }

    /// The piles of a `scry` or `surveil`: the kind, the cards kept on top
    /// and the cards put away.
    pub fn piles(&mut self) -> Option<(&'static str, Vec<String>, Vec<String>)> {
        for (k, away) in [("scry", "bottom"), ("surveil", "graveyard")] {
            if let Some(v) = self.get(k) {
                let pile = |p: &str| v.get(p).and_then(labels).unwrap_or_default();
                let out = (k, pile("top"), pile(away));
                self.drop_given(k);
                return Some(out);
            }
        }
        None
    }

    /// The division `k` names for each source, as labels and amounts.
    pub fn damage(&self) -> Option<Vec<(String, Vec<(String, u32)>)>> {
        self.get("damage").map(division)
    }

    pub fn refused_damage(&mut self) -> Option<Vec<(String, Vec<(String, u32)>)>> {
        self.take_refused("damage").as_ref().map(division)
    }

    /// These sources have dealt their damage.
    pub fn use_damage(&mut self, used: &[String]) {
        let Some(Value::Mapping(m)) = self.get("damage").cloned() else { return };
        let rest: Mapping = m.into_iter()
            .filter(|(k, _)| !k.as_str().is_some_and(|k| used.iter().any(|u| u == k))).collect();
        self.drop_given("damage");
        if !rest.is_empty() { self.given.push(("damage".into(), Value::Mapping(rest))); }
    }

    /// The abilities still to be put on the stack, the last one first.
    pub fn trigger_order(&self) -> Vec<Waiting> {
        self.get("trigger_order").and_then(Value::as_sequence)
            .map(|a| a.iter().filter_map(waiting).collect()).unwrap_or_default()
    }

    /// The order was followed as far as its first `left` entries, or, with
    /// none left, is done with.
    pub fn use_trigger_order(&mut self, left: usize) {
        let Some(Value::Sequence(mut a)) = self.get("trigger_order").cloned() else { return };
        a.truncate(left);
        self.drop_given("trigger_order");
        if !a.is_empty() { self.given.push(("trigger_order".into(), Value::Sequence(a))); }
    }

    pub fn trigger_targets(&self) -> Vec<TriggerTargets> {
        self.get("trigger_targets").map(triggers).unwrap_or_default()
    }

    /// The entries that must be refused for a trigger `of` picks out, once.
    pub fn refused_trigger_targets(&mut self, of: impl Fn(&str) -> bool) -> Vec<TriggerTargets> {
        let Some(v) = self.take_refused("trigger_targets") else { return Vec::new() };
        let (mine, rest): (Vec<_>, Vec<_>) = v.as_sequence().cloned().unwrap_or_default()
            .into_iter().partition(|e| trigger(e).is_some_and(|t| of(&t.trigger)));
        if !rest.is_empty() {
            self.refused.push(("trigger_targets".into(), Value::Sequence(rest)));
        }
        mine.iter().filter_map(trigger).collect()
    }

    pub fn use_trigger_targets(&mut self, i: usize) {
        let Some(Value::Sequence(mut a)) = self.get("trigger_targets").cloned() else { return };
        a.remove(i);
        self.drop_given("trigger_targets");
        if !a.is_empty() { self.given.push(("trigger_targets".into(), Value::Sequence(a))); }
    }

    /// The next spell to cast during a resolution: `Some(None)` casts nothing.
    #[allow(clippy::type_complexity)]
    pub fn cast(&mut self) -> Option<Option<(String, Option<Vec<String>>)>> {
        let a = self.get("casts")?.as_sequence()?.clone();
        self.drop_given("casts");
        let Some((first, rest)) = a.split_first() else { return Some(None) };
        if !rest.is_empty() { self.given.push(("casts".into(), Value::Sequence(rest.to_vec()))); }
        Some(cast(first))
    }

    pub fn refused_casts(&mut self) -> Vec<(String, Option<Vec<String>>)> {
        self.take_refused("casts").as_ref().and_then(Value::as_sequence)
            .into_iter().flatten().filter_map(cast).collect()
    }
}

fn triggers(v: &Value) -> Vec<TriggerTargets> {
    v.as_sequence().into_iter().flatten().filter_map(trigger).collect()
}

fn division(v: &Value) -> Vec<(String, Vec<(String, u32)>)> {
    let text = |v: &Value| v.as_str().expect("checked when parsed").to_string();
    v.as_mapping().into_iter().flatten().map(|(source, to)| {
        (text(source), to.as_mapping().into_iter().flatten()
            .map(|(t, n)| (text(t), n.as_u64().expect("checked when parsed") as u32)).collect())
    }).collect()
}
