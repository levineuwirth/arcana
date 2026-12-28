// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Immortal Obligation — `{1}{W}` instant. "Return target creature card
//! from an opponent's graveyard to the battlefield under their control
//! with a duty counter on it. For as long as that creature has a duty
//! counter on it, it is goaded, can't attack you or a permanent you
//! control, and can't block creatures you control."
//!
//! The creature comes back under its owner's control with a duty counter
//! (`CounterKind::Named`). GAP: what the counter does. The card returns as
//! a new object, and the spell's effect has no way to name it afterwards,
//! nor is there a duration "for as long as it has a duty counter": so it
//! is not goaded, and may attack you and block your creatures.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Immortal Obligation");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.interner_mut().intern("duty");
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Return target creature card from an opponent's graveyard to the battlefield under their control with a duty counter on it. For as long as that creature has a duty counter on it, it is goaded, can't attack you or a permanent you control, and can't block creatures you control.".into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Card { zone: Zone::Graveyard(0), filter: ObjectFilter::creature() },
                    count: TargetCount::Exactly(1),
                    controller: Some(ControllerConstraint::Opponent),
                }],
                modal: None,
                effect: resolve,
            }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    use arcana_core::targets::TargetChoice;
    let Some(target) = entry.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(id) = target else { return Vec::new(); };
    // GAP: "For as long as that creature has a duty counter on it, it is
    // goaded, can't attack you or a permanent you control, and can't block
    // creatures you control" — the returned creature is a new object this
    // effect can't name, and no duration follows a counter.
    let Some(duty) = reg.interner().lookup("duty") else { return Vec::new(); };
    vec![Effect::ReturnFromGraveyardWithCounters {
        target: *id,
        kind: CounterKind::Named(duty),
        count: 1,
    }]
}
