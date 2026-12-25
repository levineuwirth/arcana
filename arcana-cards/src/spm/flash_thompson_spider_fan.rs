// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Flash Thompson, Spider-Fan — `{1}{W}` 2/2 Legendary Human Citizen
//! with Flash.
//! "When Flash Thompson enters, choose one or both —
//!  • Heckle — Tap target creature.
//!  • Hero Worship — Untap target creature."
//!
//! A trigger's modes are chosen one at a time as it goes on the stack, so
//! "both" is a third mode with a target for each half.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Flash Thompson, Spider-Fan");
    let human = reg.interner_mut().intern("Human");
    let citizen = reg.interner_mut().intern("Citizen");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(citizen);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: modal_dispatch_placeholder,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(1, vec![
                arcana_core::triggers::TriggerMode {
                    description: "Heckle — Tap target creature.".into(),
                    target_requirements: vec![TargetRequirement::target_creature()],
                    effect: heckle,
                },
                arcana_core::triggers::TriggerMode {
                    description: "Hero Worship — Untap target creature.".into(),
                    target_requirements: vec![TargetRequirement::target_creature()],
                    effect: hero_worship,
                },
                arcana_core::triggers::TriggerMode {
                    description: "Heckle — Tap target creature. Hero Worship — Untap target creature.".into(),
                    target_requirements: vec![
                        TargetRequirement::target_creature(),
                        TargetRequirement::target_creature(),
                    ],
                    effect: tap_then_untap,
                },
            ]),
    )
}

fn modal_dispatch_placeholder(_state: &GameState, _trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    Vec::new()
}

fn heckle(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    match trig.targets.targets.first() {
        Some(TargetChoice::Object(id)) => vec![Effect::Tap { target: *id }],
        _ => Vec::new(),
    }
}

fn hero_worship(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    match trig.targets.targets.first() {
        Some(TargetChoice::Object(id)) => vec![Effect::Untap { target: *id }],
        _ => Vec::new(),
    }
}

fn tap_then_untap(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut out = Vec::new();
    if let Some(TargetChoice::Object(id)) = trig.targets.targets.first() {
        out.push(Effect::Tap { target: *id });
    }
    if let Some(TargetChoice::Object(id)) = trig.targets.targets.get(1) {
        out.push(Effect::Untap { target: *id });
    }
    out
}
