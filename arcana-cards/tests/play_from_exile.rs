// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nu: "Exile the top card of your library. You may play that card" lets
//! a land be played too (CR 601.1a), for as long as the card says.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::events::GameEvent;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, PlayUntil, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationContext, CardDefinition, CardRegistry};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetSelection};
use arcana_core::triggers::{PendingTrigger, TriggeredAbilityDef};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;

const TURN: PlayUntil = PlayUntil::EndOfTurn;
const NEXT: PlayUntil = PlayUntil::EndOfYourNextTurn;
const UPKEEP: PlayUntil = PlayUntil::YourNextUpkeep;
const END: PlayUntil = PlayUntil::YourNextEndStep;

/// The cards of the sweep: how many cards each exiles, and until when they
/// may be played. Waltz of Rage does it from a delayed trigger, and is played
/// below.
const PLAYS: [(&str, u32, PlayUntil); 57] = [
    ("A-Ardent Dustspeaker", 2, TURN), ("Abbot of Keral Keep", 1, TURN), ("Act on Impulse", 3, TURN),
    ("Aerial Caravan", 1, TURN), ("Annie Flash, the Veteran", 2, TURN),
    ("Araña, Heart of the Spider", 1, TURN), ("Ardent Dustspeaker", 2, TURN),
    ("Bell Borca, Spectral Sergeant", 1, TURN), ("Birgi, God of Storytelling", 2, TURN),
    ("Bonehoard Dracosaur", 2, TURN), ("Chandra, Heart of Fire", 3, TURN), ("Chaos Channeler", 1, TURN),
    ("Charforger", 1, TURN), ("Count on Luck", 1, TURN), ("Diversion Specialist", 1, TURN),
    ("Emberheart Challenger", 1, TURN), ("Endrider Spikespitter", 1, TURN), ("Flame Channeler", 1, TURN),
    ("Grotag Night-Runner", 1, TURN), ("Gwen Stacy", 1, TURN), ("Harnesser of Storms", 1, TURN),
    ("Hedron Detonator", 1, TURN), ("Hidetsugu, Devouring Chaos", 1, TURN), ("Irascible Wolverine", 1, TURN),
    ("Ire Shaman", 1, TURN), ("Jewel Mine Overseer", 1, TURN), ("Kami of Celebration", 1, TURN),
    ("Kellan, Planar Trailblazer", 1, TURN), ("Meria, Scholar of Antiquity", 1, TURN),
    ("Moria Marauder", 1, TURN), ("Parapet Thrasher", 1, TURN), ("Professional Face-Breaker", 1, TURN),
    ("Prophetic Flamespeaker", 1, TURN), ("Scion of Opulence", 1, TURN), ("Stromkirk Occultist", 1, TURN),
    ("Syr Carah, the Bold", 1, TURN), ("Tempered in Solitude", 1, TURN), ("The Powerful Dragon", 1, TURN),
    ("Tuskeri Firewalker", 1, TURN), ("Urabrask, Heretic Praetor", 1, TURN), ("Alania's Pathmaker", 1, NEXT),
    ("Armory Paladin", 1, NEXT), ("Captive Weird", 1, NEXT), ("Cleon, Merry Champion", 1, NEXT),
    ("Clockwork Percussionist", 1, NEXT), ("Equilibrium Adept", 1, NEXT), ("Gila Courser", 1, NEXT),
    ("Kulrath Zealot", 1, NEXT), ("Prosper, Tome-Bound", 1, NEXT), ("Reckless Impulse", 2, NEXT),
    ("Sizzling Changeling", 1, NEXT), ("Stella Lee, Wild Card", 1, NEXT), ("The Legend of Roku", 3, NEXT),
    ("Wrenn's Resolve", 2, NEXT), ("Elkin Bottle", 1, UPKEEP), ("Dragonhawk, Fate's Tempest", 1, END),
    ("Yasmin Khan", 1, END),
];

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn add(s: &mut GameState, name: &str, zone: Zone) -> ObjectId {
    let r = registry();
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let owner = match zone { Zone::Library(p) | Zone::Graveyard(p) | Zone::Hand(p) => p, _ => 0 };
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card, r.get(card).unwrap().initial_characteristics().clone()));
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

/// Player 0's first main phase, with mana for any card here and `top` on top
/// of their library.
fn table(top: &[&str]) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    let rest = ["Runeclaw Bear"; 8];
    for (p, cards) in [(0, [top, &rest].concat()), (1, rest.to_vec())] {
        for card in cards {
            let id = add(&mut s, card, Zone::Library(p));
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    fill(&mut s, 0);
    s
}

fn fill(s: &mut GameState, p: PlayerId) {
    for c in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(p).mana_pool.add_mana(c, 3, NULL_OBJECT_ID);
    }
}

fn step(s: GameState, a: Action) -> GameState { engine::step(s, a, registry()).0 }

/// Pass, or give the first answer, until `until` holds.
fn go_on(mut s: GameState, until: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..400 {
        if until(&s) { return s }
        let legal = legal_actions(&s, registry());
        let a = legal.iter().find(|a| a.is_pass()).unwrap_or(&legal[0]).clone();
        s = step(s, a);
    }
    panic!("it never came")
}

fn resolve(s: GameState, a: Action) -> GameState {
    go_on(step(s, a), |s| s.stack_is_empty() && s.pending_choice.is_none())
}

fn cast(s: GameState, card: ObjectId, at: Option<ObjectId>) -> GameState {
    let a = legal_actions(&s, registry()).into_iter().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == card && targets.targets.first() == at.map(TargetChoice::Object).as_ref())).expect("it is castable");
    resolve(s, a)
}

/// The next first main phase, with its player to act and mana to spend.
fn next_main(s: &GameState) -> GameState {
    let turn = s.turn.turn_number;
    let mut s = go_on(s.clone(), |s| s.turn.turn_number > turn && s.turn.phase == Phase::PreCombatMain
        && s.stack_is_empty() && s.priority_player() == s.active_player());
    let p = s.active_player();
    fill(&mut s, p);
    s
}

fn names(s: &GameState, zone: Zone) -> Vec<&'static str> {
    let mut n: Vec<_> = s.objects_in_zone(zone)
        .map(|o| registry().interner().resolve(o.characteristics.name).unwrap()).collect();
    n.sort_unstable();
    n
}

/// The plays of exiled cards offered now, with what each plays.
fn plays(s: &GameState) -> Vec<(&'static str, Action)> {
    let mut found: Vec<_> = legal_actions(s, registry()).into_iter().filter_map(|a| {
        let (Action::PlayLand { object_id, .. } | Action::CastSpell { object_id, .. }) = &a else { return None };
        let o = s.objects.get(*object_id).filter(|o| o.zone == Zone::Exile)?;
        Some((registry().interner().resolve(o.characteristics.name).unwrap(), a))
    }).collect();
    found.sort_by_key(|(name, _)| *name);
    found.dedup_by_key(|(name, _)| *name);
    found
}

fn offered(s: &GameState) -> Vec<&'static str> { plays(s).into_iter().map(|(name, _)| name).collect() }

/// This turn, the opponent's, the next one and the one after the opponent's
/// next: what may be played from exile in each main phase.
fn offered_over_four_turns(s: GameState) -> [Vec<&'static str>; 4] {
    let mut at = vec![s];
    for _ in 0..3 { let next = next_main(at.last().unwrap()); at.push(next); }
    let mut all = at.iter().map(offered);
    std::array::from_fn(|_| all.next().unwrap())
}

/// Player 0 to act in this step of turn `turn`, with mana to spend.
fn at(s: &GameState, turn: u32, step: Step) -> GameState {
    let mut s = go_on(s.clone(), |s| s.turn.turn_number == turn && s.turn.step == step
        && s.stack_is_empty() && s.priority_player() == 0);
    fill(&mut s, 0);
    s
}

/// The steps in which player 0 may play an exiled card, of the upkeep, the
/// main phase and the end step of this turn and the next `turns`.
fn played_in(s: &GameState, turns: u32) -> Vec<(u32, Step)> {
    let now = s.turn.turn_number;
    let mut found = Vec::new();
    let mut s = s.clone();
    let steps = [Step::Upkeep, Step::Main, Step::End];
    let from = steps.iter().position(|step| *step == s.turn.step).unwrap();
    for (turn, step) in (now..=now + turns).flat_map(|turn| steps.map(|step| (turn, step))).skip(from) {
        s = at(&s, turn, step);
        if !offered(&s).is_empty() { found.push((turn - now, step)); }
    }
    found
}

fn activate(s: GameState, card: ObjectId) -> GameState {
    let a = legal_actions(&s, registry()).into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == card)).expect("it can be activated");
    resolve(s, a)
}

/// What the abilities of a card do when each is resolved for player 0.
fn effects_of(def: &CardDefinition) -> Vec<Effect> {
    let r = registry();
    let card = r.card_id_by_name(r.interner().resolve(def.name).unwrap()).unwrap();
    let mut s = table(&[]);
    let source = s.allocate_object_id();
    s.objects.insert(GameObject::new(source, 0, Zone::Battlefield, card, def.base_characteristics.clone()));
    let none = TargetSelection::new;
    let mut did = Vec::new();
    for a in def.spell_ability.iter().filter(|a| a.modal.is_none()) {
        let entry = StackEntry::new_spell(source, 0, card, def.base_characteristics.clone(), none(), Vec::new(), None);
        did.extend((a.effect)(&s, &entry, r));
    }
    let triggered = |a: &TriggeredAbilityDef| {
        let trigger = PendingTrigger {
            source, trigger_id: a.id, controller: 0, trigger_event: GameEvent::PhaseBegins { phase: Phase::PreCombatMain },
            targets: none(), effect_override: None, intervening_if: None, affected: None,
        };
        (a.effect)(&s, &trigger, r)
    };
    did.extend(def.triggered_abilities.iter().flat_map(&triggered));
    for (ability_index, a) in def.activated_abilities.iter().enumerate() {
        let ctx = ActivationContext {
            source, controller: 0, ability_index, targets: none(), x_value: None, card_id: card, sacrificed: Vec::new(),
        };
        did.extend((a.effect)(&s, &ctx, r));
    }
    // Kellan gains the ability from another one.
    let gained: Vec<_> = did.iter().filter_map(|e| match e {
        Effect::GrantTriggeredAbility { ability, .. } => Some(triggered(ability)),
        _ => None,
    }).flatten().collect();
    did.extend(gained);
    did
}

#[test]
fn every_swept_card_says_play_and_until_when() {
    let mut wrong = Vec::new();
    assert_eq!(PLAYS.iter().map(|(name, ..)| name).collect::<BTreeSet<_>>().len(), PLAYS.len());
    for (name, count, until) in PLAYS {
        let def = registry().get_by_str(name).unwrap_or_else(|| panic!("unregistered: {name}"));
        let did: Vec<_> = effects_of(def).into_iter().filter_map(|e| match e {
            Effect::ExileTopMayPlay { player: 0, count, until } => Some((count, Some(until))),
            Effect::ImpulseExile { count, .. } => Some((count, None)),
            _ => None,
        }).collect();
        // Syr Carah's one ability is two here, for her own damage and a spell's.
        if did.is_empty() || did.iter().any(|d| *d != (count, Some(until))) { wrong.push(format!("{name}: {did:?}, printed {count}, {until:?}")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Cast, with two lands and a spell among what they exile.
#[test]
fn a_spell_exiles_lands_to_play() {
    for (card, exiled, next_turn) in [
        ("Act on Impulse", vec!["Forest", "Grizzly Bears", "Island"], false),
        ("Reckless Impulse", vec!["Forest", "Grizzly Bears"], true),
        ("Wrenn's Resolve", vec!["Forest", "Grizzly Bears"], true),
    ] {
        let mut s = table(&["Grizzly Bears", "Forest", "Island"]);
        let spell = add(&mut s, card, Zone::Hand(0));
        let s = cast(s, spell, None);
        assert_eq!(names(&s, Zone::Exile), exiled, "{card}");
        let later = if next_turn { exiled.clone() } else { Vec::new() };
        assert_eq!(offered_over_four_turns(s.clone()), [exiled.clone(), vec![], later, vec![]], "{card}");
        // One land a turn, wherever it comes from.
        for s in [Some(s.clone()), next_turn.then(|| next_main(&next_main(&s)))].into_iter().flatten() {
            let (_, forest) = plays(&s).into_iter().find(|(name, _)| *name == "Forest").unwrap();
            let after = resolve(s, forest);
            assert!(names(&after, Zone::Battlefield).contains(&"Forest"), "{card}");
            assert_eq!(offered(&after), ["Grizzly Bears"], "{card}: one land a turn");
        }
    }
}

/// An upkeep trigger: its card is for that turn, and the next upkeep has
/// another.
#[test]
fn count_on_luck_exiles_a_land_for_the_turn() {
    let mut s = table(&["Forest"]);
    add(&mut s, "Count on Luck", Zone::Battlefield);
    let mine = next_main(&next_main(&s));
    assert_eq!((names(&mine, Zone::Exile), offered(&mine)), (vec!["Forest"], vec!["Forest"]));
    let mine = next_main(&next_main(&mine));
    assert_eq!((names(&mine, Zone::Exile), offered(&mine)), (vec!["Forest", "Runeclaw Bear"], vec!["Runeclaw Bear"]));
}

/// Exiled in the end step, when "this turn" is as good as over.
#[test]
fn prosper_exiles_a_card_for_the_next_turn() {
    for top in ["Forest", "Grizzly Bears"] {
        let mut s = table(&[top]);
        add(&mut s, "Prosper, Tome-Bound", Zone::Battlefield);
        let theirs = next_main(&s);
        assert_eq!((names(&theirs, Zone::Exile), offered(&theirs)), (vec![top], vec![]));
        let mine = next_main(&theirs);
        assert_eq!(offered(&mine), [top]);
        // By the turn after that there is another card, and not this one.
        assert_eq!(offered(&next_main(&next_main(&mine))), ["Runeclaw Bear"]);
    }
}

/// A trigger made for the turn, for each of your creatures that dies.
#[test]
fn waltz_of_rage_exiles_cards_until_the_next_turn_ends() {
    let mut s = table(&["Forest", "Grizzly Bears"]);
    let dancer = add(&mut s, "Colossal Dreadmaw", Zone::Battlefield);
    for _ in 0..2 { add(&mut s, "Runeclaw Bear", Zone::Battlefield); }
    let waltz = add(&mut s, "Waltz of Rage", Zone::Hand(0));
    let s = cast(s, waltz, Some(dancer));
    let both = ["Forest", "Grizzly Bears"];
    assert_eq!(names(&s, Zone::Exile), both);
    assert_eq!(offered_over_four_turns(s), [both.to_vec(), vec![], both.to_vec(), vec![]]);
}

/// "Until the beginning of your next upkeep": through the opponent's turn,
/// and gone before anyone could act in that upkeep. Used in your upkeep, it is
/// for the next one.
#[test]
fn elkin_bottle_exiles_a_card_until_the_next_upkeep() {
    let mut s = table(&["Shock", "Shock", "Shock"]);
    let bottle = add(&mut s, "Elkin Bottle", Zone::Battlefield);
    let used = activate(s.clone(), bottle);
    assert_eq!(names(&used, Zone::Exile), ["Shock"]);
    let turn = [(0, Step::Main), (0, Step::End), (1, Step::Upkeep), (1, Step::Main), (1, Step::End)];
    assert_eq!(played_in(&used, 3), turn);
    let used = activate(at(&s, s.turn.turn_number + 2, Step::Upkeep), bottle);
    assert_eq!(played_in(&used, 2), [&[(0, Step::Upkeep)], &turn[..]].concat());
}

/// "Until your next end step": this turn's when it is still to come, and the
/// next turn's from the end step on or from an opponent's turn.
#[test]
fn yasmin_khan_exiles_a_card_until_the_next_end_step() {
    let mut s = table(&["Shock", "Shock", "Shock"]);
    let yasmin = add(&mut s, "Yasmin Khan", Zone::Battlefield);
    let now = s.turn.turn_number;
    assert_eq!(played_in(&activate(s.clone(), yasmin), 2), [(0, Step::Main)]);
    let ending = activate(at(&s, now, Step::End), yasmin);
    assert_eq!(played_in(&ending, 2),
        [(0, Step::End), (1, Step::Upkeep), (1, Step::Main), (1, Step::End), (2, Step::Upkeep), (2, Step::Main)]);
    let theirs = activate(at(&s, now + 1, Step::End), yasmin);
    assert_eq!(played_in(&theirs, 3), [(0, Step::End), (1, Step::Upkeep), (1, Step::Main)]);
}

/// A card for each creature with power 4 or greater, itself among them, to
/// play until the end step.
#[test]
fn dragonhawk_exiles_cards_until_the_end_step() {
    let mut s = table(&["Forest", "Shock"]);
    add(&mut s, "Colossal Dreadmaw", Zone::Battlefield);
    let hawk = add(&mut s, "Dragonhawk, Fate's Tempest", Zone::Hand(0));
    let s = cast(s, hawk, None);
    assert_eq!((names(&s, Zone::Exile), offered(&s)), (vec!["Forest", "Shock"], vec!["Forest", "Shock"]));
    assert_eq!(played_in(&s, 2), [(0, Step::Main)]);
}
