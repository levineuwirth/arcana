// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mortal Obstinacy — `{W}` enchantment — Aura.
//! "Enchant creature you control. Enchanted creature gets +1/+1.
//!  Whenever enchanted creature deals combat damage to a player, you may
//!  sacrifice this Aura. If you do, destroy target enchantment."
//!
//! The +1/+1 is an ETB-installed `attached_pt`. The second ability is the
//! enchanted creature's combat damage to a player: it targets an
//! enchantment, asks for the sacrifice as it resolves, and destroys the
//! target only if the Aura is sacrificed.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mortal Obstinacy");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Permanent(
                ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            ))
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_install,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::AttachedCreatureDoes {
                    condition: Box::new(TriggerCondition::DamageDealt {
                        source_filter: arcana_core::targets::ObjectFilter::this_object(),
                        target_filter: TargetFilter::Player,
                        combat_only: true,
                    }),
                },
                intervening_if: None,
                effect: sac_to_destroy,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![arcana_core::targets::TargetRequirement {
                    filter: TargetFilter::Permanent(
                        arcana_core::targets::ObjectFilter::permanent()
                            .with_types(TypeLine::ENCHANTMENT.into()),
                    ),
                    count: arcana_core::targets::TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

/// "Whenever enchanted creature deals combat damage to a player, you may
/// sacrifice this Aura. If you do, destroy target enchantment."
fn sac_to_destroy(
    state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    let Some(arcana_core::targets::TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    // "If you do": you sacrifice only a permanent you still control.
    let yours = arcana_core::script::on_battlefield(state, trig.source, 1) == 1
        && arcana_core::script::target_controller(state, trig.source, trig.controller)
            == trig.controller;
    if !yours {
        return Vec::new();
    }
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(vec![
            Effect::SacrificePermanent { target: trig.source },
            Effect::DestroyPermanent { target: *id },
        ])),
        otherwise: None,
    }]
}

fn etb_install(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::attached_pt(
            trig.source,
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
    }]
}
