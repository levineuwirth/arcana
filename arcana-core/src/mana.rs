// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mana system: `ManaCost`, `ManaPool`, `ManaUnit`, `ManaRestrictions`,
//! and the payment solver.
//!
//! Addendum Section 2.5 / Listing 14, Phase 1 Tasks #2 and #12.
//!
//! The solver (Task #12) enumerates every valid `ManaPaymentPlan` for
//! a given `(cost, pool, spend-context)` triple. It's a two-tier
//! algorithm: a fast greedy path for "simple" costs (generic +
//! colored + colorless + snow), and a backtracking branch-enumerator
//! for hybrid / monohybrid / Phyrexian. Convoke, delve, and
//! alternative casts (flashback, foretell, kicker) slot in at the
//! `Action::CastSpell` layer — the caller decides *which* cost to
//! hand the solver; the solver stays context-minimal.

use serde::{Serialize, Deserialize};
use std::fmt;
use thiserror::Error;

use crate::types::{Color, ColorSet, ManaColor, SmallString, TypeLine};
use crate::objects::ObjectId;

// =============================================================================
// ManaCost + components
// =============================================================================

/// A mana cost as written on a card, e.g. `{1}{G}`, `{X}{R}{R}`, `{W/U}{B/P}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ManaCost {
    pub components: Vec<ManaCostComponent>,
}

impl ManaCost {
    /// Clone with the GENERIC component adjusted by `delta` (cost
    /// modifiers — CR 601.2f increases/decreases). Colored pips are
    /// untouched; the generic total floors at 0 (a zero result drops
    /// the Generic component entirely). A cost with no Generic pip
    /// gains one when taxed.
    pub fn with_generic_delta(&self, delta: i32) -> ManaCost {
        let current: i64 = self.components.iter().map(|c| match c {
            ManaCostComponent::Generic(n) => *n as i64,
            _ => 0,
        }).sum();
        let new_generic = (current + delta as i64).clamp(0, u32::MAX as i64) as u32;
        let mut components: Vec<ManaCostComponent> = self.components.iter()
            .filter(|c| !matches!(c, ManaCostComponent::Generic(_)))
            .cloned()
            .collect();
        if new_generic > 0 {
            components.insert(0, ManaCostComponent::Generic(new_generic));
        }
        ManaCost { components }
    }
}

/// One pip of a mana cost.
///
/// `Colorless` represents the `{C}` symbol — a requirement that must be
/// paid specifically with colorless mana. This is semantically distinct
/// from `Generic(1)`, which may be paid with any mana (including colored).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ManaCostComponent {
    Generic(u32),
    Colored(Color),
    /// `{C}` — requires a unit of colorless mana specifically.
    Colorless,
    Hybrid(Color, Color),
    PhyrexianColored(Color),
    PhyrexianHybrid(Color, Color),
    /// `{2/W}` — pay 2 generic, or 1 of the color.
    MonoHybrid(Color),
    Snow,
    X,
}

impl ManaCostComponent {
    /// Contribution to the card's printed mana value (CR 202.3).
    /// Monohybrid `{2/W}` contributes 2. X contributes 0 (the cast-time X
    /// value is handled by [`ManaCost::mana_value_with_x`]).
    pub const fn mana_value_contribution(&self) -> u32 {
        match self {
            ManaCostComponent::Generic(n)            => *n,
            ManaCostComponent::Colored(_)            => 1,
            ManaCostComponent::Colorless             => 1,
            ManaCostComponent::Hybrid(_, _)          => 1,
            ManaCostComponent::PhyrexianColored(_)   => 1,
            ManaCostComponent::PhyrexianHybrid(_, _) => 1,
            ManaCostComponent::MonoHybrid(_)         => 2,
            ManaCostComponent::Snow                  => 1,
            ManaCostComponent::X                     => 0,
        }
    }

    /// Colors this component potentially requires. Generic, Snow, X, and
    /// `{C}` (Colorless) all return an empty ColorSet.
    pub fn colors(&self) -> ColorSet {
        match self {
            ManaCostComponent::Generic(_)
                | ManaCostComponent::Colorless
                | ManaCostComponent::Snow
                | ManaCostComponent::X => ColorSet::new(),
            ManaCostComponent::Colored(c)
                | ManaCostComponent::PhyrexianColored(c)
                | ManaCostComponent::MonoHybrid(c) => ColorSet::from(*c),
            ManaCostComponent::Hybrid(a, b)
                | ManaCostComponent::PhyrexianHybrid(a, b)
                => ColorSet::from(*a) | ColorSet::from(*b),
        }
    }

    /// True for `Generic`, `Colored`, `Colorless`, and `Snow`. Enables the
    /// fast-path greedy mana solver (addendum Section 8) — anything else
    /// needs the backtracking solver because the payer has a real choice.
    pub const fn is_simple(&self) -> bool {
        matches!(
            self,
            ManaCostComponent::Generic(_)
            | ManaCostComponent::Colored(_)
            | ManaCostComponent::Colorless
            | ManaCostComponent::Snow
        )
    }
}

impl ManaCost {
    pub const fn empty() -> Self { Self { components: Vec::new() } }

    /// Parse a mana cost string like `"{1}{G}"` or `"{X}{W/U}{B/P}"`.
    /// An empty string parses to an empty cost (zero-mana spells).
    pub fn parse(s: &str) -> Result<Self, ManaCostParseError> {
        let mut components = Vec::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c.is_whitespace() { continue; }
            if c != '{' {
                return Err(ManaCostParseError::ExpectedOpenBrace(c));
            }
            let mut token = String::new();
            let mut closed = false;
            while let Some(&c) = chars.peek() {
                chars.next();
                if c == '}' { closed = true; break; }
                token.push(c);
            }
            if !closed {
                return Err(ManaCostParseError::UnterminatedBrace);
            }
            components.push(parse_component(&token)?);
        }
        Ok(ManaCost { components })
    }

    /// Printed mana value, counting `{X}` as 0 (CR 202.3e).
    pub fn mana_value(&self) -> u32 {
        self.components.iter().map(|c| c.mana_value_contribution()).sum()
    }

    /// Effective mana value when cast with a chosen X. Each `{X}` in the
    /// cost counts `x` once.
    pub fn mana_value_with_x(&self, x: u32) -> u32 {
        self.components.iter().map(|c| match c {
            ManaCostComponent::X => x,
            _ => c.mana_value_contribution(),
        }).sum()
    }

    /// Color identity contribution of this cost (CR 903.4).
    pub fn colors(&self) -> ColorSet {
        self.components.iter().fold(
            ColorSet::new(),
            |acc, c| acc | c.colors(),
        )
    }

    /// Number of `{X}` symbols (usually 0 or 1).
    pub fn x_count(&self) -> u32 {
        self.components.iter()
            .filter(|c| matches!(c, ManaCostComponent::X))
            .count() as u32
    }

    /// Substitute every `{X}` component with `Generic(x)`. Returns the
    /// cost with X resolved; non-X components are unchanged.
    ///
    /// Used by [`crate::legal_actions`] to fold X into the cost
    /// upstream of cost-reduction enumeration (delve / convoke /
    /// improvise), and by the mana solver when `x_value` is supplied.
    pub fn with_x_expanded(&self, x: u32) -> ManaCost {
        ManaCost {
            components: self.components.iter().map(|c| match c {
                ManaCostComponent::X => ManaCostComponent::Generic(x),
                other => *other,
            }).collect(),
        }
    }

    pub fn is_empty(&self) -> bool { self.components.is_empty() }
    pub fn len(&self) -> usize { self.components.len() }

    /// True if every component is simple (no hybrid / Phyrexian / X).
    /// Enables the fast-path greedy mana solver.
    pub fn is_simple(&self) -> bool {
        self.components.iter().all(|c| c.is_simple())
    }
}

impl fmt::Display for ManaCost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in &self.components {
            write!(f, "{c}")?;
        }
        Ok(())
    }
}

impl fmt::Display for ManaCostComponent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManaCostComponent::Generic(n)            => write!(f, "{{{n}}}"),
            ManaCostComponent::Colored(c)            => write!(f, "{{{}}}", c.letter()),
            ManaCostComponent::Colorless             => f.write_str("{C}"),
            ManaCostComponent::Hybrid(a, b)          => write!(f, "{{{}/{}}}", a.letter(), b.letter()),
            ManaCostComponent::PhyrexianColored(c)   => write!(f, "{{{}/P}}", c.letter()),
            ManaCostComponent::PhyrexianHybrid(a, b) => write!(f, "{{{}/{}/P}}", a.letter(), b.letter()),
            ManaCostComponent::MonoHybrid(c)         => write!(f, "{{2/{}}}", c.letter()),
            ManaCostComponent::Snow                  => f.write_str("{S}"),
            ManaCostComponent::X                     => f.write_str("{X}"),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ManaCostParseError {
    #[error("expected '{{', found {0:?}")]
    ExpectedOpenBrace(char),
    #[error("unterminated '{{' — missing closing '}}'")]
    UnterminatedBrace,
    #[error("empty mana symbol '{{}}'")]
    EmptyToken,
    #[error("unknown mana symbol: {{{0}}}")]
    InvalidToken(String),
    #[error("unknown color code: {0:?}")]
    InvalidColor(String),
    /// `{N/W}` is a monohybrid, but only N=2 is valid in standard MTG.
    #[error("unsupported monohybrid numerator: {0} (only {{2/X}} is valid)")]
    InvalidMonoHybrid(u32),
}

fn parse_component(tok: &str) -> Result<ManaCostComponent, ManaCostParseError> {
    use ManaCostComponent::*;

    if tok.is_empty() {
        return Err(ManaCostParseError::EmptyToken);
    }

    // Pure number → Generic
    if let Ok(n) = tok.parse::<u32>() {
        return Ok(Generic(n));
    }

    // Single-symbol tokens
    if tok.len() == 1 {
        return match tok {
            "W" => Ok(Colored(Color::White)),
            "U" => Ok(Colored(Color::Blue)),
            "B" => Ok(Colored(Color::Black)),
            "R" => Ok(Colored(Color::Red)),
            "G" => Ok(Colored(Color::Green)),
            "C" => Ok(Colorless), // {C} is its own variant, not Colored(something)
            "S" => Ok(Snow),
            "X" => Ok(X),
            _ => Err(ManaCostParseError::InvalidToken(tok.to_string())),
        };
    }

    // Slash-separated: hybrid, Phyrexian, monohybrid
    if tok.contains('/') {
        let parts: Vec<&str> = tok.split('/').collect();
        return match parts.as_slice() {
            [a, "P"] => Ok(PhyrexianColored(parse_color(a)?)),
            [a, b, "P"] => Ok(PhyrexianHybrid(parse_color(a)?, parse_color(b)?)),
            [a, b] => {
                // Monohybrid {N/C} — only N=2 is standard in paper Magic.
                if let Ok(n) = a.parse::<u32>() {
                    if n == 2 { Ok(MonoHybrid(parse_color(b)?)) }
                    else { Err(ManaCostParseError::InvalidMonoHybrid(n)) }
                } else {
                    Ok(Hybrid(parse_color(a)?, parse_color(b)?))
                }
            }
            _ => Err(ManaCostParseError::InvalidToken(tok.to_string())),
        };
    }

    Err(ManaCostParseError::InvalidToken(tok.to_string()))
}

fn parse_color(s: &str) -> Result<Color, ManaCostParseError> {
    match s {
        "W" => Ok(Color::White),
        "U" => Ok(Color::Blue),
        "B" => Ok(Color::Black),
        "R" => Ok(Color::Red),
        "G" => Ok(Color::Green),
        // Note: {C} is not a valid leaf of a slash-separated symbol in
        // printed Magic (there's no {W/C} or {2/C}). Reject it here.
        _ => Err(ManaCostParseError::InvalidColor(s.to_string())),
    }
}

// =============================================================================
// SpendRestriction
// =============================================================================

/// A restriction on how a particular [`ManaUnit`] may be spent.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpendRestriction {
    OnlyCastCreatureSpells,
    OnlyCastSpellsOfColor(ColorSet),
    OnlyCastSpellsOfType(TypeLine),
    OnlyActivateAbilities,
    /// Arbitrary interned description, matched at payment time.
    Custom(SmallString),
}

// =============================================================================
// ManaPool, ManaUnit, ManaRestrictions
// =============================================================================

/// A single unit of mana in a player's pool.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ManaUnit {
    pub color: ManaColor,
    /// Object that produced this mana (for "spend only for" restrictions).
    pub source: ObjectId,
    pub restrictions: ManaRestrictions,
    /// "Until end of turn, you don't lose this mana as steps and phases
    /// end" (Savage Ventmaw, Birgi): the unit stays in its pool through
    /// every step's end and empties with the turn, in the cleanup step.
    /// Within the pool it is spent like any other unit. A permanent that
    /// keeps all of a player's unspent mana (Omnath, Locus of Mana) is a
    /// different mechanism, and no unit carries it.
    #[serde(default)]
    pub kept_until_end_of_turn: bool,
    /// "Until end of combat, you don't lose this mana as steps end"
    /// (firebending): the unit stays in its pool while the combat phase
    /// lasts and empties as its last step ends (CR 511.3). A second combat
    /// phase in the turn is another combat.
    #[serde(default)]
    pub kept_until_end_of_combat: bool,
}

impl ManaUnit {
    /// Convenience: an unrestricted mana unit of a color from an object.
    pub fn plain(color: ManaColor, source: ObjectId) -> Self {
        Self {
            color, source,
            restrictions: ManaRestrictions::default(),
            kept_until_end_of_turn: false,
            kept_until_end_of_combat: false,
        }
    }

    /// This unit, kept until end of combat.
    pub fn keep_until_end_of_combat(mut self) -> Self {
        self.kept_until_end_of_combat = true;
        self
    }

    /// This unit, kept until end of turn.
    pub fn keep_until_end_of_turn(mut self) -> Self {
        self.kept_until_end_of_turn = true;
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ManaRestrictions {
    /// e.g. "spend only to cast creature spells".
    pub spend_only_on: Option<SpendRestriction>,
    /// Snow mana (for snow-requiring costs like `{S}` or "snow mana" checks).
    pub is_snow: bool,
}

/// A player's mana pool. It empties as each step and phase ends (CR 106.4,
/// 500.5): the step machine calls [`ManaPool::empty_as_step_ends`] at every
/// transition, which leaves only mana kept until end of turn
/// ([`ManaUnit::kept_until_end_of_turn`]) or, inside a combat phase, until
/// end of combat, and the cleanup step, which ends the turn, clears it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManaPool {
    pub pool: Vec<ManaUnit>,
}

impl ManaPool {
    pub fn new() -> Self { Self::default() }

    pub fn add(&mut self, unit: ManaUnit) { self.pool.push(unit); }

    /// Add `amount` plain (unrestricted) mana of `color` from `source`.
    pub fn add_mana(&mut self, color: ManaColor, amount: u32, source: ObjectId) {
        for _ in 0..amount {
            self.pool.push(ManaUnit::plain(color, source));
        }
    }

    pub fn clear(&mut self) { self.pool.clear(); }

    /// CR 500.5 — "As a step or phase ends ... any unspent mana left in a
    /// player's mana pool empties." A turn-based action: it uses no stack and
    /// emits no event, and on an empty pool it does nothing at all. Mana
    /// kept until end of turn stays, in its order, and so does mana kept
    /// until end of combat while `combat_goes_on`: the step that ends is
    /// not the last of its combat phase.
    pub fn empty_as_step_ends(&mut self, combat_goes_on: bool) {
        self.pool.retain(|u| {
            u.kept_until_end_of_turn || (combat_goes_on && u.kept_until_end_of_combat)
        });
    }

    pub fn len(&self) -> usize { self.pool.len() }
    pub fn is_empty(&self) -> bool { self.pool.is_empty() }

    pub fn iter(&self) -> std::slice::Iter<'_, ManaUnit> { self.pool.iter() }

    /// Count mana of a specific color in the pool.
    pub fn count_color(&self, color: ManaColor) -> usize {
        self.pool.iter().filter(|u| u.color == color).count()
    }

    /// Count of unrestricted mana — ignores per-unit spend restrictions but
    /// not color. Convenience for simple affordability checks.
    pub fn count_unrestricted_color(&self, color: ManaColor) -> usize {
        self.pool.iter()
            .filter(|u| u.color == color && u.restrictions.spend_only_on.is_none())
            .count()
    }

    pub fn total(&self) -> usize { self.pool.len() }

    /// Remove up to `n` units of ANY mana (generic payment — attack
    /// taxes). Returns true and removes exactly `n` when the pool
    /// covers it; returns false and removes nothing otherwise.
    /// Restricted units are spent like any other (documented
    /// permissiveness — generic sinks rarely care).
    pub fn remove_any(&mut self, n: usize) -> bool {
        if self.pool.len() < n { return false; }
        let keep = self.pool.len() - n;
        self.pool.truncate(keep);
        true
    }
}

// =============================================================================
// Payment solver — Section 8 / Listing 14
// =============================================================================

use crate::actions::{ConvokePayment, ManaAssignment, ManaPaymentPlan};

/// What the solver needs to evaluate [`SpendRestriction`]s on pool
/// units. Deliberately minimal — the solver should not need to reach
/// into `GameState` or `GameObject`.
///
/// The caller (usually the legal-action enumerator or the engine's
/// cast-spell procedure) builds this from the spell or ability being
/// paid for.
#[derive(Clone, Debug)]
pub struct SpendContext {
    pub casting_kind: CastingKind,
}

impl SpendContext {
    pub fn for_spell(types: TypeLine, colors: ColorSet) -> Self {
        Self { casting_kind: CastingKind::Spell { types, colors } }
    }
    pub fn for_activated_ability() -> Self {
        Self { casting_kind: CastingKind::ActivatedAbility }
    }
    pub fn unrestricted() -> Self { Self { casting_kind: CastingKind::Other } }
}

/// What sort of thing is being paid for. Determines which
/// [`SpendRestriction`]s are satisfied.
#[derive(Clone, Debug)]
pub enum CastingKind {
    Spell { types: TypeLine, colors: ColorSet },
    ActivatedAbility,
    /// Other paid events: e.g. escape into exile, cycling. Treat as
    /// "not a spell, not an ability" for restriction purposes.
    Other,
}

/// Does `restriction` permit spending a unit carrying it on this
/// cost?
fn restriction_permits(restriction: &SpendRestriction, ctx: &SpendContext) -> bool {
    use crate::mana::CastingKind::*;
    match (restriction, &ctx.casting_kind) {
        (SpendRestriction::OnlyCastCreatureSpells, Spell { types, .. }) => types.is_creature(),
        (SpendRestriction::OnlyCastSpellsOfColor(filter), Spell { colors, .. }) => {
            // The spell must contain at least one of the required colors.
            (colors.0 & filter.0) != 0
        }
        (SpendRestriction::OnlyCastSpellsOfType(filter), Spell { types, .. }) => {
            (types.0 & filter.0) != 0
        }
        (SpendRestriction::OnlyActivateAbilities, ActivatedAbility) => true,
        // TODO(restriction-custom): `Custom(tag)` is held by the unit but
        // has no matching slot on SpendContext yet. Treat as
        // non-permissive for now so we don't silently allow it.
        (SpendRestriction::Custom(_), _) => false,
        _ => false,
    }
}

/// Is this unit spendable toward this context at all (any cost role)?
fn unit_is_spendable(unit: &ManaUnit, ctx: &SpendContext) -> bool {
    match &unit.restrictions.spend_only_on {
        None => true,
        Some(r) => restriction_permits(r, ctx),
    }
}

/// Is this unit spendable toward a *colored* cost component? Matches
/// color; respects `{S}` as a color-free snow constraint.
fn unit_matches_specific(
    unit: &ManaUnit,
    required: SpecificPip,
    ctx: &SpendContext,
) -> bool {
    if !unit_is_spendable(unit, ctx) { return false; }
    match required {
        SpecificPip::Color(c) => unit.color == c,
        SpecificPip::Colorless => unit.color == ManaColor::Colorless,
        SpecificPip::Snow => unit.restrictions.is_snow,
    }
}

/// The kind of a unit, as a set of one: its color, and whether it is snow.
/// A symbol asks for nothing else, so units of a kind that can be spent on a
/// cost at all ([`unit_is_spendable`]) pay the same symbols of it, and which
/// of them a plan names makes no difference to this payment.
fn kind_of(unit: &ManaUnit) -> u16 {
    1 << (2 * unit.color as u16 + u16::from(unit.restrictions.is_snow))
}

/// Internal: which specific-pip kind is required by a cost component?
#[derive(Clone, Copy, Debug)]
enum SpecificPip {
    Color(ManaColor),
    Colorless,
    Snow,
}

// --- Entry points -----------------------------------------------------------

/// Enumerate every valid [`ManaPaymentPlan`] for paying `cost` from `pool`
/// in `ctx`, one for each way to give the symbols kinds of mana
/// ([`kind_of`]). `x_value` is what `{X}` stands for, chosen up-front in
/// [`crate::actions::Action::CastSpell`]; without one it is 0 ([`expand_x`]).
///
/// The empty cost returns a single trivial plan. An unpayable cost
/// returns an empty vector.
///
/// `life` is what the payer can still pay in life: their total, less any
/// life the same cost asks for elsewhere. A player can't pay more life than
/// they have (CR 119.4), so no plan returned pays more than this for
/// Phyrexian symbols.
///
/// **Not** yet implemented: convoke, delve, alternative casts (those
/// are the caller's problem — flashback/foretell/kicker pass a
/// *different* cost to this function).
pub fn enumerate_payment_plans(
    cost: &ManaCost,
    pool: &ManaPool,
    life: u32,
    x_value: Option<u32>,
    ctx: &SpendContext,
) -> Vec<ManaPaymentPlan> {
    let expanded = expand_x(cost, x_value);

    if expanded.is_empty() {
        return vec![ManaPaymentPlan::empty()];
    }

    if expanded.is_simple() {
        // Fast path: a single canonical plan (or none).
        return greedy_simple_pay(&expanded, pool, ctx)
            .into_iter()
            .collect();
    }

    // Full backtracking: enumerate specific-pip choices, accumulate
    // generic buckets as we go, then enumerate generic consumptions
    // at the leaf. Each choice takes the first unit in the pool that is left
    // of its kind, so no plan is built twice, and they come in the order in
    // which choosing among all the units would first meet them (A1.5lu).
    let mut plans = Vec::new();
    let mut consumed = vec![false; pool.pool.len()];
    let mut plan = ManaPaymentPlan::empty();
    let mut generic_buckets: Vec<(usize, u32)> = Vec::new();
    backtrack_specific(
        &expanded, pool, ctx,
        &mut consumed, &mut plan, &mut generic_buckets,
        /*cost_idx=*/ 0, &mut plans,
    );

    plans.retain(|p| p.life_paid() <= life);
    plans
}

/// Quick yes/no: is there at least one valid plan?
///
/// For simple costs this short-circuits to the fast path; for complex
/// costs it still enumerates (because correctness requires
/// backtracking — a purely-greedy yes/no can miss hybrid cases).
pub fn can_afford(
    cost: &ManaCost,
    pool: &ManaPool,
    life: u32,
    x_value: Option<u32>,
    ctx: &SpendContext,
) -> bool {
    !enumerate_payment_plans(cost, pool, life, x_value, ctx).is_empty()
}

// --- Checking a payment -----------------------------------------------------

/// Does `plan` pay `cost`, exactly, together with what is tapped or exiled
/// for it (`taps`, each as what it pays)? If not, why not.
///
/// Only which units are spent matters, and how often life is paid. The
/// symbols the plan puts them down to are not looked at: nothing that happens
/// later depends on them. `cost` has its X expanded; `life` is what the payer
/// can still pay, as for [`enumerate_payment_plans`].
pub(crate) fn check_payment(
    cost: &ManaCost,
    pool: &ManaPool,
    plan: &ManaPaymentPlan,
    taps: &[ConvokePayment],
    life: u32,
    ctx: &SpendContext,
) -> Result<(), &'static str> {
    if !plan.convoke_creatures.is_empty() || !plan.delve_cards.is_empty() {
        return Err("what is tapped or exiled to pay is named with the cast, not in its payment");
    }
    if cost.components.is_empty() && taps.is_empty()
        && plan.assignments.is_empty() && plan.phyrexian_life_payments.is_empty()
    {
        return Ok(());
    }
    let mut purse = Purse::default();
    let mut spent = vec![false; pool.pool.len()];
    let snow = cost.components.contains(&ManaCostComponent::Snow);
    for a in &plan.assignments {
        let unit = pool.pool.get(a.pool_index).ok_or("it spends mana that isn't in the pool")?;
        if std::mem::replace(&mut spent[a.pool_index], true) { return Err("it spends the same mana twice"); }
        if !unit_is_spendable(unit, ctx) { return Err("it spends mana that may not be spent on this"); }
        purse.of_color[unit.color as usize][1 + usize::from(snow && unit.restrictions.is_snow)] += 1;
    }
    for tap in taps {
        match tap {
            ConvokePayment::Generic => purse.generic += 1,
            ConvokePayment::Color(color) => purse.of_color[*color as usize][0] += 1,
        }
    }
    purse.life = plan.phyrexian_life_payments.len();
    if plan.life_paid() > life { return Err("the player hasn't that much life to pay (CR 119.4)"); }
    // Those with the fewest ways to be paid first.
    let mut symbols: Vec<ManaCostComponent> = cost.components.iter().copied()
        .filter(|c| !matches!(c, ManaCostComponent::Generic(_) | ManaCostComponent::X)).collect();
    symbols.sort_by_key(|c| !matches!(c, ManaCostComponent::Colored(_) | ManaCostComponent::Colorless));
    let generic = cost.components.iter()
        .map(|c| if let ManaCostComponent::Generic(n) = c { u64::from(*n) } else { 0 }).sum();
    if purse.pays(&symbols, generic) { Ok(()) } else { Err("the payment isn't the total cost") }
}

/// What a payment spends, and has still to be put to a symbol.
#[derive(Default)]
struct Purse {
    /// By color: creatures tapped for it, its mana, and its snow mana where
    /// the cost asks for snow. Each can pay for all that the one before can.
    of_color: [[u64; 3]; 6],
    /// Cards and permanents that pay for generic mana only.
    generic: u64,
    /// Phyrexian symbols paid with life.
    life: usize,
}

impl Purse {
    /// Can all that is left pay `symbols` and then `generic`, with nothing
    /// over?
    fn pays(&mut self, symbols: &[ManaCostComponent], generic: u64) -> bool {
        use ManaCostComponent as C;
        let Some((symbol, rest)) = symbols.split_first() else {
            return self.life == 0 && self.of_color.iter().all(|held| held[0] == 0)
                && self.generic + self.of_color.iter().flatten().sum::<u64>() == generic;
        };
        let of = |c: &Color| c.to_mana() as usize;
        match symbol {
            C::Colored(c) => self.pays_with(of(c), rest, generic),
            C::Colorless => self.pays_with(ManaColor::Colorless as usize, rest, generic),
            C::Hybrid(a, b) => self.pays_with(of(a), rest, generic) || self.pays_with(of(b), rest, generic),
            C::PhyrexianColored(c) => self.pays_with(of(c), rest, generic) || self.pays_with_life(rest, generic),
            C::PhyrexianHybrid(a, b) => self.pays_with(of(a), rest, generic)
                || self.pays_with(of(b), rest, generic) || self.pays_with_life(rest, generic),
            C::MonoHybrid(c) => self.pays_with(of(c), rest, generic) || self.pays(rest, generic + 2),
            C::Snow => (0..6).any(|color| self.spends(color, 2, rest, generic)),
            C::Generic(_) | C::X => unreachable!("counted apart"),
        }
    }

    /// The same, the first symbol paid by something of `color`: what can pay
    /// the least else. If that leaves the rest unpaid, so does any other.
    fn pays_with(&mut self, color: usize, rest: &[ManaCostComponent], generic: u64) -> bool {
        let least = (0..3).find(|&which| self.of_color[color][which] > 0);
        least.is_some_and(|which| self.spends(color, which, rest, generic))
    }

    fn spends(&mut self, color: usize, which: usize, rest: &[ManaCostComponent], generic: u64) -> bool {
        if self.of_color[color][which] == 0 { return false; }
        self.of_color[color][which] -= 1;
        let paid = self.pays(rest, generic);
        self.of_color[color][which] += 1;
        paid
    }

    fn pays_with_life(&mut self, rest: &[ManaCostComponent], generic: u64) -> bool {
        if self.life == 0 { return false; }
        self.life -= 1;
        let paid = self.pays(rest, generic);
        self.life += 1;
        paid
    }
}

// --- Tier 1: greedy simple solver -------------------------------------------

/// Greedy solver for costs with only Generic / Colored / Colorless /
/// Snow pips. Pays specific pips first (most constrained), then
/// generic. Returns `None` if any specific pip has no match or
/// generic can't be covered.
fn greedy_simple_pay(
    cost: &ManaCost,
    pool: &ManaPool,
    ctx: &SpendContext,
) -> Option<ManaPaymentPlan> {
    let mut plan = ManaPaymentPlan::empty();
    let mut consumed = vec![false; pool.pool.len()];

    // Pass 1: specific pips.
    for (ci, comp) in cost.components.iter().enumerate() {
        let required = match comp {
            ManaCostComponent::Colored(c) => Some(SpecificPip::Color(c.to_mana())),
            ManaCostComponent::Colorless  => Some(SpecificPip::Colorless),
            ManaCostComponent::Snow       => Some(SpecificPip::Snow),
            ManaCostComponent::Generic(_) => None,
            _ => return None, // unreachable for is_simple costs
        };
        if let Some(req) = required {
            let pos = (0..pool.pool.len()).find(|&i|
                !consumed[i] && unit_matches_specific(&pool.pool[i], req, ctx))?;
            consumed[pos] = true;
            plan.assignments.push(ManaAssignment { pool_index: pos, cost_index: ci });
        }
    }

    // Pass 2: generic pips.
    for (ci, comp) in cost.components.iter().enumerate() {
        if let ManaCostComponent::Generic(n) = comp {
            for _ in 0..*n {
                let pos = (0..pool.pool.len()).find(|&i|
                    !consumed[i] && unit_is_spendable(&pool.pool[i], ctx))?;
                consumed[pos] = true;
                plan.assignments.push(ManaAssignment { pool_index: pos, cost_index: ci });
            }
        }
    }

    Some(plan)
}

// --- Tier 2: backtracking ---------------------------------------------------

/// Walk cost components left-to-right. For each choice-bearing
/// component, branch on the possible pays; for Generic-like
/// components, accumulate into the bucket list and recurse. At the
/// leaf, call [`distribute_generic`] to enumerate generic
/// consumption patterns.
#[allow(clippy::too_many_arguments)]
fn backtrack_specific(
    cost: &ManaCost,
    pool: &ManaPool,
    ctx: &SpendContext,
    consumed: &mut [bool],
    plan: &mut ManaPaymentPlan,
    generic_buckets: &mut Vec<(usize, u32)>,
    cost_idx: usize,
    plans: &mut Vec<ManaPaymentPlan>,
) {
    if cost_idx >= cost.components.len() {
        distribute_generic(pool, ctx, consumed, plan, generic_buckets, 0, plans);
        return;
    }

    // Helper closure: branch on paying the current cost_idx with a
    // unit matching `required`.
    //
    // Implemented inline since closures + &mut make borrowck unhappy.
    let comp = cost.components[cost_idx];
    match comp {
        ManaCostComponent::Generic(n) => {
            generic_buckets.push((cost_idx, n));
            backtrack_specific(cost, pool, ctx, consumed, plan,
                generic_buckets, cost_idx + 1, plans);
            generic_buckets.pop();
        }
        ManaCostComponent::Colored(c) => {
            branch_specific_pip(
                cost, pool, ctx, consumed, plan, generic_buckets,
                cost_idx, SpecificPip::Color(c.to_mana()), plans);
        }
        ManaCostComponent::Colorless => {
            branch_specific_pip(
                cost, pool, ctx, consumed, plan, generic_buckets,
                cost_idx, SpecificPip::Colorless, plans);
        }
        ManaCostComponent::Snow => {
            branch_specific_pip(
                cost, pool, ctx, consumed, plan, generic_buckets,
                cost_idx, SpecificPip::Snow, plans);
        }
        ManaCostComponent::Hybrid(a, b) => {
            // Two branches: pay a OR pay b.
            branch_specific_pip(
                cost, pool, ctx, consumed, plan, generic_buckets,
                cost_idx, SpecificPip::Color(a.to_mana()), plans);
            if a != b {
                branch_specific_pip(
                    cost, pool, ctx, consumed, plan, generic_buckets,
                    cost_idx, SpecificPip::Color(b.to_mana()), plans);
            }
        }
        ManaCostComponent::MonoHybrid(c) => {
            // Branch A: pay 2 generic.
            generic_buckets.push((cost_idx, 2));
            backtrack_specific(cost, pool, ctx, consumed, plan,
                generic_buckets, cost_idx + 1, plans);
            generic_buckets.pop();
            // Branch B: pay 1 of the color.
            branch_specific_pip(
                cost, pool, ctx, consumed, plan, generic_buckets,
                cost_idx, SpecificPip::Color(c.to_mana()), plans);
        }
        ManaCostComponent::PhyrexianColored(c) => {
            // Branch A: pay 1 of the color.
            branch_specific_pip(
                cost, pool, ctx, consumed, plan, generic_buckets,
                cost_idx, SpecificPip::Color(c.to_mana()), plans);
            // Branch B: pay 2 life.
            plan.phyrexian_life_payments.push(cost_idx);
            backtrack_specific(cost, pool, ctx, consumed, plan,
                generic_buckets, cost_idx + 1, plans);
            plan.phyrexian_life_payments.pop();
        }
        ManaCostComponent::PhyrexianHybrid(a, b) => {
            branch_specific_pip(
                cost, pool, ctx, consumed, plan, generic_buckets,
                cost_idx, SpecificPip::Color(a.to_mana()), plans);
            if a != b {
                branch_specific_pip(
                    cost, pool, ctx, consumed, plan, generic_buckets,
                    cost_idx, SpecificPip::Color(b.to_mana()), plans);
            }
            plan.phyrexian_life_payments.push(cost_idx);
            backtrack_specific(cost, pool, ctx, consumed, plan,
                generic_buckets, cost_idx + 1, plans);
            plan.phyrexian_life_payments.pop();
        }
        ManaCostComponent::X => {
            panic!("backtrack_specific: {{X}} should have been expanded");
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn branch_specific_pip(
    cost: &ManaCost,
    pool: &ManaPool,
    ctx: &SpendContext,
    consumed: &mut [bool],
    plan: &mut ManaPaymentPlan,
    generic_buckets: &mut Vec<(usize, u32)>,
    cost_idx: usize,
    required: SpecificPip,
    plans: &mut Vec<ManaPaymentPlan>,
) {
    let mut tried = 0;
    for i in 0..pool.pool.len() {
        if consumed[i] { continue; }
        if !unit_matches_specific(&pool.pool[i], required, ctx) { continue; }
        let kind = kind_of(&pool.pool[i]);
        if tried & kind != 0 { continue; }
        tried |= kind;

        consumed[i] = true;
        plan.assignments.push(ManaAssignment { pool_index: i, cost_index: cost_idx });

        backtrack_specific(cost, pool, ctx, consumed, plan,
            generic_buckets, cost_idx + 1, plans);

        plan.assignments.pop();
        consumed[i] = false;
    }
}

/// At the end of specific-pip backtracking, distribute remaining
/// usable units into the accumulated generic buckets. Each bucket is
/// a (cost_idx, need) pair; fill each bucket by choosing how many units of
/// each kind it gets, `need` in all.
#[allow(clippy::too_many_arguments)]
fn distribute_generic(
    pool: &ManaPool,
    ctx: &SpendContext,
    consumed: &mut [bool],
    plan: &mut ManaPaymentPlan,
    buckets: &[(usize, u32)],
    bucket_idx: usize,
    plans: &mut Vec<ManaPaymentPlan>,
) {
    if bucket_idx >= buckets.len() {
        plans.push(plan.clone());
        return;
    }
    let (cost_idx, need) = buckets[bucket_idx];
    if need == 0 {
        distribute_generic(pool, ctx, consumed, plan, buckets, bucket_idx + 1, plans);
        return;
    }

    let usable: Vec<(usize, u16)> = (0..pool.pool.len())
        .filter(|&i| !consumed[i] && unit_is_spendable(&pool.pool[i], ctx))
        .map(|i| (i, kind_of(&pool.pool[i])))
        .collect();

    let needed: u32 = buckets[bucket_idx..].iter().map(|(_, need)| need).sum();
    if (usable.len() as u32) < needed { return; }

    let mut scratch = Vec::with_capacity(need as usize);
    enum_combinations(&usable, need as usize, 0, 0, &mut scratch, &mut |combo| {
        for &i in combo {
            consumed[i] = true;
            plan.assignments.push(ManaAssignment { pool_index: i, cost_index: cost_idx });
        }
        distribute_generic(pool, ctx, consumed, plan, buckets, bucket_idx + 1, plans);
        for _ in 0..need {
            plan.assignments.pop();
        }
        for &i in combo {
            consumed[i] = false;
        }
    });
}

/// Recursive combination enumeration: the size-`k` subsets of `items` that
/// take the first items of each kind, in lexicographic order, reported via
/// `visit` with a borrowed slice. `passed` holds the kinds of the items
/// already passed over, which are taken no more.
fn enum_combinations(
    items: &[(usize, u16)],
    k: usize,
    start: usize,
    mut passed: u16,
    scratch: &mut Vec<usize>,
    visit: &mut impl FnMut(&[usize]),
) {
    if scratch.len() == k {
        visit(scratch);
        return;
    }
    for i in start..items.len() {
        let (item, kind) = items[i];
        if passed & kind != 0 { continue; }
        // Go on only while enough is left, so every step ends in a subset.
        let left = items[i..].iter().filter(|(_, kind)| passed & kind == 0).count();
        if scratch.len() + left < k { return; }
        scratch.push(item);
        enum_combinations(items, k, i + 1, passed, scratch, visit);
        scratch.pop();
        passed |= kind;
    }
}

// --- X expansion ------------------------------------------------------------

fn expand_x(cost: &ManaCost, x_value: Option<u32>) -> ManaCost {
    if cost.x_count() == 0 {
        return cost.clone();
    }
    // CR 107.3b — when a player must determine X but no value has been
    // chosen, X is 0. The cast / activation paths pre-expand X (or pass
    // `Some(x)`) before reaching here, so this branch is only hit by the
    // auto-pay / affordability-gate contexts (Ward, "you may pay {X}",
    // "counter unless pays {X}") where the payer never announced an X.
    // Treat it as 0 rather than panicking on a legal action the engine
    // itself offered. (Found by the random-game harness: a Ward/optional
    // cost carrying a raw {X} reached the solver with no x_value.)
    let x = x_value.unwrap_or(0);
    let components = cost.components.iter().map(|c| match c {
        ManaCostComponent::X => ManaCostComponent::Generic(x),
        other => *other,
    }).collect();
    ManaCost { components }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    // Color is used inside ManaCostComponent variants; ManaColor is used for
    // ManaPool / ManaUnit. Import both explicitly and qualify at call sites
    // to keep the distinction visible in test code.
    use crate::types::{Color, ManaColor};

    // --- Parsing -------------------------------------------------------------

    fn parse(s: &str) -> ManaCost {
        ManaCost::parse(s).unwrap_or_else(|e| panic!("failed to parse {s:?}: {e}"))
    }

    #[test]
    fn parse_empty_cost() {
        let c = parse("");
        assert!(c.is_empty());
        assert_eq!(c.mana_value(), 0);
    }

    #[test]
    fn parse_simple_cost() {
        let c = parse("{1}{G}");
        assert_eq!(c.components, vec![
            ManaCostComponent::Generic(1),
            ManaCostComponent::Colored(Color::Green),
        ]);
        assert_eq!(c.mana_value(), 2);
    }

    #[test]
    fn parse_pure_generic() {
        let c = parse("{3}");
        assert_eq!(c.components, vec![ManaCostComponent::Generic(3)]);
        assert_eq!(c.mana_value(), 3);
    }

    #[test]
    fn parse_zero() {
        let c = parse("{0}");
        assert_eq!(c.components, vec![ManaCostComponent::Generic(0)]);
        assert_eq!(c.mana_value(), 0);
    }

    #[test]
    fn parse_double_digit_generic() {
        let c = parse("{15}");
        assert_eq!(c.components, vec![ManaCostComponent::Generic(15)]);
    }

    #[test]
    fn parse_x_cost() {
        let c = parse("{X}{R}");
        assert_eq!(c.components, vec![
            ManaCostComponent::X,
            ManaCostComponent::Colored(Color::Red),
        ]);
        assert_eq!(c.mana_value(), 1); // X counts as 0 off-stack
        assert_eq!(c.mana_value_with_x(3), 4);
        assert_eq!(c.x_count(), 1);
    }

    #[test]
    fn parse_colorless_symbol() {
        // {C} is its own variant — distinct from both Colored(...) and
        // Generic(1). Must be paid with colorless mana specifically.
        let c = parse("{C}");
        assert_eq!(c.components, vec![ManaCostComponent::Colorless]);
        assert_eq!(c.mana_value(), 1);
        assert!(c.colors().is_colorless());
    }

    #[test]
    fn parse_colorless_vs_generic_one_are_distinct() {
        // {C} and {1} both contribute 1 to mana value, but they are NOT
        // equal components — they express different payment requirements.
        let colorless = parse("{C}");
        let generic_one = parse("{1}");
        assert_ne!(colorless.components, generic_one.components);
    }

    #[test]
    fn parse_hybrid() {
        let c = parse("{W/U}");
        assert_eq!(
            c.components,
            vec![ManaCostComponent::Hybrid(Color::White, Color::Blue)],
        );
        assert_eq!(c.mana_value(), 1);
        let colors = c.colors();
        assert!(colors.contains(Color::White));
        assert!(colors.contains(Color::Blue));
    }

    #[test]
    fn parse_phyrexian() {
        let c = parse("{W/P}");
        assert_eq!(
            c.components,
            vec![ManaCostComponent::PhyrexianColored(Color::White)],
        );
    }

    #[test]
    fn parse_phyrexian_hybrid() {
        let c = parse("{B/R/P}");
        assert_eq!(
            c.components,
            vec![ManaCostComponent::PhyrexianHybrid(Color::Black, Color::Red)],
        );
    }

    #[test]
    fn parse_monohybrid() {
        let c = parse("{2/W}");
        assert_eq!(c.components, vec![ManaCostComponent::MonoHybrid(Color::White)]);
        assert_eq!(c.mana_value(), 2);
    }

    #[test]
    fn parse_snow() {
        let c = parse("{S}{2}");
        assert_eq!(c.components, vec![
            ManaCostComponent::Snow,
            ManaCostComponent::Generic(2),
        ]);
        assert_eq!(c.mana_value(), 3);
    }

    #[test]
    fn parse_complex_cost() {
        // "Reaper King"-ish: {2/W}{2/U}{2/B}{2/R}{2/G}
        let c = parse("{2/W}{2/U}{2/B}{2/R}{2/G}");
        assert_eq!(c.components.len(), 5);
        assert_eq!(c.mana_value(), 10);
        assert_eq!(c.colors().len(), 5);
    }

    #[test]
    fn parse_whitespace_is_tolerated() {
        let c = parse("  {1} {G}  ");
        assert_eq!(c.components, vec![
            ManaCostComponent::Generic(1),
            ManaCostComponent::Colored(Color::Green),
        ]);
    }

    // --- Parse errors --------------------------------------------------------

    #[test]
    fn parse_error_missing_brace() {
        let err = ManaCost::parse("W").unwrap_err();
        assert_eq!(err, ManaCostParseError::ExpectedOpenBrace('W'));
    }

    #[test]
    fn parse_error_unterminated() {
        let err = ManaCost::parse("{W").unwrap_err();
        assert_eq!(err, ManaCostParseError::UnterminatedBrace);
    }

    #[test]
    fn parse_error_empty_symbol() {
        let err = ManaCost::parse("{}").unwrap_err();
        assert_eq!(err, ManaCostParseError::EmptyToken);
    }

    #[test]
    fn parse_error_invalid_token() {
        let err = ManaCost::parse("{Q}").unwrap_err();
        assert_eq!(err, ManaCostParseError::InvalidToken("Q".into()));
    }

    #[test]
    fn parse_error_bad_monohybrid() {
        // {3/W} is not a thing in paper Magic.
        let err = ManaCost::parse("{3/W}").unwrap_err();
        assert_eq!(err, ManaCostParseError::InvalidMonoHybrid(3));
    }

    // --- Display roundtrip ---------------------------------------------------

    #[test]
    fn display_roundtrip() {
        for s in &[
            "",
            "{0}",
            "{1}{G}",
            "{X}{R}{R}",
            "{W/U}{W/U}",
            "{2/W}{2/U}",
            "{W/P}",
            "{B/R/P}",
            "{S}{S}{2}",
            "{C}",
            "{15}",
        ] {
            let parsed = ManaCost::parse(s).expect(s);
            let displayed = parsed.to_string();
            assert_eq!(displayed, *s, "roundtrip failed for {s:?}");
        }
    }

    // --- Queries -------------------------------------------------------------

    #[test]
    fn mana_value_ignores_x_by_default() {
        assert_eq!(parse("{X}{X}{R}").mana_value(), 1);
    }

    #[test]
    fn mana_value_with_x_multiplies() {
        assert_eq!(parse("{X}{X}{R}").mana_value_with_x(3), 7);
    }

    #[test]
    fn colors_of_generic_only() {
        assert!(parse("{3}").colors().is_colorless());
    }

    #[test]
    fn colors_of_multicolor_spell() {
        let c = parse("{1}{W}{U}{B}");
        let colors = c.colors();
        assert_eq!(colors.len(), 3);
        assert!(colors.contains(Color::White));
        assert!(colors.contains(Color::Blue));
        assert!(colors.contains(Color::Black));
    }

    #[test]
    fn is_simple_detection() {
        assert!(parse("{1}{G}").is_simple());
        assert!(parse("{3}").is_simple());
        assert!(parse("{S}{1}").is_simple());
        assert!(!parse("{X}{R}").is_simple());
        assert!(!parse("{W/U}").is_simple());
        assert!(!parse("{2/W}").is_simple());
        assert!(!parse("{W/P}").is_simple());
    }

    // --- ManaPool ------------------------------------------------------------

    #[test]
    fn manapool_starts_empty() {
        let p = ManaPool::new();
        assert!(p.is_empty());
        assert_eq!(p.len(), 0);
    }

    #[test]
    fn manapool_add_and_count() {
        let mut p = ManaPool::new();
        let src = 42;
        p.add_mana(ManaColor::Red, 3, src);
        p.add_mana(ManaColor::Blue, 2, src);
        assert_eq!(p.len(), 5);
        assert_eq!(p.count_color(ManaColor::Red), 3);
        assert_eq!(p.count_color(ManaColor::Blue), 2);
        assert_eq!(p.count_color(ManaColor::Green), 0);
    }

    #[test]
    fn manapool_clear_empties() {
        let mut p = ManaPool::new();
        p.add_mana(ManaColor::Red, 3, 0);
        p.clear();
        assert!(p.is_empty());
    }

    #[test]
    fn manapool_holds_colorless_mana() {
        // Colorless mana (e.g. from Wastes or Eldrazi Temple) counts toward
        // colorless-producing pools without contaminating color counts.
        let mut p = ManaPool::new();
        p.add_mana(ManaColor::Colorless, 2, 0);
        p.add_mana(ManaColor::Red, 1, 0);
        assert_eq!(p.count_color(ManaColor::Colorless), 2);
        assert_eq!(p.count_color(ManaColor::Red), 1);
    }

    #[test]
    fn manapool_empties_as_a_step_ends() {
        let mut p = ManaPool::new();
        p.add_mana(ManaColor::Red, 2, 0);
        p.add(ManaUnit {
            color: ManaColor::Green,
            source: 7,
            restrictions: ManaRestrictions {
                spend_only_on: Some(SpendRestriction::OnlyCastCreatureSpells),
                is_snow: true,
            },
            kept_until_end_of_turn: false,
            kept_until_end_of_combat: false,
        });
        p.empty_as_step_ends(false);
        assert!(p.is_empty(), "restricted and snow mana empty with the rest");
        p.empty_as_step_ends(false);
        assert_eq!(p, ManaPool::new(), "an empty pool stays as it was");
    }

    #[test]
    fn manapool_keeps_marked_mana_through_a_step_end() {
        let mut p = ManaPool::new();
        p.add(ManaUnit::plain(ManaColor::Red, 1));
        p.add(ManaUnit::plain(ManaColor::Green, 2).keep_until_end_of_turn());
        p.add(ManaUnit::plain(ManaColor::Blue, 3));
        p.add(ManaUnit::plain(ManaColor::White, 4).keep_until_end_of_turn());
        p.empty_as_step_ends(false);
        let left: Vec<(ManaColor, ObjectId)> = p.iter().map(|u| (u.color, u.source)).collect();
        assert_eq!(left, [(ManaColor::Green, 2), (ManaColor::White, 4)], "the kept units, in order");
        p.empty_as_step_ends(false);
        assert_eq!(p.len(), 2, "and through the next step's end");
        p.clear();
        assert!(p.is_empty(), "the turn's end takes them");
    }

    #[test]
    fn manapool_keeps_combat_mana_only_while_combat_goes_on() {
        let mut p = ManaPool::new();
        p.add(ManaUnit::plain(ManaColor::Red, 1).keep_until_end_of_combat());
        p.add(ManaUnit::plain(ManaColor::Red, 2));
        p.add(ManaUnit::plain(ManaColor::Green, 3).keep_until_end_of_turn());
        p.empty_as_step_ends(true);
        assert_eq!(p.iter().map(|u| u.source).collect::<Vec<_>>(), [1, 3]);
        p.empty_as_step_ends(false);
        assert_eq!(p.iter().map(|u| u.source).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn a_unit_recorded_before_the_marker_reads_as_not_kept() {
        let old = r#"{"color":"Red","source":7,"restrictions":{"spend_only_on":null,"is_snow":false}}"#;
        let unit: ManaUnit = serde_json::from_str(old).expect("the older shape still reads");
        assert_eq!(unit, ManaUnit::plain(ManaColor::Red, 7));
        assert!(!ManaUnit::plain(ManaColor::Red, 7).kept_until_end_of_turn);
        assert!(ManaUnit::plain(ManaColor::Red, 7).keep_until_end_of_turn().kept_until_end_of_turn);
    }

    #[test]
    fn manapool_restricted_vs_unrestricted_count() {
        let mut p = ManaPool::new();
        p.add(ManaUnit::plain(ManaColor::Red, 0));
        p.add(ManaUnit {
            color: ManaColor::Red,
            source: 0,
            restrictions: ManaRestrictions {
                spend_only_on: Some(SpendRestriction::OnlyCastCreatureSpells),
                is_snow: false,
            },
            kept_until_end_of_turn: false,
            kept_until_end_of_combat: false,
        });
        assert_eq!(p.count_color(ManaColor::Red), 2);
        assert_eq!(p.count_unrestricted_color(ManaColor::Red), 1);
    }

    // =========================================================================
    // Payment solver (Task #12)
    // =========================================================================

    fn pool_of(colors: &[ManaColor]) -> ManaPool {
        let mut p = ManaPool::new();
        for c in colors { p.add(ManaUnit::plain(*c, 0)); }
        p
    }

    fn nonspell_ctx() -> SpendContext { SpendContext::unrestricted() }

    fn creature_spell_ctx() -> SpendContext {
        SpendContext::for_spell(TypeLine::CREATURE.into(), ColorSet::green())
    }

    fn instant_spell_ctx() -> SpendContext {
        SpendContext::for_spell(TypeLine::INSTANT.into(), ColorSet::red())
    }

    fn solve(cost: &str, pool: &ManaPool, ctx: &SpendContext) -> Vec<ManaPaymentPlan> {
        enumerate_payment_plans(&parse(cost), pool, 20, None, ctx)
    }

    fn solve_x(cost: &str, x: u32, pool: &ManaPool, ctx: &SpendContext)
        -> Vec<ManaPaymentPlan>
    {
        enumerate_payment_plans(&parse(cost), pool, 20, Some(x), ctx)
    }

    #[test]
    fn x_cost_with_no_x_value_treats_x_as_zero() {
        // Regression (random-game harness, mana.rs:778): an X cost reaching
        // the solver with no x_value must NOT panic. Per CR 107.3b an
        // undefined X is 0, so {X}{R} collapses to {R} — payable from a
        // single red, no generic charged for the X.
        let plans = solve("{X}{R}", &pool_of(&[ManaColor::Red]), &nonspell_ctx());
        assert_eq!(plans.len(), 1, "X treated as 0 -> just {{R}} is payable");

        // And a bare {X} with no value is free (X=0), not a panic.
        let plans = solve("{X}", &ManaPool::new(), &nonspell_ctx());
        assert_eq!(plans.len(), 1);
        assert!(plans[0].assignments.is_empty());
    }

    // --- Empty and affordability edge cases ---------------------------------

    #[test]
    fn empty_cost_yields_one_trivial_plan() {
        let plans = solve("", &ManaPool::new(), &nonspell_ctx());
        assert_eq!(plans.len(), 1);
        assert!(plans[0].assignments.is_empty());
    }

    #[test]
    fn zero_generic_needs_no_mana() {
        let plans = solve("{0}", &ManaPool::new(), &nonspell_ctx());
        assert_eq!(plans.len(), 1);
        assert!(plans[0].assignments.is_empty());
    }

    #[test]
    fn unpayable_simple_cost_returns_empty() {
        let pool = pool_of(&[ManaColor::Red]);
        let plans = solve("{G}", &pool, &nonspell_ctx());
        assert!(plans.is_empty());
        assert!(!can_afford(&parse("{G}"), &pool, 20, None, &nonspell_ctx()));
    }

    // --- Simple costs (greedy fast path) ------------------------------------

    #[test]
    fn simple_cost_pays_colored_first_then_generic() {
        let pool = pool_of(&[ManaColor::Green, ManaColor::Red]);
        let plans = solve("{1}{G}", &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 1);
        let plan = &plans[0];
        assert_eq!(plan.assignments.len(), 2);
        // Green unit must be assigned to the {G} cost index (1).
        let green_assign = plan.assignments.iter().find(|a| a.cost_index == 1).unwrap();
        assert_eq!(pool.pool[green_assign.pool_index].color, ManaColor::Green);
        let gen_assign = plan.assignments.iter().find(|a| a.cost_index == 0).unwrap();
        assert_eq!(pool.pool[gen_assign.pool_index].color, ManaColor::Red);
    }

    #[test]
    fn simple_cost_distinguishes_colorless_from_generic_one() {
        // {C} requires a colorless unit specifically. {1} accepts anything.
        let all_red = pool_of(&[ManaColor::Red]);
        assert!(solve("{C}", &all_red, &nonspell_ctx()).is_empty());
        assert_eq!(solve("{1}", &all_red, &nonspell_ctx()).len(), 1);

        let with_c = pool_of(&[ManaColor::Colorless]);
        assert_eq!(solve("{C}", &with_c, &nonspell_ctx()).len(), 1);
    }

    #[test]
    fn simple_generic_with_any_leftover() {
        // {2} with 2 Mountains and 1 Forest — greedy picks first 2 units;
        // after dedup (no dedup needed since no branching), 1 plan.
        let pool = pool_of(&[ManaColor::Red, ManaColor::Red, ManaColor::Green]);
        let plans = solve("{2}", &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].assignments.len(), 2);
    }

    #[test]
    fn simple_ignores_insufficient_pool() {
        let pool = pool_of(&[ManaColor::Red]);
        assert!(solve("{2}", &pool, &nonspell_ctx()).is_empty());
    }

    // --- Snow ---------------------------------------------------------------

    #[test]
    fn snow_cost_requires_snow_mana() {
        let mut plain = ManaPool::new();
        plain.add(ManaUnit::plain(ManaColor::Red, 0));
        assert!(solve("{S}", &plain, &nonspell_ctx()).is_empty());

        let mut snow = ManaPool::new();
        snow.add(ManaUnit {
            color: ManaColor::Red,
            source: 0,
            restrictions: ManaRestrictions { spend_only_on: None, is_snow: true },
            kept_until_end_of_turn: false,
            kept_until_end_of_combat: false,
        });
        assert_eq!(solve("{S}", &snow, &nonspell_ctx()).len(), 1);
    }

    // --- Hybrid -------------------------------------------------------------

    #[test]
    fn hybrid_enumerates_both_color_choices() {
        let pool = pool_of(&[ManaColor::White, ManaColor::Blue]);
        let plans = solve("{W/U}", &pool, &nonspell_ctx());
        // Two plans: pay with W, or pay with U.
        assert_eq!(plans.len(), 2);
    }

    #[test]
    fn hybrid_with_only_one_color_available_yields_one_plan() {
        let pool = pool_of(&[ManaColor::White]);
        let plans = solve("{W/U}", &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 1);
    }

    #[test]
    fn hybrid_same_color_deduplicates() {
        // {W/W} (hypothetical) — a=b means only one branch, one plan.
        // We don't have such a cost in practice; simulate by composing
        // cost manually.
        let cost = ManaCost {
            components: vec![ManaCostComponent::Hybrid(Color::White, Color::White)],
        };
        let pool = pool_of(&[ManaColor::White, ManaColor::White]);
        let plans = enumerate_payment_plans(&cost, &pool, 20, None, &nonspell_ctx());
        // Two Whites are fungible for a single pip → 1 plan post-dedup.
        assert_eq!(plans.len(), 1);
    }

    // --- Monohybrid ---------------------------------------------------------

    #[test]
    fn monohybrid_has_two_branches() {
        // {2/W}: with enough W for both branches.
        let pool = pool_of(&[ManaColor::White, ManaColor::Red, ManaColor::Green]);
        let plans = solve("{2/W}", &pool, &nonspell_ctx());
        // Branch A (pay 2 generic): pick any 2 of the 3 units.
        //   C(3,2) = 3 raw combos; after class-dedup by (ManaColor, is_snow),
        //   distinct multisets of size 2 are: {W,R}, {W,G}, {R,G} → 3 plans.
        // Branch B (pay 1 W): 1 plan.
        // Total: 4 plans.
        assert_eq!(plans.len(), 4);
    }

    #[test]
    fn monohybrid_insufficient_for_2_generic_falls_to_color() {
        // Only 1 White, no other mana.
        let pool = pool_of(&[ManaColor::White]);
        let plans = solve("{2/W}", &pool, &nonspell_ctx());
        // Branch A needs 2 total generic — can't. Branch B pays 1 W — can.
        assert_eq!(plans.len(), 1);
    }

    // --- Phyrexian ----------------------------------------------------------

    #[test]
    fn phyrexian_colored_with_color_and_without() {
        // {W/P} with 1 White: 2 plans (pay W; pay 2 life).
        let pool = pool_of(&[ManaColor::White]);
        let plans = solve("{W/P}", &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 2);
        assert!(plans.iter().any(|p| !p.phyrexian_life_payments.is_empty()));
        assert!(plans.iter().any(|p| p.phyrexian_life_payments.is_empty()));
    }

    #[test]
    fn phyrexian_colored_with_no_color_only_life() {
        let pool = ManaPool::new();
        let plans = solve("{W/P}", &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].phyrexian_life_payments, vec![0]);
    }

    #[test]
    fn phyrexian_life_is_paid_only_from_life_the_payer_has() {
        // CR 119.4. {1}{B/P}{B/P} with one black and one other mana: both
        // symbols cost 4 life, one costs 2.
        let pool = pool_of(&[ManaColor::Black, ManaColor::Red]);
        let life_paid = |life| {
            let mut paid: Vec<u32> = enumerate_payment_plans(
                &parse("{1}{B/P}{B/P}"), &pool, life, None, &nonspell_ctx(),
            ).iter().map(ManaPaymentPlan::life_paid).collect();
            paid.sort_unstable();
            paid.dedup();
            paid
        };
        assert_eq!(life_paid(4), vec![2, 4]);
        assert_eq!(life_paid(3), vec![2]);
        assert_eq!(life_paid(1), Vec::<u32>::new());
    }

    #[test]
    fn phyrexian_hybrid_three_branches() {
        // {B/R/P} with B, R, and life available: 3 plans.
        let pool = pool_of(&[ManaColor::Black, ManaColor::Red]);
        let plans = solve("{B/R/P}", &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 3);
    }

    // --- X expansion --------------------------------------------------------

    #[test]
    fn x_expansion_makes_it_generic() {
        let pool = pool_of(&[ManaColor::Red, ManaColor::Red, ManaColor::Red]);
        let plans = solve_x("{X}{R}", 2, &pool, &nonspell_ctx());
        // {X}{R} with X=2 → {2}{R}. Simple cost (is_simple after expansion),
        // 3 Rs available — unique greedy plan.
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].assignments.len(), 3);
    }

    #[test]
    fn x_zero_is_legal() {
        let pool = pool_of(&[ManaColor::Red]);
        let plans = solve_x("{X}{R}", 0, &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].assignments.len(), 1);
    }

    // (Removed `x_without_value_panics`: an undefined X in the solver now
    // resolves to 0 per CR 107.3b rather than panicking — see
    // `x_cost_with_no_x_value_treats_x_as_zero`.)

    // --- Restrictions -------------------------------------------------------

    #[test]
    fn only_cast_creature_spells_rejects_instant() {
        let mut pool = ManaPool::new();
        pool.add(ManaUnit {
            color: ManaColor::Red,
            source: 0,
            restrictions: ManaRestrictions {
                spend_only_on: Some(SpendRestriction::OnlyCastCreatureSpells),
                is_snow: false,
            },
            kept_until_end_of_turn: false,
            kept_until_end_of_combat: false,
        });
        // Cast an instant — forbidden.
        assert!(solve("{R}", &pool, &instant_spell_ctx()).is_empty());
        // Cast a creature spell of the color — allowed.
        let ctx = SpendContext::for_spell(TypeLine::CREATURE.into(), ColorSet::red());
        assert_eq!(solve("{R}", &pool, &ctx).len(), 1);
    }

    #[test]
    fn only_activate_abilities_rejects_spells() {
        let mut pool = ManaPool::new();
        pool.add(ManaUnit {
            color: ManaColor::Red,
            source: 0,
            restrictions: ManaRestrictions {
                spend_only_on: Some(SpendRestriction::OnlyActivateAbilities),
                is_snow: false,
            },
            kept_until_end_of_turn: false,
            kept_until_end_of_combat: false,
        });
        assert!(solve("{R}", &pool, &creature_spell_ctx()).is_empty());
        assert_eq!(solve("{R}", &pool, &SpendContext::for_activated_ability()).len(), 1);
    }

    // --- Deduplication ------------------------------------------------------

    #[test]
    fn three_mountains_paying_r_is_one_plan() {
        let pool = pool_of(&[ManaColor::Red, ManaColor::Red, ManaColor::Red]);
        // {W/R} has two branches but W is unavailable; only R branch survives.
        // With 3 interchangeable Rs, the one-R-pay dedups to a single plan.
        let plans = solve("{W/R}", &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 1);
    }

    #[test]
    fn hybrid_dedup_does_not_collapse_distinct_colors() {
        // Two different-color units paying a hybrid cost — each branch is
        // a distinct plan (consumed unit class differs).
        let pool = pool_of(&[ManaColor::White, ManaColor::Blue]);
        let plans = solve("{W/U}", &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 2);
    }

    #[test]
    fn monohybrid_dedup_collapses_same_color_pairs() {
        // {2/W} with 3 Whites:
        //   Branch A (2 generic): all 3 Ws fungible → 1 plan.
        //   Branch B (1 W): 1 plan.
        // Total 2 plans (not C(3,2)=3 from branch A).
        let pool = pool_of(&[ManaColor::White, ManaColor::White, ManaColor::White]);
        let plans = solve("{2/W}", &pool, &nonspell_ctx());
        assert_eq!(plans.len(), 2);
    }

    // --- can_afford --------------------------------------------------------

    #[test]
    fn can_afford_shortcuts_happy_path() {
        let pool = pool_of(&[ManaColor::Red, ManaColor::Red]);
        assert!(can_afford(&parse("{1}{R}"), &pool, 20, None, &nonspell_ctx()));
        assert!(!can_afford(&parse("{R}{R}{R}"), &pool, 20, None, &nonspell_ctx()));
    }

    // --- Complex realistic cost --------------------------------------------

    #[test]
    fn saw_it_coming_mana_cost_pays_with_three_islands() {
        // Saw It Coming (KHM): mana cost {3}{U}. Foretell would be a
        // different cost supplied by the caller; the solver sees only
        // the specific cost for this cast.
        let pool = pool_of(&[
            ManaColor::Blue, ManaColor::Blue, ManaColor::Blue, ManaColor::Blue,
        ]);
        let plans = solve("{3}{U}", &pool, &instant_spell_ctx());
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].assignments.len(), 4);
    }

    #[test]
    fn reaper_king_ish_cost_solves() {
        // {2/W}{2/U}{2/B}{2/R}{2/G} — every component monohybrid.
        // With one of each color + 5 colorless, many branches — we
        // just verify it doesn't explode and yields >= 1 plan.
        let mut pool = ManaPool::new();
        for c in [
            ManaColor::White, ManaColor::Blue, ManaColor::Black,
            ManaColor::Red, ManaColor::Green,
        ] {
            pool.add(ManaUnit::plain(c, 0));
        }
        for _ in 0..5 { pool.add(ManaUnit::plain(ManaColor::Colorless, 0)); }
        let plans = solve("{2/W}{2/U}{2/B}{2/R}{2/G}", &pool, &nonspell_ctx());
        assert!(!plans.is_empty(), "should find at least one plan");
    }

    // --- Every way to pay, once (A1.5lu) -----------------------------------

    /// Biomantic Mastery's cost with nothing but green mana is paid one way.
    /// The room left in the list is what was built on the way there: 12 mana
    /// used to list 166,320 plans, and 48 mana did not fit in memory.
    #[test]
    fn a_plan_is_not_built_again_for_each_unit_alike() {
        let list = |green: usize, blue: usize| {
            let mut mana = vec![ManaColor::Green; green];
            mana.extend(vec![ManaColor::Blue; blue]);
            solve("{4}{G/U}{G/U}{G/U}", &pool_of(&mana), &creature_spell_ctx())
        };
        let twelve = list(12, 0);
        assert_eq!(twelve.len(), 1);
        assert!(twelve.capacity() < 100, "room for {} plans", twelve.capacity());
        assert_eq!(list(48, 0), twelve);
        // Each hybrid symbol green or blue, and none to four of the rest green.
        assert_eq!(list(24, 24).len(), 2 * 2 * 2 * 5);
    }

    /// The plans by the long way, for [`payment_plans_are_every_way_to_pay_once`]:
    /// every unit for every symbol in pool order, and then of the plans that
    /// give each symbol the same kinds of mana the first.
    fn every_way_to_pay(
        cost: &ManaCost, pool: &ManaPool, life: u32, ctx: &SpendContext,
    ) -> Vec<ManaPaymentPlan> {
        type Generic = Vec<(usize, u32)>;
        struct Way<'a> { cost: &'a ManaCost, pool: &'a ManaPool, ctx: &'a SpendContext, out: Vec<ManaPaymentPlan> }
        impl Way<'_> {
            fn units(&self, plan: &ManaPaymentPlan, fits: impl Fn(&ManaUnit) -> bool) -> Vec<usize> {
                (0..self.pool.len())
                    .filter(|&i| unit_is_spendable(&self.pool.pool[i], self.ctx) && fits(&self.pool.pool[i]))
                    .filter(|&i| plan.assignments.iter().all(|a| a.pool_index != i))
                    .collect()
            }
            fn symbol(&mut self, at: usize, plan: &ManaPaymentPlan, generic: &Generic) {
                let Some(&symbol) = self.cost.components.get(at) else {
                    return self.generic(plan, generic, 0);
                };
                let (mut one_of, mut any, mut life) = (Vec::new(), None, false);
                let mut snow = false;
                match symbol {
                    ManaCostComponent::Generic(n) => any = Some(n),
                    ManaCostComponent::Colored(c) => one_of.push(c.to_mana()),
                    ManaCostComponent::Colorless => one_of.push(ManaColor::Colorless),
                    ManaCostComponent::Hybrid(a, b) => one_of.extend([a.to_mana(), b.to_mana()]),
                    ManaCostComponent::PhyrexianColored(c) => { one_of.push(c.to_mana()); life = true; }
                    ManaCostComponent::PhyrexianHybrid(a, b) => {
                        one_of.extend([a.to_mana(), b.to_mana()]); life = true;
                    }
                    ManaCostComponent::MonoHybrid(c) => { any = Some(2); one_of.push(c.to_mana()); }
                    ManaCostComponent::Snow => snow = true,
                    ManaCostComponent::X => unreachable!("no cost here has an X"),
                }
                if let Some(n) = any {
                    self.symbol(at + 1, plan, &[generic.clone(), vec![(at, n)]].concat());
                }
                let mut choices: Vec<usize> = one_of.iter()
                    .flat_map(|&c| self.units(plan, |u| u.color == c)).collect();
                if snow { choices = self.units(plan, |u| u.restrictions.is_snow); }
                for pool_index in choices {
                    let mut plan = plan.clone();
                    plan.assignments.push(ManaAssignment { pool_index, cost_index: at });
                    self.symbol(at + 1, &plan, generic);
                }
                if life {
                    let mut plan = plan.clone();
                    plan.phyrexian_life_payments.push(at);
                    self.symbol(at + 1, &plan, generic);
                }
            }
            fn generic(&mut self, plan: &ManaPaymentPlan, generic: &Generic, from: usize) {
                let Some(next) = generic.iter().position(|g| g.1 > 0) else {
                    return self.out.push(plan.clone());
                };
                for pool_index in self.units(plan, |_| true).into_iter().filter(|&i| i >= from) {
                    let (mut plan, mut left) = (plan.clone(), generic.clone());
                    plan.assignments.push(ManaAssignment { pool_index, cost_index: left[next].0 });
                    left[next].1 -= 1;
                    self.generic(&plan, &left, if left[next].1 > 0 { pool_index + 1 } else { 0 });
                }
            }
        }
        let mut way = Way { cost, pool, ctx, out: Vec::new() };
        way.symbol(0, &ManaPaymentPlan::empty(), &Vec::new());
        let mut seen = std::collections::BTreeSet::new();
        way.out.retain(|plan| {
            let mut given: Vec<_> = plan.assignments.iter().map(|a| {
                let unit = &pool.pool[a.pool_index];
                (a.cost_index, unit.color, unit.restrictions.is_snow)
            }).collect();
            given.sort();
            plan.life_paid() <= life && seen.insert((given, plan.phyrexian_life_payments.clone()))
        });
        way.out
    }

    /// The same plans in the same order, down to the unit of the pool, for
    /// every pool of up to four units out of six that differ in what they pay.
    #[test]
    fn payment_plans_are_every_way_to_pay_once() {
        let snow = |color| {
            let mut unit = ManaUnit::plain(color, 1);
            unit.restrictions.is_snow = true;
            unit
        };
        let only = |on| {
            let mut unit = ManaUnit::plain(ManaColor::Green, 2);
            unit.restrictions.spend_only_on = Some(on);
            unit
        };
        let units = [
            ManaUnit::plain(ManaColor::Green, 0), ManaUnit::plain(ManaColor::Blue, 0),
            ManaUnit::plain(ManaColor::Colorless, 0), snow(ManaColor::Green),
            only(SpendRestriction::OnlyCastCreatureSpells), only(SpendRestriction::OnlyActivateAbilities),
        ];
        let costs = [
            "{G/U}", "{1}{G/U}", "{2}{G/U}{G/U}", "{G/U}{1}{G}", "{G/P}", "{1}{G/P}{U/P}", "{G/U/P}{G}",
            "{2/G}", "{2/G}{2/U}", "{1}{2/G}{G/U}", "{S}{G/U}{1}", "{C}{G/U}{G/P}", "{0}{G/U}",
        ].map(parse);
        let mut pools = vec![ManaPool::new()];
        for length in 0..4 {
            for pool in pools.clone().into_iter().filter(|p| p.len() == length) {
                pools.extend(units.iter().map(|unit| {
                    let mut pool = pool.clone();
                    pool.add(unit.clone());
                    pool
                }));
            }
        }
        assert_eq!(pools.len(), 1 + 6 + 36 + 216 + 1296);
        let mut listed = 0;
        for cost in &costs {
            for pool in &pools {
                for life in [0, 3, 20] {
                    let plans = enumerate_payment_plans(cost, pool, life, None, &creature_spell_ctx());
                    assert_eq!(plans, every_way_to_pay(cost, pool, life, &creature_spell_ctx()),
                        "{cost} from {pool:?} with {life} life");
                    listed += plans.len();
                }
            }
        }
        assert!(listed > 50_000, "only {listed} plans were compared");
    }

    /// Any units of the pool, with any number of symbols paid with life, are
    /// a payment exactly when some way to pay spends units like them. The
    /// symbols a plan puts them down to don't matter.
    #[test]
    fn a_payment_is_legal_when_some_way_to_pay_spends_the_like() {
        let snow = |color| {
            let mut unit = ManaUnit::plain(color, 1);
            unit.restrictions.is_snow = true;
            unit
        };
        let only = |on| {
            let mut unit = ManaUnit::plain(ManaColor::Green, 2);
            unit.restrictions.spend_only_on = Some(on);
            unit
        };
        let units = [
            ManaUnit::plain(ManaColor::Green, 0), ManaUnit::plain(ManaColor::Blue, 0),
            ManaUnit::plain(ManaColor::Colorless, 0), snow(ManaColor::Green),
            only(SpendRestriction::OnlyCastCreatureSpells), only(SpendRestriction::OnlyActivateAbilities),
        ];
        let costs = [
            "{0}", "{2}{G}", "{1}{G/U}", "{G/U}{1}{G}", "{1}{G/P}{U/P}", "{G/U/P}{G}",
            "{2/G}{U}", "{1}{2/G}", "{S}{G/U}", "{S}{1}{G}", "{C}{G/U}{G/P}",
        ].map(parse);
        let mut pools = vec![ManaPool::new()];
        for length in 0..3 {
            for pool in pools.clone().into_iter().filter(|p| p.len() == length) {
                pools.extend(units.iter().map(|unit| {
                    let mut pool = pool.clone();
                    pool.add(unit.clone());
                    pool
                }));
            }
        }
        let ctx = creature_spell_ctx();
        let (mut legal, mut asked) = (0, 0);
        for cost in &costs {
            for pool in &pools {
                for life in [0, 3, 20] {
                    let like = |spent: &[usize]| {
                        let mut like: Vec<_> = spent.iter()
                            .map(|&i| (pool.pool[i].color, pool.pool[i].restrictions.is_snow)).collect();
                        like.sort();
                        like
                    };
                    let ways: std::collections::BTreeSet<_> = every_way_to_pay(cost, pool, life, &ctx).iter()
                        .map(|plan| {
                            let spent: Vec<usize> = plan.assignments.iter().map(|a| a.pool_index).collect();
                            (like(&spent), plan.phyrexian_life_payments.len())
                        }).collect();
                    for some in 0..1usize << pool.len() {
                        let spent: Vec<usize> = (0..pool.len()).filter(|i| some >> i & 1 == 1).collect();
                        for with_life in 0..=2 {
                            // Every symbol number is wrong, and nobody minds.
                            let plan = ManaPaymentPlan {
                                assignments: spent.iter().rev()
                                    .map(|&pool_index| ManaAssignment { pool_index, cost_index: 99 }).collect(),
                                phyrexian_life_payments: vec![99; with_life],
                                ..ManaPaymentPlan::empty()
                            };
                            let wanted = spent.iter().all(|&i| unit_is_spendable(&pool.pool[i], &ctx))
                                && ways.contains(&(like(&spent), with_life));
                            let got = check_payment(cost, pool, &plan, &[], life, &ctx);
                            assert_eq!(got.is_ok(), wanted,
                                "{cost} by {spent:?} of {pool:?}, {with_life} symbols of {life} life: {got:?}");
                            legal += usize::from(wanted);
                            asked += 1;
                        }
                    }
                }
            }
        }
        assert!(legal > 3_000 && asked > 100_000, "only {legal} legal payments of {asked}");
    }

    /// Creatures tapped for a color pay a symbol of it and nothing else;
    /// what is tapped or exiled for generic mana pays no symbol. No unit is
    /// spent twice, or from outside the pool.
    #[test]
    fn what_is_tapped_pays_only_what_it_is_tapped_for() {
        use ConvokePayment::{Color as For, Generic as Any};
        let mut pool = ManaPool::new();
        pool.add(ManaUnit::plain(ManaColor::Green, 0));
        let green = For(ManaColor::Green);
        let pays = |cost: &str, units: &[usize], taps: &[ConvokePayment]| {
            let plan = ManaPaymentPlan {
                assignments: units.iter().map(|&pool_index| ManaAssignment { pool_index, cost_index: 0 }).collect(),
                ..ManaPaymentPlan::empty()
            };
            check_payment(&parse(cost), &pool, &plan, taps, 20, &creature_spell_ctx())
        };
        let not_the_total = Err("the payment isn't the total cost");
        for (cost, units, taps, wanted) in [
            ("{G}{G}", &[0][..], &[green][..], Ok(())),
            ("{1}{G}", &[0], &[green], Ok(())), // the mana pays the {1}
            ("{1}{G}", &[0], &[Any], Ok(())),
            ("{2}", &[0], &[green], not_the_total), // tapped for green, not for {1}
            ("{G}{G}", &[0], &[Any], not_the_total),
            ("{2/G}", &[], &[green], Ok(())),
            ("{2/G}", &[], &[Any, Any], Ok(())),
            ("{G/U}", &[], &[For(ManaColor::Blue)], Ok(())),
            ("{G/U}", &[], &[For(ManaColor::Red)], not_the_total),
            ("{1}", &[0], &[Any], not_the_total), // too much
            ("{2}", &[0], &[], not_the_total),    // too little
            ("{2}", &[0, 0], &[], Err("it spends the same mana twice")),
            ("{2}", &[0, 1], &[], Err("it spends mana that isn't in the pool")),
        ] {
            assert_eq!(pays(cost, units, taps), wanted, "{cost} by {units:?} and {taps:?}");
        }
    }
}
