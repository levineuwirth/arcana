// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nykthos Paragon — `{4}{W}{W}` 4/6 white Enchantment Creature — Human Soldier.
//! "Whenever you gain life, you may put that many +1/+1 counters on
//! each creature you control. Do this only once each turn."
//! GAP: "that many" — LifeGained trigger does not expose the amount
//! gained as a PendingTrigger accessor.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;
use arcana_core::script;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nykthos Paragon");
    let human = reg.interner_mut().intern("Human");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(soldier);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(6)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::LifeGained {
                    player: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: life_gain_counters,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::DoOncePerTurn,
                target_requirements: Vec::new(),
            }),
    )
}

fn life_gain_counters(
    state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "that many counters" — life gained amount not accessible from PendingTrigger
    // using fixed 1 counter per creature as placeholder
    let ids = script::ids_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        trig.controller,
    );
    let counters = ids.into_iter()
        .map(|id| Effect::AddCounters { target: id, kind: CounterKind::PlusOnePlusOne, count: 1 })
        .collect();
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(counters)),
        otherwise: None,
    }]
}
