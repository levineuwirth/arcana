// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A target chosen for "any target" is a `TargetChoice::ObjectOrPlayer`. An
//! effect that reads only `Object` and `Player` does nothing in a game, and
//! nothing else notices: it returns no effects at all.
//!
//! Not asked: modal abilities, those with a second target, granted and emblem
//! abilities, and any that do nothing here in either form, for want of what
//! they read (a sacrificed creature, the event that set them off).

use std::panic::{catch_unwind, AssertUnwindSafe};

use arcana_core::events::GameEvent;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::ActivationContext;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectOrPlayer, TargetChoice, TargetFilter, TargetRequirement, TargetSelection,
};
use arcana_core::triggers::PendingTrigger;
use arcana_core::turn::Phase;
use arcana_core::types::{CardId, PtValue, TypeLine};
use arcana_core::zones::Zone;

fn put(s: &mut GameState, p: u8, card: CardId, chars: Characteristics) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, Zone::Battlefield, card, chars));
    id
}

/// Does the ability act on a target given in one form and not in the form
/// the game gives it in?
fn deaf(goat: ObjectId, acts: impl Fn(TargetSelection) -> bool) -> bool {
    let pick = |t: TargetChoice| {
        let targets = TargetSelection { targets: vec![t], ..Default::default() };
        catch_unwind(AssertUnwindSafe(|| acts(targets))).unwrap_or(false)
    };
    (pick(TargetChoice::Player(1))
        && !pick(TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))))
        || (pick(TargetChoice::Object(goat))
            && !pick(TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(goat))))
}

fn wants_any_target(reqs: &[TargetRequirement]) -> bool {
    matches!(reqs, [r] if matches!(r.filter,
        TargetFilter::AnyTarget | TargetFilter::CreatureOrPlayer))
}

#[test]
fn every_any_target_ability_hears_its_target() {
    let reg = arcana_cards::build_catalog();
    let mut asked = 0;
    let mut wrong = Vec::new();
    for (card, def) in reg.iter() {
        let name = reg.interner().resolve(def.name).unwrap_or("?");
        let mut s = GameState::new(2, 1);
        let source = put(&mut s, 0, card, def.base_characteristics.clone());
        let goat = put(&mut s, 1, card, Characteristics {
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(0)),
            toughness: Some(PtValue::Fixed(9)),
            ..Default::default()
        });
        let other = def.alternate_face.clone()
            .and_then(|mut f| f.face_mut().spell_ability.take());
        for spell in def.spell_ability.iter().chain(other.iter())
            .filter(|a| a.modal.is_none() && wants_any_target(&a.target_requirements))
        {
            asked += 1;
            if deaf(goat, |targets| {
                let entry = StackEntry::new_spell(source, 0, card,
                    def.base_characteristics.clone(), targets, Vec::new(), Some(1));
                !(spell.effect)(&s, &entry, &reg).is_empty()
            }) { wrong.push(format!("{name}: spell")); }
        }
        for a in def.triggered_abilities.iter()
            .filter(|a| wants_any_target(&a.target_requirements))
        {
            asked += 1;
            if deaf(goat, |targets| {
                let trigger = PendingTrigger {
                    source, trigger_id: a.id, controller: 0,
                    trigger_event: GameEvent::PhaseBegins { phase: Phase::PreCombatMain },
                    targets, effect_override: None, intervening_if: None, affected: None,
                };
                !(a.effect)(&s, &trigger, &reg).is_empty()
            }) { wrong.push(format!("{name}: trigger {}", a.id)); }
        }
        for (i, a) in def.activated_abilities.iter().enumerate()
            .filter(|(_, a)| wants_any_target(&a.target_requirements))
        {
            asked += 1;
            if deaf(goat, |targets| {
                let ctx = ActivationContext {
                    source, controller: 0, ability_index: i, targets, x_value: Some(1),
                    card_id: card, sacrificed: Vec::new(), exiled: Vec::new(),
                };
                !(a.effect)(&s, &ctx, &reg).is_empty()
            }) { wrong.push(format!("{name}: ability {i}")); }
        }
    }
    assert!(asked > 400, "only {asked} abilities asked for any target");
    assert!(wrong.is_empty(), "{} do nothing to their target: {wrong:#?}", wrong.len());
}
