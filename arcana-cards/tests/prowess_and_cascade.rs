// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5le: cards that print prowess or cascade as their own keyword have it.
//! Prowess is `KeywordAbility::Prowess` and nothing more: the engine puts
//! the trigger on the stack when the creature's controller casts a
//! noncreature spell, and it resolves as +1/+1 (CR 702.108a). Cascade is the keyword and one `keywords::cascade_trigger_def`
//! for each printed instance (CR 702.85a, 702.85c). A token made "with
//! prowess" has the keyword too.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::{AlternateFace, CardDefinition, CardRegistry};
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId, TypeLine};
use arcana_core::zones::Zone;

/// The cards of the sweep that print prowess, with the number of instances
/// on the front face and on the back.
const PROWESS: [(&str, usize, usize); PROWESS_N] = [
    ("Abbot of Keral Keep", 1, 0), ("Bedlam Reveler", 1, 0), ("Bloodfire Expert", 1, 0),
    ("Bloodwater Entity", 1, 0), ("Bria, Riptide Rogue", 1, 0), ("Curious Homunculus", 0, 1),
    ("Cyclops Superconductor", 1, 0), ("Daring Sleuth", 0, 1), ("Dragon Bell Monk", 1, 0),
    ("Dragon-Style Twins", 1, 0), ("Drake Hatcher", 1, 0), ("Dwarven Forge-Chanter", 1, 0),
    ("Ecstatic Electromancer", 1, 0), ("Elementalist Adept", 1, 0), ("Elsha of the Infinite", 1, 0),
    ("Elsha, Threefold Master", 1, 0), ("Elusive Otter", 1, 0), ("Emberheart Challenger", 1, 0),
    ("Eris, Roar of the Storm", 1, 0), ("Frenzied Geistblaster", 1, 0), ("Harmonic Prodigy", 1, 0),
    ("Heartfire Immolator", 1, 0), ("Ingenious Skaab", 1, 0), ("Jeskai Brushmaster", 1, 0),
    ("Jeskai Elder", 1, 0), ("Jeskai Sage", 1, 0), ("Jeskai Student", 1, 0),
    ("Jeskai Windscout", 1, 0), ("Jhessian Thief", 1, 0), ("Kallist Rhoka", 1, 0),
    ("Khenra Spellspear", 1, 2), ("Kitsa, Otterball Elite", 1, 0), ("Lam, Storm Crane Elder", 1, 0),
    ("Lightning Visionary", 1, 0), ("Lightshell Duo", 1, 0), ("Lotus Path Djinn", 1, 0),
    ("Lotus-Eye Mystics", 1, 0), ("Lyse Hext", 1, 0), ("Mage-Ring Bully", 1, 0),
    ("Master Pakku", 1, 0), ("Meticulous Artisan", 1, 0), ("Mistfire Adept", 1, 0),
    ("Monastery Mentor", 1, 0), ("Niblis of Dusk", 1, 0), ("Niblis of Frost", 1, 0),
    ("Nimble-Blade Khenra", 1, 0), ("Pearl Lake Ancient", 1, 0), ("Ringwarden Owl", 1, 0),
    ("Sage-Eye Avengers", 1, 0), ("Salacinder and Soot, Rascals", 1, 0), ("Sanguinary Mage", 1, 0),
    ("Sapphire Collector", 1, 0), ("Seeker of the Way", 1, 0), ("Shipwreck Dowser", 1, 0),
    ("Sokka, Tenacious Tactician", 1, 0), ("Spellweaver Eternal", 1, 0),
    ("Stormcatch Mentor", 1, 0), ("Stormchaser Mage", 1, 0), ("Stormwing Entity", 1, 0),
    ("Target Minotaur", 1, 0), ("Thorned Moloch", 1, 0), ("Ty Lee, Artful Acrobat", 1, 0),
    ("Ty Lee, Chi Blocker", 1, 0), ("Umara Entangler", 1, 0), ("Vedalken Blademaster", 1, 0),
    ("Wing Commando", 1, 0),
];
const PROWESS_N: usize = 66;

/// The cards of the sweep that print cascade, and how many times.
const CASCADE: [(&str, usize); 19] = [
    ("Annoyed Altisaur", 1), ("Apex Devastator", 4), ("Aurora Phoenix", 1),
    ("Bloodbraid Challenger", 1), ("Boarding Party", 1), ("Enlisted Wurm", 1),
    ("Etherium-Horn Sorcerer", 1), ("Ethersworn Sphinx", 1), ("Heralds of Tzeentch", 1),
    ("Imoti, Celebrant of Bounty", 1), ("Kathari Remnant", 1), ("Maelstrom Colossus", 1),
    ("Maelstrom Wanderer", 2), ("Noise Marine", 1), ("Quandrix, the Proof", 1),
    ("Sakashima's Protege", 1), ("Shardless Agent", 1), ("Sweet-Gum Recluse", 1),
    ("The First Sliver", 1),
];

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn def(name: &str) -> &'static CardDefinition {
    let reg = catalog();
    reg.iter().map(|(_, d)| d).find(|d| reg.interner().resolve(d.name) == Some(name))
        .unwrap_or_else(|| panic!("{name} is registered"))
}

fn put_card(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let reg = catalog();
    let (cid, def) = reg.iter().find(|(_, d)| reg.interner().resolve(d.name) == Some(name))
        .unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, player, zone, cid, def.base_characteristics.clone()));
    match zone {
        Zone::Battlefield => {
            s.after_enter_battlefield(id);
            s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        }
        Zone::Library(p) => s.player_mut(p).library_top_to_bottom.push(id),
        _ => {}
    }
    id
}

/// Player 0's first main phase, with ten mana of each color floating and
/// five Forests in each library.
fn table() -> GameState {
    let mut s = GameState::new(2, 42);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] { for _ in 0..5 { put_card(&mut s, p, Zone::Library(p), "Forest"); } }
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, 10, NULL_OBJECT_ID);
    }
    s
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, catalog());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}, legal {legal:?}", s.pending_choice))
        .clone();
    engine::step(s, action, catalog()).0
}

fn cast(s: GameState, spell: ObjectId) -> GameState {
    act(s, "cast", |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
}

/// Pass, say yes, take the first answer and declare nothing, until the
/// stack is empty and nothing is asked.
fn settle(mut s: GameState) -> GameState {
    for _ in 0..200 {
        if s.stack_size() == 0 && s.pending_choice.is_none() { return s; }
        s = if s.pending_choice.is_some() {
            let yes = |a: &Action| matches!(a,
                Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer: true }, .. });
            let legal = legal_actions(&s, catalog());
            let a = legal.iter().find(|a| yes(a)).or(legal.first()).expect("an answer").clone();
            engine::step(s, a, catalog()).0
        } else {
            act(s, "a pass", |a| matches!(a, Action::PassPriority))
        };
    }
    panic!("the stack never emptied: {:?}", s.pending_choice);
}

/// Pass, and answer what is asked with yes or the first option, until only
/// spells are left on the stack.
fn resolve_triggers(mut s: GameState) -> GameState {
    for _ in 0..60 {
        let triggers = s.stack_entries().iter()
            .any(|e| matches!(e.kind, StackEntryKind::TriggeredAbility { .. }));
        if !triggers && s.pending_choice.is_none() { return s; }
        s = if s.pending_choice.is_some() {
            let legal = legal_actions(&s, catalog());
            let yes = legal.iter().find(|a| matches!(a,
                Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer: true }, .. }));
            let a = yes.or(legal.first()).expect("an answer").clone();
            engine::step(s, a, catalog()).0
        } else {
            act(s, "a pass", |a| matches!(a, Action::PassPriority))
        };
    }
    panic!("the triggers never resolved: {:?}", s.pending_choice);
}

fn prowess_count(c: &Characteristics) -> usize {
    c.keywords.iter().filter(|k| matches!(k, KeywordAbility::Prowess)).count()
}

fn back(d: &CardDefinition) -> Option<&Characteristics> {
    match d.alternate_face.as_ref()? {
        AlternateFace::Transform(f) | AlternateFace::Mdfc(f) | AlternateFace::Adventure(f)
        | AlternateFace::Split(f) => Some(&f.characteristics),
    }
}

/// Each face lists prowess as many times as it prints it.
#[test]
fn every_swept_card_lists_prowess_on_the_face_that_prints_it() {
    let mut wrong = Vec::new();
    for (name, front, on_back) in PROWESS {
        let d = def(name);
        let got = (prowess_count(&d.base_characteristics), back(d).map_or(0, prowess_count));
        if got != (front, on_back) { wrong.push(format!("{name}: {got:?}, printed ({front}, {on_back})")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// On the battlefield, each card with prowess on its front face gets
/// +1/+1 when its controller casts Shock, and nothing when its controller
/// casts a creature or an opponent casts Shock.
#[test]
fn prowess_pumps_for_a_noncreature_spell_of_your_own() {
    let mut wrong = Vec::new();
    for (name, front, _) in PROWESS {
        if front == 0 { continue; }
        for (spell, caster, pump) in [("Shock", 0, 1), ("Grizzly Bears", 0, 0), ("Shock", 1, 0)] {
            let mut s = table();
            let it = put_card(&mut s, 0, Zone::Battlefield, name);
            let before = s.computed_power(it).expect("a power");
            if caster == 1 {
                s.turn.active_player = 1;
                s.priority.give_to(1);
                s.player_mut(1).mana_pool.add_mana(ManaColor::Red, 1, NULL_OBJECT_ID);
            }
            let card = put_card(&mut s, caster, Zone::Hand(caster), spell);
            let s = cast(s, card);
            // Prowess uses the stack (A1.5dv): nothing until its trigger resolves.
            let early = s.computed_power(it).expect("a power") - before;
            if early != 0 { wrong.push(format!("{name}: {early:+} before anything resolved")); }
            let s = resolve_triggers(s);
            let got = s.computed_power(it).expect("a power") - before;
            if got != pump { wrong.push(format!("{name}: {got:+} for {spell} cast by player {caster}")); }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn tokens_with_prowess(s: &GameState, name: &str) -> usize {
    let reg = catalog();
    s.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token && reg.interner().resolve(o.characteristics.name) == Some(name)
            && s.has_keyword(o.id, &KeywordAbility::Prowess))
        .count()
}

/// Each card made as many tokens with prowess as it says.
fn all_made(made: Vec<(&str, usize, usize)>) {
    let wrong: Vec<String> = made.into_iter().filter(|(_, got, want)| got != want)
        .map(|(name, got, want)| format!("{name}: {got} token(s) with prowess, not {want}")).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The spells and the Class: cast, and the tokens that come have prowess.
#[test]
fn tokens_made_by_a_spell_have_prowess() {
    let mut made = Vec::new();
    for (name, token, n) in [("Goblin Wizardry", "Goblin Wizard", 2), ("Jeskai Revelation", "Monk", 2),
        ("Stormchaser's Talent", "Otter", 1)] {
        let mut s = table();
        put_card(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
        let spell = put_card(&mut s, 0, Zone::Hand(0), name);
        let s = settle(cast(s, spell));
        made.push((name, tokens_with_prowess(&s, token), n));
    }
    all_made(made);
}

/// The two planeswalkers: the first loyalty ability makes the token.
#[test]
fn tokens_made_by_a_loyalty_ability_have_prowess() {
    let mut made = Vec::new();
    for (name, token) in [("Ral, Crackling Wit", "Otter"), ("Jaya, Fiery Negotiator", "Monk")] {
        let mut s = table();
        let pw = put_card(&mut s, 0, Zone::Battlefield, name);
        s.objects.get_mut(pw).unwrap().add_counters(arcana_core::types::CounterKind::Loyalty, 4);
        let s = settle(act(s, "the +1", |a| matches!(a,
            Action::ActivateAbility { source, ability_index, .. } if *source == pw && *ability_index == 0)));
        made.push((name, tokens_with_prowess(&s, token), 1));
    }
    all_made(made);
}

/// Monastery Mentor makes a Monk for a noncreature spell; Eris makes a
/// Dragon Elemental for the second spell of the turn.
#[test]
fn tokens_made_by_a_spell_trigger_have_prowess() {
    let mut made = Vec::new();
    for (name, token, spells) in [("Monastery Mentor", "Monk", 1), ("Eris, Roar of the Storm", "Dragon Elemental", 2)] {
        let mut s = table();
        put_card(&mut s, 0, Zone::Battlefield, name);
        for _ in 0..spells {
            let shock = put_card(&mut s, 0, Zone::Hand(0), "Shock");
            s = settle(cast(s, shock));
        }
        made.push((name, tokens_with_prowess(&s, token), 1));
    }
    all_made(made);
}

/// Elsha, Threefold Master makes a Monk for each combat damage dealt to a
/// player: one, at her printed power.
#[test]
fn tokens_made_by_combat_damage_have_prowess() {
    let mut s = table();
    let elsha = put_card(&mut s, 0, Zone::Battlefield, "Elsha, Threefold Master");
    for _ in 0..200 {
        if s.turn.phase == Phase::PostCombatMain { break; }
        let attack = [AttackerDeclaration { attacker: elsha, defending: DefendingEntity::Player(1) }];
        s = act(s, "a step on", |a| match a {
            Action::PassPriority => true,
            Action::DeclareAttackers { attackers } => *attackers == attack,
            Action::DeclareBlockers { blockers } => blockers.is_empty(),
            Action::SubmitResolutionChoice { .. } => true,
            _ => false,
        });
    }
    assert_eq!(s.player(1).life, 19, "Elsha connected");
    assert_eq!(tokens_with_prowess(&settle(s), "Monk"), 1);
}

fn cascade_triggers(s: &GameState, source: ObjectId) -> usize {
    s.stack_entries().iter()
        .filter(|e| matches!(e.kind, StackEntryKind::TriggeredAbility { .. }) && e.source == source)
        .count()
}

/// Each card lists the keyword once for each printed instance, and cast
/// from hand puts that many cascade triggers on the stack above itself.
/// Each trigger finds a Grizzly Bears, which is cast for nothing.
#[test]
fn every_swept_card_cascades_once_for_each_instance() {
    let mut wrong = Vec::new();
    for (name, n) in CASCADE {
        let listed = def(name).base_characteristics.keywords.iter()
            .filter(|k| matches!(k, KeywordAbility::Cascade)).count();
        let mut s = table();
        for _ in 0..n { put_card(&mut s, 0, Zone::Library(0), "Grizzly Bears"); }
        // The top of the library is the front of the list.
        let library = &mut s.player_mut(0).library_top_to_bottom;
        library.rotate_right(n);
        let spell = put_card(&mut s, 0, Zone::Hand(0), name);
        let mut s = cast(s, spell);
        // Several go on the stack in the engine's own order.
        while let Some(first) = Catchup::new(false).missing(&s) { s = engine::step(s, first, catalog()).0; }
        let on_stack = s.stack_entries().iter().rev().find(|e| matches!(e.kind, StackEntryKind::Spell { .. }))
            .map(|e| e.source).expect("the spell is on the stack");
        let triggers = cascade_triggers(&s, on_stack);
        let s = settle(s);
        // Noise Marine's enters trigger is answered with the first target
        // offered, which in id order is the Grizzly Bears, and they die. So
        // the Bears, like the card itself, count on the battlefield or in
        // the graveyard: either way they were cast and resolved.
        let landed = |card: &str| [Zone::Battlefield, Zone::Graveyard(0)].into_iter()
            .flat_map(|z| s.objects.objects_in_zone(z))
            .filter(|o| catalog().interner().resolve(o.characteristics.name) == Some(card)
                && o.characteristics.types.has(TypeLine::CREATURE))
            .count();
        let bears = landed("Grizzly Bears");
        let resolved = landed(name) == 1;
        if (listed, triggers, bears, resolved) != (n, n, n, true) {
            wrong.push(format!("{name}: listed {listed}, {triggers} trigger(s), {bears} Grizzly Bears cast, \
                resolved {resolved}; printed {n}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
