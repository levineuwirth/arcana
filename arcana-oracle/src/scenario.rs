// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Finding, reading and parsing scenario files.
//!
//! Parsing is also where the adapter says what it cannot do: a scenario with
//! a field this crate does not handle becomes [`Parsed::Unsupported`] with
//! the field's name, and never a run that ignores it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_yaml_ng::{Mapping, Value};

/// A scenario as it stands in its file.
#[derive(Clone, Debug)]
pub struct Scenario {
    /// Path under the suite's root, with `/` separators.
    pub file: String,
    pub id: String,
    /// Cards named in the setup.
    pub cards: BTreeSet<String>,
    pub parsed: Parsed,
}

#[derive(Clone, Debug)]
pub enum Parsed {
    Ready(Script),
    Unsupported(String),
}

#[derive(Clone, Debug)]
pub struct Script {
    pub setup: Value,
    pub steps: Vec<Step>,
}

/// One step: a move or an assertion, and the answers to any choices the
/// engine asks for while it happens.
#[derive(Clone, Debug)]
pub struct Step {
    pub act: Act,
    /// The step's `choices`, by player, as written.
    pub choices: Mapping,
}

#[derive(Clone, Debug)]
pub enum Act {
    Cast(Play),
    Activate(Play),
    PlayLand(String),
    Attack(Vec<(String, Option<String>)>),
    Block(Vec<(String, String)>),
    Pass(String),
    PassUntil(String),
    Expect(Mapping),
    /// The engine must refuse this move.
    Illegal(Box<Act>),
}

/// A spell or an activation.
#[derive(Clone)]
pub struct Play {
    pub card: String,
    /// The line of the card's text that prints the ability to activate.
    pub line: Option<usize>,
    /// The modes to choose, each by its place among the card's bullets and
    /// with how many of `targets` are its own.
    pub modes: Vec<(usize, usize)>,
    /// `None` when the scenario leaves the targets out.
    pub targets: Option<Vec<String>>,
    /// All that an activation sacrifices as its cost, but for "sacrifice
    /// this". `None` when the scenario says nothing of it.
    pub sacrifice: Option<Vec<String>>,
    /// Permanents to tap for mana, in order; `None` leaves it to the
    /// auto-tapper.
    pub pay: Option<Vec<String>>,
    pub x: Option<u32>,
}

/// What a play gives beyond the usual is shown only when it is given.
impl std::fmt::Debug for Play {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut out = f.debug_struct("Play");
        out.field("card", &self.card).field("targets", &self.targets)
            .field("pay", &self.pay).field("x", &self.x);
        if !self.modes.is_empty() {
            out.field("modes", &self.modes.iter().map(|m| m.0).collect::<Vec<_>>());
        }
        if let Some(sacrifice) = &self.sacrifice { out.field("sacrifice", sacrifice); }
        out.finish()
    }
}

impl Act {
    /// The YAML key, for messages.
    pub fn name(&self) -> &'static str {
        match self {
            Act::Cast(_) => "cast",
            Act::Activate(_) => "activate",
            Act::PlayLand(_) => "play_land",
            Act::Attack(_) => "attack",
            Act::Block(_) => "block",
            Act::Pass(_) => "pass",
            Act::PassUntil(_) => "pass_until",
            Act::Expect(_) => "expect",
            Act::Illegal(_) => "illegal",
        }
    }
}

const ZONES: [&str; 5] = ["battlefield", "hand", "library", "graveyard", "exile"];
pub const PLAYERS: [&str; 2] = ["alice", "bob"];

/// Every scenario under `root/scenarios`, in path order.
pub fn load(root: &Path) -> Result<Vec<Scenario>, String> {
    let mut files = Vec::new();
    collect(&root.join("scenarios"), &mut files)?;
    files.sort();
    let mut out = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let Doc(doc) = serde_yaml_ng::from_str(&text)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let file = path.strip_prefix(root).expect("collected under root")
            .components().map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>().join("/");
        for s in doc.get("scenarios").and_then(Value::as_sequence).into_iter().flatten() {
            let id = s.get("id").and_then(Value::as_str)
                .ok_or_else(|| format!("{file}: a scenario without an id"))?.to_string();
            out.push(Scenario {
                file: file.clone(),
                id,
                cards: setup_cards(s),
                parsed: match script(s) {
                    Ok(x) => Parsed::Ready(x),
                    Err(why) => Parsed::Unsupported(why),
                },
            });
        }
    }
    Ok(out)
}

/// A document in which a repeated key takes its last value, as PyYAML and
/// the suite's own tools read it. `Value` alone refuses one, and
/// `core/planeswalkers.yaml` has one.
struct Doc(Value);

impl<'de> Deserialize<'de> for Doc {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Any;
        impl<'de> Visitor<'de> for Any {
            type Value = Doc;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a YAML value")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Doc, E> { Ok(Doc(v.into())) }
            fn visit_i64<E>(self, v: i64) -> Result<Doc, E> { Ok(Doc(v.into())) }
            fn visit_u64<E>(self, v: u64) -> Result<Doc, E> { Ok(Doc(v.into())) }
            fn visit_f64<E>(self, v: f64) -> Result<Doc, E> { Ok(Doc(v.into())) }
            fn visit_str<E>(self, v: &str) -> Result<Doc, E> { Ok(Doc(v.into())) }
            fn visit_unit<E>(self) -> Result<Doc, E> { Ok(Doc(Value::Null)) }
            fn visit_none<E>(self) -> Result<Doc, E> { Ok(Doc(Value::Null)) }
            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Doc, D::Error> {
                Doc::deserialize(d)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Doc, A::Error> {
                let mut out = Vec::new();
                while let Some(Doc(v)) = a.next_element()? { out.push(v); }
                Ok(Doc(Value::Sequence(out)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Doc, A::Error> {
                let mut out = Mapping::new();
                while let Some((Doc(k), Doc(v))) = a.next_entry()? { out.insert(k, v); }
                Ok(Doc(Value::Mapping(out)))
            }
        }
        d.deserialize_any(Any)
    }
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if path.is_dir() {
            collect(&path, out)?;
        } else if path.extension().is_some_and(|x| x == "yaml") {
            out.push(path);
        }
    }
    Ok(())
}

/// Zones this crate does not set up, whose cards must be registered even so.
const OTHER_ZONES: [&str; 4] = ["command", "sideboard", "library_top", "library_bottom"];

/// Every card the setup puts in a zone, or copies as a token there.
fn setup_cards(s: &Value) -> BTreeSet<String> {
    fn walk(v: &Value, out: &mut BTreeSet<String>) {
        match v {
            Value::String(name) => { out.insert(name.clone()); }
            Value::Sequence(items) => items.iter().for_each(|x| walk(x, out)),
            Value::Mapping(m) => match m.get("card").or(m.get("token_of")) {
                Some(card) => walk(card, out),
                None if m.contains_key("token") => {}
                None => m.values().for_each(|x| walk(x, out)),
            },
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    for p in PLAYERS {
        for z in ZONES.iter().chain(&OTHER_ZONES) {
            if let Some(v) = s["setup"][p].get(*z) { walk(v, &mut out); }
        }
    }
    out
}

fn only(m: &Mapping, allowed: &[&str]) -> Result<(), String> {
    match m.keys().find(|k| !k.as_str().is_some_and(|k| allowed.contains(&k))) {
        Some(k) => Err(k.as_str().unwrap_or("a key that is not a string").to_string()),
        None => Ok(()),
    }
}

pub(crate) fn script(s: &Value) -> Result<Script, String> {
    let setup = s.get("setup").cloned().unwrap_or(Value::Null);
    check_setup(&setup)?;
    let steps = s.get("steps").and_then(Value::as_sequence).ok_or("no steps")?
        .iter().map(step).collect::<Result<_, _>>()?;
    Ok(Script { setup, steps })
}

/// Does the scenario begin before the game does (CR 103)?
pub fn starts(setup: &Value) -> bool { setup["turn"]["step"].as_str() == Some("start") }

/// The steps a scenario can begin in, besides `start`. The others are inside
/// a combat, and a setup has no attack to put there.
const STEPS: [&str; 7] = ["pregame", "upkeep", "draw", "precombat_main", "beginning_of_combat",
    "postcombat_main", "end"];

fn check_setup(setup: &Value) -> Result<(), String> {
    let Some(m) = setup.as_mapping() else { return Err("setup".into()) };
    only(m, &["turn", "alice", "bob"]).map_err(|k| format!("setup.{k}"))?;
    if let Some(turn) = setup.get("turn").and_then(Value::as_mapping) {
        let start = turn.get("step").and_then(Value::as_str) == Some("start");
        only(turn, if start { &["step", "chooser"] } else { &["active", "step"] })
            .map_err(|k| format!("setup.turn.{k}"))?;
        match turn.get("step").and_then(Value::as_str) {
            None => {}
            Some(step) if STEPS.contains(&step) => {}
            Some("start") if turn.get("chooser").and_then(Value::as_str)
                .is_some_and(|p| PLAYERS.contains(&p)) => {}
            Some("start") => return Err("start without a chooser".into()),
            Some(step) => return Err(format!("start in {step}")),
        }
    }
    // A game that has not begun has decks and nothing else.
    let zones: &[&str] = if starts(setup) { &["library", "filler"] }
        else { &["battlefield", "hand", "library", "graveyard", "exile", "life", "filler"] };
    for p in PLAYERS {
        let Some(player) = setup.get(p).and_then(Value::as_mapping) else { continue };
        only(player, zones)
            .map_err(|k| format!("setup.player.{k}"))?;
        for z in ZONES {
            for item in player.get(z).and_then(Value::as_sequence).into_iter().flatten() {
                let (_, spec) = item_spec(item)?;
                if let Some(spec) = spec.as_mapping() {
                    only(spec, &["card", "token_of", "token_name", "count", "tapped", "sick", "attached_to", "counters"])
                        .map_err(|k| format!("setup.object.{k}"))?;
                    if spec.contains_key("token_of") && (z != "battlefield" || spec.contains_key("card")) {
                        return Err("setup.object.token_of of this shape".into());
                    }
                }
            }
        }
    }
    Ok(())
}

/// A zone entry is a card name, a spec with a `card` or a `token_of`, or
/// `label: either`.
pub fn item_spec(item: &Value) -> Result<(Option<&str>, &Value), String> {
    match item {
        Value::String(_) => Ok((None, item)),
        Value::Mapping(m) if m.contains_key("card") || m.contains_key("token_of") => Ok((None, item)),
        Value::Mapping(m) if m.len() == 1 => {
            let (label, spec) = m.iter().next().expect("one entry");
            Ok((Some(label.as_str().ok_or("setup.object.label")?), spec))
        }
        _ => Err("setup.object".into()),
    }
}

fn step(v: &Value) -> Result<Step, String> {
    let m = v.as_mapping().ok_or("step")?;
    let choices = match m.get("choices") {
        None => Mapping::new(),
        Some(c) => c.as_mapping().cloned().ok_or("choices")?,
    };
    crate::answers::check(&choices)?;
    let mut acts = m.iter().filter(|(k, _)| k.as_str() != Some("choices"));
    let (k, v) = acts.next().ok_or("a step without a move")?;
    if acts.next().is_some() { return Err("a step with two moves".into()); }
    Ok(Step { act: act(k.as_str().ok_or("step")?, v, false)?, choices })
}

fn act(k: &str, v: &Value, refused: bool) -> Result<Act, String> {
    let name = |v: &Value| v.as_str().map(str::to_string);
    Ok(match k {
        "cast" => Act::Cast(play(v, "cast", &["card", "mode", "targets", "pay", "x"])?),
        "activate" => Act::Activate(play(v, "activate", &["card", "line", "targets", "pay", "sacrifice"])?),
        "play_land" => Act::PlayLand(name(v).ok_or("play_land.face")?),
        "pass" => Act::Pass(name(v).ok_or("pass")?),
        "pass_until" => Act::PassUntil(name(v).ok_or("pass_until")?),
        "attack" => Act::Attack(match v {
            Value::Sequence(a) => a.iter().map(|x| name(x).map(|x| (x, None)))
                .collect::<Option<_>>(),
            Value::Mapping(m) => m.iter()
                .map(|(a, d)| Some((name(a)?, Some(name(d)?)))).collect(),
            _ => None,
        }.ok_or("attack")?),
        "block" => Act::Block(v.as_mapping().and_then(|m| m.iter()
            .map(|(b, a)| Some((name(b)?, name(a)?))).collect::<Option<_>>())
            .ok_or("block: one creature blocks several")?),
        "expect" => Act::Expect(v.as_mapping().cloned().ok_or("expect")?),
        "illegal" if !refused => {
            let (k, v) = v.as_mapping().filter(|m| m.len() == 1)
                .and_then(|m| m.iter().next()).ok_or("illegal")?;
            Act::Illegal(Box::new(act(k.as_str().ok_or("illegal")?, v, true)?))
        }
        other => return Err(other.to_string()),
    })
}

fn play(v: &Value, what: &str, allowed: &[&str]) -> Result<Play, String> {
    let m = v.as_mapping().ok_or_else(|| what.to_string())?;
    only(m, allowed).map_err(|k| format!("{what}.{k}"))?;
    let labels = |k: &str| -> Result<Option<Vec<String>>, String> {
        match m.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v.as_sequence()
                .and_then(|a| a.iter().map(|x| x.as_str().map(str::to_string)).collect())
                .map(Some).ok_or_else(|| format!("{what}.{k} by description")),
        }
    };
    // With a list of modes `targets` has a list for each, in the same order.
    let mut modes = Vec::new();
    let targets = match m.get("mode") {
        None => labels("targets")?,
        Some(Value::Sequence(list)) => {
            let shape = || format!("{what}.mode of this shape");
            for mode in list { modes.push((mode.as_u64().ok_or_else(shape)? as usize, 0)); }
            match m.get("targets") {
                None | Some(Value::Null) => None,
                Some(all) => {
                    let all = all.as_sequence().filter(|all| all.len() == modes.len()).ok_or_else(shape)?;
                    let mut flat = Vec::new();
                    for ((_, own), its) in modes.iter_mut().zip(all) {
                        let its = its.as_sequence().ok_or_else(shape)?;
                        *own = its.len();
                        for t in its {
                            flat.push(t.as_str().ok_or_else(|| format!("{what}.targets by description"))?.to_string());
                        }
                    }
                    Some(flat)
                }
            }
        }
        Some(mode) => {
            let targets = labels("targets")?;
            let mode = mode.as_u64().ok_or_else(|| format!("{what}.mode of this shape"))?;
            modes.push((mode as usize, targets.as_ref().map_or(0, Vec::len)));
            targets
        }
    };
    Ok(Play {
        card: m.get("card").and_then(Value::as_str).ok_or_else(|| format!("{what}.card"))?.into(),
        line: m.get("line").and_then(Value::as_u64).map(|n| n as usize),
        modes, targets,
        sacrifice: labels("sacrifice")?,
        pay: labels("pay")?,
        x: m.get("x").and_then(Value::as_u64).map(|x| x as u32),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_key_takes_its_last_value_and_quoted_numbers_stay_text() {
        let Doc(doc) = serde_yaml_ng::from_str("{a: 1, b: x, a: {\"2\": -3, c: [true, ~, 1.5]}}")
            .expect("valid YAML");
        let a = doc["a"].as_mapping().expect("the last `a`");
        assert_eq!(a.get("2").and_then(Value::as_i64), Some(-3));
        assert_eq!(doc["a"]["c"][0], Value::Bool(true));
        assert_eq!(doc["a"]["c"][1], Value::Null);
        assert_eq!(doc["b"].as_str(), Some("x"));
    }
}
