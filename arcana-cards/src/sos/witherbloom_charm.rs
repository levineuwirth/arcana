// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Witherbloom Charm — `{B}{G}` Instant.
//! "Choose one —
//! • You may sacrifice a permanent. If you do, draw two cards.
//! • You gain 5 life.
//! • Destroy target nonland permanent with mana value 2 or less."

use arcana_core::actions::{OptionalPaymentKind, SacrificeFilter};
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Witherbloom Charm");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one — You may sacrifice a permanent. If you do, draw two cards; or you gain 5 life; or destroy target nonland permanent with mana value 2 or less.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "You may sacrifice a permanent. If you do, draw two cards.".into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "You gain 5 life.".into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "Destroy target nonland permanent with mana value 2 or less.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::permanent()
                                .without_types(TypeLine::LAND.into())
                                .with_max_cmc(2),
                        ),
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
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_sac_draw, mode_gain_life, mode_destroy]),
    )
}

fn mode_sac_draw(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::OptionalPayment {
        chooser: entry.controller,
        cost: OptionalPaymentKind::Sacrifice(SacrificeFilter::Permanent),
        then: Box::new(Effect::DrawCards {
            player: entry.controller,
            count: 2,
        }),
        else_effect: None,
    }]
}

fn mode_gain_life(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::GainLife {
        player: entry.controller,
        amount: 5,
    }]
}

fn mode_destroy(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DestroyPermanent { target: *id }]
}
