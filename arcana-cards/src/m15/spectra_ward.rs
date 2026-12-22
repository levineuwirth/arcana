// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Spectra Ward — `{3}{W}{W}` enchantment — Aura (M15).
//! "Enchant creature. Enchanted creature gets +2/+2 and has protection
//!  from each color. This effect doesn't remove Auras."
//!
//! Canonical buff + protection Aura. `with_enchant` carries the enchant
//! target; the engine attaches on resolution (CR 303.4f). The ETB trigger
//! installs an additive `attached_pt(+2/+2)` plus an `attached_protection`
//! for all colors (`ProtectionQuality::AnyColor`) with
//! `ProtectionExemption::AllAuras` ("This effect doesn't remove Auras"),
//! both following `source.attached_to` and expiring when the Aura leaves.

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
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Spectra Ward");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}{W}").expect("valid cost")),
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
    vec![
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_pt(
                trig.source,
                2,
                2,
                Duration::WhileSourceOnBattlefield,
            ),
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_protection(
                trig.source,
                ProtectionQuality::AnyColor,
                ProtectionExemption::AllAuras,
                Duration::WhileSourceOnBattlefield,
            ),
        },
    ]
}
