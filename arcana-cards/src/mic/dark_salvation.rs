// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dark Salvation — `{X}{X}{B}` sorcery.
//! "Target player creates X 2/2 black Zombie creature tokens, then up to one
//! target creature gets -1/-1 until end of turn for each Zombie that player
//! controls."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dark Salvation");
    let _zombie = reg.interner_mut().intern("Zombie");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{X}{X}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Target player creates X 2/2 black Zombie creature tokens, then up to one target creature gets -1/-1 until end of turn for each Zombie that player controls.".into(),
            target_requirements: vec![
                TargetRequirement::target_player(),
                TargetRequirement {
                    filter: TargetFilter::Creature,
                    count: TargetCount::UpTo(1),
                    controller: None,
                },
            ],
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
    let Some(TargetChoice::Player(target_player)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let target_player = *target_player;
    let x = entry.x_value.unwrap_or(0);
    let player_is_valid = script::all_players(state).contains(&target_player);

    let mut effects = Vec::new();
    let mut created = 0u32;
    if player_is_valid && x > 0 {
        if let Some(zombie_sym) = reg.interner().lookup("Zombie") {
            let mut subtypes = SubtypeSet::default();
            subtypes.0.insert(zombie_sym);
            let token = TokenDefinition {
                name: zombie_sym,
                colors: ColorSet::black(),
                types: TypeLine::CREATURE.into(),
                subtypes,
                power: Some(PtValue::Fixed(2)),
                toughness: Some(PtValue::Fixed(2)),
                keywords: Vec::new(),
                abilities: Vec::new(),
            };
            for _ in 0..x {
                effects.push(Effect::CreateToken {
                    controller: target_player,
                    token: token.clone(),
                });
            }
            created = x;
        }
    }

    if let Some(TargetChoice::Object(creature_id)) = entry.targets.targets.get(1) {
        let zombie_filter = script::subtype_filter(reg, "Zombie")
            .controlled_by(ControllerConstraint::You);
        let existing = script::count_matching(state, &zombie_filter, target_player);
        let total = existing.saturating_add(created);
        if total > 0 {
            let delta = -(total.min(i32::MAX as u32) as i32);
            effects.push(Effect::Pump {
                target: *creature_id,
                power: delta,
                toughness: delta,
                duration: Duration::EndOfTurn,
                keywords: Vec::new(),
            });
        }
    }

    effects
}
