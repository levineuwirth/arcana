// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Outcome-blind diagnostic counters (A2.3's D43: one replay of a slow arm-X
//! block, counting boards, continuous effects and characteristics queries
//! inside rollouts).
//!
//! Without the `diag` feature every function here is an empty `#[inline]`
//! body and [`snapshot`] returns zeros, so a default build computes exactly
//! what it computed before. With it, per-thread counters record:
//!
//! - each run of the layer pipeline (`compute_characteristics`), with the
//!   length of the continuous-effect list it walked, split by whether a
//!   rollout is under way and by the innermost [`Scope`] (trigger collection,
//!   state-based actions, legal-action generation, play planning, other);
//! - each `legal_actions` call and the length of its list, split by rollout
//!   and by whether play planning (`arcana-ai`'s `plays`) is under way;
//! - each rollout step, with the battlefield size and effect-list length
//!   after it.
//!
//! Nothing here reads or writes game state beyond counting, and no counter
//! feeds back into any decision. The counters never record a result.

/// Where a characteristics query was made, innermost first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Other = 0,
    Triggers = 1,
    Sba = 2,
    Legal = 3,
    Plays = 4,
}

/// The number of [`Scope`]s.
pub const SCOPES: usize = 5;

/// Accumulated counts; differences of two snapshots give a span's counts.
/// Index `[r]` is 1 inside a rollout, `[p]` is 1 inside play planning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub char_calls: [[u64; SCOPES]; 2],
    pub char_effects: [[u64; SCOPES]; 2],
    pub legal_calls: [[u64; 2]; 2],
    pub legal_len: [[u64; 2]; 2],
    pub rollout_steps: u64,
    pub rollout_bf_sum: u64,
    pub rollout_bf_max: u64,
    pub rollout_e_sum: u64,
    pub rollout_e_max: u64,
}

impl Counts {
    /// `self - earlier`, maxima taken from `self` (they are not differenced).
    pub fn since(&self, earlier: &Counts) -> Counts {
        let mut d = *self;
        for r in 0..2 {
            for s in 0..SCOPES {
                d.char_calls[r][s] -= earlier.char_calls[r][s];
                d.char_effects[r][s] -= earlier.char_effects[r][s];
            }
            for p in 0..2 {
                d.legal_calls[r][p] -= earlier.legal_calls[r][p];
                d.legal_len[r][p] -= earlier.legal_len[r][p];
            }
        }
        d.rollout_steps -= earlier.rollout_steps;
        d.rollout_bf_sum -= earlier.rollout_bf_sum;
        d.rollout_e_sum -= earlier.rollout_e_sum;
        d
    }

}

pub use imp::{char_call, clear_maxima, enabled, legal_call, plays, rollout, rollout_step, scope, snapshot};
pub use imp::{PlaysGuard, RolloutGuard, ScopeGuard};

#[cfg(feature = "diag")]
mod imp {
    use super::{Counts, Scope};
    use crate::state::GameState;
    use crate::zones::Zone;
    use std::cell::{Cell, RefCell};

    thread_local! {
        static COUNTS: RefCell<Counts> = RefCell::new(Counts::default());
        static SCOPE: Cell<Scope> = const { Cell::new(Scope::Other) };
        static ROLLOUT: Cell<u32> = const { Cell::new(0) };
        static PLAYS: Cell<u32> = const { Cell::new(0) };
    }

    pub fn enabled() -> bool { true }

    fn r() -> usize { usize::from(ROLLOUT.with(|c| c.get()) > 0) }
    fn p() -> usize { usize::from(PLAYS.with(|c| c.get()) > 0) }

    pub fn char_call(effects: usize) {
        let (r, s) = (r(), SCOPE.with(|c| c.get()) as usize);
        COUNTS.with(|c| {
            let mut c = c.borrow_mut();
            c.char_calls[r][s] += 1;
            c.char_effects[r][s] += effects as u64;
        });
    }

    pub fn legal_call(len: usize) {
        let (r, p) = (r(), p());
        COUNTS.with(|c| {
            let mut c = c.borrow_mut();
            c.legal_calls[r][p] += 1;
            c.legal_len[r][p] += len as u64;
        });
    }

    pub fn rollout_step(state: &GameState) {
        let bf = state.objects.objects_in_zone(Zone::Battlefield).count() as u64;
        let e = state.continuous_effects.len() as u64;
        COUNTS.with(|c| {
            let mut c = c.borrow_mut();
            c.rollout_steps += 1;
            c.rollout_bf_sum += bf;
            c.rollout_e_sum += e;
            c.rollout_bf_max = c.rollout_bf_max.max(bf);
            c.rollout_e_max = c.rollout_e_max.max(e);
        });
    }

    pub fn clear_maxima() {
        COUNTS.with(|c| {
            let mut c = c.borrow_mut();
            c.rollout_bf_max = 0;
            c.rollout_e_max = 0;
        });
    }

    pub fn snapshot() -> Counts { COUNTS.with(|c| *c.borrow()) }

    /// Restores the enclosing scope on drop, panics included.
    pub struct ScopeGuard(Scope);
    impl Drop for ScopeGuard {
        fn drop(&mut self) { SCOPE.with(|c| c.set(self.0)); }
    }
    pub fn scope(s: Scope) -> ScopeGuard { ScopeGuard(SCOPE.with(|c| c.replace(s))) }

    pub struct RolloutGuard;
    impl Drop for RolloutGuard {
        fn drop(&mut self) { ROLLOUT.with(|c| c.set(c.get() - 1)); }
    }
    pub fn rollout() -> RolloutGuard {
        ROLLOUT.with(|c| c.set(c.get() + 1));
        RolloutGuard
    }

    pub struct PlaysGuard;
    impl Drop for PlaysGuard {
        fn drop(&mut self) { PLAYS.with(|c| c.set(c.get() - 1)); }
    }
    pub fn plays() -> PlaysGuard {
        PLAYS.with(|c| c.set(c.get() + 1));
        PlaysGuard
    }
}

#[cfg(not(feature = "diag"))]
mod imp {
    use super::{Counts, Scope};
    use crate::state::GameState;

    #[inline(always)] pub fn enabled() -> bool { false }
    #[inline(always)] pub fn char_call(_effects: usize) {}
    #[inline(always)] pub fn legal_call(_len: usize) {}
    #[inline(always)] pub fn rollout_step(_state: &GameState) {}
    #[inline(always)] pub fn clear_maxima() {}
    #[inline(always)] pub fn snapshot() -> Counts { Counts::default() }

    pub struct ScopeGuard;
    #[inline(always)] pub fn scope(_s: Scope) -> ScopeGuard { ScopeGuard }
    pub struct RolloutGuard;
    #[inline(always)] pub fn rollout() -> RolloutGuard { RolloutGuard }
    pub struct PlaysGuard;
    #[inline(always)] pub fn plays() -> PlaysGuard { PlaysGuard }
}

#[cfg(all(test, feature = "diag"))]
mod tests {
    use super::*;

    #[test]
    fn scopes_nest_and_restore_after_a_panic() {
        let before = snapshot();
        {
            let _t = scope(Scope::Triggers);
            char_call(3);
            {
                let _l = scope(Scope::Legal);
                char_call(5);
            }
            char_call(7);
            let caught = std::panic::catch_unwind(|| {
                let _s = scope(Scope::Sba);
                let _r = rollout();
                panic!("inside a scope");
            });
            assert!(caught.is_err());
            char_call(11);
        }
        char_call(13);
        let d = snapshot().since(&before);
        assert_eq!(d.char_calls[0][Scope::Triggers as usize], 3);
        assert_eq!(d.char_effects[0][Scope::Triggers as usize], 3 + 7 + 11);
        assert_eq!(d.char_effects[0][Scope::Legal as usize], 5);
        assert_eq!(d.char_effects[0][Scope::Other as usize], 13);
        assert_eq!(d.char_calls[1], [0; SCOPES], "the rollout flag unwound with the panic");
    }
}
