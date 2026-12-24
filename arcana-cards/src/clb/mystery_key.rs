// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mystery Key — `{1}{U}` artifact — Equipment.
//! "When equipped creature deals combat damage to a player, sacrifice this
//! Equipment. If you do, draw three cards. Equip {1}"

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mystery Key");
    let equipment = reg.interner_mut().intern("Equipment");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_equip(ManaCost::parse("{1}").expect("valid cost"))
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::AttachedCreatureDoes {
                    condition: Box::new(TriggerCondition::DamageDealt {
                        source_filter: ObjectFilter::this_object(),
                        target_filter: TargetFilter::Player,
                        combat_only: true,
                    }),
                },
                intervening_if: None,
                effect: sac_and_draw,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "…sacrifice this Equipment. If you do, draw three cards."
fn sac_and_draw(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // "If you do": you sacrifice only a permanent you still control. A Key
    // that has left, or that another player now controls, draws nothing.
    let yours = script::on_battlefield(state, trig.source, 1) == 1
        && script::target_controller(state, trig.source, trig.controller) == trig.controller;
    if !yours {
        return Vec::new();
    }
    vec![
        Effect::SacrificePermanent { target: trig.source },
        Effect::DrawCards { player: trig.controller, count: 3 },
    ]
}
