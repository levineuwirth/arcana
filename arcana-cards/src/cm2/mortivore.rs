// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mortivore — `{2}{B}{B}` */* Lhurgoyf.
//!
//! Oracle:
//! * "Mortivore's power and toughness are each equal to the number of creature
//!   cards in all graveyards." — a characteristic-defining ability wired at
//!   Layer 7a via a printed-static `self_pt_cda`: the compute counts the
//!   CREATURE-typed cards across every graveyard and sets base P/T to
//!   `(n, n)` (symmetric). "creature card" is a base TYPE (not a subtype), so
//!   the no-registry compute can read `characteristics.types` directly.
//! * `{B}: Regenerate this creature.` — a plain mana-cost activated ability
//!   that installs a regenerate shield on the source.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::ZoneKind;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mortivore");
    let lhurgoyf = reg.interner_mut().intern("Lhurgoyf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lhurgoyf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // CDA — P/T each = creature cards in all graveyards — resolved at 7a.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(star)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{B}: Regenerate Mortivore.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{B}").expect("valid cost"),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: regenerate_self,
            }),
    )
}

// Power and toughness each = number of creature cards in all graveyards.
fn cda_pt(s: &GameState, _source: ObjectId) -> (i32, i32) {
    let n = s
        .objects
        .objects_in_zone_kind(ZoneKind::Graveyard)
        .filter(|o| (o.characteristics.types.0 & TypeLine::CREATURE) != 0)
        .count() as i32;
    (n, n)
}

fn regenerate_self(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Regenerate { target: ctx.source }]
}
