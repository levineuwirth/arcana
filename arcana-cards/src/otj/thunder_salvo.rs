// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Thunder Salvo — `{1}{R}` instant.
//! "Thunder Salvo deals X damage to target creature, where X is 2 plus the
//! number of other spells you've cast this turn."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, ObjectOrPlayer, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Thunder Salvo");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Thunder Salvo deals X damage to target creature, where X is 2 plus the \
                   number of other spells you've cast this turn."
                .into(),
            target_requirements: vec![TargetRequirement::target_creature()],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let dt = match target {
        TargetChoice::Object(id) => DamageTarget::Object(*id),
        TargetChoice::Player(_) => return Vec::new(),
        TargetChoice::ObjectOrPlayer(oop) => match oop {
            ObjectOrPlayer::Object(id) => DamageTarget::Object(*id),
            ObjectOrPlayer::Player(_) => return Vec::new(),
        },
    };
    let total_cast = script::spells_cast_this_turn(
        state,
        &ObjectFilter::default(),
        entry.controller,
    );
    let is_copy = state
        .objects
        .get(entry.id)
        .is_some_and(|o| o.is_spell_copy);
    let other_spells = if is_copy {
        total_cast
    } else {
        total_cast.saturating_sub(1)
    };
    vec![Effect::DealDamage {
        source: entry.source,
        target: dt,
        amount: 2 + other_spells,
    }]
}
