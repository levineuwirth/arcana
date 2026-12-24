// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Allies at Last — `{2}{G}` instant.
//! "Affinity for Allies (This spell costs {1} less to cast for each Ally you
//! control.)
//! Up to two target creatures you control each deal damage equal to their power
//! to target creature an opponent controls."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Allies at Last");
    // Looked up again as the cost is worked out.
    let _ = reg.interner_mut().intern("Ally");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(affinity_for_allies)
            .with_spell_ability(SpellAbilityDef {
                text: "Up to two target creatures you control each deal damage equal to \
                       their power to target creature an opponent controls."
                    .into(),
                target_requirements: vec![
                    TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                        ),
                        count: TargetCount::UpTo(2),
                        controller: None,
                    },
                    TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::creature()
                                .controlled_by(ControllerConstraint::Opponent),
                        ),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    },
                ],
                modal: None,
                effect: resolve,
            }),
    )
}

fn affinity_for_allies(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    reg: &CardRegistry,
) -> u32 {
    script::count_matching(
        state,
        &script::subtype_filter(reg, "Ally").controlled_by(ControllerConstraint::You),
        caster,
    )
}

/// The opponent's creature is the last target; the ones before it, none to two,
/// are yours. A target that has become illegal keeps its place under an id that
/// names nothing, so it neither deals nor is dealt damage.
fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some((TargetChoice::Object(theirs), yours)) = entry.targets.targets.split_last() else {
        return Vec::new();
    };
    yours
        .iter()
        .filter_map(|choice| match choice {
            TargetChoice::Object(id) => Some(Effect::DealDamage {
                source: *id,
                target: DamageTarget::Object(*theirs),
                amount: script::power_of(state, *id).max(0) as u32,
            }),
            _ => None,
        })
        .collect()
}
