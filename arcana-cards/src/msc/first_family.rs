// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! First Family — `{2}{G}{U}` instant.
//! "You draw X cards and gain X life, where X is the number of colors among
//! permanents you control and spells you've cast this turn."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, Color, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("First Family");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{U}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "You draw X cards and gain X life, where X is the number of colors among \
                   permanents you control and spells you've cast this turn."
                .into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut x = 0u32;
    for color in Color::all() {
        let cs = ColorSet::from(color);
        let perm_filter = ObjectFilter::permanent()
            .controlled_by(ControllerConstraint::You)
            .with_colors(cs);
        let spell_filter = ObjectFilter::new().with_colors(cs);
        if script::count_matching(state, &perm_filter, entry.controller) > 0
            || script::spells_cast_this_turn(state, &spell_filter, entry.controller) > 0
        {
            x += 1;
        }
    }
    vec![
        Effect::DrawCards {
            player: entry.controller,
            count: x,
        },
        Effect::GainLife {
            player: entry.controller,
            amount: x,
        },
    ]
}
