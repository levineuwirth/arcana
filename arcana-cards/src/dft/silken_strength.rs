// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Silken Strength — `{1}{G}` enchantment — Aura. Flash.
//! "Enchant creature or Vehicle. When this Aura enters, untap enchanted
//! permanent. Enchanted permanent gets +1/+2 and has reach."
//!
//! Flash on the card; the ETB untaps the host and installs +1/+2 plus reach.

use std::sync::OnceLock;

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, SmallString, StringInterner, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Silken Strength");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Permanent(ObjectFilter {
                custom: Some(is_creature_or_vehicle),
                ..ObjectFilter::permanent()
            }))
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_untap_and_install,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// The handle of "Vehicle". Every interner gives the rules' subtypes the same
/// handles (`arcana_core::types::ARTIFACT_TYPES`), so a filter function, which
/// has no registry, can name one.
fn vehicle() -> SmallString {
    static VEHICLE: OnceLock<SmallString> = OnceLock::new();
    *VEHICLE.get_or_init(|| {
        StringInterner::new().lookup("Vehicle").expect("Vehicle is a listed artifact type")
    })
}

fn is_creature_or_vehicle(permanent: &GameObject, state: &GameState) -> bool {
    state
        .characteristics_view(permanent.id)
        .is_some_and(|c| c.types.is_creature() || c.subtypes.contains(vehicle()))
}

fn etb_untap_and_install(
    state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(host) = state.objects.get(trig.source).and_then(|o| o.attached_to) {
        effects.push(Effect::Untap { target: host });
    }
    effects.push(Effect::InstallContinuousEffect {
        effect: ContinuousEffect::attached_pt(
            trig.source,
            1,
            2,
            Duration::WhileSourceOnBattlefield,
        ),
    });
    effects.push(Effect::InstallContinuousEffect {
        effect: ContinuousEffect::attached_keyword(
            trig.source,
            KeywordAbility::Reach,
            Duration::WhileSourceOnBattlefield,
        ),
    });
    effects
}
