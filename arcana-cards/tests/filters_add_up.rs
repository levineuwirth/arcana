// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5oo: "noncreature, nonland", "an artifact or enchantment card" and
//! "artifact creature" said as two calls on one filter mean both. The later
//! call used to replace the earlier one, and these cards took too much or
//! too little.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::engine::step;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

/// An artifact, a creature, a land, an enchantment, an artifact creature, an
/// instant and a sorcery.
const PERMANENTS: [&str; 5] = ["Bonesplitter", "Grizzly Bears", "Forest", "Glorious Anthem", "Ornithopter"];
const SPELLS: [&str; 2] = ["Lightning Bolt", "Divination"];

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let card = registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card, registry().get(card).unwrap().initial_characteristics().clone()));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    if zone.is_battlefield() {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

/// Player 0's main phase, with mana for anything, and these cards in `zone`.
fn table(names: &[&'static str], zone: Zone, owner: PlayerId) -> (GameState, Vec<(&'static str, ObjectId)>) {
    let mut s = GameState::new(2, 7);
    s.turn.turn_number = 3;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    // `offered` knows an object by its number, so no other number may be one.
    for _ in 0..1000 { s.allocate_object_id(); }
    let cards = names.iter().map(|&name| (name, put(&mut s, name, zone, owner))).collect();
    mana(&mut s);
    (s, cards)
}

fn mana(s: &mut GameState) {
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, 8, NULL_OBJECT_ID);
    }
}

/// Which of these cards the actions now offered name.
fn offered(s: &GameState, cards: &[(&'static str, ObjectId)], of: impl Fn(&Action) -> bool) -> Vec<&'static str> {
    let about: Vec<String> = legal_actions(s, registry()).iter().filter(|a| of(a)).map(|a| format!("{a:?}")).collect();
    cards.iter().filter(|(_, id)| about.iter().any(|a| {
        a.split(|c: char| !c.is_ascii_digit()).any(|n| n == id.to_string())
    })).map(|&(name, _)| name).collect()
}

fn is_cast(id: ObjectId) -> impl Fn(&Action) -> bool {
    move |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id)
}

/// Player 0 casts it from hand: the state with it on the stack.
fn cast(mut s: GameState, name: &str) -> GameState {
    let id = put(&mut s, name, Zone::Hand(0), 0);
    let action = legal_actions(&s, registry()).into_iter().find(is_cast(id)).unwrap_or_else(|| panic!("{name} can be cast"));
    step(s, action, registry()).0
}

/// Pass until a question is asked or nothing is left on the stack.
fn passed(mut s: GameState) -> GameState {
    while s.pending_choice.is_none() && !s.stack_is_empty() { s = step(s, Action::PassPriority, registry()).0; }
    s
}

/// "Return each …" passes over both kinds it excludes.
#[test]
fn a_sweep_spares_both_kinds() {
    for (spell, stay) in [
        ("Filter Out", vec!["Grizzly Bears", "Forest", "Ornithopter"]),
        ("Desynchronization", vec!["Bonesplitter", "Forest", "Ornithopter"]),
    ] {
        let (s, cards) = table(&PERMANENTS, Zone::Battlefield, 1);
        let s = passed(cast(s, spell));
        let stayed: Vec<_> = cards.iter().filter(|&&(_, id)| s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())).map(|c| c.0).collect();
        assert_eq!(stayed, stay, "{spell}");
    }
}

/// "Target nonartifact, nonland permanent"; "target artifact or creature".
#[test]
fn a_spell_offers_what_both_calls_say() {
    for (spell, targets) in [
        ("Prismatic Wardrobe", vec!["Grizzly Bears", "Glorious Anthem"]),
        ("Planar Incision", vec!["Bonesplitter", "Grizzly Bears", "Ornithopter"]),
        ("Stream of Acid", vec!["Grizzly Bears", "Forest", "Ornithopter"]),
        ("Radiant Purge", vec!["Grizzly Bears", "Glorious Anthem", "Ornithopter"]),
    ] {
        let (mut s, cards) = table(&PERMANENTS, Zone::Battlefield, 1);
        let id = put(&mut s, spell, Zone::Hand(0), 0);
        assert_eq!(offered(&s, &cards, is_cast(id)), targets, "{spell}");
    }
}

/// "Target noncreature, nonland card from your graveyard", as it enters.
#[test]
fn an_enters_ability_offers_neither_kind() {
    for creature in ["Warden of the Eye", "Monastery Messenger"] {
        let names = [&PERMANENTS[..], &SPELLS[..]].concat();
        let (s, cards) = table(&names, Zone::Graveyard(0), 0);
        let s = passed(cast(s, creature));
        assert!(s.pending_choice.is_some(), "{creature} asks for its target");
        assert_eq!(offered(&s, &cards, |_| true), ["Bonesplitter", "Glorious Anthem", "Lightning Bolt", "Divination"], "{creature}");
    }
}

/// "An instant or sorcery card"; "an artifact or enchantment card".
#[test]
fn a_tutor_finds_both_kinds() {
    for (tutor, finds) in [
        ("Mystical Tutor", vec!["Lightning Bolt", "Divination"]),
        ("Enlightened Tutor", vec!["Bonesplitter", "Glorious Anthem", "Ornithopter"]),
    ] {
        let names = [&PERMANENTS[..], &SPELLS[..]].concat();
        let (s, cards) = table(&names, Zone::Library(0), 0);
        let s = passed(cast(s, tutor));
        assert!(s.pending_choice.is_some(), "{tutor} asks what to find");
        assert_eq!(offered(&s, &cards, |_| true), finds, "{tutor}");
    }
}

/// Eldrazi Mimic waits for a colorless creature: one of none of the colors.
#[test]
fn eldrazi_mimic_passes_over_every_color() {
    for (creature, becomes) in [
        ("Ornithopter", (0, 2)), ("Isamaru, Hound of Konda", (2, 1)), ("Grizzly Bears", (2, 1)),
    ] {
        let (s, cards) = table(&["Eldrazi Mimic"], Zone::Battlefield, 0);
        let s = passed(cast(s, creature));
        let mimic = cards[0].1;
        assert_eq!((script::power_of(&s, mimic), script::toughness_of(&s, mimic)), becomes, "{creature}");
    }
}

/// "Artifact creature" is a creature too: Neurok Transmuter's second ability,
/// Paladin Danse, and the emblem of Saheeli.
#[test]
fn an_artifact_creature_is_both() {
    use arcana_core::effects::KeywordAbility::Indestructible;
    let ability = |id, n| move |a: &Action| matches!(a, Action::ActivateAbility { source, ability_index, .. } if *source == id && *ability_index == n);
    let (mut s, cards) = table(&PERMANENTS, Zone::Battlefield, 0);
    let transmuter = put(&mut s, "Neurok Transmuter", Zone::Battlefield, 0);
    assert_eq!(offered(&s, &cards, ability(transmuter, 1)), ["Ornithopter"]);

    let activated = |name: &str, n: usize| {
        let (mut s, cards) = table(&PERMANENTS, Zone::Battlefield, 0);
        let id = put(&mut s, name, Zone::Battlefield, 0);
        s.objects.get_mut(id).unwrap().add_counters(CounterKind::Loyalty, 10);
        let action = legal_actions(&s, registry()).into_iter().find(ability(id, n)).unwrap_or_else(|| panic!("{name}, ability {n}"));
        (passed(step(s, action, registry()).0), cards)
    };
    let (s, cards) = activated("Paladin Danse, Steel Maverick", 0);
    let safe: Vec<_> = cards.iter().filter(|c| s.has_keyword(c.1, &Indestructible)).map(|c| c.0).collect();
    assert_eq!(safe, ["Ornithopter"]);

    // Glorious Anthem gives each creature +1/+1.
    let (s, cards) = activated("A-Saheeli, Filigree Master", 2);
    let power = |name| script::power_of(&s, cards.iter().find(|c| c.0 == name).unwrap().1);
    assert_eq!((power("Ornithopter"), power("Grizzly Bears")), (2, 3));
}

/// "A Horror, Nightmare, enchantment, or face-down creature": an enchantment
/// that is no creature frightens nobody.
#[test]
fn only_an_enchantment_creature_frightens() {
    for (enters, afraid) in [("Glorious Anthem", false), ("Nyxborn Courser", true)] {
        let (mut s, cards) = table(&["Creepy Crawler"], Zone::Battlefield, 0);
        for p in [0, 1] { put(&mut s, "Forest", Zone::Library(p), p); }
        let card = put(&mut s, "Forest", Zone::Hand(1), 1);
        let mut s = passed(cast(s, enters));
        while s.turn.step != Step::EndCombat {
            let legal = legal_actions(&s, registry());
            let next = if legal.iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
                Action::DeclareAttackers { attackers: vec![AttackerDeclaration { attacker: cards[0].1, defending: DefendingEntity::Player(1) }] }
            } else {
                legal.iter().find(|a| a.is_pass()).or(legal.first()).expect("the game goes on").clone()
            };
            s = step(s, next, registry()).0;
        }
        assert!(s.player(1).life < 20, "it dealt damage");
        assert_eq!(s.objects.get(card).is_none_or(|o| o.zone != Zone::Hand(1)), afraid, "{enters}");
    }
}
