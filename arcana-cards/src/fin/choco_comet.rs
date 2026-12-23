// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Choco-Comet — `{X}{R}{R}` red sorcery.
//! "Choco-Comet deals X damage to any target."
//! "Create a 2/2 green Bird creature token with 'Whenever a land you control
//! enters, this token gets +1/+0 until end of turn.'"

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::events::DamageTarget;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, ObjectOrPlayer, TargetChoice,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Choco-Comet");
    let _ = reg.interner_mut().intern("Bird");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{X}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Choco-Comet deals X damage to any target. Create a 2/2 green Bird creature token with \"Whenever a land you control enters, this token gets +1/+0 until end of turn.\"".into(),
            target_requirements: vec![TargetRequirement::any_target()],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let dt = match target {
        TargetChoice::Object(id) => DamageTarget::Object(*id),
        TargetChoice::Player(p) => DamageTarget::Player(*p),
        TargetChoice::ObjectOrPlayer(oop) => match oop {
            ObjectOrPlayer::Object(id) => DamageTarget::Object(*id),
            ObjectOrPlayer::Player(p) => DamageTarget::Player(*p),
        },
    };
    let x = entry.x_value.unwrap_or(0);
    let mut effects = vec![Effect::DealDamage {
        source: entry.source,
        target: dt,
        amount: x,
    }];
    if let Some(bird) = reg.interner().lookup("Bird") {
        let mut subtypes = SubtypeSet::default();
        subtypes.0.insert(bird);
        effects.push(Effect::CreateToken {
            controller: entry.controller,
            token: TokenDefinition {
                name: bird,
                colors: ColorSet::green(),
                types: TypeLine::CREATURE.into(),
                subtypes,
                power: Some(PtValue::Fixed(2)),
                toughness: Some(PtValue::Fixed(2)),
                keywords: Vec::new(),
                abilities: vec![TriggeredAbilityDef {
                    id: 1,
                    trigger_condition: TriggerCondition::ZoneChange {
                        filter: ObjectFilter::permanent()
                            .with_types(TypeLine::LAND.into())
                            .controlled_by(ControllerConstraint::You),
                        from: None,
                        to: Zone::Battlefield,
                    },
                    intervening_if: None,
                    effect: bird_landfall_pump,
                    trigger_zones: vec![Zone::Battlefield],
                    frequency: TriggerFrequency::EachTime,
                    target_requirements: Vec::new(),
                }],
            },
        });
    }
    effects
}

fn bird_landfall_pump(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Pump {
        target: trig.source,
        power: 1,
        toughness: 0,
        duration: Duration::EndOfTurn,
        keywords: Vec::new(),
    }]
}
