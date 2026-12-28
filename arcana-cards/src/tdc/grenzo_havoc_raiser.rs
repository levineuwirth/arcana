// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Grenzo, Havoc Raiser — `{R}{R}` 2/2 Legendary Goblin Rogue.
//!
//! "Whenever a creature you control deals combat damage to a player,
//! choose one —
//!  • Goad target creature that player controls.
//!  • Exile the top card of that player's library. Until end of turn,
//!    you may cast that card and you may spend mana as though it were
//!    mana of any color to cast that spell."
//!
//! Decomposition: one triggered ability (a creature you control deals
//! combat damage to a player). A trigger can have modes
//! (`with_trigger_modes`), but the second one has no effect to give it:
//! nothing exiles the top card of another player's library with leave to
//! cast it, spending mana as though it were any color. So only the first
//! mode (goad a creature) is here, and it is not offered as a choice.

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Grenzo, Havoc Raiser");
    let goblin = reg.interner_mut().intern("Goblin");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(goblin);
    subtypes.0.insert(rogue);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            // GAP: mode 2 — "Exile the top card of that player's library.
            // Until end of turn, you may cast that card and you may spend
            // mana as though it were mana of any color" has no effect
            // (`ImpulseExile` is the controller's own library, at its own
            // colors). The trigger always goads instead of offering the
            // choice. With three or more players, any opponent's creature:
            // the filter can't name the damaged player.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::DamageDealt {
                    source_filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You),
                    target_filter: TargetFilter::Player,
                    combat_only: true,
                },
                intervening_if: None,
                effect: goad_target_creature,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent)),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

fn goad_target_creature(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Goad {
        target: *id,
        goader: trig.controller,
        duration: Duration::UntilYourNextTurn(trig.controller),
    }]
}
