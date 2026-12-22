// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! How long reviewing a saved game takes: [`arcana_web::review::score`] on a
//! game file, with the CPU time it took on this thread and what it found.
//! Unoptimized it is some thirty times slower, so run it in release:
//!
//!     REVIEW_GAME=<id>.json.gz [REVIEW_WHOSE=opponent] \
//!       cargo test --release -p arcana-web --test review_cost -- --ignored --nocapture

use std::io::{BufRead, BufReader};
use std::time::Instant;

use arcana_web::review::{score, Checks, Whose};
use arcana_web::savedgame::{SavedGame, Summary};

/// This thread's time on a CPU, in nanoseconds; it does not count time spent
/// waiting for one, so a busy machine moves it less than the clock.
fn cpu_ns() -> u64 {
    std::fs::read_to_string("/proc/thread-self/schedstat").ok()
        .and_then(|s| s.split_whitespace().next()?.parse().ok()).unwrap_or(0)
}

#[test]
#[ignore]
fn reviewing_a_saved_game() {
    let path = std::env::var("REVIEW_GAME").expect("REVIEW_GAME names a saved game");
    let file = std::fs::File::open(&path).unwrap();
    let mut lines = BufReader::new(flate2::read::GzDecoder::new(file)).lines();
    let summary: Summary = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    let game: SavedGame = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    let reg = arcana_cards::build_catalog();
    let whose = if std::env::var("REVIEW_WHOSE").as_deref() == Ok("opponent") { Whose::Opponent } else { Whose::Player };
    let (wall, cpu) = (Instant::now(), cpu_ns());
    let r = score(&summary, &game, &reg, Checks::default(), whose, &mut |_, _| {}).expect("the game replays");
    let cpu = (cpu_ns() - cpu) as f64 / 1e9;
    let rechecked = r.points.iter().filter(|p| p.options[0].longer.is_some()).count();
    println!("{whose:?}: {} moves, {} choices scored at {:?}, {rechecked} of them again at {:?}: {cpu:.1} CPU s ({:.1} s by the clock)",
        game.moves.len(), r.points.len(), r.first, r.longer, wall.elapsed().as_secs_f64());
    println!("marked {}, cleared {}, in doubt {}, failed {}",
        r.points.iter().filter(|p| p.mark.is_some()).count(), r.cleared,
        r.points.iter().filter(|p| p.doubt).count(), r.failed);
}
