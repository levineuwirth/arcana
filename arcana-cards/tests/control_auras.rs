// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5jm: every Aura that says "You control enchanted …" does it with a
//! static ability (CR 604.1, 613.1b). Control changes as the Aura enters and
//! goes back as it leaves, and no trigger is involved in either.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetSelection};
use arcana_core::triggers::{PendingTrigger, TriggerCondition};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

/// Every registered card that says "You control enchanted …", by its Oracle
/// text. Soul Seizer // Ghastly Haunting is the one left out: its front face
/// cannot transform yet, so the Aura is never reached.
const CONTROL_AURAS: [&str; 34] = [
    "Abduction", "Annex", "Become the Pilot", "Biting Tether", "Carry Away", "Coerced to Kill",
    "Confiscate", "Conquer", "Control Magic", "Corrupted Conscience", "Domestication", "Domineer",
    "Dream Leash", "Duskmourn's Domination", "Enslave", "Enthralling Hold", "Grafted Identity",
    "Illusory Gains", "In Bolas's Clutches", "Kitnap", "Lay Claim", "Mark of the Oni",
    "Mind Control", "Persuasion", "Soul Ransom", "Spirit Away", "Steal Artifact",
    "Steal Enchantment", "Take Possession", "Threads of Disloyalty", "Tractor Beam", "Treachery",
    "Volition Reins", "Yavimaya's Embrace",
];

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn card(name: &str) -> CardId {
    let reg = catalog();
    reg.iter().find(|(_, d)| reg.interner().resolve(d.name) == Some(name))
        .unwrap_or_else(|| panic!("{name} is registered")).0
}

/// Player `active`'s first main phase.
fn main_phase(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 42);
    s.turn.active_player = active;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    s
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, cid: CardId, chars: Characteristics) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, player, zone, cid, chars));
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

fn put_card(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let cid = card(name);
    let chars = catalog().get(cid).unwrap().base_characteristics.clone();
    put(s, player, zone, cid, chars)
}

/// A 3/3 that is every kind of permanent an Aura here can enchant.
fn anything(s: &mut GameState, player: PlayerId) -> ObjectId {
    put(s, player, Zone::Battlefield, 0, Characteristics {
        types: TypeLine::new().with(TypeLine::CREATURE).with(TypeLine::ARTIFACT)
            .with(TypeLine::ENCHANTMENT).with(TypeLine::LAND).into(),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    })
}

/// `name` under player 0, on a permanent of player 1's.
fn enchant(name: &str) -> (GameState, ObjectId, ObjectId) {
    let mut s = main_phase(0);
    let host = anything(&mut s, 1);
    let aura = put_card(&mut s, 0, Zone::Battlefield, name);
    Effect::Attach { equipment_or_aura: aura, target: host }.execute(&mut s);
    (s, aura, host)
}

fn who(s: &GameState, id: ObjectId) -> PlayerId { s.objects.get(id).unwrap().controller }

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, catalog());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}, legal {legal:?}", s.pending_choice))
        .clone();
    engine::step(s, action, catalog()).0
}

fn pass(s: GameState) -> GameState { act(s, "pass", |a| matches!(a, Action::PassPriority)) }

fn cast(mut s: GameState, player: PlayerId, spell: ObjectId, at: ObjectId) -> GameState {
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        for _ in 0..3 { s.player_mut(player).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
    s = act(s, "cast", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && targets.targets == [TargetChoice::Object(at)]));
    assert_eq!(s.stack_size(), 1);
    s
}

/// Both players pass once, so the top of the stack resolves.
fn resolve_one(s: GameState) -> GameState { pass(pass(s)) }

fn changes(s: &GameState) -> Vec<(ObjectId, PlayerId, PlayerId)> {
    s.event_log.iter().filter_map(|e| match e {
        GameEvent::ControlChanged { object_id, old, new_ctrl } => Some((*object_id, *old, *new_ctrl)),
        _ => None,
    }).collect()
}

/// The next thing that happens after the Aura resolves is that its controller
/// has the creature and priority: nothing goes on the stack for it.
#[test]
fn control_changes_as_the_aura_resolves() {
    let mut s = main_phase(0);
    let bear = put_card(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    let aura = put_card(&mut s, 0, Zone::Hand(0), "Mind Control");
    s = cast(s, 0, aura, bear);
    assert_eq!(who(&s, bear), 1);
    s = resolve_one(s);
    assert_eq!((who(&s, bear), s.stack_size(), s.pending_trigger_queue.len()), (0, 0, 0));
    assert!(s.objects.get(bear).unwrap().status.summoning_sick);
    assert_eq!(changes(&s), [(bear, 1, 0)]);
}

#[test]
fn control_goes_back_as_the_aura_is_destroyed() {
    let mut s = main_phase(1);
    let bear = put_card(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    let aura = put_card(&mut s, 0, Zone::Battlefield, "Mind Control");
    Effect::Attach { equipment_or_aura: aura, target: bear }.execute(&mut s);
    let disenchant = put_card(&mut s, 1, Zone::Hand(1), "Disenchant");
    s = resolve_one(cast(s, 1, disenchant, aura));
    assert!(!s.objects.contains(aura));
    assert_eq!((who(&s, bear), s.stack_size(), s.pending_trigger_queue.len()), (1, 0, 0));
    assert_eq!(changes(&s), [(bear, 1, 0), (bear, 0, 1)]);
}

/// The creature dies with an Aura on it that its owner does not control: the
/// Aura goes with it and nothing is left to trigger.
#[test]
fn nothing_triggers_when_the_creature_dies() {
    let (mut s, aura, host) = enchant("Mind Control");
    Effect::DestroyPermanent { target: host }.execute(&mut s);
    let s = pass(s);
    assert!(!s.objects.contains(aura));
    assert_eq!((s.stack_size(), s.pending_trigger_queue.len()), (0, 0));
}

#[test]
fn every_control_aura_controls_what_it_enchants() {
    let mut wrong = Vec::new();
    for name in CONTROL_AURAS {
        let (mut s, aura, host) = enchant(name);
        let attached = who(&s, host);
        Effect::DestroyPermanent { target: aura }.execute(&mut s);
        let left = who(&s, host);
        if (attached, left) != (0, 1) || changes(&s).len() != 2 {
            wrong.push(format!("{name}: attached {attached}, left {left}"));
        }
    }
    assert!(wrong.is_empty(), "{} of {}: {wrong:#?}", wrong.len(), CONTROL_AURAS.len());
}

/// Does `effect` give someone control of `host` with no end of its own?
fn takes_control(effect: &Effect, host: ObjectId) -> bool {
    match effect {
        Effect::ChangeControl { target, .. } => *target == host,
        Effect::Sequence(effects) => effects.iter().any(|e| takes_control(e, host)),
        _ => false,
    }
}

/// No Aura in the catalog, listed above or not, takes or gives back what it
/// enchants with an enters or leaves trigger.
#[test]
fn no_aura_controls_by_a_trigger() {
    let reg = catalog();
    let mut asked = 0;
    let mut wrong = Vec::new();
    for (cid, def) in reg.iter()
        .filter(|(_, d)| d.spell_ability.as_ref().is_some_and(|a| a.text == "Enchant")) {
        let mut s = main_phase(0);
        let host = anything(&mut s, 1);
        let aura = put(&mut s, 0, Zone::Battlefield, cid, def.base_characteristics.clone());
        Effect::Attach { equipment_or_aura: aura, target: host }.execute(&mut s);
        for t in &def.triggered_abilities {
            let event = match t.trigger_condition {
                TriggerCondition::SelfEntersBattlefield => GameEvent::EntersBattlefield {
                    object_id: aura, from_zone: Zone::Stack, was_cast: true },
                TriggerCondition::SelfLeavesBattlefield => GameEvent::LeavesBattlefield {
                    object_id: aura, destination: Zone::Graveyard(0) },
                _ => continue,
            };
            asked += 1;
            let pending = PendingTrigger {
                source: aura, trigger_id: t.id, controller: 0, trigger_event: event,
                targets: TargetSelection { targets: vec![TargetChoice::Object(host)], ..Default::default() },
                effect_override: None, intervening_if: None, affected: None,
            };
            let effects = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || (t.effect)(&s, &pending, reg))).unwrap_or_default();
            if effects.iter().any(|e| takes_control(e, host)) {
                wrong.push(reg.interner().resolve(def.name).unwrap_or("?").to_string());
            }
        }
    }
    assert!(asked > 300, "only {asked} triggers asked");
    wrong.sort(); wrong.dedup();
    assert!(wrong.is_empty(), "{} Auras: {wrong:?}", wrong.len());
}

/// The other lines of these cards that are static are in force as soon as the
/// Aura is attached, too, and stop when it loses its abilities. Control goes
/// on: it applies before the abilities are lost (CR 613.6). So does all of
/// Coerced to Kill's other line, because one of its parts adds a creature
/// type, in layer 4, and the whole line is one ability.
#[test]
fn the_other_static_lines_need_no_trigger_either() {
    let printed = (Some(3), Some(3), vec![]);
    let assassin = catalog().interner().lookup("Assassin").unwrap();
    for (name, power, toughness, keywords) in [
        ("Become the Pilot", 5, 5, vec![]),
        ("Coerced to Kill", 1, 1, vec![KeywordAbility::Deathtouch]),
        ("Corrupted Conscience", 3, 3, vec![KeywordAbility::Infect]),
        ("Grafted Identity", 4, 4, vec![]),
        ("Spirit Away", 5, 5, vec![KeywordAbility::Flying]),
        ("Yavimaya's Embrace", 5, 5, vec![KeywordAbility::Trample]),
    ] {
        let (mut s, aura, host) = enchant(name);
        let now = |s: &GameState| (s.computed_power(host), s.computed_toughness(host), s.effective_keywords(host));
        let with = (Some(power), Some(toughness), keywords);
        assert_eq!(now(&s), with, "{name}");
        s.add_continuous_effect(ContinuousEffect::lose_all_abilities(900, aura, Duration::Permanent));
        let from_layer_4 = name == "Coerced to Kill";
        let then = if from_layer_4 { with.clone() } else { printed.clone() };
        assert_eq!((now(&s), who(&s, host)), (then, 0), "{name} without abilities");
        assert_eq!(s.has_subtype_now(host, assassin), from_layer_4, "{name}");
    }

    let (mut s, aura, host) = enchant("Tractor Beam");
    assert!(s.skips_untap(host));
    Effect::DestroyPermanent { target: aura }.execute(&mut s);
    assert!(!s.skips_untap(host));
}

/// What these Auras print as a trigger stays one, and it resolves after
/// control has changed.
#[test]
fn the_enters_triggers_that_are_printed_stay() {
    for (name, tapped_before, tapped_after) in [
        ("Abduction", true, false), ("Volition Reins", true, false),
        ("Kitnap", false, true), ("Tractor Beam", false, true),
    ] {
        let mut s = main_phase(0);
        let bear = put_card(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
        s.objects.get_mut(bear).unwrap().status.tapped = tapped_before;
        let aura = put_card(&mut s, 0, Zone::Hand(0), name);
        s = resolve_one(cast(s, 0, aura, bear));
        let tapped = |s: &GameState| s.objects.get(bear).unwrap().is_tapped();
        assert_eq!((who(&s, bear), s.stack_size(), tapped(&s)), (0, 1, tapped_before), "{name}");
        s = resolve_one(s);
        assert_eq!((who(&s, bear), s.stack_size(), tapped(&s)), (0, 0, tapped_after), "{name}");
        assert_eq!(changes(&s).len(), 1, "{name}");
    }
}

/// Go on to the first moment of `step` at which someone has priority.
fn go_to(mut s: GameState, step: Step) -> GameState {
    for _ in 0..200 {
        if s.turn.step == step && s.pending_choice.is_none() { return s; }
        s = act(s, "way on", |a| match a {
            Action::PassPriority => true,
            Action::DeclareAttackers { attackers } => attackers.is_empty(),
            Action::DeclareBlockers { blockers } => blockers.is_empty(),
            _ => false,
        });
    }
    panic!("never reached {step:?}");
}

#[test]
fn the_upkeep_triggers_that_are_printed_stay() {
    for (name, life, counters) in [("Enslave", 19, 0), ("Biting Tether", 20, 1)] {
        let mut s = main_phase(1);
        for p in [0, 1] { for _ in 0..5 {
            let id = put_card(&mut s, p, Zone::Library(p), "Forest");
            s.player_mut(p).library_top_to_bottom.push(id);
        } }
        let bear = put_card(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
        let aura = put_card(&mut s, 0, Zone::Battlefield, name);
        Effect::Attach { equipment_or_aura: aura, target: bear }.execute(&mut s);
        s = go_to(s, Step::Upkeep);
        assert_eq!((s.turn.active_player, s.stack_size()), (0, 1), "{name}");
        s = resolve_one(s);
        assert_eq!(s.player(1).life, life, "{name}");
        assert_eq!(s.objects.get(bear).unwrap().count_counters(CounterKind::MinusOneMinusOne), counters, "{name}");
    }
}

/// Wrangle, for a turn, on a creature an Aura took: it goes back to the Aura's
/// controller, and not to its owner who cast the spell.
#[test]
fn a_creature_taken_for_a_turn_goes_back_to_the_aura() {
    for aura_leaves in [false, true] {
        let mut s = main_phase(1);
        let bear = put_card(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
        let aura = put_card(&mut s, 0, Zone::Battlefield, "Mind Control");
        Effect::Attach { equipment_or_aura: aura, target: bear }.execute(&mut s);
        let wrangle = put_card(&mut s, 1, Zone::Hand(1), "Wrangle");
        s = resolve_one(cast(s, 1, wrangle, bear));
        assert_eq!(who(&s, bear), 1);
        if aura_leaves { Effect::DestroyPermanent { target: aura }.execute(&mut s); }
        s = go_to(s, Step::End);
        while s.stack_size() > 0 { s = resolve_one(s); }
        assert_eq!(who(&s, bear), u8::from(aura_leaves), "the Aura left: {aura_leaves}");
    }
}

/// Three Auras by turns on one creature, the last of them removed.
#[test]
fn the_newest_aura_decides_and_the_next_newest_after_it() {
    let mut s = main_phase(0);
    let bear = put_card(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    let auras = [(0, "Control Magic"), (1, "Persuasion"), (0, "Confiscate")].map(|(p, name)| {
        let aura = put_card(&mut s, p, Zone::Battlefield, name);
        Effect::Attach { equipment_or_aura: aura, target: bear }.execute(&mut s);
        assert_eq!(who(&s, bear), p, "{name}");
        aura
    });
    for (aura, then) in auras.into_iter().rev().zip([1, 0, 1]) {
        Effect::DestroyPermanent { target: aura }.execute(&mut s);
        assert_eq!(who(&s, bear), then);
    }
}

/// Stealing the Aura steals what it enchants.
#[test]
fn whoever_steals_the_aura_has_the_creature() {
    let (mut s, aura, host) = enchant("Mind Control");
    let steal = put_card(&mut s, 1, Zone::Battlefield, "Steal Enchantment");
    Effect::Attach { equipment_or_aura: steal, target: aura }.execute(&mut s);
    assert_eq!((who(&s, aura), who(&s, host)), (1, 1));
    Effect::DestroyPermanent { target: steal }.execute(&mut s);
    assert_eq!((who(&s, aura), who(&s, host)), (0, 0));
}
