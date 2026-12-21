// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Black Ward — `{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature has protection from black. This
//!  effect doesn't remove this Aura."
//!
//! Protection-granting Aura. The grant is an ETB-installed
//! `attached_protection` carrying
//! `ProtectionQuality::Color(Color::Black)` with
//! `ProtectionExemption::SourceAura` ("This effect doesn't remove this Aura"),
//! following `source.attached_to` and auto-expiring when the Aura leaves
//! the battlefield.

use arcana_core::effects::{Effect, ProtectionQuality};
use arcana_core::layers::{ContinuousEffect, Duration, ProtectionExemption};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, Color, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Black Ward");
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
            .with_enchant(TargetFilter::Creature)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_install,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn etb_install(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::attached_protection(
            trig.source,
            ProtectionQuality::Color(Color::Black),
            ProtectionExemption::SourceAura,
            Duration::WhileSourceOnBattlefield,
        ),
    }]
}
