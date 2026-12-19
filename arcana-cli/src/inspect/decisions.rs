//! What a labeled decision's candidates were, and which one the game took.
//!
//! The corpus names a play (taps, then the cast they pay for) only by its
//! length, and records the move made by its first tap. PIMC picks its
//! candidates without a seed, so where there is a play they can be listed
//! again from the state; the list is used only where it matches the file's,
//! entry by entry.

use std::collections::BTreeMap;

use arcana_ai::search::pimc_candidate_subset;
use arcana_core::actions::Action;
use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::render::{render_action, render_object_brief};
use arcana_core::state::GameState;
use arcana_core::turn::Phase;
use arcana_core::types::PlayerId;

use super::corpus::{Candidate, Game};

#[derive(Clone, Debug, Default)]
pub struct Decision {
    /// Each candidate's actions, in the file's order.
    pub plans: Vec<Vec<Action>>,
    /// The candidate the game took, if it was one.
    pub made: Option<usize>,
    /// A later step of a play taken at an earlier decision, so not a choice.
    pub continues: bool,
}

/// List decision `n`'s candidates, or `None` when the file scored none or
/// this build lists others.
pub fn candidates(
    game: &Game, n: usize, state: &GameState, player: PlayerId, legal: &[Action], reg: &CardRegistry,
) -> Option<Vec<Vec<Action>>> {
    let want = &game.labels.get(&n)?.candidates;
    if want.is_empty() {
        return None;
    }
    // Without a play the file says it all, and listing is the slow part.
    if let Some(plans) = want.iter().map(|(c, _)| match *c {
        Candidate::Action(i) => Some(legal.get(i).map(|a| vec![a.clone()])),
        Candidate::Play(_) => None,
    }).collect::<Option<Vec<_>>>() {
        return plans.into_iter().collect();
    }
    let cap: usize = game.budget()?.rsplit_once('/')?.1.parse().ok()?;
    let got = pimc_candidate_subset(state, reg, player, legal, cap);
    let same = got.len() == want.len() && got.iter().zip(want).all(|(g, (w, _))| match *w {
        Candidate::Action(i) => g.plan.len() == 1 && g.index == i,
        Candidate::Play(len) => g.plan.len() == len && len > 1,
    });
    same.then(|| got.into_iter().map(|c| c.plan).collect())
}

/// Find the candidate each decision took, given every move of the game. A
/// play counts as taken when the same player's next moves are all its steps.
pub fn resolve(listed: BTreeMap<usize, Vec<Vec<Action>>>, moves: &[(PlayerId, Action)]) -> BTreeMap<usize, Decision> {
    let mut out: BTreeMap<usize, Decision> = BTreeMap::new();
    let mut busy_until = 0;
    for (n, plans) in listed {
        let player = moves[n].0;
        let made = plans.iter().position(|p| moves.get(n..n + p.len())
            .is_some_and(|m| m.iter().zip(p).all(|(m, a)| m.0 == player && m.1 == *a)));
        let continues = n < busy_until;
        if let (false, Some(k)) = (continues, made) {
            busy_until = n + plans[k].len();
        }
        out.insert(n, Decision { plans, made, continues });
    }
    out
}

/// Would a rollout from here tap `player`'s attackers for mana? In its own
/// main phase `heuristic_pick` takes every mana ability before any other
/// action, so a line that stays in the first main phase loses those creatures
/// to the attack, and passing straight to combat does not. The scores of the
/// two are then not comparable, in the teacher and the pilot alike.
pub fn taps_attackers(state: &GameState, player: PlayerId, legal: &[Action], reg: &CardRegistry) -> bool {
    state.active_player() == player && state.turn.phase == Phase::PreCombatMain && legal.iter().any(|a| match a {
        Action::ActivateAbility { source, .. } => arcana_core::legal_actions::is_mana_activation(state, a, reg)
            && state.objects.get(*source).is_some_and(|o| o.characteristics.types.is_creature())
            && state.computed_power(*source).unwrap_or(0) > 0,
        _ => false,
    })
}

/// An object's name and P/T. The engine mints Clues, Treasures and the like
/// without a name, so those are called by their kind.
pub fn brief(state: &GameState, reg: &CardRegistry, id: ObjectId) -> String {
    match state.objects.get(id).and_then(|o| o.commodity) {
        Some(kind) => format!("{kind:?} token"),
        None => render_object_brief(state, reg, id),
    }
}

/// A candidate in words: a play is called by what it casts or activates.
pub fn describe(plan: &[Action], state: &GameState, reg: &CardRegistry) -> String {
    let Some(last) = plan.last() else { return String::new() };
    let mut s = match last {
        // The engine's own labels fall back to debug text for these.
        Action::OrderBlockers { orderings } => orderings.iter().map(|(a, bs)| {
            let bs: Vec<String> = bs.iter().map(|b| brief(state, reg, *b)).collect();
            format!("{} damages {}", brief(state, reg, *a), bs.join(", then "))
        }).collect::<Vec<_>>().join("; "),
        Action::AssignCombatDamage { distributions } => distributions.iter().map(|d| {
            let to: Vec<String> = d.distribution.iter().map(|(t, n)| format!("{n} to {}", brief(state, reg, *t))).collect();
            format!("{} deals {}", brief(state, reg, d.attacker), if to.is_empty() { "all to the player".into() } else { to.join(", ") })
        }).collect::<Vec<_>>().join("; "),
        _ => render_action(last, state, reg),
    };
    if let Action::ActivateAbility { source, .. } = last {
        // A nameless token's ability reads better under the token's kind.
        if let Some(rest) = s.strip_prefix("<hidden>") { s = brief(state, reg, *source) + rest; }
    }
    if let Action::CastSpell { modes, .. } = last {
        let picked: Vec<String> = modes.iter().flat_map(|m| m.mode_indices.iter().map(|i| (i + 1).to_string())).collect();
        if !picked.is_empty() { s += &format!(" (mode {})", picked.join(", ")); }
    }
    if plan.len() > 1 {
        s += &format!(" [taps {}]", plan.len() - 1);
    }
    s
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Pass, Concede, Keep, Mulligan, Land, CastX0, CastCreature, CastOther, Ability, Mana,
    NoAttack, Attack, NoBlock, Block, Choice,
}

impl Kind {
    pub fn words(self) -> &'static str {
        match self {
            Kind::Pass => "pass",
            Kind::Concede => "concede",
            Kind::Keep => "keep",
            Kind::Mulligan => "mulligan",
            Kind::Land => "play a land",
            Kind::CastX0 => "cast with X=0",
            Kind::CastCreature => "cast a creature",
            Kind::CastOther => "cast another spell",
            Kind::Ability => "use an ability",
            Kind::Mana => "tap for mana",
            Kind::NoAttack => "don't attack",
            Kind::Attack => "attack",
            Kind::NoBlock => "don't block",
            Kind::Block => "block",
            Kind::Choice => "resolve a choice",
        }
    }
}

/// What a candidate does, and the card it does it with.
pub fn kind(plan: &[Action], state: &GameState, reg: &CardRegistry) -> (Kind, Option<String>) {
    let name = |id| {
        // Without the P/T that a creature's brief carries.
        let s = state.objects.get(id).and_then(|o| reg.interner().resolve(o.characteristics.name)).unwrap_or("");
        if s.is_empty() { brief(state, reg, id) } else { s.to_string() }
    };
    let mana = |a: &Action| arcana_core::legal_actions::is_mana_activation(state, a, reg);
    match plan.last() {
        Some(Action::PassPriority) => (Kind::Pass, None),
        Some(Action::Concede) => (Kind::Concede, None),
        Some(Action::MulliganKeep) => (Kind::Keep, None),
        Some(Action::MulliganAgain) => (Kind::Mulligan, None),
        Some(Action::PlayLand { object_id, .. }) => (Kind::Land, Some(name(*object_id))),
        Some(Action::CastSpell { object_id, x_value, .. }) => {
            let creature = state.objects.get(*object_id).is_some_and(|o| o.characteristics.types.is_creature());
            let k = if *x_value == Some(0) { Kind::CastX0 } else if creature { Kind::CastCreature } else { Kind::CastOther };
            (k, Some(name(*object_id)))
        }
        Some(a @ Action::ActivateAbility { source, .. }) =>
            (if mana(a) { Kind::Mana } else { Kind::Ability }, Some(name(*source))),
        Some(Action::DeclareAttackers { attackers }) if attackers.is_empty() => (Kind::NoAttack, None),
        Some(Action::DeclareAttackers { .. }) => (Kind::Attack, None),
        Some(Action::DeclareBlockers { blockers }) if blockers.is_empty() => (Kind::NoBlock, None),
        Some(Action::DeclareBlockers { .. }) => (Kind::Block, None),
        _ => (Kind::Choice, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_play_is_taken_only_when_all_its_steps_follow() {
        // Stand-ins for taps and casts: only equality matters here.
        let a = |n: u32| Action::PlayLand { object_id: n.into(), mdfc_back: false };
        let moves = vec![(0, a(1)), (0, a(2)), (0, a(3)), (1, a(1)), (0, a(2)), (0, a(9))];
        let play = |v: &[u32]| v.iter().map(|&n| a(n)).collect::<Vec<_>>();
        let listed = BTreeMap::from([
            // Both start with the first move; only the second is carried out.
            (0, vec![play(&[1, 2, 4]), play(&[1, 2, 3]), play(&[7])]),
            (1, vec![play(&[2, 3])]),
            // The next move is the other player's.
            (3, vec![play(&[1, 2])]),
            // The game ends before the play does.
            (5, vec![play(&[9, 1]), play(&[8])]),
        ]);
        let d = resolve(listed, &moves);
        let got: Vec<_> = d.iter().map(|(n, d)| (*n, d.made, d.continues)).collect();
        assert_eq!(got, [(0, Some(1), false), (1, Some(0), true), (3, None, false), (5, None, false)]);
    }
}
