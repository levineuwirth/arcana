// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Morcant's Eyes — `{1}{G}` Kindred Enchantment — Elf.
//! "At the beginning of your upkeep, surveil 1.
//! {4}{G}{G}, Sacrifice this enchantment: Create X 2/2 black and green Elf
//! creature tokens, where X is the number of Elf cards in your graveyard.
//! Activate only as a sorcery."
//!
//! X is counted as the ability resolves. The sacrificed enchantment is itself
//! an Elf card, so it counts if it is in its controller's graveyard then.

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Morcant's Eyes");
    let elf = reg.interner_mut().intern("Elf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine(TypeLine::KINDRED | TypeLine::ENCHANTMENT),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: upkeep_surveil,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{4}{G}{G}, Sacrifice this enchantment: Create X 2/2 black and green \
                       Elf creature tokens, where X is the number of Elf cards in your \
                       graveyard. Activate only as a sorcery."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{4}{G}{G}").expect("valid cost"),
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: create_elves,
            }),
    )
}

fn upkeep_surveil(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Surveil { player: trig.controller, count: 1 }]
}

/// A 2/2 black and green Elf creature token.
fn elf_token(reg: &CardRegistry) -> TokenDefinition {
    let elf = reg.interner().lookup("Elf").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    TokenDefinition {
        name: elf,
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: Vec::new(),
        abilities: Vec::new(),
    }
}

fn create_elves(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let elves = script::subtype_filter(reg, "Elf");
    let x = script::graveyard_matching(state, &elves, ctx.controller, ctx.controller);
    let token = elf_token(reg);
    (0..x)
        .map(|_| Effect::CreateToken {
            controller: ctx.controller,
            token: token.clone(),
        })
        .collect()
}
