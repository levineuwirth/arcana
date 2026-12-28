// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Flickering Ward — `{W}` enchantment — Aura.
//! "Enchant creature. As this Aura enters, choose a color. Enchanted
//!  creature has protection from the chosen color. {W}: Return this Aura
//!  to its owner's hand."
//!
//! The color is asked for by `Effect::ChooseColor` on the ETB trigger, and
//! the answer installs the protection on the enchanted creature while the
//! Aura stays (`ChoiceFollowUp::AttachProtectionFromChosenColor`, which
//! doesn't remove this Aura). The return-to-hand ability is wired.

use arcana_core::actions::{ChoiceFollowUp, ChosenColorProtectionExemption};
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Flickering Ward");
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
                effect: etb_choose_color,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{W}: Return this Aura to its owner's hand.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{W}").expect("valid cost"),
                    ..Default::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: return_self,
            }),
    )
}

fn etb_choose_color(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "As this Aura enters, choose a color." — the color is asked for by
    // an enters trigger. Printed, the choice is part of entering (CR 614.12):
    // here the Aura is on the battlefield with no color until the trigger
    // resolves, and players can respond to it.
    vec![Effect::ChooseColor {
        chooser: trig.controller,
        follow_up: Box::new(ChoiceFollowUp::AttachProtectionFromChosenColor {
            source: trig.source,
            exemption: ChosenColorProtectionExemption::SourceAura,
        }),
    }]
}

fn return_self(
    _state: &GameState,
    ctx: &ActivationContext,
    _: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ReturnToHand { target: ctx.source }]
}
