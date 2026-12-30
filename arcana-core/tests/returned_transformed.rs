// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Exile it, then return it to the battlefield transformed" (CR 400.7,
//! 712.14a), with each kind of permanent on the back: a Saga, a creature and
//! a planeswalker.
//!
//! What comes back is a new object that enters the battlefield. It has no
//! counters, Auras or damage of the old one, what triggers on an arrival
//! triggers, a planeswalker has its loyalty (306.5b) and a Saga its first
//! lore counter (715.3a). A token that was exiled does not come back
//! (111.8).

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{Condition, DiscardChoice, Effect};
use arcana_core::engine::step;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{CmcCondition, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerSelf, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

const LORE: CounterKind = CounterKind::Lore;

/// An ability's effect: its controller gains 10^(id-1) life, so the
/// `LifeGained` events tell which abilities resolved.
fn tell(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::GainLife { player: trig.controller, amount: 10u32.pow(trig.trigger_id - 1) }]
}

fn come_back(id: ObjectId, controller: Option<PlayerId>) -> Vec<Effect> {
    vec![
        Effect::ExilePermanent { target: id },
        Effect::ReturnFromExileAs {
            target: id, controller, tapped: false, transformed: true,
            counters: Vec::new(), becomes: Vec::new(),
        },
    ]
}

/// "At the beginning of your end step, exile this, then return it to the
/// battlefield transformed under your control."
fn under_your_control(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    come_back(trig.source, Some(trig.controller))
}

/// The same, "under its owner's control".
fn under_its_owners(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    come_back(trig.source, None)
}

type EffectFn = fn(&GameState, &PendingTrigger, &CardRegistry) -> Vec<Effect>;

fn ability(id: u32, trigger_condition: TriggerCondition, effect: EffectFn) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        id, trigger_condition, intervening_if: None, effect,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    }
}

fn chapter(n: u32) -> TriggerCondition {
    TriggerCondition::CounterAdded { on: TriggerSelf::Source, kind: Some(LORE), chapter: Some(n) }
}

fn end_step() -> TriggerCondition {
    TriggerCondition::StepBegins {
        step: Step::End, whose: arcana_core::targets::ControllerConstraint::You,
    }
}

fn sheet(reg: &mut CardRegistry, name: &str, types: u16, subtype: &str) -> Characteristics {
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(reg.interner_mut().intern(subtype));
    let creature = types & TypeLine::CREATURE != 0;
    Characteristics {
        name: reg.interner_mut().intern(name),
        types: TypeLine(types),
        subtypes,
        power: creature.then_some(PtValue::Fixed(2)),
        toughness: creature.then_some(PtValue::Fixed(2)),
        loyalty: (types & TypeLine::PLANESWALKER != 0).then_some(4),
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Back { Saga, Creature, Planeswalker }

/// A creature that returns transformed, showing `back`: ability 1 returns it
/// and is the front's, 2 and 3 are chapters I and II of a Saga back, 4 is the
/// back's "when this enters" and 5 the front's.
fn card(reg: &mut CardRegistry, back: Back, effect: EffectFn) -> CardId {
    let front = sheet(reg, &format!("Before {back:?}"), TypeLine::CREATURE, "Human");
    let (types, subtype) = match back {
        Back::Saga => (TypeLine::ENCHANTMENT, "Saga"),
        Back::Creature => (TypeLine::CREATURE, "Bear"),
        Back::Planeswalker => (TypeLine::PLANESWALKER, "Someone"),
    };
    let chars = sheet(reg, &format!("After {back:?}"), types, subtype);
    let mut def = CardDefinition::new(front.name, front)
        .with_transform_back(CardFace { name: chars.name, characteristics: chars, spell_ability: None })
        .with_triggered_ability(ability(1, end_step(), effect))
        .with_trigger_face_gate(1, 0)
        .with_triggered_ability(ability(4, TriggerCondition::SelfEntersBattlefield, tell))
        .with_trigger_face_gate(4, 1)
        .with_triggered_ability(ability(5, TriggerCondition::SelfEntersBattlefield, tell))
        .with_trigger_face_gate(5, 0);
    if back == Back::Saga {
        for n in [1, 2] {
            def = def.with_triggered_ability(ability(n + 1, chapter(n), tell)).with_trigger_face_gate(n + 1, 1);
        }
    }
    reg.register(def)
}

/// "Whenever another permanent enters": ability 6.
fn watcher(reg: &mut CardRegistry) -> CardId {
    let chars = sheet(reg, "Watcher", TypeLine::ARTIFACT, "Clue");
    reg.register(CardDefinition::new(chars.name, chars).with_triggered_ability(ability(6,
        TriggerCondition::ZoneChange {
            filter: ObjectFilter::permanent().excluding_source(), from: None, to: Zone::Battlefield,
        }, tell)))
}

/// Player 0's second main phase, twenty blank cards in each library.
fn table() -> GameState {
    let mut s = GameState::new(2, 3);
    s.turn.turn_number = 3;
    s.turn.active_player = 0;
    s.turn.phase = Phase::PostCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0u8, 1] {
        for _ in 0..20 {
            let id = s.allocate_object_id();
            s.objects.insert(GameObject::new(id, p, Zone::Library(p), 0, Characteristics {
                types: TypeLine::ENCHANTMENT.into(), ..Default::default()
            }));
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    s
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, card: CardId) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(arcana_core::engine::instantiate_card_object(reg, id, owner, Zone::Battlefield, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

fn act(s: GameState, reg: &CardRegistry) -> GameState {
    let actions = legal_actions(&s, reg);
    let a = actions.iter().find(|a| a.is_pass())
        .or_else(|| actions.iter().find(|a| !matches!(a, Action::Concede)))
        .expect("something to do").clone();
    step(s, a, reg).0
}

/// Play to the end step and on until everything there has resolved.
fn through_the_end_step(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..100 {
        if s.turn.step == Step::End && s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        s = act(s, reg);
    }
    panic!("the end step never settled");
}

/// Play on to player 0's next precombat main phase and through what
/// triggered as it began.
fn next_main(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..300 {
        if s.turn.phase == Phase::PreCombatMain && s.turn.active_player == 0
            && s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        s = act(s, reg);
    }
    panic!("never reached the next main phase");
}

/// The abilities that have resolved, sorted.
fn told(s: &GameState) -> Vec<u32> {
    let mut ids: Vec<u32> = s.event_log.iter().filter_map(|e| match e {
        GameEvent::LifeGained { amount, .. } => Some(amount.ilog10() + 1),
        _ => None,
    }).collect();
    ids.sort_unstable();
    ids
}

/// The permanents that came from exile.
fn returned(s: &GameState) -> Vec<ObjectId> {
    s.event_log.iter().filter_map(|e| match e {
        GameEvent::ZoneChange { from: Zone::Exile, to: Zone::Battlefield, new_id, .. } => Some(*new_id),
        _ => None,
    }).collect()
}

const BACKS: [Back; 3] = [Back::Saga, Back::Creature, Back::Planeswalker];

#[test]
fn what_returns_is_a_new_object_with_its_back_face_up() {
    for back in BACKS {
        let mut reg = CardRegistry::new();
        let (card, watcher) = (card(&mut reg, back, under_your_control), watcher(&mut reg));
        let mut s = table();
        put(&mut s, &reg, 0, watcher);
        let old = put(&mut s, &reg, 0, card);
        s.objects.get_mut(old).unwrap().add_counters(CounterKind::PlusOnePlusOne, 3);
        s.objects.get_mut(old).unwrap().add_counters(LORE, 2);
        s.objects.get_mut(old).unwrap().tap();
        // An Aura on it.
        let aura = s.allocate_object_id();
        let mut worn = GameObject::new(aura, 1, Zone::Battlefield, 0, Characteristics {
            types: TypeLine::ENCHANTMENT.into(), is_aura: true, ..Default::default()
        });
        worn.attached_to = Some(old);
        s.objects.insert(worn);
        s.objects.get_mut(old).unwrap().attachments.push(aura);

        let s = through_the_end_step(s, &reg);
        assert!(s.objects.get(old).is_none(), "{back:?}: the old object is gone");
        let new = returned(&s);
        assert_eq!(new.len(), 1, "{back:?}: one return");
        let it = s.objects.get(new[0]).unwrap();
        assert_eq!((it.zone, it.visible_face), (Zone::Battlefield, 1), "{back:?}");
        assert_eq!(Some(it.characteristics.name), reg.interner().lookup(&format!("After {back:?}")));
        assert_eq!(it.count_counters(CounterKind::PlusOnePlusOne), 0, "{back:?}: no old counters");
        assert_eq!(it.count_counters(LORE), u32::from(back == Back::Saga), "{back:?}: lore counters");
        assert_eq!(it.count_counters(CounterKind::Loyalty), if back == Back::Planeswalker { 4 } else { 0 });
        assert!(it.attachments.is_empty() && !it.is_tapped() && it.status.summoning_sick, "{back:?}");
        assert!(s.objects.objects_in_zone(Zone::Battlefield).all(|o| !o.characteristics.is_aura),
            "{back:?}: the Aura fell off");
        // The back's own "enters" and the watcher's, not the front's; and
        // chapter I of the Saga.
        assert_eq!(told(&s), if back == Back::Saga { vec![2, 4, 6] } else { vec![4, 6] }, "{back:?}");
    }
}

/// A Saga that returned goes on with its second chapter the next turn.
#[test]
fn a_saga_that_returned_is_told_from_its_first_chapter() {
    let mut reg = CardRegistry::new();
    let card = card(&mut reg, Back::Saga, under_your_control);
    let mut s = table();
    put(&mut s, &reg, 0, card);
    let s = through_the_end_step(s, &reg);
    let it = returned(&s)[0];
    let s = next_main(s, &reg);
    assert_eq!(told(&s), [2, 3, 4]);
    assert!(s.objects.get(it).is_none(), "sacrificed after its last chapter");
}

/// A token copy of a permanent with its back face up has that face, and
/// enters with a lore counter if it is a Saga (CR 707.2, 715.3a).
#[test]
fn a_token_copy_of_the_saga_starts_at_its_first_chapter() {
    let mut reg = CardRegistry::new();
    let card = card(&mut reg, Back::Saga, under_your_control);
    let mut s = table();
    put(&mut s, &reg, 0, card);
    let mut s = through_the_end_step(s, &reg);
    let it = returned(&s)[0];
    Effect::CopyPermanent { target: it }.execute(&mut s);
    let token = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.is_token).expect("the copy").clone();
    assert_eq!((token.visible_face, token.count_counters(LORE)), (1, 1));
    assert_eq!(s.objects.get(it).unwrap().count_counters(LORE), 1, "the original keeps its own count");
}

/// The player who gets it is the one the text names.
#[test]
fn it_returns_to_the_player_the_text_names() {
    for back in BACKS {
        for (effect, gets) in [(under_your_control as EffectFn, 0), (under_its_owners, 1)] {
            let mut reg = CardRegistry::new();
            let card = card(&mut reg, back, effect);
            let mut s = table();
            // Player 1's card, which player 0 controls.
            let old = put(&mut s, &reg, 1, card);
            s.objects.get_mut(old).unwrap().controller = 0;
            let s = through_the_end_step(s, &reg);
            let it = s.objects.get(returned(&s)[0]).unwrap();
            assert_eq!((it.owner, it.controller), (1, gets), "{back:?}");
        }
    }
}

#[test]
fn a_token_does_not_come_back() {
    for back in BACKS {
        let mut reg = CardRegistry::new();
        let card = card(&mut reg, back, under_your_control);
        let mut s = table();
        let token = put(&mut s, &reg, 0, card);
        s.objects.get_mut(token).unwrap().is_token = true;
        let s = through_the_end_step(s, &reg);
        assert!(s.objects.get(token).is_none(), "{back:?}: it was exiled");
        assert!(returned(&s).is_empty(), "{back:?}: and stayed gone");
        assert!(s.objects.objects_in_zone(Zone::Battlefield).next().is_none(), "{back:?}");
    }
}

/// Destroyed in response, it is not found where it went.
#[test]
fn one_that_left_in_response_does_not_come_back() {
    let mut reg = CardRegistry::new();
    let card = card(&mut reg, Back::Creature, under_your_control);
    let mut s = table();
    let old = put(&mut s, &reg, 0, card);
    while s.stack_is_empty() { s = act(s, &reg); }
    Effect::DestroyPermanent { target: old }.execute(&mut s);
    let s = through_the_end_step(s, &reg);
    assert!(returned(&s).is_empty());
    assert_eq!(s.objects.objects_in_zone(Zone::Graveyard(0)).count(), 1);
}

// --- As part of a longer instruction ----------------------------------------

/// "Draw a card, then discard a card. If there are N or more cards in your
/// graveyard, exile this, then return it transformed." The discard is asked
/// for, and the rest of the instruction still finds the card.
fn loot_then_come_back(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::DrawCards { player: trig.controller, count: 1 },
        Effect::Discard { player: trig.controller, count: 1, choice: DiscardChoice::ControllerChooses },
        Effect::Conditional {
            condition: Condition::GraveyardCount(trig.controller, CmcCondition::Ge(2)),
            then: Box::new(Effect::Sequence(come_back(trig.source, None))),
            otherwise: None,
        },
    ]
}

#[test]
fn it_returns_after_a_question_in_the_same_instruction() {
    for already in [0, 1] {
        let mut reg = CardRegistry::new();
        let card = card(&mut reg, Back::Planeswalker, loot_then_come_back);
        let mut s = table();
        let old = put(&mut s, &reg, 0, card);
        for zone in [Zone::Hand(0)].into_iter().chain((0..already).map(|_| Zone::Graveyard(0))) {
            let id = s.allocate_object_id();
            s.objects.insert(GameObject::new(id, 0, zone, 0, Characteristics {
                types: TypeLine::ENCHANTMENT.into(), ..Default::default()
            }));
        }
        let s = through_the_end_step(s, &reg);
        assert_eq!(s.objects.objects_in_zone(Zone::Graveyard(0)).count(), already + 1, "one card was discarded");
        assert_eq!(returned(&s).len(), already, "the discarded card is counted");
        assert_eq!(s.objects.get(old).is_none(), already == 1);
    }
}

/// "You may exile this, then return it transformed."
fn may_come_back(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(come_back(trig.source, None))),
        otherwise: None,
    }]
}

#[test]
fn it_stays_if_its_controller_declines() {
    for yes in [true, false] {
        let mut reg = CardRegistry::new();
        let card = card(&mut reg, Back::Planeswalker, may_come_back);
        let mut s = table();
        let old = put(&mut s, &reg, 0, card);
        while s.pending_choice.is_none() { s = act(s, &reg); }
        let answer = legal_actions(&s, &reg).into_iter().find(|a| matches!(a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. } if *answer == yes))
            .expect("a yes or no");
        let s = through_the_end_step(step(s, answer, &reg).0, &reg);
        assert_eq!((returned(&s).len(), s.objects.get(old).is_none()), (usize::from(yes), yes));
    }
}

/// "This deals 1 damage to you. If it has dealt 3 or more damage this turn,
/// exile it, then return it transformed."
fn burn_then_come_back(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::DealDamage { source: trig.source, target: DamageTarget::Player(trig.controller), amount: 1 },
        Effect::Conditional {
            condition: Condition::DealtDamageThisTurn { source: trig.source, at_least: 3 },
            then: Box::new(Effect::Sequence(come_back(trig.source, None))),
            otherwise: None,
        },
    ]
}

/// The damage counted is the source's own, to anything, with what the same
/// resolution has just dealt.
#[test]
fn it_returns_if_it_has_dealt_enough_damage_this_turn() {
    for (own, others, returns) in [(2, 0, true), (1, 5, false)] {
        let mut reg = CardRegistry::new();
        let (card, watcher) = (card(&mut reg, Back::Planeswalker, burn_then_come_back), watcher(&mut reg));
        let mut s = table();
        let other = put(&mut s, &reg, 0, watcher);
        let old = put(&mut s, &reg, 0, card);
        for (source, amount) in [(old, own), (other, others)] {
            Effect::DealDamage { source, target: DamageTarget::Player(1), amount }.execute(&mut s);
        }
        let s = through_the_end_step(s, &reg);
        assert_eq!(returned(&s).len(), usize::from(returns), "{own} and 1 of its own, {others} of another's");
    }
}

/// "Exile this spell, then put it onto the battlefield transformed with two
/// +1/+1 counters on it": the resolving card itself (CR 608.2n).
fn becomes_a_permanent(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::ExilePermanent { target: entry.id },
        Effect::ReturnFromExileAs {
            target: entry.id, controller: None, tapped: false, transformed: true,
            counters: vec![(CounterKind::PlusOnePlusOne, 2)], becomes: Vec::new(),
        },
    ]
}

#[test]
fn a_resolving_spell_can_return_itself() {
    let mut reg = CardRegistry::new();
    let front = sheet(&mut reg, "A tale", TypeLine::SORCERY, "Lesson");
    let back = sheet(&mut reg, "The tale's hero", TypeLine::ENCHANTMENT | TypeLine::CREATURE, "Saga");
    let card = reg.register(CardDefinition::new(front.name, Characteristics {
            mana_cost: Some(arcana_core::mana::ManaCost::parse("{0}").unwrap()), ..front
        })
        .with_transform_back(CardFace { name: back.name, characteristics: back, spell_ability: None })
        .with_spell_ability(SpellAbilityDef {
            text: String::new(), target_requirements: Vec::new(), modal: None, effect: becomes_a_permanent,
        })
        .with_triggered_ability(ability(1, chapter(1), tell)).with_trigger_face_gate(1, 1)
        .with_triggered_ability(ability(2, chapter(2), tell)).with_trigger_face_gate(2, 1));
    let mut s = table();
    let id = s.allocate_object_id();
    s.objects.insert(arcana_core::engine::instantiate_card_object(&reg, id, 0, Zone::Hand(0), card));
    let cast = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id)).expect("a cast");
    let s = through_the_end_step(step(s, cast, &reg).0, &reg);
    let it = s.objects.get(returned(&s)[0]).unwrap();
    assert_eq!((it.visible_face, it.count_counters(LORE), it.count_counters(CounterKind::PlusOnePlusOne)), (1, 1, 2));
    assert_eq!(told(&s), [1]);
    assert_eq!(s.objects.iter().filter(|o| o.card_id == card).count(), 1, "one card, in one place");
}
