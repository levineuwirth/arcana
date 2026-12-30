// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Destroy all creatures" and "destroy two target creatures" are one
//! instruction (CR 701.8), which a card file has to say with one
//! `Effect::ForEach`: an effect for each permanent is an instruction for
//! each, and the second sees the board the first left (CR 608.2c). A Knight
//! Exemplar beside another Knight shows which one a card wrote. Every card
//! is played with the two on the battlefield in both orders.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::MoveCause;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetSelection};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn reg() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    id
}

/// Onto the battlefield long ago, through the mover, which installs a
/// printed static.
fn enter(s: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let card = put(s, player, Zone::Hand(player), name);
    let id = s.move_object_to_zone(card, Zone::Battlefield, MoveCause::SpellResolution).expect("entered");
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    s.trigger_event_cursor = s.event_log.len();
    id
}

/// Player 0's main phase with plenty of mana; player 1 has a Knight
/// Exemplar, a Leonin Skyhunter and a Bear Cub, in this order or reversed.
struct Board { s: GameState, exemplar: ObjectId, skyhunter: ObjectId, cub: ObjectId }

fn board(reversed: bool) -> Board {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, 6, 0);
    }
    let mut names = ["Knight Exemplar", "Leonin Skyhunter", "Bear Cub"];
    if reversed { names.reverse(); }
    let mut ids = names.map(|n| enter(&mut s, 1, n));
    if reversed { ids.reverse(); }
    Board { s, exemplar: ids[0], skyhunter: ids[1], cub: ids[2] }
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let action = legal_actions(&s, reg()).into_iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}", s.pending_choice.as_ref().map(|c| &c.kind)));
    step(s, action, reg()).0
}

fn targeted(sel: &TargetSelection) -> Vec<ObjectId> {
    sel.targets.iter().filter_map(|t| match t {
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Some(*id),
        _ => None,
    }).collect()
}

/// Everything resolves; a question takes its first answer.
fn settle(mut s: GameState) -> GameState {
    for _ in 0..60 {
        if s.stack_is_empty() && s.pending_choice.is_none() && s.pending_trigger_queue.is_empty() { return s; }
        s = act(s, "pass or answer", |a| !a.is_concede());
    }
    panic!("the stack did not settle");
}

/// Player 0 casts `name` at exactly `targets`, in any order.
fn cast(mut s: GameState, name: &str, targets: &[ObjectId]) -> GameState {
    let card = put(&mut s, 0, Zone::Hand(0), name);
    let mut want = targets.to_vec();
    want.sort_unstable();
    settle(act(s, name, |a| match a {
        Action::CastSpell { object_id, targets, .. } if *object_id == card => {
            let mut at = targeted(targets);
            at.sort_unstable();
            at == want
        }
        _ => false,
    }))
}

fn there(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
}

fn dragons(s: &GameState) -> usize {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count()
}

#[test]
fn a_wipe_leaves_the_knight_the_exemplar_protected() {
    for name in ["Supreme Verdict", "Time Wipe", "End Hostilities", "Deadly Tempest"] {
        for reversed in [false, true] {
            let b = board(reversed);
            let s = cast(b.s, name, &[]);
            assert!(!there(&s, b.exemplar) && !there(&s, b.cub), "{name}, reversed: {reversed}");
            assert!(there(&s, b.skyhunter), "{name}, reversed: {reversed}");
        }
    }
}

#[test]
fn so_does_a_spell_with_several_targets() {
    for (name, with_cub) in [("Wicked Pact", false), ("Violent Ultimatum", true), ("Descent of the Dragons", true)] {
        for reversed in [false, true] {
            let b = board(reversed);
            let mut at = vec![b.exemplar, b.skyhunter];
            if with_cub { at.push(b.cub); }
            let s = cast(b.s, name, &at);
            assert!(!there(&s, b.exemplar), "{name}, reversed: {reversed}");
            assert_eq!(there(&s, b.cub), !with_cub, "{name}, reversed: {reversed}");
            assert!(there(&s, b.skyhunter), "{name}, reversed: {reversed}");
            // Descent of the Dragons makes its tokens after all of it.
            if name == "Descent of the Dragons" { assert!(dragons(&s) >= 2, "reversed: {reversed}"); }
        }
    }
}

/// Diaochan destroys one creature, "then" another (CR 608.2c): with the
/// Exemplar first, nothing protects the second Knight any more.
#[test]
fn diaochan_destroys_one_after_the_other() {
    for reversed in [false, true] {
        for exemplar_first in [true, false] {
            let mut b = board(reversed);
            let diaochan = enter(&mut b.s, 0, "Diaochan, Artful Beauty");
            let at = if exemplar_first { [b.exemplar, b.skyhunter] } else { [b.skyhunter, b.exemplar] };
            let s = settle(act(b.s, "activation", |a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == diaochan && targeted(targets) == at)));
            assert!(!there(&s, b.exemplar));
            assert_eq!(there(&s, b.skyhunter), !exemplar_first, "reversed: {reversed}");
        }
    }
}
