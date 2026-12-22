// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Every registered card face has its printed mana cost, colors, power,
//! toughness, loyalty, defense and type line (A1.5fh, A1.5fr).
//!
//! `printed_faces.tsv` is written by `arcana-gen/scripts/printed_faces.py`.

use std::collections::{BTreeSet, HashMap};

use arcana_core::actions::{Action, CastModifier};
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::NULL_OBJECT_ID;
use arcana_core::registry::{AlternateFace, CardRegistry, EntersWithSpec};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor, PtValue, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

/// Faces whose printed cost has a symbol the engine lacks: {C/P}, {HW}, {L}.
const INEXPRESSIBLE: [&str; 3] = ["Kozilek, Compleated", "Little Girl", "Keeper of the Crown"];

/// The symbols of a cost in a fixed order; `{B}{R}` and `{R}{B}` are one cost.
fn symbols(cost: &str) -> Vec<&str> {
    let mut symbols: Vec<_> = cost.split_inclusive('}').collect();
    symbols.sort();
    symbols
}

/// Faces whose printed power, toughness or loyalty varies (`*`, `1+*`, `X`)
/// and that are registered with a number in its place (A1.5fr). Drop a face
/// from the list when it gets its `*`.
const NUMBER_FOR_A_STAR: [&str; 48] = [
    "Aetherwing, Golden-Scale Flagship", "Allosaurus Rider", "Altar Golem", "Angry Mob",
    "Ashaya, Soul of the Wild", "Assquatch", "B.O.B. (Bevy of Beebles)", "Bad Ass", "Barrowgoyf",
    "Body of Knowledge", "Cantivore", "Chameleon Spirit", "Dauntless Dourbark", "Doubtless One", "Dumb Ass",
    "Dungeon Master", "Faerie Swarm", "Fraction Jackson", "Geist-Honored Monk", "Kalonian Twingrove",
    "Karn, Legacy Reforged", "Katilda, Dawnhart Martyr", "Kithkin Rabble", "Knight of the Widget",
    "Korlash, Heir to Blackblade", "Little Girl", "Master of Etherium", "Mastercraft Raptor",
    "Molimo, Maro-Sorcerer", "Monstrous War-Leech", "Mwonvuli Ooze", "Nameless Race", "Necrogoyf",
    "Neo Exdeath, Dimension's End", "Nissa, Steward of Elements", "Pack Rat", "Personal Decoy",
    "Reckless One", "Rimefeather Owl", "Roxi, Publicist to the Stars", "Sharpshooter Elf", "Shellephant",
    "Sunbird Effigy", "Tarmogoyf", "Towering Gibbon", "Tymaret, Chosen from Death", "Wretched Bonemass",
    "Zurgo's Vanguard",
];

/// A printed number, or `*` for one that varies ("*", "1+*", "X").
fn number(printed: &str) -> String {
    match printed.parse::<i32>() {
        Ok(n) => n.to_string(),
        Err(_) if printed.is_empty() => String::new(),
        Err(_) => "*".into(),
    }
}

fn pt(value: Option<PtValue>) -> String {
    match value {
        None => String::new(),
        Some(PtValue::Fixed(n)) => n.to_string(),
        Some(_) => "*".into(),
    }
}

/// Faces registered with another type line than the printed one, and the
/// line each is registered with. Drop a face when it gets its printed line.
const TYPE_LINE_READ_AS: [(&str, &str); 9] = [
    // "is also a Cleric, Rogue, Warrior, and Wizard" defines its characteristics
    // in every zone, and is registered as four more subtypes.
    ("Stonework Packbeast", "Artifact Creature — Beast Cleric Rogue Warrior Wizard"),
    ("Veteran Adventurer", "Creature — Human Cleric Rogue Warrior Wizard"),
    ("Burakos, Party Leader", "Legendary Creature — Orc Cleric Rogue Warrior Wizard"),
    // "As long as it's on the battlefield, it's a land": the back of a battle is nowhere else.
    ("Awakened Skyclave", "Land Creature — Elemental"),
    // Vehicles with nothing yet to make them creatures: living metal, and crew on a back face.
    ("Flamewar, Streetwise Operative", "Legendary Artifact Creature — Vehicle"),
    ("Aetherwing, Golden-Scale Flagship", "Legendary Artifact Creature — Vehicle"),
    // Printed "Turtle and/or Elephant" and "Human?".
    ("Shellephant", "Creature — Turtle Elephant"),
    ("The Good Time Sleuth", "Legendary Creature — Human"),
    // Printed across two cards: "The Biggest, Baddest, Nastiest, Scariest Creature You'll Ever See".
    ("B.F.M. (Big Furry Monster)", "Creature"),
];

/// Subtypes of more than one word: Time Lord (CR 205.3m), and three from
/// playtest and holiday cards.
const LONG_SUBTYPES: [&str; 4] = ["Time Lord", "Control Point", "Dungeon Master", "Lady of Proper Etiquette"];

/// A type line as the engine holds it: card types, supertypes and subtypes.
/// `Err` names a word before the dash that is neither kind of type.
fn type_line(line: &str) -> Result<(u16, u8, BTreeSet<String>), String> {
    let (left, right) = line.split_once(" — ").unwrap_or((line, ""));
    let (mut types, mut supertypes) = (0, 0);
    for word in left.split(' ') {
        match word {
            "Creature" => types |= TypeLine::CREATURE,
            "Instant" => types |= TypeLine::INSTANT,
            "Sorcery" => types |= TypeLine::SORCERY,
            "Enchantment" => types |= TypeLine::ENCHANTMENT,
            "Artifact" => types |= TypeLine::ARTIFACT,
            "Land" => types |= TypeLine::LAND,
            "Planeswalker" => types |= TypeLine::PLANESWALKER,
            "Kindred" => types |= TypeLine::KINDRED,
            "Battle" => types |= TypeLine::BATTLE,
            "Basic" => supertypes |= SupertypeSet::BASIC,
            "Legendary" => supertypes |= SupertypeSet::LEGENDARY,
            "Snow" => supertypes |= SupertypeSet::SNOW,
            "World" => supertypes |= SupertypeSet::WORLD,
            // The Hero's Path promotional cards; the engine has no such type.
            "Hero" => {}
            other => return Err(format!("{other:?} in {line:?}")),
        }
    }
    let mut right = right.to_string();
    for long in LONG_SUBTYPES {
        right = right.replace(long, &long.replace(' ', "_"));
    }
    Ok((types, supertypes, right.split_whitespace().map(|s| s.replace('_', " ")).collect()))
}

#[test]
fn every_card_face_is_registered_as_printed() {
    let mut printed: HashMap<(&str, &str), Vec<[&str; 7]>> = HashMap::new();
    for line in include_str!("printed_faces.tsv").lines() {
        let [card, face, facts @ ..] = &line.split('\t').collect::<Vec<_>>()[..] else { panic!("{line:?}") };
        printed.entry((card, if face.is_empty() { card } else { face })).or_default()
            .push(facts.try_into().expect(line));
    }
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let name = |id| reg.interner().resolve(id).expect("an interned name");

    let (mut unlisted, mut wrong, mut starred, mut read_as) =
        (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for (_, card) in reg.iter() {
        let defense: u32 = card.enters_with.iter().map(|spec| match spec {
            EntersWithSpec::Counters { kind: CounterKind::Defense, count } => *count,
            _ => 0,
        }).sum();
        let mut faces = vec![(name(card.name), &card.base_characteristics, defense)];
        if let Some(AlternateFace::Adventure(f) | AlternateFace::Mdfc(f) | AlternateFace::Split(f)
            | AlternateFace::Transform(f)) = &card.alternate_face
        {
            faces.push((name(f.name), &f.characteristics, 0));
        }
        for (face, c, defense) in faces {
            let Some(printings) = printed.get(&(name(card.name), face)) else {
                // Arena's rebalanced cards are not in the Scryfall file.
                if !name(card.name).starts_with("A-") { unlisted.insert(face); }
                continue;
            };
            // No cost cannot be paid (CR 118.6), but an empty one is free.
            let cost = match &c.mana_cost {
                None => String::new(),
                Some(c) if c.components.is_empty() => "free".into(),
                Some(c) => c.to_string(),
            };
            let colors: String = [(Color::White, 'W'), (Color::Blue, 'U'), (Color::Black, 'B'),
                (Color::Red, 'R'), (Color::Green, 'G')].into_iter()
                .filter(|(color, _)| c.colors.contains(*color)).map(|(_, letter)| letter).collect();
            let mut check = |what: &str, got: String, want: &dyn Fn(&[&str; 7]) -> String| {
                let want: Vec<_> = printings.iter().map(want).collect();
                if want.contains(&got) { return; }
                if want.iter().all(|w| w == "*") {
                    starred.insert(face);
                } else {
                    wrong.insert(format!("{face}: {what} {got:?}, printed {want:?}"));
                }
            };
            if !INEXPRESSIBLE.contains(&face) {
                check("cost", symbols(&cost).concat(), &|p| symbols(p[0]).concat());
            }
            check("colors", colors, &|p| p[1].into());
            check("power", pt(c.power), &|p| number(p[2]));
            check("toughness", pt(c.toughness), &|p| number(p[3]));
            check("loyalty", c.loyalty.map_or(String::new(), |n| n.to_string()), &|p| number(p[4]));
            check("defense", if defense == 0 { String::new() } else { defense.to_string() }, &|p| number(p[5]));

            let got = (c.types.0, c.supertypes.0, c.subtypes.iter().map(|s| name(s).to_string()).collect());
            let lines: Vec<&str> = printings.iter().map(|p| p[6]).collect();
            let as_printed = lines.iter().any(|line| type_line(line) == Ok(got.clone()));
            match TYPE_LINE_READ_AS.iter().find(|(f, _)| *f == face) {
                None if as_printed => {}
                Some((_, line)) if !as_printed && type_line(line) == Ok(got.clone()) => { read_as.insert(face); }
                listed => {
                    wrong.insert(format!("{face}: type line {got:?}, printed {lines:?}, listed as read {:?}",
                        listed.map(|(_, line)| line)));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(starred, BTreeSet::from(NUMBER_FOR_A_STAR), "the faces with a number for a printed `*`");
    assert_eq!(read_as, TYPE_LINE_READ_AS.iter().map(|(face, _)| *face).collect(), "the faces with another type line");
    // A few cards may be newer than the table; a misspelled name is not one.
    assert!(unlisted.len() <= 20,
        "misspelled, or run arcana-gen/scripts/printed_faces.py on a newer Scryfall file: {unlisted:#?}");
}

/// Either half of a hybrid symbol pays it: {2}{G/U} is not {2}{G}.
#[test]
fn gilder_bairn_activates_for_a_hybrid_cost() {
    let mut reg = CardRegistry::new();
    let id = arcana_cards::eve::gilder_bairn::register(&mut reg);
    let ability = &reg.get(id).unwrap().activated_abilities[0];
    assert_eq!(ability.cost.mana_cost.to_string(), "{2}{G/U}");
}

/// A back face with no cost could not be cast at all.
#[test]
fn a_modal_back_face_is_cast_for_its_own_cost() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    for (card, mana) in [
        ("Cosima, God of the Voyage", "CU"), ("Jorn, God of Winter", "CUB"), ("Tergrid, God of Fright", "CCCB"),
        ("Egon, God of Death", "B"), ("Bruce Banner", "CCRRGG"), ("Norman Osborn", "CUBR"), ("Peter Parker", "CGWU"),
    ] {
        for short in [false, true] {
            let mut s = GameState::new(2, 7);
            s.turn.phase = Phase::PreCombatMain;
            s.turn.step = Step::Main;
            s.priority.give_to(0);
            let id = s.allocate_object_id();
            let card_id = reg.card_id_by_name(card).expect(card);
            s.objects.insert(engine::instantiate_card_object(&reg, id, 0, Zone::Hand(0), card_id));
            for symbol in mana.chars().skip(short as usize) {
                let color = match symbol {
                    'W' => ManaColor::White, 'U' => ManaColor::Blue, 'B' => ManaColor::Black,
                    'R' => ManaColor::Red, 'G' => ManaColor::Green, _ => ManaColor::Colorless,
                };
                s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID));
            }
            let back = legal_actions(&s, &reg).into_iter().find(|a| matches!(a,
                Action::CastSpell { cast_modifier: CastModifier::MdfcBack, .. }));
            assert_eq!(back.is_some(), !short, "{card} with {mana}, one short: {short}");
            // It stays on the battlefield: a creature face has its toughness.
            let Some(back) = back else { continue };
            s = engine::step(s, back, &reg).0;
            for _ in 0..4 {
                if s.stack_is_empty() { break; }
                s = engine::step(s, Action::PassPriority, &reg).0;
            }
            assert_eq!(s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.card_id == card_id).count(), 1, "{card}");
        }
    }
}

/// What counts the Lesson or Arcane cards in a graveyard finds them: 63 of
/// them had landed without the subtype (A1.5ex, A1.5fr).
#[test]
fn a_count_of_lessons_or_arcane_cards_finds_them() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    for (spell, mana, counted, damage) in [
        ("Combustion Technique", "CR", "Pest Summoning", 3),
        ("Ire of Kaminari", "CCCR", "Heed the Mists", 1),
    ] {
        let mut s = GameState::new(2, 7);
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        let mut put = |zone, card: &str| {
            let id = s.allocate_object_id();
            let card_id = reg.card_id_by_name(card).expect(card);
            s.objects.insert(engine::instantiate_card_object(&reg, id, 0, zone, card_id));
            id
        };
        put(Zone::Graveyard(0), counted);
        put(Zone::Graveyard(0), "Colossal Dreadmaw");
        let dreadmaw = put(Zone::Battlefield, "Colossal Dreadmaw");
        put(Zone::Hand(0), spell);
        for symbol in mana.chars() {
            let color = if symbol == 'R' { ManaColor::Red } else { ManaColor::Colorless };
            s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID));
        }
        // "Target creature" and "any target" name the creature in two ways.
        let aimed = [TargetChoice::Object(dreadmaw), TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(dreadmaw))];
        let cast = legal_actions(&s, &reg).into_iter().find(|a| matches!(a, Action::CastSpell { targets, .. }
            if targets.targets.len() == 1 && aimed.contains(&targets.targets[0]))).expect(spell);
        s = engine::step(s, cast, &reg).0;
        for _ in 0..4 {
            if s.stack_is_empty() { break; }
            s = engine::step(s, Action::PassPriority, &reg).0;
        }
        assert_eq!(s.objects.get(dreadmaw).unwrap().damage_marked, damage, "{spell} with {counted} in the graveyard");
    }
}
