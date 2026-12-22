// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What looking back at a game rests on: the two checks a move is given, how
//! far behind it must be to be marked, and what a score says about winning.
//!
//! A move is scored by PIMC ([`crate::search::PimcPolicy`]) for the player
//! who made it: every candidate is played out in worlds sampled from what
//! that player could see. One check at [`FIRST`] is noisy (of the ten moves
//! of `field:1212:0` it put 0.1 of score or more behind the best, a check at
//! [`LONGER`] cleared seven), so a move is marked only when both agree.
//!
//! How far behind a move is, is measured in the chance of winning
//! ([`behind`]), not in score: far ahead or far behind, a tenth of score is a
//! few points of that chance (0.83 against 1.0 is 93% against 96%), and a
//! move that costs so little is not worth a mark.

use arcana_core::actions::Action;
use arcana_core::legal_actions::is_mana_activation;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::Phase;
use arcana_core::types::PlayerId;

/// The first check's budget: worlds sampled, and the steps a playout may take.
pub const FIRST: (u32, u32) = (16, 160);
/// The second check's, run only on a move the first puts [`FLOOR`] [`behind`].
pub const LONGER: (u32, u32) = (32, 320);
/// How many candidates a check scores, the move made aside.
pub const CANDIDATES: usize = 10;

/// A move this far [`behind`] the best at both checks is a mistake: ten
/// points of the chance of winning.
pub const FLOOR: f32 = 0.10;
/// And this far behind at both, a big one.
pub const BIG: f32 = 0.30;

/// The slope of [`win_chance`]. Fitted on 3,633,184 positions of the 8,058
/// decided games of the field teacher corpus (`field`, base 20000, games 0 to
/// 3 of each pair; `vmc-material` 6/25/10 in both seats on `baa3c402`, each
/// position scored at 16/160 for the player to move): the logistic of the
/// best candidate's score against whether that player went on to win. In
/// each fifth of the score's range the curve is within 0.03 of the share won.
/// A fitted offset came to 0.02 and is left out.
pub const WIN_SLOPE: f32 = 3.114;

/// How often a position with this PIMC score was won by the player it was
/// scored for, in games the bot played against itself. Against a person, or
/// at another budget than [`FIRST`], it is unchecked.
pub fn win_chance(score: f32) -> f32 {
    1.0 / (1.0 + crate::portable::exp(-WIN_SLOPE * score))
}

/// Would a playout from here tap `player`'s attackers for mana? In its own
/// main phase the playout rule takes every mana ability before any other
/// action, so a line that stays in the first main phase loses those creatures
/// to the attack, and passing straight to combat does not. The scores of the
/// two are then not comparable, and no move here should be marked on them.
pub fn taps_attackers(state: &GameState, player: PlayerId, legal: &[Action], reg: &CardRegistry) -> bool {
    state.active_player() == player && state.turn.phase == Phase::PreCombatMain && legal.iter().any(|a| match a {
        Action::ActivateAbility { source, .. } => is_mana_activation(state, a, reg)
            && state.objects.get(*source).is_some_and(|o| o.characteristics.types.is_creature())
            && state.computed_power(*source).unwrap_or(0) > 0,
        _ => false,
    })
}

/// How far a move scored `made` trails one scored `best`, in the chance of
/// winning: 0.25 is 25 points.
pub fn behind(best: f32, made: f32) -> f32 {
    win_chance(best) - win_chance(made)
}

/// What two checks say of a move: `first` and `longer` are how far
/// [`behind`], at each, it is the move the first check liked best.
pub fn mark(first: f32, longer: f32) -> Option<Mark> {
    let both = first.min(longer);
    if both >= BIG { Some(Mark::Big) } else if both >= FLOOR { Some(Mark::Mistake) } else { None }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark { Mistake, Big }

impl Mark {
    /// The word a saved review keeps it under.
    pub fn word(self) -> &'static str {
        match self { Mark::Mistake => "mistake", Mark::Big => "big" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_is_marked_only_when_both_checks_put_it_behind() {
        assert_eq!(mark(0.50, 0.05), None);
        assert_eq!(mark(0.05, 0.50), None);
        assert_eq!(mark(0.12, 0.40), Some(Mark::Mistake));
        assert_eq!(mark(0.40, 0.31), Some(Mark::Big));
    }

    #[test]
    fn the_win_chance_is_even_at_zero_and_rises_with_the_score() {
        assert!((win_chance(0.0) - 0.5).abs() < 1e-6);
        assert!(win_chance(-1.0) < 0.05 && win_chance(1.0) > 0.95);
        assert!((win_chance(0.3) + win_chance(-0.3) - 1.0).abs() < 1e-6);
        // A tenth of score is worth less the further from even it is.
        assert!(behind(0.05, -0.05) > 2.0 * behind(1.0, 0.9));
        assert!(behind(1.0, 0.83) < FLOOR && behind(0.085, -0.085) > FLOOR);
    }
}
