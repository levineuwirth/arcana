// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Disagreements ranked over every loaded game.
//!
//! The first labeling picks a line and the second measures it, so the second
//! one's mean gap is not inflated by the picking. A disagreement is not a
//! mistake: the teacher is PIMC, which lost to `vmc-material` head to head in
//! A2.1, and a pilot that rolls out from the true state sees cards the
//! teacher cannot.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};
use arcana_core::actions::Action;
use arcana_core::registry::CardRegistry;

use super::corpus::Game;
use arcana_ai::review::taps_attackers;
use super::decisions::{describe, kind, Kind};
use super::{each_game, DeckBook};

/// The first labeling's gap from which a disagreement is counted.
pub const FLOOR: f32 = 0.1;

/// One choice the game made among scored candidates.
pub struct Choice {
    pub game: usize,
    pub decision: usize,
    pub turn: u32,
    pub made: (Kind, Option<String>),
    /// [`taps_attackers`]: the scores here are not to be trusted.
    pub taps: bool,
    /// The first labeling's best line and its lead over the move made, at
    /// the first budget and the second; `None` when they are the same line.
    pub other: Option<Other>,
}

pub struct Other {
    pub kind: Kind,
    pub first: f32,
    pub second: f32,
    /// The move made and the other line in words, the mover's deck, and the
    /// phase.
    pub words: Option<Box<[String; 4]>>,
}

impl Choice {
    /// What the other line gains at the second budget; nothing when the
    /// first labeling kept the move made.
    fn gain(&self) -> f64 {
        self.other.as_ref().map_or(0.0, |o| o.second as f64)
    }
    /// The smaller of the two leads.
    pub fn both(&self) -> f32 {
        self.other.as_ref().map_or(0.0, |o| o.first.min(o.second))
    }
}

#[derive(Default)]
pub struct Ranked {
    pub choices: Vec<Choice>,
    pub games: usize,
    pub diverged: usize,
    /// Labels whose candidates this build does not list as the file does.
    pub unlisted: usize,
    /// Labels whose move was not a candidate.
    pub unscored: usize,
}

impl Ranked {
    /// The disagreements of [`FLOOR`] or more at both budgets, widest first,
    /// without those whose scores [`taps_attackers`] spoils.
    pub fn widest(self) -> Vec<Choice> {
        let mut v: Vec<Choice> = self.choices.into_iter().filter(|c| !c.taps && c.both() >= FLOOR).collect();
        v.sort_by(widest_first);
        v
    }
}

fn widest_first(a: &Choice, b: &Choice) -> std::cmp::Ordering {
    b.both().total_cmp(&a.both()).then((a.game, a.decision).cmp(&(b.game, b.decision)))
}

/// Two candidates nothing tells apart: the same words, and for a cast the
/// same extra costs and manner of casting, which the words can leave out.
fn same_line(a: &[Action], b: &[Action], words: [&str; 2]) -> bool {
    words[0] == words[1] && match (a.last(), b.last()) {
        (Some(Action::CastSpell { additional_costs: x, cast_modifier: m, .. }),
         Some(Action::CastSpell { additional_costs: y, cast_modifier: n, .. })) =>
            m == n && x.len() == y.len() && x.iter().zip(y).all(|(x, y)| std::mem::discriminant(x) == std::mem::discriminant(y)),
        _ => true,
    }
}

pub fn collect(games: &[Game], book: &DeckBook, reg: &CardRegistry, jobs: usize) -> Result<Ranked> {
    let all = Mutex::new(Ranked::default());
    each_game(games, book, reg, jobs, true, |g, names, t| {
        let mut r = Ranked { games: 1, diverged: t.divergence.is_some() as usize, ..Default::default() };
        t.walk(reg, |n, state, player, legal| {
            let Some(l) = games[g].labels.get(&n) else { return };
            let (Some(second), Some(best)) = (&l.second, l.best()) else { return };
            let Some(d) = t.decisions.get(&n) else { r.unlisted += 1; return };
            if d.continues { return; }
            let Some(made) = d.made else { r.unscored += 1; return };
            let (first, second) = (l.candidates[best].1 - l.candidates[made].1, second[best] - second[made]);
            let words = |k: usize| describe(&d.plans[k], state, reg);
            let other = (first > 0.0).then(|| (words(made), words(best)))
                .filter(|(a, b)| !same_line(&d.plans[made], &d.plans[best], [a, b]))
                .map(|(a, b)| Other {
                    kind: kind(&d.plans[best], state, reg).0, first, second,
                    words: (first >= FLOOR).then(|| Box::new([a, b, names[player as usize].clone(),
                        format!("{:?}{}", state.turn.step, if state.active_player() == player { "" } else { " (opponent's)" })])),
                });
            r.choices.push(Choice { game: g, decision: n, turn: l.turn, made: kind(&d.plans[made], state, reg),
                taps: taps_attackers(state, player, legal, reg), other });
        });
        let mut a = all.lock().unwrap();
        a.choices.append(&mut r.choices);
        a.games += r.games;
        a.diverged += r.diverged;
        a.unlisted += r.unlisted;
        a.unscored += r.unscored;
        Ok(())
    })?;
    let mut r = all.into_inner().unwrap();
    // The threads finish in any order.
    r.choices.sort_by_key(|c| (c.game, c.decision));
    Ok(r)
}

/// A mean over choices, with a standard error that takes choices from one
/// pair of decks as dependent.
#[derive(Debug)]
pub struct Mean { pub n: usize, pub clusters: usize, pub mean: f64, pub se: f64 }

pub fn mean<'a>(xs: impl Iterator<Item = (&'a str, f64)>) -> Mean {
    let mut by: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    for (c, x) in xs {
        let e = by.entry(c).or_default();
        e.0 += x;
        e.1 += 1.0;
    }
    let n: f64 = by.values().map(|c| c.1).sum();
    let mean = by.values().map(|c| c.0).sum::<f64>() / n.max(1.0);
    let g = by.len() as f64;
    let ss: f64 = by.values().map(|c| (c.0 - mean * c.1).powi(2)).sum();
    Mean { n: n as usize, clusters: by.len(), mean, se: if g > 1.0 { (g / (g - 1.0) * ss).sqrt() / n } else { f64::INFINITY } }
}

/// What a game's choices are clustered by: in the field its pair of decks (its
/// key without the repetition); in the capsule, whose five decks are the whole
/// population and not a sample, the game itself.
fn cluster(key: &str) -> &str {
    match key.rsplit_once(':') {
        Some((pair, _)) if key.starts_with("field:") => pair,
        _ => key,
    }
}

pub fn report(games: &[Game], book: &DeckBook, reg: &CardRegistry, jobs: usize, top: usize, out: Option<&Path>) -> Result<()> {
    let r = collect(games, book, reg, jobs)?;
    let key = |c: &Choice| cluster(&games[c.game].key);
    println!("{} games ({} diverged), {} choices among scored lines; {} labels skipped for other candidates, {} for an unscored move",
        r.games, r.diverged, r.choices.len(), r.unlisted, r.unscored);
    println!("The first budget picks the other line; gains are the second budget's. Intervals are 95%, clustered by deck pair in the field and by game in the capsule.");
    println!("A disagreement is not a mistake: the teacher is PIMC, and the pilot may see cards it cannot.\n");

    // The artifact's own size: giving up an action to pass, with and without it.
    println!("Left out below: {} choices in a first main phase where rollouts tap attacking creatures for mana",
        r.choices.iter().filter(|c| c.taps).count());
    for (taps, what) in [(true, "there"), (false, "in every other position")] {
        let m = mean(r.choices.iter().filter(|c| c.taps == taps && c.made.0 != Kind::Pass
            && c.other.as_ref().is_some_and(|o| o.kind == Kind::Pass && o.first >= FLOOR)).map(|c| (key(c), c.gain())));
        println!("  gaps of {FLOOR:.2} or more toward passing, {what}: {} with a mean gain of {:+.3} +/- {:.3}", m.n, m.mean, 1.96 * m.se);
    }
    println!();
    let (tainted, kept): (Vec<_>, Vec<_>) = r.choices.iter().partition(|c| c.taps);

    let all = mean(kept.iter().map(|c| (key(c), c.gain())));
    println!("Taking the first budget's pick everywhere gains {:+.5} +/- {:.5} a choice\n", all.mean, 1.96 * all.se);

    println!("By kind, gaps of {FLOOR:.2} or more at the first budget, by total gain");
    println!("{:>7} {:>6} {:>17}  made -> preferred", "n", "favor", "mean gain");
    let mut kinds: BTreeMap<(Kind, Kind), Vec<&Choice>> = BTreeMap::new();
    for &c in &kept {
        if let Some(o) = c.other.as_ref().filter(|o| o.first >= FLOOR) {
            kinds.entry((c.made.0, o.kind)).or_default().push(c);
        }
    }
    let mut rows: Vec<_> = kinds.into_iter().map(|(k, v)| {
        let m = mean(v.iter().map(|c| (key(c), c.gain())));
        (k, v.iter().filter(|c| c.gain() > 0.0).count(), m)
    }).filter(|r| r.2.n >= 20).collect();
    rows.sort_by(|a, b| (b.2.mean * b.2.n as f64).total_cmp(&(a.2.mean * a.2.n as f64)));
    for ((a, b), favor, m) in rows.iter().take(20) {
        println!("{:>7} {:>5.0}% {:+.3} +/- {:.3}  {} -> {}", m.n, 100.0 * *favor as f64 / m.n as f64, m.mean, 1.96 * m.se, a.words(), b.words());
    }

    println!("\nBy card, every time the pilot used it, agreements included, by the interval's low end");
    println!("{:>7} {:>6} {:>17}  move", "n", "groups", "mean gain");
    let mut cards: BTreeMap<(Kind, &str), Vec<&Choice>> = BTreeMap::new();
    for &c in &kept {
        if let Some(name) = &c.made.1 { cards.entry((c.made.0, name)).or_default().push(c); }
    }
    let tested = cards.len();
    let mut rows: Vec<_> = cards.into_iter().map(|(k, v)| (k, mean(v.iter().map(|c| (key(c), c.gain())))))
        .filter(|r| r.1.n >= 30 && r.1.clusters >= 10).collect();
    rows.sort_by(|a, b| (b.1.mean - 1.96 * b.1.se).total_cmp(&(a.1.mean - 1.96 * a.1.se)));
    println!("  ({} of {tested} moves have 30 uses over 10 groups; with that many, a few intervals clear zero by luck)", rows.len());
    for ((k, name), m) in rows.iter().take(20) {
        println!("{:>7} {:>6} {:+.3} +/- {:.3}  {}: {name}", m.n, m.clusters, m.mean, 1.96 * m.se, k.words());
    }

    let mut worst: Vec<&Choice> = kept.iter().copied().filter(|c| c.both() >= FLOOR).collect();
    let hidden = tainted.iter().filter(|c| c.both() >= FLOOR).count();
    worst.sort_by(|a, b| widest_first(a, b));
    println!("\nWidest single disagreements, by the smaller lead ({} of {FLOOR:.2} or more at both, and {hidden} left out)", worst.len());
    println!("{:<15} {:>5} {:>4} {:>6} {:>6}  made | preferred", "game", "dec", "turn", "first", "second");
    let line = |c: &Choice, sep: &str| {
        let o = c.other.as_ref().expect("a gap");
        let w = o.words.as_ref().expect("over the floor");
        (o.first, o.second, w[0].clone() + sep + &w[1], w[2].clone(), w[3].clone())
    };
    for c in worst.iter().take(top) {
        let (a, b, words, _, _) = line(c, " | ");
        println!("{:<15} {:>5} {:>4} {a:>6.3} {b:>6.3}  {words}", games[c.game].key, c.decision + 1, c.turn);
    }
    if let Some(p) = out {
        let mut f = std::io::BufWriter::new(std::fs::File::create(p).with_context(|| format!("creating {}", p.display()))?);
        writeln!(f, "game\tdecision\tturn\tstep\tdeck\tfirst\tsecond\tmade_kind\tbest_kind\tmade\tpreferred")?;
        for c in &worst {
            let (a, b, words, deck, step) = line(c, "\t");
            writeln!(f, "{}\t{}\t{}\t{step}\t{deck}\t{a:.4}\t{b:.4}\t{}\t{}\t{words}", games[c.game].key, c.decision + 1, c.turn,
                c.made.0.words(), c.other.as_ref().expect("a gap").kind.words())?;
        }
        f.flush()?;
        eprintln!("wrote {} rows to {}", worst.len(), p.display());
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::BTreeMap as Map;

    use arcana_ai::search::{MaterialValue, PimcPolicy, StatePolicy, ValueMcPolicy};
    use arcana_core::engine::{new_game, step, EngineYield};

    use super::super::corpus::{Candidate, DeckSource, Ending, Label, Moves};
    use super::super::Decks;
    use super::*;

    /// 200 decisions of `vmc-material` labeled by PIMC at two small budgets,
    /// as `search::teacher_corpus` labels them. At this engine seed both budgets
    /// prefer another move at seven of them; at some seeds they never do.
    pub fn pimc_game(reg: &CardRegistry) -> Game {
        const ENGINE_SEED: u64 = 23;
        let decks = vec![arcana_ai::deckeval::sample_deck(reg, 5), arcana_ai::deckeval::sample_deck(reg, 7)];
        let mut pilots = [1, 2].map(|s| ValueMcPolicy::with_budget(Box::new(MaterialValue), s, 2, 10, 10));
        let mut teachers = [(2, 20), (4, 40)].map(|(s, c)| PimcPolicy::with_budget(3, decks.clone(), s, c, 10));
        let (mut state, mut yld) = new_game(decks.clone(), reg, ENGINE_SEED);
        let (mut acts, mut labels) = (Vec::new(), Map::new());
        while acts.len() < 200 {
            let EngineYield::PendingDecision { player, legal_actions: legal, .. } = yld else { break };
            let a = pilots[player as usize].choose(&state, reg, player, &legal);
            let chosen = legal.iter().position(|x| *x == a).unwrap();
            if legal.len() > 1 {
                let [x, y] = [0, 1].map(|k| teachers[k].score_actions(&state, reg, player, &legal));
                let candidates: Vec<_> = x.iter().map(|s| (match legal.iter().position(|l| *l == s.action) {
                    Some(i) if s.plan.len() == 1 => Candidate::Action(i),
                    _ => Candidate::Play(s.plan.len()),
                }, s.score)).collect();
                labels.insert(acts.len(), Label { player, turn: state.turn.turn_number, legal_len: legal.len(), chosen,
                    value: Some(0.0), candidates, second: Some(y.iter().map(|s| s.score).collect()), phase: None });
            }
            acts.push(chosen);
            (state, yld) = step(state, a, reg);
        }
        Game { key: "capsule:0:0".into(), settings: "pimc 2/20/10".into(), decks: DeckSource::Inline(decks), engine_seed: ENGINE_SEED,
            moves: Moves::Indices(acts), labels, stride: Some(1), ending: Ending::Stopped("cap".into()), second: Some("4/40/10".into()) }
    }

    #[test]
    fn every_choice_of_a_labeled_game_is_listed_and_plays_are_named() {
        let reg = arcana_cards::build_catalog();
        let games = [pimc_game(&reg)];
        let book = DeckBook { field: Decks(Vec::new()), capsule: Decks(Vec::new()) };
        let r = collect(&games, &book, &reg, 1).unwrap();
        assert_eq!((r.games, r.diverged, r.unlisted), (1, 0, 0), "this build lists the teacher's candidates");
        // The pilot's plays are found, though the file has only their first tap.
        let l = &games[0].labels;
        assert!(r.choices.iter().any(|c| l[&c.decision].made_in_file().is_none()
            && matches!(c.made.0, Kind::CastCreature | Kind::CastOther) && c.made.1.is_some()));
        // Each gap is the file's own two scores.
        assert!(r.choices.iter().any(|c| c.both() > 0.0));
        for c in &r.choices {
            if let Some(o) = &c.other {
                let l = &l[&c.decision];
                let b = l.best().unwrap();
                let (first, second) = (&l.candidates, l.second.as_ref().unwrap());
                assert!((0..first.len()).any(|m| first[b].1 - first[m].1 == o.first && second[b] - second[m] == o.second));
            }
        }
        // Another build's candidates are refused, not guessed at.
        let mut other = games;
        let play = other[0].labels.values_mut().flat_map(|l| &mut l.candidates)
            .find_map(|c| match &mut c.0 { Candidate::Play(n) => Some(n), _ => None }).unwrap();
        *play += 1;
        let r = collect(&other, &book, &reg, 1).unwrap();
        assert_eq!(r.unlisted, 1);
    }

    #[test]
    fn the_error_counts_clusters_not_choices() {
        // Two pairs, each repeating one value: ten choices, two observations.
        let m = mean([("a", 1.0), ("b", 0.0)].into_iter().cycle().take(10));
        assert_eq!((m.n, m.clusters, m.mean), (10, 2, 0.5));
        assert!((m.se - 0.5).abs() < 1e-9, "{}", m.se);
        assert_eq!(mean([("a", 1.0), ("a", 0.0)].into_iter()).se, f64::INFINITY, "one pair gives no error");
        assert_eq!((cluster("field:7:20"), cluster("capsule:3:1")), ("field:7", "capsule:3:1"));
    }
}
