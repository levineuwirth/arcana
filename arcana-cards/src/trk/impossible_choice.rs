// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Impossible Choice — `{2}{B}` instant.
//!
//! Choose one —
//! • Surgical Separation — Destroy target creature. Its controller creates two
//!   1/1 red Officer creature tokens.
//! • Remain Fused — You draw two cards and each player loses 2 life.

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Impossible Choice");
    let _officer = reg.interner_mut().intern("Officer");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one —\n\
               • Surgical Separation — Destroy target creature. Its controller creates two 1/1 \
               red Officer creature tokens.\n\
               • Remain Fused — You draw two cards and each player loses 2 life."
            .into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Surgical Separation — Destroy target creature. Its controller creates \
                           two 1/1 red Officer creature tokens."
                        .into(),
                    target_requirements: vec![TargetRequirement::target_creature()],
                },
                ModeClause {
                    text: "Remain Fused — You draw two cards and each player loses 2 life.".into(),
                    target_requirements: vec![],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_surgical_separation, mode_remain_fused]),
    )
}

fn mode_surgical_separation(
    state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let ctrl = script::target_controller(state, *id, entry.controller);
    let officer = reg
        .interner()
        .lookup("Officer")
        .expect("Officer interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(officer);
    let token = TokenDefinition {
        name: officer,
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![],
        abilities: vec![],
    };
    vec![
        Effect::DestroyPermanent { target: *id },
        Effect::CreateToken {
            controller: ctrl,
            token: token.clone(),
        },
        Effect::CreateToken {
            controller: ctrl,
            token,
        },
    ]
}

fn mode_remain_fused(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let mut effects = vec![Effect::DrawCards {
        player: entry.controller,
        count: 2,
    }];
    for p in script::all_players(state)
        .into_iter()
        .filter(|&p| state.player(p).is_alive())
    {
        effects.push(Effect::LoseLife {
            player: p,
            amount: 2,
        });
    }
    effects
}
