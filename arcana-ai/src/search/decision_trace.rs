//! D42 step 4: decision identity on the teacher's path.
//!
//! Plays a fixed panel of games with the production policies and, for each
//! seat, a scorer built from the same constructor and seed that follows
//! `choose`'s own path step by step: a kept plan continues under
//! [`KeptPlan::next`]'s rules, a lone legal action or a lone candidate is
//! taken unscored, and otherwise the pool is scored and the first strict
//! maximum in evaluation order is taken and kept. The scorer therefore draws
//! exactly what production draws, and scores only where production scores.
//! Every decision gives one row; each production choice must equal the
//! scorer's, and the two streams must stand at the same word.
//!
//! A row is tab-separated: `dec`, the set, the game, the decision index, the
//! seat, the deciding policy, the path (`kept`, `only`, `single` or
//! `scored`), the chosen action, the production stream's word position, and,
//! on scored rows, every evaluated candidate in evaluation order as
//! `index|plan|score bits` (index `-` where the policy's scoring keeps none).
//! A game ends with `end`, the set, the game and its decision count; no row
//! carries a result. The `cfg` row names the set and is not compared; the wrapper records
//! the mode, since the frozen tag has no `exact` module.
//!
//! With `DT_EXPECT` naming a trace from another binary, each row is compared
//! with the next row there as it is produced. At the first difference the
//! test prints `difference`, the row index and its kind (`row`, `expected
//! trace ends` or `actual trace ends`), then whichever of the `expected` and
//! `actual` rows exist, and stops.
//!
//! Sets (`DT_SET`):
//! - `capsule`: arm H's pairing, `pair_game`'s schedule on capsule deck
//!   `DT_DECK`, games `DT_FIRST` to `DT_FIRST + DT_COUNT - 1`: `vmc-material`
//!   6/25/10 (side a) against PIMC with 10 candidates in the mirror.
//! - `sampled`: arm I's pairing on the same schedule: `vmc-material` 6/25/10
//!   from the true state (side a) against the same search from sampled worlds.
//! - `field`: block 0 of field pair `DT_PAIR` at base seed `DT_BASE`, the
//!   production four-game schedule of `play_block_with`, `vmc-material`
//!   6/25/10 as pilot A against PIMC with 10 candidates as pilot B.
//!
//! PIMC's samples and rollout cap come from `DT_PIMC` as `samples/cap`,
//! 16/160 when unset; `sampled` has no PIMC seat and refuses it. The `cfg`
//! row names the budget.
//!
//! `CAPSULE_DIR` (capsule, sampled) or `KAGGLE_DECKS` and `CORPUS_MANIFEST`
//! (field) name the decks. Run with `--ignored --exact
//! search::decision_trace::decision_trace --nocapture`.

use super::*;
use crate::deck_corpus::{decks_from_dir, field_manifest_mismatch, playable_decks};
use crate::deckeval_runner::{gauntlet_pairs, BlockDeck, BLOCK_GAMES};
use std::io::BufRead;

/// The deciding policy, production or scorer.
enum Pol {
    Vmc(ValueMcPolicy),
    Pimc(PimcPolicy),
}

/// One evaluated candidate: its index where the scoring keeps one, its
/// actions in order, and its score's bits.
type Cand = (Option<usize>, Vec<Action>, u32);

impl Pol {
    fn vmc(seed: u64) -> Self {
        Pol::Vmc(ValueMcPolicy::with_budget(Box::new(MaterialValue), seed, 6, 25, 10))
    }
    fn vmc_sampled(seed: u64, decks: Vec<DeckList>) -> Self {
        Pol::Vmc(ValueMcPolicy::sampled_with_budget(Box::new(MaterialValue), seed, 6, 25, 10, decks))
    }
    fn pimc(seed: u64, decks: Vec<DeckList>) -> Self {
        let (samples, cap) = pimc_budget();
        Pol::Pimc(PimcPolicy::with_budget(seed, decks, samples, cap, 10))
    }
    fn name(&self) -> &'static str {
        match self {
            Pol::Vmc(p) if p.is_sampled() => "vmc-sampled",
            Pol::Vmc(_) => "vmc",
            Pol::Pimc(_) => "pimc",
        }
    }
    fn word_pos(&self) -> u128 {
        match self {
            Pol::Vmc(p) => p.rng.get_word_pos(),
            Pol::Pimc(p) => p.rng.get_word_pos(),
        }
    }
    fn choose(&mut self, s: &GameState, r: &CardRegistry, d: PlayerId, l: &[Action]) -> Action {
        match self {
            Pol::Vmc(p) => p.choose(s, r, d, l),
            Pol::Pimc(p) => p.choose(s, r, d, l),
        }
    }
    /// `choose`'s path, step by step, returning the path, the action and
    /// the evaluated candidates (empty unless scored).
    fn traced(&mut self, s: &GameState, r: &CardRegistry, d: PlayerId, l: &[Action])
        -> (&'static str, Action, Vec<Cand>) {
        match self {
            Pol::Vmc(p) => {
                if let Some(a) = p.plan.next(s, d, l) { return ("kept", a, Vec::new()); }
                if l.len() <= 1 { return ("only", l[0].clone(), Vec::new()); }
                let pool = p.pool(s, r, d, l);
                if pool.len() <= 1 { return ("single", take(&mut p.plan, &pool[0], s, d), Vec::new()); }
                let scored = p.score_pool(s, r, d, l, pool);
                let (mut best, mut best_avg) = (0usize, f32::NEG_INFINITY);
                for (k, (_, avg)) in scored.iter().enumerate() {
                    if *avg > best_avg { best_avg = *avg; best = k; }
                }
                let cands = scored.iter().map(|(c, v)| (Some(c.index), c.plan.clone(), v.to_bits())).collect();
                ("scored", take(&mut p.plan, &scored[best].0, s, d), cands)
            }
            Pol::Pimc(p) => {
                if let Some(a) = p.plan.next(s, d, l) { return ("kept", a, Vec::new()); }
                if l.len() <= 1 { return ("only", l[0].clone(), Vec::new()); }
                let pool = p.pool(s, r, d, l);
                if pool.len() <= 1 { return ("single", take(&mut p.plan, &pool[0], s, d), Vec::new()); }
                let scored = p.score_pool(s, r, d, pool);
                let mut best = 0usize;
                for i in 1..scored.len() {
                    if scored[i].score > scored[best].score { best = i; }
                }
                p.plan.keep(&scored[best].plan, s, d);
                let cands = scored.iter().map(|c| (None, c.plan.clone(), c.score.to_bits())).collect();
                ("scored", scored[best].action.clone(), cands)
            }
        }
    }
}

/// Prints rows and, given a trace to match, stops at the first difference.
struct Tracer {
    expect: Option<std::io::Lines<std::io::BufReader<std::fs::File>>>,
    rows: u64,
}

impl Tracer {
    fn next_expected(&mut self) -> Option<String> {
        let lines = self.expect.as_mut()?;
        for line in lines {
            let line = line.expect("read DT_EXPECT");
            if line.starts_with("dec\t") || line.starts_with("end\t") {
                return Some(line);
            }
        }
        None
    }
    fn emit(&mut self, row: String) {
        println!("{row}");
        if self.expect.is_some() {
            match self.next_expected() {
                Some(want) if want == row => {}
                Some(want) => {
                    println!("difference\t{}\trow", self.rows);
                    println!("expected\t{want}");
                    println!("actual\t{row}");
                    panic!("D42 step 4: row {} differs from DT_EXPECT", self.rows);
                }
                None => {
                    println!("difference\t{}\texpected trace ends", self.rows);
                    println!("actual\t{row}");
                    panic!("D42 step 4: DT_EXPECT ends before row {}", self.rows);
                }
            }
        }
        self.rows += 1;
    }
    fn finish(&mut self) {
        if self.expect.is_some() {
            if let Some(extra) = self.next_expected() {
                println!("difference\t{}\tactual trace ends", self.rows);
                println!("expected\t{extra}");
                panic!("D42 step 4: DT_EXPECT runs past row {}", self.rows);
            }
        }
    }
}

/// One game: production `players` decide, `scorers` follow, every decision
/// is a row. The cap and the empty-legal-list stop are `play_match`'s.
#[allow(clippy::too_many_arguments)]
fn play(t: &mut Tracer, reg: &CardRegistry, set: &str, game: &str, decks: Vec<Vec<CardId>>,
        engine_seed: u64, mut players: [Pol; 2], mut scorers: [Pol; 2]) {
    let (mut state, mut yld) = new_game(decks, reg, engine_seed);
    let mut n = 0u32;
    loop {
        let (p, legal) = match yld {
            EngineYield::GameOver(_) => break,
            EngineYield::PendingDecision { player, legal_actions, .. } => (player, legal_actions),
        };
        if n >= 4000 || legal.is_empty() {
            break;
        }
        let a = players[p as usize].choose(&state, reg, p, &legal);
        let (path, sa, cands) = scorers[p as usize].traced(&state, reg, p, &legal);
        let pos = players[p as usize].word_pos();
        assert_eq!(a, sa, "{set} {game} decision {n}: production chose apart from the scorer");
        assert_eq!(pos, scorers[p as usize].word_pos(), "{set} {game} decision {n}: the streams parted");
        let cands: Vec<String> = cands.iter()
            .map(|(i, plan, bits)| format!("{}|{plan:?}|{bits:08x}", i.map_or("-".into(), |i| i.to_string())))
            .collect();
        t.emit(format!("dec\t{set}\t{game}\t{n}\t{p}\t{}\t{path}\t{a:?}\t{pos}\t{}",
            players[p as usize].name(), cands.join(";")));
        let (s, y) = step(state, a, reg);
        state = s;
        yld = y;
        n += 1;
    }
    t.emit(format!("end\t{set}\t{game}\t{n}"));
}

/// `deckeval_runner`'s private `mix4`, copied so the block schedule's engine
/// seed is the production one.
fn mix4(a: u64, b: u64, c: u64, d: u64) -> u64 {
    let mut x = a.wrapping_add(0x9E37_79B9_7F4A_7C15);
    for v in [b, c, d] {
        x ^= v.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
    }
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    x
}

fn env_u64(k: &str) -> u64 {
    std::env::var(k).unwrap_or_else(|_| panic!("set {k}")).parse().unwrap_or_else(|_| panic!("{k} is a number"))
}

/// PIMC's budget, `DT_PIMC` as `samples/cap`, 16/160 when unset.
fn pimc_budget() -> (u32, u32) {
    let Ok(v) = std::env::var("DT_PIMC") else { return (16, 160) };
    let (s, c) = v.split_once('/').unwrap_or_else(|| panic!("DT_PIMC {v}: expected samples/cap"));
    let n = |x: &str| x.parse::<u32>().ok().filter(|&n| n > 0).unwrap_or_else(|| panic!("DT_PIMC {v}: expected samples/cap"));
    (n(s), n(c))
}

#[test]
#[ignore]
fn decision_trace() {
    let reg = arcana_cards::build_catalog();
    let set = std::env::var("DT_SET").expect("set DT_SET to capsule, sampled or field");
    let expect = std::env::var("DT_EXPECT").ok().map(|p| {
        std::io::BufReader::new(std::fs::File::open(&p).expect("open DT_EXPECT")).lines()
    });
    let mut t = Tracer { expect, rows: 0 };
    // A blank line first, so libtest's "test ... " prefix ends on it.
    println!();
    match set.as_str() {
        "capsule" | "sampled" => {
            let dir = std::env::var("CAPSULE_DIR").expect("set CAPSULE_DIR");
            let decks: Vec<_> = decks_from_dir(&dir, "PI", &reg).expect("read CAPSULE_DIR")
                .into_iter().filter(|d| d.is_playable(60, 60)).map(|d| d.to_deck()).collect();
            assert_eq!(decks.len(), 5, "the capsule has five playable decks");
            let (k, first, count) = (env_u64("DT_DECK") as usize, env_u64("DT_FIRST"), env_u64("DT_COUNT"));
            let d = decks[k].cards.clone();
            if set == "sampled" {
                assert!(std::env::var("DT_PIMC").is_err(), "the sampled set has no PIMC seat; unset DT_PIMC");
                println!("cfg\t{set}\tdeck {k} {}\tgames {first}..{}", decks[k].name, first + count - 1);
            } else {
                let (s, c) = pimc_budget();
                println!("cfg\t{set}\tdeck {k} {}\tgames {first}..{}\tpimc {s}/{c}", decks[k].name, first + count - 1);
            }
            for g in first..first + count {
                // `pair_game`: side a in seat g % 2, seeds 2g+1 and 2g+2, engine seed g.
                let a_seat = (g % 2) as usize;
                let side_b = |s: u64| if set == "capsule" {
                    Pol::pimc(s, vec![d.clone(), d.clone()])
                } else {
                    Pol::vmc_sampled(s, vec![d.clone(), d.clone()])
                };
                let seat = |a: Pol, b: Pol| if a_seat == 0 { [a, b] } else { [b, a] };
                let players = seat(Pol::vmc(g * 2 + 1), side_b(g * 2 + 2));
                let scorers = seat(Pol::vmc(g * 2 + 1), side_b(g * 2 + 2));
                play(&mut t, &reg, &set, &format!("{k}:{g}"), vec![d.clone(), d.clone()], g, players, scorers);
            }
        }
        "field" => {
            let dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
            let loaded = decks_from_dir(&std::path::Path::new(&dir).join("PI"), "PI", &reg).expect("read KAGGLE_DECKS");
            let decks = playable_decks(&loaded, 60, 60);
            let manifest = std::fs::read_to_string(std::env::var("CORPUS_MANIFEST").expect("set CORPUS_MANIFEST"))
                .expect("read CORPUS_MANIFEST");
            if let Some(why) = field_manifest_mismatch(&decks, &manifest) {
                panic!("the decks are not the manifest's field: {why}");
            }
            let (p, base) = (env_u64("DT_PAIR") as usize, env_u64("DT_BASE"));
            let (i, j) = gauntlet_pairs(decks.len())[p];
            let (s, c) = pimc_budget();
            println!("cfg\tfield\tpair {p} ({i}, {j})\tbase {base}\tblock 0\tpimc {s}/{c}");
            let engine_seed = mix4(base, i as u64, j as u64, 0);
            let deck = |k: BlockDeck| match k {
                BlockDeck::I => (i, engine_seed ^ 0xA5A5_A5A5_A5A5_A5A5),
                BlockDeck::J => (j, engine_seed ^ 0x5A5A_5A5A_5A5A_5A5A),
            };
            for (gk, &(d0, d1, a_seat)) in BLOCK_GAMES.iter().enumerate() {
                let ((k0, seed0), (k1, seed1)) = (deck(d0), deck(d1));
                let seat_decks = vec![decks[k0].cards.clone(), decks[k1].cards.clone()];
                let pilot = |seat: PlayerId, seed: u64| if seat == a_seat {
                    Pol::vmc(seed)
                } else {
                    Pol::pimc(seed, seat_decks.clone())
                };
                let players = [pilot(0, seed0), pilot(1, seed1)];
                let scorers = [pilot(0, seed0), pilot(1, seed1)];
                play(&mut t, &reg, "field", &format!("{p}:{i}-{j}:{gk}"), seat_decks.clone(), engine_seed,
                    players, scorers);
            }
        }
        other => panic!("DT_SET {other}: expected capsule, sampled or field"),
    }
    t.finish();
}
