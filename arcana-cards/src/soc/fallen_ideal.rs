// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Fallen Ideal — `{2}{B}` enchantment — Aura.
//! "Enchant creature. Enchanted creature has flying and 'Sacrifice a
//! creature: This creature gets +2/+1 until end of turn.' When this Aura
//! is put into a graveyard from the battlefield, return it to its owner's
//! hand."
//!
//! Flying and the activated ability are granted to the enchanted creature by
//! effects installed as the Aura enters. The return is a
//! `SelfPutIntoGraveyardFromBattlefield` trigger: the engine finds the card in
//! the graveyard, and nothing returns once it has left.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Fallen Ideal");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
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
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfPutIntoGraveyardFromBattlefield,
                intervening_if: None,
                effect: return_to_owner,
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
    let ability = ActivatedAbilityDef {
        text: "Sacrifice a creature: This creature gets +2/+1 until end of turn.".into(),
        cost: ActivationCost {
            sacrifice_other: Some(ObjectFilter::creature()),
            ..ActivationCost::default()
        },
        target_requirements: Vec::new(),
        is_mana_ability: false,
        is_loyalty_ability: false,
        activation_zone: ActivationZone::Battlefield,
        is_instant_speed: true,
        face_gate: None,
        effect: pump_host,
    };
    vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::attached_keyword(
            trig.source,
            KeywordAbility::Flying,
            Duration::WhileSourceOnBattlefield,
        ),
    }, Effect::InstallContinuousEffect {
        effect: ContinuousEffect::attached_activated(
            trig.source, ability, Duration::WhileSourceOnBattlefield,
        ),
    }]
}

fn pump_host(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::Pump {
        target: ctx.source, power: 2, toughness: 1, duration: Duration::EndOfTurn, keywords: Vec::new(),
    }]
}

/// "When this Aura is put into a graveyard from the battlefield, return it to
/// its owner's hand." `trig.source` is the id it had on the battlefield: the
/// engine finds the card in the graveyard, and nothing returns once it has
/// left.
fn return_to_owner(_state: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::ReturnFromGraveyardToHand { target: trig.source }]
}
