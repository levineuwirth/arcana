// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nim Devourer — `{3}{B}{B}` 4/1 Zombie.
//! "This creature gets +1/+0 for each artifact you control.
//!  {B}{B}: Return this card from your graveyard to the battlefield, then
//!  sacrifice a creature. Activate only during your upkeep."
//!
//! GAP: the "+1/+0 for each artifact you control" line is a pure static
//! continuous ability (no trigger word, no cost) — not expressible.

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::effects::Effect;
use arcana_core::state::GameState;
use arcana_core::turn::Step;
use arcana_core::targets::ObjectFilter;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nim Devourer");
    let zombie = reg.interner_mut().intern("Zombie");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    // GAP: static — "gets +1/+0 for each artifact you control" (pure static).
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{B}{B}: Return this card from your graveyard to the battlefield, then sacrifice a creature. Activate only during your upkeep.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{B}{B}").expect("valid cost"),
                    activation_condition: Some(in_your_upkeep),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Graveyard,
                is_instant_speed: true,
                face_gate: None,
                effect: return_from_graveyard,
            }),
    )
}

fn in_your_upkeep(state: &GameState, _source: ObjectId, you: PlayerId, _reg: &CardRegistry) -> bool {
    state.active_player() == you && state.turn.step == Step::Upkeep
}

fn return_from_graveyard(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::ReturnFromGraveyardToBattlefield { target: ctx.source },
        Effect::Sacrifice { player: ctx.controller, filter: ObjectFilter::creature(), count: 1 },
    ]
}
