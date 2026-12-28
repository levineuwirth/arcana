// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Every registered card face has its name and its printed mana cost, colors, power,
//! toughness, loyalty, defense and type line (A1.5fh, A1.5fr).
//!
//! `printed_faces.tsv` is written by `arcana-gen/scripts/printed_faces.py`.

use std::collections::{BTreeSet, HashMap};

use arcana_core::actions::{Action, CastModifier};
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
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
const NUMBER_FOR_A_STAR: [&str; 17] = [
    // Half a point: 3½, 1½, ½. Power and toughness are whole numbers here.
    "Assquatch", "Bad Ass", "Dumb Ass", "Fraction Jackson", "Little Girl",
    // Loyalty is held as a number: X, `*` and "1d4+1" have nowhere to go.
    "B.O.B. (Bevy of Beebles)", "Dungeon Master", "Nissa, Steward of Elements", "Personal Decoy",
    // The value counts what is not tracked: a color chosen or life paid as it
    // enters, the cards exiled to craft it, stickers, watermarks. Shellephant
    // prints `?/?`.
    "Chameleon Spirit", "Nameless Race", "Mastercraft Raptor", "Sunbird Effigy", "Wretched Bonemass",
    "Roxi, Publicist to the Stars", "Knight of the Widget", "Shellephant",
];

/// A printed number; `1+*` for a star with a number added, also printed
/// `*+1`; `*` for whatever else varies ("*", "X", "7-*").
fn number(printed: &str) -> String {
    let plus = printed.strip_suffix("+*").or_else(|| printed.strip_prefix("*+"));
    match (printed.parse::<i32>(), plus.and_then(|n| n.parse::<i32>().ok())) {
        (Ok(n), _) => n.to_string(),
        (_, Some(n)) => format!("{n}+*"),
        _ if printed.is_empty() => String::new(),
        _ => "*".into(),
    }
}

fn pt(value: Option<PtValue>) -> String {
    match value {
        None => String::new(),
        Some(PtValue::Fixed(n)) => n.to_string(),
        Some(PtValue::Star) => "*".into(),
        Some(PtValue::StarPlus(n)) => format!("{n}+*"),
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
            // The name a permanent has is the one on its sheet (A1.5nw).
            if name(c.name) != face { wrong.insert(format!("{face}: its sheet is named {:?}", name(c.name))); }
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
                // A number where every printing has a star; a star of the wrong kind is wrong.
                if want.iter().all(|w| w.ends_with('*')) && !got.ends_with('*') {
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

/// Put `card` in `zone` as `owner`'s, without the game moving it there.
fn put(s: &mut GameState, reg: &CardRegistry, (owner, zone, card): (u8, Zone, &str)) -> ObjectId {
    let id = s.allocate_object_id();
    let card_id = reg.card_id_by_name(card).expect(card);
    s.objects.insert(engine::instantiate_card_object(reg, id, owner, zone, card_id));
    id
}

/// A game in player 0's main phase with `board` laid out, where that player
/// has cast `card` for `mana` and it has resolved, with whatever triggers as
/// it enters. Returns the permanent too.
fn cast_onto(reg: &CardRegistry, board: &[(u8, Zone, &str)], card: &str, mana: &str) -> (GameState, ObjectId) {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for entry in board { put(&mut s, reg, *entry); }
    let id = put(&mut s, reg, (0, Zone::Hand(0), card));
    for symbol in mana.chars() {
        let color = match symbol {
            'W' => ManaColor::White, 'U' => ManaColor::Blue, 'B' => ManaColor::Black,
            'R' => ManaColor::Red, 'G' => ManaColor::Green, _ => ManaColor::Colorless,
        };
        s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID));
    }
    let cast = legal_actions(&s, reg).into_iter().find(|a| matches!(a,
        Action::CastSpell { object_id, cast_modifier: CastModifier::None, .. } if *object_id == id)).expect(card);
    s = engine::step(s, cast, reg).0;
    for _ in 0..40 {
        if s.stack_is_empty() && s.pending_choice.is_none() { break; }
        let actions = legal_actions(&s, reg);
        let next = actions.iter().find(|a| matches!(a, Action::PassPriority)).unwrap_or(&actions[0]).clone();
        s = engine::step(s, next, reg).0;
    }
    assert!(s.stack_is_empty() && s.pending_choice.is_none(), "{card} settles");
    // A permanent is a new object, so it is found by its card.
    let card_id = reg.card_id_by_name(card).expect(card);
    let entered: Vec<_> = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.card_id == card_id).map(|o| o.id).collect();
    assert_eq!(entered.len(), 1, "{card} is on the battlefield");
    (s, entered[0])
}

/// A face that prints `*` has it, and a static that says what it counts
/// (A1.5fr): 28 of them were registered with a number in its place, 0 for
/// most, which died as they entered. Each is cast onto one board and read
/// twice, the second time with one more of what it counts.
#[test]
fn a_printed_star_counts_what_the_card_says() {
    use Zone::{Battlefield, Graveyard, Hand};
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    // Player 0 controls five lands (two Forests, three Swamps) and five
    // creatures; player 1 controls two lands and three creatures.
    let board = [
        (0, Battlefield, "Forest"), (0, Battlefield, "Forest"),
        (0, Battlefield, "Swamp"), (0, Battlefield, "Swamp"), (0, Battlefield, "Swamp"),
        (0, Battlefield, "Colossal Dreadmaw"), (0, Battlefield, "Memnite"), (0, Battlefield, "Typhoid Rats"),
        (0, Battlefield, "Soul Warden"), (0, Battlefield, "Air Elemental"),
        (1, Battlefield, "Forest"), (1, Battlefield, "Swamp"),
        (1, Battlefield, "Goblin Guide"), (1, Battlefield, "Soul Warden"), (1, Battlefield, "Boreal Druid"),
        (0, Graveyard(0), "Colossal Dreadmaw"), (0, Graveyard(0), "Memnite"), (0, Graveyard(0), "Lightning Bolt"),
        (0, Graveyard(0), "Forest"), (0, Graveyard(0), "Pacifism"),
        (1, Graveyard(1), "Colossal Dreadmaw"), (1, Graveyard(1), "Pacifism"),
        (0, Hand(0), "Forest"), (0, Hand(0), "Forest"),
    ];
    // The card, the mana for it, its power and toughness on that board, one
    // more card, and its power and toughness with that card there too.
    let cases = [
        // Creatures on the battlefield: nine with itself.
        ("Altar Golem", "CCCCCCC", (9, 9), (1, Battlefield, "Colossal Dreadmaw"), (10, 10)),
        // Lands you control, and Ashaya makes your nontoken creatures lands.
        ("Ashaya, Soul of the Wild", "CCCGG", (11, 11), (0, Battlefield, "Forest"), (12, 12)),
        // Clerics on the battlefield, either player's.
        ("Doubtless One", "CCCW", (3, 3), (1, Battlefield, "Soul Warden"), (4, 4)),
        ("Faerie Swarm", "CCCU", (2, 2), (0, Battlefield, "Air Elemental"), (3, 3)),
        // Creatures you control, its two Spirit tokens among them.
        ("Geist-Honored Monk", "CCCWW", (8, 8), (0, Battlefield, "Colossal Dreadmaw"), (9, 9)),
        ("Kalonian Twingrove", "CCCCCG", (2, 2), (0, Battlefield, "Forest"), (3, 3)),
        ("Kithkin Rabble", "CCCW", (2, 2), (0, Battlefield, "Soul Warden"), (3, 3)),
        ("Korlash, Heir to Blackblade", "CCBB", (3, 3), (0, Battlefield, "Swamp"), (4, 4)),
        ("Master of Etherium", "CCU", (2, 2), (0, Battlefield, "Memnite"), (3, 3)),
        ("Molimo, Maro-Sorcerer", "CCCCGGG", (5, 5), (0, Battlefield, "Swamp"), (6, 6)),
        ("Pack Rat", "CB", (2, 2), (0, Battlefield, "Typhoid Rats"), (3, 3)),
        ("Reckless One", "CCCR", (2, 2), (0, Battlefield, "Goblin Guide"), (3, 3)),
        ("Rimefeather Owl", "CCCCCUU", (2, 2), (0, Battlefield, "Boreal Druid"), (3, 3)),
        // Two Forests and one Treefolk, itself.
        ("Dauntless Dourbark", "CCCG", (3, 3), (0, Battlefield, "Forest"), (4, 4)),
        // Two, and on your turn the Swamps your opponent controls.
        ("Angry Mob", "CCWW", (3, 3), (1, Battlefield, "Swamp"), (4, 4)),
        // One, with no age counter on it.
        ("Mwonvuli Ooze", "G", (1, 1), (0, Battlefield, "Forest"), (1, 1)),
        // Spirits and enchantments you control: itself, then Pacifism.
        ("Katilda, Dawnhart Martyr", "CWW", (1, 1), (0, Battlefield, "Pacifism"), (2, 2)),
        ("Sharpshooter Elf", "CCG", (6, 2), (0, Battlefield, "Colossal Dreadmaw"), (7, 2)),
        ("Zurgo's Vanguard", "CCR", (6, 3), (0, Battlefield, "Colossal Dreadmaw"), (7, 3)),
        // The back face, Aetherwing: Memnite, the Thopter token and itself.
        ("Invasion of Kaladesh", "UR", (3, 4), (0, Battlefield, "Memnite"), (4, 4)),
        ("Necrogoyf", "CCCBB", (3, 4), (1, Graveyard(1), "Colossal Dreadmaw"), (4, 4)),
        // The back face, Neo Exdeath: four permanent cards in your graveyard.
        ("Exdeath, Void Warlock", "CBG", (4, 3), (0, Graveyard(0), "Forest"), (5, 3)),
        ("Towering Gibbon", "CCCG", (6, 4), (0, Battlefield, "Ulamog's Crusher"), (8, 4)),
        // Devotion to black: its own two and Typhoid Rats' one.
        ("Tymaret, Chosen from Death", "BB", (2, 3), (0, Battlefield, "Typhoid Rats"), (2, 4)),
        ("Allosaurus Rider", "CCCCCGG", (6, 6), (0, Battlefield, "Forest"), (7, 7)),
        ("Cantivore", "CWW", (2, 2), (1, Graveyard(1), "Pacifism"), (3, 3)),
        // Creature, artifact, instant, land and enchantment; Tarfire adds kindred.
        ("Tarmogoyf", "CG", (5, 6), (1, Graveyard(1), "Tarfire"), (6, 7)),
        ("Barrowgoyf", "CCB", (5, 6), (1, Graveyard(1), "Tarfire"), (6, 7)),
        ("Body of Knowledge", "CCCUU", (2, 2), (0, Hand(0), "Forest"), (3, 3)),
        // The greatest mana value among your artifacts: its own five, then six.
        ("Karn, Legacy Reforged", "CCCCC", (5, 5), (0, Battlefield, "Wurmcoil Engine"), (6, 6)),
        ("Monstrous War-Leech", "CCCB", (6, 6), (0, Graveyard(0), "Ulamog's Crusher"), (8, 8)),
    ];
    assert_eq!(cases.len() + NUMBER_FOR_A_STAR.len(), 48, "every face A1.5fr named is here or there");
    assert_eq!(cases.len(), 31, "A1.5gb moved three here");
    for (card, mana, first, more, second) in cases {
        let (mut s, id) = cast_onto(&reg, &board, card, mana);
        if ["Invasion of Kaladesh", "Exdeath, Void Warlock"].contains(&card) {
            assert_ne!((s.computed_power(id), s.computed_toughness(id)), (Some(first.0), Some(first.1)), "{card}, front");
            Effect::Transform { target: id }.execute(&mut s);
            assert_eq!(s.objects.get(id).unwrap().visible_face, 1, "{card} turns over");
        }
        // Kalonian Twingrove's token has the same `*`.
        let read = |s: &GameState| {
            let stars: Vec<_> = s.objects.objects_in_zone(Battlefield)
                .filter(|o| o.id == id || (o.is_token && o.characteristics.power == Some(PtValue::Star)))
                .map(|o| (s.computed_power(o.id).unwrap_or(-1), s.computed_toughness(o.id).unwrap_or(-1)))
                .collect();
            assert_eq!(stars.len(), if card == "Kalonian Twingrove" { 2 } else { 1 }, "{card}");
            stars
        };
        for value in read(&s) { assert_eq!(value, first, "{card} on the board"); }
        put(&mut s, &reg, more);
        for value in read(&s) { assert_eq!(value, second, "{card} with one more {}", more.2); }
    }
}

/// A `*` that one filter cannot count is a sum (A1.5gb): a number added, on
/// some turns only; counters on the card; two counts added, where a permanent
/// in both is counted twice; one count over "and/or", where it is counted once.
#[test]
fn a_star_that_is_a_sum_adds_what_the_card_adds() {
    use Zone::Battlefield;
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let age = reg.interner_mut().intern("age");
    let treefolk = reg.interner_mut().intern("Treefolk");
    let mut wrong = Vec::new();
    let mut check = |s: &GameState, id: ObjectId, want: (i32, i32), what: &str| {
        let read = (s.computed_power(id).unwrap_or(-1), s.computed_toughness(id).unwrap_or(-1));
        if read != want { wrong.push(format!("{what}: {read:?}, not {want:?}")); }
    };
    let find = |s: &GameState, card: &str, controller: u8| {
        let card_id = reg.card_id_by_name(card).expect(card);
        s.objects.objects_in_zone(Battlefield).find(|o| o.card_id == card_id && o.controller == controller).expect(card).id
    };

    // Angry Mob: 2 plus the Swamps your opponents control during your turn,
    // and 2 during any other.
    let swamps = [(1, Battlefield, "Swamp"), (1, Battlefield, "Swamp"), (0, Battlefield, "Swamp")];
    let (mut s, mob) = cast_onto(&reg, &swamps, "Angry Mob", "CCWW");
    check(&s, mob, (4, 4), "Angry Mob on your turn");
    s.turn.active_player = 1;
    check(&s, mob, (2, 2), "Angry Mob on your opponent's turn");
    s.turn.active_player = 0;
    check(&s, mob, (4, 4), "Angry Mob on your next turn");

    // Mwonvuli Ooze: 1 plus twice its age counters; a +1/+1 counter is over that.
    let (mut s, ooze) = cast_onto(&reg, &[], "Mwonvuli Ooze", "G");
    check(&s, ooze, (1, 1), "Mwonvuli Ooze with no age counter");
    s.objects.get_mut(ooze).unwrap().add_counters(CounterKind::Named(age), 2);
    check(&s, ooze, (5, 5), "Mwonvuli Ooze with two age counters");
    s.objects.get_mut(ooze).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
    check(&s, ooze, (6, 6), "Mwonvuli Ooze with a +1/+1 counter too");

    // Katilda: itself and Mausoleum Wanderer are Spirits, Ghostly Prison is
    // an enchantment; your opponent's are not yours. A Spirit that becomes
    // an enchantment is still one permanent.
    let board = [(0, Battlefield, "Mausoleum Wanderer"), (0, Battlefield, "Ghostly Prison"),
        (1, Battlefield, "Mausoleum Wanderer"), (1, Battlefield, "Ghostly Prison")];
    let (mut s, katilda) = cast_onto(&reg, &board, "Katilda, Dawnhart Martyr", "CWW");
    check(&s, katilda, (3, 3), "Katilda with a Spirit and an enchantment");
    let wanderer = find(&s, "Mausoleum Wanderer", 0);
    s.add_continuous_effect(ContinuousEffect::add_type(wanderer, wanderer, TypeLine::ENCHANTMENT.into(), Duration::EndOfTurn));
    check(&s, katilda, (3, 3), "Katilda with a Spirit that is an enchantment");
    let memnite = put(&mut s, &reg, (0, Battlefield, "Memnite"));
    check(&s, katilda, (3, 3), "Katilda with a Memnite");
    s.add_continuous_effect(ContinuousEffect::add_type(memnite, memnite, TypeLine::ENCHANTMENT.into(), Duration::EndOfTurn));
    check(&s, katilda, (4, 4), "Katilda with a Memnite that is an enchantment");
    // The `*` is the front face's: the back is an Aura, with no power.
    Effect::Transform { target: katilda }.execute(&mut s);
    assert_eq!(s.objects.get(katilda).unwrap().visible_face, 1, "Katilda turns over");
    assert_eq!(s.objects.get(katilda).unwrap().characteristics.power, None, "the back face prints none");
    check(&s, katilda, (-1, -1), "Katilda's Rising Dawn, which has neither (-1 here)");

    // Dauntless Dourbark: one Forest, plus two Treefolk with itself. A
    // Forest that becomes a Treefolk is in both counts.
    let board = [(0, Battlefield, "Forest"), (0, Battlefield, "Treefolk Harbinger"), (1, Battlefield, "Forest")];
    let (mut s, dourbark) = cast_onto(&reg, &board, "Dauntless Dourbark", "CCCG");
    check(&s, dourbark, (3, 3), "Dauntless Dourbark with a Forest and a Treefolk");
    let forest = find(&s, "Forest", 0);
    let mut gains = arcana_core::types::SubtypeSet::default();
    gains.0.insert(treefolk);
    s.add_continuous_effect(ContinuousEffect::add_subtypes(forest, forest, gains, Duration::EndOfTurn));
    check(&s, dourbark, (4, 4), "Dauntless Dourbark with a Forest that is a Treefolk");

    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A computed `*` counts what a permanent is now, not what is printed on it:
/// one that has become an artifact, a creature or a land is counted, and a
/// land creature once.
#[test]
fn a_computed_star_reads_types_as_they_are_now() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let mut wrong = Vec::new();
    // The card and its mana, the one other permanent that player controls,
    // the type it gains, and the power and toughness before and after.
    for (card, mana, other, gains, before, after) in [
        ("Karn, Legacy Reforged", "CCCCC", "Colossal Dreadmaw", TypeLine::ARTIFACT, (5, 5), (6, 6)),
        ("Towering Gibbon", "CCCG", "Aladdin's Ring", TypeLine::CREATURE, (4, 4), (8, 4)),
        ("Allosaurus Rider", "CCCCCGG", "Colossal Dreadmaw", TypeLine::LAND, (1, 1), (2, 2)),
        ("Ashaya, Soul of the Wild", "CCCGG", "Aladdin's Ring", TypeLine::LAND, (1, 1), (2, 2)),
    ] {
        let (mut s, id) = cast_onto(&reg, &[(0, Zone::Battlefield, other)], card, mana);
        let other_id = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.id != id).expect(other).id;
        let read = |s: &GameState| (s.computed_power(id).unwrap_or(-1), s.computed_toughness(id).unwrap_or(-1));
        let mut check = |s: &GameState, want: (i32, i32), when: &str| {
            if read(s) != want { wrong.push(format!("{card} {when}: {:?}, not {want:?}", read(s))); }
        };
        check(&s, before, "as cast");
        s.add_continuous_effect(ContinuousEffect::add_type(other_id, other_id, gains.into(), Duration::EndOfTurn));
        check(&s, after, "with the other permanent's new type");
        // Itself a land too: still one permanent.
        s.add_continuous_effect(ContinuousEffect::add_type(id, id, TypeLine::LAND.into(), Duration::EndOfTurn));
        let both = if card == "Allosaurus Rider" { (after.0 + 1, after.1 + 1) } else { after };
        check(&s, both, "a land itself");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The legend rule goes by name (CR 704.5j), and these eight had none on
/// either face, so any two of them were the same legend (A1.5nw).
#[test]
fn legends_of_different_cards_stay_together() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let gods_and_deans = [
        "Esika, God of the Tree", "Kolvori, God of Kinship", "Reidane, God of the Worthy", "Jadzi, Oracle of Arcavios",
        "Plargg, Dean of Chaos", "Shaile, Dean of Radiance", "Uvilda, Dean of Perfection", "Valentin, Dean of the Vein",
    ];
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for card in gods_and_deans { put(&mut s, &reg, (0, Zone::Battlefield, card)); }
    let mut s = engine::step(s, Action::PassPriority, &reg).0;
    assert!(s.pending_choice.is_none(), "{:?}", s.pending_choice);
    // A second Esika is the same legend.
    put(&mut s, &reg, (0, Zone::Battlefield, gods_and_deans[0]));
    let s = engine::step(s, Action::PassPriority, &reg).0;
    assert!(s.pending_choice.is_some());
}
