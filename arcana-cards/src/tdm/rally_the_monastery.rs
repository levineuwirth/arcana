// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rally the Monastery — `{3}{W}` instant.
//! "This spell costs {2} less to cast if you've cast another spell this turn.
//! Choose one —
//! • Create two 1/1 white Monk creature tokens with prowess.
//! • Up to two target creatures you control each get +2/+2 until end of turn.
//! • Destroy target creature with power 4 or greater."

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rally the Monastery");
    let _monk = reg.interner_mut().intern("Monk");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one — Create two 1/1 white Monk creature tokens with prowess; or up to two target creatures you control each get +2/+2 until end of turn; or destroy target creature with power 4 or greater.".into(),
        target_requirements: Vec::new(),
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Create two 1/1 white Monk creature tokens with prowess.".into(),
                    target_requirements: Vec::new(),
                },
                ModeClause {
                    text: "Up to two target creatures you control each get +2/+2 until end of turn."
                        .into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                        ),
                        count: TargetCount::UpTo(2),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Destroy target creature with power 4 or greater.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(ObjectFilter {
                            types: Some(TypeLine::CREATURE.into()),
                            custom: Some(power_four_or_greater),
                            ..ObjectFilter::default()
                        }),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(cost_reduction)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_tokens, mode_pump, mode_destroy]),
    )
}

fn cost_reduction(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    if script::spells_cast_this_turn(state, &ObjectFilter::new(), caster) >= 1 {
        2
    } else {
        0
    }
}

fn power_four_or_greater(obj: &GameObject, state: &GameState) -> bool {
    state.computed_power(obj.id).is_some_and(|p| p >= 4)
}

fn mode_tokens(
    _state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let monk = reg.interner().lookup("Monk").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(monk);
    let token = TokenDefinition {
        name: monk,
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Prowess],
        abilities: Vec::new(),
    };
    vec![
        Effect::CreateToken {
            controller: entry.controller,
            token: token.clone(),
        },
        Effect::CreateToken {
            controller: entry.controller,
            token,
        },
    ]
}

fn mode_pump(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    for target in &entry.targets.targets {
        let id = match target {
            TargetChoice::Object(id) => *id,
            TargetChoice::Player(_) | TargetChoice::ObjectOrPlayer(_) => continue,
        };
        effects.push(Effect::Pump {
            target: id,
            power: 2,
            toughness: 2,
            duration: Duration::EndOfTurn,
            keywords: Vec::new(),
        });
    }
    effects
}

fn mode_destroy(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let id = match target {
        TargetChoice::Object(id) => *id,
        TargetChoice::Player(_) | TargetChoice::ObjectOrPlayer(_) => return Vec::new(),
    };
    vec![Effect::DestroyPermanent { target: id }]
}
