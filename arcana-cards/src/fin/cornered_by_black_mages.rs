// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cornered by Black Mages — `{1}{B}{B}` Sorcery.
//! "Target opponent sacrifices a creature of their choice. Create a 0/1 black
//! Wizard creature token with 'Whenever you cast a noncreature spell, this
//! token deals 1 damage to each opponent.'"

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cornered by Black Mages");
    let _wizard = reg.interner_mut().intern("Wizard");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "Target opponent sacrifices a creature of their choice. Create a 0/1 black \
               Wizard creature token with \"Whenever you cast a noncreature spell, this token \
               deals 1 damage to each opponent.\""
            .into(),
        target_requirements: vec![TargetRequirement::target_opponent()],
        modal: None,
        effect: resolve,
    }))
}

fn resolve(_state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Player(opp)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let wizard = reg.interner().lookup("Wizard").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wizard);
    let token = TokenDefinition {
        name: wizard,
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: Vec::new(),
        abilities: vec![TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SpellCast {
                filter: Some(ObjectFilter::new().without_types(TypeLine::CREATURE.into())),
                caster: ControllerConstraint::You,
            },
            intervening_if: None,
            effect: wizard_ping,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }],
    };
    vec![
        Effect::Sacrifice {
            player: *opp,
            filter: ObjectFilter::creature(),
            count: 1,
        },
        Effect::CreateToken {
            controller: entry.controller,
            token,
        },
    ]
}

fn wizard_ping(state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let opps = script::opponents(state, trig.controller);
    if opps.is_empty() {
        return Vec::new();
    }
    vec![Effect::Sequence(
        opps.into_iter()
            .map(|p| Effect::DealDamage {
                source: trig.source,
                target: DamageTarget::Player(p),
                amount: 1,
            })
            .collect(),
    )]
}
