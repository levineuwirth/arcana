// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rime Chill — `{6}{U}` instant.
//! "Vivid — This spell costs {1} less to cast for each color among permanents
//! you control.
//! Tap up to two target creatures. Put a stun counter on each of them. (If a
//! permanent with a stun counter would become untapped, remove one from it
//! instead.)
//! Draw a card."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PlayerId, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rime Chill");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{6}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(colors_among_your_permanents)
            .with_spell_ability(SpellAbilityDef {
                text: "Vivid — This spell costs {1} less to cast for each color among \
                       permanents you control.\nTap up to two target creatures. Put a stun \
                       counter on each of them.\nDraw a card."
                    .into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Creature,
                    count: TargetCount::UpTo(2),
                    controller: None,
                }],
                modal: None,
                effect: resolve,
            }),
    )
}

/// Vivid: how many of the five colors some permanent you control has, by its
/// current colors.
fn colors_among_your_permanents(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    [
        ColorSet::white(),
        ColorSet::blue(),
        ColorSet::black(),
        ColorSet::red(),
        ColorSet::green(),
    ]
    .into_iter()
    .filter(|&color| {
        let of_color = ObjectFilter::permanent()
            .controlled_by(ControllerConstraint::You)
            .with_colors(color);
        script::count_matching(state, &of_color, caster) > 0
    })
    .count() as u32
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let creatures: Vec<ObjectId> = entry
        .targets
        .targets
        .iter()
        .filter_map(|t| match t {
            TargetChoice::Object(id) => Some(*id),
            _ => None,
        })
        .filter(|id| state.objects.get(*id).is_some())
        .collect();
    let mut effects = Vec::new();
    if !creatures.is_empty() {
        effects.push(Effect::ForEach {
            targets: creatures.clone(),
            effect: Box::new(Effect::Tap { target: NULL_OBJECT_ID }),
        });
        effects.push(Effect::ForEach {
            targets: creatures,
            effect: Box::new(Effect::AddCounters {
                target: NULL_OBJECT_ID,
                kind: CounterKind::Stun,
                count: 1,
            }),
        });
    }
    effects.push(Effect::DrawCards { player: entry.controller, count: 1 });
    effects
}
