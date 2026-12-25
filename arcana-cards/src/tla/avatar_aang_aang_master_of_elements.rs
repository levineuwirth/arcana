// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Avatar Aang // Aang, Master of Elements — `{R}{G}{W}{U}` Legendary Creature
//! — Human Avatar Ally 4/4, transforms to Legendary Creature — Avatar Ally.
//!
//! Front face: Flying, firebending 2.
//! Whenever you waterbend, earthbend, firebend, or airbend, draw a card.
//! Then if you've done all four this turn, transform Avatar Aang.
//! Firebending 2 is a front-face attack trigger.
//! GAP: "waterbend/earthbend/firebend/airbend" events not modeled in engine
//!   (custom mechanic); draw-a-card trigger and "done all four" transform
//!   condition not expressible.
//!
//! Back face: Aang, Master of Elements — Flying.
//! Spells you cast cost {W}{U}{B}{R}{G} less to cast.
//! GAP: the spell cost modifier changes generic mana only; a reduction of
//!   colored mana is not expressible.
//! At the beginning of each upkeep, you may transform Aang, Master of Elements.
//! If you do, you gain 4 life, draw four cards, put four +1/+1 counters on him,
//! and he deals 4 damage to each opponent.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::DamageTarget;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Avatar Aang");
    let human_sub = reg.interner_mut().intern("Human");
    let avatar_sub = reg.interner_mut().intern("Avatar");
    let ally_sub = reg.interner_mut().intern("Ally");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human_sub);
    subtypes.0.insert(avatar_sub);
    subtypes.0.insert(ally_sub);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}{G}{W}{U}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::green() | ColorSet::white() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    let back_name = reg.interner_mut().intern("Aang, Master of Elements");
    let back_avatar_sub = reg.interner_mut().intern("Avatar");
    let back_ally_sub = reg.interner_mut().intern("Ally");
    let mut back_subtypes = SubtypeSet::default();
    back_subtypes.0.insert(back_avatar_sub);
    back_subtypes.0.insert(back_ally_sub);

    let back = CardFace {
        name: back_name,
        characteristics: Characteristics {
            name: back_name,
            colors: ColorSet::colorless(),
            types: TypeLine::CREATURE.into(),
            subtypes: back_subtypes,
            supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
            power: Some(PtValue::Fixed(6)),
            toughness: Some(PtValue::Fixed(6)),
            keywords: vec![KeywordAbility::Flying],
            ..Default::default()
        },
        spell_ability: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_transform_back(back)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: firebending,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_face_gate(1, 0)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::Any,
                },
                intervening_if: None,
                effect: upkeep_transform,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_face_gate(2, 1)
        // GAP: front-face "waterbend/earthbend/firebend/airbend" triggered
        //   abilities not modeled (custom mechanic events not in engine).
        // GAP: back-face "spells cost {W}{U}{B}{R}{G} less" is a
        //   colored reduction; the spell cost modifier changes generic mana only.
    )
}

/// Firebending 2: the mana lasts until end of combat.
fn firebending(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: trig.controller,
        mana: vec![ManaUnit::plain(ManaColor::Red, trig.source).keep_until_end_of_combat(); 2],
    }]
}

/// "You may transform Aang. If you do, you gain 4 life, draw four cards, put
/// four +1/+1 counters on him, and he deals 4 damage to each opponent." With
/// Aang gone, or already turned to his front face, there is nothing to
/// transform and so nothing follows.
fn upkeep_transform(state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let can_transform = state
        .objects
        .get(trig.source)
        .is_some_and(|o| o.zone == Zone::Battlefield && o.visible_face == 1);
    if !can_transform {
        return Vec::new();
    }
    let mut then = vec![
        Effect::Transform { target: trig.source },
        Effect::GainLife { player: trig.controller, amount: 4 },
        Effect::DrawCards { player: trig.controller, count: 4 },
        Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::PlusOnePlusOne,
            count: 4,
        },
    ];
    then.extend(script::opponents(state, trig.controller).into_iter().map(|p| {
        Effect::DealDamage {
            source: trig.source,
            target: DamageTarget::Player(p),
            amount: 4,
        }
    }));
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(then)),
        otherwise: None,
    }]
}
