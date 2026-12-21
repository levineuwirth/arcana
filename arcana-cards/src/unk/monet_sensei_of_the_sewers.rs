// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Monet, Sensei of the Sewers — `{5}{B}{G}` 4/4 Legendary Rat Ninja Mutant.
//! "When Monet enters, create four 1/1 green Turtle creature tokens with training.
//! If Monet was ninjutsu'd, those tokens enter tapped and attacking."
//! ETB makes four plain 1/1 green Turtle tokens.
//! GAP: commander ninjutsu cost (not a modeled keyword/cast permission) → no keyword.
//! GAP: "training" keyword/counter behavior on the tokens is unmodeled — plain tokens.
//! GAP: the "if ninjutsu'd, enter tapped and attacking" clause is unknowable at ETB
//! resolution (no ninjutsu provenance), so the tokens are made as normal tokens.

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Monet, Sensei of the Sewers");
    let rat = reg.interner_mut().intern("Rat");
    let ninja = reg.interner_mut().intern("Ninja");
    let mutant = reg.interner_mut().intern("Mutant");
    let _turtle = reg.interner_mut().intern("Turtle");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(rat);
    subtypes.0.insert(ninja);
    subtypes.0.insert(mutant);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{B}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        // GAP: commander ninjutsu is not a modeled keyword/cast permission.
        keywords: vec![],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: etb_make_turtles,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn etb_make_turtles(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let turtle = reg.interner().lookup("Turtle").unwrap_or_default();
    // GAP: "training" keyword on the tokens is unmodeled — plain 1/1 green Turtles.
    // GAP: the ninjutsu "tapped and attacking" rider is unknowable at resolution.
    let mut out = Vec::new();
    for _ in 0..4 {
        let mut subtypes = SubtypeSet::default();
        subtypes.0.insert(turtle);
        out.push(Effect::CreateToken {
            controller: trig.controller,
            token: TokenDefinition {
                name: turtle,
                colors: ColorSet::green(),
                types: TypeLine::CREATURE.into(),
                subtypes,
                power: Some(PtValue::Fixed(1)),
                toughness: Some(PtValue::Fixed(1)),
                keywords: vec![],
                abilities: vec![],
            },
        });
    }
    out
}
