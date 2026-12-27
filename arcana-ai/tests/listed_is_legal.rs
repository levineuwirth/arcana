// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Every action on the list is legal (A8.1): `legal_actions` offers nothing
//! that `check_action` refuses. In a build with debug assertions
//! `legal_actions` asks that of every list it makes, so every test that plays
//! does too. The games here have cards of the whole catalog, which most tests
//! don't.
//!
//! The large run also asks it inside the searches of the seven bots:
//!
//!     KAGGLE_DECKS=<decks> CORPUS_MANIFEST=docs/a2-field/manifest-PI.csv \
//!     CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true GAMES=40 SECONDS=60 \
//!     cargo test --release -p arcana-ai --test listed_is_legal -- --ignored --nocapture
//!
//! Each bot plays itself: half of its games with two decks of the
//! manifest's field, half with decks of 24 basic lands and 36 cards drawn
//! from the whole catalog. One in four goes through [`Session`], as on the
//! web, with a random player in a human's seat. A bot stops at `GAMES`
//! games or after `SECONDS`.

use arcana_ai::deck_corpus::{decks_from_dir, field_decks, playable_decks};
use arcana_ai::search::{play_match, FlatMonteCarloPolicy, GreedyValuePolicy, IsmctsPolicy,
    MaterialValue, PimcPolicy, RandomStatePolicy, StatePolicy, ValueMcPolicy};
use arcana_ai::session::{Seat, Session, Turn};
use arcana_ai::settings;
use arcana_core::actions::Action;
use arcana_core::legal_actions::check_action;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, PlayerId};
use rand::{seq::SliceRandom, Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const BOTS: [&str; 7] = ["random", "greedy", "vmc", "vmc sampled", "flat mc", "pimc", "ismcts"];

fn bot(name: &str, seed: u64, decks: &[Vec<CardId>]) -> Box<dyn StatePolicy> {
    let value = || Box::new(MaterialValue);
    match name {
        "random" => Box::new(RandomStatePolicy::new(seed)),
        "greedy" => Box::new(GreedyValuePolicy::new(value(), seed)),
        "vmc" => Box::new(ValueMcPolicy::with_budget(value(), seed, 3, 25, 8)),
        "vmc sampled" => Box::new(ValueMcPolicy::sampled_with_budget(value(), seed, 3, 25, 8, decks.to_vec())),
        "flat mc" => Box::new(FlatMonteCarloPolicy::with_budget(seed, 3, 40, 8)),
        "pimc" => Box::new(PimcPolicy::with_budget(seed, decks.to_vec(), 3, 40, 8)),
        "ismcts" => Box::new(IsmctsPolicy::with_budget(seed, decks.to_vec(), 12, 40, 8)),
        _ => unreachable!("{name}"),
    }
}

/// Every card with a mana cost.
fn spells(reg: &CardRegistry) -> Vec<CardId> {
    let mut ids: Vec<CardId> = reg.iter()
        .filter(|(_, d)| d.base_characteristics.mana_cost.is_some())
        .map(|(id, _)| id).collect();
    ids.sort_unstable();
    ids
}

fn catalog_deck(basics: &[CardId], spells: &[CardId], rng: &mut ChaCha8Rng) -> Vec<CardId> {
    let mut deck: Vec<CardId> = (0..24).map(|i| basics[i % basics.len()]).collect();
    deck.extend(spells.choose_multiple(rng, 36));
    deck
}

/// A game as the web plays it, a random player in the human's seat.
fn session_game(decks: Vec<Vec<CardId>>, reg: &CardRegistry, seed: u64, bot: Box<dyn StatePolicy>) {
    let mut session = Session::new(decks, reg, vec![Seat::Human, Seat::Bot(bot)], seed);
    let mut rng = ChaCha8Rng::seed_from_u64(seed ^ 0x33);
    for _ in 0..1500 {
        match session.advance() {
            Turn::GameOver(_) => return,
            Turn::AwaitingHuman { legal, .. } => {
                let real: Vec<_> = legal.iter().filter(|a| !a.is_concede()).cloned().collect();
                session.apply(real[rng.gen_range(0..real.len())].clone());
            }
        }
    }
}

fn kind(a: &Action) -> &'static str {
    match a {
        Action::CastSpell { .. } => "cast",
        Action::ActivateAbility { .. } => "activation",
        Action::PlayLand { .. } => "land",
        Action::DeclareAttackers { attackers } if !attackers.is_empty() => "attack",
        Action::DeclareBlockers { blockers } if !blockers.is_empty() => "block",
        Action::AssignCombatDamage { .. } => "damage",
        Action::SubmitResolutionChoice { .. } => "choice",
        _ => "other",
    }
}

/// A player that asks the check about all it is offered.
struct Checking<'a> { player: Box<dyn StatePolicy>, asked: &'a AtomicU64, kinds: BTreeSet<&'static str> }

impl StatePolicy for Checking<'_> {
    fn choose(&mut self, s: &GameState, reg: &CardRegistry, decider: PlayerId, legal: &[Action]) -> Action {
        for a in legal {
            if let Err(why) = check_action(s, a, reg) { panic!("on the list and not legal: {why}: {a:?}"); }
            self.kinds.insert(kind(a));
        }
        self.asked.fetch_add(legal.len() as u64, Ordering::Relaxed);
        self.player.choose(s, reg, decider, legal)
    }
}

fn basics(reg: &CardRegistry) -> Vec<CardId> {
    ["Plains", "Island", "Swamp", "Mountain", "Forest"].iter().map(|n| reg.card_id_by_name(n).expect(n)).collect()
}

/// Random play with cards of the whole catalog.
#[test]
fn every_listed_action_is_legal() {
    let reg = &arcana_cards::build_catalog();
    let (basics, spells, asked) = (&basics(reg), &spells(reg), &AtomicU64::new(0));
    let kinds: BTreeSet<&str> = std::thread::scope(|scope| {
        let lanes: Vec<_> = (0..4u64).map(|lane| std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, move || {
            let mut kinds = BTreeSet::new();
            for seed in (81_000 + lane..81_064).step_by(4) {
                let mut rng = ChaCha8Rng::seed_from_u64(seed);
                let decks = (0..2).map(|_| catalog_deck(basics, spells, &mut rng)).collect();
                let mut seats = [1, 2].map(|n| Checking {
                    player: Box::new(RandomStatePolicy::new(seed ^ n)), asked, kinds: BTreeSet::new() });
                let [a, b] = &mut seats;
                play_match(decks, reg, seed, &mut [a, b], 1500);
                for seat in seats { kinds.extend(seat.kinds); }
            }
            kinds
        }).expect("a thread")).collect();
        lanes.into_iter().flat_map(|l| l.join().expect("no listed action is refused")).collect()
    });
    let asked = asked.load(Ordering::Relaxed);
    println!("{asked} listed actions, of the kinds {kinds:?}");
    assert!(asked > 20_000, "only {asked} listed actions were asked about");
    for wanted in ["cast", "activation", "land", "attack", "block", "choice"] {
        assert!(kinds.contains(wanted), "no {wanted} was offered: {kinds:?}");
    }
}

#[test]
#[ignore = "a long run: set KAGGLE_DECKS and CORPUS_MANIFEST"]
fn every_action_listed_to_the_bots_is_legal() {
    assert!(cfg!(debug_assertions), "the lists inside the searches are checked only with debug assertions");
    let dir = std::path::PathBuf::from(settings::required::<String>("KAGGLE_DECKS")).join("PI");
    let manifest = settings::required::<String>("CORPUS_MANIFEST");
    let games: u64 = settings::or("GAMES", 40);
    let limit = Duration::from_secs(settings::or("SECONDS", 60));
    let base: u64 = settings::or("BASE", 71_000);
    assert!(!settings::is_registered_seed(base), "a measurement must not play at a registered seed");

    let reg = &arcana_cards::build_catalog();
    let loaded = decks_from_dir(&dir, "PI", reg).expect("read the decks");
    let text = std::fs::read_to_string(&manifest).expect("read CORPUS_MANIFEST");
    let field = &field_decks(playable_decks(&loaded, 60, 60), &text).expect("the manifest's field");
    let (basics, spells, asked) = (&basics(reg), &spells(reg), &AtomicU64::new(0));
    let broken = &AtomicU64::new(0);
    println!("{} decks in the field, {} cards to draw from", field.len(), spells.len());

    std::thread::scope(|scope| {
        for name in BOTS {
            std::thread::Builder::new().name(format!("bot: {name}")).stack_size(64 << 20).spawn_scoped(scope, move || {
                let (start, mut played) = (Instant::now(), 0);
                while played < games && start.elapsed() < limit {
                    let seed = base + played;
                    let mut rng = ChaCha8Rng::seed_from_u64(seed);
                    let decks: Vec<Vec<CardId>> = (0..2).map(|_| if played % 2 == 0 {
                        field.choose(&mut rng).expect("a deck").cards.clone()
                    } else {
                        catalog_deck(basics, spells, &mut rng)
                    }).collect();
                    // A panic ends its game, not the run, and fails it at the end.
                    let game = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if played % 8 >= 6 {
                            session_game(decks.clone(), reg, seed, bot(name, seed ^ 0x5A5A, &decks));
                        } else {
                            let [mut a, mut b] = [0xA5A5, 0x5A5A].map(|n| Checking {
                                player: bot(name, seed ^ n, &decks), asked, kinds: BTreeSet::new() });
                            play_match(decks.clone(), reg, seed, &mut [&mut a, &mut b], 1500);
                        }
                    }));
                    if game.is_err() {
                        println!("{name}: a panic at seed {seed}");
                        broken.fetch_add(1, Ordering::Relaxed);
                    }
                    played += 1;
                }
                println!("{name}: {played} games in {} s", start.elapsed().as_secs());
            }).expect("a thread");
        }
    });
    println!("{} listed actions, besides those in the searches", asked.load(Ordering::Relaxed));
    assert_eq!(broken.load(Ordering::Relaxed), 0, "games ended by a panic");
}
