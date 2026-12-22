// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Part in Friendship — `{4}{G}` Enchantment.
//! "Whenever a nontoken creature you control dies, reveal cards from the top of
//! your library until you reveal a creature card. If its mana value is less
//! than or equal to the number of lands you control, put it onto the
//! battlefield. Otherwise, put it into your hand. Put the rest on the bottom of
//! your library in a random order. This ability triggers only once each turn."

use arcana_core::effects::{DigRest, Effect, RevealDest};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Part in Friendship");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::ZoneChange {
                filter: ObjectFilter::creature()
                    .nontoken()
                    .controlled_by(ControllerConstraint::You),
                from: Some(Zone::Battlefield),
                to: Zone::Graveyard(0),
            },
            intervening_if: None,
            effect: reveal_creature_to_battlefield_or_hand,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::OncePerTurn,
            target_requirements: Vec::new(),
        }),
    )
}

fn reveal_creature_to_battlefield_or_hand(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    if trig.controller >= state.num_players() {
        return Vec::new();
    }
    let lands = script::count_matching(
        state,
        &ObjectFilter::permanent()
            .with_types(TypeLine::LAND.into())
            .controlled_by(ControllerConstraint::You),
        trig.controller,
    );
    let creature_filter = ObjectFilter::creature();
    let first_creature_mv = state
        .player(trig.controller)
        .library_top_to_bottom
        .iter()
        .find_map(|&id| {
            let obj = state.objects.get(id)?;
            if creature_filter.matches(obj, state, trig.controller) {
                Some(obj.characteristics.mana_value())
            } else {
                None
            }
        });
    let found_dest = match first_creature_mv {
        Some(mv) if mv <= lands => RevealDest::Battlefield,
        _ => RevealDest::Hand,
    };
    vec![Effect::RevealUntil {
        player: trig.controller,
        filter: creature_filter,
        found_dest,
        rest: DigRest::BottomRandom,
        max_reveal: None,
    }]
}
