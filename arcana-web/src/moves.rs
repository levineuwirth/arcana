// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What one player's moves say in the other's log, in a networked duel.
//!
//! The session keeps a list of what a bot did
//! ([`arcana_ai::session::Session::recent_actions`]), and in a duel there is no
//! bot. So [`crate::GameCore`] words each human's move here as it is made, and
//! gives the line to the other player with their next events.
//!
//! Only moves made in the open are told: a land, a spell, an ability, an
//! attack, a block, a mulligan, a concession. The answer to a question is not,
//! since it can name a card only its player saw (one put on the bottom in a
//! scry, or found in a search); what comes of it that is public is in the
//! event log already. A told move is worded from what the other player can see
//! of the table, with the cards that the move itself makes public.

use arcana_ai::information_set::project;
use arcana_core::actions::{Action, AdditionalCostPayment};
use arcana_core::legal_actions::is_mana_activation;
use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::render::render_action;
use arcana_core::state::GameState;
use arcana_core::types::PlayerId;
use arcana_core::zones::Zone;

/// `action`, which `by` is about to make in `state`, as the other player may
/// read it, "Opponent: Cast Opt"; `None` when there is nothing to tell. Asked before the move is
/// made, while its cards still have the ids it names them by.
pub(crate) fn line(
    state: &GameState, reg: &CardRegistry, by: PlayerId, action: &Action,
) -> Option<String> {
    let face_down = |id: ObjectId| state.objects.get(id)
        .is_some_and(|o| o.zone == Zone::Battlefield && o.status.face_down);
    let (source, costs): (Option<ObjectId>, &[AdditionalCostPayment]) = match action {
        Action::CastSpell { object_id, additional_costs, .. } => (Some(*object_id), additional_costs),
        Action::PlayLand { object_id, .. } => (Some(*object_id), &[]),
        Action::ActivateAbility { .. } if is_mana_activation(state, action, reg) => return None,
        // Its text would say which card it is.
        Action::ActivateAbility { source, .. } if face_down(*source) => return None,
        Action::ActivateAbility { source, additional_costs, .. } => (Some(*source), additional_costs),
        Action::DeclareAttackers { attackers } if !attackers.is_empty() => (None, &[]),
        Action::DeclareBlockers { blockers } if !blockers.is_empty() => (None, &[]),
        Action::MulliganKeep | Action::MulliganAgain | Action::BottomCards(_) | Action::Concede => (None, &[]),
        _ => return None,
    };
    let mut seen = project(state, 1 - by).state;
    let discarded = costs.iter().filter_map(|c| match c {
        AdditionalCostPayment::Discard(id) | AdditionalCostPayment::RevealCard(id) => Some(*id),
        _ => None,
    });
    for id in source.into_iter().chain(discarded) {
        if let (Some(shown), Some(real)) = (seen.objects.get_mut(id), state.objects.get(id)) {
            *shown = real.clone();
        }
    }
    Some(format!("Opponent: {}", render_action(action, &seen, reg).replace("<hidden>", "a face-down card")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GameCore, StateResponse};
    use arcana_core::targets::{TargetChoice, TargetSelection};
    use arcana_core::types::CardId;

    fn catalog() -> &'static CardRegistry {
        Box::leak(Box::new(arcana_cards::build_catalog()))
    }

    /// `n` of a card, for a deck.
    fn some(reg: &CardRegistry, n: usize, name: &str) -> Vec<CardId> {
        vec![reg.card_id_by_name(name).unwrap_or_else(|| panic!("no {name}")); n]
    }

    /// Each player's log is told the other's lands, spells and attacks, once
    /// each, and nothing of their own; and not what they kept to themselves,
    /// here the card a scry (Opt) put away.
    #[test]
    fn each_player_is_told_the_others_moves_once_and_no_secrets() {
        let reg = catalog();
        let deck = [some(reg, 10, "Opt"), some(reg, 12, "Memnite"), some(reg, 18, "Island")].concat();
        let mut core = GameCore::new_two_human(reg, 7, deck.clone(), deck, 0);
        let mut told: [Vec<String>; 2] = Default::default();
        let moves = |s: StateResponse| {
            assert!(s.recent.is_empty(), "a duel has no bot: {:?}", s.recent);
            s.events.into_iter().filter_map(|e| e.strip_prefix("Opponent: ").map(str::to_string))
        };
        let mut did: [Vec<String>; 2] = Default::default();
        let mut scried = 0;
        for _ in 0..400 {
            for p in [0u8, 1] { told[p as usize].extend(moves(core.snapshot_for(p))); }
            let Some(seat) = core.awaiting_seat() else { break };
            let s = core.snapshot_for(seat);
            told[seat as usize].extend(moves(s.clone()));
            // A spell or a land first, then an attack, then whatever is first.
            let i = ["Cast ", "Play ", "Attack with M", "Keep"].iter()
                .find_map(|w| s.view.legal.iter().position(|a| a.label.starts_with(w)))
                .or_else(|| s.view.legal.iter().position(|a| a.mana))
                .or_else(|| s.view.legal.iter().position(|a| a.label != "Concede" && a.label != "Attack with nothing"))
                .unwrap_or(0);
            let made = &s.view.legal[i];
            if !s.looking.is_empty() { scried += 1; }
            if ["Cast ", "Play ", "Attack with M", "Keep"].iter().any(|w| made.label.starts_with(w)) {
                did[seat as usize].push(made.label.clone());
            }
            let r = core.apply_index_for(seat, i).expect("a listed move");
            told[seat as usize].extend(moves(r));
        }
        for p in [0u8, 1] { told[p as usize].extend(moves(core.snapshot_for(p))); }
        assert!(scried > 0, "nobody scried");
        for me in [0usize, 1] {
            let them = 1 - me;
            for w in ["Cast Opt", "Cast Memnite", "Play Island", "Attack with Memnite"] {
                assert!(did[them].iter().any(|d| d.starts_with(w)), "seat {them} never did {w}: {:?}", did[them]);
            }
            let heard: Vec<&str> = told[me].iter().map(String::as_str)
                .filter(|d| !d.starts_with("Block: ")).collect();
            assert_eq!(heard, did[them], "seat {me}'s log");
        }
    }

    /// A move that points at a hidden card does not name it, and one that
    /// answers a question or makes mana is not told at all.
    #[test]
    fn a_hidden_card_is_not_named() {
        let reg = catalog();
        let deck = [some(reg, 20, "Lightning Bolt"), some(reg, 20, "Mountain")].concat();
        let core = GameCore::new_two_human(reg, 7, deck.clone(), deck, 0);
        let mut state = core.session.state().clone();
        let in_hand = |state: &GameState, name: &str| state.objects.objects_in_zone(Zone::Hand(0))
            .find(|o| reg.interner().resolve(o.characteristics.name) == Some(name)).map(|o| o.id).unwrap();
        let (bolt, land) = (in_hand(&state, "Lightning Bolt"), in_hand(&state, "Mountain"));
        let cast = |target| Action::CastSpell {
            object_id: bolt,
            targets: TargetSelection { targets: vec![TargetChoice::Object(target)], ..Default::default() },
            modes: Vec::new(), mana_payment: Default::default(), additional_costs: Vec::new(),
            x_value: None, cast_modifier: Default::default(), cost_reductions: Default::default(),
        };
        let says = |state: &GameState, a: &Action| line(state, reg, 0, a);
        // The spell is public once cast; the hand it was cast from is not.
        assert_eq!(says(&state, &cast(land)).as_deref(), Some("Opponent: Cast Lightning Bolt → a face-down card"));
        assert_eq!(says(&state, &Action::PlayLand { object_id: land, mdfc_back: false }).as_deref(), Some("Opponent: Play Mountain"));

        let tap = Action::ActivateAbility {
            source: land, ability_index: 0, targets: Default::default(),
            mana_payment: Default::default(), additional_costs: Vec::new(),
        };
        state.objects.get_mut(land).unwrap().zone = Zone::Battlefield;
        assert_eq!(says(&state, &tap), None, "a land tapped for mana");
        let pick = Action::SubmitResolutionChoice {
            id: 1, response: arcana_core::actions::ChoiceResponse::PickCards { picked: vec![bolt] },
        };
        assert_eq!(says(&state, &pick), None, "a choice");
        assert_eq!(says(&state, &Action::PassPriority), None);
    }

    /// A mulligan is in the other player's log once, however it is worded and
    /// however often they look, and not in the log of who took it.
    #[test]
    fn a_mulligan_is_told_once() {
        let reg = catalog();
        let deck = some(reg, 40, "Island");
        let mut core = GameCore::new_two_human(reg, 7, deck.clone(), deck, 0);
        core.snapshot_for(0);
        let by = core.awaiting_seat().expect("someone decides first");
        let s = core.snapshot_for(by);
        let i = s.view.legal.iter().position(|a| a.label.starts_with("Mulligan")).expect("a mulligan is offered");
        let mut log: [Vec<String>; 2] = Default::default();
        let mut hear = |seat: PlayerId, s: StateResponse| {
            let recent = s.recent.into_iter().map(|a| a.description);
            log[seat as usize].extend(recent.chain(s.events).filter(|l| l.to_lowercase().contains("mulligan")));
        };
        hear(by, core.apply_index_for(by, i).unwrap());
        for _ in 0..3 { for p in [0u8, 1] { hear(p, core.snapshot_for(p)); } }
        assert_eq!(log[1 - by as usize].len(), 1, "{log:?}");
        assert!(log[by as usize].is_empty(), "{log:?}");
    }

    /// In a solo game the bot's moves come from the session, each once, and
    /// none comes again as a line of its own.
    #[test]
    fn a_solo_game_tells_each_of_the_bots_plays_once() {
        let reg = catalog();
        let deck = [some(reg, 22, "Memnite"), some(reg, 18, "Island")].concat();
        let mut core = GameCore::new_with_decks(reg, 7, deck.clone(), deck.clone());
        let play = |d: &str| ["Play ", "Cast ", "Attack with M", "Keep", "Mulligan"].iter().any(|w| d.starts_with(w));
        let mut heard: Vec<String> = Vec::new();
        let mut s = core.snapshot();
        for _ in 0..40 {
            // Every line of the log, from either list.
            assert!(s.recent.iter().all(|a| a.player == 1), "{:?}", s.recent);
            heard.extend(s.recent.iter().map(|a| a.description.clone()).filter(|d| play(d)));
            let twice: Vec<_> = s.events.iter().filter(|e| e.starts_with("Opponent: ")
                || ["mulligan", "keeps", "bottom"].iter().any(|w| e.contains(w))).collect();
            assert!(twice.is_empty(), "told as events too: {twice:?}");
            if s.view.game_over.is_some() { break; }
            let i = ["Keep", "Play ", "Pass", "Attack with nothing", "Block with nothing"].iter()
                .find_map(|w| s.view.legal.iter().position(|a| a.label.starts_with(w))).unwrap_or(0);
            s = core.apply_index(i).expect("a listed move");
        }
        // What the bot did, from the game's own record of it.
        let mut again = arcana_ai::session::Session::new(vec![deck.clone(), deck], reg,
            vec![arcana_ai::session::Seat::Human, arcana_ai::session::Seat::Human], 7);
        let mut did: Vec<String> = Vec::new();
        for a in &core.record().actions {
            if again.pending().is_some_and(|(p, _)| p == 1) {
                let d = render_action(a, again.state(), reg);
                if play(&d) { did.push(d); }
            }
            again.apply(a.clone());
        }
        for w in ["Play Island", "Cast Memnite", "Attack with Memnite"] {
            assert!(did.iter().any(|d| d.starts_with(w)), "the bot never did {w}: {did:?}");
        }
        // The last advance may have run on past the last answer read.
        assert_eq!(heard, did[..heard.len()]);
        assert!(did.len() - heard.len() <= s.recent.len(), "{heard:?} of {did:?}");
    }
}
