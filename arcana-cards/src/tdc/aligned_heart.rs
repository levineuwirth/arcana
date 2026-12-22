// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Aligned Heart — `{2}{W}` enchantment.
//! "Flurry — Whenever you cast your second spell each turn, put a rally
//! counter on this enchantment. Then create a 1/1 white Monk creature token
//! with prowess for each rally counter on it. (Whenever you cast a
//! noncreature spell, the token gets +1/+1 until end of turn.)"

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Aligned Heart");
    let _rally = reg.interner_mut().intern("rally");
    let _monk = reg.interner_mut().intern("Monk");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(cast_second_spell_this_turn),
                intervening_if: None,
                effect: rally_and_create_monks,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

fn cast_second_spell_this_turn(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::SpellCast { controller, .. } = event else {
        return false;
    };
    let Some(src) = state.object_or_lki(source) else {
        return false;
    };
    *controller == src.controller
        && script::spells_cast_this_turn(state, &ObjectFilter::default(), *controller) == 2
}

fn rally_and_create_monks(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let rally_sym = reg
        .interner()
        .lookup("rally")
        .expect("rally interned during register()");
    let rally = CounterKind::Named(rally_sym);
    let monk = reg
        .interner()
        .lookup("Monk")
        .expect("Monk interned during register()");

    // Same-resolution add: if this enchantment is still on the battlefield,
    // AddCounters will increase its rally counter count by 1 before tokens
    // are created; if it already left, fall back to LKI without adding 1.
    let token_count = match state.objects.get(trig.source) {
        Some(obj) => obj.count_counters(rally) + 1,
        None => state.lki(trig.source).map_or(0, |o| o.count_counters(rally)),
    };

    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(monk);
    let token = TokenDefinition {
        name: monk,
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Prowess],
        abilities: Vec::new(),
    };

    let mut effects = vec![Effect::AddCounters {
        target: trig.source,
        kind: rally,
        count: 1,
    }];
    for _ in 0..token_count {
        effects.push(Effect::CreateToken {
            controller: trig.controller,
            token: token.clone(),
        });
    }
    effects
}
