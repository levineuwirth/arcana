// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Thassa's Oracle — `{U}{U}` 1/3 blue Merfolk Wizard. "When this
//! creature enters, look at the top X cards of your library, where X is
//! your devotion to blue. Put up to one of them on top of your library
//! and the rest on the bottom of your library in a random order. If X is
//! greater than or equal to the number of cards in your library, you win
//! the game."
//!
//! Partial: the "look at top X / put up to one on top, rest on bottom"
//! reorder is modeled with Scry over X (devotion to blue). The
//! win-the-game clause has no catalog effect — see the GAP in the
//! resolver.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Thassa's Oracle");
    let merfolk = reg.interner_mut().intern("Merfolk");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(merfolk);
    subtypes.0.insert(wizard);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: oracle_etb,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn oracle_etb(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // X = devotion to blue. Look at the top X and reorder (put up to one
    // on top, rest on bottom in a random order) — modeled with Scry X.
    let x = script::devotion(state, trig.controller, ColorSet::blue());
    // GAP: "If X >= number of cards in your library, you win the game" —
    // there is no catalog Effect for winning the game; only the
    // library-reordering half is modeled.
    vec![Effect::Scry { player: trig.controller, count: x }]
}
