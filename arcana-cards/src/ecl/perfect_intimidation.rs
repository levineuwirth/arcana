// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Perfect Intimidation — `{3}{B}` sorcery.
//! "Choose one or both —
//! • Target opponent exiles two cards from their hand.
//! • Remove all counters from target creature."

use arcana_core::effects::{Effect, PickAction};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    dispatch_modal_effect, CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Perfect Intimidation");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one or both — Target opponent exiles two cards from their hand; \
                       or remove all counters from target creature."
                    .into(),
                target_requirements: vec![],
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 2,
                    clauses: vec![
                        ModeClause {
                            text: "Target opponent exiles two cards from their hand.".into(),
                            target_requirements: vec![TargetRequirement::target_opponent()],
                        },
                        ModeClause {
                            text: "Remove all counters from target creature.".into(),
                            target_requirements: vec![TargetRequirement::target_creature()],
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_exile_from_hand, mode_remove_counters]),
    )
}

// Only the first mode targets a player and only the second an object, so each
// finds its own target by kind whichever modes were chosen.

/// The opponent picks the cards; with fewer than two, they exile what they have.
fn mode_exile_from_hand(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(opponent) = entry.targets.targets.iter().find_map(|t| match t {
        TargetChoice::Player(p) => Some(*p),
        _ => None,
    }) else {
        return Vec::new();
    };
    vec![Effect::ChooseNFromZone {
        chooser: opponent,
        zone: Zone::Hand(opponent),
        filter: ObjectFilter::default(),
        min: 2,
        max: 2,
        action: PickAction::Exile,
    }]
}

fn mode_remove_counters(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(creature) = entry.targets.targets.iter().find_map(|t| match t {
        TargetChoice::Object(id) => state.objects.get(*id),
        _ => None,
    }) else {
        return Vec::new();
    };
    // Every kind on it, named kinds included, in an order that does not
    // depend on the map's.
    let mut counters: Vec<(CounterKind, u32)> =
        creature.counters.iter().map(|(kind, n)| (*kind, *n)).collect();
    counters.sort_by_key(|(kind, _)| format!("{kind:?}"));
    counters
        .into_iter()
        .map(|(kind, count)| Effect::RemoveCounters { target: creature.id, kind, count })
        .collect()
}
