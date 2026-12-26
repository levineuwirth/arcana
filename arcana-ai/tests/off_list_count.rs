// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Whole games by every bot, to count the actions they send that are off
//! the list ([`arcana_core::off_list`], A8.1). It counts; it asserts nothing.
//!
//!     KAGGLE_DECKS=<decks> CORPUS_MANIFEST=docs/a2-field/manifest-PI.csv \
//!     ARCANA_OFF_LIST=<an empty folder> OFF_GAMES=40 OFF_SECONDS=60 \
//!     cargo test -p arcana-ai --features off-list --test off_list_count -- --ignored --nocapture
//!
//! Each bot plays itself: half of its games with two decks of the
//! manifest's field, half with decks of 24 basic lands and 36 cards drawn
//! from the whole catalog. One in four goes through [`Session`], as on the
//! web, with a random player in a human's seat. A bot stops at `OFF_GAMES`
//! games or after `OFF_SECONDS`. Its thread has its name, which is the
//! first column of both files.

#![cfg(feature = "off-list")]

use arcana_ai::deck_corpus::{decks_from_dir, field_decks, playable_decks};
use arcana_ai::search::{play_match, FlatMonteCarloPolicy, GreedyValuePolicy, IsmctsPolicy,
    MaterialValue, PimcPolicy, RandomStatePolicy, StatePolicy, ValueMcPolicy};
use arcana_ai::session::{Seat, Session, Turn};
use arcana_ai::settings;
use arcana_core::registry::CardRegistry;
use arcana_core::types::CardId;
use rand::{seq::SliceRandom, Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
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

#[test]
#[ignore = "a measurement: set KAGGLE_DECKS, CORPUS_MANIFEST and ARCANA_OFF_LIST"]
fn actions_off_the_list_in_bot_games() {
    let dir = std::path::PathBuf::from(settings::required::<String>("KAGGLE_DECKS")).join("PI");
    let manifest = settings::required::<String>("CORPUS_MANIFEST");
    let games: u64 = settings::or("OFF_GAMES", 40);
    let limit = Duration::from_secs(settings::or("OFF_SECONDS", 60));
    let base: u64 = settings::or("OFF_BASE", 71_000);
    assert!(!settings::is_registered_seed(base), "a measurement must not play at a registered seed");

    let reg = &arcana_cards::build_catalog();
    let loaded = decks_from_dir(&dir, "PI", reg).expect("read the decks");
    let text = std::fs::read_to_string(&manifest).expect("read CORPUS_MANIFEST");
    let field = &field_decks(playable_decks(&loaded, 60, 60), &text).expect("the manifest's field");
    let named = |n: &str| reg.card_id_by_name(n).expect(n);
    let basics = &["Plains", "Island", "Swamp", "Mountain", "Forest"].map(named);
    let spells = &spells(reg);
    println!("{} decks in the field, {} cards to draw from", field.len(), spells.len());

    std::thread::scope(|scope| {
        for name in BOTS {
            std::thread::Builder::new().name(format!("bot: {name}")).stack_size(64 << 20).spawn_scoped(scope, move || {
                let (start, mut played, mut broke) = (Instant::now(), 0, 0);
                while played < games && start.elapsed() < limit {
                    let seed = base + played;
                    let mut rng = ChaCha8Rng::seed_from_u64(seed);
                    let decks: Vec<Vec<CardId>> = (0..2).map(|_| if played % 2 == 0 {
                        field.choose(&mut rng).expect("a deck").cards.clone()
                    } else {
                        catalog_deck(basics, spells, &mut rng)
                    }).collect();
                    // A card that panics ends its game, not the count.
                    let game = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let (mut a, mut b) = (bot(name, seed ^ 0xA5A5, &decks), bot(name, seed ^ 0x5A5A, &decks));
                        if played % 8 >= 6 {
                            session_game(decks.clone(), reg, seed, b);
                        } else {
                            play_match(decks.clone(), reg, seed, &mut [a.as_mut(), b.as_mut()], 1500);
                        }
                    }));
                    broke += u64::from(game.is_err());
                    played += 1;
                }
                arcana_core::off_list::flush();
                println!("{name}: {played} games, {broke} ended by a panic, {} s", start.elapsed().as_secs());
            }).expect("a thread");
        }
    });
}
