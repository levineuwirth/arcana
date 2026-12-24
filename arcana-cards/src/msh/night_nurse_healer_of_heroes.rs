// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Night Nurse, Healer of Heroes — `{1}{W}` 2/1 Legendary Creature — Human Doctor Hero.
//! Flash, lifelink.
//! When Night Nurse enters, choose target permanent card in your graveyard that
//! was put there from anywhere this turn. Return it to your hand.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

const PERMANENT_TYPES: u16 = TypeLine::ARTIFACT
    | TypeLine::BATTLE
    | TypeLine::CREATURE
    | TypeLine::ENCHANTMENT
    | TypeLine::LAND
    | TypeLine::PLANESWALKER;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Night Nurse, Healer of Heroes");
    let human = reg.interner_mut().intern("Human");
    let doctor = reg.interner_mut().intern("Doctor");
    let hero = reg.interner_mut().intern("Hero");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(doctor);
    subtypes.0.insert(hero);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Flash, KeywordAbility::Lifelink],
        ..Default::default()
    };

    let mut gy_filter = ObjectFilter::new()
        .with_types_any(TypeLine(PERMANENT_TYPES))
        .controlled_by(ControllerConstraint::You);
    gy_filter.custom = Some(put_into_graveyard_this_turn);

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: etb_return_permanent,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Card {
                    zone: Zone::Graveyard(0),
                    filter: gy_filter,
                },
                count: TargetCount::Exactly(1),
                controller: Some(ControllerConstraint::You),
            }],
        }),
    )
}

fn put_into_graveyard_this_turn(obj: &GameObject, state: &GameState) -> bool {
    let start = state.turn_event_log_start.min(state.event_log.len());
    state.event_log[start..].iter().any(|ev| {
        matches!(
            ev,
            GameEvent::ZoneChange {
                to: Zone::Graveyard(_),
                new_id,
                ..
            } if *new_id == obj.id
        )
    })
}

fn etb_return_permanent(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ReturnFromGraveyardToHand { target: *id }]
}
