// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Konstrari Charm — `{R}{G}` Instant.
//! "Choose one —
//! • Konstrari Charm deals 6 damage to target creature with flying.
//! • Put two +1/+1 counters on target creature. It gains trample until
//!   end of turn.
//! • Add {C}{C}{C}."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::DamageTarget;
use arcana_core::layers::Duration;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, ManaColor, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Konstrari Charm");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}{G}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one — Konstrari Charm deals 6 damage to target creature with flying; or put two +1/+1 counters on target creature and it gains trample until end of turn; or add {C}{C}{C}.".into(),
                target_requirements: Vec::new(),
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Konstrari Charm deals 6 damage to target creature with flying.".into(),
                            target_requirements: vec![TargetRequirement {
                                filter: TargetFilter::Permanent(
                                    ObjectFilter::creature().with_keyword(KeywordAbility::Flying),
                                ),
                                count: TargetCount::Exactly(1),
                                controller: None,
                            }],
                        },
                        ModeClause {
                            text: "Put two +1/+1 counters on target creature. It gains trample until end of turn.".into(),
                            target_requirements: vec![TargetRequirement::target_creature()],
                        },
                        ModeClause {
                            text: "Add {C}{C}{C}.".into(),
                            target_requirements: Vec::new(),
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_damage_flyer, mode_counters_trample, mode_add_mana]),
    )
}

fn mode_damage_flyer(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        source: entry.source,
        target: DamageTarget::Object(*id),
        amount: 6,
    }]
}

fn mode_counters_trample(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::AddCounters {
            target: *id,
            kind: CounterKind::PlusOnePlusOne,
            count: 2,
        },
        Effect::GrantKeyword {
            target: *id,
            keyword: KeywordAbility::Trample,
            duration: Duration::EndOfTurn,
        },
    ]
}

fn mode_add_mana(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: entry.controller,
        mana: vec![ManaUnit::plain(ManaColor::Colorless, entry.source); 3],
    }]
}
