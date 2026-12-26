// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bond of Passion — `{4}{R}{R}` sorcery. Gain control of target creature
//! eot. Untap it. It gains haste eot. Deals 2 damage to any other target.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::DamageTarget;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bond of Passion");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Gain control of target creature until end of turn. Untap that creature. It gains haste until end of turn. Bond of Passion deals 2 damage to any other target.".into(),
                // GAP: "any other target". The second target can be the creature.
                target_requirements: vec![
                    TargetRequirement::target_creature(),
                    TargetRequirement::any_target(),
                ],
                modal: None,
                effect: resolve,
            }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(a) = entry.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(a_id) = a else { return Vec::new(); };
    let a_id = *a_id;
    let mut effects: Vec<Effect> = vec![
        Effect::ChangeControlEot {
            target: a_id,
            new_controller: entry.controller,
        },
        Effect::Untap { target: a_id },
        Effect::GrantKeyword {
            target: a_id,
            keyword: KeywordAbility::Haste,
            duration: Duration::EndOfTurn,
        },
    ];
    if let Some(b) = entry.targets.targets.get(1) {
        let dt = match b {
            TargetChoice::Object(id) => DamageTarget::Object(*id),
            TargetChoice::Player(p) => DamageTarget::Player(*p),
            TargetChoice::ObjectOrPlayer(o) => match o {
                ObjectOrPlayer::Object(id) => DamageTarget::Object(*id),
                ObjectOrPlayer::Player(p) => DamageTarget::Player(*p),
            },
        };
        effects.push(Effect::DealDamage {
            source: entry.source,
            target: dt,
            amount: 2,
        });
    }
    effects
}
