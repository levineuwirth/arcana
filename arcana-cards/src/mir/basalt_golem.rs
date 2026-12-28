// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Basalt Golem — `{5}` 2/4 Golem (artifact creature).
//! "This creature can't be blocked by artifact creatures." — a
//! restricted-blocker static with no representable primitive → GAP'd.
//! "Whenever this creature becomes blocked by a creature, that
//! creature's controller sacrifices it at end of combat. If the player
//! does, they create a 0/2 colorless Wall artifact creature token with
//! defender." — each blocker's sacrifice by whoever controls it is
//! scheduled for the next end of combat as this creature's delayed ability
//! (`Effect::DelayedActionOn`, `DelayedAction::ItsControllerSacrifices`).
//! GAP: "if the player does, they create a Wall" — nothing ties an effect
//! to a sacrifice having happened.
//! GAP: blocked by several such creatures, this is one trigger that makes a
//! delayed ability for each, where the rules give one trigger for each
//! (CR 509.3d, A1.5kk).

use arcana_core::effects::{DelayedAction, DelayedWhen, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Basalt Golem");
    let golem = reg.interner_mut().intern("Golem");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(golem);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfBecomesBlocked,
            intervening_if: None,
            effect: blocker_sacrificed,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

/// "That creature's controller sacrifices it at end of combat": this creature's
/// delayed ability, controlled by its controller, one for each blocker.
fn blocker_sacrificed(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "If the player does, they create a 0/2 Wall token" — nothing
    // ties an effect to the delayed sacrifice having happened.
    script::other_combatants(state, trig, &ObjectFilter::creature())
        .into_iter()
        .map(|creature| Effect::DelayedActionOn {
            source: trig.source,
            affected: creature,
            controller: trig.controller,
            when: DelayedWhen::NextEndOfCombat,
            action: DelayedAction::ItsControllerSacrifices,
        })
        .collect()
}
