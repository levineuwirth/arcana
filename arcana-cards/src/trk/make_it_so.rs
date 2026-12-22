// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Make It So — `{3}{U}` sorcery.
//!
//! Choose one —
//! • Untap target permanent you control. Target player draws two cards.
//! • Create a 1/1 red Officer creature token and draw two cards.

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Make It So");
    let _officer = reg.interner_mut().intern("Officer");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one —\n\
               • Untap target permanent you control. Target player draws two cards.\n\
               • Create a 1/1 red Officer creature token and draw two cards."
            .into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Untap target permanent you control. Target player draws two cards."
                        .into(),
                    target_requirements: vec![
                        TargetRequirement {
                            filter: TargetFilter::Permanent(
                                ObjectFilter::permanent().controlled_by(ControllerConstraint::You),
                            ),
                            count: TargetCount::Exactly(1),
                            controller: None,
                        },
                        TargetRequirement::target_player(),
                    ],
                },
                ModeClause {
                    text: "Create a 1/1 red Officer creature token and draw two cards.".into(),
                    target_requirements: vec![],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_untap_and_draw, mode_token_and_draw]),
    )
}

fn mode_untap_and_draw(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(TargetChoice::Object(id)) = entry.targets.targets.first() {
        effects.push(Effect::Untap { target: *id });
    }
    if let Some(TargetChoice::Player(player)) = entry.targets.targets.get(1) {
        effects.push(Effect::DrawCards {
            player: *player,
            count: 2,
        });
    }
    effects
}

fn mode_token_and_draw(_state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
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
        Effect::CreateToken {
            controller: entry.controller,
            token,
        },
        Effect::DrawCards {
            player: entry.controller,
            count: 2,
        },
    ]
}
