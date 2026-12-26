// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A count of the actions [`step`](crate::engine::step) is handed that are
//! not in [`legal_actions`](crate::legal_actions::legal_actions), by kind of
//! action and by who sent them (A8.1). It changes no behavior.
//!
//! Without the `off-list` feature every function here is empty. With it, and
//! with `ARCANA_OFF_LIST` naming a folder, each action is looked up in the
//! list of the position it is applied to, and two files are written there:
//!
//! - `<pid>.off.tsv`, a line for each action off the list: the test or
//!   thread, the call site, the kind, what was asked, how far off the action
//!   is, what came of it, and the action;
//! - `<pid>.all.tsv`, the number of actions by thread, call site, kind and
//!   what was asked. Lines with the same key are to be added up.
//!
//! "Who" is the caller of `step`, seen through the sessions that wrap it.
//! An action off the list need not be illegal: the list is capped for
//! attacks, blocks, cards put on the bottom and the division of damage, and
//! names one unit of mana of each kind. [`Off`] tells these apart.

#[cfg(not(feature = "off-list"))]
mod imp {
    use crate::{actions::Action, registry::CardRegistry, state::GameState};

    pub struct Sent;
    impl Sent {
        #[inline(always)] pub fn done(self, _state: &GameState) {}
    }
    #[inline(always)]
    pub fn sent(_state: &GameState, _action: &Action, _registry: &CardRegistry) -> Sent { Sent }
    #[inline(always)] pub fn flush() {}
}

#[cfg(feature = "off-list")]
mod imp {
    use crate::actions::{Action, ManaPaymentPlan};
    use crate::legal_actions::{combat_declaration_pending, legal_actions, legal_attack_declaration};
    use crate::priority::SpecialAction;
    use crate::{registry::CardRegistry, state::GameState, zones::Zone};
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::panic::Location;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    /// How far off the list an action is.
    #[derive(Clone, Copy, Debug)]
    enum Off {
        /// The game had ended; `step` returns the result.
        GameOver,
        /// A listed action written another way: an empty list for none, or
        /// the payment's entries in another order.
        OtherForm,
        /// A listed action, but for which unit of a kind pays. Whether that
        /// unit may be spent on this is not looked at.
        OtherUnit,
        /// A listed action, paid with the same kinds of mana and the same
        /// life, but with a unit put down to another symbol of the cost.
        /// The engine reads which units are spent and not for what.
        OtherSymbol,
        /// Not listed, and a checker the engine already has allows it.
        LegalUnlisted,
        /// An answer to the choice that is asked, in a form not listed.
        OtherAnswer,
        /// Everything else about it is listed; no listed payment spends the
        /// same mana and life.
        OtherPayment,
        /// Everything else.
        NotOffered,
    }

    fn folder() -> Option<&'static PathBuf> {
        static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
        DIR.get_or_init(|| std::env::var_os("ARCANA_OFF_LIST").map(PathBuf::from)).as_ref()
    }

    fn append(ending: &str, text: &str) {
        let Some(dir) = folder() else { return };
        let path = dir.join(format!("{}.{ending}", std::process::id()));
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path);
        file.and_then(|mut f| f.write_all(text.as_bytes()))
            .unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
    }

    type Key = (&'static Location<'static>, &'static str, &'static str);

    /// This thread's counts, written out as they grow and when it ends.
    #[derive(Default)]
    struct Counts { by: BTreeMap<Key, u64>, unwritten: u32 }
    impl Counts {
        fn write(&mut self) {
            let me = std::thread::current();
            let who = me.name().unwrap_or("a thread");
            let text: String = self.by.iter()
                .map(|((at, kind, asked), n)| format!("{who}\t{}:{}\t{kind}\t{asked}\t{n}\n", at.file(), at.line()))
                .collect();
            if !text.is_empty() { append("all.tsv", &text); }
            self.by.clear();
            self.unwritten = 0;
        }
    }
    impl Drop for Counts { fn drop(&mut self) { self.write(); } }
    thread_local! { static COUNTS: RefCell<Counts> = RefCell::default(); }

    /// Write this thread's counts now. A thread of a pool may never end.
    pub fn flush() { COUNTS.with(|c| c.borrow_mut().write()); }

    fn kind(action: &Action) -> &'static str {
        match action {
            Action::PassPriority => "PassPriority",
            Action::CastSpell { .. } => "CastSpell",
            Action::ActivateAbility { .. } => "ActivateAbility",
            Action::PlayLand { .. } => "PlayLand",
            Action::DeclareAttackers { .. } => "DeclareAttackers",
            Action::DeclareBlockers { .. } => "DeclareBlockers",
            Action::AssignCombatDamage { .. } => "AssignCombatDamage",
            Action::MakeChoice(_) => "MakeChoice",
            Action::SubmitResolutionChoice { .. } => "SubmitResolutionChoice",
            Action::MulliganKeep => "MulliganKeep",
            Action::MulliganAgain => "MulliganAgain",
            Action::BottomCards(_) => "BottomCards",
            Action::Concede => "Concede",
        }
    }

    /// What the position asks for, in the order `legal_actions` looks.
    fn asked(state: &GameState) -> &'static str {
        if state.is_game_over() { return "nothing: the game is over"; }
        if state.pending_choice.is_some() { return "a choice"; }
        match state.priority.special_action {
            Some(SpecialAction::MulliganDecision) => return "keep or mulligan",
            Some(SpecialAction::LondonMulliganBottomCards(_)) => return "cards for the bottom",
            Some(_) => return "another special action",
            None => {}
        }
        if state.combat.as_ref().is_some_and(|c| c.pending_damage_assignment.is_some()) {
            return "a division of damage";
        }
        let player = state.priority_player();
        if combat_declaration_pending(state, player) {
            return if player == state.active_player() { "attackers" } else { "blockers" };
        }
        "priority"
    }

    /// `action` with the payment taken out, and none for an empty list of
    /// what is exiled or tapped to pay.
    fn without_payment(action: &Action) -> Option<(Action, &ManaPaymentPlan)> {
        let mut bare = action.clone();
        let plan = match (&mut bare, action) {
            (Action::CastSpell { mana_payment: m, cost_reductions: r, .. }, Action::CastSpell { mana_payment, .. }) => {
                *m = ManaPaymentPlan::empty();
                r.delve_exiles = r.delve_exiles.take().filter(|l| !l.is_empty());
                r.improvise_taps = r.improvise_taps.take().filter(|l| !l.is_empty());
                r.convoke_taps = r.convoke_taps.take().filter(|l| !l.is_empty());
                mana_payment
            }
            (Action::ActivateAbility { mana_payment: m, .. }, Action::ActivateAbility { mana_payment, .. }) => {
                *m = ManaPaymentPlan::empty();
                mana_payment
            }
            _ => return None,
        };
        Some((bare, plan))
    }

    /// What pays: the color and snowness of each unit and each payment of
    /// life, with the symbol it is for if `symbols`.
    fn paid(state: &GameState, plan: &ManaPaymentPlan, symbols: bool) -> Vec<String> {
        let pool = &state.player(state.priority_player()).mana_pool.pool;
        let part = |symbol: usize, by: String| if symbols { format!("{symbol}: {by}") } else { by };
        let mut parts: Vec<String> = plan.assignments.iter().map(|a| part(a.cost_index, match pool.get(a.pool_index) {
            Some(u) => format!("{:?} {}", u.color, u.restrictions.is_snow),
            None => "no such unit".into(),
        })).chain(plan.phyrexian_life_payments.iter().map(|&i| part(i, "life".into()))).collect();
        parts.sort();
        parts
    }

    fn how_far(state: &GameState, action: &Action, legal: &[Action]) -> Off {
        if state.is_game_over() { return Off::GameOver; }
        if let Some((bare, plan)) = without_payment(action) {
            let alike: Vec<&ManaPaymentPlan> = legal.iter().filter_map(without_payment)
                .filter(|(b, _)| *b == bare).map(|(_, p)| p).collect();
            if alike.is_empty() { return Off::NotOffered; }
            let sorted = |p: &ManaPaymentPlan| {
                let mut p = p.clone();
                p.assignments.sort_by_key(|a| (a.cost_index, a.pool_index));
                p.phyrexian_life_payments.sort_unstable();
                p
            };
            if alike.iter().any(|p| sorted(p) == sorted(plan)) { return Off::OtherForm; }
            let distinct = plan.assignments.iter().enumerate()
                .all(|(i, a)| plan.assignments[..i].iter().all(|b| b.pool_index != a.pool_index));
            for (symbols, off) in [(true, Off::OtherUnit), (false, Off::OtherSymbol)] {
                let parts = paid(state, plan, symbols);
                if distinct && alike.iter().any(|p| paid(state, p, symbols) == parts) { return off; }
            }
            return Off::OtherPayment;
        }
        let player = state.priority_player();
        let allowed = match action {
            Action::DeclareAttackers { attackers } =>
                legal_attack_declaration(state, player, attackers).is_some(),
            Action::DeclareBlockers { blockers } =>
                crate::combat::legal_block_declaration(state, player, blockers).is_some(),
            Action::AssignCombatDamage { distributions } => {
                let pass = state.combat.as_ref().and_then(|c| c.pending_damage_assignment);
                pass.is_some_and(|pass| {
                    let owed = state.attackers_needing_damage_assignment(pass);
                    owed.len() == distributions.len()
                        && owed.iter().all(|a| distributions.iter().any(|d| d.attacker == *a))
                        && distributions.iter().all(|d| state.is_legal_damage_assignment(d.attacker, &d.distribution))
                })
            }
            Action::BottomCards(cards) => match state.priority.special_action {
                Some(SpecialAction::LondonMulliganBottomCards(n)) => cards.len() == n as usize
                    && cards.iter().enumerate().all(|(i, c)| !cards[..i].contains(c)
                        && state.objects.get(*c).is_some_and(|o| o.zone == Zone::Hand(player))),
                _ => false,
            },
            _ => false,
        };
        if allowed { return Off::LegalUnlisted; }
        match action {
            Action::SubmitResolutionChoice { id, .. }
                if state.pending_choice.as_ref().is_some_and(|p| p.id == *id) => Off::OtherAnswer,
            _ => Off::NotOffered,
        }
    }

    /// An action on its way through `step`. If it is off the list, its line
    /// is written when the outcome is known, a panic included.
    pub struct Sent(Option<(String, String, String)>, usize);
    impl Sent {
        pub fn done(mut self, state: &GameState) {
            if let Some((line, before, action)) = self.0.take() {
                let attack = state.combat.as_ref().map_or(0, |c| c.attackers.len());
                let came = if state.is_game_over() { "the game ended" }
                    else if attack < self.1 { "went on without some attackers" }
                    else if position(state) == before { "nothing changed" }
                    else { "the position changed" };
                append("off.tsv", &format!("{line}\t{came}\t{action}\n"));
            }
        }
    }
    impl Drop for Sent {
        fn drop(&mut self) {
            if let Some((line, _, action)) = self.0.take() {
                append("off.tsv", &format!("{line}\tpanic\t{action}\n"));
            }
        }
    }

    /// What an action can change: the fingerprint the engine finds repeated
    /// positions with, and what that leaves out: the record of events, the
    /// pools, the choice asked, combat and the rest of the turn's structure.
    fn position(state: &GameState) -> String {
        let pools: Vec<_> = state.players.iter().map(|p| &p.mana_pool.pool).collect();
        format!("{} {} {pools:?} {:?} {:?} {:?} {:?}", state.loop_fingerprint(), state.event_log.len(),
            state.pending_choice, state.combat, state.priority, state.turn)
    }

    #[track_caller]
    pub fn sent(state: &GameState, action: &Action, registry: &CardRegistry) -> Sent {
        if folder().is_none() { return Sent(None, 0); }
        let at = Location::caller();
        let (kind, asked) = (kind(action), asked(state));
        COUNTS.with(|c| {
            let mut c = c.borrow_mut();
            *c.by.entry((at, kind, asked)).or_default() += 1;
            c.unwritten += 1;
            if c.unwritten >= 2000 { c.write(); }
        });
        let legal = if state.is_game_over() { Vec::new() } else { legal_actions(state, registry) };
        if legal.contains(action) { return Sent(None, 0); }
        let who = std::thread::current().name().unwrap_or("a thread").to_string();
        let line = format!("{who}\t{}:{}\t{kind}\t{asked}\t{:?}", at.file(), at.line(), how_far(state, action, &legal));
        let attackers = if let Action::DeclareAttackers { attackers } = action { attackers.len() } else { 0 };
        Sent(Some((line, position(state), format!("{action:?}"))), attackers)
    }
}

pub use imp::{flush, sent, Sent};
