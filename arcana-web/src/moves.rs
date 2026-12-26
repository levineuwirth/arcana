// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What one player's moves say in the other's log, in a networked duel.
//!
//! The session keeps a list of what a bot did
//! ([`arcana_ai::session::Session::recent_actions`]), and in a duel there is no
//! bot, so [`crate::GameCore`] keeps this one of what each human did.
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

use crate::RecentAction;

/// The moves told so far, and how far each seat has been told them.
#[derive(Default)]
pub(crate) struct Moves {
    made: Vec<RecentAction>,
    told: [usize; 2],
}

impl Moves {
    pub(crate) fn push(&mut self, told: Option<RecentAction>) { self.made.extend(told); }

    /// The other player's moves `seat` has not been told of, each given once.
    pub(crate) fn drain(&mut self, seat: PlayerId) -> Vec<RecentAction> {
        let from = std::mem::replace(&mut self.told[seat as usize], self.made.len());
        self.made[from..].iter().filter(|m| m.player != seat).cloned().collect()
    }
}

/// `action`, which `by` is about to make in `state`, as the other player may
/// read it; `None` when there is nothing to tell. Asked before the move is
/// made, while its cards still have the ids it names them by.
pub(crate) fn told(
    state: &GameState, reg: &CardRegistry, by: PlayerId, action: &Action,
) -> Option<RecentAction> {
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
    let description = render_action(action, &seen, reg).replace("<hidden>", "a face-down card");
    Some(RecentAction { player: by, description })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GameCore;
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
        let mut core = GameCore::new_two_human(reg, 7, deck.clone(), deck);
        let mut told: [Vec<RecentAction>; 2] = Default::default();
        let mut did: [Vec<String>; 2] = Default::default();
        let mut scried = 0;
        for _ in 0..400 {
            for p in [0u8, 1] { told[p as usize].extend(core.snapshot_for(p).recent); }
            let Some(seat) = core.awaiting_seat() else { break };
            let s = core.snapshot_for(seat);
            told[seat as usize].extend(s.recent.clone());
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
            told[seat as usize].extend(r.recent);
        }
        for p in [0u8, 1] { told[p as usize].extend(core.snapshot_for(p).recent); }
        assert!(scried > 0, "nobody scried");
        for me in [0usize, 1] {
            let them = 1 - me;
            for w in ["Cast Opt", "Cast Memnite", "Play Island", "Attack with Memnite"] {
                assert!(did[them].iter().any(|d| d.starts_with(w)), "seat {them} never did {w}: {:?}", did[them]);
            }
            assert!(told[me].iter().all(|m| m.player as usize == them), "seat {me} was told its own moves");
            let heard: Vec<&str> = told[me].iter().map(|m| m.description.as_str())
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
        let core = GameCore::new_two_human(reg, 7, deck.clone(), deck);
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
        let says = |state: &GameState, a: &Action| told(state, reg, 0, a).map(|m| m.description);
        // The spell is public once cast; the hand it was cast from is not.
        assert_eq!(says(&state, &cast(land)).as_deref(), Some("Cast Lightning Bolt → a face-down card"));
        assert_eq!(says(&state, &Action::PlayLand { object_id: land, mdfc_back: false }).as_deref(), Some("Play Mountain"));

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
}
