// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kappa Tech-Wrecker — `{1}{G}` 1/3 Turtle Ninja.
//!
//! Oracle:
//! * Ninjutsu {1}{G} — alternative-cast keyword, NOT in the usable
//!   `KeywordAbility` surface; GAP'd (no ninjutsu cast primitive).
//! * "This creature enters with a deathtouch counter on it."
//! * "Whenever this creature deals combat damage to a player, you may remove a
//!   deathtouch counter from it. When you do, exile target artifact or
//!   enchantment that player controls." — wired as a combat-damage trigger that
//!   exiles a target artifact or enchantment an opponent controls.
//!   GAP (partial): the "you may remove a deathtouch counter" reflexive gate
//!   and the strict "that player controls" restriction are not expressible —
//!   best-effort targets an opponent-controlled artifact/enchantment.
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kappa Tech-Wrecker");
    let turtle = reg.interner_mut().intern("Turtle");
    let ninja = reg.interner_mut().intern("Ninja");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(turtle);
    subtypes.0.insert(ninja);
    // Intern the deathtouch-counter name so the resolver can recover it.
    let _deathtouch = reg.interner_mut().intern("deathtouch");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(3)),
        // GAP: Ninjutsu {1}{G} — alternative-cast keyword, no primitive.
        keywords: vec![],
        ..Default::default()
    };

    let enters_with = CounterKind::Named(reg.interner_mut().intern("deathtouch"));
    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters { kind: enters_with, count: 1 })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::DamageDealt {
                    source_filter: ObjectFilter::this_object(),
                    target_filter: TargetFilter::Player,
                    combat_only: true,
                },
                intervening_if: None,
                effect: combat_damage_exile,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::permanent()
                            .with_types_any(TypeLine(TypeLine::ARTIFACT | TypeLine::ENCHANTMENT))
                            .controlled_by(ControllerConstraint::Opponent),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

fn combat_damage_exile(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let TargetChoice::Object(id) = target else {
        return Vec::new();
    };
    // GAP (partial): "you may remove a deathtouch counter from it. When you do,"
    // reflexive gate is not expressible — exiling unconditionally.
    vec![Effect::ExilePermanent { target: *id }]
}
