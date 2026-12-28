// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A triggered ability with nothing legal to choose triggers and is removed
//! as it would go on the stack (CR 603.3d).
use arcana_core::actions::{Action, ChoiceKind};
use arcana_core::effects::Effect;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::layers::Duration;
use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::render::describe_event;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::triggers::{GrantedTrigger, TriggerFrequency, GRANTED_TRIGGER_ID_BASE};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::PlayerId;
use arcana_core::zones::Zone;

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(instantiate_card_object(r, id, p, zone, r.card_id_by_name(name).unwrap()));
    id
}

/// `p`'s main phase, with what `p` has in each zone.
fn table(r: &CardRegistry, p: PlayerId, cards: &[(&str, Zone)]) -> GameState {
    let mut s = GameState::new(2, 603);
    s.turn.active_player = p;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(p);
    for (name, zone) in cards { add(&mut s, r, p, name, *zone); }
    s
}

fn move_to(s: &mut GameState, id: ObjectId, zone: Zone) -> ObjectId {
    s.move_object_to_zone(id, zone, MoveCause::SpellResolution).unwrap()
}

/// What is said to each player about the abilities removed.
fn said(s: &GameState, r: &CardRegistry) -> Vec<[String; 2]> {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::TriggerRemoved { .. }))
        .map(|e| [0, 1].map(|p| describe_event(e, s, r, p).unwrap())).collect()
}

/// Elvish Regrower returns a permanent card from its controller's graveyard.
/// With only an instant there it has no target, whatever the other graveyard
/// holds.
#[test]
fn an_enters_ability_with_no_legal_target_is_removed() {
    let r = arcana_cards::build_catalog();
    let line = "Elvish Regrower's ability has no legal target";
    for p in [0, 1] {
        for (card, target) in [("Shock", false), ("Savannah Lions", true)] {
            let mut s = table(&r, p, &[(card, Zone::Graveyard(p))]);
            add(&mut s, &r, 1 - p, "Grizzly Bears", Zone::Graveyard(1 - p));
            let hand = add(&mut s, &r, p, "Elvish Regrower", Zone::Hand(p));
            let regrower = move_to(&mut s, hand, Zone::Battlefield);
            let s = step(s, Action::PassPriority, &r).0;
            if target {
                assert!(matches!(s.pending_choice.as_ref().unwrap().kind, ChoiceKind::ChooseTargets { .. }));
                assert!(said(&s, &r).is_empty());
                continue;
            }
            assert!(s.stack.is_empty() && s.pending_choice.is_none());
            assert_eq!(said(&s, &r), [[line, line]]);
            let removed = s.event_log.iter().find(|e| matches!(e, GameEvent::TriggerRemoved { .. })).unwrap();
            let GameEvent::TriggerRemoved { source, controller, trigger_event, .. } = removed else { unreachable!() };
            assert_eq!((*source, *controller), (regrower, p));
            assert!(matches!(**trigger_event, GameEvent::EntersBattlefield { object_id, .. } if object_id == regrower));
        }
    }
}

/// The source of a dies ability is gone by the time anyone reads the event,
/// and is named as it was on the battlefield.
#[test]
fn a_dies_ability_with_no_legal_target_names_its_source() {
    let r = arcana_cards::build_catalog();
    // "When this creature dies, target creature an opponent controls gets
    // -1/-1 until end of turn."
    let mut s = table(&r, 0, &[]);
    let id = add(&mut s, &r, 0, "Shambling Goblin", Zone::Battlefield);
    move_to(&mut s, id, Zone::Graveyard(0));
    let s = step(s, Action::PassPriority, &r).0;
    assert!(s.stack.is_empty() && s.objects.get(id).is_none());
    let line = "Shambling Goblin's ability has no legal target";
    assert_eq!(said(&s, &r), [[line, line]]);
}

/// "Up to one target" may choose none, so the ability goes on the stack.
#[test]
fn an_ability_with_up_to_one_target_is_not_removed() {
    let r = arcana_cards::build_catalog();
    let mut s = table(&r, 0, &[]);
    let hand = add(&mut s, &r, 0, "Chomping Changeling", Zone::Hand(0));
    move_to(&mut s, hand, Zone::Battlefield);
    let s = step(s, Action::PassPriority, &r).0;
    assert_eq!(s.stack.len(), 1);
    assert!(said(&s, &r).is_empty());
}

/// "Whenever this creature becomes tapped, untap another target permanent.
/// This ability triggers only once each turn." With nothing else to untap it
/// has still triggered.
#[test]
fn a_removed_ability_has_triggered_once() {
    let r = arcana_cards::build_catalog();
    // Nanoform Sentinel's ability, which there can untap the Sentinel itself.
    let card = r.get(r.card_id_by_name("Nanoform Sentinel").unwrap()).unwrap();
    let mut def = card.triggered_abilities[0].clone();
    assert_eq!(def.frequency, TriggerFrequency::OncePerTurn);
    def.id = GRANTED_TRIGGER_ID_BASE + 1;
    def.target_requirements[0].filter = TargetFilter::Permanent(ObjectFilter::new().excluding_source());
    for alone in [true, false] {
        let mut s = table(&r, 0, &[]);
        let id = add(&mut s, &r, 0, "Grizzly Bears", Zone::Battlefield);
        s.objects.get_mut(id).unwrap().granted_triggered_abilities
            .push(GrantedTrigger { def: def.clone(), duration: Duration::WhileSourceOnBattlefield, printed: false });
        if alone {
            Effect::Tap { target: id }.execute(&mut s);
            s = step(s, Action::PassPriority, &r).0;
            assert_eq!(said(&s, &r).len(), 1);
            Effect::Untap { target: id }.execute(&mut s);
            s.priority.give_to(0);
        }
        add(&mut s, &r, 0, "Forest", Zone::Battlefield);
        Effect::Tap { target: id }.execute(&mut s);
        let s = step(s, Action::PassPriority, &r).0;
        assert_eq!(s.pending_choice.is_none() && s.stack.is_empty(), alone);
    }
}
