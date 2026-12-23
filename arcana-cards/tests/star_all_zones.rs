// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A printed `*` is a characteristic-defining ability: it is defined in every
//! zone, and on the battlefield from the moment the permanent enters, with no
//! trigger (CR 604.3; A1.5ef). Until then 133 cards installed theirs with an
//! enters trigger, so it read nothing in a hand, library, graveyard or exile,
//! on the stack, or on the battlefield while the trigger waited.

use std::collections::BTreeSet;

use arcana_core::engine;
use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::PtValue;
use arcana_core::zones::Zone;

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    reg
}

/// Put `card` in `zone` as `owner`'s, without the game moving it there.
fn put(s: &mut GameState, reg: &CardRegistry, (owner, zone, card): (u8, Zone, &str)) -> ObjectId {
    let id = s.allocate_object_id();
    let card_id = reg.card_id_by_name(card).expect(card);
    s.objects.insert(engine::instantiate_card_object(reg, id, owner, zone, card_id));
    id
}

fn pt(s: &GameState, id: ObjectId) -> (Option<i32>, Option<i32>) {
    (s.computed_power(id), s.computed_toughness(id))
}

const OFF_BATTLEFIELD: [Zone; 5] =
    [Zone::Hand(0), Zone::Library(0), Zone::Graveyard(0), Zone::Exile, Zone::Stack];

/// Cards whose front face prints a `*` that reads nothing in any zone, the
/// battlefield included: each file records the `*` as a GAP, with no static
/// to say what it counts. Drop a card from the list when it gets one.
const NO_NUMBER: [&str; 20] = [
    // A choice or a payment made as it enters or is cast.
    "Aquamorph Entity", "Caller of the Hunt", "Corrupted Shapeshifter", "Haunting Apparition",
    "Minion of the Wastes", "Pallimud", "Skyshroud War Beast", "Sutured Ghoul",
    // Domain, party size, the greatest mana value exiled this turn.
    "Nishoba Brawler", "Territorial Kavu", "Archpriest of Iona", "Bell Borca, Spectral Sergeant",
    // Counts with no builder yet, or of what is not tracked.
    "Darksteel Hydra", "Drop Bear", "The Water Maro", "Avatar of Me", "Control Win Condition",
    "Enolc, Perfect Clone", "Graveyard Busybody", "Vedalken Squirrel-Whacker",
];

/// Every card whose front face prints a `*` reads a number in each zone off
/// the battlefield, and on the battlefield as soon as the engine has
/// installed its statics, which it does as the permanent enters.
#[test]
fn every_printed_star_reads_a_number_in_every_zone() {
    let reg = registry();
    let star = |v: Option<PtValue>| matches!(v, Some(PtValue::Star | PtValue::StarPlus(_)));
    let (mut cards, mut nothing) = (0, BTreeSet::new());
    for (card_id, card) in reg.iter() {
        let printed = &card.base_characteristics;
        if !star(printed.power) && !star(printed.toughness) { continue; }
        cards += 1;
        let name = reg.interner().resolve(card.name).expect("an interned name");
        let mut s = GameState::new(2, 7);
        let mut read = |s: &mut GameState, zone: Zone| {
            let id = s.allocate_object_id();
            s.objects.insert(engine::instantiate_card_object(&reg, id, 0, zone, card_id));
            if zone.is_battlefield() { s.install_printed_statics(id); }
            if let (None, _) | (_, None) = pt(s, id) {
                nothing.insert(format!("{name} in {zone:?}"));
            }
        };
        for zone in OFF_BATTLEFIELD { read(&mut s, zone); }
        read(&mut s, Zone::Battlefield);
    }
    assert!(cards >= 180, "{cards} cards print a `*` on their front face");
    let listed = |line: &&String| NO_NUMBER.iter().any(|card| line.starts_with(&format!("{card} in ")));
    let unlisted: BTreeSet<_> = nothing.iter().filter(|line| !listed(line)).collect();
    assert!(unlisted.is_empty(), "a printed `*` that reads nothing: {unlisted:#?}");
    // A listed card reads nothing in all six zones; one that reads a
    // number somewhere has a static now and leaves the list.
    assert_eq!(nothing.len(), 6 * NO_NUMBER.len(), "a card in NO_NUMBER reads a number somewhere");
}

/// What the `*` counts off the battlefield is what it counts on it, with
/// the card's owner as "you" (CR 109.5), and it follows the game.
#[test]
fn a_star_off_the_battlefield_counts_what_the_card_says() {
    use Zone::{Battlefield, Exile, Graveyard, Hand, Library};
    let reg = registry();

    // Tarmogoyf: card types among cards in all graveyards, and that plus 1.
    let mut s = GameState::new(2, 7);
    let hand = put(&mut s, &reg, (0, Hand(0), "Tarmogoyf"));
    let library = put(&mut s, &reg, (1, Library(1), "Tarmogoyf"));
    let exiled = put(&mut s, &reg, (0, Exile, "Tarmogoyf"));
    for id in [hand, library, exiled] { assert_eq!(pt(&s, id), (Some(0), Some(1))); }
    put(&mut s, &reg, (1, Graveyard(1), "Tarfire"));
    for id in [hand, library, exiled] { assert_eq!(pt(&s, id), (Some(2), Some(3)), "Kindred and instant"); }
    // In a graveyard it counts itself.
    let dead = put(&mut s, &reg, (0, Graveyard(0), "Tarmogoyf"));
    for id in [hand, library, exiled, dead] { assert_eq!(pt(&s, id), (Some(3), Some(4))); }

    // Crusader of Odric: creatures you control. In a hand it is not one of
    // them, and "you" is its owner.
    let mut s = GameState::new(2, 7);
    let mine = put(&mut s, &reg, (0, Hand(0), "Crusader of Odric"));
    let theirs = put(&mut s, &reg, (1, Graveyard(1), "Crusader of Odric"));
    assert_eq!((pt(&s, mine), pt(&s, theirs)), ((Some(0), Some(0)), (Some(0), Some(0))));
    put(&mut s, &reg, (0, Battlefield, "Memnite"));
    put(&mut s, &reg, (0, Battlefield, "Memnite"));
    put(&mut s, &reg, (1, Battlefield, "Memnite"));
    assert_eq!((pt(&s, mine), pt(&s, theirs)), ((Some(2), Some(2)), (Some(1), Some(1))));
    // A card that looks for power 1 or less in a hidden zone finds the
    // right one: "you" for the filter is the player looking.
    let small = ObjectFilter::creature().with_max_power(1);
    let (mine_obj, theirs_obj) = (s.objects.get(mine).unwrap(), s.objects.get(theirs).unwrap());
    assert!(!small.matches(mine_obj, &s, 0));
    assert!(small.matches(theirs_obj, &s, 0));

    // Haughty Djinn: instant and sorcery cards in your graveyard; toughness 4.
    let mut s = GameState::new(2, 7);
    let djinn = put(&mut s, &reg, (1, Library(1), "Haughty Djinn"));
    put(&mut s, &reg, (0, Graveyard(0), "Shock"));
    assert_eq!(pt(&s, djinn), (Some(0), Some(4)), "its owner's graveyard, not another's");
    put(&mut s, &reg, (1, Graveyard(1), "Shock"));
    assert_eq!(pt(&s, djinn), (Some(1), Some(4)));

    // A sum: Dauntless Dourbark adds Forests and Treefolk you control.
    let mut s = GameState::new(2, 7);
    let dourbark = put(&mut s, &reg, (0, Graveyard(0), "Dauntless Dourbark"));
    put(&mut s, &reg, (0, Battlefield, "Forest"));
    put(&mut s, &reg, (0, Battlefield, "Forest"));
    assert_eq!(pt(&s, dourbark), (Some(2), Some(2)), "in a graveyard it is no Treefolk you control");

    // Angry Mob's `*` is on its controller's turn only, a condition and so
    // no characteristic-defining ability (CR 604.3a): off the battlefield it
    // is the 2 alone, on either turn.
    let mut s = GameState::new(2, 7);
    let mob = put(&mut s, &reg, (0, Hand(0), "Angry Mob"));
    put(&mut s, &reg, (1, Battlefield, "Swamp"));
    for turn in [0, 1] {
        s.turn.active_player = turn;
        assert_eq!(pt(&s, mob), (Some(2), Some(2)), "on player {turn}'s turn");
    }
}

/// A `*` that counts a subtype names it as the card is registered, where
/// the trigger that used to build the filter looked the name up in the
/// finished registry. Each card is registered alone, so nothing else has
/// interned the name; in a hand it counts a permanent with the subtype, on
/// the axis its `*` is on.
#[test]
fn a_star_that_counts_a_subtype_knows_it_at_registration() {
    use arcana_cards as c;
    use arcana_core::objects::{Characteristics, GameObject};
    use arcana_core::types::{CardId, SubtypeSet, TypeLine};
    type Register = fn(&mut CardRegistry) -> CardId;
    // (the card's `register`, a subtype it counts, power counts it, toughness counts it)
    let cases: [(Register, &str, bool, bool); 22] = [
        (c::blb::eluge_the_shoreless_sea::register, "Island", true, true),
        (c::bok::kodama_of_the_center_tree::register, "Spirit", true, true),
        (c::bok::traproot_kami::register, "Forest", false, true),
        (c::clb::uchuulon::register, "Crab", true, false),
        (c::clb::uchuulon::register, "Horror", true, false),
        (c::ddm::krovikan_mist::register, "Illusion", true, true),
        (c::evg::heedless_one::register, "Elf", true, true),
        (c::khc::jagged_scar_archers::register, "Elf", true, true),
        (c::lci::the_mycotyrant::register, "Fungus", true, true),
        (c::lci::the_mycotyrant::register, "Saproling", true, true),
        (c::m10::serpent_of_the_endless_sea::register, "Island", true, true),
        (c::m12::dungrove_elder::register, "Forest", true, true),
        (c::moc::wintermoor_commander::register, "Knight", false, true),
        (c::msh::namor_the_sub_mariner::register, "Merfolk", true, false),
        (c::ons::nameless_one::register, "Wizard", true, true),
        (c::s7ed::uktabi_wildcats::register, "Forest", true, true),
        (c::tle::swampbenders::register, "Swamp", true, true),
        (c::tsb::gaea_s_liege::register, "Forest", true, true),
        (c::tsr::benalish_commander::register, "Soldier", true, true),
        (c::unf::assembled_ensemble::register, "Robot", true, false),
        (c::unk::phyrexian_broodstar::register, "Phyrexian", true, true),
        (c::w17::nightmare::register, "Swamp", true, true),
    ];
    for (register, subtype, power, toughness) in cases {
        let mut reg = CardRegistry::new();
        let card_id = register(&mut reg);
        let card = reg.interner().resolve(reg.get(card_id).expect("registered").name).expect("a name").to_string();
        let sym = reg.interner().lookup(subtype)
            .unwrap_or_else(|| panic!("{card} registered alone has interned {subtype}"));
        let mut s = GameState::new(2, 7);
        let star = s.allocate_object_id();
        s.objects.insert(engine::instantiate_card_object(&reg, star, 0, Zone::Hand(0), card_id));
        let (Some(p0), Some(t0)) = pt(&s, star) else { panic!("{card} reads a number in hand") };
        let mut subtypes = SubtypeSet::default();
        subtypes.0.insert(sym);
        let id = s.allocate_object_id();
        s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, CardId::default(), Characteristics {
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        }));
        assert_eq!(pt(&s, star), (Some(p0 + power as i32), Some(t0 + toughness as i32)),
            "{card} with one more {subtype}");
    }
}

/// On the battlefield the `*` is there as the permanent enters: nothing
/// waits on the stack to give it one, and it does not die for want of it.
#[test]
fn a_star_is_defined_as_its_permanent_enters() {
    use arcana_core::actions::{Action, CastModifier};
    use arcana_core::legal_actions::legal_actions;
    use arcana_core::mana::ManaUnit;
    use arcana_core::objects::NULL_OBJECT_ID;
    use arcana_core::turn::{Phase, Step};
    use arcana_core::types::ManaColor;
    let reg = registry();
    // (card, its mana, what it reads alone on the battlefield): its
    // controller's life total, creatures they control, Spirits they control.
    for (card, mana, expected) in [
        ("Serra Avatar", "WWWCCCC", (Some(20), Some(20))),
        ("Battle Squadron", "RRCCC", (Some(1), Some(1))),
        ("Kodama of the Center Tree", "GCCCC", (Some(1), Some(1))),
    ] {
        let mut s = GameState::new(2, 7);
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        let id = put(&mut s, &reg, (0, Zone::Hand(0), card));
        for symbol in mana.chars() {
            let color = match symbol {
                'W' => ManaColor::White, 'R' => ManaColor::Red, 'G' => ManaColor::Green,
                _ => ManaColor::Colorless,
            };
            s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID));
        }
        let cast = legal_actions(&s, &reg).into_iter().find(|a| matches!(a,
            Action::CastSpell { object_id, cast_modifier: CastModifier::None, .. } if *object_id == id)).expect(card);
        s = engine::step(s, cast, &reg).0;
        // Both players pass once: the spell resolves, and whatever triggers
        // as it enters has not resolved.
        for _ in 0..2 {
            if s.objects.objects_in_zone(Zone::Battlefield).next().is_some() { break; }
            s = engine::step(s, Action::PassPriority, &reg).0;
        }
        let card_id = reg.card_id_by_name(card).expect(card);
        let entered: Vec<_> = s.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.card_id == card_id).map(|o| o.id).collect();
        assert_eq!(entered.len(), 1, "{card} is on the battlefield");
        assert_eq!(pt(&s, entered[0]), expected, "{card} as it enters");
        assert!(s.stack_is_empty(), "{card}: nothing waits on the stack to define it");
    }
}
