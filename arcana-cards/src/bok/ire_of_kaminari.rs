// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Ire of Kaminari — `{3}{R}` instant (Arcane). "Ire of Kaminari
//! deals damage to any target equal to the number of Arcane cards in
//! your graveyard." The damage amount is dynamic, counted at
//! resolution from the controller's graveyard.

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, ObjectOrPlayer, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Ire of Kaminari");
    let _arcane = reg.interner_mut().intern("Arcane");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        subtypes: SubtypeSet::from_names(reg.interner_mut(), ["Arcane"]),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Ire of Kaminari deals damage to any target equal to the number of Arcane cards in your graveyard.".into(),
                target_requirements: vec![TargetRequirement::any_target()],
                modal: None,
                effect: resolve,
            }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = entry.targets.targets.first() else { return Vec::new(); };
    let dt = match target {
        TargetChoice::Object(id) => DamageTarget::Object(*id),
        TargetChoice::Player(p) => DamageTarget::Player(*p),
        TargetChoice::ObjectOrPlayer(o) => match o {
            ObjectOrPlayer::Object(id) => DamageTarget::Object(*id),
            ObjectOrPlayer::Player(p) => DamageTarget::Player(*p),
        },
        _ => return Vec::new(),
    };
    let mut filter = ObjectFilter::default();
    if let Some(arcane) = reg.interner().lookup("Arcane") {
        filter = filter.with_subtypes_any(vec![arcane]);
    }
    let amount =
        script::graveyard_matching(state, &filter, entry.controller, entry.controller);
    vec![Effect::DealDamage {
        source: entry.source,
        target: dt,
        amount,
    }]
}
