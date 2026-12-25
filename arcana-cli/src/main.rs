// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Arcana developer CLI.

mod debugger;
mod replay;
mod bench;
mod inspect;
mod luck;
mod play;

use anyhow::Result;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("selfplay") => replay::selfplay(&args),
        Some("replay") => replay::run(args.get(2)),
        Some("eval") => replay::eval(&args),
        Some("arena") => replay::arena(&args),
        Some("inspect") => inspect::run(&args[2..]),
        Some("play") => play::play(&args),
        Some("luck") => luck::run(&args[2..]),
        _ => {
            println!("Arcana CLI — developer tools");
            println!("  play [--p0 KIND] [--p1 KIND] [--seed N]            interactive game (KIND: human|snappy|pimc|mc|random)");
            println!("  selfplay <out.json> [seed] [mc|pimc|ismcts|random]  play a game, write a GameRecord");
            println!("  replay   <record.json>                              re-derive + render a recorded game");
            println!("  inspect  <shard.tsv|record.json>... [--check]       step through recorded games with the teacher's scores");
            println!("  luck --deck0 FILE --deck1 FILE --seed BASE [--games N]  bot games with each deal and draw priced against what could have come");
            println!("  eval [--policy mc|pimc|ismcts --rollouts N --games K --cap N --candidates N]  search vs random win-rate");
            println!("  arena [--games K --rollouts N --cap N --candidates N]  round-robin tournament (random/flatMC/pimc)");
            Ok(())
        }
    }
}
