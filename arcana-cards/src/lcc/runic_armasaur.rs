// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Runic Armasaur — `{1}{G}{G}` 2/5 green Dinosaur. "Whenever an opponent activates
//! an ability of a creature or land that isn't a mana ability, you may draw a card."
//!
//! GAP: TriggerCondition has no variant for "opponent activates a non-mana ability
//! of a creature or land". The closest available condition is SelfBecomesTarget
//! (opponent-controlled spells/abilities), but that is not a match for activation
//! watching. Emitting Vec::new() for the effect body and using SelfBecomesTapped
//! as a structural placeholder trigger (closest meaningless stand-in); the verify
//! pipeline will flag the gap.
//!
//! GAP (trigger): No ActivatedAbility trigger condition exists in the engine.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Runic Armasaur");
    let dinosaur = reg.interner_mut().intern("Dinosaur");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dinosaur);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };
    // GAP: trigger — no ActivatedAbility(opponent, creature/land, non-mana) variant.
    // Using SpellCast(opponent) as structural placeholder; engine will flag.
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SpellCast {
                    filter: None,
                    caster: ControllerConstraint::Opponent,
                },
                intervening_if: None,
                effect: opponent_activates_non_mana,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn opponent_activates_non_mana(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: trigger — no ActivatedAbility(opponent, creature/land, non-mana) condition.
    // Effect would be: you may draw a card.
    vec![Effect::DrawCards { player: trig.controller, count: 1 }]
}
