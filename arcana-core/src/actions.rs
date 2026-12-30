// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The [`Action`] enum — every decision a player can make, expressed as
//! data.
//!
//! Addendum Listing 6 / Phase 1 Task #8. Depends on tasks 1–5.
//!
//! This is the **single interface** between the engine and any agent
//! (human, bot, RL policy, tree search). The engine yields an
//! [`EngineYield::PendingDecision`](crate::engine::EngineYield) that
//! advertises the legal actions in the current state; the agent chooses
//! one; the engine applies it via [`crate::engine::step`] and yields the
//! next decision point.
//!
//! Every `Action` is **batch-flat**: a full spell cast, including target
//! selection, mode choices, X value, mana payment plan, and alternative
//! costs, is one `Action::CastSpell { .. }`. The engine does not ask for
//! pieces one-by-one. This matches [addendum Section 6.2 "action
//! flattening"] — enumerating the full Cartesian product of sub-choices
//! keeps the agent interface pure function-of-state.
//!
//! `Action` derives `Hash, PartialEq, Eq` so MCTS transposition tables and
//! action deduplication work out of the box. Every sub-type (targets,
//! modes, mana plan, additional costs, choice kinds) does likewise —
//! equality is structural, not reference-based.
//!
//! [addendum Section 6.2 "action flattening"]: arcana-ai/src/action_flattening.rs

use serde::{Deserialize, Serialize};

use crate::combat::{AttackerDeclaration, BlockerDeclaration, DamageAssignment};
use crate::objects::ObjectId;

/// Alternative or cost-modifying cast path for [`Action::CastSpell`].
///
/// Per CR 601.2f, a spell can use at most one alternative cost — that
/// constraint is expressed at the type level by the single-slot
/// `Option`-style shape of this enum on the action. Additional costs
/// (kicker, buyback, emerge's sacrifice) are orthogonal and live in
/// [`Action::CastSpell::additional_costs`].
///
/// Variants are expected to grow as keyword-style alt-cost mechanics
/// land (foretell, adventure, madness, spectacle, …). Keep this a
/// marker enum — look up the *live* cost via
/// [`crate::state::GameState::effective_keywords`] at cast time so
/// cost reductions and Snapcaster-style temporary grants work.
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum CastModifier {
    /// The default — pay the printed mana cost from the normal cast
    /// zone (hand for spells, etc.). No zone override, no
    /// exile-on-leave.
    #[default]
    None,
    /// CR 702.33 — cast from the graveyard for the flashback cost.
    /// The stack entry is flagged so that leaving the stack (resolve /
    /// counter / fizzle) routes to exile rather than the owner's
    /// graveyard.
    Flashback,
    /// CR 702.34 — cast from exile via madness. The card entered
    /// exile via the madness discard-replacement and carries
    /// `madness_pending=true` on its [`crate::objects::GameObject`].
    /// Unlike flashback, madness-cast spells leave the stack to
    /// their *normal* destination (graveyard for non-permanents,
    /// battlefield for permanents) — the madness exile was a
    /// stepping-stone zone, not the post-resolution zone.
    Madness,
    /// CR 715 — cast the Adventure half of an adventurer card from
    /// hand. Dispatches on the card's
    /// [`crate::registry::AlternateFace::Adventure`] face: the mana
    /// cost, name, type line, and spell ability all come from the
    /// face rather than the main (creature) characteristics. On
    /// resolution or counter the card goes to exile with
    /// [`crate::objects::GameObject::adventure_exile_pending`] set,
    /// enabling the subsequent creature cast.
    Adventure,
    /// CR 715 — cast the creature half of an adventurer card from
    /// adventure-exile. Source must be in exile with
    /// `adventure_exile_pending=true` and belong to the caster. Mana
    /// cost and spell shape are the normal (main-face) characteristics —
    /// this modifier is purely a zone override, analogous to
    /// [`Self::Madness`]. On resolution the creature enters the
    /// battlefield; the re-id on the zone change drops the flag so
    /// the battlefield object is a clean creature.
    AdventureCreature,
    /// Cast a card from exile that an effect lets its owner play
    /// ([`crate::objects::GameObject::play_from_exile`]). Mana cost
    /// and spell shape are the card's normal characteristics — a pure
    /// zone override exactly like [`Self::AdventureCreature`]: the spell
    /// leaves the stack to its normal destination, and the re-id on the
    /// zone change drops the leave to play it. A land there is played with
    /// [`Action::PlayLand`].
    ImpulsePlay,
    /// CR 712.4 — cast the back face of a modal double-faced card
    /// (MDFC) from hand. Both faces are first-class; this modifier
    /// is how the caster elects the back face. Dispatches on the
    /// card's [`crate::registry::AlternateFace::Mdfc`] face: its
    /// mana cost, name, type line, and spell ability. Unlike
    /// Adventure, there's no exile routing — a back-face creature
    /// resolves to the battlefield as that creature; a back-face
    /// instant/sorcery resolves its effect and goes to the owner's
    /// graveyard. Back faces that are *lands* are played via
    /// [`Action::PlayLand::mdfc_back`] instead of this cast path.
    MdfcBack,
    /// CR 711 — cast the right half of a split card. Mirrors
    /// [`Self::MdfcBack`] structurally: swap to the alternate
    /// face's cost / type / spell ability, resolve to graveyard.
    /// Split halves are always instants or sorceries — there is no
    /// permanent or land variant — so the post-resolution path is
    /// always "go to owner's graveyard" via the normal non-permanent
    /// spell finalize.
    SplitRight,
    /// CR 601.3e — cast a NONLAND spell from the top of the caster's
    /// library ("you may play the top card of your library" — Future
    /// Sight). Source must be the top card of the caster's library; a
    /// pure zone override (normal cost, normal post-resolution
    /// destination) analogous to [`Self::ImpulsePlay`]. Playing the top
    /// card when it's a LAND goes through `Action::PlayLand`, not this
    /// modifier (Oracle of Mul Daya's land half).
    TopOfLibrary,
    /// CR 118.9 — cast "without paying its mana cost". Offered through
    /// [`ChoiceKind::CastWithoutPaying`] for its named exiled card during
    /// resolution, or in an ordinary window under a card definition's
    /// explicit main-face permission from hand. The mana cost is replaced by
    /// nothing, so `{X}` is 0 (CR 107.3b) and no other alternative cost
    /// can apply; additional costs (kicker) and cost increases are still
    /// paid, from `mana_payment`. Only the resolution-time permission
    /// ignores card-type timing (CR 608.2g); casting restrictions still apply. The spell leaves the stack to
    /// its normal destination, by `face`: an Adventure cast this way goes on
    /// an adventure like any other (CR 715.4).
    WithoutPayingManaCost {
        /// Which face is cast: the owner may cast any face a card has
        /// (CR 709.3, 711.3, 712.11, 715.3).
        face: CastFace,
    },
    /// CR 608.2g — cast an exiled card at its normal costs during the
    /// resolution of an effect that says "you may cast that card" (Chandra,
    /// Torch of Defiance). Offered only through
    /// [`ChoiceKind::CastDuringResolution`] for its named card, to the
    /// player that effect names; nothing else permits it, so a card left
    /// uncast is not castable later. The mana cost is paid, with X chosen
    /// and kicker offered, from `mana_payment`. Card-type timing doesn't
    /// apply; casting restrictions do. The spell leaves the stack to its
    /// normal destination, by `face`.
    DuringResolution {
        /// Which face is cast (CR 709.3).
        face: CastFace,
    },
}

/// Which face of a card a cast casts (CR 709): the main face, the right
/// half of a split card (CR 711), an Adventure (CR 715), or the back face
/// of a modal double-faced card (CR 712).
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum CastFace {
    #[default]
    Main,
    SplitRight,
    Adventure,
    MdfcBack,
}

impl CastModifier {
    /// The face this cast casts, whether paid for or free: the alternate
    /// face for an Adventure, a modal double-faced back or a split right
    /// half; the main face for every other modifier.
    pub fn face(self) -> CastFace {
        match self {
            CastModifier::Adventure => CastFace::Adventure,
            CastModifier::MdfcBack => CastFace::MdfcBack,
            CastModifier::SplitRight => CastFace::SplitRight,
            CastModifier::WithoutPayingManaCost { face }
            | CastModifier::DuringResolution { face } => face,
            CastModifier::None | CastModifier::Flashback | CastModifier::Madness
            | CastModifier::AdventureCreature | CastModifier::ImpulsePlay
            | CastModifier::TopOfLibrary => CastFace::Main,
        }
    }
}

/// Bundle of *cost-reduction* choices (CR 601.2f category: "cost
/// reductions") carried on every [`Action::CastSpell`]. Distinct
/// from:
/// * [`CastModifier`] — *alternative* costs (flashback, foretell).
///   At most one applies (CR 601.2f).
/// * `additional_costs` — *additional* costs (kicker extra cost,
///   sacrifice, discard). Orthogonal to both.
///
/// Cost reductions compose. Delve and convoke on the same spell is
/// legal (rules-wise, even though no printed card has both), and
/// improvise joins as another sibling field when it lands. Grouping
/// them here keeps validation in one place and keeps the
/// [`Action::CastSpell`] field list from sprawling.
///
/// Every field is `Option`-wrapped: `None` = the keyword is absent
/// from this cast; `Some(vec![])` = keyword present, chose to use
/// zero. The distinction catches "agent passes data for a keyword
/// the card doesn't have" as invalid at the type level.
#[derive(Clone, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostReductions {
    /// Cards to exile from the caster's graveyard as delve payment
    /// (CR 702.66). Each exile satisfies `{1}` generic.
    pub delve_exiles: Option<Vec<ObjectId>>,
    /// Creatures to tap for convoke (CR 702.51). Each assignment
    /// names the creature and which pip it pays for. `None` = card
    /// has no convoke; `Some(vec![])` = has convoke, chose none.
    pub convoke_taps: Option<Vec<ConvokeAssignment>>,
    /// Artifacts to tap for improvise (CR 702.127). Each tapped
    /// artifact satisfies `{1}` generic. No assignment needed (all
    /// pay generic only; improvise can never pay colored pips).
    /// `None` = card has no improvise; `Some(vec![])` = has
    /// improvise, chose none.
    pub improvise_taps: Option<Vec<ObjectId>>,
}

/// One creature's contribution to a convoke payment (CR 702.51b).
/// The agent must make both choices explicitly: *which* creature to
/// tap, and *which pip* that tap pays for. A multicolored creature
/// can offer more than one color; the agent picks one per cast.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvokeAssignment {
    pub creature: ObjectId,
    pub payment: ConvokePayment,
}

/// What pip a convoke-tapped creature covers.
///
/// Per CR 702.51b, each tapped creature pays either `{1}` generic or
/// one mana of any of its colors. Colorless creatures pay generic
/// only; multicolored creatures can pay any of their colors.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConvokePayment {
    /// This creature's tap satisfies one `{1}` generic pip.
    Generic,
    /// This creature's tap satisfies one colored pip of this color.
    /// Only legal if the creature has this color.
    Color(crate::types::ManaColor),
}
use crate::priority::SpecialAction;
use crate::stack::ModeChoice;
use crate::targets::TargetSelection;
use crate::types::*;

// =============================================================================
// Action
// =============================================================================

/// Every player decision the engine accepts. Agents produce `Action`s;
/// the engine consumes them.
///
/// Variants are grouped by decision context (priority window, combat
/// declaration, resolution choice, special-action window). [`Action::kind`]
/// gives the coarse category.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    // === Priority window ===================================================
    /// Pass priority. When both players pass in succession with an empty
    /// stack, the phase/step advances; with a non-empty stack, the top
    /// object resolves.
    PassPriority,

    /// Cast a spell. Carries every decision the spell requires — targets,
    /// mode choices, X value, mana payment, and alternative/additional
    /// costs — so the engine can apply the cast in a single step.
    CastSpell {
        /// Object id of the card being cast. Usually in hand, but can be
        /// any zone with the appropriate alternative cost (flashback,
        /// foretell, adventure).
        object_id: ObjectId,
        targets: TargetSelection,
        /// One entry per modal clause; empty for non-modal spells.
        modes: Vec<ModeChoice>,
        mana_payment: ManaPaymentPlan,
        additional_costs: Vec<AdditionalCostPayment>,
        /// Chosen value for `{X}` when the spell has one; `None` otherwise.
        x_value: Option<u32>,
        /// Alternative or cost-modifying cast path ([`CastModifier`]).
        /// Default [`CastModifier::None`] means paying the card's
        /// printed mana cost from the usual zone (hand). Other variants
        /// pay a different cost and may change zone restrictions or
        /// post-resolution routing (e.g. flashback → exile-on-leave).
        cast_modifier: CastModifier,
        /// Cost-reduction keyword choices (delve exiles today; convoke
        /// taps and improvise artifact-taps on the roadmap). See
        /// [`CostReductions`] for the compositional rules.
        cost_reductions: CostReductions,
    },

    /// Activate an ability on `source`. `ability_index` is the 0-based
    /// position in the card's activated-ability list.
    ActivateAbility {
        source: ObjectId,
        ability_index: usize,
        targets: TargetSelection,
        mana_payment: ManaPaymentPlan,
        additional_costs: Vec<AdditionalCostPayment>,
    },

    /// Play a land. Legal only during the active player's main phase with
    /// the stack empty, and only if `land_plays_remaining > 0`. For
    /// MDFC cards whose back face is a land (CR 712.4), set
    /// `mdfc_back = true` to play the back face — the engine swaps
    /// the object's characteristics to the back face before moving
    /// it to the battlefield. For non-MDFC lands and front-face
    /// plays, `mdfc_back = false`.
    PlayLand {
        object_id: ObjectId,
        #[serde(default)]
        mdfc_back: bool,
    },

    // === Combat declarations ==============================================
    /// Declare attackers — batch action containing every attacker and its
    /// chosen defender. The empty list is legal (no attacks this combat).
    DeclareAttackers { attackers: Vec<AttackerDeclaration> },

    /// Declare blockers — every blocker-to-attacker pairing. Empty list is
    /// legal (no blocks).
    DeclareBlockers { blockers: Vec<BlockerDeclaration> },

    /// CR 510.1c — per-attacker damage **distribution** in the combat-
    /// damage sub-step. One [`DamageAssignment`] per multi-blocked
    /// attacker dealing damage this pass. The engine validates each via
    /// [`crate::state::GameState::is_legal_damage_assignment`]; an
    /// invalid submission leaves the pending state in place so the
    /// agent can retry. On acceptance, the damage pass runs and combat
    /// advances.
    AssignCombatDamage { distributions: Vec<DamageAssignment> },

    // === Resolution / in-engine choices ===================================
    /// A choice made during spell/ability resolution (chosen target,
    /// chosen color, distribute-damage amounts, etc.). Contextualized by
    /// the [`DecisionContext`] the engine yielded alongside.
    MakeChoice(ChoiceAction),

    /// Reply to a pending [`PendingChoice`] pushed by a resolving
    /// effect. The `id` must match
    /// [`crate::state::GameState::pending_choice`]'s id — a mismatch
    /// is a hard error (stale reply from the session/UI layer after
    /// the choice it was answering has already resolved).
    SubmitResolutionChoice {
        id: u64,
        response: ChoiceResponse,
    },

    // === Special-action windows ===========================================
    /// Keep the current opening hand, for good.
    MulliganKeep,

    /// Declare a mulligan. Nothing moves until every player still choosing
    /// has declared; then those who declared one take it together (CR 103.5).
    /// Under the London mulligan each shuffles their hand back, draws 7, and
    /// puts the cards owed on the bottom via [`Action::BottomCards`].
    MulliganAgain,

    /// London mulligan: put this ordered list of cards on the bottom of
    /// the player's library, no card twice. Length must equal the number of
    /// owed bottoms ([`crate::state::GameState::counted_mulligans`]).
    BottomCards(Vec<ObjectId>),

    /// Concede. Legal at any time a player has priority.
    Concede,
}

impl Action {
    /// Coarse category — useful for log filtering, policy masking, and
    /// decoupling the AI flattener from per-variant knowledge.
    pub fn kind(&self) -> ActionKind {
        use Action::*;
        match self {
            PassPriority => ActionKind::Priority,
            CastSpell { .. } => ActionKind::Cast,
            ActivateAbility { .. } => ActionKind::Activate,
            PlayLand { .. } => ActionKind::PlayLand,
            DeclareAttackers { .. } | DeclareBlockers { .. }
            | AssignCombatDamage { .. } => {
                ActionKind::Combat
            }
            MakeChoice(_) | SubmitResolutionChoice { .. } => ActionKind::ResolutionChoice,
            MulliganKeep | MulliganAgain | BottomCards(_) | Concede => ActionKind::Special,
        }
    }

    pub fn is_pass(&self) -> bool {
        matches!(self, Action::PassPriority)
    }
    pub fn is_concede(&self) -> bool {
        matches!(self, Action::Concede)
    }
    pub fn is_cast(&self) -> bool {
        matches!(self, Action::CastSpell { .. })
    }
    pub fn is_combat(&self) -> bool {
        self.kind() == ActionKind::Combat
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActionKind {
    Priority,
    Cast,
    Activate,
    PlayLand,
    Combat,
    ResolutionChoice,
    Special,
}

// =============================================================================
// ManaPaymentPlan
// =============================================================================

/// A concrete plan for paying a mana cost. Output of the payment solver
/// (addendum Section 8, Task #12).
///
/// The plan is **one enumerated possibility** among all ways the cost
/// could be paid. The solver may produce several functionally-equivalent
/// plans (e.g. two Mountains can pay a single `{R}` in two orderings);
/// deduplication is the solver's responsibility before presenting plans
/// as distinct actions.
#[derive(Clone, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManaPaymentPlan {
    /// Which mana units in the pool pay which cost components.
    pub assignments: Vec<ManaAssignment>,
    /// Convoke: tap these creatures as proxies for generic mana.
    pub convoke_creatures: Vec<ObjectId>,
    /// Delve: exile these cards from graveyard as proxies for generic mana.
    pub delve_cards: Vec<ObjectId>,
    /// Phyrexian: the cost-component indices paid by paying 2 life instead.
    pub phyrexian_life_payments: Vec<usize>,
}

impl ManaPaymentPlan {
    /// The life this plan pays: 2 for each Phyrexian symbol paid with life
    /// (CR 107.4f).
    pub fn life_paid(&self) -> u32 {
        2 * self.phyrexian_life_payments.len() as u32
    }

    /// The empty plan — paying zero mana.
    pub fn empty() -> Self {
        Self::default()
    }
}

/// A single mana unit assigned to a single cost component.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManaAssignment {
    pub pool_index: usize, // index into ManaPool.pool
    pub cost_index: usize, // index into ManaCost.components
}

// =============================================================================
// AdditionalCostPayment
// =============================================================================

/// Costs beyond mana that casting a spell or activating an ability may
/// require (sacrifice, pay-life, reveal, etc.).
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdditionalCostPayment {
    Sacrifice(ObjectId),
    Discard(ObjectId),
    /// Delve's exile is in the mana plan; this is for cost-text exile like
    /// "exile N cards from your graveyard" in non-delve contexts.
    ExileFromGraveyard(Vec<ObjectId>),
    PayLife(u32),
    /// Convoke's tap targets. Redundant with [`ManaPaymentPlan::convoke_creatures`]
    /// but kept separate for costs that require tapping without mana.
    TapCreatures(Vec<ObjectId>),
    RemoveCounters {
        source: ObjectId,
        kind: CounterKind,
        count: u32,
    },
    /// Planeswalker plus-loyalty costs (CR 606.2). Mirror of
    /// [`Self::RemoveCounters`]; the activation places `count`
    /// counters of `kind` on `source`. Routed through
    /// [`crate::state::GameState::place_counters`] so Doubling
    /// Season et al. compose for `+1` activations.
    AddCounters {
        source: ObjectId,
        kind: CounterKind,
        count: u32,
    },
    RevealCard(ObjectId),
    /// Generic-{X} on an ACTIVATED ability (CR 107.3). Zero-payment
    /// marker carrying the X the activator chose — the X mana itself is
    /// already in `mana_payment` (the cost was `with_x_expanded(x)` at
    /// enumeration). Apply surfaces this as the activation stack entry's
    /// `x_value` so the effect reads `ActivationContext::x_value`. The
    /// mana analog of the −X loyalty path (which rides a Loyalty
    /// `RemoveCounters`).
    ActivationX(u32),
    /// CR 702.32 — Kicker. Zero-payload marker that the caster elected
    /// the kicked cost. The kicker mana cost is looked up via
    /// [`crate::effects::KeywordAbility::Kicker`] and added to the
    /// printed mana cost at enumeration time, so the submitted
    /// `mana_payment` already covers both the printed and kicker
    /// portions. Presence of this variant on a cast's
    /// `additional_costs` flips `StackEntry::kicked`, which resolution-
    /// time effect fns inspect to branch on the kicked/unkicked
    /// riders.
    Kicker,
}

// =============================================================================
// ChoiceAction
// =============================================================================

// =============================================================================
// PendingChoice — a mid-resolution choice the engine is waiting on
// =============================================================================

/// A mid-resolution choice the engine has pushed onto
/// [`crate::state::GameState::pending_choice`]. The engine yields an
/// [`crate::engine::EngineYield::PendingDecision`] with
/// [`DecisionContext::ResolutionChoice`] carrying the `kind`; the agent
/// answers with [`Action::SubmitResolutionChoice`].
///
/// The `id` is a monotonic token; the submitted action must carry the
/// same id or the engine rejects the response (CR-independent guard
/// against stale replies after undo / session replay).
///
/// Single-slot (Phase 2-A): only one `pending_choice` exists at a time.
/// Multi-target effects that want per-target choices decompose into
/// sequential single-choice submissions.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingChoice {
    pub id: u64,
    pub choosing_player: PlayerId,
    pub context: ChoiceContext,
    pub kind: ChoiceKind,
}

/// Where the choice is happening. Discriminates agent-facing rendering
/// and dispatcher logic (stack-resolution vs SBA-time vs other).
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChoiceContext {
    /// Mid-resolution of a specific stack entry (Scry, Tutor, Ward
    /// during a spell, etc.).
    ResolvingStack(ObjectId),
    /// State-based-action time choice (Legend rule tiebreak).
    Sba,
    /// CR 103.4 Vancouver — post-keep scry 1 fired after a player
    /// kept a mulligan'd hand. Lives outside any stack resolution,
    /// so the dispatcher handles the OrderCards answer by advancing
    /// the mulligan phase rather than resuming a stack entry.
    MulliganScry { player: PlayerId },
    /// A decision made as a permanent enters, before it moves: an
    /// optional life payment (A1.5bj), the reveal of a card from hand, or a
    /// color.
    EnteringBattlefield { object_id: ObjectId },
    /// Some other engine-driven prompt that doesn't fit the above.
    Other,
}

/// What kind of choice is being asked. Each variant pairs with a
/// specific [`ChoiceAction`] shape the agent must submit.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChoiceKind {
    /// Put each of `cards` into one of `allowed` zones (Scry, Surveil,
    /// Fateseal). Answer: [`ChoiceAction::OrderCardsWithDestinations`].
    OrderCards {
        cards: Vec<ObjectId>,
        allowed: Vec<CardDestination>,
    },
    /// Pick between `min` and `max` (inclusive) cards from `candidates`
    /// (Tutor, Sacrifice, Discard, Legend rule). Answer:
    /// [`ChoiceAction::ChooseOrdered`] with indices into `candidates`.
    PickCards {
        candidates: Vec<ObjectId>,
        min: u32,
        max: u32,
    },
    /// Distribute `total` counters of `kind` among `among`. Answer:
    /// [`ChoiceAction::Distribute`].
    DistributeCounters {
        among: Vec<ObjectId>,
        total: u32,
        kind: CounterKind,
    },
    /// Distribute `total` damage among `among`, each assigned at least
    /// `min_per_target` (CR 510.1c trample/Lightning Helix-style). Answer:
    /// [`ChoiceAction::Distribute`].
    DistributeDamage {
        among: Vec<ObjectId>,
        total: u32,
        min_per_target: u32,
    },
    /// Pay the cost or decline. Ward's pay-or-counter fits here.
    /// Answer: [`ChoiceAction::ChooseYesNo`] (`true` = pay).
    PayOrDecline {
        cost: crate::mana::ManaCost,
        on_decline: DeclineConsequence,
    },
    /// "You may pay X. If you do, Y. (Otherwise, Z.)" — generic
    /// optional-cost gate from [`crate::effects::Effect::OptionalPayment`].
    /// Distinct from [`ChoiceKind::PayOrDecline`] because the cost
    /// shape is richer (mana OR life OR other) and the dispatcher
    /// branches on a follow-up effect rather than a [`DeclineConsequence`].
    /// Answer: [`ChoiceResponse::OptionalCost`] (`true` = pay).
    OptionalCost {
        cost: OptionalPaymentKind,
    },
    /// Binary yes/no prompt (e.g. "may cast for free — yes/no").
    /// Answer: [`ChoiceAction::ChooseYesNo`].
    YesNo {
        prompt: SmallString,
    },
    /// Pick a player from `candidates`. Answer:
    /// [`ChoiceAction::ChoosePlayer`].
    PickPlayer {
        candidates: Vec<PlayerId>,
    },
    /// Pick targets for a triggered ability going on the stack or a
    /// copied spell. The actual list of targeting clauses lives on
    /// [`crate::state::GameState::pending_target_requirements`] —
    /// stored there because [`crate::targets::TargetRequirement`]
    /// carries fn-pointer-bearing filters and isn't Hash/Eq/Serialize.
    /// Answer: [`ChoiceResponse::ChooseTargets`] satisfying those clauses.
    /// `source` is the stack entry's ID. Its `source` and `controller`
    /// fields supply the targeting context; an ability entry has no
    /// corresponding arena object.
    ChooseTargets {
        source: ObjectId,
    },
    /// Choose exactly one available mode as a trigger goes on the stack,
    /// before choosing that mode's targets (CR 603.3c, 700.2b).
    /// `source` names the stack entry; indices retain printed clause order.
    /// Also asked as something resolves, by [`crate::effects::Effect::ChooseOne`].
    ChooseTriggerMode {
        source: ObjectId,
        modes: Vec<(usize, String)>,
    },
    /// Which of the chooser's waiting triggered abilities goes on the stack
    /// next (CR 603.3b)? Asked while at least two of them differ, one pick
    /// at a time; the last one on resolves first. The first option is the
    /// one the engine would put there itself. Alike ones are one option.
    /// Answer: [`ChoiceResponse::NextTrigger`].
    NextTrigger {
        options: Vec<WaitingTrigger>,
    },
    /// Choose one of the five colors (CR 700.4 — "choose a color").
    /// Answer: [`ChoiceResponse::ChooseColor`]. The follow-up that
    /// consumes the chosen color lives on
    /// [`crate::state::GameState::pending_choice_follow_up`], unless the
    /// color is chosen for an entering permanent
    /// ([`ChoiceContext::EnteringBattlefield`]), which keeps it.
    ChooseColor,
    /// "You may cast `object` without paying its mana cost" (CR 118.9,
    /// 608.2g), asked of the card's owner during the resolution of the
    /// effect that grants it. Answer:
    /// [`ChoiceResponse::CastWithoutPaying`] — decline, or one fully
    /// specified cast with [`CastModifier::WithoutPayingManaCost`].
    CastWithoutPaying {
        object: ObjectId,
    },
    /// "You may cast `object`" (CR 608.2g), asked during the resolution of
    /// the effect that exiled it, at the card's normal costs (Chandra,
    /// Torch of Defiance). It asks for mana, so its chooser may activate
    /// mana abilities first. Answer:
    /// [`ChoiceResponse::CastDuringResolution`] — decline, or one fully
    /// specified cast with [`CastModifier::DuringResolution`]. What
    /// declining does lives on
    /// [`crate::state::GameState::pending_choice_follow_up`] as
    /// [`ChoiceFollowUp::IfNotCast`].
    CastDuringResolution {
        object: ObjectId,
    },
    /// "You may exert `attacker` as it attacks" (CR 701.43d, 508.1g):
    /// asked of its controller once the attack is declared, before any
    /// player receives priority. Answer: [`ChoiceResponse::Exert`].
    Exert {
        attacker: ObjectId,
    },
}

/// A triggered ability waiting to go on the stack, as
/// [`ChoiceKind::NextTrigger`] offers it.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingTrigger {
    pub source: ObjectId,
    pub trigger_id: crate::types::TriggerId,
    /// Where it waits in [`crate::state::GameState::pending_trigger_queue`],
    /// which says what set it off, and after it where those wait that it
    /// makes no difference to put there instead.
    pub at: Vec<usize>,
}

/// Destinations a card can be placed during an `OrderCards` choice.
///
/// Names follow spec §41.3 verbatim — `TopOfLibrary` / `BottomOfLibrary`
/// are explicit rather than the ambiguous `Top` / `Bottom` to avoid
/// confusion with "top of the graveyard" or "top of exile pile" which
/// have no game meaning.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum CardDestination {
    TopOfLibrary,
    BottomOfLibrary,
    Graveyard,
    Hand,
    Exile,
    /// Used by tutor-to-battlefield effects (Natural Order, reanimation).
    /// The picked card enters the battlefield under the choosing player's
    /// control per the effect's semantics.
    Battlefield,
}

/// What happens when a player declines to pay a [`ChoiceKind::PayOrDecline`].
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeclineConsequence {
    /// Counter the named stack entry (Ward's declined payment).
    CounterStackEntry(ObjectId),
    /// Skip the effect that offered the choice (optional "may" effects).
    SkipEffect,
}

/// Cost shape for [`ChoiceKind::OptionalCost`] — the "pay X" half of a
/// "you may pay X. If you do, …" / "do Y unless you pay X" effect.
/// Lives on [`crate::effects::Effect::OptionalPayment`].
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum OptionalPaymentKind {
    /// Pay mana — uses the same auto-payment solver as Ward.
    Mana(crate::mana::ManaCost),
    /// Pay N life. Auto-deducted on pay; legal action filtered when the
    /// payer has less than `amount` (CR 119.4 — can't pay life you don't
    /// have).
    Life(u32),
    /// Pay N energy counters ({E}). Auto-deducted on pay; legal action
    /// filtered when the payer has fewer than `amount` (CR 122 — energy is
    /// spent like a cost).
    Energy(u32),
    /// Sacrifice one permanent matching the filter (CR 701.17). The
    /// pay-branch posts the real sacrifice SELECTION (the chooser picks
    /// which permanent) then runs `then`; legal action filtered when the
    /// chooser controls no matching permanent. A serializable
    /// [`SacrificeFilter`] (not a full `ObjectFilter`, which carries a
    /// non-serializable `custom` predicate) keeps [`ChoiceKind`]
    /// serializable.
    Sacrifice(SacrificeFilter),
    /// Discard N cards (the chooser's choice). Legal action filtered
    /// when the chooser holds fewer than `N` cards.
    Discard(u32),
}

/// Serializable permanent-class filter for [`OptionalPaymentKind::Sacrifice`]
/// — the common "sacrifice a [class]" costs. Mapped to a full
/// [`crate::targets::ObjectFilter`] at dispatch time via
/// [`Self::to_object_filter`]. ("You control" is implied — the sacrifice
/// selection only ever offers the chooser's own permanents.)
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum SacrificeFilter {
    /// Any permanent.
    Permanent,
    Creature,
    Artifact,
    Enchantment,
    Land,
    /// Creature or artifact (e.g. Seraph of New Capenna).
    CreatureOrArtifact,
    /// Any nonland permanent (e.g. Tergrid's Lantern).
    NonLand,
}

impl SacrificeFilter {
    /// Build the [`crate::targets::ObjectFilter`] this class selects.
    pub fn to_object_filter(self) -> crate::targets::ObjectFilter {
        use crate::targets::ObjectFilter;
        use crate::types::TypeLine;
        match self {
            SacrificeFilter::Permanent => ObjectFilter::default(),
            SacrificeFilter::Creature => ObjectFilter::creature(),
            SacrificeFilter::Artifact =>
                ObjectFilter::default().with_types(TypeLine::ARTIFACT.into()),
            SacrificeFilter::Enchantment =>
                ObjectFilter::default().with_types(TypeLine::ENCHANTMENT.into()),
            SacrificeFilter::Land =>
                ObjectFilter::default().with_types(TypeLine::LAND.into()),
            SacrificeFilter::CreatureOrArtifact =>
                ObjectFilter::default()
                    .with_types_any((TypeLine::CREATURE | TypeLine::ARTIFACT).into()),
            SacrificeFilter::NonLand =>
                ObjectFilter::default().without_types(TypeLine::LAND.into()),
        }
    }
}

/// Agent reply to a [`PendingChoice`]. Paired 1:1 with [`ChoiceKind`];
/// submitting a response whose variant doesn't match the pending
/// [`ChoiceKind`] panics at the dispatcher (programmer / agent bug,
/// per spec §41.6 R4).
///
/// This is distinct from the legacy [`ChoiceAction`] used by
/// [`Action::MakeChoice`] for SpecialAction-driven flows (mulligan
/// bottoms, discard-to-hand-size). New resolution-choice code should
/// use `ChoiceResponse` exclusively.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChoiceResponse {
    /// Reply to [`ChoiceKind::OrderCards`]: each card paired with its
    /// chosen destination.
    OrderCards { placements: Vec<(ObjectId, CardDestination)> },
    /// Reply to [`ChoiceKind::PickCards`]: the chosen subset.
    PickCards { picked: Vec<ObjectId> },
    /// Reply to [`ChoiceKind::DistributeCounters`].
    DistributeCounters { distribution: Vec<(ObjectId, u32)> },
    /// Reply to [`ChoiceKind::DistributeDamage`].
    DistributeDamage { distribution: Vec<(ObjectId, u32)> },
    /// Reply to [`ChoiceKind::PayOrDecline`]: `true` = pay.
    PayOrDecline { pay: bool },
    /// Reply to [`ChoiceKind::OptionalCost`]: `true` = pay (and run the
    /// stashed `then` follow-up); `false` = decline (and run
    /// `else_effect` if present).
    OptionalCost { pay: bool },
    /// Reply to [`ChoiceKind::YesNo`].
    YesNo { answer: bool },
    /// Reply to [`ChoiceKind::PickPlayer`].
    PickPlayer { picked: PlayerId },
    /// Reply to [`ChoiceKind::ChooseTargets`]: the chosen selection
    /// over the requirements. Selection length must match the number
    /// of requirements; each `TargetChoice` is validated at the
    /// dispatcher (legality is rechecked per CR 608.2b).
    ChooseTargets { selection: crate::targets::TargetSelection },
    /// Reply to [`ChoiceKind::ChooseTriggerMode`]. Saved in action replays.
    ChooseTriggerMode { mode: usize },
    /// Reply to [`ChoiceKind::NextTrigger`]: an index into its options.
    NextTrigger { pick: usize },
    /// Reply to [`ChoiceKind::ChooseColor`].
    ChooseColor { color: crate::types::Color },
    /// Reply to [`ChoiceKind::CastWithoutPaying`]: `None` declines; `Some`
    /// carries the chosen [`Action::CastSpell`], with its targets, modes,
    /// X (0), additional costs and the payment for any of them.
    CastWithoutPaying { cast: Option<Box<Action>> },
    /// Reply to [`ChoiceKind::CastDuringResolution`]: `None` declines;
    /// `Some` is the [`Action::CastSpell`] of that card, a
    /// [`CastModifier::DuringResolution`] cast with its payment.
    CastDuringResolution { cast: Option<Box<Action>> },
    /// Reply to [`ChoiceKind::Exert`]: `true` exerts the attacker.
    Exert { exert: bool },
}

/// A spell/ability resolution that yielded mid-way to push a
/// [`PendingChoice`]. Held on [`crate::state::GameState::pending_resolution`]
/// until the agent submits the answer; the engine then resumes the
/// remaining effects and finalizes the entry.
///
/// Single-slot (Phase 2-A): at most one parked resolution at any time —
/// matches the single-slot `pending_choice`.
///
/// `Effect` does not implement serde (it carries fn pointers in a few
/// variants), so `PendingResolution` is not serialized — agent
/// checkpoints taken while a resolution is parked mid-effect cannot be
/// restored across process boundaries. See `TODO(serialize)` thread in
/// the engine doc.
#[derive(Clone, Debug)]
pub struct PendingResolution {
    pub entry: crate::stack::StackEntry,
    pub remaining_effects: Vec<crate::effects::Effect>,
    /// Tracks whether to finalize as spell or ability when the
    /// remaining effects drain. Cached off `entry.is_spell()` so the
    /// stashed entry can be consumed by finalization without a
    /// second borrow.
    pub is_spell: bool,
}

/// Attachment exemption scope for
/// [`ChoiceFollowUp::AttachProtectionFromChosenColor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ChosenColorProtectionExemption {
    /// No attachment exemption.
    #[default]
    None,
    /// "This effect doesn't remove this Aura." (Cho-Manno's Blessing,
    /// Ward of Lights).
    SourceAura,
    /// "This effect doesn't remove Auras and Equipment you control that are
    /// already attached to it." (Benevolent Blessing).
    AlreadyAttachedControlled,
}

/// Effect-supplied follow-up the dispatcher runs after an agent answers
/// a [`ChoiceKind::PickCards`] or [`ChoiceKind::ChooseTargets`] prompt.
/// The pushing effect stashes its semantics in
/// [`crate::state::GameState::pending_choice_follow_up`]; the
/// dispatcher consumes it alongside the choice answer and applies the
/// named operation to the chosen ids / targets.
#[derive(Clone, Debug)]
pub enum ChoiceFollowUp {
    /// The legend rule has more than one question in the same check (CR
    /// 704.3, 704.5j): what the answers so far bury once all are in.
    LegendRule { going: Vec<ObjectId> },
    /// Move each picked card to `destination`. `reveal` marks the card
    /// as known to all players (public-info tutor). When
    /// `shuffle_library_owner` is `Some`, the given player's library is
    /// shuffled after the move (tutor-style).
    MoveToZone {
        destination: crate::zones::Zone,
        reveal: bool,
        shuffle_library_owner: Option<PlayerId>,
    },
    /// Put the picked card onto the battlefield under `controller`'s
    /// control (reanimator / Natural-Order-style). Optionally enters
    /// tapped. When `shuffle_library_owner` is `Some`, that player's
    /// library is shuffled after the move.
    MoveToBattlefield {
        controller: PlayerId,
        tapped: bool,
        shuffle_library_owner: Option<PlayerId>,
    },
    /// One pick of [`crate::effects::Effect::SearchLibrary`]. Each group is
    /// the cards it may still find and where its next finds go; the open
    /// pick is the first group's. `picked` holds the finds so far, still in
    /// the library: they move together when the last pick is answered.
    SearchPicks {
        player: PlayerId,
        stack_entry: ObjectId,
        groups: Vec<(Vec<ObjectId>, Vec<crate::effects::SearchTo>)>,
        picked: Vec<(ObjectId, crate::effects::SearchTo)>,
        different_names: bool,
    },
    /// Pair with [`ChoiceKind::PickPlayer`] pushed by
    /// [`crate::effects::Effect::ChoosePlayerThen`]: substitute the
    /// picked player into `effect` (via `Effect::for_player`) and
    /// execute it.
    EffectForChosenPlayer { effect: crate::effects::Effect },
    /// "Choose one of them. You may play that card": leave to play each picked
    /// card from exile, where it is already
    /// ([`crate::effects::Effect::ExileTopChooseOneToPlay`]).
    MayPlayFromExile { leave: crate::objects::PlayFromExile },
    /// Put the picked card onto the battlefield TAPPED AND ATTACKING
    /// (CR 508.3a fused entry — silent tap, joins the live combat's
    /// attacker list, no `CreatureAttacks` event). Pushed by
    /// [`crate::effects::Effect::PutFromHandOntoBattlefieldTappedAttacking`].
    MoveToBattlefieldAttacking { controller: PlayerId },
    /// Consume a [`ChoiceResponse::ChooseColor`]: install on `source` an
    /// attached "protection from the chosen color" (Cho-Manno's Blessing,
    /// Benevolent Blessing, Ward of Lights) —
    /// `attached_protection(ProtectionQuality::Color(chosen), exemption)`,
    /// `Duration::WhileSourceOnBattlefield`.
    AttachProtectionFromChosenColor {
        source: ObjectId,
        exemption: ChosenColorProtectionExemption,
    },
    /// Consume a [`ChoiceResponse::ChooseColor`]: install a layer-5
    /// `SetColor` on `target` to the CHOSEN color for `duration` — "target
    /// permanent becomes the color of your choice" (Alchor's Tomb, indefinite;
    /// Spiritmonger, end of turn; Sisay's Ingenuity's granted ability). The
    /// chosen [`crate::types::Color`] becomes a one-color `ColorSet`,
    /// replacing the target's colors (CR 105.3 — a "becomes" color effect
    /// overwrites). Mirrors [`Self::AttachProtectionFromChosenColor`] but
    /// targets an arbitrary permanent rather than the choice's source.
    SetColorOfChosen { target: ObjectId, duration: crate::layers::Duration },
    /// Consume a [`ChoiceResponse::ChooseColor`]: "[target] gains protection
    /// from the color of your choice until end of turn" (Cartel Aristocrat).
    /// The color is chosen as the ability resolves (CR 608.2d).
    GrantProtectionFromChosenColor { target: ObjectId, duration: crate::layers::Duration },
    /// Consume a [`ChoiceResponse::ChooseColor`]: "Creatures you control gain
    /// protection from the chosen color until end of turn" (Glory). One color
    /// for all of `targets`, which are the creatures as the ability resolves
    /// (CR 611.2c).
    GrantProtectionFromChosenColorToEach { targets: Vec<ObjectId>, duration: crate::layers::Duration },
    /// Sacrifice each picked permanent (move to owner's graveyard,
    /// emit [`crate::events::GameEvent::Sacrifice`]).
    Sacrifice { player: PlayerId },
    /// Sequential one-at-a-time sacrifice picker used when
    /// `C(candidates, required) > 32` (e.g. Annihilator 6 with 9+ permanents)
    /// so every permanent stays individually selectable instead of collapsing
    /// to a single canonical subset. Collects `required` picks one by one and
    /// sacrifices all chosen permanents simultaneously on the final pick
    /// (CR 701.17).
    SacrificeSequential {
        player: PlayerId,
        stack_entry: ObjectId,
        remaining_candidates: Vec<ObjectId>,
        accumulated: Vec<ObjectId>,
        remaining: u32,
    },
    /// Destroy each picked permanent via the normal destruction path
    /// ([`crate::effects::Effect::DestroyPermanent`] semantics) —
    /// pairs with [`crate::effects::PickAction::Destroy`].
    Destroy,
    /// Tap each picked permanent. Pairs with [`crate::effects::PickAction::Tap`].
    Tap,
    /// Discard each picked card from hand (move to graveyard, emit
    /// [`crate::events::GameEvent::Discarded`]).
    Discard { player: PlayerId },
    /// Pair with the [`ChoiceKind::PickCards`] pushed by
    /// [`crate::effects::Effect::DigTopN`] / [`crate::effects::Effect::DigTopNTo`]:
    /// move the picked cards to `dest` (`Hand`, `Battlefield`, or
    /// `BattlefieldTapped`), then sweep the remaining `looked_at`
    /// cards to their `rest` destination. `looked_at` is the full
    /// top-N set the player saw; the dispatcher subtracts the picks.
    DigTopFinish {
        player: PlayerId,
        looked_at: Vec<ObjectId>,
        dest: crate::effects::DigDest,
        rest: crate::effects::DigRest,
    },
    /// Pair with a [`ChoiceKind::ChooseTargets`] response: overwrite
    /// the named stack entry's `targets` with the answered selection.
    /// Used by storm copies and by `Effect::CopySpell` to attach
    /// per-copy chosen targets (CR 706.10).
    ApplyTargetsToStackEntry { entry_id: ObjectId },
    /// Pair with a [`ChoiceKind::PickCards`] response: for each
    /// picked id, install a layer-6 grant of
    /// `KeywordAbility::Flashback(C)` where `C` is the picked
    /// card's printed mana cost (CR 702.33). Snapcaster Mage's
    /// ETB is the canonical consumer. `source` is the grantor
    /// permanent; `duration` is typically `Duration::EndOfTurn`.
    ///
    /// The grant is keyed on the *picked* ObjectId, not the card
    /// id — when the card leaves the graveyard (cast via flashback,
    /// exiled, shuffled), the zone change re-ids it per CR 400.7
    /// and the re-entered object doesn't inherit the grant. This is
    /// the behavior the rules require.
    GrantFlashbackEqualToOwnManaCost {
        source: ObjectId,
        duration: crate::layers::Duration,
    },
    /// Pass 4.1 — Enlist (CR 702.151a). Pair with a
    /// [`ChoiceKind::PickCards`] `{min:0, max:1}` response: if a
    /// creature was picked, tap it and add its power to `enlister`
    /// until end of turn. Empty pick = the player declined the
    /// optional "may".
    EnlistTap { enlister: ObjectId },
    /// Pass 4.1c — Devour (CR 702.82a). Pair with a
    /// [`ChoiceKind::PickCards`] response: sacrifice each picked
    /// creature, then put `per` × (number sacrificed) +1/+1 counters
    /// on `devourer`. Empty pick = sacrificed nothing (legal).
    DevourSacrifice { devourer: ObjectId, per: u8 },
    /// Pass 4.1d — Amplify (CR 702.37a). Pair with a
    /// [`ChoiceKind::PickCards`] response: reveal each picked hand
    /// card (mark known to all players), then put `per` × count
    /// +1/+1 counters on `amplifier`. Empty pick = revealed nothing.
    AmplifyReveal { amplifier: ObjectId, per: u8 },
    /// Pass 4.1e — Unleash (CR 702.96a). Pair with a
    /// [`ChoiceKind::PickCards`] `{0,1}` over `[creature]`: a
    /// non-empty pick puts one +1/+1 counter on `creature`. Empty =
    /// declined (enters as a normal blocker).
    UnleashCounter { creature: ObjectId },
    /// Pass 4.2c — Provoke (CR 702.39a). Pair with a
    /// [`ChoiceKind::PickCards`] `{0,1}` response: untap the picked
    /// creature and record a `combat.must_block` requirement that it
    /// blocks `provoker` this combat if able. Empty pick = declined.
    Provoke { provoker: ObjectId },
    /// Pair with a [`ChoiceKind::OptionalCost`] response: on pay,
    /// execute `then`; on decline, execute `else_effect` if present
    /// (no-op otherwise). The mana / life cost is auto-deducted by the
    /// dispatcher before running `then`.
    ///
    /// `then` and `else_effect` are [`crate::effects::Effect`]s, which
    /// is why `ChoiceFollowUp` doesn't derive Hash/Eq/Serialize.
    OptionalPaymentBranch {
        then: crate::effects::Effect,
        else_effect: Option<crate::effects::Effect>,
    },
    /// Pair with a [`ChoiceKind::YesNo`] response from [`crate::effects::Effect::May`]:
    /// on `Yes`, execute `then`; on `No`, execute `otherwise` if present (no-op
    /// when `None`).
    MayBranch {
        then: crate::effects::Effect,
        otherwise: Option<crate::effects::Effect>,
    },
    /// Pair with [`ChoiceKind::ChooseTriggerMode`] pushed by
    /// [`crate::effects::Effect::ChooseOne`]: execute the option chosen.
    ChosenEffect { options: Vec<crate::effects::Effect> },
    /// Pair with a [`ChoiceKind::YesNo`] response from an Explore
    /// (CR 701.40) on the "may put the revealed nonland card into
    /// the graveyard" decision. `yes` → move `card` to
    /// `Graveyard(player)`. `no` → leave on top.
    ExploreMayMill {
        card: ObjectId,
        player: PlayerId,
    },
    /// Pair with a [`ChoiceKind::CastDuringResolution`] response: "If you
    /// don't [cast that card], `otherwise`." Run when the answer declines;
    /// dropped when the card is cast, whatever becomes of the spell.
    IfNotCast {
        otherwise: crate::effects::Effect,
    },
}

// =============================================================================
// ChoiceAction
// =============================================================================

/// A choice made during spell/ability resolution. The engine yields a
/// [`DecisionContext`] describing *what* is being chosen; the agent picks
/// one variant here to answer.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChoiceAction {
    ChooseObject(ObjectId),
    ChoosePlayer(PlayerId),
    /// "As ~ enters, choose a color" — always one of the 5 colors. For
    /// effects that need "color or colorless", use
    /// [`ChoiceAction::ChooseManaColor`].
    ChooseColor(Color),
    /// "Choose a color of mana" — rare; explicitly allows colorless.
    ChooseManaColor(ManaColor),
    /// "Choose a creature type" / "choose a land type" — interned string.
    ChooseType(SmallString),
    ChooseNumber(u32),
    ChooseYesNo(bool),
    /// "Choose one or more" / "choose an order". Indices refer to the
    /// ordered list the engine presented.
    ChooseOrdered(Vec<usize>),
    /// Distribute N among targets (e.g. "distribute 3 damage among any
    /// number of creatures").
    Distribute(Vec<(ObjectId, u32)>),
    /// Legacy Scry-shape answer from the pre-framework era: the list is
    /// the agent's chosen library ordering. Kept for [`Action::MakeChoice`]
    /// paths that predate the resolution-choice framework. New code
    /// should use [`Action::SubmitResolutionChoice`] +
    /// [`ChoiceResponse::OrderCards`].
    OrderCards(Vec<ObjectId>),
}

// =============================================================================
// DecisionContext — what the engine is asking about
// =============================================================================

/// Context packaged with every `PendingDecision` yield. Tells the agent
/// *which kind of decision* is being requested so it can pick the right
/// action family.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum DecisionContext {
    /// Ordinary priority window — agent may pass, cast, activate, play a
    /// land, or concede.
    Priority,
    CastingSpell {
        spell: ObjectId,
        sub_step: CastSubStep,
    },
    ActivatingAbility {
        source: ObjectId,
        sub_step: CastSubStep,
    },
    DeclareAttackers,
    DeclareBlockers,
    /// CR 510.1c — active player must distribute each multi-blocked
    /// attacker's combat damage among its blockers. `attackers` lists every attacker
    /// needing a distribution in the current damage sub-step; the
    /// answering [`Action::AssignCombatDamage`] provides one
    /// [`crate::combat::DamageAssignment`] per listed attacker.
    DistributeDamage {
        attackers: Vec<ObjectId>,
    },
    /// A choice made during resolution of a stack entry (e.g. Collected
    /// Company's "choose up to 2 creatures").
    ResolutionChoice {
        stack_entry: ObjectId,
        prompt: String,
    },
    Mulligan,
    BottomCards {
        count: u32,
    },
    DiscardToHandSize {
        count: u32,
    },
    SpecialAction(SpecialAction),
}

/// The six sub-steps of casting a spell (CR 601.2) that the engine may
/// pause on. Only meaningful within
/// [`DecisionContext::CastingSpell`] / [`DecisionContext::ActivatingAbility`].
///
/// # Deferred: Shape B-full substep pipeline
///
/// Phase 1 ships *atomic* casts — every cast decision (targets, modes,
/// X, mana, additional costs, cost-modifier choices like delve) is
/// bundled into a single [`Action::CastSpell`] packet. This enum names
/// the intended substeps but the engine does not currently yield a
/// [`crate::engine::EngineYield::PendingDecision`] at each one; it
/// consumes the full action in one step.
///
/// When we eventually refactor to a true substep pipeline (yield per
/// substep, agent responds each time), it will be one change that
/// touches every cast path simultaneously: hand cast, flashback,
/// storm copies, cascade hits, future alt-costs. Doing it piecemeal
/// per new mechanic would leak inconsistent shapes into the codebase.
///
/// Gating: do the refactor when AI action-space enumeration becomes a
/// bottleneck in training. With characteristic-equivalence dedup,
/// delve-heavy casts stay well under the spec's P99 target of 500
/// actions — but if profiling shows otherwise the substep yield is
/// the answer.
///
/// Until then: the compositional-fields pattern (cost-reduction
/// choices bundled into [`CostReductions`] on [`Action::CastSpell`])
/// is the correct shape. It matches CR 601.2f-h's "simultaneous cost
/// payment" framing directly; Shape B would model those sub-events
/// as sequential round-trips, which is a *less* rules-faithful
/// execution model unless carefully re-collapsed at cost-payment
/// emit time.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum CastSubStep {
    ChooseModes,
    ChooseTargets { clause_index: usize },
    ChooseXValue,
    ChooseAdditionalCosts,
    PayMana,
    Confirm,
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::DefendingEntity;
    use crate::targets::{TargetChoice, TargetSelection};

    fn pay_nothing() -> ManaPaymentPlan {
        ManaPaymentPlan::empty()
    }

    fn cast(object_id: ObjectId) -> Action {
        Action::CastSpell {
            object_id,
            targets: TargetSelection { targets: vec![], clause_lengths: Vec::new() },
            modes: vec![],
            mana_payment: pay_nothing(),
            additional_costs: vec![],
            x_value: None,
            cast_modifier: CastModifier::None,
            cost_reductions: CostReductions::default(),
        }
    }

    // --- kind() / category helpers ------------------------------------------

    #[test]
    fn kind_categorizes_every_variant() {
        assert_eq!(Action::PassPriority.kind(), ActionKind::Priority);
        assert_eq!(cast(1).kind(), ActionKind::Cast);
        assert_eq!(
            Action::PlayLand { object_id: 1, mdfc_back: false }.kind(),
            ActionKind::PlayLand
        );
        assert_eq!(
            Action::DeclareAttackers { attackers: vec![] }.kind(),
            ActionKind::Combat
        );
        assert_eq!(
            Action::MakeChoice(ChoiceAction::ChooseYesNo(true)).kind(),
            ActionKind::ResolutionChoice
        );
        assert_eq!(Action::MulliganKeep.kind(), ActionKind::Special);
        assert_eq!(Action::Concede.kind(), ActionKind::Special);
        assert_eq!(Action::BottomCards(vec![1, 2]).kind(), ActionKind::Special);
    }

    #[test]
    fn is_pass_is_concede_is_cast() {
        assert!(Action::PassPriority.is_pass());
        assert!(!cast(1).is_pass());

        assert!(Action::Concede.is_concede());
        assert!(!Action::PassPriority.is_concede());

        assert!(cast(1).is_cast());
        assert!(!Action::PassPriority.is_cast());
    }

    #[test]
    fn is_combat_matches_declaration_and_assignment() {
        let attackers = Action::DeclareAttackers { attackers: vec![] };
        let blockers = Action::DeclareBlockers { blockers: vec![] };
        let assign = Action::AssignCombatDamage { distributions: vec![] };

        assert!(attackers.is_combat());
        assert!(blockers.is_combat());
        assert!(assign.is_combat());
        assert!(!cast(1).is_combat());
    }

    // --- structural equality and hashing -----------------------------------

    #[test]
    fn same_cast_is_structurally_equal() {
        // Two Actions built from the same pieces compare equal and hash
        // equal — essential for MCTS transposition tables.
        let a = cast(42);
        let b = cast(42);
        assert_eq!(a, b);

        use crate::collections::HashSet;
        let mut set = HashSet::default();
        set.insert(a);
        assert!(set.contains(&b));
    }

    #[test]
    fn different_object_ids_are_not_equal() {
        assert_ne!(cast(1), cast(2));
    }

    #[test]
    fn attackers_equal_by_field_value() {
        let a = Action::DeclareAttackers {
            attackers: vec![AttackerDeclaration {
                attacker: 1,
                defending: DefendingEntity::Player(1),
            }],
        };
        let b = Action::DeclareAttackers {
            attackers: vec![AttackerDeclaration {
                attacker: 1,
                defending: DefendingEntity::Player(1),
            }],
        };
        assert_eq!(a, b);
    }

    // --- ChoiceAction: Color vs ManaColor variants --------------------------

    #[test]
    fn choose_color_takes_a_color_not_mana_color() {
        // By design, "as ~ enters, choose a color" is always one of the 5.
        // A `ChoiceAction::ChooseColor(ManaColor::Colorless)` is a type
        // error — enforced by the compiler.
        let c = ChoiceAction::ChooseColor(Color::Red);
        assert_ne!(c, ChoiceAction::ChooseColor(Color::Blue));
    }

    #[test]
    fn choose_mana_color_can_be_colorless() {
        let c = ChoiceAction::ChooseManaColor(ManaColor::Colorless);
        assert_ne!(c, ChoiceAction::ChooseManaColor(ManaColor::Red));
    }

    #[test]
    fn distribute_and_order_carry_vec_fields() {
        let d = ChoiceAction::Distribute(vec![(1, 3), (2, 1)]);
        let d2 = ChoiceAction::Distribute(vec![(1, 3), (2, 1)]);
        assert_eq!(d, d2);

        // Order matters — different orderings are different choices.
        let different_order = ChoiceAction::Distribute(vec![(2, 1), (1, 3)]);
        assert_ne!(d, different_order);
    }

    // --- ManaPaymentPlan ----------------------------------------------------

    #[test]
    fn empty_payment_plan_is_empty() {
        let p = ManaPaymentPlan::empty();
        assert!(p.assignments.is_empty());
        assert!(p.convoke_creatures.is_empty());
        assert!(p.delve_cards.is_empty());
        assert!(p.phyrexian_life_payments.is_empty());
    }

    // --- DecisionContext / CastSubStep -------------------------------------

    #[test]
    fn decision_context_structural_equality() {
        let a = DecisionContext::CastingSpell {
            spell: 1,
            sub_step: CastSubStep::PayMana,
        };
        let b = DecisionContext::CastingSpell {
            spell: 1,
            sub_step: CastSubStep::PayMana,
        };
        assert_eq!(a, b);

        let c = DecisionContext::CastingSpell {
            spell: 1,
            sub_step: CastSubStep::ChooseTargets { clause_index: 0 },
        };
        assert_ne!(a, c);
    }

    // --- Serde roundtrip ----------------------------------------------------

    #[test]
    fn action_serializes_and_deserializes() {
        let a = Action::CastSpell {
            object_id: 7,
            targets: TargetSelection {
                targets: vec![TargetChoice::Player(1)], clause_lengths: Vec::new(),
            },
            modes: vec![],
            mana_payment: pay_nothing(),
            additional_costs: vec![AdditionalCostPayment::PayLife(2)],
            x_value: Some(3),
            cast_modifier: CastModifier::None,
            cost_reductions: CostReductions::default(),
        };
        let json = serde_json::to_string(&a).expect("serialize");
        let back: Action = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(a, back);
    }

    #[test]
    fn decision_context_roundtrip() {
        let ctx = DecisionContext::CastingSpell {
            spell: 3,
            sub_step: CastSubStep::ChooseTargets { clause_index: 1 },
        };
        let json = serde_json::to_string(&ctx).expect("serialize");
        let back: DecisionContext = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(ctx, back);
    }

    #[test]
    fn choice_action_roundtrip() {
        for c in [
            ChoiceAction::ChooseObject(1),
            ChoiceAction::ChoosePlayer(0),
            ChoiceAction::ChooseColor(Color::Green),
            ChoiceAction::ChooseManaColor(ManaColor::Colorless),
            ChoiceAction::ChooseNumber(7),
            ChoiceAction::ChooseYesNo(true),
            ChoiceAction::ChooseOrdered(vec![0, 1, 2]),
            ChoiceAction::Distribute(vec![(1, 2), (3, 4)]),
            ChoiceAction::OrderCards(vec![10, 11, 12]),
        ] {
            let j = serde_json::to_string(&c).expect("ser");
            let back: ChoiceAction = serde_json::from_str(&j).expect("de");
            assert_eq!(c, back);
        }
    }
}
