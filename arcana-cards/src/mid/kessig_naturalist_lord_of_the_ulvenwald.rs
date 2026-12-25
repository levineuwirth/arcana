// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kessig Naturalist // Lord of the Ulvenwald
//!
//! Front (Kessig Naturalist, {R}{G}, 2/2 Human Werewolf):
//!   Whenever this creature attacks, add {R} or {G}.
//!   Until end of turn, you don't lose this mana as steps and phases end.
//!   Daybound (GAP: no such keyword; day and night do not transform this card.)
//!
//! Back (Lord of the Ulvenwald, 3/3 Werewolf):
//!   Other Wolves and Werewolves you control get +1/+1.
//!   Whenever this creature attacks, add {R} or {G}. (shared trigger — see above)
//!   Nightbound (GAP: as daybound.)

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, ManaColor, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;
use arcana_core::state::GameState;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kessig Naturalist");
    let human = reg.interner_mut().intern("Human");
    let werewolf = reg.interner_mut().intern("Werewolf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(werewolf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}{G}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    let back_name = reg.interner_mut().intern("Lord of the Ulvenwald");
    let werewolf2 = reg.interner_mut().intern("Werewolf");
    let wolf = reg.interner_mut().intern("Wolf");
    let mut back_subtypes = SubtypeSet::default();
    back_subtypes.0.insert(werewolf2);

    let back = CardFace {
        name: back_name,
        characteristics: Characteristics {
            name: back_name,
            colors: ColorSet::red() | ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            subtypes: back_subtypes,
            power: Some(PtValue::Fixed(3)),
            toughness: Some(PtValue::Fixed(3)),
            ..Default::default()
        },
        spell_ability: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_transform_back(back)
            // Back: "Other Wolves and Werewolves you control get +1/+1."
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                ObjectFilter::creature()
                    .with_subtypes_any(vec![wolf, werewolf])
                    .controlled_by(ControllerConstraint::You)
                    .excluding_source(),
                1, 1,
                Duration::WhileSourceShowsFace(1),
            )])
            // Both faces: whenever this creature attacks, add {R} or {G}.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: add_mana_on_attack,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            // GAP: Daybound/Nightbound — no such keyword; day and night do not
            // transform this card.
    )
}

fn add_mana_on_attack(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // {R} or {G}, chosen as this resolves: yes is {R}, no is {G}.
    let add = |color| Box::new(Effect::AddMana {
        player: trig.controller,
        mana: vec![ManaUnit::plain(color, trig.source).keep_until_end_of_turn()],
    });
    vec![Effect::May {
        player: trig.controller,
        then: add(ManaColor::Red),
        otherwise: Some(add(ManaColor::Green)),
    }]
}
