// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The committed list of scenarios that do not fully pass, and what to say
//! when a run disagrees with it.
//!
//! One line each, tab-separated: file, id, outcome, class, reason. Anything
//! not listed must pass. The counts at the top keep the suite from shrinking
//! unnoticed.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::suite::{Outcome, Ran};

/// Whose fault a line is.
/// - `engine`: the rules engine; the reason names its roadmap item.
/// - `card`: a card file; the reason names the item or the file's `GAP`, or
///   says there is no item yet.
/// - `adapter`: this crate cannot set up, do or check something.
/// - `oracle`: the scenario is wrong, by the Comprehensive Rules.
/// - `untriaged`: nobody has looked. The reason is what the run said.
pub const CLASSES: [&str; 5] = ["engine", "card", "adapter", "oracle", "untriaged"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub outcome: Outcome,
    pub class: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expected {
    /// Scenarios in the pinned suite.
    pub scenarios: usize,
    /// The fewest of them whose cards are all registered.
    pub selected: usize,
    pub lines: BTreeMap<(String, String), Line>,
}

impl Expected {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut out = Self::default();
        for (n, line) in text.lines().enumerate() {
            let bad = |why: &str| format!("expected.tsv line {}: {why}", n + 1);
            if line.is_empty() || line.starts_with('#') { continue; }
            let cells: Vec<&str> = line.split('\t').collect();
            match cells[..] {
                ["scenarios", n] => out.scenarios = n.parse().map_err(|_| bad("not a count"))?,
                ["selected", n] => out.selected = n.parse().map_err(|_| bad("not a count"))?,
                [file, id, outcome, class, reason] => {
                    let outcome = Outcome::parse(outcome).filter(|o| *o != Outcome::Pass)
                        .ok_or_else(|| bad("not an outcome a listed scenario can have"))?;
                    if !CLASSES.contains(&class) { return Err(bad("not a class")); }
                    if class != "untriaged" && reason.is_empty() {
                        return Err(bad("a class needs a reason"));
                    }
                    let line = Line { outcome, class: class.into(), reason: reason.into() };
                    if out.lines.insert((file.into(), id.into()), line).is_some() {
                        return Err(bad("listed twice"));
                    }
                }
                _ => return Err(bad("not five cells")),
            }
        }
        Ok(out)
    }

    pub fn write(&self) -> String {
        let mut out = String::from(HEADER);
        let _ = writeln!(out, "scenarios\t{}\nselected\t{}", self.scenarios, self.selected);
        for ((file, id), l) in &self.lines {
            let _ = writeln!(out, "{}", show(file, id, l));
        }
        out
    }

    /// The list this run would need. A line whose outcome is unchanged keeps
    /// its class and reason, unless the crate wrote them ([`generated`]).
    pub fn from_run(&self, scenarios: usize, ran: &[Ran]) -> Self {
        Self {
            scenarios,
            selected: ran.len(),
            lines: ran.iter().filter(|r| r.outcome != Outcome::Pass).map(|r| {
                let key = (r.file.clone(), r.id.clone());
                let kept = self.lines.get(&key)
                    .filter(|l| l.outcome == r.outcome && !generated(l)).cloned();
                (key, kept.unwrap_or_else(|| line_for(r)))
            }).collect(),
        }
    }

    /// Everything that differs between the list and a run, as a message that
    /// says what to change. Empty when they agree.
    pub fn disagreements(&self, scenarios: usize, ran: &[Ran]) -> String {
        let mut out = String::new();
        if scenarios != self.scenarios {
            let _ = writeln!(out, "The suite has {scenarios} scenarios, not {}. Is PREME_ORACLE_DIR \
                at the commit .github/workflows/ci.yml pins?\n", self.scenarios);
        }
        if ran.len() < self.selected {
            let _ = writeln!(out, "Only {} scenarios have every card registered, down from {}. \
                A card has been lost or renamed.\n", ran.len(), self.selected);
        }
        let by_key: BTreeMap<_, _> = ran.iter()
            .map(|r| ((r.file.clone(), r.id.clone()), r)).collect();
        let (mut add, mut remove, mut change, mut stale, mut gone) =
            (String::new(), String::new(), String::new(), String::new(), String::new());
        for (key, r) in &by_key {
            match self.lines.get(key) {
                None if r.outcome == Outcome::Pass => {}
                None => { let _ = writeln!(add, "{}", show(&key.0, &key.1, &line_for(r))); }
                Some(l) if r.outcome == Outcome::Pass => {
                    let _ = writeln!(remove, "{}", show(&key.0, &key.1, l));
                }
                Some(l) if l.outcome != r.outcome => {
                    let _ = writeln!(change, "{}\n    was {} ({}: {})",
                        show(&key.0, &key.1, &line_for(r)), l.outcome.name(), l.class, l.reason);
                }
                // What this crate says it cannot do is read from the list,
                // so the list has to say what the run says.
                Some(l) if ours(l) && *l != line_for(r) => {
                    let _ = writeln!(stale, "{}\n    was {}: {}",
                        show(&key.0, &key.1, &line_for(r)), l.class, l.reason);
                }
                Some(_) => {}
            }
        }
        for (key, l) in &self.lines {
            if !by_key.contains_key(key) { let _ = writeln!(gone, "{}", show(&key.0, &key.1, l)); }
        }
        for (what, lines) in [
            ("These do not pass and are not listed. If the change is not at fault, add them, \
              with a class:", add),
            ("These now pass. Remove them:", remove),
            ("These changed outcome. Replace them, with a class:", change),
            ("The run gives these another reason. Replace them:", stale),
            ("These are listed but were not run:", gone),
        ] {
            if !lines.is_empty() { let _ = writeln!(out, "{what}\n\n{lines}"); }
        }
        out
    }
}

const HEADER: &str = "\
# PREME Oracle scenarios that do not fully pass on Arcana; see README.md.
# file, id, outcome, class (engine, card, adapter, oracle, untriaged), reason.
# Regenerate with PREME_ORACLE_UPDATE=1, then read the diff.
";

fn show(file: &str, id: &str, l: &Line) -> String {
    format!("{file}\t{id}\t{}\t{}\t{}", l.outcome.name(), l.class, l.reason)
}

/// The prefix of an unchecked answer, which may be the engine's fault.
pub const NEVER_ASKED: &str = "never asked for ";

/// What is unchecked when an activation is refused on a card with no
/// activated ability, which may be right or may be a gap in its file.
pub const NO_ABILITY: &str = "refused for want of any activated ability";

/// What can be said of a result without looking into it: an unsupported
/// scenario is this crate's doing, and so is an assertion it cannot check.
fn line_for(r: &Ran) -> Line {
    let ours = match r.outcome {
        Outcome::Unsupported => true,
        Outcome::Partial => !r.detail.contains(NEVER_ASKED) && !r.detail.contains(NO_ABILITY),
        _ => false,
    };
    let mut reason = r.detail.clone();
    if let Some((i, _)) = reason.char_indices().nth(160) { reason.truncate(i); }
    Line {
        outcome: r.outcome,
        class: if ours { "adapter" } else { "untriaged" }.into(),
        reason: reason.trim_end().into(),
    }
}

/// `true` for a line [`line_for`] classed as this crate's: an unsupported
/// scenario, or a list of what was left unchecked. Its reason is the run's,
/// and the test holds it to that.
fn ours(l: &Line) -> bool {
    l.class == "adapter" && matches!(l.outcome, Outcome::Unsupported | Outcome::Partial)
}

/// `true` for a line whose class and reason follow the run: one nobody has
/// classed, and one of [`ours`]. A person who has more to say of a partial
/// or unsupported scenario gives it another class.
fn generated(l: &Line) -> bool { l.class == "untriaged" || ours(l) }

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(id: &str, outcome: Outcome) -> Ran {
        Ran { file: "a.yaml".into(), id: id.into(), outcome, detail: "why".into() }
    }

    fn listed() -> Expected {
        Expected::parse("scenarios\t3\nselected\t2\n\
            a.yaml\tbad\tfail\tengine\tA1.5ct\n").expect("a well-formed list")
    }

    #[test]
    fn a_run_that_matches_the_list_says_nothing() {
        let run = [ran("bad", Outcome::Fail), ran("good", Outcome::Pass)];
        assert_eq!(listed().disagreements(3, &run), "");
    }

    #[test]
    fn every_kind_of_difference_is_reported_with_its_line() {
        let says = |scenarios: usize, run: &[Ran]| listed().disagreements(scenarios, run);
        let good = ran("good", Outcome::Pass);
        let bad = ran("bad", Outcome::Fail);
        assert!(says(3, &[bad.clone(), ran("good", Outcome::Fail)])
            .contains("a.yaml\tgood\tfail\tuntriaged\twhy"));
        assert!(says(3, &[ran("bad", Outcome::Pass), good.clone()]).contains("now pass"));
        assert!(says(3, &[ran("bad", Outcome::Unsupported), good.clone()])
            .contains("was fail (engine: A1.5ct)"));
        assert!(says(2, &[bad.clone(), good.clone()]).contains("2 scenarios, not 3"));
        assert!(says(3, &[bad]).contains("down from 2"));
        assert!(says(3, &[good.clone(), ran("other", Outcome::Pass)]).contains("were not run"));
    }

    #[test]
    fn an_update_keeps_a_class_until_the_outcome_changes() {
        let same = listed().from_run(3, &[ran("bad", Outcome::Fail), ran("good", Outcome::Pass)]);
        assert_eq!(same, listed());
        assert_eq!(Expected::parse(&same.write()), Ok(same));
        let other = listed().from_run(3, &[ran("bad", Outcome::Panic)]);
        assert_eq!(other.lines[&("a.yaml".into(), "bad".into())].class, "untriaged");
    }

    /// A1.5ip: the crate writes a partial line as `adapter` by itself, and
    /// the list of unchecked keys it wrote was kept for as long as the
    /// scenario stayed partial, whatever the adapter had learned to read.
    #[test]
    fn a_line_the_crate_wrote_follows_the_run() {
        let key = ("a.yaml".to_string(), "half".to_string());
        let list = Expected::parse("scenarios\t3\nselected\t1\n\
            a.yaml\thalf\tpartial\tadapter\tbind, object.colors\n").expect("a well-formed list");
        let run = [Ran { detail: "object.colors".into(), ..ran("half", Outcome::Partial) }];
        assert!(list.disagreements(3, &run)
            .contains("a.yaml\thalf\tpartial\tadapter\tobject.colors\n    was adapter: bind, object.colors"));
        let fresh = list.from_run(3, &run);
        assert_eq!(fresh.lines[&key].reason, "object.colors");
        assert_eq!(fresh.disagreements(3, &run), "");

        // A person's line is not the run's to rewrite, in whatever class.
        for class in ["engine", "card", "oracle"] {
            let theirs = Expected::parse(&format!("scenarios\t3\nselected\t1\n\
                a.yaml\thalf\tpartial\t{class}\tA1.5dy\n")).expect("a well-formed list");
            assert_eq!(theirs.disagreements(3, &run), "", "{class}");
            assert_eq!(theirs.from_run(3, &run), theirs, "{class}");
        }
    }

    #[test]
    fn a_malformed_list_is_refused() {
        for text in ["a.yaml\tx\tpass\tcard\twhy", "a.yaml\tx\tfail\tmine\twhy",
            "a.yaml\tx\tfail\tengine\t", "a.yaml\tx\tfail",
            "a.yaml\tx\tfail\tcard\twhy\na.yaml\tx\tfail\tcard\twhy"]
        {
            assert!(Expected::parse(text).is_err(), "{text:?} was accepted");
        }
    }
}
