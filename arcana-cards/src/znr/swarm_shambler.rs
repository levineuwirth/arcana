// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Swarm Shambler — `{G}` 0/0 Fungus Beast.
//!
//! This creature enters with a +1/+1 counter on it.
//! Whenever a creature you control with a +1/+1 counter on it becomes the
//! target of a spell an opponent controls, create a 1/1 green Insect
//! creature token.
//! {1}, {T}: Put a +1/+1 counter on this creature.
//!
//! Decomposed as: the counter it enters with, a
//! becomes-target trigger (GAP'd — see below), and one activated ability.
//! The becomes-target trigger watches *any* creature you control with a
//! +1/+1 counter; the engine only models `SelfBecomesTarget` (the watcher
//! must be the source itself, with no counter precondition), so this
//! trigger is GAP'd rather than approximated incorrectly.
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry, EntersWithSpec,
};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Swarm Shambler");
    let fungus = reg.interner_mut().intern("Fungus");
    let beast = reg.interner_mut().intern("Beast");
    let _insect = reg.interner_mut().intern("Insect");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(fungus);
    subtypes.0.insert(beast);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(0)),
        ..Default::default()
    };

    // GAP: "Whenever a creature you control with a +1/+1 counter on it
    // becomes the target of a spell an opponent controls, create a 1/1
    // green Insect token." — the engine's only becomes-target trigger is
    // SelfBecomesTarget (watcher must be the source, no counter gate), so a
    // board-wide watcher with a counter precondition is not expressible.
    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters {
                kind: CounterKind::PlusOnePlusOne,
                count: 1,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}, {T}: Put a +1/+1 counter on this creature.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: add_counter_self,
            }),
    )
}

fn add_counter_self(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: ctx.source,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}
