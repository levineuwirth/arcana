// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Destroy all creatures" destroys them at once (CR 701.8), so what each
//! of them is, and what would happen instead of its death, is decided from
//! the board before any of them leaves. The engine moves them one by one,
//! so every case runs with the permanents on the battlefield in both orders.

use arcana_core::actions::Action;
use arcana_core::effects::Effect;
use arcana_core::engine::step;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ManaColor, PlayerId};
use arcana_core::zones::Zone;
use arcana_core::ObjectId;

struct Cards { exemplar: CardId, skyhunter: CardId, cub: CardId, artist: CardId, day: CardId }

fn registry() -> (CardRegistry, Cards) {
    let mut reg = CardRegistry::new();
    let c = Cards {
        exemplar: arcana_cards::moc::knight_exemplar::register(&mut reg),
        skyhunter: arcana_cards::ddg::leonin_skyhunter::register(&mut reg),
        cub: arcana_cards::fdn::bear_cub::register(&mut reg),
        artist: arcana_cards::soc::blood_artist::register(&mut reg),
        day: arcana_cards::fdn::day_of_judgment::register(&mut reg),
    };
    (reg, c)
}

fn add(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

/// Player 0's main phase, with `cards` having entered in this order.
fn table(reg: &CardRegistry, cards: &[(PlayerId, CardId)]) -> (GameState, Vec<ObjectId>) {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    let ids = cards.iter().map(|&(p, card)| {
        let id = add(&mut s, reg, p, card, Zone::Hand(p));
        s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("entered")
    }).collect();
    s.trigger_event_cursor = s.event_log.len();
    (s, ids)
}

/// Player 0 casts Day of Judgment and everything resolves.
fn day_of_judgment(mut s: GameState, reg: &CardRegistry, c: &Cards) -> GameState {
    s.player_mut(0).mana_pool.add_mana(ManaColor::White, 4, 0);
    let day = add(&mut s, reg, 0, c.day, Zone::Hand(0));
    let cast = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == day)).expect("castable");
    s = step(s, cast, reg).0;
    for _ in 0..100 {
        if s.stack_is_empty() && s.pending_choice.is_none() && s.pending_trigger_queue.is_empty() { return s; }
        let a = legal_actions(&s, reg).into_iter().find(|a| !a.is_concede()).expect("an action");
        s = step(s, a, reg).0;
    }
    panic!("the stack did not settle");
}

fn on_battlefield(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
}

fn zones(s: &GameState, card: CardId) -> Vec<Zone> {
    s.objects.iter().filter(|o| o.card_id == card).map(|o| o.zone).collect()
}

/// `cards` in this order and in the reverse one, with each card's id at the
/// place it has in `cards`.
fn both_orders(
    reg: &CardRegistry, cards: &[(PlayerId, CardId)], check: impl Fn(GameState, &[ObjectId], &str),
) {
    let (s, ids) = table(reg, cards);
    check(s, &ids, "as listed");
    let back: Vec<_> = cards.iter().rev().copied().collect();
    let (s, mut ids) = table(reg, &back);
    ids.reverse();
    check(s, &ids, "reversed");
}

/// The other Knight has indestructible as Day of Judgment resolves (CR
/// 702.12b), whichever creature is moved first.
#[test]
fn knight_exemplar_protects_the_others_from_what_destroys_it() {
    let (reg, c) = registry();
    both_orders(&reg, &[(0, c.exemplar), (0, c.skyhunter), (0, c.cub)], |s, ids, order| {
        let s = day_of_judgment(s, &reg, &c);
        assert!(!on_battlefield(&s, ids[0]) && !on_battlefield(&s, ids[2]), "{order}");
        assert!(on_battlefield(&s, ids[1]), "{order}: Leonin Skyhunter had indestructible");
        assert_eq!(s.computed_power(ids[1]), Some(2), "{order}: the Exemplar's bonus is gone");
    });
}

/// The same instruction out of the resolver's sight, as a branch of another
/// effect runs it.
#[test]
fn a_nested_wipe_decides_from_the_board_before_it() {
    let (reg, c) = registry();
    both_orders(&reg, &[(0, c.exemplar), (0, c.skyhunter)], |mut s, ids, order| {
        Effect::ForEach {
            targets: ids.to_vec(),
            effect: Box::new(Effect::DestroyPermanent { target: NULL_OBJECT_ID }),
        }.execute(&mut s);
        assert!(!on_battlefield(&s, ids[0]) && on_battlefield(&s, ids[1]), "{order}");
        // The next instruction sees the board this one left (CR 608.2c).
        Effect::DestroyPermanent { target: ids[1] }.execute(&mut s);
        assert!(!on_battlefield(&s, ids[1]), "{order}");
    });
}

/// "If a creature would die, exile it instead" on a permanent that is
/// destroyed too applies to everything destroyed with it, itself included:
/// the effect exists before the event (CR 614.4).
#[test]
fn an_exile_instead_covers_what_is_destroyed_with_its_source() {
    let (reg, c) = registry();
    both_orders(&reg, &[(0, c.cub), (1, c.skyhunter)], |mut s, ids, order| {
        s.add_replacement_effect(ReplacementEffect {
            source: ids[0], id: 0,
            condition: ReplacementCondition::WouldDie { object_filter: ObjectFilter::creature() },
            kind: ReplacementKind::ExileInsteadOfDying,
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceOnBattlefield,
            state_gate: None,
        });
        let s = day_of_judgment(s, &reg, &c);
        assert_eq!(zones(&s, c.cub), vec![Zone::Exile], "{order}");
        assert_eq!(zones(&s, c.skyhunter), vec![Zone::Exile], "{order}");
        assert!(!s.event_log.iter().any(|e| matches!(e, GameEvent::Dies { .. })), "{order}");
    });
}

/// The same for creatures that lethal damage destroys in one check.
#[test]
fn an_exile_instead_covers_what_dies_in_the_same_check() {
    let (reg, c) = registry();
    both_orders(&reg, &[(0, c.cub), (1, c.skyhunter)], |mut s, ids, order| {
        s.add_replacement_effect(ReplacementEffect {
            source: ids[0], id: 0,
            condition: ReplacementCondition::WouldDie { object_filter: ObjectFilter::creature() },
            kind: ReplacementKind::ExileInsteadOfDying,
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceOnBattlefield,
            state_gate: None,
        });
        for &id in ids { s.objects.get_mut(id).unwrap().damage_marked = 2; }
        arcana_core::sba::apply_state_based_actions(&mut s);
        assert_eq!(zones(&s, c.cub), vec![Zone::Exile], "{order}");
        assert_eq!(zones(&s, c.skyhunter), vec![Zone::Exile], "{order}");
    });
}

/// A shield is used by the permanent it is on: the regenerated creature
/// stays, tapped, and one with indestructible keeps its shield.
#[test]
fn a_shield_is_spent_only_where_something_would_be_destroyed() {
    let (reg, c) = registry();
    let shields = |s: &GameState, id: ObjectId| s.replacement_effects.iter()
        .filter(|e| matches!(e.kind, ReplacementKind::RegenerateShield) && e.source == id).count();
    both_orders(&reg, &[(0, c.exemplar), (0, c.skyhunter), (0, c.cub)], |mut s, ids, order| {
        for &id in &ids[1..] { Effect::Regenerate { target: id }.execute(&mut s); }
        // A second shield on the Bear Cub is left for the next time.
        Effect::Regenerate { target: ids[2] }.execute(&mut s);
        let s = day_of_judgment(s, &reg, &c);
        assert!(!on_battlefield(&s, ids[0]), "{order}");
        let (hunter, cub) = (s.objects.get(ids[1]).unwrap(), s.objects.get(ids[2]).unwrap());
        assert!(!hunter.is_tapped(), "{order}: indestructible, so nothing was replaced");
        assert!(cub.is_tapped(), "{order}: regenerated");
        assert_eq!((shields(&s, ids[1]), shields(&s, ids[2])), (1, 1), "{order}");
    });
}

/// Blood Artist sees every creature that dies beside it, and none that
/// stays (CR 603.10a).
#[test]
fn dies_triggers_see_what_was_destroyed_with_them() {
    let (reg, c) = registry();
    both_orders(&reg, &[(0, c.artist), (0, c.exemplar), (0, c.skyhunter), (1, c.cub)], |s, ids, order| {
        let s = day_of_judgment(s, &reg, &c);
        assert!(on_battlefield(&s, ids[2]), "{order}");
        let dead = s.event_log.iter().filter(|e| matches!(e, GameEvent::Dies { .. })).count();
        assert_eq!(dead, 3, "{order}");
        // One life for each: itself, the Exemplar and the Bear Cub.
        let gains = s.event_log.iter().filter(|e| matches!(e, GameEvent::LifeGained { .. })).count();
        assert_eq!(gains, 3, "{order}");
    });
}
