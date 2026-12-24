// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The engine's list of creature types (`arcana_core::types::CREATURE_TYPES`,
//! CR 205.3m) against the catalog (A1.5ir). An effect that sets a creature's
//! types replaces its creature types and leaves its other subtypes
//! (CR 205.1a), so the engine has to know which is which. A new set can
//! bring a creature type the list lacks; this names it. Both faces of a card
//! are read, and every token the behavioral probes reach.

use std::collections::BTreeSet;

use arcana_core::behavioral::token_definitions;
use arcana_core::registry::{AlternateFace, CardRegistry};
use arcana_core::types::{is_creature_type, SubtypeSet, TypeLine};

/// The subtypes of the other card types a creature card or token can also
/// have (CR 205.3g, 205.3h, 205.3i).
const OTHERS: [&str; 54] = [
    // Artifact types.
    "Attraction", "Blood", "Bobblehead", "Book", "Clue", "Communicator", "Contraption", "Equipment",
    "Food", "Fortification", "Gold", "Heartwood", "Incubator", "Infinity", "Junk", "Lander", "Map",
    "Mutagen", "Powerstone", "Spacecraft", "Stone", "Treasure", "Vehicle", "Vibranium",
    // Enchantment types.
    "Aura", "Background", "Cartouche", "Case", "Class", "Curse", "Plan", "Role", "Room", "Rune",
    "Saga", "Shard", "Shrine",
    // Land types.
    "Cave", "Desert", "Forest", "Gate", "Island", "Lair", "Locus", "Mine", "Mountain", "Plains",
    "Planet", "Power-Plant", "Sphere", "Swamp", "Tower", "Town", "Urza's",
];

/// One card is not read: a playtest card whose creature type is a land type
/// in the rules.
const NOT_READ: [&str; 1] = ["Swarm of Locus"];

/// Pure creature cards in the catalog when the guard was written: see the
/// test's floor.
const FLOOR: usize = 8_000;

/// And the other faces that are creatures.
const FACES: usize = 250;

/// What is wrong with the subtypes of one card or token, if anything.
fn fault(reg: &CardRegistry, types: TypeLine, subtypes: &SubtypeSet) -> Option<String> {
    let text = |id| reg.interner().resolve(id).unwrap_or("?").to_string();
    let creature = types.is_creature() || types.has(TypeLine::KINDRED);
    let only = types.0 & !(TypeLine::CREATURE | TypeLine::KINDRED) == 0;
    let mut wrong: BTreeSet<String> = BTreeSet::new();
    for s in subtypes.iter() {
        let listed = is_creature_type(s);
        let other = OTHERS.contains(&text(s).as_str());
        if creature && only && !listed {
            wrong.insert(format!("{} is not in CREATURE_TYPES", text(s)));
        } else if creature && !listed && !other && !types.is_planeswalker() {
            wrong.insert(format!("{} is neither a creature type nor one of the other card types'", text(s)));
        } else if !creature && listed {
            wrong.insert(format!("{} is a creature type on a card that is no creature", text(s)));
        }
    }
    (!wrong.is_empty()).then(|| wrong.into_iter().collect::<Vec<_>>().join("; "))
}

#[test]
fn every_creature_subtype_in_the_catalog_is_a_listed_creature_type() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let text = |id| reg.interner().resolve(id).unwrap_or("?").to_string();
    let (mut pure, mut faces, mut wrong) = (0, 0, BTreeSet::new());
    // Card ids start at 1.
    for card in 0..=reg.len() as u32 {
        let Some(def) = reg.get(card) else { continue };
        if NOT_READ.contains(&text(def.name).as_str()) { continue; }
        let c = &def.base_characteristics;
        if c.types == TypeLine(TypeLine::CREATURE) { pure += 1; }
        if let Some(why) = fault(&reg, c.types, &c.subtypes) {
            wrong.insert(format!("{}: {why}", text(def.name)));
        }
        // The other face of a double-faced card or an Adventure.
        let face = def.alternate_face.as_ref().map(|other| match other {
            AlternateFace::Adventure(f) | AlternateFace::Mdfc(f) | AlternateFace::Split(f)
            | AlternateFace::Transform(f) => f,
        });
        if let Some(face) = face {
            let c = &face.characteristics;
            if c.types.is_creature() { faces += 1; }
            if let Some(why) = fault(&reg, c.types, &c.subtypes) {
                wrong.insert(format!("{}, its face {}: {why}", text(def.name), text(face.name)));
            }
        }
        for token in &token_definitions(&reg, card).tokens {
            if let Some(why) = fault(&reg, token.types, &token.subtypes) {
                wrong.insert(format!("{}, its {} token: {why}", text(def.name), text(token.name)));
            }
        }
    }
    if let Ok(path) = std::env::var("CREATURE_TYPE_RECORD") {
        std::fs::write(path, wrong.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    }
    eprintln!("{pure} creature cards and {faces} creature faces read");
    assert!(pure >= FLOOR, "{pure} creature cards were read, under {FLOOR}");
    assert!(faces >= FACES, "{faces} creature faces were read, under {FACES}");
    assert!(wrong.is_empty(), "{} cards or tokens:\n{}", wrong.len(),
        wrong.iter().cloned().collect::<Vec<_>>().join("\n"));
}
