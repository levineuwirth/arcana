// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pentarch Ward — `{2}{W}` enchantment — Aura (Time Spiral).
//! "Enchant creature. As this Aura enters, choose a color. When this Aura
//!  enters, draw a card. Enchanted creature has protection from the chosen
//!  color."
//!
//! The ETB trigger draws a card, then asks for the color with
//! `Effect::ChooseColor`; the answer installs the protection on the enchanted
//! creature while the Aura stays
//! (`ChoiceFollowUp::AttachProtectionFromChosenColor`, which doesn't remove
//! this Aura).

use arcana_core::actions::{ChoiceFollowUp, ChosenColorProtectionExemption};
use arcana_core::effects::Effect;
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
    let name = reg.interner_mut().intern("Pentarch Ward");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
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
                effect: etb_draw,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn etb_draw(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "As this Aura enters, choose a color." — the color is asked for by
    // an enters trigger. Printed, the choice is part of entering (CR 614.12):
    // here the Aura is on the battlefield with no color until the trigger
    // resolves, and players can respond to it.
    vec![
        Effect::DrawCards { player: trig.controller, count: 1 },
        Effect::ChooseColor {
            chooser: trig.controller,
            follow_up: Box::new(ChoiceFollowUp::AttachProtectionFromChosenColor {
                source: trig.source,
                exemption: ChosenColorProtectionExemption::SourceAura,
            }),
        },
    ]
}
