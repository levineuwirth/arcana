// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Craterous Stomp — `{1}{R}` Kindred Instant — Giant. "Craterous Stomp
//! deals 3 damage to target creature an opponent controls. Each other
//! creature that player controls becomes a Coward in addition to its other
//! types and gains 'This creature can't block Giants or Warriors.'"
//! The creatures that player controls as the spell resolves become
//! Cowards, the target aside, and stay so: the card prints no duration (CR
//! 611.2a), and a change to what a creature is holds the creatures there as
//! it begins, not one that arrives later (CR 611.2c).
//! GAP: they do not gain "This creature can't block Giants or Warriors."
//! No restriction names what a creature can't block (A1.5mb).

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Craterous Stomp");
    let giant = reg.interner_mut().intern("Giant");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(giant);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine(TypeLine::KINDRED | TypeLine::INSTANT),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Craterous Stomp deals 3 damage to target creature an opponent controls. Each other creature that player controls becomes a Coward in addition to its other types and gains \"This creature can't block Giants or Warriors.\"".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let mut effects = vec![Effect::DealDamage {
        source: entry.source,
        target: DamageTarget::Object(*id),
        amount: 3,
    }];
    // "Each other creature that player controls becomes a Coward in
    // addition to its other types": the creatures there now, for good.
    // GAP: they do not gain "This creature can't block Giants or
    // Warriors." (A1.5mb).
    let that_player = state.objects.get(*id).map(|o| o.controller);
    if let (Some(player), Some(coward)) = (that_player, reg.interner().lookup("Coward")) {
        let mut others = ObjectFilter::creature().controlled_by(ControllerConstraint::Player(player));
        others.not_object = Some(*id);
        let mut cowards = SubtypeSet::default();
        cowards.0.insert(coward);
        effects.extend(script::ids_matching(state, &others, entry.controller).into_iter().map(|other| {
            Effect::InstallContinuousEffect {
                effect: ContinuousEffect::add_subtypes(entry.source, other, cowards.clone(), Duration::Permanent),
            }
        }));
    }
    effects
}
