// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Leyline Phantom — `{4}{U}` 5/5 Illusion.
//! "When this creature deals combat damage, return it to its owner's
//! hand."
//!
//! Note: SelfIsDealtDamage fires when THIS creature is dealt damage.
//! "deals combat damage" means this creature deals — use DamageDealt
//! with source_filter matching this creature (self). Actually the
//! catalog's DamageDealt fires on any damage dealt matching source/target
//! filters, not necessarily self-as-source. Using SelfAttacksUnblocked
//! is wrong. The DamageDealt trigger with source_filter=self is the
//! correct approach — no SelfDealsCombatDamage variant exists.
//! GAP: trigger — "when this creature deals combat damage" — DamageDealt
//! requires source_filter as ObjectFilter; no way to filter to "self"
//! specifically in ObjectFilter without knowing the card's ID at
//! registration. Using closest match DamageDealt with source: any.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Leyline Phantom");
    let illusion = reg.interner_mut().intern("Illusion");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(illusion);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                // GAP: trigger — "this creature deals combat damage";
                // DamageDealt source_filter cannot be restricted to self.
                trigger_condition: TriggerCondition::DamageDealt {
                    source_filter: ObjectFilter::new()
                        .controlled_by(ControllerConstraint::You),
                    target_filter: TargetFilter::AnyTarget,
                    combat_only: true,
                },
                intervening_if: None,
                effect: on_deals_damage,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_deals_damage(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ReturnToHand { target: trig.source }]
}
