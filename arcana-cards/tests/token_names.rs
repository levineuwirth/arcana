// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A token whose card gives it no name is named for all its subtypes, in the
//! order printed: a "Human Soldier creature token" is a Human Soldier, not a
//! Soldier (CR 111.4; A1.5ei). A token "named Festering Goblin" has that
//! name. The generator's prompt named a token after "its primary subtype",
//! so some two hundred cards did.

use arcana_core::behavioral::token_definitions;
use arcana_core::registry::CardRegistry;

/// Whether `name` is some of `subtypes` and not all of them: one of them, or
/// several joined by spaces in any order.
fn names_part_of(name: &str, subtypes: &[&str]) -> bool {
    fn joins(name: &str, left: &[&str], used: usize, all: usize) -> bool {
        if name.is_empty() {
            return used > 0 && used < all;
        }
        left.iter().enumerate().any(|(i, sub)| {
            let rest = match name.strip_prefix(sub) {
                Some("") => "",
                Some(rest) if rest.starts_with(' ') => &rest[1..],
                _ => return false,
            };
            let mut others = left.to_vec();
            others.remove(i);
            joins(rest, &others, used + 1, all)
        })
    }
    subtypes.len() >= 2 && joins(name, subtypes, 0, subtypes.len())
}

/// Distinct (card, token) pairs the probes found when the guard was written: 1,610.
const FLOOR: usize = 1_500;

#[test]
fn the_rule_reads_a_name_against_its_subtypes() {
    assert!(names_part_of("Soldier", &["Human", "Soldier"]));
    assert!(names_part_of("Human", &["Human", "Soldier"]));
    assert!(names_part_of("Squirrel Scion", &["Eldrazi", "Scion", "Squirrel"]));
    assert!(!names_part_of("Human Soldier", &["Human", "Soldier"]));
    assert!(!names_part_of("Soldier Human", &["Human", "Soldier"]));
    assert!(!names_part_of("Soldier", &["Soldier"]));
    assert!(!names_part_of("Stangg Twin", &["Human", "Warrior"]));
    assert!(names_part_of("Time Lord", &["Doctor", "Time Lord"]));
}

/// Every token a registered card's abilities make, as the behavioral probes
/// run them. The count has a floor so that a probe that stops finding
/// tokens fails here and does not pass with nothing to check.
///
/// Not judged here: a token the probes do not reach (a branch the resolver
/// did not take, a mode, a token made by the engine), and a token that
/// lacks one of its printed subtypes altogether, which is then named for
/// all the subtypes it has.
#[test]
fn no_token_is_named_for_part_of_its_subtypes() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let text = |id| reg.interner().resolve(id).unwrap_or("?").to_string();
    let mut lines = std::collections::BTreeSet::new();
    let mut unwalked = 0;
    // Card ids start at 1.
    for card in 0..=reg.len() as u32 {
        let Some(def) = reg.get(card) else { continue };
        let found = token_definitions(&reg, card);
        unwalked += found.unwalked;
        for token in &found.tokens {
            let name = text(token.name);
            let mut subtypes: Vec<String> = token.subtypes.0.iter().map(|s| text(*s)).collect();
            subtypes.sort();
            let part = names_part_of(&name, &subtypes.iter().map(String::as_str).collect::<Vec<_>>());
            lines.insert((text(def.name), name, subtypes.join(" "), part));
        }
    }
    if let Ok(path) = std::env::var("TOKEN_NAME_RECORD") {
        let record: String = lines.iter()
            .map(|(card, name, subtypes, part)| {
                format!("{card}\t{name}\t{subtypes}\t{}\n", if *part { "part" } else { "ok" })
            })
            .collect();
        std::fs::write(path, record).unwrap();
    }
    assert_eq!(unwalked, 0, "Effect::walk misses a variant that carries a token");
    assert!(lines.len() >= FLOOR, "the probes found {} tokens, under {FLOOR}", lines.len());
    let wrong: Vec<String> = lines.iter()
        .filter(|l| l.3)
        .map(|(card, name, subtypes, _)| format!("{card}: \"{name}\" names a token with the subtypes {subtypes}"))
        .collect();
    assert!(wrong.is_empty(), "{} tokens:\n{}", wrong.len(), wrong.join("\n"));
}

/// A token its card names has that name, whatever its subtypes: "create a
/// 1/1 black Zombie Goblin creature token named Festering Goblin".
#[test]
fn a_token_its_card_names_has_that_name() {
    const GIVEN: [(&str, &str); 6] = [
        ("Boris Devilboon", "Minor Demon"),
        ("Goldmeadow Lookout", "Goldmeadow Harrier"),
        ("Koma and Toski, Compleated", "Toski's Coil"),
        ("Skirk Ridge Exhumer", "Festering Goblin"),
        ("Sliversmith", "Metallic Sliver"),
        ("Tuktuk the Explorer", "Tuktuk the Returned"),
    ];
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let mut wrong = Vec::new();
    for (card, given) in GIVEN {
        let id = reg.card_id_by_name(card).unwrap_or_else(|| panic!("{card} is not registered"));
        let names: Vec<&str> = token_definitions(&reg, id).tokens.iter()
            .map(|t| reg.interner().resolve(t.name).unwrap_or("?"))
            .collect();
        if names.is_empty() || names.iter().any(|n| *n != given) {
            wrong.push(format!("{card}: {names:?}, not \"{given}\""));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
