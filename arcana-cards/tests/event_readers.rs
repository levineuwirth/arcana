// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A player is asked to order two triggers of one ability from different
//! events only if the ability can tell what set it off
//! ([`CardDefinition::reads_trigger_event`]). `gen_register_all.py` says which
//! cards have such an ability, from their text. Here every other ability is
//! run on several different events, and must do the same on each: one that is
//! missing from the list would have its player's choice hidden.

use std::panic::{catch_unwind, AssertUnwindSafe};

use arcana_core::combat::DefendingEntity;
use arcana_core::events::{DamageTarget, GameEvent, MoveCause};
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetSelection};
use arcana_core::triggers::{PendingTrigger, TriggeredAbilityDef};
use arcana_core::types::CardId;
use arcana_core::zones::Zone;

/// Two players, each with these creatures on the battlefield and in the
/// graveyard, and an ability's source. Gives the source and the others.
fn table(reg: &CardRegistry, card: CardId, others: &[CardId]) -> (GameState, ObjectId, Vec<ObjectId>) {
    let mut s = GameState::new(2, 0);
    let mut put = |card: CardId, who, zone| {
        let id = s.allocate_object_id();
        s.objects.insert(GameObject::new(id, who, zone, card, reg.get(card).unwrap().base_characteristics.clone()));
        id
    };
    let source = put(card, 0, Zone::Battlefield);
    let mut ids = Vec::new();
    for who in 0..2 {
        for zone in [Zone::Battlefield, Zone::Graveyard(who)] { ids.extend(others.iter().map(|c| put(*c, who, zone))); }
    }
    (s, source, ids)
}

/// Events of the kinds abilities read, each about another object, player or
/// amount than the last.
fn events(others: &[ObjectId]) -> Vec<GameEvent> {
    let mut out = Vec::new();
    for (n, &a) in others.iter().enumerate() {
        let (b, p, k) = (others[(n + 1) % others.len()], (n % 2) as u8, n as u32 + 1);
        out.push(match n % 8 {
            0 => GameEvent::DamageDealt { source: a, target: DamageTarget::Player(p), amount: k, is_combat: true },
            1 => GameEvent::DamageDealt { source: a, target: DamageTarget::Object(b), amount: k, is_combat: false },
            2 => GameEvent::ZoneChange { object_id: a, from: Zone::Battlefield, to: Zone::Graveyard(p), new_id: b,
                cause: MoveCause::SpellResolution },
            3 => GameEvent::ZoneChange { object_id: b, from: Zone::Hand(p), to: Zone::Battlefield, new_id: a,
                cause: MoveCause::SpellResolution },
            4 => GameEvent::CreatureAttacks { attacker: a, defending: DefendingEntity::Player(p) },
            5 => GameEvent::SpellCast { object_id: a, card_id: 0, controller: p, targets: TargetSelection::new(), mana_spent: k },
            6 => GameEvent::DrawCard { player: p, object_id: a },
            _ => GameEvent::LifeGained { player: p, amount: k },
        });
    }
    out
}

/// What `ability` does for each event, or `None` if it stops on one.
fn outcomes(reg: &CardRegistry, s: &GameState, source: ObjectId, ability: &TriggeredAbilityDef,
            others: &[ObjectId]) -> Option<Vec<String>> {
    let targets = TargetSelection { targets: vec![
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(others[0])); ability.target_requirements.len()], ..Default::default() };
    catch_unwind(AssertUnwindSafe(|| events(others).into_iter().map(|trigger_event| {
        let t = PendingTrigger { source, trigger_id: ability.id, controller: 0, trigger_event, targets: targets.clone(),
            effect_override: None, intervening_if: None, affected: None };
        format!("{:?}", (ability.effect)(s, &t, reg))
    }).collect())).ok()
}

#[test]
fn an_ability_not_on_the_list_does_the_same_whatever_set_it_off() {
    let reg = arcana_cards::build_catalog();
    let others: Vec<CardId> = ["Grizzly Bears", "Savannah Lions", "Rumbling Baloth", "Centaur Courser", "Ajani's Pridemate"]
        .map(|n| reg.card_id_by_name(n).unwrap()).to_vec();
    let mut cards: Vec<(CardId, &CardDefinition)> = reg.iter().filter(|(_, d)| !d.triggered_abilities.is_empty()).collect();
    cards.sort_by_key(|(id, _)| *id);
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let (mut unlisted, mut caught, mut run) = (Vec::new(), 0, 0);
    for (id, def) in cards {
        let (s, source, ids) = table(&reg, id, &others);
        for a in &def.triggered_abilities {
            let Some(done) = outcomes(&reg, &s, source, a, &ids) else { continue };
            run += 1;
            if done.iter().all(|d| *d == done[0]) { continue; }
            if def.reads_trigger_event { caught += 1; } else {
                unlisted.push(format!("{} ({})", reg.interner().resolve(def.name).unwrap_or("?"), a.id));
            }
        }
    }
    std::panic::set_hook(hook);
    println!("{run} abilities run, {caught} of the listed cards' differ by event");
    assert!(unlisted.is_empty(), "read their event and are not listed; run gen_register_all.py: {unlisted:?}");
    // The events are different enough to show it.
    assert!(caught > 400, "only {caught} of the listed cards' abilities differ by event");
}
