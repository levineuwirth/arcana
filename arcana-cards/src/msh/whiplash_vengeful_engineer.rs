// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Whiplash, Vengeful Engineer — `{B}` 2/2 Legendary Creature — Human Artificer Villain.
//! "Whiplash enters tapped."
//! "Whenever Whiplash attacks, if he's equipped, each opponent loses X life and you gain X life,
//! where X is the number of Equipment attached to him."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Whiplash, Vengeful Engineer");
    let human = reg.interner_mut().intern("Human");
    let artificer = reg.interner_mut().intern("Artificer");
    let villain = reg.interner_mut().intern("Villain");
    let _equipment = reg.interner_mut().intern("Equipment");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(artificer);
    subtypes.0.insert(villain);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Tapped)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: Some(if_equipped),
                effect: attack_drain_by_equipment,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn attached_equipment_count(
    state: &GameState,
    source: ObjectId,
    controller: PlayerId,
    reg: &CardRegistry,
) -> u32 {
    let equip_filter = script::subtype_filter(reg, "Equipment");
    let Some(src_obj) = state.object_or_lki(source) else {
        return 0;
    };
    src_obj
        .attachments
        .iter()
        .filter(|&&att_id| {
            state
                .object_or_lki(att_id)
                .is_some_and(|att| att.zone.is_battlefield() && equip_filter.matches(att, state, controller))
        })
        .count() as u32
}

fn if_equipped(
    state: &GameState,
    source: ObjectId,
    you: PlayerId,
    reg: &CardRegistry,
) -> bool {
    attached_equipment_count(state, source, you, reg) >= 1
}

fn attack_drain_by_equipment(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let x = attached_equipment_count(state, trig.source, trig.controller, reg);
    if x == 0 {
        return Vec::new();
    }
    let mut effects: Vec<Effect> = script::opponents(state, trig.controller)
        .into_iter()
        .filter(|&p| state.player(p).is_alive())
        .map(|p| Effect::LoseLife {
            player: p,
            amount: x,
        })
        .collect();
    effects.push(Effect::GainLife {
        player: trig.controller,
        amount: x,
    });
    effects
}
