// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vampire Gourmand — `{1}{B}` 2/2 black creature. "Whenever this creature
//! attacks, you may sacrifice another creature. If you do, draw a card and this
//! creature can't be blocked this turn."
//!
//! The sacrifice is offered when there is another creature to sacrifice
//! (`Effect::May`); on yes the controller sacrifices, draws, and this creature
//! can't be blocked this turn.

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vampire Gourmand");
    let vampire = reg.interner_mut().intern("Vampire");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vampire);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: attack_sac_draw,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn attack_sac_draw(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // Offered only when there is another creature to sacrifice.
    let mut another = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    another.not_object = Some(trig.source);
    if script::count_matching(state, &another, trig.controller) == 0 {
        return Vec::new();
    }
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(vec![
            Effect::Sacrifice {
                player: trig.controller,
                filter: another,
                count: 1,
            },
            Effect::DrawCards { player: trig.controller, count: 1 },
            Effect::CantBeBlocked {
                target: trig.source,
                duration: Duration::EndOfTurn,
            },
        ])),
        otherwise: None,
    }]
}
