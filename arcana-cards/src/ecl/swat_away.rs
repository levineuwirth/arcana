// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Swat Away — `{2}{U}{U}` instant.
//! "This spell costs {2} less to cast if a creature is attacking you.
//! The owner of target spell or creature puts it on their choice of the top or
//! bottom of their library."

use arcana_core::actions::ChoiceKind;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Swat Away");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(cost_reduction)
            .with_spell_ability(SpellAbilityDef {
                text: "This spell costs {2} less to cast if a creature is attacking you.\nThe \
                       owner of target spell or creature puts it on their choice of the top \
                       or bottom of their library."
                    .into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Custom(is_spell_or_creature),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                modal: None,
                effect: resolve,
            }),
    )
}

/// A creature attacking a planeswalker or a battle is not attacking you.
fn cost_reduction(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    let attacked = state.combat.as_ref().is_some_and(|c| {
        c.attackers.iter().any(|a| {
            a.defending_player == caster
                && a.defending_planeswalker.is_none()
                && state.is_creature_now(a.object_id)
        })
    });
    if attacked { 2 } else { 0 }
}

/// "Spell or creature": any spell on the stack, or a creature on the
/// battlefield. Only spells have an object on the stack; abilities do not.
/// A spell can't target itself (CR 115.5): a copy choosing new targets is
/// already on the stack, and is the source of the open choice.
fn is_spell_or_creature(obj: &GameObject, state: &GameState) -> bool {
    let choosing = state.pending_choice.as_ref().is_some_and(|c| {
        matches!(&c.kind, ChoiceKind::ChooseTargets { source } if *source == obj.id)
    });
    if choosing {
        return false;
    }
    obj.zone == Zone::Stack || (obj.zone.is_battlefield() && state.is_creature_now(obj.id))
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let Some(owner) = state.objects.get(*id).map(|o| o.owner) else {
        return Vec::new();
    };
    // Its owner answers: yes for the top, no for the bottom.
    vec![Effect::May {
        player: owner,
        then: Box::new(Effect::PutOnTopOfLibrary { target: *id }),
        otherwise: Some(Box::new(Effect::PutOnBottomOfLibrary { target: *id })),
    }]
}
