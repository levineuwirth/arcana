// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! [`Effect`] — the primitive operations cards are built from — and
//! their execution on [`GameState`].
//!
//! Addendum Section 6 / Phase 1 Task #13. Depends on tasks 4 (objects),
//! 5 (events), 6 (state), 9 (targets), 10 (priority), 11 (stack).
//!
//! # Design
//!
//! A card's behavior is expressed as a sequence of `Effect`s. The card
//! registry's effect callback builds the concrete effects (with
//! targets and choices already resolved) and the engine's resolution
//! pipeline (Task #11) hands each one to [`Effect::execute`]. The
//! execute implementation is pure in the sense that it takes
//! `&mut GameState` and mutates exactly what the effect says — no
//! extra bookkeeping, no hidden state.
//!
//! # Scope and stubs
//!
//! Variants that demand a mid-resolution **player decision** (Search a
//! library, Discard opponent-chooses, Sacrifice with a choice,
//! Counterspell-style targeting, copies-with-new-targets) cannot run
//! as a single `execute` call — the engine needs to yield back to the
//! agent. Those variants here apply a **deterministic first-match**
//! action so the shape of the mutation is right for integration
//! testing, and carry a `TODO(decision)` marker so the engine
//! (Task #20) knows to re-route them through a proper decision
//! yield.
//!
//! # Serialization
//!
//! [`Condition::Custom`] is a bare `fn` pointer, so [`Condition`] and
//! transitively [`Effect::Conditional`] cannot derive `Serialize`/
//! `Deserialize` yet. Migration to `ConditionFnId` is scheduled for
//! Phase 3 (addendum Section 12).

use crate::events::{DamageTarget, GameEvent, MoveCause};
use crate::layers::Duration;
use crate::objects::{Characteristics, GameObject, ObjectId, PlayFromExile, PlayUntil};
use crate::state::GameState;
use crate::targets::{CmcCondition, ObjectFilter};
use crate::types::*;
use crate::zones::Zone;

// Convenience re-export: `OptionalPaymentKind` canonically lives in
// `crate::actions` (it's a payload of `ChoiceKind::OptionalCost`), but
// a common card-gen agent drift is to import it from `effects::` (where
// `Effect::OptionalPayment` lives). Re-export here so either path works.
pub use crate::actions::OptionalPaymentKind;

// =============================================================================
// Effect
// =============================================================================

// TODO(serialize): `Effect::Conditional` holds a `Condition` which may
// contain a bare `fn` pointer (`Condition::Custom`). Migrate to
// `ConditionFnId` per addendum Section 12 in Phase 3.
/// Core effect primitives. All card effects are composed from these.
#[derive(Clone, Debug)]
pub enum Effect {
    // --- damage / life -----------------------------------------------------
    DealDamage { source: ObjectId, target: DamageTarget, amount: u32 },
    /// CR 601.2d / 118.4 — "deals N damage divided as you choose among
    /// the chosen targets." The resolver supplies the already-chosen
    /// targets (read from `entry.targets.targets`); `total` is the damage
    /// to spread across them.
    ///
    /// **FIDELITY GAP**: the player's chosen *division* isn't captured
    /// (no per-target amount prompt is wired yet — same posture as
    /// Treasure's color choice). Phase 1 distributes `total` as evenly as
    /// possible, giving the earliest targets the +1 remainder. The total
    /// damage and the set of recipients are faithful; only the player's
    /// freedom to weight the split is approximated. An empty `targets`
    /// (a legal "divide among zero" when the count was `UpTo`) is a no-op.
    DealDamageDivided { source: ObjectId, targets: Vec<DamageTarget>, total: u32 },
    GainLife { player: PlayerId, amount: u32 },
    /// CR 122 — `player` gets `amount` {E} (energy counters). The
    /// per-player energy pool already exists on PlayerState; this is
    /// the "you get N energy" gain side. Spending energy is an
    /// activation/cost concern handled elsewhere.
    GainEnergy { player: PlayerId, amount: u32 },
    /// Place `count` counters of `kind` on a PLAYER (CR 122 / 704.5c) —
    /// poison, energy, experience, etc. The player-counter substitution
    /// already lives in [`GameState::place_counters`] via
    /// [`crate::replacement::CounterTarget::Player`]; this is the Effect
    /// front-door (the player analog of [`Self::AddCounters`], which only
    /// targets objects). `kind`s without a first-class player slot
    /// (anything but Poison / Energy today) no-op in `place_counters`.
    GivePlayerCounters { player: PlayerId, kind: CounterKind, count: u32 },
    LoseLife { player: PlayerId, amount: u32 },
    SetLifeTotal { player: PlayerId, amount: u32 },
    /// CR 615 — Install a prevention shield on `target`. `amount` of
    /// `None` prevents all damage; `Some(n)` prevents up to `n`
    /// damage (Healing Salve-style). The shield lasts for `duration`.
    PreventDamage {
        target: DamageTarget,
        amount: Option<u32>,
        duration: crate::replacement::ReplacementDuration,
    },
    /// CR 614.9 — Redirect damage that would hit `from` onto `to`
    /// instead. The redirect applies to every qualifying damage event
    /// until `duration` expires. No source filtering (agents can
    /// install a second shield to narrow the source).
    RedirectDamage {
        from: DamageTarget,
        to: DamageTarget,
        duration: crate::replacement::ReplacementDuration,
    },
    /// CR 614 — source/target-FILTERED damage prevention: "prevent all
    /// [combat] damage that would be dealt by [source_filter] to
    /// [target_filter]" (Fog Bank board-wide, "prevent all damage from
    /// flying creatures", "prevent damage from red sources to you").
    /// `amount: None` prevents all; `Some(n)` prevents up to n per
    /// event. Unlike [`Self::PreventDamage`] (single specific target,
    /// any source) this filters BOTH ends. For "prevent all damage to
    /// you" pass a match-all `source_filter` +
    /// `TargetFilter::PlayerIs(ControllerConstraint::You)`; "you" is the
    /// controller of the spell or ability that resolves this.
    PreventDamageFrom {
        source_filter: ObjectFilter,
        target_filter: crate::targets::TargetFilter,
        amount: Option<u32>,
        duration: crate::replacement::ReplacementDuration,
    },
    /// CR 701.25 — Install a regenerate shield on `target`. The next
    /// time `target` would die this turn, it's saved instead: damage
    /// cleared, tapped, removed from combat. Shield is consumed on
    /// fire. Stacks: multiple calls install multiple shields.
    Regenerate { target: ObjectId },
    /// CR 701.32 — Manifest the top card of `player`'s library: put
    /// it onto the battlefield face-down as a 2/2 creature. Until
    /// turned face-up it has no name, no characteristics beyond
    /// those base 2/2. The arena object retains its card id and
    /// original characteristics for when it's flipped.
    Manifest { player: PlayerId },

    // --- card flow ---------------------------------------------------------
    DrawCards { player: PlayerId, count: u32 },
    Discard { player: PlayerId, count: u32, choice: DiscardChoice },
    Mill { player: PlayerId, count: u32 },

    // --- zone manipulation -------------------------------------------------
    DestroyPermanent { target: ObjectId },
    ExilePermanent { target: ObjectId },
    /// Exile a battlefield object, capture its new identity, and schedule
    /// an action on that identity. The creating source stays separate.
    /// Used for delayed blink; the capture also supports other schedules.
    ExileAndSchedule {
        target: ObjectId,
        source: ObjectId,
        controller: PlayerId,
        when: DelayedWhen,
        action: DelayedAction,
    },
    ReturnToHand { target: ObjectId },
    PutOnTopOfLibrary { target: ObjectId },
    PutOnBottomOfLibrary { target: ObjectId },
    /// Reanimate a specific card from a graveyard (spec card, not
    /// by filter). No-op if `target` isn't currently in a graveyard.
    ReturnFromGraveyardToBattlefield { target: ObjectId },
    /// Blink/flicker return: move `target` from exile to the
    /// battlefield. No-op if `target` isn't currently in exile.
    /// The owning controller is preserved by the underlying zone move.
    ReturnFromExileToBattlefield { target: ObjectId },
    /// Return only this exile identity, under the specified player's control.
    ReturnFromExileUnderControl { target: ObjectId, controller: PlayerId },
    /// Like [`Effect::ReturnFromGraveyardToBattlefield`] but places
    /// `count` counters of `kind` on the permanent *as it re-enters*
    /// (the object is re-id'd by the zone move, so the counters must
    /// be applied to the fresh battlefield id, not `target`). Used by
    /// the Undying / Persist keyword triggers (Pass 3.2). `count == 0`
    /// degrades to a plain return.
    ReturnFromGraveyardWithCounters {
        target: ObjectId,
        kind: CounterKind,
        count: u32,
    },
    /// "Return it to the battlefield tapped / transformed / under your
    /// control / with counters on it": what each says holds as the card
    /// enters. `controller` is `None` for its owner. A card with no back face
    /// cannot enter transformed and stays where it is (CR 712.14a). No-op if
    /// `target` isn't in a graveyard.
    ///
    /// `becomes` is what the text says the permanent then is or has ("It's
    /// a Demon in addition to its other types", "It has flying"): effects
    /// whose target is the [`crate::objects::NULL_OBJECT_ID`] placeholder,
    /// run on the permanent as it enters. They cannot follow as effects of
    /// their own, since the card has a new id on the battlefield (CR 400.7).
    ReturnFromGraveyardAs {
        target: ObjectId,
        controller: Option<PlayerId>,
        tapped: bool,
        transformed: bool,
        counters: Vec<(CounterKind, u32)>,
        becomes: Vec<Effect>,
    },
    /// [`Self::ReturnFromGraveyardAs`] for a card in exile: "exile target
    /// creature, then return it to the battlefield tapped under its owner's
    /// control" (Eldrazi Displacer), "... with a +1/+1 counter on it"
    /// (Lilysplash Mentor), "... transformed" (Sheoldred). After an
    /// [`Self::ExilePermanent`] of the same id in one resolution, `target`
    /// is the card that effect exiled (CR 400.7j). No-op if `target` isn't
    /// in exile.
    ReturnFromExileAs {
        target: ObjectId,
        controller: Option<PlayerId>,
        tapped: bool,
        transformed: bool,
        counters: Vec<(CounterKind, u32)>,
        becomes: Vec<Effect>,
    },
    /// Regrowth-style: return a specific graveyard card to its
    /// owner's hand. No-op if `target` isn't in a graveyard.
    ReturnFromGraveyardToHand { target: ObjectId },
    /// Exile a specific card from a graveyard (Bojuka Bog,
    /// graveyard-hate). No-op if `target` isn't in a graveyard.
    ExileFromGraveyard { target: ObjectId },

    // --- library manipulation ---------------------------------------------
    /// CR 103.2 — shuffle a player's library.
    Shuffle { player: PlayerId },
    /// CR 701.19 — look at top N cards of library; put any number on
    /// bottom (in any order), rest on top. Phase 1 policy: keep
    /// everything on top (deterministic no-op); agent-decision variant
    /// deferred. Emits [`GameEvent::Scry`].
    Scry { player: PlayerId, count: u32 },
    /// CR 701.45 — look at top N; put any number in the graveyard,
    /// rest on top. Phase 1 policy: mill everything looked at.
    /// Emits [`GameEvent::Surveil`].
    Surveil { player: PlayerId, count: u32 },
    /// "Look at the top `count` cards of your library. You may put one
    /// [matching `filter`] into your hand. Put the rest [per `rest`]."
    /// The canonical impulse / dig effect (Esika's back, many
    /// adventure / explore payoffs). The chosen card always goes to
    /// the player's hand; the unchosen looked-at cards go where `rest`
    /// says. `filter: None` means any card is takeable.
    ///
    /// Pushes a [`crate::actions::ChoiceKind::PickCards`] `{min:0,
    /// max:1}` over the filter-matching subset and a
    /// [`crate::actions::ChoiceFollowUp::DigTopFinish`] that moves the
    /// pick to hand and sweeps the rest. If nothing matches the
    /// filter, no choice is pushed and all looked-at cards go to
    /// `rest` immediately. Multi-card takes ("put TWO into your
    /// hand") are not modeled by this single-pick effect.
    DigTopN {
        player: PlayerId,
        count: u32,
        filter: Option<ObjectFilter>,
        rest: DigRest,
    },
    /// Generalized "look at the top `count` cards of your library; put
    /// between `min` and `max` matching cards into `dest` (`Hand`,
    /// `Battlefield`, or `BattlefieldTapped`); put the rest in `rest`"
    /// (Collected Company, Dig Through Time, Impulse, Chord-style digs).
    /// When `dest` is battlefield, chosen cards enter simultaneously via
    /// [`crate::state::GameState::enter_battlefield_batch`] (CR 613.7m).
    DigTopNTo {
        player: PlayerId,
        count: u32,
        filter: Option<ObjectFilter>,
        min: u32,
        max: u32,
        dest: DigDest,
        rest: DigRest,
    },
    /// "Reveal cards from the top of your library until you reveal a
    /// [filter] card. Put it into your hand / onto the battlefield, and
    /// put the rest on the bottom (random) / into your graveyard."
    /// Deterministic — the FIRST matching card is taken (no choice),
    /// unlike [`Self::DigTopN`]'s fixed-count optional pick. `max_reveal`
    /// caps how deep to dig (`None` = the whole library); on no match
    /// everything revealed goes to `rest`.
    RevealUntil {
        player: PlayerId,
        filter: ObjectFilter,
        found_dest: RevealDest,
        rest: DigRest,
        max_reveal: Option<u32>,
    },

    // --- tokens / copies ---------------------------------------------------
    CreateToken { controller: PlayerId, token: TokenDefinition },
    /// Like [`Self::CreateToken`] but additionally schedules a
    /// one-shot [`crate::triggers::DelayedTrigger`] that sacrifices the
    /// newly-created token at the beginning of the next end step.
    /// Solves the "create N tokens, sacrifice them at end of turn"
    /// shape (Thatcher Revolt / Lithobraking / Goblin Sleigh-Ride),
    /// which a generated resolver can't express via plain
    /// [`Self::CreateToken`] + [`Self::DelayedAction`] because the
    /// token id isn't visible to the resolver. The sacrifice is
    /// `DelayedAction::Sacrifice`'s: the creating player sacrifices the
    /// token if they still control it (CR 701.21a). The delayed ability
    /// is the resolving spell's, or the resolving ability's source's
    /// (CR 603.7d, 603.7e); outside a resolution it is the token's own.
    CreateTokenSacEot { controller: PlayerId, token: TokenDefinition },
    /// Like [`Self::CreateToken`] but the token enters TAPPED (without
    /// attacking, and without firing "becomes tapped" triggers). Token
    /// multipliers (Doubling Season / Parallel Lives) apply, and every
    /// multiplied token enters tapped too.
    CreateTokenTapped { controller: PlayerId, token: TokenDefinition },
    /// Create `token` under `controller` (honoring token multipliers), then
    /// attach `attachment` (e.g. a Job Select / Living Weapon / For Mirrodin!
    /// Equipment) to the first created token if `attachment` is still on the
    /// battlefield (CR 701.3b). If `attachment` left the battlefield before
    /// resolution, the token is still created and attaching is skipped.
    CreateTokenAndAttach {
        controller: PlayerId,
        token: TokenDefinition,
        attachment: ObjectId,
    },
    /// Like [`Self::CreateToken`] but the token enters TAPPED AND
    /// ATTACKING (Falconer Adept, Kessig Cagebreakers, Goblin
    /// Traprunner — riders on attack triggers). CR 508.3a — a creature
    /// put onto the battlefield attacking was never DECLARED as an
    /// attacker, so no attack triggers fire and entering tapped this
    /// way fires no becomes-tapped triggers. The attacking half only
    /// applies while combat is active (the trigger guarantees it);
    /// outside combat the token just enters tapped.
    CreateTokenTappedAttacking { controller: PlayerId, token: TokenDefinition },
    /// [`Self::CreateTokenTappedAttacking`], then "exile that token at end
    /// of combat" (Kari Zev, Skyship Raider's Ragavan): a one-shot delayed
    /// trigger at the beginning of the next end of combat step (CR 511.2,
    /// 603.7b) exiles the created token, and only it; a token that has
    /// left by then is not followed (CR 603.7c). `source` is the creating
    /// ability's source, which stays the delayed trigger's (CR 603.7e).
    /// `supertypes` are the token's own (a legendary token, CR 205.4d):
    /// [`TokenDefinition`] carries none.
    CreateTokenTappedAttackingExileEoc {
        source: ObjectId,
        controller: PlayerId,
        token: TokenDefinition,
        supertypes: crate::types::SupertypeSet,
    },
    /// "Create a token that's (tapped and) attacking. Sacrifice that token
    /// at end of combat" (Gemini Engine, Kavaron Harrier, Mordor
    /// Trebuchet). The token enters attacking as for
    /// [`Self::CreateTokenTappedAttacking`], tapped or not as printed, and
    /// a one-shot delayed trigger at the beginning of the next end of
    /// combat step has the ability's controller sacrifice it
    /// ([`DelayedAction::Sacrifice`]). `source` is the creating ability's
    /// source and stays the delayed trigger's (CR 603.7e); the token is
    /// what it acts on.
    CreateTokenAttackingSacEoc {
        source: ObjectId,
        controller: PlayerId,
        token: TokenDefinition,
        tapped: bool,
    },
    /// Move `target` (from hand / library / graveyard — wherever it
    /// is) onto the battlefield TAPPED AND ATTACKING under
    /// `controller` (Winota, Arni Metalbrow, Hans Eriksson, Yore-
    /// Tiller Nephilim). Same CR 508.3a posture as
    /// [`Self::CreateTokenTappedAttacking`].
    PutOntoBattlefieldTappedAttacking { target: ObjectId, controller: PlayerId },
    /// Create a commodity artifact token with its canonical activated
    /// ability already wired (Treasure, Clue, Food, Powerstone — and
    /// Incubator's bare entity, sans its transform activation which
    /// is still engine debt). The activation is stashed on the
    /// minted [`crate::objects::GameObject`]'s
    /// `intrinsic_activated_abilities` so
    /// [`crate::legal_actions::legal_actions`] can enumerate it and
    /// the engine can resolve it through the normal stack /
    /// mana-ability paths without a `CardRegistry` definition.
    ///
    /// Cards that already mint these tokens via plain
    /// [`Self::CreateToken`] continue to emit inert tokens — this
    /// new variant is the path forward; future card-gen and a
    /// catalog sweep can migrate the legacy ones over.
    CreateCommodityToken {
        controller: PlayerId,
        kind: CommodityToken,
        /// How many tokens to mint (e.g. Brass's Bounty mints one
        /// Treasure per land you control). `count: 0` is a no-op.
        count: u32,
    },
    CopySpell { target: ObjectId },
    /// CR 707.10 — like [`Self::CopySpell`], except an explicit `copier`
    /// creates, controls, and owns the copy ("The controller of target
    /// spell copies it", e.g. Meletis Charlatan).
    CopySpellFor { target: ObjectId, copier: PlayerId },
    /// "Create a token that's a copy of [permanent]": the player whose spell or
    /// ability is resolving creates the token, and so owns and controls it
    /// (CR 111.2), whoever controls the permanent copied.
    CopyPermanent { target: ObjectId },
    /// Like [`Self::CopyPermanent`], except `controller` creates the token
    /// ("that creature's controller creates a token that's a copy of that
    /// creature", e.g. Bramble Sovereign).
    CopyPermanentFor { target: ObjectId, controller: PlayerId },
    /// "Create a token that's a copy of [it], except it's an artifact in
    /// addition to its other types": [`Self::CopyPermanent`] with `types` too,
    /// which a copy of the token has as well (CR 707.9b). `target` can be a
    /// card that isn't on the battlefield ("a copy of the exiled card").
    CopyPermanentAs { target: ObjectId, types: crate::types::TypeLine },
    /// "Create a tapped token that's a copy of [it]": [`Self::CopyPermanent`],
    /// whose token enters tapped. It did not become tapped (CR 110.5b).
    CopyPermanentTapped { target: ObjectId },

    // --- cascade (CR 702.85) -----------------------------------------------
    /// Exile cards off the top of `controller`'s library until a
    /// nonland card with mana value strictly less than `source`'s
    /// mana value appears (or the library runs out). Prompt a may-cast
    /// for the hit (if any) via a [`crate::actions::ChoiceKind::YesNo`];
    /// on yes, cast the hit for free. All non-cast exiled cards go to
    /// the bottom of the library in seeded-random order.
    Cascade { source: ObjectId, controller: PlayerId },

    // --- counters ----------------------------------------------------------
    AddCounters { target: ObjectId, kind: CounterKind, count: u32 },
    RemoveCounters { target: ObjectId, kind: CounterKind, count: u32 },
    /// CR 702.111a — latch a permanent as renowned (Pass 3.3 Renown).
    /// No-op if `target` isn't a live object.
    BecomeRenowned { target: ObjectId },
    /// CR 701.25 — Proliferate. Phase 1 policy: apply to every
    /// eligible permanent and player (greedy maximum). Each chosen
    /// permanent gains one counter of each kind already on it; each
    /// chosen player gains one of each counter type they have.
    /// Agent-choice variant is deferred.
    Proliferate,
    /// Move up to `count` counters of `kind` from `from` to `to`.
    /// Only the actually-present count is moved — no counter is
    /// created out of thin air if `from` has fewer.
    MoveCounter { from: ObjectId, to: ObjectId, kind: CounterKind, count: u32 },

    // --- P/T and keywords (static until `duration`) ------------------------
    Pump {
        target: ObjectId,
        power: i32,
        toughness: i32,
        duration: Duration,
        keywords: Vec<KeywordAbility>,
    },
    /// "Creatures `controller` controls get +P/+T" (Glorious Anthem,
    /// Crusade). Layer 7c. `source` on the underlying
    /// [`crate::layers::ContinuousEffect`] is the sentinel
    /// [`crate::objects::NULL_OBJECT_ID`] — for permanent-based anthems
    /// that should expire when the emitter leaves the battlefield, the
    /// card's builder should register the continuous effect directly
    /// with the real source id and
    /// [`Duration::WhileSourceOnBattlefield`].
    Anthem {
        controller: PlayerId,
        power: i32,
        toughness: i32,
        duration: Duration,
    },
    /// "Target gains `keyword` until `duration`" (Swiftfoot Boots,
    /// Heroic Intervention's Indestructible grant). Layer 6.
    GrantKeyword {
        target: ObjectId,
        keyword: KeywordAbility,
        duration: Duration,
    },
    /// "Target creature can't be blocked [this turn]." Installs a
    /// [`crate::layers::ContinuousEffectKind::CantBeBlocked`] on the
    /// target; `combat::block_constraints` caps its blockers at 0.
    /// Use `Duration::EndOfTurn` for the common one-turn form. For the
    /// rarer static "~ can't be blocked" printed on a creature, the
    /// same effect with `Duration::WhileSourceOnBattlefield` works.
    CantBeBlocked {
        target: ObjectId,
        duration: Duration,
    },
    /// Install an arbitrary [`crate::layers::ContinuousEffect`] on
    /// the state. The escape hatch for permanent-based anthems and
    /// other static-ability effects whose source must be a specific
    /// object id (so cleanup at source-leave-battlefield works
    /// correctly). Prefer the narrower `Anthem`, `GrantKeyword`,
    /// etc. variants when they fit; reach for this only when you
    /// need [`Duration::WhileSourceOnBattlefield`] bound to a real
    /// permanent id.
    InstallContinuousEffect { effect: crate::layers::ContinuousEffect },

    /// Snapcaster-style: push a [`crate::actions::ChoiceKind::PickCards`]
    /// listing every instant or sorcery card currently in any
    /// graveyard, and grant Flashback (cost = printed mana cost) to
    /// whichever one the `controller` picks. Zero-candidate case
    /// degrades gracefully — the choice presents an empty list and
    /// the pick resolves to nothing. A choosing player may also
    /// decline to pick (min = 0) when the trigger is resolving with
    /// no legal target and the game has no effect to apply.
    GrantFlashbackToInstantOrSorceryInGraveyard {
        source: ObjectId,
        controller: PlayerId,
        duration: crate::layers::Duration,
    },

    /// "Target becomes P/T" (Humility, Turn to Frog, Song of the
    /// Damned). Layer 7b — overrides the base characteristic.
    SetBasePT {
        target: ObjectId,
        power: i32,
        toughness: i32,
        duration: Duration,
    },

    // --- stack manipulation ------------------------------------------------
    /// Counter the spell or ability with the given stack-entry id.
    Counter { target: ObjectId },
    /// Counter the spell or ability with the given stack-entry id; if a
    /// spell is countered this way, put it into `destination` instead of
    /// its owner's graveyard (Remand, Dissipate, Memory Lapse, Hinder).
    /// Respects CR 701.5f ("can't be countered" leaves the spell on the
    /// stack untouched) and CR 702.34a (Flashback's exile replacement
    /// overrides the alternate destination).
    CounterTo {
        target: ObjectId,
        destination: CounterDestination,
    },
    /// Cast `target` from its controller's hand without paying mana
    /// costs (Cascade, Discover). No-op if `target` isn't in the
    /// expected hand. Phase 1: no targets/modes chosen
    /// (TODO(decision)) — suitable for non-targeted spells; spells
    /// requiring targets resolve with empty selections and will
    /// CR 608.2b-counter themselves.
    CastFromHandFree {
        player: PlayerId,
        target: ObjectId,
    },
    /// Cast `target` from a graveyard (Flashback, Yawgmoth's Will,
    /// Snapcaster Mage enabler). No-op if `target` isn't in a
    /// graveyard. Same Phase 1 target/mode limitation as
    /// [`Self::CastFromHandFree`].
    CastFromGraveyard {
        player: PlayerId,
        target: ObjectId,
    },
    /// CR 702.33 — "Target instant or sorcery card in your graveyard
    /// gains flashback until end of turn; its flashback cost equals its
    /// mana cost" (Flashback the card; Recoup-class riders). Installs a
    /// layer-6 `Flashback(printed_cost)` grant keyed on `target` (the
    /// same mechanism Snapcaster Mage's ETB pick uses), so `legal_actions`
    /// then offers a flashback cast from the graveyard. No-op if `target`
    /// has no mana cost.
    GrantFlashback { target: ObjectId },
    /// Cast `target` from exile without paying its mana cost — the
    /// "exile [a card], then (you may) cast it without paying" pattern
    /// after the card has already been moved to exile (foretell
    /// finishers, "exile target card and cast it", Discover-style riders
    /// whose hit is parked in exile). No-op if `target` isn't in exile.
    /// Same Phase 1 target/mode limitation as [`Self::CastFromHandFree`];
    /// the cast is mandatory — wrap a "you may" in a yes/no choice.
    CastFromExileFree {
        player: PlayerId,
        target: ObjectId,
    },
    /// Exile `target`, a spell on the stack (Spell Queller, D18). Moving a
    /// spell is not countering it: a spell that can't be countered is
    /// exiled all the same, and no "countered" event fires. `link_to`
    /// stamps [`crate::objects::GameObject::linked_exile_source`] on the
    /// exiled card (CR 607), so the source's later ability can find it.
    /// No-op if `target` is no longer a spell on the stack.
    ExileSpell {
        target: ObjectId,
        link_to: Option<ObjectId>,
    },
    /// "Exile the top card of your library face down", linked to the
    /// ability's source (CR 607.2a; Bomat Courier): `player`'s top card is
    /// exiled face down and its
    /// [`crate::objects::GameObject::linked_exile_source`] is `link_to`,
    /// the source's battlefield id, which a second ability of that source
    /// reads back. No player may look at a card exiled face down unless an
    /// instruction allows it (CR 406.3), and none does here: the view and
    /// the information set hide it from both players, its owner included.
    /// No-op on an empty library.
    ExileTopFaceDownLinked {
        player: PlayerId,
        link_to: ObjectId,
    },
    /// "The card's owner may cast `object` without paying its mana cost"
    /// (CR 118.9, 608.2g): asks the owner, mid-resolution, through
    /// [`crate::actions::ChoiceKind::CastWithoutPaying`]. The effect that
    /// emits this checks first that a cast exists
    /// ([`crate::legal_actions::casts_without_paying`]), so the owner is
    /// never asked about a spell with no legal target. No-op if `object`
    /// has left exile.
    OfferCastWithoutPaying {
        object: ObjectId,
    },
    /// "Exile the top card of your library. You may cast that card. If you
    /// don't, `otherwise`." (Chandra, Torch of Defiance.) `player` exiles
    /// the card face up and is asked, mid-resolution, through
    /// [`crate::actions::ChoiceKind::CastDuringResolution`]: the cast is
    /// made during this resolution at the card's normal costs (CR
    /// 608.2g), with mana abilities available while the choice is open.
    /// `otherwise` runs when the card is not cast: the player declines, or
    /// the choice has no cast to offer (a land, no legal target, a casting
    /// restriction, too little mana), where declining is its only answer.
    /// With no card to exile `otherwise` runs at once: nothing was cast.
    /// The card stays in exile uncast, with no later permission.
    ExileTopMayCast {
        player: PlayerId,
        otherwise: Box<Effect>,
    },

    // --- state flip --------------------------------------------------------
    /// "Gain control of target permanent", with no end of its own. Adds a
    /// layer 2 effect, and the newest one decides
    /// ([`crate::layers::ContinuousEffectKind::ControlTarget`]). Not for
    /// "You control enchanted creature", which is a static ability
    /// ([`crate::layers::ContinuousEffect::attached_control`]).
    ChangeControl { target: ObjectId, new_controller: PlayerId },
    /// Threaten / Act of Treason — same as [`Self::ChangeControl`]
    /// but schedules a one-shot delayed trigger at the next end step
    /// that ends the effect it added; whichever control-changing effects
    /// are left then decide, and with none left the permanent goes back to
    /// the player it was under before. The caller pairs this with
    /// [`Self::Untap`] + [`Self::GrantKeyword`]`(Haste, EndOfTurn)` for the
    /// full Threaten suite. The end does nothing if the target has left the
    /// battlefield.
    ChangeControlEot { target: ObjectId, new_controller: PlayerId },
    /// End the control of `target` that the spell or ability `given_by` gave
    /// it: how [`Self::ChangeControlEot`] ends. Any other control-changing
    /// effect on `target` goes on.
    EndControl { target: ObjectId, given_by: ObjectId },
    Transform { target: ObjectId },
    Tap { target: ObjectId },
    Untap { target: ObjectId },
    /// CR 701.2 — Attach `equipment_or_aura` to `target`. Removes
    /// any prior attachment and wires the new one. No-op if either
    /// object is missing or if `target` has protection that the
    /// attacher's characteristics don't overcome.
    Attach { equipment_or_aura: ObjectId, target: ObjectId },

    /// CR 702.21a — Ward trigger resolution: push a
    /// [`crate::actions::ChoiceKind::PayOrDecline`] to `caster`. On
    /// decline, `counter_target` (the targeting spell/ability's stack
    /// entry id) is countered. If that has left the stack, there is nothing
    /// to counter and nothing is asked. Emitted by the synthesized Ward
    /// trigger handler ([`crate::engine::WARD_TRIGGER_ID_BASE`] dispatch).
    WardPrompt {
        caster: PlayerId,
        cost: crate::mana::ManaCost,
        counter_target: ObjectId,
    },
    /// Soft counter (Spell Pierce / Mana Leak / Miscast family):
    /// "counter `target` spell unless its controller pays `cost`".
    /// Resolves by pushing a [`crate::actions::ChoiceKind::PayOrDecline`]
    /// to the *targeted spell's controller* (looked up from the
    /// stack, so the generated resolver only supplies the spell id
    /// and the tax cost); declining counters `target`. No-op if
    /// `target` is no longer on the stack (it already resolved /
    /// was countered) — CR 608.2b illegal-target tolerance.
    CounterUnlessPays {
        target: ObjectId,
        cost: crate::mana::ManaCost,
    },

    /// "You may pay `cost`. If you do, `then`. (Otherwise, `else_effect`.)"
    ///
    /// Two-shape blocker for triggered abilities written
    /// "you may pay X. If you do, Y" (positive optional — `else_effect`
    /// is `None`) and "do Z unless you pay X" (penalty-with-escape —
    /// `then` is the empty effect, `else_effect` is the penalty).
    ///
    /// Pushes a [`crate::actions::ChoiceKind::OptionalCost`] to `chooser`
    /// and stashes the branches in
    /// [`crate::state::GameState::pending_choice_follow_up`]. The
    /// dispatcher auto-pays on `pay=true` then runs `then`; on
    /// `pay=false` it runs `else_effect`.
    ///
    /// Costs supported in v1: mana, life. Future: sacrifice, discard,
    /// exile-from-graveyard (each requires an inner `PickCards`).
    OptionalPayment {
        chooser: PlayerId,
        cost: crate::actions::OptionalPaymentKind,
        then: Box<Effect>,
        else_effect: Option<Box<Effect>>,
    },

    /// CR 608.2d — "`player` may `then`." (With optional "If they don't,
    /// `otherwise`.")
    ///
    /// Pushes a [`crate::actions::ChoiceKind::YesNo`] to `player` and stashes
    /// the branch(es) in [`crate::state::GameState::pending_choice_follow_up`]
    /// via [`crate::actions::ChoiceFollowUp::MayBranch`]. On `Yes`, `then` is
    /// prepended onto the parked resolution (preserving park-between-choices
    /// for multi-step or choice-posting branches such as "you may draw a card.
    /// If you do, discard a card"); on `No`, `otherwise` runs if present
    /// (no-op when `None`).
    ///
    /// Defensive: invalid or eliminated `player` no-ops cleanly.
    May {
        player: PlayerId,
        then: Box<Effect>,
        otherwise: Option<Box<Effect>>,
    },

    /// "[It] gains your choice of vigilance, lifelink, or hexproof": `chooser`
    /// picks one of `options` as this resolves (CR 608.2d), by the words given
    /// with it, and only that one happens. The mode of a modal ability is
    /// chosen as the ability goes on the stack, and is not this.
    ChooseOne { chooser: PlayerId, options: Vec<(String, Effect)> },

    /// CR 700.4 — "choose a color". Posts a [`crate::actions::ChoiceKind::ChooseColor`]
    /// to `chooser` mid-resolution; the chosen color is consumed by
    /// `follow_up` (e.g. install protection from the chosen color). Must
    /// execute mid-resolution (needs `currently_resolving`).
    ChooseColor {
        chooser: PlayerId,
        follow_up: Box<crate::actions::ChoiceFollowUp>,
    },

    /// CR 701.40 — "[Creature] explores." Reveal the top card of
    /// `player`'s library. If it's a land card, put it into their
    /// hand. Otherwise, put a +1/+1 counter on `target` and the
    /// controller may put the revealed card into their graveyard
    /// (else it stays on top). The "may put on graveyard" branch
    /// is dispatched through a `YesNo` ChoiceKind paired with a
    /// `ChoiceFollowUp::ExploreMayMill` stash.
    ///
    /// Defensive: missing target / empty library no-ops cleanly.
    Explore {
        player: PlayerId,
        target: ObjectId,
    },

    /// CR 701.49 — "Discover N." Exile cards off the top of
    /// `player`'s library until a nonland card with mana value ≤ N
    /// is exiled, then the controller casts it for free OR puts it
    /// into hand (YesNo prompt). The remaining exiled cards go to
    /// the bottom of the library in seeded-random order regardless
    /// of choice. If the library empties first, all exiled cards go
    /// to the bottom and no prompt is pushed.
    Discover {
        player: PlayerId,
        mana_value: u32,
    },

    /// CR 701.51 — "Incubate N." Create an Incubator artifact token
    /// (colorless, no P/T, subtype "Incubator") with `n` +1/+1
    /// counters and the printed "{2}: Transform this token"
    /// activated ability that flips it into a 0/0 Phyrexian artifact
    /// creature. v1: the token is minted with the correct subtype +
    /// counters; the transform activation is a documented engine
    /// gap (token activated abilities aren't dispatched yet). Cards
    /// using `Effect::Incubate` will produce a token that sits
    /// inert until the activation system lands — same posture as
    /// Treasure / Clue tokens.
    Incubate {
        controller: PlayerId,
        n: u32,
    },

    /// CR 701.46 — "Amass N" (or "Amass <Race> N"). If you control an
    /// Army, put `count` +1/+1 counters on it; otherwise create a 0/0
    /// black Army creature token (with the given `race_subtype`, e.g.
    /// Zombie/Goblin) and put `count` counters on it. The create-then-
    /// counter must be atomic — the new token's id isn't knowable from a
    /// separate effect — so this is a fused effect like [`Self::Incubate`].
    ///
    /// `army_subtype` / `race_subtype` are interned subtype handles the
    /// resolver supplies via `reg.interner().lookup(..)` (Effect::execute
    /// has no interner access; cf. the typed-token resolver pattern).
    /// If you already control several Armies the lowest object id is
    /// grown (Phase-1 deterministic pick; the player's free choice among
    /// multiple Armies is the only approximation).
    Amass {
        controller: PlayerId,
        count: u32,
        army_subtype: crate::types::SmallString,
        race_subtype: crate::types::SmallString,
    },

    /// "[Chooser] may choose any number of [filter] in [zone], then
    /// <action> them." The variable-count player choice that backs
    /// "return any number of Swamps you control to your hand" (Sweep),
    /// "discard any number of cards", "sacrifice any number of …",
    /// "exile any number of …". Posts a `ChoiceKind::PickCards { min: 0,
    /// max: <all matching> }` over the candidates and resolves it with
    /// the matching [`crate::actions::ChoiceFollowUp`]. Must execute
    /// inside a stack resolution (needs `currently_resolving`). Zero
    /// candidates is a clean no-op.
    ChooseAnyNumberFromZone {
        chooser: PlayerId,
        zone: Zone,
        filter: crate::targets::ObjectFilter,
        action: PickAction,
    },
    /// Exact-count sibling of [`Self::ChooseAnyNumberFromZone`] with
    /// the CHOICE redirected to any player — "destroy a nonartifact
    /// creature of THAT PLAYER's choice" (The Abyss), "each player
    /// sacrifices a permanent of their choice" shapes (one effect per
    /// player). `min` is clamped to however many candidates exist;
    /// min==max==1 renders "a … of their choice".
    ChooseNFromZone {
        chooser: PlayerId,
        zone: Zone,
        filter: crate::targets::ObjectFilter,
        min: u32,
        max: u32,
        action: PickAction,
    },

    /// "Exile the top `count` cards of your library. You may cast them this
    /// turn": spells only, no lands. "You may play them" is
    /// [`Self::ExileTopMayPlay`]. The cards that say so and still use this
    /// one, and can't play a land they exile, ask for more: for no cost, for
    /// as long as something lasts (A1.5nu).
    ImpulseExile { player: PlayerId, count: u32 },
    /// "Exile the top `count` cards of your library. Until [`until`], you may
    /// play them" (Dark-Dweller Oracle, Warehouse Thief), a land among them
    /// too. `player` is whose library it is and who may play them
    /// ([`crate::objects::GameObject::play_from_exile`]).
    ///
    /// [`until`]: crate::objects::PlayUntil
    ExileTopMayPlay { player: PlayerId, count: u32, until: PlayUntil },
    /// "Exile the top `count` cards of your library. Choose one of them. You
    /// may play that card this turn": the player chooses as this resolves
    /// (CR 608.2d), and the others can't be played. Otherwise as
    /// [`Self::ExileTopMayPlay`].
    ExileTopChooseOneToPlay { player: PlayerId, count: u32, until: PlayUntil },
    /// "Exile the top `count` cards of your library. You may play one of those
    /// cards this turn": any of them, until one is played. Otherwise as
    /// [`Self::ExileTopMayPlay`].
    ExileTopMayPlayOneOf { player: PlayerId, count: u32, until: PlayUntil },
    /// Oblivion Ring / Banishing Light: "exile target [permanent]
    /// until [source] leaves the battlefield" (the modern one-ability
    /// templating, CR 603.6e). Moves `target` to exile and stamps the
    /// post-move object with `exiled_with: source`; when `source`
    /// later leaves the battlefield, the zone-mover returns every
    /// linked object to the battlefield under its OWNER's control,
    /// immediately and without the stack (CR 610.3). No-op when
    /// `source` is no longer on the battlefield at resolution (the
    /// "jailer already left" ruling — the target is never exiled).
    ExileUntilSourceLeaves { source: ObjectId, target: ObjectId },

    /// CR 309 — "Venture into the dungeon." If `player` isn't in a
    /// dungeon, they enter the default dungeon's first room; otherwise
    /// they advance to a room connected to their current one. The
    /// entered room's effect fires; entering a terminal room completes
    /// the dungeon (position cleared). Branch choices are taken
    /// deterministically (first edge) — a documented Phase-1 gap. See
    /// [`crate::dungeon`].
    Venture { player: PlayerId },

    /// CR 711 — "Specialize": a creature becomes one of its five
    /// color-specialized faces. Emits [`GameEvent::Specialized`] so
    /// `TriggerCondition::SelfSpecializes` ("when this creature
    /// specializes") fires.
    ///
    /// **FIDELITY GAP**: the actual swap to a chosen colored back face
    /// (5-face card data + a color choice) isn't modeled — the event is
    /// emitted so the on-specialize triggers resolve, but the creature's
    /// characteristics are unchanged. Same posture as other
    /// data-heavy DFC approximations.
    Specialize { target: ObjectId },

    /// CR 201.4 — "name a card, then [target] reveals their hand and you
    /// exile all cards with that name from their hand, graveyard, and
    /// library; that player shuffles" (Lost Legacy, Necromentia,
    /// Memoricide, Cranial Extraction, Slaughter Games). `chooser` is
    /// the namer; `target` owns the searched zones (often an opponent;
    /// may equal `chooser`).
    ///
    /// **FIDELITY GAP**: the named card is chosen DETERMINISTICALLY by
    /// the engine (the most-copied name in `target`'s hand+graveyard+
    /// library, tie-broken by highest mana value then lowest name id) —
    /// CR has the player name it, but no card-name choice prompt is
    /// wired (same posture as Treasure's color choice). The disruption
    /// is faithful: every copy of the chosen card is removed and the
    /// library shuffled.
    NameCardAndExile { chooser: PlayerId, target: PlayerId },

    /// Grant `target` an arbitrary triggered ability for `duration`
    /// ("until end of turn, whenever ~ deals combat damage to a player,
    /// draw a card" — Warrior's Lesson; or a static grant). The card's
    /// resolver builds the [`crate::triggers::TriggeredAbilityDef`]
    /// (with its own `effect` fn) and hands it here; the engine stores
    /// it on the object and scans it alongside the printed triggers.
    /// The `ability.id` MUST be in the
    /// [`crate::triggers::GRANTED_TRIGGER_ID_BASE`] range so dispatch
    /// routes correctly. `EndOfTurn`-duration grants are removed at
    /// cleanup; the grant is also shed if the object changes zones.
    GrantTriggeredAbility {
        target: ObjectId,
        ability: Box<crate::triggers::TriggeredAbilityDef>,
        duration: crate::layers::Duration,
    },

    /// CR 702.176 — "Suspect" `target`. Sets the suspected flag on
    /// the creature; while suspected it has menace (`block_constraints`
    /// grants min_blockers=2) and can't block
    /// (`legal_actions::can_block` returns false). The flag is sticky
    /// until removed by another effect ("is no longer suspected" —
    /// not yet modeled). Defensive: missing target is a no-op.
    Suspect {
        target: ObjectId,
    },

    // --- mana / phases -----------------------------------------------------
    AddMana { player: PlayerId, mana: Vec<crate::mana::ManaUnit> },
    ExtraTurn { player: PlayerId },
    AdditionalCombatPhase,
    SkipNextPhase { player: PlayerId, phase: crate::turn::Phase },
    /// Azusa / Exploration — grant `player` `amount` additional land
    /// plays this turn (adds to both current remaining and per-turn
    /// base).
    PlayExtraLand { player: PlayerId, amount: u32 },
    /// Empty `player`'s mana pool immediately (CR 106.4 at phase
    /// boundaries; used here for card effects that dump pools).
    EmptyManaPool { player: PlayerId },
    /// Planeswalker ultimates and similar: create an emblem in the
    /// command zone carrying `emblem`'s abilities. Owner and
    /// controller are both `controller`.
    CreateEmblem { controller: PlayerId, emblem: EmblemDefinition },

    // --- choice-requiring (see module doc) ---------------------------------
    Search { player: PlayerId, zone: Zone, filter: ObjectFilter,
             destination: Zone, reveal: bool },
    Reanimate { player: PlayerId, filter: ObjectFilter, from_zone: Zone },
    /// "Put a [filter] card from your hand onto the battlefield"
    /// (Elvish Piper, Sneak Attack, Quicksilver Amulet riders, "you
    /// may put a creature card from your hand onto the battlefield
    /// tapped and attacking" is the TappedAttacking sibling). Posts a
    /// `PickCards{0,1}` over `player`'s OWN hand cards matching
    /// `filter` (owner-exact, unlike [`Self::Reanimate`] which is
    /// deliberately owner-broad for graveyards); the follow-up moves
    /// the pick onto the battlefield under `player`'s control,
    /// optionally tapped. No-op (no prompt) when nothing matches.
    PutFromHandOntoBattlefield {
        player: PlayerId,
        filter: ObjectFilter,
        tapped: bool,
    },
    /// "You may put a [filter] card from your hand onto the
    /// battlefield tapped and attacking" (Kaalia's kin, Ultra Magnus
    /// riders). The pick mirrors [`Self::PutFromHandOntoBattlefield`];
    /// the entry is the CR 508.3a fused path (silent tap, no
    /// CreatureAttacks event, defender = existing attackers' target).
    /// Outside combat the card enters tapped but does not attack.
    PutFromHandOntoBattlefieldTappedAttacking {
        player: PlayerId,
        filter: ObjectFilter,
    },
    /// Schedule an ARBITRARY delayed effect: "at the beginning of the
    /// next [end step / upkeep], [anything]" where the action isn't a
    /// canned [`DelayedAction`] variant (Quenchable Fire's delayed
    /// damage, Casey Jones' delayed discard, Aang's delayed
    /// transform). `effect` is a module-level effect fn — bake
    /// card-specific amounts into the fn; it receives the firing
    /// trigger (its `source`/`controller` are the scheduled values).
    /// Delayed-trigger effects dispatch through the stack-entry
    /// snapshot, so the fn runs even if `source` has left play.
    ScheduleDelayedEffect {
        source: ObjectId,
        controller: PlayerId,
        when: DelayedWhen,
        effect: crate::triggers::EffectFn,
    },
    /// [`Self::ScheduleDelayedEffect`] for a delayed ability that acts on
    /// another object: "this creature deals 1 damage to that creature at
    /// end of combat" (Sawtooth Ogre), "gain control of that creature at
    /// end of combat" (Tolarian Entrancer). `source` is the source of the
    /// ability that makes the delayed one and stays its source (CR
    /// 603.7e); `affected` is "that creature", which `effect` reads from
    /// [`crate::triggers::PendingTrigger::affected`]. The object is
    /// tracked by id: one that has left the battlefield by then is a new
    /// object, and `effect` has to find it gone (CR 400.7). An object this
    /// same resolution has already moved to exile, a graveyard or the
    /// battlefield is followed there as the ability is made (CR 400.7j), so
    /// "exile it, return it tapped at the beginning of the next end step" is
    /// an exile and this effect with the same id.
    ScheduleDelayedEffectOn {
        source: ObjectId,
        affected: ObjectId,
        controller: PlayerId,
        when: DelayedWhen,
        effect: crate::triggers::EffectFn,
    },
    /// Install an arbitrary [`crate::replacement::ReplacementEffect`]
    /// (Boon Reflection's life doubling, Kismet's opponents-enter-
    /// tapped, Hardened Scales-class counter modifiers) — the
    /// general surface behind the canned wrappers like
    /// [`Self::PreventDamage`]. `state.add_replacement_effect`
    /// assigns the id; set `effect.id` to 0.
    InstallReplacementEffect {
        effect: Box<crate::replacement::ReplacementEffect>,
    },
    /// Schedule a FLOATING REPEATING trigger window: "until [end of
    /// turn / your next turn], whenever [condition], [effect]"
    /// (Don't Move's tap-destroyer, Tamiyo Meets the Story Circle's
    /// attack-watcher, Nightmares and Daydreams' cast-watcher).
    /// `condition` is any [`crate::triggers::TriggerCondition`];
    /// `effect` a module-level effect fn; fires on EVERY match until
    /// the window lapses. Contrast [`Self::ScheduleDelayedEffect`]
    /// (one-shot, canned timing).
    ScheduleFloatingTrigger {
        source: ObjectId,
        controller: PlayerId,
        condition: crate::triggers::TriggerCondition,
        effect: crate::triggers::EffectFn,
        until: FloatingUntil,
    },
    /// "Choose a player. That player [does X]" (Spectral Searchlight's
    /// mana grant, Hama's exile pick, chosen-opponent riders). Posts a
    /// [`crate::actions::ChoiceKind::PickPlayer`] for `chooser` over
    /// living players (`opponents_only` excludes the chooser); the
    /// follow-up substitutes the picked player into `then` via
    /// [`Effect::for_player`] and executes it. Single-player games /
    /// no candidates: silently no-ops.
    ChoosePlayerThen {
        chooser: PlayerId,
        opponents_only: bool,
        then: Box<Effect>,
    },
    Sacrifice { player: PlayerId, filter: ObjectFilter, count: u32 },
    /// Its controller sacrifices this one permanent: a delayed "sacrifice
    /// it at the next end step", fading, vanishing. A sacrifice is not
    /// destruction, so indestructible and regeneration don't stop it, but
    /// an exile-instead replacement applies (A1.5bk). Nothing happens if
    /// the permanent has left the battlefield.
    SacrificePermanent { target: ObjectId },
    /// Pass 4.1 — Enlist (CR 702.151a). Posts the optional "tap a
    /// nonattacking creature you control without summoning sickness"
    /// choice for `enlister`; the follow-up taps it and adds its
    /// power to `enlister` until end of turn. No-op if no candidate.
    EnlistTap { enlister: ObjectId },
    /// Pass 4.1c — Devour (CR 702.82a). Posts the optional "sacrifice
    /// any number of creatures you control" choice for `devourer`;
    /// the follow-up sacrifices the picks and puts `per` × count
    /// +1/+1 counters on the devourer.
    DevourSacrifice { devourer: ObjectId, per: u8 },
    /// Pass 4.1d — Amplify (CR 702.37a). Posts the optional "reveal
    /// any number of hand cards sharing a creature type" choice for
    /// `amplifier`; the follow-up reveals the picks and puts `per` ×
    /// count +1/+1 counters on the amplifier.
    AmplifyReveal { amplifier: ObjectId, per: u8 },
    /// Pass 4.1e — Unleash (CR 702.96a). Posts the optional "enter
    /// with a +1/+1 counter?" choice for `creature` (modeled as a
    /// `PickCards{0,1}` over `[creature]` — pick self = yes).
    UnleashCounter { creature: ObjectId },
    /// Pass 4.2c — Provoke (CR 702.39a). Posts the optional "target a
    /// creature defending player controls" choice for `provoker`;
    /// the follow-up untaps the pick and records a must-block
    /// requirement (it blocks `provoker` this combat if able).
    ProvokeChoice { provoker: ObjectId },
    /// CR 701.20a — Search `player`'s library for a matching card, put
    /// it into hand, then shuffle. `reveal` adds a public-info mark.
    /// Phase 1 picks the first matching id (deterministic); TODO
    /// upgrade to an agent decision.
    TutorToHand {
        player: PlayerId,
        filter: ObjectFilter,
        reveal: bool,
    },
    /// Natural Order-style: search library for a matching card, put
    /// it onto the battlefield (optionally tapped), then shuffle.
    TutorToBattlefield {
        player: PlayerId,
        filter: ObjectFilter,
        tapped: bool,
    },
    /// Entomb / Buried Alive — CR 701.20a: search `player`'s library for
    /// a matching card, put it into the graveyard, then shuffle. `reveal`
    /// adds a public-info mark. Single-card (`min 0, max 1`) like
    /// [`Self::TutorToHand`]; "up to N" multi-tutors are a future
    /// generalization of the shared search-choice path.
    TutorToGraveyard {
        player: PlayerId,
        filter: ObjectFilter,
        reveal: bool,
    },

    /// CR 701.23 — one search of `player`'s library for several cards: up to
    /// two basic land cards, up to three cards with different names, a basic
    /// land card and a Shrine card. The player picks one card at a time and
    /// may stop; then every card found moves at once and the library is
    /// shuffled once. It is a single search for "whenever a player searches"
    /// however many cards it finds, which a row of `TutorTo*` is not.
    SearchLibrary {
        player: PlayerId,
        find: Vec<SearchFor>,
        /// "with different names": no two of the finds share one.
        different_names: bool,
    },

    // --- combat-like -------------------------------------------------------
    Fight { a: ObjectId, b: ObjectId },
    /// CR 701.15 — Goad `target`. Until `duration` expires, the creature
    /// attacks each combat if able and attacks a player other than
    /// `goader` if able; the legal-action enumerator and the declaration
    /// checker hold it to both. "Goad" lasts until the goader's next turn
    /// (701.15a): `Duration::UntilYourNextTurn(goader)`.
    Goad { target: ObjectId, goader: PlayerId, duration: Duration },
    /// Pacifism-style restriction: `target` can't attack until
    /// `duration` expires.
    ForbidAttacking { target: ObjectId, duration: Duration },
    /// "Target creature can't block" until `duration` expires
    /// (counterpart to [`Self::ForbidAttacking`]).
    ForbidBlocking { target: ObjectId, duration: Duration },
    /// Layer 6 — "Target loses all abilities" until `duration` expires
    /// (Ovinize / per-target Humility). Strips keyword abilities.
    LoseAllAbilities { target: ObjectId, duration: Duration },
    /// Layer 4 — "Target becomes a/an [types] in addition to its other
    /// types" (additive type overlay; "becomes an artifact", "is also a
    /// creature"). Pair with [`Self::SetBasePT`] for "becomes a 0/0
    /// creature in addition".
    AddType { target: ObjectId, types: crate::types::TypeLine, duration: Duration },
    /// Layer 5 — "Target becomes [colors]" (replaces the color set;
    /// pass the full intended set for multi-color "becomes").
    SetColor { target: ObjectId, colors: crate::types::ColorSet, duration: Duration },

    // --- composites --------------------------------------------------------
    /// Apply `effect` once per id in `targets`, substituting the id as
    /// the primary target where the inner effect names one.
    /// Substitution is handled by the caller at construction time —
    /// this variant simply iterates.
    ForEach { targets: Vec<ObjectId>, effect: Box<Effect> },
    Conditional { condition: Condition, then: Box<Effect>,
                  otherwise: Option<Box<Effect>> },
    Sequence(Vec<Effect>),
    /// CR 705 — "Flip a coin. If you win the flip, [win]. If you lose
    /// the flip, [lose]." A fair coin via the deterministic
    /// [`crate::state::GameState::rng_seed`] (replayable). Emits
    /// [`crate::events::GameEvent::CoinFlipped`], then executes the
    /// `win` branch on a win or the optional `lose` branch on a loss.
    /// For "flip a coin, if you lose [bad thing]" pass an empty `win`
    /// (e.g. `Box::new(Effect::Sequence(vec![]))`) and the `lose`
    /// branch.
    FlipCoin {
        player: PlayerId,
        win: Box<Effect>,
        lose: Option<Box<Effect>>,
    },
    /// CR 706 — "Roll a d`sides` (a fair die with faces 1..=`sides`)."
    /// Rolls via the deterministic [`crate::state::GameState::rng_seed`]
    /// (replayable), emits [`crate::events::GameEvent::DieRolled`], then
    /// executes the effect of the FIRST [`RollOutcome`] whose inclusive
    /// `[min, max]` range contains the result (AFR d20 outcome tables;
    /// `20` → its own bucket). Outcomes are tried in order; a result
    /// matching no range does nothing. A `sides` of 0 is a no-op.
    RollDie {
        player: PlayerId,
        sides: u32,
        outcomes: Vec<RollOutcome>,
    },
    /// CR 726.2 — "it becomes day" / "it becomes night". Introduces the
    /// day/night designation (or switches it). Once set, the engine's
    /// CR 726.4 turn-start transition keeps flipping it from last turn's
    /// spell activity. Read by `conditions::it_is_day` / `it_is_night`.
    SetDayNight { value: crate::turn::DayNight },
    /// CR 603.7 — schedule a one-shot delayed action on a *known*
    /// object id (a target the resolver already has). Covers the
    /// blink/flicker and dies-on-target rider family: "exile target
    /// creature, return it at the beginning of the next end step",
    /// "when that creature dies, …". Registers a [`DelayedTrigger`]
    /// internally; `source` is the object the delayed action acts on.
    /// The delayed trigger's source is the spell that is resolving, or
    /// the source of the ability that is (CR 603.7d, 603.7e): the engine
    /// takes it from the resolving stack entry, so `source` may be that
    /// card ("sacrifice it at end of combat") or another object ("exile
    /// target creature. Return it at the beginning of the next end
    /// step"), which is then what [`Self::DelayedActionOn`] calls
    /// `affected`. With [`DelayedWhen::ThisDies`] `source` is the object
    /// watched and stays the trigger's source.
    /// (Does not cover "create a token, sacrifice it at end of turn"
    /// — the token id isn't available to the resolver; that stays a
    /// documented GAP.)
    DelayedAction {
        source: ObjectId,
        controller: PlayerId,
        when: DelayedWhen,
        action: DelayedAction,
    },
    /// A [`Self::DelayedAction`] whose action falls on `affected` while
    /// `source` stays the source of the ability that made it (CR 603.7e):
    /// "whenever this creature blocks a creature, return that creature to
    /// its owner's hand at end of combat" is the blocker's delayed ability,
    /// controlled by the blocker's controller, about the attacker. The
    /// engine also produces it, for the object a resolving ability found
    /// its moved card became (CR 400.7e; A1.5bh, A1.5az). While a spell
    /// or an ability resolves, `source` is read from the resolving stack
    /// entry, as for [`Self::DelayedAction`].
    DelayedActionOn {
        source: ObjectId,
        affected: ObjectId,
        controller: PlayerId,
        when: DelayedWhen,
        action: DelayedAction,
    },

    /// "When you next cast a [kind] spell this turn, [rider]" — the
    /// Saga-chapter family (Summon: Brynhildr / Fenrir / G.F. Cerberus,
    /// Kumano Faces Kakkazan). Registers a one-shot end-of-turn-lapsing
    /// [`DelayedTrigger`] on the matching cast; permanent-directed
    /// riders (haste, +1/+1 counter) hop once more via
    /// [`DelayedWhen::SelfResolvesToPermanent`] so they act on the
    /// post-resolution battlefield object (CR 400.7 — new id), and
    /// quietly lapse if the spell is countered.
    NextCastThisTurn {
        controller: PlayerId,
        kind: NextCastKind,
        rider: NextCastRider,
    },

    /// "Whenever you cast a [kind] spell this turn, [rider]" — the
    /// REPEATING sibling of [`Self::NextCastThisTurn`] (Showdown of
    /// the Skalds, Battle of Frost and Fire, Summon: Good King Mog
    /// XII). Registers a delayed trigger with `fire_once: false` that
    /// lapses at end of turn; fires on EVERY matching cast until then.
    EachCastThisTurn {
        controller: PlayerId,
        kind: NextCastKind,
        rider: EachCastRider,
    },
}

/// Per-cast rider for [`Effect::EachCastThisTurn`]. Delayed triggers
/// carry no target requirements, so the "target …" riders pick
/// deterministically (lowest live id) — same punt as name-a-card.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EachCastRider {
    /// "put a +1/+1 counter on target creature you control" —
    /// deterministic: your lowest-id battlefield creature.
    PlusOneCounterOnYourCreature,
    /// "draw two cards, then discard a card".
    DrawTwoDiscardOne,
    /// "create a token copy of a non-Saga token you control" —
    /// deterministic: your lowest-id non-Saga battlefield token.
    CopyANonSagaTokenYouControl,
}

/// Spell shape for [`Effect::NextCastThisTurn`]. A small closed enum
/// (not an `ObjectFilter`) so the effect stays `Copy + Serialize`.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NextCastKind {
    Creature,
    InstantOrSorcery,
    /// "instant or sorcery spell with mana value N or less" (Gadwick's
    /// First Duel).
    InstantOrSorceryMaxCmc(u32),
    Noncreature,
    Any,
    /// "spell with mana value N or greater" (Battle of Frost and
    /// Fire's chapter III).
    AnyMinCmc(u32),
}

impl NextCastKind {
    /// The cast-spell filter this kind denotes (matched against the
    /// spell's stack object by `TriggerCondition::SpellCast`).
    pub fn to_filter(&self) -> ObjectFilter {
        match self {
            NextCastKind::Creature =>
                ObjectFilter::new().with_types(TypeLine::CREATURE.into()),
            NextCastKind::InstantOrSorcery =>
                ObjectFilter::new().with_types_any(
                    TypeLine(TypeLine::INSTANT | TypeLine::SORCERY)),
            NextCastKind::InstantOrSorceryMaxCmc(n) =>
                ObjectFilter::new()
                    .with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY))
                    .with_max_cmc(*n),
            NextCastKind::Noncreature =>
                ObjectFilter::new().without_types(TypeLine::CREATURE.into()),
            NextCastKind::Any => ObjectFilter::new(),
            NextCastKind::AnyMinCmc(n) =>
                ObjectFilter::new().with_min_cmc(*n),
        }
    }
}

/// What happens to the next matching cast for
/// [`Effect::NextCastThisTurn`].
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NextCastRider {
    /// "it gains haste (until end of turn)" — granted when the spell
    /// resolves into its battlefield permanent.
    GainsHaste,
    /// "that creature enters the battlefield with an additional +1/+1
    /// counter" — added on entry (on-entry trigger approximation of
    /// the enters-with replacement; same Phase-1 posture as the
    /// pre-mill intervening-if gates).
    EntersWithPlusOneCounter,
    /// "copy it" (instant/sorcery riders).
    Copy,
    /// "copy it twice".
    CopyTwice,
    /// "has cascade" (Sloppity Bilepiper): as it is cast, its cascade ability
    /// triggers (CR 702.85a), once for each such effect (CR 702.85c).
    Cascade,
}

/// How long a [`Effect::ScheduleFloatingTrigger`] window stays open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatingUntil {
    /// "Until end of turn, whenever …" — lapses at cleanup.
    EndOfTurn,
    /// "Until your next turn, whenever …" — lapses as the
    /// scheduling controller's turn begins.
    YourNextTurn,
}

/// When a [`Effect::DelayedAction`] fires.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DelayedWhen {
    /// "At the beginning of the next end step" (CR 514).
    NextEndStep,
    /// "At the beginning of the next turn's upkeep" (Lodestone Bauble,
    /// the next-upkeep rider family). Fires at the next upkeep that
    /// begins, whoever's turn it is — each turn has exactly one
    /// upkeep, so this IS the next turn's upkeep when scheduled
    /// mid-turn.
    NextUpkeep,
    /// "At end of combat": the beginning of the next end of combat step
    /// (CR 511.2), whoever's turn it is.
    NextEndOfCombat,
    /// "When that [object] dies."
    ThisDies,
    /// When the scheduled STACK object resolves into a battlefield
    /// permanent — matches the Stack→Battlefield `ZoneChange` of
    /// `source` itself. The registered trigger lapses at end of turn
    /// (a countered spell never resolves; its rider must not survive
    /// into later turns). The action fns read the post-move id from
    /// the firing event's `new_id`.
    SelfResolvesToPermanent,
}

impl DelayedWhen {
    /// The event a delayed trigger with this timing waits for.
    fn condition(self) -> crate::triggers::TriggerCondition {
        use crate::triggers::TriggerCondition;
        let step_begins = |step| TriggerCondition::StepBegins {
            step, whose: crate::targets::ControllerConstraint::Any,
        };
        match self {
            DelayedWhen::NextEndStep => step_begins(crate::turn::Step::End),
            DelayedWhen::NextUpkeep => step_begins(crate::turn::Step::Upkeep),
            DelayedWhen::NextEndOfCombat => step_begins(crate::turn::Step::EndCombat),
            DelayedWhen::ThisDies => TriggerCondition::SelfDies,
            DelayedWhen::SelfResolvesToPermanent =>
                TriggerCondition::Custom(cond_self_zone_to_battlefield),
        }
    }
}

/// What a [`Effect::DelayedAction`] does to its `source` when it
/// fires. The set is intentionally small and declarative so a
/// generated resolver can emit it without fn pointers.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DelayedAction {
    /// "Sacrifice it": the delayed ability's controller sacrifices the
    /// source. A player can sacrifice only a permanent they control
    /// (CR 701.21a), so nothing happens if it is another player's by then,
    /// or has left the battlefield. For "its controller sacrifices it" use
    /// [`Self::ItsControllerSacrifices`]; for "destroy it",
    /// [`Self::Destroy`].
    Sacrifice,
    /// "Its controller sacrifices it": whoever controls the source when
    /// the delayed ability resolves sacrifices it (Basalt Golem, Celestial
    /// Sword).
    ItsControllerSacrifices,
    /// "Destroy it": the source is destroyed, whoever controls it
    /// (CR 701.8), so indestructible and regeneration apply as for any
    /// destruction.
    Destroy,
    /// Exile the source.
    Exile,
    /// Return the source to its owner's hand.
    ReturnToHand,
    /// Return the captured object from exile to the battlefield.
    /// Pair with `Effect::ExileAndSchedule` to retain its new exile id;
    /// scheduling an action on its pre-exile id cannot find the card.
    ReturnFromExileToBattlefield,
    /// Return the captured exile object under the delayed ability's controller.
    ReturnFromExileUnderYourControl,
    /// Grant haste until end of turn to the RESOLVED permanent (reads
    /// the firing `ZoneChange`'s `new_id`; pair with
    /// [`DelayedWhen::SelfResolvesToPermanent`]). "When you next cast
    /// a creature spell this turn, it gains haste."
    GrantHasteUntilEndOfTurn,
    /// Put a +1/+1 counter on the RESOLVED permanent (same pairing).
    /// "…that creature enters the battlefield with an additional
    /// +1/+1 counter" — on-entry approximation of the replacement.
    EnterWithPlusOneCounter,
    /// The scheduled trigger's CONTROLLER draws a card. Schedule with
    /// `controller` = "that player" ("that player draws a card at the
    /// beginning of the next turn's upkeep" — Lodestone Bauble); pairs
    /// naturally with [`DelayedWhen::NextUpkeep`].
    ControllerDrawsCard,
}

// =============================================================================
// Execute
// =============================================================================

impl Effect {
    /// Calls `f` on this effect and on every effect nested in it: the
    /// branches of a choice or a condition, the steps of a sequence, the
    /// body of a loop. A delayed or floating effect is a function, called
    /// only when it comes due, and is not entered.
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Effect)) {
        f(self);
        match self {
            Effect::Sequence(steps) => steps.iter().for_each(|e| e.walk(f)),
            Effect::ForEach { effect, .. } => effect.walk(f),
            Effect::ExileTopMayCast { otherwise, .. } => otherwise.walk(f),
            Effect::ChoosePlayerThen { then, .. } => then.walk(f),
            Effect::ChooseOne { options, .. } => options.iter().for_each(|(_, e)| e.walk(f)),
            Effect::May { then, otherwise, .. } | Effect::Conditional { then, otherwise, .. } => {
                then.walk(f);
                if let Some(e) = otherwise { e.walk(f); }
            }
            Effect::OptionalPayment { then, else_effect, .. } => {
                then.walk(f);
                if let Some(e) = else_effect { e.walk(f); }
            }
            Effect::FlipCoin { win, lose, .. } => {
                win.walk(f);
                if let Some(e) = lose { e.walk(f); }
            }
            _ => {}
        }
    }

    /// The token this effect creates, when it is one of the effects that
    /// carry a [`TokenDefinition`].
    pub fn token_definition(&self) -> Option<&TokenDefinition> {
        match self {
            Effect::CreateToken { token, .. }
            | Effect::CreateTokenSacEot { token, .. }
            | Effect::CreateTokenTapped { token, .. }
            | Effect::CreateTokenAndAttach { token, .. }
            | Effect::CreateTokenTappedAttacking { token, .. }
            | Effect::CreateTokenTappedAttackingExileEoc { token, .. }
            | Effect::CreateTokenAttackingSacEoc { token, .. } => Some(token),
            _ => None,
        }
    }

    /// Return a clone of this effect with its single object target
    /// replaced by `id` — the per-iteration specialization used by
    /// [`Effect::ForEach`]. The canonical ForEach idiom nests an inner
    /// effect whose target is the [`crate::objects::NULL_OBJECT_ID`]
    /// placeholder (e.g. `AddCounters { target: NULL, .. }`); ForEach
    /// stamps the current id into it so "put a +1/+1 counter on EACH
    /// creature you control" actually touches each creature.
    ///
    /// Effects with no object target (GainLife / DrawCards / CreateToken
    /// / filter-based Sacrifice / …) are returned unchanged — for those,
    /// ForEach's run-once-per-id IS the intended semantics ("draw a card
    /// for each …" → N draws; "create a token for each …" → N tokens).
    /// EXHAUSTIVE by design (C-1): there is deliberately no `_` arm. When you
    /// add an `Effect` variant this match stops compiling — decide then whether
    /// its object target is stamped (add it to the stamp arm) or it passes
    /// through (add it to the passthrough arm). The old whitelist-plus-wildcard
    /// shape silently skipped every unlisted variant, which is exactly how the
    /// ForEach ~294-card silent no-op class happened.
    /// This effect pointed at `id`, the permanent a card has just become:
    /// [`Self::retargeted`], and a continuous effect to install takes `id`
    /// for its placeholder source and target as well. [`Effect::ForEach`]
    /// does not do the second.
    pub(crate) fn for_entered(&self, id: ObjectId) -> Effect {
        match self.retargeted(id) {
            Effect::InstallContinuousEffect { effect } => {
                Effect::InstallContinuousEffect { effect: effect.for_object(id) }
            }
            Effect::Sequence(effects) => {
                Effect::Sequence(effects.iter().map(|e| e.for_entered(id)).collect())
            }
            other => other,
        }
    }

    pub(crate) fn retargeted(&self, id: ObjectId) -> Effect {
        use crate::objects::NULL_OBJECT_ID;
        let mut e = self.clone();
        match &mut e {
            // Composites: recurse so "for each X, tap it AND pump it" works
            // (previously Sequence/Conditional bodies were never substituted —
            // a silent per-iteration no-op).
            Effect::Sequence(effects) => {
                for inner in effects.iter_mut() {
                    *inner = inner.retargeted(id);
                }
            }
            Effect::Conditional { then, otherwise, .. } => {
                *then = Box::new(then.retargeted(id));
                if let Some(o) = otherwise {
                    *o = Box::new(o.retargeted(id));
                }
            }
            Effect::ChooseOne { options, .. } => {
                for (_, option) in options.iter_mut() {
                    *option = option.retargeted(id);
                }
            }
            Effect::May { then, otherwise, .. } => {
                *then = Box::new(then.retargeted(id));
                if let Some(o) = otherwise {
                    *o = Box::new(o.retargeted(id));
                }
            }
            // The effects on one object: stamp the NULL placeholder with the
            // iteration id. ONLY the placeholder — a real id in the body is a
            // fixed target the author chose ("put a counter on ~ for each …"),
            // which the old unconditional stamp clobbered.
            leaf => {
                if let Some(target) = leaf.object_slot_mut() {
                    if *target == NULL_OBJECT_ID {
                        *target = id;
                    }
                }
            }
        }
        e
    }

    /// Player analog of [`Self::retargeted`]: clone this effect with
    /// its acting PLAYER swapped to `p` — the substitution step for
    /// [`Effect::ChoosePlayerThen`] ("choose a player; that player
    /// …"). Recurses through `Sequence` so multi-effect riders work.
    /// Variants without a player field pass through unchanged.
    /// EXHAUSTIVE by design (C-1), like [`Self::retargeted`]: no `_` arm, so a
    /// new variant is a compile error until it's classified. Every variant
    /// carrying a `player: PlayerId` field is swapped — that's the
    /// ChoosePlayerThen contract ("that player …") — and the old whitelist
    /// silently skipped Manifest / DigTopN / Search / Venture / ImpulseExile /
    /// ExtraTurn / … so those riders acted on the pre-set player instead of
    /// the chosen one.
    pub(crate) fn for_player(&self, p: PlayerId) -> Effect {
        let mut e = self.clone();
        match &mut e {
            // Player-acting variants: swap in the chosen player.
            Effect::DrawCards { player, .. }
            | Effect::Discard { player, .. }
            | Effect::Mill { player, .. }
            | Effect::Surveil { player, .. }
            | Effect::Scry { player, .. }
            | Effect::GainLife { player, .. }
            | Effect::LoseLife { player, .. }
            | Effect::GivePlayerCounters { player, .. }
            | Effect::GainEnergy { player, .. }
            | Effect::SetLifeTotal { player, .. }
            | Effect::AddMana { player, .. }
            | Effect::Sacrifice { player, .. }
            | Effect::Reanimate { player, .. }
            | Effect::PutFromHandOntoBattlefield { player, .. }
            | Effect::PutFromHandOntoBattlefieldTappedAttacking { player, .. }
            | Effect::TutorToHand { player, .. }
            | Effect::TutorToBattlefield { player, .. }
            | Effect::TutorToGraveyard { player, .. }
            | Effect::SearchLibrary { player, .. }
            | Effect::Manifest { player, .. }
            | Effect::Shuffle { player, .. }
            | Effect::DigTopN { player, .. }
            | Effect::DigTopNTo { player, .. }
            | Effect::RevealUntil { player, .. }
            | Effect::CastFromHandFree { player, .. }
            | Effect::CastFromGraveyard { player, .. }
            | Effect::CastFromExileFree { player, .. }
            | Effect::Explore { player, .. }
            | Effect::Discover { player, .. }
            | Effect::ImpulseExile { player, .. }
            | Effect::ExileTopMayPlay { player, .. }
            | Effect::ExileTopChooseOneToPlay { player, .. }
            | Effect::ExileTopMayPlayOneOf { player, .. }
            | Effect::ExileTopFaceDownLinked { player, .. }
            | Effect::Venture { player, .. }
            | Effect::ExtraTurn { player, .. }
            | Effect::SkipNextPhase { player, .. }
            | Effect::PlayExtraLand { player, .. }
            | Effect::EmptyManaPool { player, .. }
            | Effect::Search { player, .. }
            | Effect::FlipCoin { player, .. }
            | Effect::RollDie { player, .. } => *player = p,
            // NameCardAndExile's `target` IS a player (whose hand is exiled from).
            Effect::NameCardAndExile { target, .. } => *target = p,
            // Damage riders redirect to the chosen player.
            Effect::DealDamage { target, .. }
            | Effect::PreventDamage { target, .. } => {
                *target = DamageTarget::Player(p);
            }
            // Composites: recurse so multi-effect and conditional riders work.
            Effect::Sequence(effects) => {
                for inner in effects.iter_mut() {
                    *inner = inner.for_player(p);
                }
            }
            // "That player exiles … may cast … if they don't": the rider is
            // that player's too.
            Effect::ExileTopMayCast { player, otherwise } => {
                *player = p;
                **otherwise = otherwise.for_player(p);
            }
            Effect::CopySpellFor { copier, .. } => {
                *copier = p;
            }
            Effect::CopyPermanentFor { controller, .. } => {
                *controller = p;
            }
            Effect::Conditional { then, otherwise, .. } => {
                *then = Box::new(then.for_player(p));
                if let Some(o) = otherwise {
                    *o = Box::new(o.for_player(p));
                }
            }
            Effect::ChooseOne { chooser, options } => {
                *chooser = p;
                for (_, option) in options.iter_mut() {
                    *option = option.for_player(p);
                }
            }
            Effect::May { player, then, otherwise } => {
                *player = p;
                *then = Box::new(then.for_player(p));
                if let Some(o) = otherwise {
                    *o = Box::new(o.for_player(p));
                }
            }
            // Explicit passthrough: no acting-player field.
            Effect::DealDamageDivided { .. }
            | Effect::RedirectDamage { .. }
            | Effect::PreventDamageFrom { .. }
            | Effect::Regenerate { .. }
            | Effect::DestroyPermanent { .. }
            | Effect::SacrificePermanent { .. }
            | Effect::ExilePermanent { .. }
            | Effect::ExileAndSchedule { .. }
            | Effect::ReturnFromExileUnderControl { .. }
            | Effect::ReturnToHand { .. }
            | Effect::PutOnTopOfLibrary { .. }
            | Effect::PutOnBottomOfLibrary { .. }
            | Effect::ReturnFromGraveyardToBattlefield { .. }
            | Effect::ReturnFromExileToBattlefield { .. }
            | Effect::ReturnFromGraveyardWithCounters { .. }
            | Effect::ReturnFromGraveyardAs { .. }
            | Effect::ReturnFromExileAs { .. }
            | Effect::ReturnFromGraveyardToHand { .. }
            | Effect::ExileFromGraveyard { .. }
            | Effect::PutOntoBattlefieldTappedAttacking { .. }
            | Effect::CreateToken { .. }
            | Effect::CreateTokenSacEot { .. }
            | Effect::CreateTokenTapped { .. }
            | Effect::CreateTokenAndAttach { .. }
            | Effect::CreateTokenTappedAttacking { .. }
            | Effect::CreateTokenTappedAttackingExileEoc { .. }
            | Effect::CreateTokenAttackingSacEoc { .. }
            | Effect::CreateCommodityToken { .. }
            | Effect::Cascade { .. }
            | Effect::CopySpell { .. }
            | Effect::CopyPermanent { .. }
            | Effect::CopyPermanentAs { .. }
            | Effect::CopyPermanentTapped { .. }
            | Effect::AddCounters { .. }
            | Effect::RemoveCounters { .. }
            | Effect::BecomeRenowned { .. }
            | Effect::Proliferate
            | Effect::MoveCounter { .. }
            | Effect::Pump { .. }
            | Effect::Anthem { .. }
            | Effect::GrantKeyword { .. }
            | Effect::CantBeBlocked { .. }
            | Effect::InstallContinuousEffect { .. }
            | Effect::GrantFlashbackToInstantOrSorceryInGraveyard { .. }
            | Effect::SetBasePT { .. }
            | Effect::Counter { .. }
            | Effect::CounterTo { .. }
            | Effect::GrantFlashback { .. }
            | Effect::ChangeControl { .. }
            | Effect::ChangeControlEot { .. }
            | Effect::EndControl { .. }
            | Effect::Transform { .. }
            | Effect::Tap { .. }
            | Effect::Untap { .. }
            | Effect::Attach { .. }
            | Effect::WardPrompt { .. }
            | Effect::CounterUnlessPays { .. }
            | Effect::OptionalPayment { .. }
            | Effect::ChooseColor { .. }
            | Effect::Incubate { .. }
            | Effect::Amass { .. }
            | Effect::ChooseAnyNumberFromZone { .. }
            | Effect::ChooseNFromZone { .. }
            | Effect::ExileUntilSourceLeaves { .. }
            | Effect::Specialize { .. }
            | Effect::GrantTriggeredAbility { .. }
            | Effect::Suspect { .. }
            | Effect::AdditionalCombatPhase
            | Effect::CreateEmblem { .. }
            | Effect::ScheduleDelayedEffect { .. }
            | Effect::ScheduleDelayedEffectOn { .. }
            | Effect::InstallReplacementEffect { .. }
            | Effect::ScheduleFloatingTrigger { .. }
            | Effect::ChoosePlayerThen { .. }
            | Effect::EnlistTap { .. }
            | Effect::DevourSacrifice { .. }
            | Effect::AmplifyReveal { .. }
            | Effect::UnleashCounter { .. }
            | Effect::ProvokeChoice { .. }
            | Effect::Fight { .. }
            | Effect::Goad { .. }
            | Effect::ForbidAttacking { .. }
            | Effect::ForbidBlocking { .. }
            | Effect::LoseAllAbilities { .. }
            | Effect::AddType { .. }
            | Effect::SetColor { .. }
            | Effect::ForEach { .. }
            | Effect::SetDayNight { .. }
            | Effect::DelayedAction { .. }
            | Effect::DelayedActionOn { .. }
            | Effect::NextCastThisTurn { .. }
            | Effect::ExileSpell { .. }
            | Effect::OfferCastWithoutPaying { .. }
            | Effect::EachCastThisTurn { .. } => {}
        }
        e
    }

    /// The permanent this effect takes off the battlefield, with the kind
    /// of removal, for the per-object removals card code strings together
    /// to say "all" (A1.5bp). A `ForEach` of one of these is a simultaneous
    /// departure, in the resolver and out of it. `None` for every
    /// other effect, including the removals that pick their objects through
    /// a choice: those leave together in the choice's follow-up.
    pub(crate) fn battlefield_removal(&self) -> Option<(std::mem::Discriminant<Effect>, ObjectId)> {
        let id = match self {
            Effect::DestroyPermanent { target }
            | Effect::ExilePermanent { target }
            | Effect::ExileAndSchedule { target, .. }
            | Effect::ReturnToHand { target }
            | Effect::PutOnTopOfLibrary { target }
            | Effect::PutOnBottomOfLibrary { target }
            | Effect::ExileUntilSourceLeaves { target, .. }
            | Effect::SacrificePermanent { target } => *target,
            _ => return None,
        };
        Some((std::mem::discriminant(self), id))
    }

    /// Apply this effect to `state`.
    ///
    /// Defensive against missing objects: if a named target has left
    /// the arena or changed zones, the effect silently no-ops on that
    /// target rather than panicking. This matches CR 608.2b's
    /// "illegal targets are skipped" principle — resolution-time
    /// target recheck happens in [`crate::stack`], but execute still
    /// needs to tolerate late-breaking state changes (e.g. another
    /// effect earlier in a Sequence removed this one's target).
    pub fn execute(&self, state: &mut GameState) {
        if state.pending_choice.is_some() {
            state.entry_continuations.push_back(crate::entry::EntryContinuation::Effect(Box::new(self.clone())));
            return;
        }
        // CR 400.7j: an effect that moves or returns a card which this same
        // resolution moved to a public zone finds the object it became
        // there ("exile target creature, then return it to the battlefield").
        if let Some(old) = self.card_it_moves() {
            if let Some(found) = state.moved_in_this_resolution(old) {
                let mut this = self.clone();
                if let Some(target) = this.card_it_moves_mut() { *target = found; }
                return this.execute(state);
            }
        }
        // CR 400.7j, once the card is back: an effect on one object acts on
        // the permanent its card has become, when this same resolution moved
        // the card and it is on the battlefield now ("return target creature
        // card to the battlefield. It gains haste", "exile target creature,
        // then return it. Put a +1/+1 counter on it").
        if let Some(old) = self.object_slot().copied() {
            if !self.reads_last_known() {
                if let Some(found) = state.became_this_resolution(old) {
                    let mut this = self.clone();
                    if let Some(target) = this.object_slot_mut() { *target = found; }
                    return this.execute(state);
                }
            }
        }
        match self {
            // --- damage / life -------------------------------------------
            Effect::DealDamage { source, target, amount } => {
                state.deal_damage(*source, *target, *amount, /*combat=*/ false);
            }
            Effect::DealDamageDivided { source, targets, total } => {
                let n = targets.len() as u32;
                if n == 0 || *total == 0 { return; }
                let base = *total / n;
                let rem = *total % n;
                for (i, t) in targets.iter().enumerate() {
                    // Earliest targets absorb the remainder (a legal,
                    // deterministic division — see the variant's docs).
                    let amount = base + if (i as u32) < rem { 1 } else { 0 };
                    if amount == 0 { continue; }
                    state.deal_damage(*source, *t, amount, /*combat=*/ false);
                }
            }
            Effect::GainEnergy { player, amount } => {
                if !valid_player(state, *player) || *amount == 0 { return; }
                state.player_mut(*player).energy += *amount;
            }
            Effect::GainLife { player, amount } => {
                // Single choke point — life-gain replacements (Boon
                // Reflection) apply inside.
                state.gain_life(*player, *amount);
            }
            Effect::LoseLife { player, amount } => {
                lose_life(state, *player, *amount);
            }
            Effect::GivePlayerCounters { player, kind, count } => {
                if !valid_player(state, *player) || *count == 0 { return; }
                state.place_counters(
                    crate::replacement::CounterTarget::Player(*player),
                    *kind,
                    *count,
                );
            }
            Effect::SetLifeTotal { player, amount } => {
                if !valid_player(state, *player) { return; }
                let old = state.player(*player).life;
                state.player_mut(*player).life = *amount as i32;
                state.emit(GameEvent::LifeSet {
                    player: *player, old, new_total: *amount as i32,
                });
            }
            Effect::PreventDamage { target, amount, duration } => {
                use crate::replacement::{
                    ReplacementCondition, ReplacementEffect, ReplacementKind,
                };
                let kind = match amount {
                    None => ReplacementKind::PreventAllDamage,
                    Some(n) => ReplacementKind::PreventDamageUpTo(*n),
                };
                state.add_replacement_effect(ReplacementEffect {
                    state_gate: None,
                    source: crate::objects::NULL_OBJECT_ID,
                    id: 0,
                    condition: ReplacementCondition::WouldDealDamageToSpecific {
                        target: *target,
                    },
                    kind,
                    is_self_replacement: false,
                    duration: *duration,
                });
            }
            Effect::RedirectDamage { from, to, duration } => {
                use crate::replacement::{
                    ReplacementCondition, ReplacementEffect, ReplacementKind,
                };
                state.add_replacement_effect(ReplacementEffect {
                    state_gate: None,
                    source: crate::objects::NULL_OBJECT_ID,
                    id: 0,
                    condition: ReplacementCondition::WouldDealDamageToSpecific {
                        target: *from,
                    },
                    kind: ReplacementKind::RedirectDamageTo(*to),
                    is_self_replacement: false,
                    duration: *duration,
                });
            }
            Effect::PreventDamageFrom { source_filter, target_filter, amount, duration } => {
                use crate::replacement::{
                    ReplacementCondition, ReplacementEffect, ReplacementKind,
                };
                let kind = match amount {
                    None => ReplacementKind::PreventAllDamage,
                    Some(n) => ReplacementKind::PreventDamageUpTo(*n),
                };
                state.add_replacement_effect(ReplacementEffect {
                    state_gate: None,
                    source: crate::objects::NULL_OBJECT_ID,
                    id: 0,
                    condition: ReplacementCondition::WouldDealDamage {
                        combat: None,
                        source_filter: source_filter.clone(),
                        target_filter: target_filter.clone(),
                    },
                    kind,
                    is_self_replacement: false,
                    duration: *duration,
                });
            }
            Effect::Regenerate { target } => {
                install_regenerate_shield(state, *target);
            }
            Effect::Manifest { player } => {
                manifest_top_of_library(state, *player);
            }

            // --- card flow -----------------------------------------------
            Effect::DrawCards { player, count } => {
                if !valid_player(state, *player) { return; }
                for _ in 0..*count { state.draw_one_card(*player); }
            }
            Effect::Discard { player, count, choice } => {
                discard_cards(state, *player, *count, choice);
            }
            Effect::Mill { player, count } => {
                for _ in 0..*count { mill_one_card(state, *player); }
            }

            // --- zone changes --------------------------------------------
            Effect::DestroyPermanent { target } => {
                // CR 702.12b — Indestructible permanents ignore "destroy"
                // effects. One of several destroyed at once is asked as it
                // was before the first of them left, when the lord that is
                // destroyed with it still gave it the keyword.
                let indestructible = match state.staged_departures.get(target) {
                    Some(staged) => staged.characteristics.keywords.contains(&KeywordAbility::Indestructible),
                    None => state.has_keyword(*target, &KeywordAbility::Indestructible),
                };
                if indestructible { return; }
                // Destruction, through the death replacements, so a
                // regeneration shield or an exile-instead applies
                // (A1.5bk).
                if state.objects.get(*target).is_some_and(|o| o.zone.is_battlefield()) {
                    state.put_into_graveyard_dying(*target,
                        crate::replacement::DeathKind::Destruction,
                        MoveCause::SpellResolution);
                } else if let Some(owner) = owner_of(state, *target) {
                    state.move_object_to_zone(*target, Zone::Graveyard(owner),
                        MoveCause::SpellResolution);
                }
            }
            Effect::SacrificePermanent { target } => {
                let Some(controller) = state.objects.get(*target)
                    .filter(|o| o.zone.is_battlefield())
                    .map(|o| o.controller) else { return; };
                state.emit(GameEvent::Sacrifice { player: controller, object_id: *target });
                state.put_into_graveyard_dying(*target,
                    crate::replacement::DeathKind::Other, MoveCause::SpellResolution);
            }
            Effect::ExilePermanent { target } => {
                state.move_object_to_zone(*target, Zone::Exile, MoveCause::SpellResolution);
            }
            Effect::ExileAndSchedule { target, source, controller, when, action } => {
                if !valid_player(state, *controller) { return; }
                if !state.objects.get(*target).is_some_and(|o| o.zone.is_battlefield()) { return; }
                if let Some(exiled) = state.move_object_to_zone(*target, Zone::Exile, MoveCause::SpellResolution) {
                    if state.objects.get(exiled).is_some_and(|o| o.zone == Zone::Exile) {
                        install_delayed_action(state, *source, Some(exiled), *controller, *when, *action);
                    }
                }
            }
            Effect::ReturnToHand { target } => {
                if let Some(owner) = owner_of(state, *target) {
                    state.move_object_to_zone(*target, Zone::Hand(owner),
                        MoveCause::SpellResolution);
                }
            }
            Effect::PutOnTopOfLibrary { target } => {
                if let Some(owner) = owner_of(state, *target) {
                    // move_object_to_zone re-ids the object and
                    // appends it to the library's bottom; lift it
                    // back to the top using the NEW id it returns.
                    if let Some(new_id) = state.move_object_to_zone(
                        *target, Zone::Library(owner),
                        MoveCause::SpellResolution)
                    {
                        state.put_on_top_of_library(new_id, owner);
                    }
                }
            }
            Effect::PutOnBottomOfLibrary { target } => {
                if let Some(owner) = owner_of(state, *target) {
                    // move_object_to_zone appends to the library's
                    // bottom under a fresh id — that's what we want.
                    state.move_object_to_zone(*target, Zone::Library(owner),
                        MoveCause::SpellResolution);
                }
            }
            Effect::ReturnFromGraveyardToBattlefield { target } => {
                let Some(obj) = state.objects.get(*target) else { return; };
                if !matches!(obj.zone, Zone::Graveyard(_)) { return; }
                state.move_object_to_zone(
                    *target, Zone::Battlefield, MoveCause::SpellResolution);
            }
            Effect::ReturnFromExileToBattlefield { target } => {
                let Some(obj) = state.objects.get(*target) else { return; };
                if obj.zone != Zone::Exile { return; }
                state.move_object_to_zone(
                    *target, Zone::Battlefield, MoveCause::SpellResolution);
            }
            Effect::ReturnFromExileUnderControl { target, controller } => {
                if !valid_player(state, *controller) { return; }
                let Some(obj) = state.objects.get(*target) else { return; };
                if obj.zone != Zone::Exile { return; }
                state.enter_battlefield(crate::entry::BattlefieldEntry::new(
                    *target, *controller, MoveCause::SpellResolution));
            }
            Effect::ReturnFromGraveyardWithCounters { target, kind, count } => {
                let Some(obj) = state.objects.get(*target) else { return; };
                if !matches!(obj.zone, Zone::Graveyard(_)) { return; }
                let mut entry = crate::entry::BattlefieldEntry::new(*target, obj.controller, MoveCause::SpellResolution);
                entry.counters.push((*kind, *count));
                state.enter_battlefield(entry);
            }
            Effect::ReturnFromGraveyardAs { target, controller, tapped, transformed, counters, becomes }
            | Effect::ReturnFromExileAs { target, controller, tapped, transformed, counters, becomes } => {
                let from_exile = matches!(self, Effect::ReturnFromExileAs { .. });
                let Some(obj) = state.objects.get(*target) else { return; };
                let there = if from_exile { obj.zone == Zone::Exile } else { matches!(obj.zone, Zone::Graveyard(_)) };
                if !there { return; }
                if *transformed && obj.back_face_characteristics.is_none() { return; }
                let controller = controller.unwrap_or(obj.owner);
                if !valid_player(state, controller) { return; }
                let mut entry = crate::entry::BattlefieldEntry::new(*target, controller, MoveCause::SpellResolution);
                entry.tapped = *tapped;
                entry.transformed = *transformed;
                entry.counters.clone_from(counters);
                entry.becomes.clone_from(becomes);
                state.enter_battlefield(entry);
            }
            Effect::ReturnFromGraveyardToHand { target } => {
                let Some(obj) = state.objects.get(*target) else { return; };
                if !matches!(obj.zone, Zone::Graveyard(_)) { return; }
                let owner = obj.owner;
                state.move_object_to_zone(
                    *target, Zone::Hand(owner), MoveCause::SpellResolution);
            }
            Effect::ExileFromGraveyard { target } => {
                let Some(obj) = state.objects.get(*target) else { return; };
                if !matches!(obj.zone, Zone::Graveyard(_)) { return; }
                state.move_object_to_zone(
                    *target, Zone::Exile, MoveCause::SpellResolution);
            }

            // --- library manipulation ------------------------------------
            Effect::Shuffle { player } => {
                if !valid_player(state, *player) { return; }
                state.shuffle_library(*player);
            }
            Effect::Scry { player, count } => {
                if !valid_player(state, *player) || *count == 0 { return; }
                let lib_len = state.player(*player).library_top_to_bottom.len();
                let actual = (*count as usize).min(lib_len);
                if actual == 0 {
                    // Empty library — emit Scry(0) for observability
                    // and skip the choice entirely (no cards to order).
                    state.emit(GameEvent::Scry { player: *player, count: 0 });
                    return;
                }
                let cards: Vec<ObjectId> = state.player(*player)
                    .library_top_to_bottom
                    .iter()
                    .take(actual)
                    .copied()
                    .collect();
                state.emit(GameEvent::Scry {
                    player: *player, count: actual as u32,
                });
                let stack_entry = state.currently_resolving
                    .expect("Effect::Scry: no currently_resolving stack \
                             entry — Scry must execute inside a stack \
                             resolution (set state.currently_resolving \
                             = Some(entry.id) before calling execute)");
                state.push_pending_choice(
                    *player,
                    crate::actions::ChoiceContext::ResolvingStack(stack_entry),
                    crate::actions::ChoiceKind::OrderCards {
                        cards,
                        allowed: vec![
                            crate::actions::CardDestination::TopOfLibrary,
                            crate::actions::CardDestination::BottomOfLibrary,
                        ],
                    },
                );
            }
            Effect::Surveil { player, count } => {
                if !valid_player(state, *player) || *count == 0 { return; }
                let lib_len = state.player(*player).library_top_to_bottom.len();
                let actual = (*count as usize).min(lib_len);
                if actual == 0 {
                    state.emit(GameEvent::Surveil { player: *player, count: 0 });
                    return;
                }
                let cards: Vec<ObjectId> = state.player(*player)
                    .library_top_to_bottom
                    .iter()
                    .take(actual)
                    .copied()
                    .collect();
                state.emit(GameEvent::Surveil {
                    player: *player, count: actual as u32,
                });
                let stack_entry = state.currently_resolving
                    .expect("Effect::Surveil: no currently_resolving stack \
                             entry — Surveil must execute inside a stack \
                             resolution");
                state.push_pending_choice(
                    *player,
                    crate::actions::ChoiceContext::ResolvingStack(stack_entry),
                    crate::actions::ChoiceKind::OrderCards {
                        cards,
                        allowed: vec![
                            crate::actions::CardDestination::TopOfLibrary,
                            crate::actions::CardDestination::Graveyard,
                        ],
                    },
                );
            }
            Effect::DigTopN { player, count, filter, rest } => {
                dig_top_n_impl(
                    state, *player, *count, filter.as_ref(),
                    0, 1, DigDest::Hand, *rest,
                );
            }
            Effect::DigTopNTo { player, count, filter, min, max, dest, rest } => {
                dig_top_n_impl(
                    state, *player, *count, filter.as_ref(),
                    *min, *max, *dest, *rest,
                );
            }
            Effect::RevealUntil { player, filter, found_dest, rest, max_reveal } => {
                reveal_until(state, *player, filter, *found_dest, *rest, *max_reveal);
            }

            // --- tokens / copies -----------------------------------------
            Effect::CreateToken { controller, token } => {
                create_token(state, *controller, token);
            }
            Effect::CreateTokenTapped { controller, token } => {
                create_token_impl(state, *controller, token, true);
            }
            Effect::CreateTokenAndAttach { controller, token, attachment } => {
                let made = create_token(state, *controller, token);
                if let Some(&tok) = made.first() {
                    if state.objects.get(*attachment).is_some_and(|o| o.zone.is_battlefield()) {
                        attach(state, *attachment, tok);
                    }
                }
            }
            Effect::CreateTokenTappedAttacking { controller, token } => {
                for new_id in create_token(state, *controller, token) {
                    enter_tapped_attacking(state, new_id, *controller);
                }
            }
            Effect::CreateTokenTappedAttackingExileEoc { source, controller, token, supertypes } => {
                for new_id in create_token(state, *controller, token) {
                    if let Some(obj) = state.objects.get_mut(new_id) {
                        obj.characteristics.supertypes = *supertypes;
                    }
                    enter_tapped_attacking(state, new_id, *controller);
                    install_delayed_action(
                        state, *source, Some(new_id), *controller,
                        DelayedWhen::NextEndOfCombat, DelayedAction::Exile);
                }
            }
            Effect::CreateTokenAttackingSacEoc { source, controller, token, tapped } => {
                for new_id in create_token(state, *controller, token) {
                    enter_attacking(state, new_id, *controller, *tapped);
                    install_delayed_action(
                        state, *source, Some(new_id), *controller,
                        DelayedWhen::NextEndOfCombat, DelayedAction::Sacrifice);
                }
            }
            Effect::PutOntoBattlefieldTappedAttacking { target, controller } => {
                if !can_receive_control(state, *controller) { return; }
                let mut entry = crate::entry::BattlefieldEntry::new(*target, *controller, MoveCause::AbilityResolution);
                entry.attacking = true;
                state.enter_battlefield(entry);
            }
            Effect::CreateTokenSacEot { controller, token } => {
                for new_id in create_token(state, *controller, token) {
                    let (source, affected) = delayed_parties(state, new_id, None, DelayedWhen::NextEndStep);
                    install_delayed_action(
                        state, source, affected, *controller,
                        DelayedWhen::NextEndStep, DelayedAction::Sacrifice);
                }
            }
            Effect::CreateCommodityToken { controller, kind, count } => {
                for _ in 0..*count {
                    let (token, activations) = commodity_token_spec(*kind);
                    for new_id in create_token(state, *controller, &token) {
                        if let Some(obj) = state.objects.get_mut(new_id) {
                            obj.intrinsic_activated_abilities = activations.clone();
                            obj.commodity = Some(*kind);
                        }
                    }
                }
            }
            Effect::CopySpell { target } => {
                copy_spell_on_stack(state, *target, None);
            }
            Effect::CopySpellFor { target, copier } => {
                copy_spell_on_stack(state, *target, Some(*copier));
            }
            Effect::CopyPermanent { target } => {
                // TODO(decision): copies may choose to enter tapped,
                // token/nontoken, etc. For Phase 1 we produce a token
                // copy with the same characteristics.
                copy_permanent(state, *target, None, Default::default(), false);
            }
            Effect::CopyPermanentAs { target, types } => {
                copy_permanent(state, *target, None, *types, false);
            }
            Effect::CopyPermanentTapped { target } => {
                copy_permanent(state, *target, None, Default::default(), true);
            }
            Effect::CopyPermanentFor { target, controller } => {
                copy_permanent(state, *target, Some(*controller), Default::default(), false);
            }
            Effect::Cascade { source, controller } => {
                cascade_resolve(state, *source, *controller);
            }

            // --- counters ------------------------------------------------
            Effect::AddCounters { target, kind, count } => {
                if state.objects.get(*target).is_none() { return; }
                state.place_counters(
                    crate::replacement::CounterTarget::Object(*target),
                    *kind, *count);
            }
            Effect::BecomeRenowned { target } => {
                if let Some(o) = state.objects.get_mut(*target) {
                    o.status.renowned = true;
                }
            }
            Effect::RemoveCounters { target, kind, count } => {
                let Some(obj) = state.objects.get_mut(*target) else { return; };
                let removed = obj.remove_counters(*kind, *count);
                if removed > 0 {
                    state.emit(GameEvent::CounterRemoved {
                        object_id: *target, kind: *kind, count: removed,
                    });
                }
            }
            Effect::Proliferate => {
                proliferate(state);
            }
            Effect::MoveCounter { from, to, kind, count } => {
                if *count == 0 || from == to { return; }
                if state.objects.get(*from).is_none()
                    || state.objects.get(*to).is_none()
                { return; }
                let removed = state.objects.get_mut(*from).unwrap()
                    .remove_counters(*kind, *count);
                if removed == 0 { return; }
                state.emit(GameEvent::CounterRemoved {
                    object_id: *from, kind: *kind, count: removed,
                });
                // Destination placement routes through the pipeline so
                // Hardened Scales et al. see it (CR 614).
                state.place_counters(
                    crate::replacement::CounterTarget::Object(*to),
                    *kind, removed);
            }

            // --- pump ----------------------------------------------------
            Effect::Pump { target, power, toughness, duration, keywords } => {
                // P/T modification is a layer-7c effect; each keyword
                // grant is a layer-6 effect.
                if *power != 0 || *toughness != 0 {
                    state.add_continuous_effect(
                        crate::layers::ContinuousEffect::pump(
                            /*source=*/ *target, *target,
                            *power, *toughness, *duration));
                }
                for kw in keywords {
                    state.add_continuous_effect(
                        crate::layers::ContinuousEffect::grant_keyword(
                            /*source=*/ *target, *target, kw.clone(), *duration));
                }
            }
            Effect::Anthem { controller, power, toughness, duration } => {
                if !valid_player(state, *controller) { return; }
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::anthem(
                        /*source=*/ crate::objects::NULL_OBJECT_ID,
                        *controller, *power, *toughness, *duration));
            }
            Effect::InstallContinuousEffect { effect } => {
                let mut effect = effect.clone();
                // CR 400.7j: an effect on one object is on the permanent its
                // card has become in this resolution, as in the hook above.
                if let Some(old) = effect.kind.target_mut().map(|target| *target) {
                    if let Some(found) = state.became_this_resolution(old) {
                        if effect.source == old { effect.source = found; }
                        if let Some(target) = effect.kind.target_mut() { *target = found; }
                    }
                }
                state.add_continuous_effect(effect);
            }
            Effect::GrantFlashbackToInstantOrSorceryInGraveyard {
                source, controller, duration,
            } => {
                snapcaster_grant_flashback(state, *source, *controller, *duration);
            }
            Effect::GrantKeyword { target, keyword, duration } => {
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::grant_keyword(
                        /*source=*/ *target, *target, keyword.clone(), *duration));
            }
            Effect::CantBeBlocked { target, duration } => {
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::cant_be_blocked(
                        /*source=*/ *target, *target, *duration));
            }
            Effect::SetBasePT { target, power, toughness, duration } => {
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::set_pt(
                        /*source=*/ *target, *target,
                        *power, *toughness, *duration));
            }

            // --- stack ---------------------------------------------------
            Effect::Counter { target } => {
                counter_stack_entry_to(state, *target, CounterDestination::Graveyard);
            }
            Effect::CounterTo { target, destination } => {
                counter_stack_entry_to(state, *target, *destination);
            }
            Effect::CastFromHandFree { player, target } => {
                cast_from_zone_free(
                    state, *player, *target,
                    |z| matches!(z, Zone::Hand(_)));
            }
            Effect::CastFromGraveyard { player, target } => {
                cast_from_zone_free(
                    state, *player, *target,
                    |z| matches!(z, Zone::Graveyard(_)));
            }
            Effect::ExileSpell { target, link_to } => {
                let is_spell = state.stack.iter().any(|e| e.id == *target && e.is_spell());
                if !is_spell { return; }
                let Some(entry) = state.remove_stack_entry_by_id(*target) else { return; };
                let new_id = state.move_spell_off_stack(entry, crate::zones::Zone::Exile);
                if let Some(obj) = state.objects.get_mut(new_id) {
                    obj.linked_exile_source = *link_to;
                }
            }
            Effect::OfferCastWithoutPaying { object } => {
                let Some(owner) = state.objects.get(*object)
                    .filter(|o| o.zone.is_exile())
                    .map(|o| o.owner) else { return; };
                let resolving = state.currently_resolving
                    .expect("Effect::OfferCastWithoutPaying: must execute mid-resolution");
                state.push_pending_choice(
                    owner,
                    crate::actions::ChoiceContext::ResolvingStack(resolving),
                    crate::actions::ChoiceKind::CastWithoutPaying { object: *object },
                );
            }
            Effect::ExileTopFaceDownLinked { player, link_to } => {
                if !valid_player(state, *player) { return; }
                let top = state.player(*player).library_top_to_bottom.first().copied();
                let exiled = top.and_then(|id| state.move_object_to_zone(
                    id, Zone::Exile, crate::events::MoveCause::SpellResolution));
                if let Some(obj) = exiled.and_then(|id| state.objects.get_mut(id)) {
                    obj.status.face_down = true;
                    obj.linked_exile_source = Some(*link_to);
                }
            }
            Effect::ExileTopMayCast { player, otherwise } => {
                if !valid_player(state, *player) { return; }
                let resolving = state.currently_resolving
                    .expect("Effect::ExileTopMayCast: must execute mid-resolution");
                let top = state.player(*player).library_top_to_bottom.first().copied();
                let exiled = top.and_then(|id| state.move_object_to_zone(
                    id, Zone::Exile, crate::events::MoveCause::SpellResolution));
                let Some(exiled) = exiled else {
                    // No card was exiled, so none is cast.
                    otherwise.execute(state);
                    return;
                };
                state.pending_choice_follow_up = Some(
                    crate::actions::ChoiceFollowUp::IfNotCast {
                        otherwise: (**otherwise).clone(),
                    });
                state.push_pending_choice(
                    *player,
                    crate::actions::ChoiceContext::ResolvingStack(resolving),
                    crate::actions::ChoiceKind::CastDuringResolution { object: exiled },
                );
            }
            Effect::CastFromExileFree { player, target } => {
                cast_from_zone_free(
                    state, *player, *target,
                    |z| matches!(z, Zone::Exile));
            }
            Effect::GrantFlashback { target } => {
                let source = state.currently_resolving
                    .unwrap_or(crate::objects::NULL_OBJECT_ID);
                grant_flashback_to(
                    state, source, *target, crate::layers::Duration::EndOfTurn);
            }

            // --- state flips --------------------------------------------
            Effect::ChangeControl { target, new_controller } => {
                let source = state.currently_resolving
                    .unwrap_or(crate::objects::NULL_OBJECT_ID);
                state.give_control(source, *target, *new_controller,
                    crate::layers::Duration::Permanent);
            }
            Effect::EndControl { target, given_by } => {
                state.end_control(*given_by, *target);
            }
            Effect::ChangeControlEot { target, new_controller } => {
                use crate::layers::Duration;
                use crate::triggers::{DelayedTrigger, TriggerCondition};
                let source = state.currently_resolving
                    .unwrap_or(crate::objects::NULL_OBJECT_ID);
                let Some(had) = state.objects.get(*target).map(|o| o.controller)
                    else { return; };
                // Added even if they control it already: it changes nothing
                // now, but counts if what gave it to them ends first.
                if !state.give_control(source, *target, *new_controller, Duration::Permanent) {
                    return;
                }
                // End this effect, and no other, at the next end step. It
                // should last until the cleanup step (CR 514.2; A1.5jn).
                // The trigger's `source` carries the target's id and its
                // `affected` what gave control; see `end_control_given`.
                let mut ends = DelayedTrigger::one_shot(
                    *target, had,
                    TriggerCondition::StepBegins {
                        step: crate::turn::Step::End,
                        whose: crate::targets::ControllerConstraint::Any,
                    },
                    end_control_given,
                );
                ends.affected = Some(source);
                state.register_delayed_trigger(ends);
            }
            Effect::Transform { target } => {
                // CR 712 — swap the live characteristics to the other
                // face. For a transforming DFC (back face seeded into
                // `back_face_characteristics`), front->back installs the
                // back sheet and snapshots the front into
                // `default_face_characteristics`; back->front restores
                // from that snapshot. The `visible_face` flag tracks
                // direction so a werewolf can flip either way. For
                // objects with no known back face (non-DFC callers,
                // tests) we fall back to the legacy boolean toggle.
                let mut becomes_pw_loyalty: Option<u32> = None;
                {
                    let Some(obj) = state.objects.get_mut(*target) else { return; };
                    if obj.visible_face == 0 {
                        match obj.show_back_face() {
                            true => {
                                // CR 113.3c — a permanent transforming
                                // into a planeswalker enters with loyalty
                                // equal to its printed value. Only seed
                                // it if not already present (avoids a
                                // double-add on a re-transform).
                                if obj.is_planeswalker()
                                    && obj.count_counters(CounterKind::Loyalty) == 0
                                {
                                    becomes_pw_loyalty = obj.characteristics.loyalty
                                        .filter(|&n| n > 0)
                                        .map(|n| n as u32);
                                }
                            }
                            false => {
                                obj.status.transformed = !obj.status.transformed;
                            }
                        }
                    } else {
                        if let Some(front) = obj.default_face_characteristics.take() {
                            obj.characteristics = front;
                        }
                        obj.visible_face = 0;
                        obj.status.transformed = false;
                    }
                }
                if let Some(n) = becomes_pw_loyalty {
                    state.place_counters(
                        crate::replacement::CounterTarget::Object(*target),
                        CounterKind::Loyalty, n);
                }
                // A1.5ec: if the newly-shown face carries printed replacements
                // on its own characteristics, install them now (idempotent per
                // face; replacements from the prior face auto-deactivate via
                // `is_replacement_suppressed`).
                state.install_printed_replacements(*target);
                state.emit(GameEvent::Transformed { object_id: *target });
                // A static bound to one face starts or stops with it.
                state.refresh_control_from(*target);
            }
            Effect::Tap { target } => {
                if state.objects.tap(*target) {
                    state.emit(GameEvent::Tapped { object_id: *target });
                }
            }
            Effect::Untap { target } => {
                state.untap_object(*target);
            }
            Effect::WardPrompt { caster, cost, counter_target } => {
                if !valid_player(state, *caster) { return; }
                if !state.stack.iter().any(|e| e.id == *counter_target) { return; }
                // Resolution of a Ward trigger. Push a PayOrDecline on
                // the targeting spell's controller; a decline routes
                // to CounterStackEntry on the original source.
                let stack_entry = state.currently_resolving
                    .expect("Effect::WardPrompt: no currently_resolving stack \
                             entry — Ward must execute inside the Ward \
                             trigger's resolution");
                state.push_pending_choice(
                    *caster,
                    crate::actions::ChoiceContext::ResolvingStack(stack_entry),
                    crate::actions::ChoiceKind::PayOrDecline {
                        cost: cost.clone(),
                        on_decline: crate::actions::DeclineConsequence::CounterStackEntry(
                            *counter_target),
                    },
                );
            }
            Effect::CounterUnlessPays { target, cost } => {
                // Look up the targeted spell's controller from the
                // stack; if it's gone (resolved / already countered)
                // this is a legal no-op.
                let Some(spell_controller) = state.stack.iter()
                    .find(|e| e.id == *target)
                    .map(|e| e.controller)
                else { return; };
                let Some(resolving) = state.currently_resolving else {
                    return;
                };
                state.push_pending_choice(
                    spell_controller,
                    crate::actions::ChoiceContext::ResolvingStack(resolving),
                    crate::actions::ChoiceKind::PayOrDecline {
                        cost: cost.clone(),
                        on_decline:
                            crate::actions::DeclineConsequence::CounterStackEntry(
                                *target),
                    },
                );
            }
            Effect::OptionalPayment { chooser, cost, then, else_effect } => {
                if !valid_player(state, *chooser) { return; }
                let resolving = state.currently_resolving
                    .expect("Effect::OptionalPayment: no currently_resolving \
                             stack entry — must execute mid-resolution");
                state.pending_choice_follow_up = Some(
                    crate::actions::ChoiceFollowUp::OptionalPaymentBranch {
                        then: (**then).clone(),
                        else_effect: else_effect.as_deref().cloned(),
                    });
                state.push_pending_choice(
                    *chooser,
                    crate::actions::ChoiceContext::ResolvingStack(resolving),
                    crate::actions::ChoiceKind::OptionalCost {
                        cost: cost.clone(),
                    },
                );
            }
            Effect::May { player, then, otherwise } => {
                if !valid_player(state, *player) || !state.player(*player).is_alive() {
                    return;
                }
                // CR 701.17b: a player cannot choose to mill N cards if their
                // library has fewer than N cards; only declining is legal.
                let first_eff = match &**then {
                    Effect::Sequence(v) => v.first(),
                    other => Some(other),
                };
                let mill_impossible = matches!(
                    first_eff,
                    Some(Effect::Mill { player: mp, count })
                        if valid_player(state, *mp)
                            && state.player(*mp).library_top_to_bottom.len() < *count as usize
                );
                if mill_impossible {
                    if let Some(alt) = otherwise {
                        alt.execute(state);
                    }
                    return;
                }
                let context = match state.currently_resolving {
                    Some(resolving) => crate::actions::ChoiceContext::ResolvingStack(resolving),
                    None => crate::actions::ChoiceContext::Other,
                };
                state.pending_choice_follow_up = Some(
                    crate::actions::ChoiceFollowUp::MayBranch {
                        then: (**then).clone(),
                        otherwise: otherwise.as_deref().cloned(),
                    },
                );
                state.push_pending_choice(
                    *player,
                    context,
                    crate::actions::ChoiceKind::YesNo { prompt: 0 },
                );
            }
            Effect::ChooseOne { chooser, options } => {
                if !valid_player(state, *chooser) || options.is_empty() { return; }
                let resolving = state.currently_resolving
                    .expect("Effect::ChooseOne must execute inside a stack resolution");
                let (words, effects): (Vec<_>, Vec<_>) = options.iter().cloned().unzip();
                state.pending_choice_follow_up =
                    Some(crate::actions::ChoiceFollowUp::ChosenEffect { options: effects });
                state.push_pending_choice(
                    *chooser,
                    crate::actions::ChoiceContext::ResolvingStack(resolving),
                    crate::actions::ChoiceKind::ChooseTriggerMode {
                        source: resolving,
                        modes: words.into_iter().enumerate().collect(),
                    },
                );
            }
            Effect::ChooseColor { chooser, follow_up } => {
                if !valid_player(state, *chooser) { return; }
                let resolving = state.currently_resolving
                    .expect("Effect::ChooseColor: no currently_resolving \
                             stack entry — must execute mid-resolution");
                state.pending_choice_follow_up = Some((**follow_up).clone());
                state.push_pending_choice(
                    *chooser,
                    crate::actions::ChoiceContext::ResolvingStack(resolving),
                    crate::actions::ChoiceKind::ChooseColor,
                );
            }
            Effect::Explore { player, target } => {
                // CR 701.40. Defensive: invalid player / missing
                // target / empty library no-op.
                if !valid_player(state, *player) { return; }
                if state.objects.get(*target).is_none() { return; }
                let Some(top_id) = state.top_of_library(*player) else { return; };
                let is_land = state.objects.get(top_id)
                    .map(|o| o.is_land()).unwrap_or(false);
                if is_land {
                    // Move land to hand.
                    state.move_object_to_zone(
                        top_id, Zone::Hand(*player),
                        MoveCause::SpellResolution);
                } else {
                    // +1/+1 counter on exploring creature; then prompt
                    // the controller for the optional graveyard move.
                    let controller = state.objects.get(*target)
                        .map(|o| o.controller).unwrap_or(*player);
                    state.place_counters(
                        crate::replacement::CounterTarget::Object(*target),
                        CounterKind::PlusOnePlusOne, 1);
                    // Only prompt if we have a resolving stack entry
                    // to attach the choice to. (Synthesized contexts
                    // outside the stack — tests — quietly skip the
                    // "may put on graveyard" decision and leave the
                    // card on top.)
                    if let Some(resolving) = state.currently_resolving {
                        state.pending_choice_follow_up = Some(
                            crate::actions::ChoiceFollowUp::ExploreMayMill {
                                card: top_id, player: *player });
                        state.push_pending_choice(
                            controller,
                            crate::actions::ChoiceContext::ResolvingStack(resolving),
                            // prompt: SmallString is an interner key
                            // (u32); 0 = "no localized text" — the
                            // semantic meaning is encoded by the
                            // paired ChoiceFollowUp::ExploreMayMill.
                            crate::actions::ChoiceKind::YesNo { prompt: 0 },
                        );
                    }
                }
            }
            Effect::Discover { player, mana_value } => {
                discover_resolve(state, *player, *mana_value);
            }
            Effect::Incubate { controller, n } => {
                incubate_resolve(state, *controller, *n);
            }
            Effect::Amass { controller, count, army_subtype, race_subtype } => {
                amass_resolve(state, *controller, *count, *army_subtype, *race_subtype);
            }
            Effect::ChooseAnyNumberFromZone { chooser, zone, filter, action } => {
                choose_from_zone(state, *chooser, *zone, filter, None, *action);
            }
            Effect::ChooseNFromZone { chooser, zone, filter, min, max, action } => {
                choose_from_zone(
                    state, *chooser, *zone, filter, Some((*min, *max)), *action);
            }
            Effect::ExileUntilSourceLeaves { source, target } => {
                // Jailer must still be on the battlefield (CR 610.3
                // ruling: otherwise the target is never exiled).
                let jailer_present = state.objects.get(*source)
                    .is_some_and(|o| o.zone.is_battlefield());
                if jailer_present {
                    if let Some(new_id) = state.move_object_to_zone(
                        *target, Zone::Exile,
                        crate::events::MoveCause::SpellResolution,
                    ) {
                        if let Some(obj) = state.objects.get_mut(new_id) {
                            obj.exiled_with = Some(*source);
                        }
                    }
                }
            }
            Effect::ImpulseExile { player, count } => {
                let ids = exile_top(state, *player, *count);
                let leave = PlayFromExile::new(PlayUntil::EndOfTurn, state.turn.turn_number);
                let_play_from_exile(state, &ids, PlayFromExile { lands: false, ..leave });
            }
            Effect::ExileTopMayPlay { player, count, until } => {
                let ids = exile_top(state, *player, *count);
                let leave = PlayFromExile::new(*until, state.turn.turn_number);
                let_play_from_exile(state, &ids, leave);
            }
            Effect::ExileTopMayPlayOneOf { player, count, until } => {
                let ids = exile_top(state, *player, *count);
                let leave = PlayFromExile::new(*until, state.turn.turn_number);
                let_play_from_exile(state, &ids, PlayFromExile { one_of: ids.first().copied(), ..leave });
            }
            Effect::ExileTopChooseOneToPlay { player, count, until } => {
                let ids = exile_top(state, *player, *count);
                let leave = PlayFromExile::new(*until, state.turn.turn_number);
                // One card is no choice.
                if ids.len() < 2 { return let_play_from_exile(state, &ids, leave); }
                let resolving = state.currently_resolving
                    .expect("Effect::ExileTopChooseOneToPlay must execute inside a stack resolution");
                state.pending_choice_follow_up = Some(crate::actions::ChoiceFollowUp::MayPlayFromExile { leave });
                state.push_pending_choice(
                    *player,
                    crate::actions::ChoiceContext::ResolvingStack(resolving),
                    crate::actions::ChoiceKind::PickCards { candidates: ids, min: 1, max: 1 },
                );
            }
            Effect::Venture { player } => {
                venture(state, *player);
            }
            Effect::Specialize { target } => {
                if state.objects.get(*target).is_some() {
                    state.emit(GameEvent::Specialized { object_id: *target });
                }
            }
            Effect::NameCardAndExile { chooser, target } => {
                if !valid_player(state, *chooser) { return; }
                name_card_and_exile(state, *chooser, *target);
            }
            Effect::GrantTriggeredAbility { target, ability, duration } => {
                if let Some(obj) = state.objects.get_mut(*target) {
                    // A pending trigger finds its ability by id, and cards
                    // number the abilities they grant from the same base. Two
                    // on one permanent keep their own ids, or both resolve as
                    // the first (Fake Your Own Death and Undying Malice on
                    // one creature made two Treasures).
                    let mut def = (**ability).clone();
                    while obj.granted_triggered_abilities.iter().any(|g| g.def.id == def.id) {
                        def.id += 1;
                    }
                    obj.granted_triggered_abilities.push(
                        crate::triggers::GrantedTrigger { def, duration: *duration, printed: false });
                }
            }
            Effect::Suspect { target } => {
                if let Some(obj) = state.objects.get_mut(*target) {
                    obj.status.suspected = true;
                }
            }
            Effect::Attach { equipment_or_aura, target } => {
                attach(state, *equipment_or_aura, *target);
            }

            // --- mana / phases ------------------------------------------
            Effect::AddMana { player, mana } => {
                if !valid_player(state, *player) { return; }
                for u in mana {
                    state.emit(GameEvent::ManaAdded {
                        player: *player, color: u.color, amount: 1,
                    });
                    state.player_mut(*player).mana_pool.add(u.clone());
                }
            }
            Effect::ExtraTurn { player } => {
                if !valid_player(state, *player) { return; }
                state.turn.queue_extra_turn(*player);
            }
            Effect::AdditionalCombatPhase => {
                state.turn.queue_extra_combat();
            }
            Effect::SkipNextPhase { .. } => {
                // TODO(phase-manipulation): we don't track per-player
                // skip queues yet; engine.rs will consult this at
                // advance_phase. No-op for now.
            }
            Effect::PlayExtraLand { player, amount } => {
                if !valid_player(state, *player) || *amount == 0 { return; }
                let pl = state.player_mut(*player);
                pl.land_plays_remaining = pl.land_plays_remaining.saturating_add(*amount);
                pl.land_plays_per_turn = pl.land_plays_per_turn.saturating_add(*amount);
            }
            Effect::EmptyManaPool { player } => {
                if !valid_player(state, *player) { return; }
                state.player_mut(*player).mana_pool.clear();
            }
            Effect::CreateEmblem { controller, emblem } => {
                if !valid_player(state, *controller) { return; }
                create_emblem(state, *controller, emblem);
            }

            // --- choice-requiring (push PickCards + follow-up) ----------
            Effect::Search { player, zone, filter, destination, reveal } => {
                push_search_choice(state, *player, *zone, filter,
                    *destination, *reveal);
            }
            Effect::Reanimate { player, filter, from_zone } => {
                push_reanimate_choice(state, *player, *from_zone, filter);
            }
            Effect::PutFromHandOntoBattlefield { player, filter, tapped } => {
                push_put_from_hand_choice(state, *player, filter, *tapped, false);
            }
            Effect::PutFromHandOntoBattlefieldTappedAttacking { player, filter } => {
                push_put_from_hand_choice(state, *player, filter, true, true);
            }
            Effect::InstallReplacementEffect { effect } => {
                state.add_replacement_effect((**effect).clone());
            }
            Effect::ScheduleFloatingTrigger {
                source, controller, condition, effect, until,
            } => {
                if !valid_player(state, *controller) { return; }
                use crate::triggers::DelayedTrigger;
                let trig = match until {
                    FloatingUntil::EndOfTurn =>
                        DelayedTrigger::repeating_this_turn(
                            *source, *controller, condition.clone(), *effect),
                    FloatingUntil::YourNextTurn =>
                        DelayedTrigger::repeating_until_turn_of(
                            *source, *controller, condition.clone(), *effect,
                            *controller),
                };
                state.register_delayed_trigger(trig);
            }
            Effect::ScheduleDelayedEffect { source, controller, when, effect } => {
                if !valid_player(state, *controller) { return; }
                use crate::triggers::DelayedTrigger;
                state.register_delayed_trigger(DelayedTrigger::one_shot(
                    *source, *controller, when.condition(), *effect));
            }
            Effect::ScheduleDelayedEffectOn { source, affected, controller, when, effect } => {
                if !valid_player(state, *controller) { return; }
                use crate::triggers::DelayedTrigger;
                let mut trig = DelayedTrigger::one_shot(
                    *source, *controller, when.condition(), *effect);
                // "Exile it. Return it tapped at the beginning of the next end
                // step": the object is the card this resolution exiled.
                trig.affected = Some(state.found_this_resolution(*affected).unwrap_or(*affected));
                state.register_delayed_trigger(trig);
            }
            Effect::ChoosePlayerThen { chooser, opponents_only, then } => {
                if !valid_player(state, *chooser) { return; }
                let candidates: Vec<PlayerId> = (0..state.num_players())
                    .filter(|p| state.player(*p).is_alive())
                    .filter(|p| !*opponents_only || p != chooser)
                    .collect();
                if candidates.is_empty() { return; }
                // Non-stack contexts (MANA ABILITIES — CR 605.3:
                // they resolve immediately and can't post choices;
                // Spectral Searchlight's political mana) can't park a
                // pending choice. Deterministic fallback: the chooser
                // picks themselves — same convention as the other
                // deterministic-pick stand-ins. Stack contexts get
                // the real choice below.
                let Some(stack_entry) = state.currently_resolving else {
                    let pick = if candidates.contains(chooser) {
                        *chooser
                    } else {
                        candidates[0]
                    };
                    then.for_player(pick).execute(state);
                    return;
                };
                state.pending_choice_follow_up = Some(
                    crate::actions::ChoiceFollowUp::EffectForChosenPlayer {
                        effect: (**then).clone(),
                    });
                state.push_pending_choice(
                    *chooser,
                    crate::actions::ChoiceContext::ResolvingStack(stack_entry),
                    crate::actions::ChoiceKind::PickPlayer { candidates },
                );
            }
            Effect::Sacrifice { player, filter, count } => {
                push_sacrifice_choice(state, *player, filter, *count);
            }
            Effect::EnlistTap { enlister } => {
                push_enlist_choice(state, *enlister);
            }
            Effect::DevourSacrifice { devourer, per } => {
                push_devour_choice(state, *devourer, *per);
            }
            Effect::AmplifyReveal { amplifier, per } => {
                push_amplify_choice(state, *amplifier, *per);
            }
            Effect::UnleashCounter { creature } => {
                push_unleash_choice(state, *creature);
            }
            Effect::ProvokeChoice { provoker } => {
                push_provoke_choice(state, *provoker);
            }
            Effect::TutorToHand { player, filter, reveal } => {
                push_search_choice(
                    state, *player, Zone::Library(*player), filter,
                    Zone::Hand(*player), *reveal);
            }
            Effect::TutorToBattlefield { player, filter, tapped } => {
                push_tutor_to_battlefield_choice(
                    state, *player, filter, *tapped);
            }
            Effect::TutorToGraveyard { player, filter, reveal } => {
                push_search_choice(
                    state, *player, Zone::Library(*player), filter,
                    Zone::Graveyard(*player), *reveal);
            }

            Effect::SearchLibrary { player, find, different_names } => {
                search_library(state, *player, find, *different_names);
            }

            // --- fight ---------------------------------------------------
            Effect::Fight { a, b } => {
                fight(state, *a, *b);
            }
            Effect::Goad { target, goader, duration } => {
                if !valid_player(state, *goader) { return; }
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::goad(
                        /*source=*/ *target, *target, *goader, *duration));
            }
            Effect::ForbidAttacking { target, duration } => {
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::cant_attack(
                        /*source=*/ *target, *target, *duration));
            }
            Effect::ForbidBlocking { target, duration } => {
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::cant_block(*target, *target, *duration));
            }
            Effect::LoseAllAbilities { target, duration } => {
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::lose_all_abilities(*target, *target, *duration));
            }
            Effect::AddType { target, types, duration } => {
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::add_type(*target, *target, *types, *duration));
            }
            Effect::SetColor { target, colors, duration } => {
                state.add_continuous_effect(
                    crate::layers::ContinuousEffect::set_color(*target, *target, *colors, *duration));
            }

            // --- composites ---------------------------------------------
            Effect::ForEach { targets, effect } => {
                // Specialize the inner effect to each id (replacing its
                // NULL_OBJECT_ID target placeholder). Effects with no
                // object target are run unchanged once per id — see
                // `Effect::retargeted`.
                //
                // One instruction removing several permanents removes them
                // at once: each is captured with the board before the first
                // of them moved (A1.5bp). The resolver stages its own runs;
                // this covers a ForEach it never flattened, such as one
                // inside a Conditional.
                let staged = if effect.battlefield_removal().is_some() {
                    state.stage_departures(targets)
                } else {
                    Vec::new()
                };
                for id in targets {
                    effect.retargeted(*id).execute(state);
                }
                state.unstage_departures(&staged);
            }
            Effect::Conditional { condition, then, otherwise } => {
                if condition.evaluate(state) {
                    then.execute(state);
                } else if let Some(e) = otherwise {
                    e.execute(state);
                }
            }
            Effect::Sequence(steps) => {
                for step in steps {
                    step.execute(state);
                    if state.is_game_over() { break; }
                }
            }
            Effect::SetDayNight { value } => {
                state.day_night = *value;
            }
            Effect::FlipCoin { player, win, lose } => {
                if !valid_player(state, *player) { return; }
                let won = flip_fair_coin(state, *player);
                state.emit(GameEvent::CoinFlipped { player: *player, won });
                if won {
                    win.execute(state);
                } else if let Some(l) = lose {
                    l.execute(state);
                }
            }
            Effect::RollDie { player, sides, outcomes } => {
                if !valid_player(state, *player) || *sides == 0 { return; }
                let result = roll_die(state, *player, *sides);
                state.emit(GameEvent::DieRolled {
                    player: *player, sides: *sides, result });
                // First outcome whose inclusive range covers the result.
                if let Some(outcome) = outcomes.iter()
                    .find(|o| result >= o.min && result <= o.max)
                {
                    outcome.effect.execute(state);
                }
            }
            Effect::DelayedAction { source, controller, when, action } => {
                let (source, affected) = delayed_parties(state, *source, None, *when);
                install_delayed_action(state, source, affected, *controller, *when, *action)
            }
            Effect::DelayedActionOn { source, affected, controller, when, action } => {
                let (source, affected) = delayed_parties(state, *source, Some(*affected), *when);
                install_delayed_action(state, source, affected, *controller, *when, *action)
            }

            Effect::NextCastThisTurn { controller, kind, rider } => {
                if !valid_player(state, *controller) { return; }
                use crate::triggers::{DelayedTrigger, TriggerCondition};
                let condition = TriggerCondition::SpellCast {
                    filter: Some(kind.to_filter()),
                    caster: crate::targets::ControllerConstraint::Player(*controller),
                };
                let effect_fn: crate::triggers::EffectFn = match rider {
                    NextCastRider::GainsHaste => next_cast_gains_haste,
                    NextCastRider::EntersWithPlusOneCounter =>
                        next_cast_enters_with_counter,
                    NextCastRider::Copy => next_cast_copy,
                    NextCastRider::CopyTwice => next_cast_copy_twice,
                    NextCastRider::Cascade => next_cast_cascade,
                };
                // source = NULL: the rider isn't tied to a permanent;
                // the cast spell's id arrives in the firing event.
                state.register_delayed_trigger(DelayedTrigger::one_shot_this_turn(
                    crate::objects::NULL_OBJECT_ID, *controller, condition, effect_fn));
            }

            Effect::EachCastThisTurn { controller, kind, rider } => {
                if !valid_player(state, *controller) { return; }
                use crate::triggers::{DelayedTrigger, TriggerCondition};
                let filter = kind.to_filter();
                let condition = TriggerCondition::SpellCast {
                    filter: Some(filter),
                    caster: crate::targets::ControllerConstraint::Player(*controller),
                };
                let effect_fn: crate::triggers::EffectFn = match rider {
                    EachCastRider::PlusOneCounterOnYourCreature =>
                        each_cast_counter_your_creature,
                    EachCastRider::DrawTwoDiscardOne =>
                        each_cast_draw_two_discard_one,
                    EachCastRider::CopyANonSagaTokenYouControl =>
                        each_cast_copy_your_token,
                };
                state.register_delayed_trigger(DelayedTrigger {
                    fire_once: false,
                    ..DelayedTrigger::one_shot_this_turn(
                        crate::objects::NULL_OBJECT_ID, *controller,
                        condition, effect_fn)
                });
            }
        }
    }
}

/// [`DelayedWhen::SelfResolvesToPermanent`] — the scheduled stack
/// object's own Stack→Battlefield move (CR 400.7: `object_id` is the
/// pre-move id; the post-move id is in the event's `new_id`).
fn cond_self_zone_to_battlefield(
    ev: &crate::events::GameEvent, _s: &GameState, source: ObjectId,
) -> bool {
    matches!(ev, crate::events::GameEvent::ZoneChange {
        object_id, to: crate::zones::Zone::Battlefield, ..
    } if *object_id == source)
}

// Rider callbacks for [`Effect::NextCastThisTurn`]. Each fires on the
// matching SpellCast; permanent-directed riders re-schedule onto the
// spell's own resolution via DelayedWhen::SelfResolvesToPermanent.
fn next_cast_gains_haste(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    let crate::events::GameEvent::SpellCast { object_id, controller, .. } =
        &pt.trigger_event else { return Vec::new(); };
    vec![Effect::DelayedAction {
        source: *object_id,
        controller: *controller,
        when: DelayedWhen::SelfResolvesToPermanent,
        action: DelayedAction::GrantHasteUntilEndOfTurn,
    }]
}
fn next_cast_enters_with_counter(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    let crate::events::GameEvent::SpellCast { object_id, controller, .. } =
        &pt.trigger_event else { return Vec::new(); };
    vec![Effect::DelayedAction {
        source: *object_id,
        controller: *controller,
        when: DelayedWhen::SelfResolvesToPermanent,
        action: DelayedAction::EnterWithPlusOneCounter,
    }]
}
fn next_cast_copy(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    let crate::events::GameEvent::SpellCast { object_id, .. } =
        &pt.trigger_event else { return Vec::new(); };
    vec![Effect::CopySpell { target: *object_id }]
}
fn next_cast_copy_twice(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    let crate::events::GameEvent::SpellCast { object_id, .. } =
        &pt.trigger_event else { return Vec::new(); };
    vec![
        Effect::CopySpell { target: *object_id },
        Effect::CopySpell { target: *object_id },
    ]
}

fn next_cast_cascade(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    let crate::events::GameEvent::SpellCast { object_id, controller, .. } =
        &pt.trigger_event else { return Vec::new(); };
    vec![Effect::Cascade { source: *object_id, controller: *controller }]
}

// Per-cast callbacks for [`Effect::EachCastThisTurn`]. Delayed
// triggers carry no targets; the "target …" riders pick the lowest
// live id deterministically (documented punt, same as name-a-card).
fn each_cast_counter_your_creature(
    s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    let pick = s.objects.objects_in_zone(crate::zones::Zone::Battlefield)
        .filter(|o| o.controller == pt.controller && s.is_creature_now(o.id))
        .map(|o| o.id)
        .min();
    match pick {
        Some(target) => vec![Effect::AddCounters {
            target, kind: CounterKind::PlusOnePlusOne, count: 1,
        }],
        None => Vec::new(),
    }
}
fn each_cast_draw_two_discard_one(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::DrawCards { player: pt.controller, count: 2 },
        Effect::Discard {
            player: pt.controller, count: 1,
            choice: DiscardChoice::ControllerChooses,
        },
    ]
}
fn each_cast_copy_your_token(
    s: &GameState, pt: &crate::triggers::PendingTrigger,
    r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    // "a non-Saga token you control" — Saga excluded via the interned
    // subtype (if "Saga" was never interned, nothing carries it).
    let saga = r.interner().lookup("Saga");
    let pick = s.objects.objects_in_zone(crate::zones::Zone::Battlefield)
        .filter(|o| o.controller == pt.controller && o.is_token)
        .filter(|o| saga.is_none_or(|sym| !s.has_subtype_now(o.id, sym)))
        .map(|o| o.id)
        .min();
    match pick {
        Some(target) => vec![Effect::CopyPermanent { target }],
        None => Vec::new(),
    }
}

/// The one object an effect acts on, by reference and by mutable reference.
/// The match has no wildcard: a new variant has to say here whether it acts
/// on one object. [`Effect::retargeted`] stamps this slot, and
/// [`Effect::execute`] follows it to the permanent a card became (CR 400.7j).
macro_rules! object_slot {
    ($(#[$doc:meta])* $name:ident $(, $m:tt)?) => {
        $(#[$doc])*
        pub(crate) fn $name(& $($m)? self) -> Option<& $($m)? ObjectId> {
            match self {
                    Effect::DestroyPermanent { target }
                    | Effect::SacrificePermanent { target }
                    | Effect::ExilePermanent { target }
                    | Effect::ExileAndSchedule { target, .. }
                    | Effect::ReturnFromExileUnderControl { target, .. }
                    | Effect::ReturnToHand { target }
                    | Effect::ReturnFromGraveyardToHand { target }
                    | Effect::ReturnFromGraveyardToBattlefield { target }
                    | Effect::ReturnFromExileToBattlefield { target, .. }
                    | Effect::ReturnFromGraveyardWithCounters { target, .. }
                    | Effect::ReturnFromGraveyardAs { target, .. }
                    | Effect::ReturnFromExileAs { target, .. }
                    | Effect::ExileFromGraveyard { target, .. }
                    | Effect::PutOnTopOfLibrary { target, .. }
                    | Effect::PutOnBottomOfLibrary { target, .. }
                    | Effect::PutOntoBattlefieldTappedAttacking { target, .. }
                    | Effect::Regenerate { target, .. }
                    | Effect::CopySpell { target, .. }
                    | Effect::CopySpellFor { target, .. }
                    | Effect::CopyPermanent { target, .. }
                    | Effect::CopyPermanentAs { target, .. }
                    | Effect::CopyPermanentTapped { target }
                    | Effect::CopyPermanentFor { target, .. }
                    | Effect::AddCounters { target, .. }
                    | Effect::RemoveCounters { target, .. }
                    | Effect::BecomeRenowned { target }
                    | Effect::Pump { target, .. }
                    | Effect::GrantKeyword { target, .. }
                    | Effect::CantBeBlocked { target, .. }
                    | Effect::SetBasePT { target, .. }
                    | Effect::Counter { target, .. }
                    | Effect::CounterTo { target, .. }
                    | Effect::CastFromHandFree { target, .. }
                    | Effect::CastFromGraveyard { target, .. }
                    | Effect::CastFromExileFree { target, .. }
                    | Effect::ExileSpell { target, .. }
                    | Effect::GrantFlashback { target, .. }
                    | Effect::ChangeControl { target, .. }
                    | Effect::ChangeControlEot { target, .. }
                    | Effect::EndControl { target, .. }
                    | Effect::Transform { target, .. }
                    | Effect::Tap { target }
                    | Effect::Untap { target }
                    | Effect::Attach { target, .. }
                    | Effect::CounterUnlessPays { target, .. }
                    | Effect::Explore { target, .. }
                    | Effect::ExileUntilSourceLeaves { target, .. }
                    | Effect::Specialize { target, .. }
                    | Effect::GrantTriggeredAbility { target, .. }
                    | Effect::Suspect { target, .. }
                    | Effect::Goad { target, .. }
                    | Effect::ForbidAttacking { target, .. }
                    | Effect::ForbidBlocking { target, .. }
                    | Effect::LoseAllAbilities { target, .. }
                    | Effect::AddType { target, .. }
                    | Effect::SetColor { target, .. } => Some(target),
                // DamageTarget carriers: the object, when it is one.
                Effect::DealDamage { target: DamageTarget::Object(target), .. }
                | Effect::PreventDamage { target: DamageTarget::Object(target), .. } => Some(target),
                Effect::DealDamage { .. } | Effect::PreventDamage { .. } => None,
                // Composites have none of their own; their parts do.
                Effect::Sequence(..)
                | Effect::Conditional { .. }
                | Effect::ChooseOne { .. }
                | Effect::May { .. } => None,
                // No object of their own: [`Effect::ForEach`]'s
                // run-once-per-id IS the semantics ("draw a card for each …").
                // NameCardAndExile's `target` is a PLAYER; nested ForEach owns its
                // own target list.
                    Effect::DealDamageDivided { .. }
                    | Effect::GainLife { .. }
                    | Effect::GainEnergy { .. }
                    | Effect::GivePlayerCounters { .. }
                    | Effect::LoseLife { .. }
                    | Effect::SetLifeTotal { .. }
                    | Effect::RedirectDamage { .. }
                    | Effect::PreventDamageFrom { .. }
                    | Effect::Manifest { .. }
                    | Effect::DrawCards { .. }
                    | Effect::Discard { .. }
                    | Effect::Mill { .. }
                    | Effect::Shuffle { .. }
                    | Effect::Scry { .. }
                    | Effect::Surveil { .. }
                    | Effect::DigTopN { .. }
                    | Effect::DigTopNTo { .. }
                    | Effect::RevealUntil { .. }
                    | Effect::CreateToken { .. }
                    | Effect::CreateTokenSacEot { .. }
                    | Effect::CreateTokenTapped { .. }
                    | Effect::CreateTokenAndAttach { .. }
                    | Effect::CreateTokenTappedAttacking { .. }
                    | Effect::CreateTokenTappedAttackingExileEoc { .. }
                    | Effect::CreateTokenAttackingSacEoc { .. }
                    | Effect::CreateCommodityToken { .. }
                    | Effect::Cascade { .. }
                    | Effect::Proliferate
                    | Effect::MoveCounter { .. }
                    | Effect::Anthem { .. }
                    | Effect::InstallContinuousEffect { .. }
                    | Effect::GrantFlashbackToInstantOrSorceryInGraveyard { .. }
                    | Effect::WardPrompt { .. }
                    | Effect::OptionalPayment { .. }
                    | Effect::ChooseColor { .. }
                    | Effect::Discover { .. }
                    | Effect::Incubate { .. }
                    | Effect::Amass { .. }
                    | Effect::ChooseAnyNumberFromZone { .. }
                    | Effect::ChooseNFromZone { .. }
                    | Effect::ImpulseExile { .. }
                    | Effect::ExileTopMayPlay { .. }
                    | Effect::ExileTopChooseOneToPlay { .. }
                    | Effect::ExileTopMayPlayOneOf { .. }
                    | Effect::ExileTopFaceDownLinked { .. }
                    | Effect::ExileTopMayCast { .. }
                    | Effect::Venture { .. }
                    | Effect::NameCardAndExile { .. }
                    | Effect::AddMana { .. }
                    | Effect::ExtraTurn { .. }
                    | Effect::AdditionalCombatPhase
                    | Effect::SkipNextPhase { .. }
                    | Effect::PlayExtraLand { .. }
                    | Effect::EmptyManaPool { .. }
                    | Effect::CreateEmblem { .. }
                    | Effect::Search { .. }
                    | Effect::Reanimate { .. }
                    | Effect::PutFromHandOntoBattlefield { .. }
                    | Effect::PutFromHandOntoBattlefieldTappedAttacking { .. }
                    | Effect::ScheduleDelayedEffect { .. }
                    | Effect::ScheduleDelayedEffectOn { .. }
                    | Effect::InstallReplacementEffect { .. }
                    | Effect::ScheduleFloatingTrigger { .. }
                    | Effect::ChoosePlayerThen { .. }
                    | Effect::Sacrifice { .. }
                    | Effect::EnlistTap { .. }
                    | Effect::DevourSacrifice { .. }
                    | Effect::AmplifyReveal { .. }
                    | Effect::UnleashCounter { .. }
                    | Effect::ProvokeChoice { .. }
                    | Effect::TutorToHand { .. }
                    | Effect::TutorToBattlefield { .. }
                    | Effect::TutorToGraveyard { .. }
                    | Effect::SearchLibrary { .. }
                    | Effect::Fight { .. }
                    | Effect::ForEach { .. }
                    | Effect::FlipCoin { .. }
                    | Effect::RollDie { .. }
                    | Effect::SetDayNight { .. }
                    | Effect::DelayedAction { .. }
                    | Effect::DelayedActionOn { .. }
                    | Effect::NextCastThisTurn { .. }
                    | Effect::OfferCastWithoutPaying { .. }
                    | Effect::EachCastThisTurn { .. } => None,
            }
        }
    };
}

impl Effect {
    object_slot!(
        /// The object this effect acts on, if it acts on one.
        object_slot
    );
    object_slot!(
        /// [`Self::object_slot`], to write.
        object_slot_mut, mut
    );

    /// Does this effect mean the object as it last existed? A copy of a
    /// permanent that has left copies what it was, from last known
    /// information, so it is not aimed at the permanent the card has become
    /// since.
    pub(crate) fn reads_last_known(&self) -> bool {
        matches!(self, Effect::CopyPermanent { .. } | Effect::CopyPermanentAs { .. } | Effect::CopyPermanentFor { .. })
    }
}

/// The effects that move or return one card, named by its id: the list
/// the engine follows a moved card through. An ability that triggered on a
/// card's move finds it where the event put it (CR 400.7e; the engine's
/// `relink_moved_card`), and an effect finds the card an earlier part of
/// the same resolution moved (CR 400.7j;
/// [`GameState::moved_in_this_resolution`]). One list, read both ways.
macro_rules! card_movers {
    ($($variant:ident),* $(,)?) => {
        impl Effect {
            /// The card this effect moves or returns, if it is one of the
            /// effects that follow a card to where it went.
            pub(crate) fn card_it_moves(&self) -> Option<ObjectId> {
                match self { $(Effect::$variant { target, .. } => Some(*target),)* _ => None }
            }
            /// The same, to point the effect at the object the card became.
            pub(crate) fn card_it_moves_mut(&mut self) -> Option<&mut ObjectId> {
                match self { $(Effect::$variant { target, .. } => Some(target),)* _ => None }
            }
        }
    };
}
card_movers!(
    ReturnToHand, PutOnTopOfLibrary, PutOnBottomOfLibrary,
    ReturnFromGraveyardToHand, ReturnFromGraveyardToBattlefield,
    ReturnFromGraveyardWithCounters, ReturnFromGraveyardAs,
    ReturnFromExileToBattlefield, ReturnFromExileUnderControl, ReturnFromExileAs,
    ExileFromGraveyard,
);

/// Whose a delayed action is, and what it is done to, as it is installed.
/// A delayed triggered ability made while a spell or an ability resolves
/// has that spell, or that ability's source, as its source (CR 603.7d,
/// 603.7e). `named` is what the effect wrote in its `source` slot: when
/// that is another object, it is the object the action is done to, unless
/// the effect named one. The two timings that watch their own source
/// ([`DelayedWhen::ThisDies`], [`DelayedWhen::SelfResolvesToPermanent`])
/// keep it, and so does an effect run outside a resolution.
///
/// What the action is done to is the object that card became, if this same
/// resolution moved it to a public zone (CR 400.7j): "exile target creature.
/// Return it to the battlefield at the beginning of the next end step"
/// returns the card in exile, "return target creature card from your
/// graveyard to the battlefield. Sacrifice it at the beginning of the next
/// end step" sacrifices the creature, and a permanent that exiles itself
/// and returns later is found the same way.
fn delayed_parties(
    state: &GameState,
    named: ObjectId,
    affected: Option<ObjectId>,
    when: DelayedWhen,
) -> (ObjectId, Option<ObjectId>) {
    let at_a_step = matches!(when,
        DelayedWhen::NextEndStep | DelayedWhen::NextUpkeep | DelayedWhen::NextEndOfCombat);
    if !at_a_step { return (named, affected); }
    let about = affected.unwrap_or(named);
    let found = state.found_this_resolution(about);
    match state.currently_resolving_source {
        Some(by) if by != named => (by, Some(found.unwrap_or(about))),
        _ => (named, found.or(affected)),
    }
}

/// Install a delayed action (`Effect::DelayedAction` and, with the object
/// it falls on, `Effect::DelayedActionOn`).
fn install_delayed_action(
    state: &mut GameState,
    source: ObjectId,
    affected: Option<ObjectId>,
    controller: PlayerId,
    when: DelayedWhen,
    action: DelayedAction,
) {
    if !valid_player(state, controller) { return; }
    use crate::triggers::DelayedTrigger;
    let condition = when.condition();
    let effect_fn: crate::triggers::EffectFn = match action {
        DelayedAction::Sacrifice => delayed_sacrifice,
        DelayedAction::ItsControllerSacrifices => delayed_controller_sacrifices,
        DelayedAction::Destroy => delayed_destroy,
        DelayedAction::Exile => delayed_exile,
        DelayedAction::ReturnToHand => delayed_return_hand,
        DelayedAction::ReturnFromExileToBattlefield =>
            delayed_return_exile_bf,
        DelayedAction::ReturnFromExileUnderYourControl => delayed_return_exile_controlled,
        DelayedAction::GrantHasteUntilEndOfTurn =>
            delayed_grant_haste_eot,
        DelayedAction::EnterWithPlusOneCounter =>
            delayed_enter_plus_one_counter,
        DelayedAction::ControllerDrawsCard =>
            delayed_controller_draws,
    };
    // A resolves-to-permanent watcher must lapse with the
    // turn — a countered spell never resolves, and the
    // rider it carries says "this turn".
    let trig = if matches!(when, DelayedWhen::SelfResolvesToPermanent) {
        DelayedTrigger::one_shot_this_turn(
            source, controller, condition, effect_fn)
    } else {
        DelayedTrigger::one_shot(
            source, controller, condition, effect_fn)
    };
    let mut trig = trig;
    trig.affected = affected;
    state.register_delayed_trigger(trig);
}

// Fixed delayed-action callbacks for [`Effect::DelayedAction`]. Each
// acts on the firing trigger's `affected` object, or on its `source`
// when the ability is about its own source. Bare fns so they fit
// [`crate::triggers::EffectFn`].
fn delayed_sacrifice(
    s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    crate::script::sacrifice_it(s, pt.affected.unwrap_or(pt.source), pt.controller)
}
fn delayed_controller_sacrifices(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::SacrificePermanent { target: pt.affected.unwrap_or(pt.source) }]
}
fn delayed_destroy(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DestroyPermanent { target: pt.affected.unwrap_or(pt.source) }]
}
fn delayed_exile(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ExilePermanent { target: pt.affected.unwrap_or(pt.source) }]
}
fn delayed_return_hand(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ReturnToHand { target: pt.affected.unwrap_or(pt.source) }]
}
/// Delayed-trigger callback for [`Effect::ChangeControlEot`]: ends the
/// control that spell or ability gave. The trigger's `source` carries the
/// permanent and `affected` what gave control of it. Who controls the
/// permanent then follows from the effects that are left, so it need not go
/// back to the player who had it before. Does nothing if it has left the
/// battlefield.
fn end_control_given(
    _state: &GameState,
    trig: &crate::triggers::PendingTrigger,
    _reg: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    let Some(given_by) = trig.affected else { return Vec::new(); };
    vec![Effect::EndControl { target: trig.source, given_by }]
}

fn delayed_return_exile_bf(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ReturnFromExileToBattlefield { target: pt.affected.unwrap_or(pt.source) }]
}
fn delayed_controller_draws(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards { player: pt.controller, count: 1 }]
}

fn delayed_return_exile_controlled(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ReturnFromExileUnderControl {
        target: pt.affected.unwrap_or(pt.source), controller: pt.controller,
    }]
}
// The SelfResolvesToPermanent pair act on the POST-MOVE id from the
// firing ZoneChange (CR 400.7), not on `pt.source` (the stack id).
fn delayed_grant_haste_eot(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    let crate::events::GameEvent::ZoneChange { new_id, .. } =
        &pt.trigger_event else { return Vec::new(); };
    vec![Effect::Pump {
        target: *new_id,
        power: 0,
        toughness: 0,
        duration: Duration::EndOfTurn,
        keywords: vec![KeywordAbility::Haste],
    }]
}
fn delayed_enter_plus_one_counter(
    _s: &GameState, pt: &crate::triggers::PendingTrigger,
    _r: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    let crate::events::GameEvent::ZoneChange { new_id, .. } =
        &pt.trigger_event else { return Vec::new(); };
    vec![Effect::AddCounters {
        target: *new_id,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}

// =============================================================================
// DiscardChoice
// =============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscardChoice {
    /// Opponent chooses which card is discarded (e.g. Raven's Crime).
    OpponentChooses,
    /// Controller chooses (the default for most discard effects).
    ControllerChooses,
    /// Random discard (e.g. Hymn to Tourach).
    Random,
}

// =============================================================================
// Condition
// =============================================================================

// TODO(serialize): `Condition::Custom` carries a bare `fn` pointer.
// Migrate per Section 12 in Phase 3.
#[derive(Clone, Debug)]
pub enum Condition {
    ControlPermanentMatching(ObjectFilter),
    OpponentControlsPermanentMatching(ObjectFilter),
    LifeAtOrAbove(PlayerId, i32),
    LifeAtOrBelow(PlayerId, i32),
    /// Number of cards in the player's hand meets `condition`.
    CardsInHand(PlayerId, CmcCondition),
    GraveyardCount(PlayerId, CmcCondition),
    IsYourTurn(PlayerId),
    /// `object` has `at_least` counters of `kind`, or had as it left (CR
    /// 608.2h): "then if it has three or more +1/+1 counters on it".
    HasCounters { object: ObjectId, kind: CounterKind, at_least: u32 },
    /// "If Chandra has dealt 3 or more damage this turn", counting what this
    /// resolution has dealt.
    DealtDamageThisTurn { source: ObjectId, at_least: u32 },
    /// "If it's a Spirit", "if that creature is a Bird, Frog, Otter, or
    /// Rat": `object` is there and matches `filter`, whose "you" is `you`.
    /// An id whose card this resolution moved is read as the permanent the
    /// card is now (CR 400.7j), so the condition can follow a return with
    /// the same id. False for an object that is gone and not found that way.
    ObjectMatches { object: ObjectId, filter: ObjectFilter, you: PlayerId },
    Custom(fn(&GameState) -> bool),
}

impl Condition {
    /// Evaluate against current state. The optional "source controller"
    /// needed by some filters' `You`/`Opponent` is read from the
    /// relevant condition's explicit `PlayerId` field.
    pub fn evaluate(&self, state: &GameState) -> bool {
        match self {
            Condition::ControlPermanentMatching(filter) => {
                // Evaluate for every player — "do I control a matching
                // permanent" interpreted as the canonical "player 0"
                // requires context we don't carry. We instead interpret
                // this variant as "does *any* player control a matching
                // permanent whose controller is the filter's `You`" —
                // which degenerates to "exists a permanent matching the
                // filter with that controller".
                //
                // For an explicit "player P controls X" test, use
                // `OpponentControlsPermanentMatching` with the right
                // filter. In Phase 1 we keep this simple: the filter's
                // own controller constraint decides which controllers
                // count. We pass an arbitrary `source_controller = 0`;
                // filters that don't use `You`/`Opponent` ignore it.
                state.objects.iter().any(|o|
                    o.is_permanent_on_battlefield()
                    && filter.matches(o, state, /*source=*/ 0))
            }
            Condition::OpponentControlsPermanentMatching(filter) => {
                state.objects.iter().any(|o|
                    o.is_permanent_on_battlefield()
                    && filter.matches(o, state, /*source=*/ 0))
            }
            Condition::LifeAtOrAbove(p, n) => {
                valid_player(state, *p) && state.player(*p).life >= *n
            }
            Condition::LifeAtOrBelow(p, n) => {
                valid_player(state, *p) && state.player(*p).life <= *n
            }
            Condition::CardsInHand(p, cond) => {
                if !valid_player(state, *p) { return false; }
                let n = state.zone_count(Zone::Hand(*p)) as u32;
                cond.matches(n)
            }
            Condition::GraveyardCount(p, cond) => {
                if !valid_player(state, *p) { return false; }
                let n = state.zone_count(Zone::Graveyard(*p)) as u32;
                cond.matches(n)
            }
            Condition::IsYourTurn(p) => state.active_player() == *p,
            Condition::HasCounters { object, kind, at_least } =>
                state.object_or_lki(*object)
                    .is_some_and(|o| o.count_counters(*kind) >= *at_least),
            Condition::DealtDamageThisTurn { source, at_least } =>
                crate::script::damage_dealt_by_this_turn(state, *source) >= *at_least,
            Condition::ObjectMatches { object, filter, you } => {
                let id = state.became_this_resolution(*object).unwrap_or(*object);
                state.objects.get(id).is_some_and(|o| filter.matches(o, state, *you))
            }
            Condition::Custom(f) => f(state),
        }
    }
}

// =============================================================================
// TokenDefinition
// =============================================================================

/// Token definition for [`Effect::CreateToken`].
#[derive(Clone, Debug)]
pub struct TokenDefinition {
    pub name: SmallString,
    pub colors: ColorSet,
    pub types: TypeLine,
    pub subtypes: SubtypeSet,
    pub power: Option<PtValue>,
    pub toughness: Option<PtValue>,
    pub keywords: Vec<KeywordAbility>,
    pub abilities: Vec<crate::triggers::TriggeredAbilityDef>,
}

/// One kind of card an [`Effect::SearchLibrary`] looks for, and where each
/// one found goes: the first find to `to[0]`, the next to `to[1]`. The
/// length of `to` is the most it may find.
#[derive(Clone, Debug)]
pub struct SearchFor {
    pub filter: ObjectFilter,
    pub to: Vec<SearchTo>,
}

impl SearchFor {
    /// "up to `count` [filter] cards", all put in the same place.
    pub fn up_to(count: u32, filter: ObjectFilter, to: SearchTo) -> Self {
        Self { filter, to: vec![to; count as usize] }
    }
}

/// Where a card found by an [`Effect::SearchLibrary`] is put.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchTo {
    /// Into the searching player's hand, revealed or not.
    Hand { reveal: bool },
    /// Onto the battlefield under the searching player's control.
    Battlefield { tapped: bool },
    Graveyard,
    Exile,
}

/// What [`Effect::ChooseAnyNumberFromZone`] does with the cards the
/// player picks. Each maps to the matching
/// [`crate::actions::ChoiceFollowUp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PickAction {
    /// Move the picked cards to the chooser's hand ("return … to hand").
    ReturnToHand,
    /// Discard the picked cards from hand.
    Discard,
    /// Sacrifice the picked permanents.
    Sacrifice,
    /// Exile the picked cards.
    Exile,
    /// Destroy the picked permanents (CR 701.8 — regeneration and
    /// indestructible apply via the normal destruction path).
    Destroy,
    /// Tap the picked permanents ("tap two untapped creatures you control":
    /// pair it with [`crate::targets::ObjectFilter::untapped_only`]).
    Tap,
}

/// Where chosen cards of an [`Effect::DigTopNTo`] go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum DigDest {
    /// Put chosen cards into `player`'s hand.
    Hand,
    /// Put chosen cards onto the battlefield under `player`'s control
    /// simultaneously (Collected Company).
    Battlefield,
    /// Put chosen cards onto the battlefield tapped under `player`'s control.
    BattlefieldTapped,
    /// Exile the chosen cards. `player` may play them, for that long.
    ExileToPlay(PlayUntil),
}

/// Replacement destination for a spell countered by [`Effect::CounterTo`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CounterDestination {
    /// Standard CR 701.5a destination: owner's graveyard.
    Graveyard,
    /// Owner's hand (Remand).
    Hand,
    /// Exile (Dissipate, Syncopate).
    Exile,
    /// Top of owner's library (Memory Lapse).
    TopOfLibrary,
    /// Bottom of owner's library (Hinder, Condescend-kin).
    BottomOfLibrary,
}

/// Where the unchosen looked-at cards of an [`Effect::DigTopN`] go
/// once the player has (optionally) taken one to hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DigRest {
    /// "…put the rest on the bottom of your library in a random
    /// order." The dominant impulse-dig tail (Esika, most "look at
    /// the top N" cards).
    BottomRandom,
    /// "…put the rest into your graveyard." (e.g. "reveal the top N,
    /// put a land into your hand, the rest into your graveyard".)
    Graveyard,
}

/// Where the matched card of an [`Effect::RevealUntil`] goes once it's
/// found on top of the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RevealDest {
    /// "…put it into your hand." (the dominant case — impulse tutors
    /// like Lead the Stampede, Vanguard of Brimaz).
    Hand,
    /// "…put it onto the battlefield." (e.g. land/creature ramp such as
    /// Oath of Druids, Bloodbond March).
    Battlefield,
    /// "…then puts those cards into their graveyard" (Undercity Informer),
    /// with [`DigRest::Graveyard`] for the rest.
    Graveyard,
}

/// One row of an [`Effect::RollDie`] outcome table (CR 706). When the
/// rolled result falls in the inclusive `[min, max]` range, `effect`
/// resolves. The dice-roll counterpart of [`Effect::FlipCoin`]'s
/// win/lose branches; wrap multiple effects in `Effect::Sequence`.
/// (Distinct from `crate::replacement::DieOutcome`, which is a *death*
/// replacement result, not a die roll.)
#[derive(Clone, Debug)]
pub struct RollOutcome {
    /// Lowest result (inclusive) that selects this row.
    pub min: u32,
    /// Highest result (inclusive) that selects this row.
    pub max: u32,
    /// What resolves when the roll lands in `[min, max]`.
    pub effect: Box<Effect>,
}

/// Canonical commodity-token kinds whose printed activated abilities
/// the engine knows how to wire. Each variant has a hardcoded
/// [`TokenDefinition`] (types, colors, P/T, name) plus a canonical
/// [`crate::registry::ActivatedAbilityDef`] list that
/// [`Effect::CreateCommodityToken`] stashes on the minted
/// [`crate::objects::GameObject`]'s `intrinsic_activated_abilities`.
///
/// The token is colorless and a plain artifact unless noted. Activations
/// are listed alongside their CR / fidelity notes — anything labeled
/// **FIDELITY GAP** mints correctly but resolves with a documented
/// approximation pending more engine work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CommodityToken {
    /// CR 701.55 — Treasure. `{T}, Sacrifice this artifact: Add one
    /// mana of any color.` **FIDELITY GAP**: a color-choice prompt
    /// isn't wired into the activation path yet, so the activation
    /// is currently emitted only as the *cost* shape (mana-ability
    /// tap+sacrifice); the effect adds one colorless mana as a
    /// placeholder. Future work routes through a `ChooseManaColor`
    /// follow-up, after which Treasure becomes faithful.
    Treasure,
    /// CR 701.50 — Clue. `{2}, Sacrifice this artifact: Draw a card.`
    /// Fully wired.
    Clue,
    /// CR 701.48 — Food. `{2}, {T}, Sacrifice this artifact: You gain
    /// 3 life.` Fully wired.
    Food,
    /// CR 701.56 — Powerstone. `{T}: Add {C}. This mana can't be
    /// spent to cast a nonartifact spell.` **FIDELITY GAP**: the
    /// "can't be spent on …" restriction (CR 106.7) isn't yet
    /// implemented; the activation simply adds `{C}`. The basic mana
    /// production unblocks every Powerstone-touching card.
    Powerstone,
    /// CR 701.51 — Incubator. Currently mints the token (a colorless
    /// `0/0` Phyrexian artifact creature with the printed +1/+1
    /// counters from the Incubate effect upstream) but does NOT yet
    /// wire the `{2}: Transform this artifact` activation, which
    /// depends on the multi-face / transform engine subsystem still
    /// outstanding. Listed here so it can light up once transform is
    /// online.
    Incubator,
    /// CR 701.x — Blood. `{1}, {T}, Sacrifice this artifact, Discard a
    /// card: Draw a card.` Fully wired (rummaging filter-loot).
    Blood,
    /// Map. `{1}, {T}, Sacrifice this artifact: Target creature you
    /// control explores. Activate only as a sorcery.` Fully wired via
    /// [`Effect::Explore`].
    Map,
}

impl CommodityToken {
    /// The artifact type the token has and is named after, as the handle
    /// every interner gives it.
    pub fn subtype(self) -> SmallString {
        crate::types::seeded_subtype(self.display_name())
            .expect("every commodity kind is a listed artifact type")
    }

    /// The token's subtypes: its one artifact type.
    pub fn subtypes(self) -> SubtypeSet {
        let mut set = SubtypeSet::default();
        set.0.insert(self.subtype());
        set
    }

    /// The token's printed name (also its artifact subtype, e.g. "Artifact —
    /// Treasure").
    pub fn display_name(self) -> &'static str {
        match self {
            CommodityToken::Treasure => "Treasure",
            CommodityToken::Clue => "Clue",
            CommodityToken::Food => "Food",
            CommodityToken::Powerstone => "Powerstone",
            CommodityToken::Incubator => "Incubator",
            CommodityToken::Blood => "Blood",
            CommodityToken::Map => "Map",
        }
    }
}

/// Definition for [`Effect::CreateEmblem`]. Emblems are objects in
/// the command zone with no characteristics beyond a name — their
/// behavior is entirely their `statics` + `abilities`.
///
/// * `statics` — continuous effects the emblem installs (the anthem
///   class: "Creatures you control get +2/+2", "have flying"). Build
///   them with `source: NULL_OBJECT_ID` (or any placeholder) and the
///   correct `controller` — [`create_emblem`] overwrites `.source`
///   with the freshly-minted emblem id before installing. Use
///   `Duration::Permanent` (emblems never leave the command zone).
/// * `abilities` — triggered abilities ("At the beginning of your end
///   step, …"). [`create_emblem`] stores them on the emblem object's
///   `granted_triggered_abilities` with ids remapped into the granted
///   range and `trigger_zones` forced to `Command`, so the existing
///   trigger collection + resolution fire them (the emblem has no
///   registry def — same dispatch as `Effect::GrantTriggeredAbility`).
#[derive(Clone, Debug, Default)]
pub struct EmblemDefinition {
    pub name: SmallString,
    pub statics: Vec<crate::layers::ContinuousEffect>,
    pub abilities: Vec<crate::triggers::TriggeredAbilityDef>,
}

impl TokenDefinition {
    /// Add a printed static ability of the token (CR 604), such as a
    /// characteristic-defining "this token's power and toughness are each
    /// equal to …" (CR 604.3). Same contract as
    /// `CardDefinition::with_static`: each part's source is
    /// [`crate::objects::NULL_OBJECT_ID`] and the engine installs the
    /// parts as the token enters. The struct cannot take a field (it is a
    /// complete literal in the generated catalog), so the definition rides
    /// in `abilities` behind [`crate::triggers::TriggerCondition::PrintedStatic`];
    /// [`Self::to_characteristics`] moves it into the token's
    /// characteristics, where a copy of the token finds it too.
    pub fn with_static(mut self, parts: Vec<crate::layers::ContinuousEffect>) -> Self {
        fn no_effect(_: &GameState, _: &crate::triggers::PendingTrigger,
                     _: &crate::registry::CardRegistry) -> Vec<Effect> { Vec::new() }
        self.abilities.push(crate::triggers::TriggeredAbilityDef {
            id: 0,
            trigger_condition: crate::triggers::TriggerCondition::PrintedStatic(
                crate::layers::StaticAbilityDef::new(parts)),
            intervening_if: None,
            effect: no_effect,
            trigger_zones: Vec::new(),
            frequency: crate::triggers::TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        });
        self
    }

    /// Add a printed static replacement effect of the token (CR 614 / A1.5ec).
    /// Same contract as `CardDefinition::with_replacement`.
    pub fn with_replacement(mut self, effect: crate::replacement::ReplacementEffect) -> Self {
        fn no_effect(_: &GameState, _: &crate::triggers::PendingTrigger,
                     _: &crate::registry::CardRegistry) -> Vec<Effect> { Vec::new() }
        self.abilities.push(crate::triggers::TriggeredAbilityDef {
            id: 0,
            trigger_condition: crate::triggers::TriggerCondition::PrintedStatic(
                crate::layers::StaticAbilityDef::from_replacements(vec![effect])),
            intervening_if: None,
            effect: no_effect,
            trigger_zones: Vec::new(),
            frequency: crate::triggers::TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        });
        self
    }

    /// The token's printed triggered abilities: `abilities` without the
    /// static carriers.
    pub fn triggered_abilities(&self)
        -> impl Iterator<Item = &crate::triggers::TriggeredAbilityDef>
    {
        self.abilities.iter().filter(|a| !matches!(a.trigger_condition,
            crate::triggers::TriggerCondition::PrintedStatic(_)))
    }

    /// Build the [`Characteristics`] block a token would have on the
    /// battlefield.
    pub fn to_characteristics(&self) -> Characteristics {
        let statics: Vec<crate::layers::StaticAbilityDef> = self.abilities.iter()
            .filter_map(|a| match &a.trigger_condition {
                crate::triggers::TriggerCondition::PrintedStatic(def) => Some(def.clone()),
                _ => None,
            }).collect();
        Characteristics {
            name: self.name,
            mana_cost: None,
            colors: self.colors,
            types: self.types,
            subtypes: self.subtypes.clone(),
            supertypes: SupertypeSet::default(),
            power: self.power,
            toughness: self.toughness,
            loyalty: None,
            abilities_text: Vec::new(),
            keywords: self.keywords.clone(),
            is_aura: false,
            is_fortification: false,
            is_class: false,
            // Tokens are never Sagas.
            saga_final_chapter: None,
            lost_printed_abilities: false,
            every_creature_type: self.keywords.contains(
                &KeywordAbility::Changeling),
            // Tokens aren't cast, so "can't be countered" never applies.
            cant_be_countered: false,
            cast_timing: None,
            static_abilities: (!statics.is_empty()).then(|| statics.into()),
            enchant: None,
        }
    }
}

// =============================================================================
// KeywordAbility
// =============================================================================

#[derive(Clone, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum KeywordAbility {
    // Evergreen
    Flying, FirstStrike, DoubleStrike, Deathtouch,
    Haste, Hexproof, Indestructible, Lifelink, Menace,
    Reach, Trample, Vigilance, Ward(crate::mana::ManaCost), Flash,
    Defender,
    /// CR 702.18 — Shroud. "This permanent or player can't be the
    /// target of spells or abilities." Static marker, parallel to
    /// [`KeywordAbility::Hexproof`] and enforced beside it in
    /// [`crate::targets::TargetRequirement::matches_choice`] for a
    /// permanent. No player can have it yet (A1.5ke).
    Shroud,
    /// CR 702.14 — Landwalk. "This creature can't be blocked as long
    /// as defending player controls a [land subtype]." The payload is
    /// the interned land-subtype name ("Forest", "Island", …),
    /// interned at card registration exactly like
    /// [`ProtectionQuality::CreatureType`]. Enforced in
    /// [`crate::combat::GameState::block_constraints`] via subtype
    /// membership on the defending player's lands.
    Landwalk(SmallString),
    // --- Static per-pairing evasion (CR 509.1b). Fully enforced in
    //     `combat::GameState::blocker_eligible`; honest L2-pass. ---
    /// CR 702.36b — Fear. Blockable only by artifact and/or black
    /// creatures.
    Fear,
    /// CR 702.13b — Intimidate. Blockable only by artifact creatures
    /// and/or creatures that share a color with it.
    Intimidate,
    /// CR 702.28b/c — Shadow. A creature with shadow can block (and be
    /// blocked by) only creatures with shadow; one without can't block
    /// or be blocked by a creature with shadow.
    Shadow,
    /// CR 702.31b — Horsemanship. Blockable only by creatures with
    /// horsemanship.
    Horsemanship,
    /// CR 702.72b — Skulk. Can't be blocked by creatures with greater
    /// power.
    Skulk,
    // --- Pre-wired deferred markers (Pass 2). Recognized so source
    //     compiles and the catalog records the keyword, but rules
    //     behavior is NOT implemented. `semantic::stub_reason` reports
    //     any vanilla/french-vanilla card carrying one as an L3 stub
    //     so it is quarantined (never landed) until a future pass
    //     implements real semantics. Several are parametrized in real
    //     MTG (Soulshift N, Devour N, …); kept unit here — a future
    //     pass refactors to carry the payload when wiring behavior. ---
    /// CR 702.22 — Banding. A *choice-control* ability: it changes
    /// **which player** assigns combat damage. Wired (Pass 4.2b) for
    /// the blocking side — when an attacker is blocked by a creature
    /// with banding, the engine yields the `DistributeDamage`
    /// decision to the defending player (the banding blocker's
    /// controller) instead of the attacker's controller (see
    /// [`crate::combat::GameState::damage_assignment_chooser`]). The
    /// attacking-side (a band choosing how its blockers assign to it)
    /// is not modeled — the engine has no band grouping and each
    /// blocker deals all its damage to its one attacker, so there is
    /// no such choice to redirect. Phase-1 simplification: a single
    /// combined distribution decision, so a mixed banding/non-banding
    /// attacker batch routes wholly to the defender (exact for the
    /// common single-attacker / all-banding / no-banding cases).
    Banding,
    /// CR 702.172 — Warp (an alternative-cost / exile-return cast
    /// modifier). Deferred alongside Banding: it's a cast-time
    /// mechanic, not a static/triggered marker, so a recognized
    /// no-op would misrepresent the card. Recorded as a deferred
    /// marker so its cards stay honestly quarantined.
    Warp,
    // --- Long tail (Pass 3.6). Synthesized keyword triggers /
    //     enters-with-counters; honest L2-pass. ---
    /// CR 702.100a — Evolve. "Whenever a creature you control enters,
    /// if it has greater power or toughness than this creature, put a
    /// +1/+1 counter on this creature."
    Evolve,
    /// CR 702.62a — Fading N. Enters with N fade counters; at your
    /// upkeep remove one, and if you can't, sacrifice it.
    Fading(u8),
    /// CR 702.61a — Vanishing N. As Fading but with time counters.
    Vanishing(u8),
    /// CR 702.46a — Soulshift N. "When this permanent is put into a
    /// graveyard from the battlefield, you may return target Spirit card
    /// with mana value N or less from your graveyard to your hand." A
    /// synthesized death trigger, one for each instance (CR 702.46b),
    /// with N in its sentinel id. Its controller chooses the target as it
    /// goes on the stack and is asked whether to return the card as it
    /// resolves (A1.5jy).
    Soulshift(u8),
    /// CR 702.41a — Scavenge [cost]. "[cost], Exile this card from
    /// your graveyard: Put a number of +1/+1 counters equal to this
    /// card's power on target creature. Activate only as a sorcery."
    /// Fully wired (Pass 4.4b): the cost-bearing keyword is synthesized
    /// by [`crate::registry::CardRegistry::register`] into a graveyard
    /// activated ability (sorcery speed, exile-self cost) whose effect
    /// reads the card's printed power and places that many +1/+1
    /// counters on the target via the counter-placement pipeline.
    Scavenge(crate::mana::ManaCost),
    /// CR 702.73a — Changeling. "This is every creature type." DEBT:
    /// the all-types CDA is recognized but inert — no tribal-matters
    /// card exists in the catalog (same posture as Afterlife's
    /// missing Spirit subtype).
    Changeling,
    // --- Enters-with-counters / ETB scaling (Pass 3.5). Folded into
    //     `collect_etb_replacements` so counters are present *as the
    //     permanent enters* (CR 614 replacement — composes with
    //     Hardened Scales/Doubling Season, beats the 0/0 SBA). The
    //     choice-driven parts use a documented deterministic Phase-1
    //     policy (decline / minimum). Honest L2-pass.
    /// CR 702.43a — Modular N. Enters with N +1/+1 counters. DEBT:
    /// the dies→move-counters half declines under Phase-1 policy.
    Modular(u8),
    /// CR 702.57a — Graft N. Enters with N +1/+1 counters. DEBT:
    /// the another-creature-ETB move-a-counter half declines.
    Graft(u8),
    /// CR 702.54a — Bloodthirst N. Enters with N +1/+1 counters if
    /// an opponent was dealt damage this turn.
    Bloodthirst(u8),
    /// CR 702.43a — Sunburst. Enters with a +1/+1 counter per color
    /// of mana spent to cast it. Fully wired (Pass 4.3): the cast
    /// path records the spent-color set on the stack entry, threads
    /// it onto the permanent's `colors_paid`, and the keyword-ETB
    /// counter branch places that many +1/+1 counters as it enters
    /// (composes with Hardened Scales / Doubling Season). Permanents
    /// that enter without being cast spent no mana → 0 counters,
    /// which is the correct result. (Charge-counter Sunburst on
    /// noncreature artifacts uses +1/+1 here — no charge-counter
    /// catalog card exercises the distinction.)
    Sunburst,
    /// CR 702.37a — Amplify N. "As this enters, you may reveal any
    /// number of cards from your hand that share a creature type
    /// with it. It enters with N +1/+1 counters for each." Fully
    /// wired (Pass 4.1d): ETB synthesized trigger →
    /// [`Effect::AmplifyReveal`] posts a real `PickCards{0,all}` over
    /// type-sharing hand cards; the follow-up reveals them and adds
    /// N×count counters. Same Phase-1 timing DEBT as Devour.
    Amplify(u8),
    /// CR 702.82a — Devour N. "As this enters, you may sacrifice any
    /// number of creatures. It enters with N +1/+1 counters for each
    /// creature sacrificed." Fully wired (Pass 4.1c): ETB synthesized
    /// trigger → [`Effect::DevourSacrifice`] posts a real
    /// `PickCards{0,all}`; the follow-up sacrifices the picks and
    /// adds N×count counters. DEBT: applied just after entry rather
    /// than as a true ETB replacement (no 0/0 Devour creature
    /// exists, so the brief SBA window is harmless).
    Devour(u8),
    /// CR 702.96a — Unleash. "You may have this enter with a +1/+1
    /// counter on it. It can't block as long as it has a +1/+1
    /// counter on it." Fully wired (Pass 4.1e): ETB synthesized
    /// trigger → [`Effect::UnleashCounter`] posts a real
    /// `PickCards{0,1}` (pick self = yes); the can't-block static is
    /// enforced in [`crate::combat::GameState::blocker_eligible`].
    Unleash,
    /// CR 702.136a — Riot. Enters with your choice of a +1/+1
    /// counter or haste. Phase-1 deterministically takes the +1/+1
    /// counter.
    Riot,
    // --- Combat statics, block-time (Pass 3.4). Synthesized as
    //     keyword-born stack triggers in `engine`; honest L2-pass.
    /// CR 702.25a — Flanking. "Whenever a creature without flanking
    /// blocks a creature with flanking, the blocking creature gets
    /// −1/−1 until end of turn." One trigger per flanking instance.
    Flanking,
    /// CR 702.23a — Rampage N. "Whenever this creature becomes
    /// blocked, it gets +N/+N until end of turn for each creature
    /// blocking it beyond the first."
    Rampage(u8),
    /// CR 702.46a — Bushido N. "Whenever this creature blocks or
    /// becomes blocked, it gets +N/+N until end of turn."
    Bushido(u8),
    /// CR 702.39a — Provoke. "Whenever this attacks, you may have it
    /// provoke target creature defending player controls. If you do,
    /// untap that creature and it blocks this creature this combat
    /// if able." Fully wired (Pass 4.2c): synthesized on
    /// AttacksDeclared → [`Effect::ProvokeChoice`] posts a real
    /// `PickCards{0,1}` over the defender's creatures; the follow-up
    /// untaps the pick and records `combat.must_block`, which
    /// `apply_declared_blockers` enforces by auto-injecting the
    /// forced block when the creature is able.
    Provoke,
    // --- Attack / combat-damage triggered (Pass 3.3). Synthesized as
    //     keyword-born stack triggers in `engine`; honest L2-pass.
    /// CR 702.86a — Annihilator N. "Whenever this creature attacks,
    /// defending player sacrifices N permanents." Multiple instances
    /// trigger separately (CR 702.86b).
    Annihilator(u32),
    /// CR 702.83a — Exalted. "Whenever a creature you control attacks
    /// alone, that creature gets +1/+1 until end of turn." One
    /// trigger per permanent you control with exalted.
    Exalted,
    /// CR 702.92a — Battle cry. "Whenever this creature attacks, each
    /// other attacking creature gets +1/+0 until end of turn."
    BattleCry,
    /// CR 702.139a — Mentor. "Whenever this creature attacks, put a
    /// +1/+1 counter on target attacking creature with lesser power."
    /// Phase-1 picks the target deterministically (lowest power, then
    /// lowest id).
    Mentor,
    /// CR 702.104a — Dethrone. "Whenever this creature attacks the
    /// player with the most life or tied for most life, put a +1/+1
    /// counter on it."
    Dethrone,
    /// CR 702.111a — Renown N. "Whenever this creature deals combat
    /// damage to a player, if it isn't renowned, put N +1/+1 counters
    /// on it and it becomes renowned." Latches on
    /// [`crate::types::PermanentStatus::renowned`].
    Renown(u32),
    /// CR 702.151a — Enlist. "As this attacks, you may tap a
    /// nonattacking creature you control without summoning sickness;
    /// add its power to this creature's power until end of turn."
    /// Fully wired (Pass 4.1): synthesized on AttacksDeclared →
    /// [`Effect::EnlistTap`] posts a real `PickCards{0,1}` choice;
    /// the [`crate::actions::ChoiceFollowUp::EnlistTap`] follow-up
    /// taps the pick and pumps the enlister.
    Enlist,
    // --- Death-triggered, returning / token (Pass 3.2). Synthesized
    //     as keyword-born stack triggers in `engine`; honest L2-pass.
    /// CR 702.92e — Undying. "When this dies, if it had no +1/+1
    /// counters on it, return it to the battlefield under its
    /// owner's control with a +1/+1 counter on it."
    Undying,
    /// CR 702.78e — Persist. As Undying but the gate/return counter
    /// is a −1/−1 counter.
    Persist,
    /// CR 702.107a — Afterlife N. "When this dies, create N 1/1
    /// white and black Spirit creature tokens with flying."
    Afterlife(u32),
    // --- Damage-as-counters / poison (Pass 3.1). Fully enforced in
    //     `combat::GameState::deal_damage`; honest L2-pass. ---
    /// CR 702.90b — Wither. Damage this deals to a creature is dealt
    /// as that many −1/−1 counters instead of being marked.
    Wither,
    /// CR 702.91b/c — Infect. Damage this deals to a creature is
    /// dealt as −1/−1 counters; damage to a player is dealt as that
    /// many poison counters instead of life loss.
    Infect,
    /// CR 702.180c — Toxic N. When this deals combat damage to a
    /// player, that player also gets N poison counters (the combat
    /// damage / life loss still happens — toxic is *in addition*).
    Toxic(u8),
    /// CR 702.16 — Protection from a quality. DEBT: can't be dealt
    /// damage by, equipped/enchanted by, blocked by, or targeted by
    /// sources that match the quality.
    Protection(ProtectionQuality),
    // Returning / frequent
    Convoke, Delve, Improvise, Prowess, Affinity(SubtypeFilter),
    Equip(crate::mana::ManaCost), Enchant(EnchantFilter),
    /// CR 702.29a — Cycling. The payload is the mana in the cost. A cost of
    /// another kind (Street Wraith pays 2 life) leaves it empty, and the card
    /// file writes the ability, marked in
    /// [`crate::registry::ActivationCost::cycling`].
    Cycling(crate::mana::ManaCost),
    /// CR 702.29e — Typecycling: "Plainscycling {2}", "Basic landcycling
    /// {1}". Built with [`Self::typecycling`]; boxed to keep the enum small.
    Typecycling(Box<Typecycling>),
    Flashback(crate::mana::ManaCost),
    Kicker(crate::mana::ManaCost), Madness(crate::mana::ManaCost),
    Morph(crate::mana::ManaCost), Manifest,
    // Set-specific (extensible)
    Surveil(u32), Explore, Adapt(u32),
    Foretell(crate::mana::ManaCost), Learn, Connive,
    Discover(u32), Bargain, Offspring(crate::mana::ManaCost),
    Impending { mana_cost: crate::mana::ManaCost, time_counters: u32 },
    /// CR 702.40 — Storm. "When you cast this spell, copy it for each
    /// other spell that was cast before it this turn." Wired as a
    /// [`crate::triggers::TriggeredAbilityDef`] via
    /// [`crate::keywords::storm_trigger_def`].
    Storm,
    /// CR 702.85 — Cascade. "When you cast this spell, exile cards
    /// from the top of your library until you exile a nonland card
    /// with mana value less than this spell's. You may cast that
    /// card without paying its mana cost. Put the exiled cards on
    /// the bottom of your library in a random order." Wired via
    /// [`crate::keywords::cascade_trigger_def`].
    Cascade,
    Custom { name: String, implementation: KeywordImpl },
}

/// A keyword whatever its number or cost, as a card asks for it: "with
/// toxic", "with a cycling ability". [`KeywordAbility`] compares both.
///
/// Only keywords that the cards printing them carry are here. Most cards with
/// kicker, foretell or madness don't, and a filter for one would miss them
/// without a word. `Cycling` includes typecycling (CR 702.29f).
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum KeywordKind { Toxic, Modular, Cycling, Flashback }

impl KeywordKind {
    /// Is `keyword` of this kind?
    pub fn includes(self, keyword: &KeywordAbility) -> bool {
        match self {
            Self::Toxic => matches!(keyword, KeywordAbility::Toxic(_)),
            Self::Modular => matches!(keyword, KeywordAbility::Modular(_)),
            Self::Cycling => matches!(keyword,
                KeywordAbility::Cycling(_) | KeywordAbility::Typecycling(_)),
            Self::Flashback => matches!(keyword, KeywordAbility::Flashback(_)),
        }
    }
}

impl KeywordAbility {
    /// "[Type]cycling [cost]" (CR 702.29e).
    pub fn typecycling(cost: crate::mana::ManaCost, find: CyclingFor) -> Self {
        Self::Typecycling(Box::new(Typecycling { cost, find }))
    }
}

/// The cost of a typecycling ability, and what it searches for.
#[derive(Clone, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Typecycling {
    pub cost: crate::mana::ManaCost,
    pub find: CyclingFor,
}

/// What a typecycling ability searches for: a subtype, or card types with
/// any supertypes (CR 702.29e).
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CyclingFor {
    /// "Plainscycling", "Slivercycling": any card with the subtype, by its
    /// interned name.
    Subtype(SmallString),
    /// "Basic landcycling", "Artifact landcycling": a card with every one of
    /// these.
    Types { supertypes: crate::types::SupertypeSet, types: crate::types::TypeLine },
}

impl CyclingFor {
    pub const BASIC_LAND: Self = Self::Types {
        supertypes: crate::types::SupertypeSet(crate::types::SupertypeSet::BASIC),
        types: crate::types::TypeLine(crate::types::TypeLine::LAND),
    };
    pub const ARTIFACT_LAND: Self = Self::Types {
        supertypes: crate::types::SupertypeSet(0),
        types: crate::types::TypeLine(crate::types::TypeLine::ARTIFACT | crate::types::TypeLine::LAND),
    };

    /// The cards it finds.
    pub fn filter(self) -> ObjectFilter {
        match self {
            Self::Subtype(subtype) => ObjectFilter::new().with_subtype_sym(subtype),
            Self::Types { supertypes, types } =>
                ObjectFilter::new().with_types(types).with_supertypes(supertypes),
        }
    }
}

/// Placeholder for keyword implementation details. Filled in once the
/// registry-dispatched keyword system (Tasks #15-16) lands.
#[derive(Clone, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KeywordImpl;

/// CR 702.16 — Quality a Protection keyword grants immunity against.
#[derive(Clone, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ProtectionQuality {
    /// "Protection from red" — matches sources that are that color.
    Color(Color),
    /// "Protection from all colors" — any source with any color.
    AnyColor,
    /// "Protection from Goblins" — matches by subtype name.
    CreatureType(SmallString),
    /// "Protection from multicolored" — matches sources with two or
    /// more colors (Guildscorn Ward).
    Multicolored,
    /// "Protection from monocolored" — matches sources with exactly one
    /// color.
    Monocolored,
    /// "Protection from spells that are one or more colors"
    /// (Emrakul, the Aeons Torn). Matches only colored SPELLS (on the
    /// stack or being cast), never permanents or abilities (CR 702.16b).
    ColoredSpells,
    /// "Protection from everything" (Pristine Angel-style).
    Everything,
    /// "Protection from colorless" (Giver of Runes): sources with no color.
    Colorless,
    /// "Protection from artifacts" (Jeweled Spirit): sources with any of
    /// these card types.
    CardType(TypeLine),
    /// "Protection from the chosen color" (Voice of All): the color chosen as
    /// the source of the effect entered
    /// ([`crate::objects::GameObject::chosen_color`]). Only for a printed
    /// static that grants the keyword (`conditional_self`, `attached_*`,
    /// `filtered_*`): the layer system puts [`Self::Color`] in its place, or
    /// grants nothing if no color was chosen. It matches no source itself.
    ChosenColor,
}

impl ProtectionQuality {
    /// Does a source matching these characteristics carry this quality?
    /// Equivalent to [`Self::matches_source_with_spell_flag`] with
    /// `is_spell = false` (permanents, abilities, combat blockers).
    pub fn matches_source(&self, source: &Characteristics) -> bool {
        self.matches_source_with_spell_flag(source, false)
    }

    /// Does a source matching these characteristics carry this quality,
    /// given whether the source is a spell (`is_spell = true` for spells
    /// being cast or on the stack; `false` for permanents and abilities)?
    pub fn matches_source_with_spell_flag(
        &self,
        source: &Characteristics,
        is_spell: bool,
    ) -> bool {
        match self {
            Self::Everything => true,
            Self::Color(c) => source.colors.contains(*c),
            Self::AnyColor => !source.colors.is_colorless(),
            Self::ColoredSpells => is_spell && !source.colors.is_colorless(),
            Self::Multicolored => source.colors.0.count_ones() >= 2,
            Self::Monocolored => source.colors.0.count_ones() == 1,
            Self::CreatureType(name) => source.subtypes.contains(*name),
            Self::Colorless => source.colors.is_colorless(),
            Self::CardType(types) => source.types.0 & types.0 != 0,
            Self::ChosenColor => false,
        }
    }
}

/// Filter for subtypes (used by Affinity, etc.).
#[derive(Clone, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SubtypeFilter(pub SmallString);

/// Filter for what an aura can enchant.
#[derive(Clone, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EnchantFilter {
    pub filter: String,
}

// =============================================================================
// Helpers — private to this module
// =============================================================================

fn valid_player(state: &GameState, p: PlayerId) -> bool {
    (p as usize) < state.players.len()
}

/// CR 800.4b: an object cannot enter or change to a departed player's
/// control. Also rejects the illegal-target player sentinel (A1.5aw)
/// before any zone move, controller assignment, event, or delayed revert.
fn can_receive_control(state: &GameState, p: PlayerId) -> bool {
    state.can_receive_control(p)
}

/// CR 701.25 — greedy proliferate. Choose every permanent and player
/// that has a counter and add one of each kind already present.
/// Object counters emit `CounterAdded`; player counters currently
/// don't have a dedicated event (silent mutation) — add one when the
/// trigger system grows a poison/energy listener.
fn proliferate(state: &mut GameState) {
    // --- Permanents on the battlefield ---
    // Each (permanent, kind) placement is an independent
    // would-place-counters event per CR 614 — route each through
    // `place_counters` individually, not batched.
    let targets: Vec<(ObjectId, Vec<CounterKind>)> = state.objects
        .objects_in_zone(Zone::Battlefield)
        .filter_map(|o| {
            let mut kinds: Vec<CounterKind> = o.counters.keys().copied()
                .filter(|&kind| !o.is_class_level(kind)).collect();
            if kinds.is_empty() { return None; }
            // Deterministic order so triggers replay identically.
            kinds.sort_by_key(|k| format!("{:?}", k));
            Some((o.id, kinds))
        })
        .collect();
    for (id, kinds) in targets {
        for kind in kinds {
            state.place_counters(
                crate::replacement::CounterTarget::Object(id), kind, 1);
        }
    }

    // --- Players with counters ---
    // Player-side counter types Phase 1 tracks: poison, energy,
    // experience. Poison/Energy route through `place_counters` so
    // any future player-target replacements apply uniformly.
    // `experience` has no `CounterKind` variant yet — incremented
    // directly until one is added.
    let np = state.num_players();
    for p in 0..np {
        let (has_poison, has_energy, has_experience) = {
            let pl = state.player(p);
            (pl.poison_counters > 0, pl.energy > 0, pl.experience > 0)
        };
        if has_poison {
            state.place_counters(
                crate::replacement::CounterTarget::Player(p),
                CounterKind::Poison, 1);
        }
        if has_energy {
            state.place_counters(
                crate::replacement::CounterTarget::Player(p),
                CounterKind::Energy, 1);
        }
        if has_experience {
            state.player_mut(p).experience += 1;
        }
    }
}

fn owner_of(state: &GameState, id: ObjectId) -> Option<PlayerId> {
    state.objects.get(id).map(|o| o.owner)
}

pub(crate) fn lose_life(state: &mut GameState, p: PlayerId, amount: u32) {
    if !valid_player(state, p) || amount == 0 { return; }
    state.player_mut(p).life -= amount as i32;
    state.emit(GameEvent::LifeLost { player: p, amount });
    // CR 704.5a (life ≤ 0 loses) is applied by SBA (Task #14), not
    // here — we only surface the life-loss event.
}

fn mill_one_card(state: &mut GameState, p: PlayerId) {
    if !valid_player(state, p) { return; }
    let Some(&top) = state.player(p).library_top_to_bottom.first() else {
        return;
    };
    state.move_object_to_zone(top, Zone::Graveyard(p), MoveCause::SpellResolution);
    state.emit(GameEvent::Milled { player: p, object_id: top });
}

fn discard_cards(
    state: &mut GameState,
    p: PlayerId,
    count: u32,
    choice: &DiscardChoice,
) {
    if !valid_player(state, p) || count == 0 { return; }
    let hand_ids = state.objects.ids_in_zone_sorted(Zone::Hand(p));
    if hand_ids.is_empty() { return; }
    let take = (count as usize).min(hand_ids.len());

    match choice {
        DiscardChoice::Random => {
            // Engine-chosen randomness — no agent decision needed.
            use rand::seq::SliceRandom;
            use rand::SeedableRng;
            let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(
                state.rng_seed.wrapping_add(p as u64 + 0x01));
            state.rng_seed = state.rng_seed.wrapping_add(1);
            let mut shuffled = hand_ids.clone();
            shuffled.shuffle(&mut rng);
            for id in shuffled.into_iter().take(take) {
                // Madness-aware discard helper: the card routes to
                // exile with `madness_pending=true` when it has the
                // Madness keyword, else to graveyard as before.
                let _ = state.discard_object(p, id, MoveCause::SpellResolution);
            }
        }
        DiscardChoice::ControllerChooses | DiscardChoice::OpponentChooses => {
            let choosing_player = match choice {
                DiscardChoice::ControllerChooses => p,
                DiscardChoice::OpponentChooses => {
                    // Single-opponent simplification: pick the player
                    // clockwise from `p` (APNAP order). Multiplayer
                    // "one chosen opponent" staging is Phase 2-B work.
                    let n = state.num_players();
                    (p + 1) % n
                }
                _ => unreachable!(),
            };
            let stack_entry = state.currently_resolving
                .expect("discard_cards: no currently_resolving stack \
                         entry — Discard must execute inside a stack \
                         resolution");
            state.pending_choice_follow_up = Some(
                crate::actions::ChoiceFollowUp::Discard { player: p });
            state.push_pending_choice(
                choosing_player,
                crate::actions::ChoiceContext::ResolvingStack(stack_entry),
                crate::actions::ChoiceKind::PickCards {
                    candidates: hand_ids,
                    min: take as u32,
                    max: take as u32,
                },
            );
        }
    }
}

/// "enters the battlefield tapped and attacking" — tap silently
/// (CR 613.10c-adjacent: entering tapped is not "becomes tapped", so
/// no Tapped event / trigger) and, if combat is active, declare the
/// object as an attacker WITHOUT a CreatureAttacks event (CR 508.3a —
/// it was never declared, so attack triggers don't fire). The defender
/// is the one the controller's existing attackers are already
/// attacking (these riders fire on attack triggers), falling back to
/// the lowest-id opponent.
pub(crate) fn enter_tapped_attacking(state: &mut GameState, id: ObjectId, controller: PlayerId) {
    enter_attacking(state, id, controller, true);
}

/// [`enter_tapped_attacking`], tapped or not: "a token that's attacking"
/// is untapped unless the effect says "tapped and attacking".
pub(crate) fn enter_attacking(state: &mut GameState, id: ObjectId, controller: PlayerId, tapped: bool) {
    if tapped { state.objects.tap(id); }
    let defending_player = state.combat.as_ref().and_then(|c| {
        c.attackers.iter()
            .filter(|a| state.objects.get(a.object_id)
                .is_some_and(|o| o.controller == controller))
            .map(|a| a.defending_player)
            .next()
    }).unwrap_or_else(|| {
        (0..state.num_players()).find(|p| *p != controller).unwrap_or(0)
    });
    if let Some(combat) = state.combat.as_mut() {
        combat.any_attacked = true;
        combat.attackers.push(crate::combat::AttackerInfo {
            object_id: id,
            defending_player,
            defending_planeswalker: None,
            blocked_by: Vec::new(),
            is_blocked: false,
        });
    }
}

/// Create a token, and the further copies any token-creation multiplier
/// adds. Returns every token made, the first one first, so that a caller
/// finishing the token (its abilities, its attack, its delayed exile or
/// sacrifice, its counters) finishes each of them: the extra tokens are
/// the same tokens (CR 614.5).
fn create_token(
    state: &mut GameState,
    controller: PlayerId,
    token: &TokenDefinition,
) -> Vec<ObjectId> {
    create_token_impl(state, controller, token, false)
}

fn create_token_impl(
    state: &mut GameState,
    controller: PlayerId,
    token: &TokenDefinition,
    tapped: bool,
) -> Vec<ObjectId> {
    if !valid_player(state, controller) { return Vec::new(); }
    let Some(first) = mint_one_token(state, controller, token, tapped)
        else { return Vec::new(); };
    let mut made = vec![first];
    for _ in 1..token_multiplier(state, first) {
        made.extend(mint_one_token(state, controller, token, tapped));
    }
    made
}

/// How many tokens the creation of `first` makes in all (CR 614.5): each
/// token multiplier in force (Parallel Lives, Anointed Procession, Doubling
/// Season) applies once and they compound, to at most 64. Asked of the token
/// already made, so that a multiplier's token filter has an object to judge;
/// the further tokens are made without asking again.
fn token_multiplier(state: &GameState, first: ObjectId) -> u64 {
    let event = crate::replacement::ReplacementEvent::CreateToken { object_id: first };
    state.replacement_effects.iter()
        .filter_map(|e| {
            // CR 614.12: a token's own printed token-doubling replacement
            // was installed as `first` entered and must not multiply the
            // event that created `first` itself.
            if e.source == first || state.is_replacement_suppressed(e) { return None; }
            let crate::replacement::ReplacementKind::MultiplyTokens(m) = e.kind
                else { return None; };
            let src_ctrl = crate::replacement::source_controller_of(e, state);
            if let Some(gate) = e.state_gate {
                if !gate(state, e.source, src_ctrl) { return None; }
            }
            e.condition.matches(&event, e.source, src_ctrl, state).then_some(m as u64)
        })
        .fold(1u64, u64::saturating_mul)
        .min(64)
}

/// Mint exactly one token — the non-replacing inner body of
/// [`create_token`] (multiplier copies route here so they don't
/// recursively re-multiply).
fn mint_one_token(
    state: &mut GameState,
    controller: PlayerId,
    token: &TokenDefinition,
    tapped: bool,
) -> Option<ObjectId> {
    let id = state.allocate_object_id();
    // Token owner = controller (CR 110.5a — "the player who created
    // a token is that token's owner"). We're minting a new object so
    // there's no upstream from-zone; use Stack as the conventional
    // pretend-origin for the ETB event, matching the cast path.
    let mut obj = GameObject::new(
        id, controller, Zone::Battlefield, /*card_id=*/ 0,
        token.to_characteristics(),
    );
    obj.is_token = true;
    state.objects.insert(obj);
    // Attach the token's printed TRIGGERED abilities (a token that "when
    // it enters/dies/attacks, …"). Tokens have no registry def, so — like
    // emblem abilities and `Effect::GrantTriggeredAbility` — they live on
    // the object's `granted_triggered_abilities`, ids remapped into the
    // granted range so collection/resolution route to the def's effect fn
    // instead of a (nonexistent) registry lookup. Keep the ability's own
    // `trigger_zones` (a token's are battlefield-scoped, NOT Command like
    // an emblem); `WhileSourceOnBattlefield` so they persist across turns
    // and are shed when the token leaves. Attached BEFORE the ETB event
    // below so a token's own enters-the-battlefield trigger is present
    // when that event fires.
    if token.triggered_abilities().next().is_some() {
        if let Some(obj) = state.objects.get_mut(id) {
            for (i, ability) in token.triggered_abilities().enumerate() {
                let mut def = ability.clone();
                def.id = crate::triggers::GRANTED_TRIGGER_ID_BASE
                    + 1 + i as crate::types::TriggerId;
                if def.trigger_zones.is_empty() {
                    def.trigger_zones = vec![Zone::Battlefield];
                }
                obj.granted_triggered_abilities.push(
                    crate::triggers::GrantedTrigger {
                        def,
                        duration: crate::layers::Duration::WhileSourceOnBattlefield,
                        printed: true,
                    });
            }
        }
    }
    state.emit(GameEvent::TokenCreated { object_id: id, controller });
    // Tokens are fair game for global ETB replacements (Hardened
    // Scales, enter-tapped fields, etc.); route through the same
    // hook the cast/SBA paths use.
    state.after_enter_battlefield(id);
    if tapped {
        state.objects.tap(id);
    }
    state.emit(GameEvent::EntersBattlefield {
        object_id: id, from_zone: Zone::Stack, was_cast: false,
    });
    Some(id)
}

/// Canonical TokenDefinition + activated-ability list for a commodity
/// token. Returned as a pair so [`Effect::CreateCommodityToken`] can
/// mint the bare token through the existing `create_token` path AND
/// stash the activations on the resulting `GameObject`.
///
/// The token has its artifact type and is named after it (CR 111.4,
/// 111.10): a Treasure token is a Treasure named "Treasure".
/// [`Effect::execute`] has no interner, and needs none, since a listed
/// subtype has the same handle in every one
/// ([`crate::types::seeded_subtype`]).
fn commodity_token_spec(
    kind: CommodityToken,
) -> (TokenDefinition, Vec<crate::registry::ActivatedAbilityDef>) {
    use crate::registry::{ActivatedAbilityDef, ActivationCost, ActivationZone};
    use crate::mana::ManaCost;
    let named = kind.subtype();
    match kind {
        CommodityToken::Treasure => {
            let token = TokenDefinition {
                name: named,
                colors: ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                subtypes: kind.subtypes(),
                power: None,
                toughness: None,
                keywords: Vec::new(),
                abilities: Vec::new(),
            };
            let activation = ActivatedAbilityDef {
                text: "{T}, Sacrifice this artifact: Add one mana of any color.".into(),
                cost: ActivationCost {
                    tap: true,
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: treasure_add_one_colorless_mana,
            };
            (token, vec![activation])
        }
        CommodityToken::Clue => {
            let token = TokenDefinition {
                name: named,
                colors: ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                subtypes: kind.subtypes(),
                power: None,
                toughness: None,
                keywords: Vec::new(),
                abilities: Vec::new(),
            };
            let activation = ActivatedAbilityDef {
                text: "{2}, Sacrifice this artifact: Draw a card.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}").unwrap(),
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: clue_draw_a_card,
            };
            (token, vec![activation])
        }
        CommodityToken::Food => {
            let token = TokenDefinition {
                name: named,
                colors: ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                subtypes: kind.subtypes(),
                power: None,
                toughness: None,
                keywords: Vec::new(),
                abilities: Vec::new(),
            };
            let activation = ActivatedAbilityDef {
                text: "{2}, {T}, Sacrifice this artifact: You gain 3 life.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}").unwrap(),
                    tap: true,
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: food_gain_three_life,
            };
            (token, vec![activation])
        }
        CommodityToken::Powerstone => {
            let token = TokenDefinition {
                name: named,
                colors: ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                subtypes: kind.subtypes(),
                power: None,
                toughness: None,
                keywords: Vec::new(),
                abilities: Vec::new(),
            };
            let activation = ActivatedAbilityDef {
                text: "{T}: Add {C}. This mana can't be spent to cast \
                       a nonartifact spell.".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: powerstone_add_one_colorless,
            };
            (token, vec![activation])
        }
        CommodityToken::Incubator => {
            // Bare Incubator token; the printed `{2}: Transform` is
            // engine debt (multi-face transform). Mint with empty
            // activations.
            let token = TokenDefinition {
                name: named,
                colors: ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                subtypes: kind.subtypes(),
                power: None,
                toughness: None,
                keywords: Vec::new(),
                abilities: Vec::new(),
            };
            (token, Vec::new())
        }
        CommodityToken::Blood => {
            let token = TokenDefinition {
                name: named,
                colors: ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                subtypes: kind.subtypes(),
                power: None,
                toughness: None,
                keywords: Vec::new(),
                abilities: Vec::new(),
            };
            let activation = ActivatedAbilityDef {
                text: "{1}, {T}, Sacrifice this artifact, Discard a card: Draw a card.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}").unwrap(),
                    tap: true,
                    sacrifice: true,
                    discard_other: Some(crate::targets::ObjectFilter::default()),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: clue_draw_a_card, // discard is the cost; effect draws one
            };
            (token, vec![activation])
        }
        CommodityToken::Map => {
            let token = TokenDefinition {
                name: named,
                colors: ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                subtypes: kind.subtypes(),
                power: None,
                toughness: None,
                keywords: Vec::new(),
                abilities: Vec::new(),
            };
            let activation = ActivatedAbilityDef {
                text: "{1}, {T}, Sacrifice this artifact: Target creature you control explores. \
                       Activate only as a sorcery."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}").unwrap(),
                    tap: true,
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![crate::targets::TargetRequirement {
                    filter: crate::targets::TargetFilter::Permanent(
                        crate::targets::ObjectFilter::creature()
                            .controlled_by(crate::targets::ControllerConstraint::You)),
                    count: crate::targets::TargetCount::Exactly(1),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false, // sorcery speed
                face_gate: None,
                effect: map_explore_target,
            };
            (token, vec![activation])
        }
    }
}

/// Map's activation: the chosen creature explores (CR 701.x explore).
fn map_explore_target(
    _state: &GameState,
    ctx: &crate::registry::ActivationContext,
    _reg: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    match ctx.targets.targets.first() {
        Some(crate::targets::TargetChoice::Object(id)) =>
            vec![Effect::Explore { player: ctx.controller, target: *id }],
        _ => Vec::new(),
    }
}

// --- canonical commodity-token activated-effect fns -----------------------

/// Treasure's "add one mana of any color" — FIDELITY GAP placeholder
/// that adds colorless mana until the color-choice prompt lands. The
/// activation cost (tap + sacrifice) is paid through the standard
/// path before this fn is called, so we only need to mint the mana.
fn treasure_add_one_colorless_mana(
    _state: &GameState,
    ctx: &crate::registry::ActivationContext,
    _registry: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![crate::mana::ManaUnit::plain(
            crate::types::ManaColor::Colorless, 0)],
    }]
}

fn clue_draw_a_card(
    _state: &GameState,
    ctx: &crate::registry::ActivationContext,
    _registry: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards { player: ctx.controller, count: 1 }]
}

fn food_gain_three_life(
    _state: &GameState,
    ctx: &crate::registry::ActivationContext,
    _registry: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    vec![Effect::GainLife { player: ctx.controller, amount: 3 }]
}

fn powerstone_add_one_colorless(
    _state: &GameState,
    ctx: &crate::registry::ActivationContext,
    _registry: &crate::registry::CardRegistry,
) -> Vec<Effect> {
    // FIDELITY GAP: the "can't be spent on nonartifact spells" rider
    // (CR 106.7) isn't modeled — this mana is fungible. The basic
    // colorless production is what unblocks Powerstone-using cards.
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![crate::mana::ManaUnit::plain(
            crate::types::ManaColor::Colorless, 0)],
    }]
}

fn manifest_top_of_library(state: &mut GameState, p: PlayerId) {
    if !valid_player(state, p) { return; }
    let top = state.player(p).library_top_to_bottom.first().copied();
    let Some(id) = top else { return; };
    let mut entry = crate::entry::BattlefieldEntry::new(id, p, MoveCause::SpellResolution);
    entry.face_down = true;
    state.enter_battlefield(entry);
}

fn install_regenerate_shield(state: &mut GameState, target: ObjectId) {
    use crate::replacement::{
        ReplacementCondition, ReplacementDuration,
        ReplacementEffect, ReplacementKind,
    };
    state.add_replacement_effect(ReplacementEffect {
        state_gate: None,
        source: target,
        id: 0,
        condition: ReplacementCondition::WouldDieSpecific {
            object_id: target,
        },
        kind: ReplacementKind::RegenerateShield,
        is_self_replacement: true,
        duration: ReplacementDuration::EndOfTurn,
    });
}

fn attach(state: &mut GameState, attacher: ObjectId, target: ObjectId) {
    let Some(attachment) = state.objects.get(attacher) else { return; };
    // CR 701.3b: attaching a permanent to what it is already on does nothing,
    // and it doesn't move onto what it can't be attached to. Nothing goes on
    // what has protection from it (CR 702.16c, 702.16d).
    if attachment.attached_to == Some(target)
        || !crate::sba::can_be_attached(state, attachment, target)
        || state.is_protected_from_attachment(target, attacher)
    {
        return;
    }
    // Detach from prior target, if any.
    if let Some(prev) = state.objects.get(attacher).and_then(|o| o.attached_to) {
        if let Some(holder) = state.objects.get_mut(prev) {
            holder.attachments.retain(|&id| id != attacher);
        }
        state.emit(GameEvent::Detached {
            equipment_or_aura: attacher, from: prev,
        });
    }
    // Wire the new relationship.
    state.objects.get_mut(attacher).unwrap().attached_to = Some(target);
    state.objects.get_mut(target).unwrap().attachments.push(attacher);
    // CR 613.7e: an Aura or Equipment gets a new timestamp each time it
    // becomes attached, and its printed statics' effects with it (A1.5br).
    state.stamp_object(attacher, None);
    state.emit(GameEvent::AttachedTo {
        equipment_or_aura: attacher, target,
    });
    state.refresh_control_from(attacher);
}

fn create_emblem(
    state: &mut GameState,
    controller: PlayerId,
    emblem: &EmblemDefinition,
) {
    let id = state.allocate_object_id();
    let chars = Characteristics {
        name: emblem.name,
        ..Default::default()
    };
    let obj = GameObject::new(
        id, controller, Zone::Command, /*card_id=*/ 0, chars);
    state.objects.insert(obj);

    // Static abilities (anthems): install each continuous effect with
    // its source pointed at the freshly-minted emblem. The emblem never
    // leaves the command zone, so a `Duration::Permanent` effect lasts
    // the rest of the game (CR 114.3). Anthems key on the stored
    // `controller`, not the source's zone, so a command-zone source is
    // fine.
    for eff in &emblem.statics {
        let mut eff = eff.clone();
        eff.source = id;
        state.add_continuous_effect(eff);
    }

    // Triggered abilities: park them on the emblem's
    // `granted_triggered_abilities`, remapping each id into the granted
    // range and forcing `trigger_zones` to `Command` (the emblem's only
    // zone) so `should_fire`'s zone gate passes. Collection
    // (collect_pending_triggers) and resolution (the GRANTED_TRIGGER_ID
    // dispatch) both already handle this path — the emblem has no
    // registry def, exactly like `Effect::GrantTriggeredAbility`.
    if !emblem.abilities.is_empty() {
        if let Some(obj) = state.objects.get_mut(id) {
            for (i, ability) in emblem.abilities.iter().enumerate() {
                let mut def = ability.clone();
                def.id = crate::triggers::GRANTED_TRIGGER_ID_BASE
                    + 1 + i as crate::types::TriggerId;
                def.trigger_zones = vec![Zone::Command];
                obj.granted_triggered_abilities.push(
                    crate::triggers::GrantedTrigger {
                        def,
                        duration: crate::layers::Duration::Permanent,
                        printed: true,
                    });
            }
        }
    }
}

/// Push a copy of `target` onto the stack under `explicit_copier` (when
/// given, e.g. `CopySpellFor`) or the resolving spell/ability's controller
/// (CR 707.10 / CR 112.2). If the original has any target requirements and
/// at least one legal target selection exists for the copy's controller,
/// push a [`crate::actions::ChoiceKind::ChooseTargets`] so the copy's
/// controller picks new targets per CR 707.10c. Otherwise the copy retains
/// its inherited targets (or empty targets for untargeted spells) without
/// pushing an unanswerable choice.
fn copy_spell_on_stack(
    state: &mut GameState,
    target: ObjectId,
    explicit_copier: Option<PlayerId>,
) {
    let Some(entry) = state.find_stack_entry(target).cloned() else { return; };
    // CR 707.10 / CR 112.2: the player creating a spell copy controls and
    // owns it. Inside stack resolution, `currently_resolving_controller`
    // identifies that player (for spells, activated abilities, and triggered
    // abilities alike); direct unit-test calls outside a resolution fall
    // back to the original entry's controller.
    let copy_controller = explicit_copier
        .or(state.currently_resolving_controller)
        .unwrap_or(entry.controller);
    if !valid_player(state, copy_controller) { return; }
    let new_id = state.allocate_object_id();
    // Mirror the original's GameObject in the arena under the new id so
    // resolution/counter paths (which look up via state.objects) find the
    // copy. Marked `is_spell_copy = true` (not `is_token`, so CR 704.5d
    // leaves it alone on the stack): resolving permanent copies become
    // tokens on the battlefield (CR 707.10f), while copies leaving the stack
    // for any other zone cease to exist (CR 707.10a / CR 704.5e).
    let Some(src_obj) = state.objects.get(target).cloned() else { return; };
    let mut copy_obj = GameObject::new(
        new_id, copy_controller, Zone::Stack, src_obj.card_id,
        src_obj.characteristics.clone());
    copy_obj.owner = copy_controller;
    copy_obj.is_spell_copy = true;
    // A copy of a kicked spell is kicked (CR 707.10); its entry is cloned
    // from the original's below.
    copy_obj.kicked = src_obj.kicked;
    state.objects.insert(copy_obj);
    let mut copy = entry;
    copy.id = new_id;
    copy.source = new_id;
    copy.controller = copy_controller;
    let requirements = copy.target_requirements.clone();
    // The copy keeps the original's X, which sizes a clause of X targets
    // in the prompt; the check reads the same selections (A1.5hc).
    let x_value = copy.x_value;
    state.push_stack_entry(copy);
    state.emit(GameEvent::CopyCreated { object_id: new_id, copying: target });

    if !requirements.is_empty()
        && !crate::legal_actions::enumerate_target_selections_x(
            &requirements, state, new_id, copy_controller, x_value,
        )
        .is_empty()
    {
        state.pending_target_requirements = Some(requirements);
        state.pending_choice_follow_up = Some(
            crate::actions::ChoiceFollowUp::ApplyTargetsToStackEntry {
                entry_id: new_id,
            });
        state.push_pending_choice(
            copy_controller,
            crate::actions::ChoiceContext::ResolvingStack(new_id),
            crate::actions::ChoiceKind::ChooseTargets { source: new_id },
        );
    }
}

/// Snapcaster's ETB handler. Enumerates every instant or sorcery
/// card in any graveyard and pushes a `PickCards` prompt so the
/// controller picks one. The `GrantFlashbackEqualToOwnManaCost`
/// follow-up, invoked after the agent answers, installs the layer-6
/// grant on the chosen object.
///
/// Snapcaster picks a graveyard card with a `PickCards` prompt
/// rather than through the general TargetedTrigger machinery
/// ([`crate::triggers::TriggeredAbilityDef::target_requirements`]):
/// that machinery targets battlefield / stack / player objects
/// via [`crate::targets::TargetFilter`], whereas "target card in a
/// graveyard" needs graveyard-zone iteration that the current
/// TargetFilter set doesn't express. The PickCards stopgap is
/// fine at seed-card scale; if a second "target-in-graveyard"
/// triggered ability shows up we'll promote it to TargetFilter
/// proper.
fn snapcaster_grant_flashback(
    state: &mut GameState,
    source: ObjectId,
    controller: PlayerId,
    duration: crate::layers::Duration,
) {
    use crate::types::TypeLine;
    if !valid_player(state, controller) { return; }
    // Enumerate instants/sorceries across *every* player's graveyard
    // — Snapcaster's printed text says "a graveyard" without a
    // controller restriction.
    let mut candidates: Vec<ObjectId> = Vec::new();
    for p in 0..state.num_players() {
        for obj in state.objects.objects_in_zone(Zone::Graveyard(p)) {
            if obj.characteristics.types.is_instant()
                || obj.characteristics.types.is_sorcery()
            {
                candidates.push(obj.id);
            }
        }
    }
    // Stable ordering — mirrors the arena iteration pattern used
    // elsewhere in `legal_actions`.
    candidates.sort_unstable();

    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::GrantFlashbackEqualToOwnManaCost {
            source, duration,
        });
    state.push_pending_choice(
        controller,
        crate::actions::ChoiceContext::ResolvingStack(source),
        crate::actions::ChoiceKind::PickCards {
            candidates,
            min: 0,
            max: 1,
        },
    );
    // Silence unused warning on TypeLine import when built without
    // the type predicates it fuels — those are enabled today, but
    // making the dependency explicit helps future-me.
    let _ = TypeLine::INSTANT;
}

/// CR 702.85 — cascade resolution.
///
/// Exile cards off the top of `controller`'s library until a nonland
/// with mana value strictly less than `source`'s MV appears (or the
/// library runs out). If found, stash a [`crate::state::PendingCascade`]
/// and push a [`crate::actions::ChoiceKind::YesNo`] may-cast prompt.
/// The dispatcher's YesNo-in-cascade-context arm handles both
/// outcomes, including the seeded-random bottom shuffle of the
/// non-cast exiles.
///
/// If no valid hit exists (e.g. all remaining library cards are
/// lands, or library ran out), all exiled cards go directly to the
/// bottom in random order without a prompt.
fn cascade_resolve(
    state: &mut GameState,
    source: ObjectId,
    controller: PlayerId,
) {
    if !valid_player(state, controller) { return; }

    // The spell's mana value, with its X (CR 202.3e), or the one it had on
    // the stack if it has been countered since (CR 608.2h).
    let source_mv = crate::script::mana_value_of(state, source);

    let mut other_exiled: Vec<ObjectId> = Vec::new();
    let mut hit: Option<ObjectId> = None;

    // Exile off the top until a valid hit or library empties.
    while !state.player(controller).library_top_to_bottom.is_empty() {
        let top_id = state.player_mut(controller)
            .library_top_to_bottom.remove(0);
        let (is_land, mv) = state.objects.get(top_id)
            .map(|o| (o.is_land(), o.characteristics.mana_value()))
            .unwrap_or((false, 0));
        // Exile the card (move to Zone::Exile via the standard path so
        // zone-change triggers fire and LKI is maintained).
        let new_id = state.move_object_to_zone(
            top_id, Zone::Exile, crate::events::MoveCause::SpellResolution,
        );
        let exiled_id = new_id.unwrap_or(top_id);
        if !is_land && mv < source_mv {
            hit = Some(exiled_id);
            break;
        }
        other_exiled.push(exiled_id);
    }

    match hit {
        Some(hit_id) => {
            state.pending_cascade = Some(crate::state::PendingCascade {
                controller,
                hit: hit_id,
                other_exiled,
            });
            // Emit the may-cast prompt. The dispatcher consumes
            // pending_cascade on the YesNo response.
            state.push_pending_choice(
                controller,
                crate::actions::ChoiceContext::ResolvingStack(source),
                crate::actions::ChoiceKind::YesNo {
                    prompt: /*interned text hook — 0 is "cascade may-cast"*/ 0,
                },
            );
        }
        None => {
            // No valid hit — all exiled go to the bottom in random order.
            cascade_shuffle_to_bottom(state, controller, other_exiled);
        }
    }
}

/// Seeded-random bottom shuffle for cascade's non-cast exiles.
/// Advances `state.rng_seed` like [`GameState::shuffle_library`] does
/// so two cascades in the same game produce independent orderings.
pub(crate) fn cascade_shuffle_to_bottom(
    state: &mut GameState,
    controller: PlayerId,
    mut exiled: Vec<ObjectId>,
) {
    if exiled.is_empty() { return; }
    use rand::seq::SliceRandom;
    use rand::SeedableRng;
    let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(
        state.rng_seed.wrapping_add(controller as u64 + 0x5A));
    state.rng_seed = state.rng_seed.wrapping_add(1);
    exiled.shuffle(&mut rng);
    // Move each to the bottom of the library in shuffled order.
    for id in exiled {
        // The card is in Zone::Exile; move to Library.
        let new_id = state.move_object_to_zone(
            id, Zone::Library(controller),
            crate::events::MoveCause::SpellResolution,
        );
        // move_object_to_zone pushes onto the back of the library
        // via swap_to_zone_reid's default placement — which for
        // Library appends. Since we're iterating in shuffle order,
        // the final order respects the shuffle.
        let _ = new_id;
    }
}

/// Shared body for [`Effect::DigTopN`] and [`Effect::DigTopNTo`] — look at
/// the top `count` cards, push a `{min..=max}` pick over the filter-matching
/// subset (clamped to `candidates.len()`), and stash a
/// [`crate::actions::ChoiceFollowUp::DigTopFinish`] that moves chosen cards
/// to `dest` and sweeps the rest. If nothing matches (or `max == 0`), sweep
/// all looked-at cards immediately (no choice).
#[allow(clippy::too_many_arguments)]
fn dig_top_n_impl(
    state: &mut GameState,
    player: PlayerId,
    count: u32,
    filter: Option<&ObjectFilter>,
    min: u32,
    max: u32,
    dest: DigDest,
    rest: DigRest,
) {
    if !valid_player(state, player) || count == 0 { return; }
    let lib_len = state.player(player).library_top_to_bottom.len();
    let actual = (count as usize).min(lib_len);
    if actual == 0 { return; }
    let looked_at: Vec<ObjectId> = state.player(player)
        .library_top_to_bottom.iter().take(actual).copied().collect();
    let candidates: Vec<ObjectId> = match filter {
        None => looked_at.clone(),
        Some(f) => looked_at.iter().copied()
            .filter(|id| state.objects.get(*id)
                .is_some_and(|o| f.matches(o, state, player)))
            .collect(),
    };
    let max_pick = (max as usize).min(candidates.len()) as u32;
    let min_pick = (min as usize).min(max_pick as usize) as u32;
    if candidates.is_empty() || max_pick == 0 {
        // Nothing takeable — the whole look-at set goes to `rest`.
        apply_dig_rest(state, player, &looked_at, rest);
        return;
    }
    let stack_entry = state.currently_resolving
        .expect("Effect::DigTopN/DigTopNTo must execute inside a stack resolution");
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::DigTopFinish {
            player, looked_at, dest, rest,
        });
    state.push_pending_choice(
        player,
        crate::actions::ChoiceContext::ResolvingStack(stack_entry),
        crate::actions::ChoiceKind::PickCards {
            candidates, min: min_pick, max: max_pick,
        },
    );
}

/// Sweep the unchosen looked-at cards of a dig to their `rest`
/// destination. For [`DigRest::BottomRandom`] the cards never left
/// the library zone, so this reorders `library_top_to_bottom`
/// directly (seeded shuffle); for [`DigRest::Graveyard`] each is
/// moved out via the standard zone-mover so graveyard triggers fire.
pub(crate) fn apply_dig_rest(
    state: &mut GameState,
    player: PlayerId,
    rest_ids: &[ObjectId],
    rest: DigRest,
) {
    if rest_ids.is_empty() { return; }
    if state.pending_choice.is_some() {
        state.entry_continuations.push_back(crate::entry::EntryContinuation::DigRest {
            player, ids: rest_ids.to_vec(), rest,
        });
        return;
    }
    match rest {
        DigRest::BottomRandom => {
            use rand::seq::SliceRandom;
            use rand::SeedableRng;
            let mut order: Vec<ObjectId> = rest_ids.to_vec();
            let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(
                state.rng_seed.wrapping_add(player as u64 + 0xD1));
            state.rng_seed = state.rng_seed.wrapping_add(1);
            order.shuffle(&mut rng);
            let lib = &mut state.player_mut(player).library_top_to_bottom;
            lib.retain(|id| !rest_ids.contains(id));
            lib.extend(order);
        }
        DigRest::Graveyard => {
            for id in rest_ids {
                let owner = state.objects.get(*id).map(|o| o.owner).unwrap_or(player);
                state.move_object_to_zone(
                    *id, Zone::Graveyard(owner),
                    crate::events::MoveCause::SpellResolution);
            }
        }
    }
}

/// Flip a fair coin for `player`, advancing the deterministic RNG so
/// the result is replayable. Returns `true` on a win (heads).
fn flip_fair_coin(state: &mut GameState, player: PlayerId) -> bool {
    use rand::Rng;
    use rand::SeedableRng;
    let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(
        state.rng_seed.wrapping_add(player as u64).wrapping_add(0xC0));
    state.rng_seed = state.rng_seed.wrapping_add(1);
    rng.gen::<bool>()
}

/// Roll a fair `sides`-faced die for `player`, returning a result in
/// `1..=sides`. Advances the deterministic RNG so the roll is replayable
/// (mirrors [`flip_fair_coin`]). Callers guard `sides == 0`.
fn roll_die(state: &mut GameState, player: PlayerId, sides: u32) -> u32 {
    use rand::Rng;
    use rand::SeedableRng;
    let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(
        state.rng_seed.wrapping_add(player as u64).wrapping_add(0xD1CE));
    state.rng_seed = state.rng_seed.wrapping_add(1);
    rng.gen_range(1..=sides)
}

/// [`Effect::RevealUntil`] — reveal from the top of `player`'s library
/// until a card matches `filter` (or `max_reveal` / the library is
/// exhausted). The first match goes to `found_dest`; every other
/// revealed card goes to `rest`. Deterministic (no choice): the first
/// match is always taken.
fn reveal_until(
    state: &mut GameState,
    player: PlayerId,
    filter: &ObjectFilter,
    found_dest: RevealDest,
    rest: DigRest,
    max_reveal: Option<u32>,
) {
    if !valid_player(state, player) { return; }
    let lib_len = state.player(player).library_top_to_bottom.len();
    let cap = max_reveal.map(|m| (m as usize).min(lib_len)).unwrap_or(lib_len);
    if cap == 0 { return; }
    let top: Vec<ObjectId> = state.player(player)
        .library_top_to_bottom.iter().take(cap).copied().collect();

    // Find the first match; everything revealed up to (but not
    // including) it — plus the non-match remainder revealed — is `rest`.
    let mut found: Option<ObjectId> = None;
    let mut revealed_rest: Vec<ObjectId> = Vec::new();
    for id in top {
        let matches = state.objects.get(id)
            .is_some_and(|o| filter.matches(o, state, player));
        if matches {
            found = Some(id);
            break;
        }
        revealed_rest.push(id);
    }

    if let Some(hit) = found {
        let owner = state.objects.get(hit).map(|o| o.owner).unwrap_or(player);
        match found_dest {
            RevealDest::Hand => {
                state.move_object_to_zone(
                    hit, Zone::Hand(owner), crate::events::MoveCause::SpellResolution);
            }
            RevealDest::Battlefield => {
                state.enter_battlefield(crate::entry::BattlefieldEntry::new(
                    hit, player, MoveCause::SpellResolution));
            }
            RevealDest::Graveyard => {
                state.move_object_to_zone(
                    hit, Zone::Graveyard(owner), crate::events::MoveCause::SpellResolution);
            }
        }
    }
    // The revealed non-matches (and, on a miss, the entire revealed
    // prefix) are swept to `rest`.
    apply_dig_rest(state, player, &revealed_rest, rest);
}

/// CR 701.49 — Discover. Exile cards off the top of `controller`'s
/// library until a nonland with mana value ≤ `mv` is exiled. On hit:
/// stash a [`crate::state::PendingDiscover`] and push a YesNo prompt
/// (cast-for-free vs hand). On miss: bottom-shuffle all exiled.
fn discover_resolve(
    state: &mut GameState,
    controller: PlayerId,
    mv: u32,
) {
    if !valid_player(state, controller) { return; }

    let mut other_exiled: Vec<ObjectId> = Vec::new();
    let mut hit: Option<ObjectId> = None;

    while !state.player(controller).library_top_to_bottom.is_empty() {
        let top_id = state.player_mut(controller)
            .library_top_to_bottom.remove(0);
        let (is_land, card_mv) = state.objects.get(top_id)
            .map(|o| (o.is_land(), o.characteristics.mana_value()))
            .unwrap_or((false, 0));
        let new_id = state.move_object_to_zone(
            top_id, Zone::Exile,
            crate::events::MoveCause::SpellResolution,
        );
        let exiled_id = new_id.unwrap_or(top_id);
        if !is_land && card_mv <= mv {
            hit = Some(exiled_id);
            break;
        }
        other_exiled.push(exiled_id);
    }

    match hit {
        Some(hit_id) => {
            // Only prompt if a resolving stack entry is in scope.
            let Some(resolving) = state.currently_resolving else {
                // No prompt context — default to the hand branch
                // for the hit, then bottom-shuffle the rest.
                let _ = state.move_object_to_zone(
                    hit_id, Zone::Hand(controller),
                    crate::events::MoveCause::SpellResolution);
                cascade_shuffle_to_bottom(state, controller, other_exiled);
                return;
            };
            state.pending_discover = Some(crate::state::PendingDiscover {
                controller, hit: hit_id, other_exiled,
            });
            state.push_pending_choice(
                controller,
                crate::actions::ChoiceContext::ResolvingStack(resolving),
                // prompt 0: "Cast for free? (no → put in hand)"
                crate::actions::ChoiceKind::YesNo { prompt: 0 },
            );
        }
        None => {
            // No valid hit — every exiled card goes to the bottom.
            cascade_shuffle_to_bottom(state, controller, other_exiled);
        }
    }
}

/// CR 701.51 — Incubate. Mint an Incubator artifact token under
/// `controller` with `n` +1/+1 counters. The token's subtype is not
/// set (interner access unavailable to Effect::execute); the
/// "{2}: Transform this token" activation is a documented engine gap
/// pending the token-activated-ability dispatch program.
fn incubate_resolve(state: &mut GameState, controller: PlayerId, n: u32) {
    if !valid_player(state, controller) { return; }
    let token = TokenDefinition {
        // name handle 0 is "no localized text" (same convention as
        // YesNo prompts; the agent-facing rendering layer keys off
        // is_token + types).
        name: 0,
        colors: ColorSet::colorless(),
        types: TypeLine::ARTIFACT.into(),
        subtypes: SubtypeSet::default(),
        // Incubator's printed P/T is blank on the front face (it
        // becomes 0/0 only after transforming). Use None on both.
        power: None,
        toughness: None,
        keywords: Vec::new(),
        // Token activated abilities aren't dispatched yet — leave empty.
        abilities: Vec::new(),
    };
    for id in create_token(state, controller, &token) {
        if n > 0 {
            state.place_counters(
                crate::replacement::CounterTarget::Object(id),
                CounterKind::PlusOnePlusOne, n);
        }
    }
}

/// CR 701.46 — Amass. Grow the controller's existing Army (lowest id, a
/// deterministic Phase-1 pick) or, lacking one, mint a 0/0 black Army
/// creature token of `race_subtype`; then put `count` +1/+1 counters on
/// it. See [`Effect::Amass`] for the interner-handle rationale.
fn amass_resolve(
    state: &mut GameState,
    controller: PlayerId,
    count: u32,
    army_subtype: crate::types::SmallString,
    race_subtype: crate::types::SmallString,
) {
    if !valid_player(state, controller) { return; }
    // Find an Army the controller already controls on the battlefield.
    let mut existing: Vec<ObjectId> = state.objects.iter()
        .filter(|o| o.controller == controller
            && o.zone == Zone::Battlefield
            && state.has_subtype_now(o.id, army_subtype))
        .map(|o| o.id)
        .collect();
    existing.sort();
    let army = match existing.first() {
        Some(id) => *id,
        None => {
            let mut subtypes = SubtypeSet::default();
            subtypes.0.insert(army_subtype);
            subtypes.0.insert(race_subtype);
            let token = TokenDefinition {
                name: race_subtype,
                colors: ColorSet::black(),
                types: TypeLine::CREATURE.into(),
                subtypes,
                power: Some(PtValue::Fixed(0)),
                toughness: Some(PtValue::Fixed(0)),
                keywords: Vec::new(),
                abilities: Vec::new(),
            };
            // The counters go on one Army, so of several
            // tokens made under a multiplier the first is the one grown.
            let Some(&id) = create_token(state, controller, &token).first()
                else { return; };
            id
        }
    };
    if count > 0 {
        state.place_counters(
            crate::replacement::CounterTarget::Object(army),
            CounterKind::PlusOnePlusOne, count);
    }
}

/// Body of [`Effect::ChooseAnyNumberFromZone`]: gather the matching
/// candidates in `zone`, post a `PickCards { min: 0, max: all }`, and
/// stash the [`crate::actions::ChoiceFollowUp`] the chosen `action`
/// maps to. No candidates → clean no-op (the choice would be empty).
fn choose_from_zone(
    state: &mut GameState,
    chooser: PlayerId,
    zone: Zone,
    filter: &crate::targets::ObjectFilter,
    bounds: Option<(u32, u32)>,
    action: PickAction,
) {
    if !valid_player(state, chooser) { return; }
    let mut candidates: Vec<ObjectId> = state.objects.iter()
        .filter(|o| o.zone == zone && filter.matches(o, state, chooser))
        .map(|o| o.id)
        .collect();
    candidates.sort();
    // The player looking at cards of a library sees which is on top.
    if let Zone::Library(p) = zone {
        let library = &state.player(p).library_top_to_bottom;
        candidates.sort_by_key(|id| library.iter().position(|card| card == id));
    }
    if candidates.is_empty() { return; }
    let Some(stack_entry) = state.currently_resolving else { return; };
    // `None` = the any-number form (min 0, max all); `Some` clamps
    // min to the candidate count (CR 701.16-style "as many as able").
    let all = candidates.len() as u32;
    let (min, max) = match bounds {
        None => (0, all),
        Some((lo, hi)) => (lo.min(all), hi.min(all).max(1)),
    };
    let follow_up = match action {
        PickAction::ReturnToHand => crate::actions::ChoiceFollowUp::MoveToZone {
            destination: Zone::Hand(chooser), reveal: false, shuffle_library_owner: None,
        },
        PickAction::Exile => crate::actions::ChoiceFollowUp::MoveToZone {
            destination: Zone::Exile, reveal: false, shuffle_library_owner: None,
        },
        PickAction::Discard => crate::actions::ChoiceFollowUp::Discard { player: chooser },
        PickAction::Sacrifice => crate::actions::ChoiceFollowUp::Sacrifice { player: chooser },
        PickAction::Destroy => crate::actions::ChoiceFollowUp::Destroy,
        PickAction::Tap => crate::actions::ChoiceFollowUp::Tap,
    };
    state.pending_choice_follow_up = Some(follow_up);
    state.push_pending_choice(
        chooser,
        crate::actions::ChoiceContext::ResolvingStack(stack_entry),
        crate::actions::ChoiceKind::PickCards { candidates, min, max },
    );
}

/// Exile the top `count` cards of `player`'s library. Returns them as they
/// are in exile, the top one first.
fn exile_top(state: &mut GameState, player: PlayerId, count: u32) -> Vec<ObjectId> {
    if !valid_player(state, player) { return Vec::new(); }
    let ids: Vec<ObjectId> = state.player(player)
        .library_top_to_bottom.iter().take(count as usize).copied().collect();
    ids.into_iter()
        .filter_map(|id| state.move_object_to_zone(id, Zone::Exile, MoveCause::SpellResolution))
        .collect()
}

/// The owners of these exiled cards may play them.
pub(crate) fn let_play_from_exile(state: &mut GameState, ids: &[ObjectId], leave: PlayFromExile) {
    for id in ids {
        if let Some(o) = state.objects.get_mut(*id).filter(|o| o.zone == Zone::Exile) {
            o.play_from_exile = Some(leave);
        }
    }
}

/// Body of [`Effect::NameCardAndExile`]. Picks the named card
/// deterministically (most copies across `target`'s hand+graveyard+
/// library; tie-break highest mana value, then lowest name id), exiles
/// every copy from those zones, and shuffles the library.
fn name_card_and_exile(state: &mut GameState, _chooser: PlayerId, target: PlayerId) {
    if !valid_player(state, target) { return; }
    let zones = [Zone::Hand(target), Zone::Graveyard(target), Zone::Library(target)];
    // Tally (count, max mana value) per card name.
    let mut tally: crate::collections::HashMap<crate::types::SmallString, (u32, u32)> =
        crate::collections::HashMap::default();
    for z in zones {
        for o in state.objects.objects_in_zone(z) {
            let mv = o.characteristics.mana_cost.as_ref()
                .map(|c| c.mana_value()).unwrap_or(0);
            let e = tally.entry(o.characteristics.name).or_insert((0, 0));
            e.0 += 1;
            e.1 = e.1.max(mv);
        }
    }
    // Deterministic pick: most copies, then highest mana value, then
    // lowest name id (the documented fidelity gap for the player's name).
    let Some((&named, _)) = tally.iter()
        .max_by_key(|(&name, &(count, mv))| (count, mv, std::cmp::Reverse(name)))
        else { return; };
    let to_exile: Vec<ObjectId> = zones.iter()
        .flat_map(|&z| state.objects.objects_in_zone(z)
            .filter(|o| o.characteristics.name == named)
            .map(|o| o.id)
            .collect::<Vec<_>>())
        .collect();
    for id in to_exile {
        state.move_object_to_zone(
            id, Zone::Exile, crate::events::MoveCause::SpellResolution);
    }
    state.shuffle_library(target);
}

/// Body of [`Effect::Venture`]. Advances `player` one room through a
/// dungeon (entering the default dungeon's first room if they aren't in
/// one), fires the entered room's effect, and clears the position if the
/// room is terminal (dungeon completed). Branch choice = first edge
/// (documented Phase-1 gap). See [`crate::dungeon`].
fn venture(state: &mut GameState, player: PlayerId) {
    if !valid_player(state, player) { return; }
    use crate::dungeon::{self, DungeonPosition};
    let pos = state.player(player).dungeon;
    let (dungeon, room_idx) = match pos {
        None => (dungeon::default_dungeon(), 0usize),
        Some(p) => {
            let rooms = dungeon::rooms(p.dungeon);
            match rooms.get(p.room).and_then(|r| r.next.first()) {
                // Advance to the first connected room.
                Some(&next) => (p.dungeon, next),
                // Terminal room → complete the dungeon and stop.
                None => { state.player_mut(player).dungeon = None; return; }
            }
        }
    };
    let rooms = dungeon::rooms(dungeon);
    let Some(room) = rooms.get(room_idx) else {
        state.player_mut(player).dungeon = None;
        return;
    };
    // Enter the room: record position, then fire its on-entry effect.
    state.player_mut(player).dungeon = Some(DungeonPosition { dungeon, room: room_idx });
    for eff in (room.on_enter)(player) {
        eff.execute(state);
    }
    // Completing the dungeon: a terminal room clears the position so the
    // next venture starts a fresh dungeon (CR 309.6).
    if room.next.is_empty() {
        state.player_mut(player).dungeon = None;
        state.player_mut(player).dungeons_completed += 1;
    }
}

/// Create a token that's a copy of `target` under `explicit_controller` (when
/// given, e.g. `CopyPermanentFor`) or the resolving spell or ability's
/// controller (CR 111.2). A direct call outside a resolution falls back to the
/// controller of the permanent copied.
///
/// A permanent that has left is copied as it last existed (CR 608.2h), so
/// "when it dies, create a token that's a copy of it" makes one (A1.5ez). A
/// token multiplier makes further copies, as it does of any token (CR 614.5).
/// The token has the card types `also` in addition to those it copies.
fn copy_permanent(
    state: &mut GameState, target: ObjectId, explicit_controller: Option<PlayerId>, also: crate::types::TypeLine,
    tapped: bool,
) {
    let Some(mut src) = state.object_or_lki(target).cloned() else { return; };
    for face in [Some(&mut src.characteristics), src.default_face_characteristics.as_mut(), src.back_face_characteristics.as_mut()]
        .into_iter().flatten() {
        face.types.0 |= also.0;
    }
    let controller = explicit_controller
        .or(state.currently_resolving_controller)
        .unwrap_or(src.controller);
    if !can_receive_control(state, controller) { return; }
    let first = mint_one_copy(state, &src, target, controller, tapped);
    for _ in 1..token_multiplier(state, first) {
        mint_one_copy(state, &src, target, controller, tapped);
    }
}

/// The "enters with" and "enters tapped" clauses that a token copy of `src` has
/// (CR 614.1c, 707.5). The card's are its front face's; a permanent showing its
/// transformed back face has that face's, and one face down has none to copy.
/// A modal back face shares the card's.
///
/// No choice can be asked while the token is made, so one that enters tapped
/// unless its controller pays life or reveals a card enters tapped, as if they
/// declined, and "choose a color" is left unanswered.
fn copied_entry_clauses(state: &GameState, src: &GameObject) -> Vec<crate::registry::EntersWithSpec> {
    use crate::registry::EntersWithSpec::{Tapped, TappedUnlessPayLife, TappedUnlessReveal};
    let transformed = src.visible_face == 1 && src.back_face_characteristics.is_some();
    if src.status.face_down { return Vec::new(); }
    if transformed { return crate::entry::back_face_entry_clauses(&src.characteristics); }
    let clauses = state.entry_specs.get(&src.card_id).map_or(&[][..], Vec::as_slice);
    clauses.iter().map(|clause| match clause {
        TappedUnlessPayLife { .. } | TappedUnlessReveal { .. } => Tapped,
        clause => clause.clone(),
    }).collect()
}

/// One token that is a copy of `src`, which had the id `target`.
fn mint_one_copy(
    state: &mut GameState, src: &GameObject, target: ObjectId, controller: PlayerId, tapped: bool,
) -> ObjectId {
    let clauses = copied_entry_clauses(state, src);
    let src = src.clone();
    let id = state.allocate_object_id();
    // Preserve `card_id`, face state, and intrinsic token abilities so the
    // token copy retains the copied permanent's triggered and activated
    // abilities (CR 707.2, A1.5co).
    let mut token = GameObject::new(
        id, controller, Zone::Battlefield, src.card_id,
        src.characteristics.clone(),
    );
    token.is_token = true;
    token.status.tapped = tapped;
    token.visible_face = src.visible_face;
    token.default_face_characteristics = src.default_face_characteristics;
    token.back_face_characteristics = src.back_face_characteristics;
    token.intrinsic_activated_abilities = src.intrinsic_activated_abilities;
    token.commodity = src.commodity;
    if src.is_token && src.card_id == 0 {
        token.granted_triggered_abilities = src
            .granted_triggered_abilities
            .into_iter()
            .filter(|g| g.duration == crate::layers::Duration::WhileSourceOnBattlefield)
            .collect();
    }
    state.objects.insert(token);
    state.emit(GameEvent::TokenCreated { object_id: id, controller });
    state.emit(GameEvent::CopyCreated { object_id: id, copying: target });
    crate::stack::apply_enters_with_clauses(state, id, &clauses, None, 0);
    state.after_enter_battlefield(id);
    state.emit(GameEvent::EntersBattlefield {
        object_id: id, from_zone: Zone::Stack, was_cast: false,
    });
    id
}

fn counter_stack_entry_to(
    state: &mut GameState,
    target: ObjectId,
    destination: CounterDestination,
) {
    // CR 701.5f — "this spell can't be countered": a counter effect does
    // nothing, leaving the spell on the stack to resolve. (The 608.2b
    // rules-counter for all-targets-illegal is a separate path and is
    // NOT affected.) Peek before removing.
    if state.stack.iter().any(|e| e.id == target
        && e.characteristics().is_some_and(|c| c.cant_be_countered))
    {
        return;
    }
    let Some(entry) = state.remove_stack_entry_by_id(target) else { return; };
    if entry.is_spell() {
        state.counter_resolved_spell_to(entry, destination);
    } else {
        state.counter_resolved_ability(entry);
    }
}

/// Shared body for [`Effect::CastFromHandFree`],
/// [`Effect::CastFromGraveyard`], and [`Effect::CastFromExileFree`].
/// `zone_ok` is the origin-zone
/// predicate; the cast is aborted if `target` isn't currently in an
/// acceptable zone. No targets/modes are chosen (Phase 1 limitation,
/// TODO(decision)); the cast pays no mana.
/// Install a layer-6 `Flashback(printed_cost)` grant on `target` (a
/// graveyard card), keyed on its ObjectId, for `duration`. Shared by
/// [`Effect::GrantFlashback`] and Snapcaster Mage's pick follow-up. No-op
/// if `target` is gone or has no printed mana cost. Per CR 400.7 the
/// grant lapses if the card re-ids out of the graveyard.
pub(crate) fn grant_flashback_to(
    state: &mut GameState,
    source: ObjectId,
    target: ObjectId,
    duration: crate::layers::Duration,
) {
    let Some(obj) = state.objects.get(target) else { return; };
    let Some(printed_cost) = obj.characteristics.mana_cost.clone() else { return; };
    state.add_continuous_effect(crate::layers::ContinuousEffect::grant_keyword(
        source, target, KeywordAbility::Flashback(printed_cost), duration));
}

fn cast_from_zone_free<F: Fn(Zone) -> bool>(
    state: &mut GameState,
    player: PlayerId,
    target: ObjectId,
    zone_ok: F,
) {
    if !valid_player(state, player) { return; }
    // These casts happen during a resolution, which is never a time a
    // player restricted to sorcery timing could cast a sorcery (CR 307.5,
    // 608.2g): with an opposing Teferi, Time Raveler out, nothing is cast
    // and the card stays where it is (A1.5aa).
    if state.casts_restricted_to_sorcery_timing(player) { return; }
    let Some(obj) = state.objects.get(target) else { return; };
    if !zone_ok(obj.zone) { return; }
    if obj.is_land() { return; } // Lands aren't cast (CR 305.1).
    let entry_id = state.announce_spell_on_stack(
        target, player, crate::targets::TargetSelection::new(),
        Vec::new(), None, vec![]);
    state.emit_spell_cast(entry_id);
}

/// Collect candidate ids from `source_zone` that match `filter` and
/// are owned by `p`. Used by the search/tutor/reanimate migration.
fn collect_matching_candidates(
    state: &GameState,
    p: PlayerId,
    source_zone: Zone,
    filter: &ObjectFilter,
) -> Vec<ObjectId> {
    let mut ids: Vec<ObjectId> = state.objects.iter()
        .filter(|o| o.zone.same_kind(source_zone)
            && o.owner == p
            && filter.matches(o, state, p))
        .map(|o| o.id)
        .collect();
    ids.sort();
    ids
}

/// Push a PickCards choice for a Search / TutorToHand effect. If no
/// candidates match, still emit SearchedLibrary and (for tutor-shaped
/// searches of the player's own library) shuffle. The follow-up sends
/// the picked card to `destination`.
fn push_search_choice(
    state: &mut GameState,
    player: PlayerId,
    source_zone: Zone,
    filter: &ObjectFilter,
    destination: Zone,
    reveal: bool,
) {
    if !valid_player(state, player) { return; }
    let candidates = collect_matching_candidates(
        state, player, source_zone, filter);
    let shuffle_owner = match source_zone {
        Zone::Library(o) => Some(o),
        _ => None,
    };
    state.emit(GameEvent::SearchedLibrary {
        searching_player: player, library_owner: player,
    });
    if candidates.is_empty() {
        // No candidates: still shuffle per CR 701.20b.
        if let Some(o) = shuffle_owner {
            state.shuffle_library(o);
        }
        return;
    }
    let stack_entry = state.currently_resolving
        .expect("push_search_choice: no currently_resolving stack entry");
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::MoveToZone {
            destination, reveal, shuffle_library_owner: shuffle_owner,
        });
    let min = search_minimum(source_zone, filter);
    state.push_pending_choice(
        player,
        crate::actions::ChoiceContext::ResolvingStack(stack_entry),
        crate::actions::ChoiceKind::PickCards {
            candidates, min, max: 1,
        },
    );
}

/// The fewest cards a search of `zone` for one card matching `filter` may
/// find, given that a card matches (A1.5jz).
///
/// A player searching a hidden zone "simply for a quantity of cards, such
/// as 'a card'" must find that many, or as many as there are (CR
/// 701.23d): Demonic Tutor finds a card. A player searching it for cards
/// with a stated quality need not find one though it is there (CR
/// 701.23b): Rampant Growth may find no land. The filter says which it
/// is: with no constraint at all the search is for a quantity. "A
/// permanent card" is a quality; a card file whose printed quality it
/// cannot write marks the filter with [`crate::script::unwritten_quality`].
/// The library is the hidden zone searched here; a search of a public
/// zone is left as it was.
fn search_minimum(zone: Zone, filter: &ObjectFilter) -> u32 {
    let for_a_quantity = filter.is_unconstrained() && !filter.permanent_card;
    u32::from(matches!(zone, Zone::Library(_)) && for_a_quantity)
}

/// Begin an [`Effect::SearchLibrary`]: announce the one search and ask for
/// its first pick.
fn search_library(
    state: &mut GameState,
    player: PlayerId,
    find: &[SearchFor],
    different_names: bool,
) {
    if !valid_player(state, player) { return; }
    let groups = find.iter()
        .map(|f| (
            collect_matching_candidates(state, player, Zone::Library(player), &f.filter),
            f.to.clone(),
        ))
        .collect();
    state.emit(GameEvent::SearchedLibrary {
        searching_player: player, library_owner: player,
    });
    ask_search_pick(
        state, player, state.currently_resolving, groups, Vec::new(), different_names);
}

/// Take the answer to one pick of a search and ask for the next, or finish.
/// Declining a pick ends its group and goes on to the next one.
pub(crate) fn continue_search(
    state: &mut GameState,
    player: PlayerId,
    stack_entry: ObjectId,
    mut groups: Vec<(Vec<ObjectId>, Vec<SearchTo>)>,
    mut picked: Vec<(ObjectId, SearchTo)>,
    different_names: bool,
    chosen: Option<ObjectId>,
) {
    match chosen {
        None => { groups.remove(0); }
        Some(card) => {
            picked.push((card, groups[0].1.remove(0)));
            let name = state.objects.get(card).map(|o| o.characteristics.name);
            for (cards, _) in &mut groups {
                cards.retain(|&c| c != card
                    && !(different_names
                        && state.objects.get(c).map(|o| o.characteristics.name) == name));
            }
        }
    }
    ask_search_pick(state, player, Some(stack_entry), groups, picked, different_names);
}

/// Ask for the first pick that can still find a card. With none left, move
/// what was found, all at once, and shuffle (CR 701.23, 701.24). Only a
/// question needs the resolving `stack_entry`.
fn ask_search_pick(
    state: &mut GameState,
    player: PlayerId,
    stack_entry: Option<ObjectId>,
    mut groups: Vec<(Vec<ObjectId>, Vec<SearchTo>)>,
    picked: Vec<(ObjectId, SearchTo)>,
    different_names: bool,
) {
    groups.retain(|(cards, to)| !cards.is_empty() && !to.is_empty());
    if let Some((candidates, _)) = groups.first() {
        let candidates = candidates.clone();
        let stack_entry = stack_entry
            .expect("ask_search_pick: no currently_resolving stack entry");
        state.pending_choice_follow_up = Some(crate::actions::ChoiceFollowUp::SearchPicks {
            player, stack_entry, groups, picked, different_names,
        });
        state.push_pending_choice(
            player,
            crate::actions::ChoiceContext::ResolvingStack(stack_entry),
            crate::actions::ChoiceKind::PickCards { candidates, min: 0, max: 1 },
        );
        return;
    }
    let mut entries = Vec::new();
    for (card, to) in picked {
        let (zone, reveal) = match to {
            SearchTo::Battlefield { tapped } => {
                let mut entry = crate::entry::BattlefieldEntry::new(
                    card, player, MoveCause::SpellResolution);
                entry.tapped = tapped;
                entries.push(entry);
                continue;
            }
            SearchTo::Hand { reveal } => (Zone::Hand(player), reveal),
            SearchTo::Graveyard => (Zone::Graveyard(player), false),
            SearchTo::Exile => (Zone::Exile, false),
        };
        let moved = state.move_object_to_zone(card, zone, MoveCause::SpellResolution);
        if let (true, Some(id)) = (reveal, moved) {
            for p in 0..state.num_players() {
                state.player_mut(p).known_cards.insert(id);
            }
        }
    }
    state.enter_battlefield_batch(entries);
    state.shuffle_library(player);
}

/// Push a PickCards choice for TutorToBattlefield. Follow-up transfers
/// control to the searching player and optionally taps the entrant.
fn push_tutor_to_battlefield_choice(
    state: &mut GameState,
    player: PlayerId,
    filter: &ObjectFilter,
    tapped: bool,
) {
    if !valid_player(state, player) { return; }
    let source_zone = Zone::Library(player);
    let candidates = collect_matching_candidates(
        state, player, source_zone, filter);
    state.emit(GameEvent::SearchedLibrary {
        searching_player: player, library_owner: player,
    });
    if candidates.is_empty() {
        state.shuffle_library(player);
        return;
    }
    let stack_entry = state.currently_resolving
        .expect("push_tutor_to_battlefield_choice: no currently_resolving \
                 stack entry");
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::MoveToBattlefield {
            controller: player, tapped,
            shuffle_library_owner: Some(player),
        });
    let min = search_minimum(source_zone, filter);
    state.push_pending_choice(
        player,
        crate::actions::ChoiceContext::ResolvingStack(stack_entry),
        crate::actions::ChoiceKind::PickCards {
            candidates, min, max: 1,
        },
    );
}

/// Push a PickCards choice for [`Effect::PutFromHandOntoBattlefield`]
/// and its tapped-and-attacking sibling. Candidates are `player`'s
/// own hand cards matching `filter`; the follow-up moves the pick
/// onto the battlefield under `player`'s control (tapped per the
/// flag; `attacking` routes through the CR 508.3a fused entry). No
/// prompt when nothing matches.
fn push_put_from_hand_choice(
    state: &mut GameState,
    player: PlayerId,
    filter: &ObjectFilter,
    tapped: bool,
    attacking: bool,
) {
    if !valid_player(state, player) { return; }
    let candidates = collect_matching_candidates(
        state, player, Zone::Hand(player), filter);
    if candidates.is_empty() { return; }
    let stack_entry = state.currently_resolving
        .expect("push_put_from_hand_choice: no currently_resolving \
                 stack entry");
    state.pending_choice_follow_up = Some(if attacking {
        crate::actions::ChoiceFollowUp::MoveToBattlefieldAttacking {
            controller: player,
        }
    } else {
        crate::actions::ChoiceFollowUp::MoveToBattlefield {
            controller: player, tapped,
            shuffle_library_owner: None,
        }
    });
    state.push_pending_choice(
        player,
        crate::actions::ChoiceContext::ResolvingStack(stack_entry),
        crate::actions::ChoiceKind::PickCards {
            candidates, min: 0, max: 1,
        },
    );
}

/// Push a PickCards choice for a Reanimate-style effect. Follow-up
/// puts the card onto the battlefield under `player`'s control.
fn push_reanimate_choice(
    state: &mut GameState,
    player: PlayerId,
    from_zone: Zone,
    filter: &ObjectFilter,
) {
    if !valid_player(state, player) { return; }
    // Reanimate doesn't restrict by owner — any graveyard card matching
    // the filter is fair game (cf. Animate Dead). Collect broadly.
    let mut candidates: Vec<ObjectId> = state.objects.iter()
        .filter(|o| o.zone.same_kind(from_zone)
            && filter.matches(o, state, player))
        .map(|o| o.id)
        .collect();
    candidates.sort();
    if candidates.is_empty() { return; }
    let stack_entry = state.currently_resolving
        .expect("push_reanimate_choice: no currently_resolving stack entry");
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::MoveToBattlefield {
            controller: player, tapped: false,
            shuffle_library_owner: None,
        });
    state.push_pending_choice(
        player,
        crate::actions::ChoiceContext::ResolvingStack(stack_entry),
        crate::actions::ChoiceKind::PickCards {
            candidates, min: 0, max: 1,
        },
    );
}

/// Returns true iff the binomial coefficient C(n, k) exceeds `cap`.
fn binom_exceeds(n: usize, k: usize, cap: usize) -> bool {
    if k == 0 || k >= n {
        return false;
    }
    let k = k.min(n - k);
    let mut acc: u128 = 1;
    for i in 0..k {
        acc = acc * ((n - i) as u128) / ((i + 1) as u128);
        if acc > cap as u128 {
            return true;
        }
    }
    false
}

/// Push a PickCards choice for a Sacrifice effect. `count` is the
/// minimum number the player must sacrifice, clamped to however many
/// permanents match (CR 701.16 — can't sacrifice more than you have).
/// When `required > 1` and `C(candidates, required) > 32`, switches to
/// [`crate::actions::ChoiceFollowUp::SacrificeSequential`] so the player
/// picks permanents one at a time (still sacrificed simultaneously on the
/// final pick) instead of hitting `enumerate_pick_subsets`'s 32-subset cap.
fn push_sacrifice_choice(
    state: &mut GameState,
    player: PlayerId,
    filter: &ObjectFilter,
    count: u32,
) {
    if !valid_player(state, player) || count == 0 { return; }
    let candidates: Vec<ObjectId> = state.objects.iter()
        .filter(|o| o.is_permanent_on_battlefield()
            && o.controller == player
            && filter.matches(o, state, player))
        .map(|o| o.id)
        .collect();
    let required = (count as usize).min(candidates.len()) as u32;
    if required == 0 { return; }
    let stack_entry = state.currently_resolving
        .expect("push_sacrifice_choice: no currently_resolving stack entry");
    if required > 1 && binom_exceeds(candidates.len(), required as usize, 32) {
        state.pending_choice_follow_up = Some(
            crate::actions::ChoiceFollowUp::SacrificeSequential {
                player,
                stack_entry,
                remaining_candidates: candidates.clone(),
                accumulated: Vec::with_capacity(required as usize),
                remaining: required,
            },
        );
        state.push_pending_choice(
            player,
            crate::actions::ChoiceContext::ResolvingStack(stack_entry),
            crate::actions::ChoiceKind::PickCards {
                candidates, min: 1, max: 1,
            },
        );
        return;
    }
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::Sacrifice { player });
    state.push_pending_choice(
        player,
        crate::actions::ChoiceContext::ResolvingStack(stack_entry),
        crate::actions::ChoiceKind::PickCards {
            candidates, min: required, max: required,
        },
    );
}

/// Push the optional Enlist choice (CR 702.151a): the enlister's
/// controller may tap one nonattacking, non-summoning-sick, untapped
/// creature they control (not the enlister). `PickCards{min:0,max:1}`
/// — an empty pick declines. No-op (no prompt) if no candidate.
fn push_enlist_choice(state: &mut GameState, enlister: ObjectId) {
    let Some(controller) =
        state.objects.get(enlister).map(|o| o.controller) else { return; };
    let attacking: crate::collections::HashSet<ObjectId> = state.combat
        .as_ref()
        .map(|c| c.attackers.iter().map(|a| a.object_id).collect())
        .unwrap_or_default();
    let candidates: Vec<ObjectId> = state.objects.iter()
        .filter(|o| o.controller == controller
            && o.id != enlister
            && o.zone.is_battlefield()
            && state.is_creature_now(o.id)
            && !o.is_tapped()
            && !o.status.summoning_sick
            && !attacking.contains(&o.id))
        .map(|o| o.id)
        .collect();
    if candidates.is_empty() { return; }
    let ctx = match state.currently_resolving {
        Some(e) => crate::actions::ChoiceContext::ResolvingStack(e),
        None => crate::actions::ChoiceContext::Other,
    };
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::EnlistTap { enlister });
    state.push_pending_choice(
        controller,
        ctx,
        crate::actions::ChoiceKind::PickCards {
            candidates, min: 0, max: 1,
        },
    );
}

/// Push the optional Devour choice (CR 702.82a): the devourer's
/// controller may sacrifice any number of their other creatures;
/// the follow-up adds `per` counters to the devourer per sacrifice.
/// `PickCards{min:0, max:all}`. No prompt if there's nothing to eat.
fn push_devour_choice(state: &mut GameState, devourer: ObjectId, per: u8) {
    let Some(controller) =
        state.objects.get(devourer).map(|o| o.controller) else { return; };
    let candidates: Vec<ObjectId> = state.objects.iter()
        .filter(|o| o.controller == controller
            && o.id != devourer
            && o.zone.is_battlefield()
            && state.is_creature_now(o.id))
        .map(|o| o.id)
        .collect();
    if candidates.is_empty() { return; }
    let max = candidates.len() as u32;
    let ctx = match state.currently_resolving {
        Some(e) => crate::actions::ChoiceContext::ResolvingStack(e),
        None => crate::actions::ChoiceContext::Other,
    };
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::DevourSacrifice {
            devourer, per });
    state.push_pending_choice(
        controller,
        ctx,
        crate::actions::ChoiceKind::PickCards {
            candidates, min: 0, max,
        },
    );
}

/// Push the optional Amplify choice (CR 702.37a): the amplifier's
/// controller may reveal any number of hand cards that share a
/// creature type with the amplifier; `per` counters per reveal.
/// `PickCards{min:0,max:all}`. No prompt if no sharing card in hand.
fn push_amplify_choice(state: &mut GameState, amplifier: ObjectId, per: u8) {
    let Some(amp) = state.objects.get(amplifier) else { return; };
    let controller = amp.controller;
    let amp_subtypes: Vec<_> = amp.characteristics.subtypes.iter().collect();
    let candidates: Vec<ObjectId> = state.objects.iter()
        .filter(|o| matches!(o.zone, Zone::Hand(p) if p == controller))
        .filter(|o| amp_subtypes.iter()
            .any(|s| o.characteristics.subtypes.contains(*s)))
        .map(|o| o.id)
        .collect();
    if candidates.is_empty() { return; }
    let max = candidates.len() as u32;
    let ctx = match state.currently_resolving {
        Some(e) => crate::actions::ChoiceContext::ResolvingStack(e),
        None => crate::actions::ChoiceContext::Other,
    };
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::AmplifyReveal { amplifier, per });
    state.push_pending_choice(
        controller,
        ctx,
        crate::actions::ChoiceKind::PickCards {
            candidates, min: 0, max,
        },
    );
}

/// Push the optional Unleash choice (CR 702.96a): the creature's
/// controller may have it enter with a +1/+1 counter. Modeled as
/// `PickCards{0,1}` over `[creature]` — picking self = "yes".
fn push_unleash_choice(state: &mut GameState, creature: ObjectId) {
    let Some(controller) =
        state.objects.get(creature).map(|o| o.controller) else { return; };
    let ctx = match state.currently_resolving {
        Some(e) => crate::actions::ChoiceContext::ResolvingStack(e),
        None => crate::actions::ChoiceContext::Other,
    };
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::UnleashCounter { creature });
    state.push_pending_choice(
        controller,
        ctx,
        crate::actions::ChoiceKind::PickCards {
            candidates: vec![creature], min: 0, max: 1,
        },
    );
}

/// Push the optional Provoke choice (CR 702.39a): the provoker's
/// controller may target a creature the defending player controls;
/// the follow-up untaps it and records the must-block requirement.
/// `PickCards{0,1}`. No prompt if the defender controls no creature.
fn push_provoke_choice(state: &mut GameState, provoker: ObjectId) {
    let Some(combat) = state.combat.as_ref() else { return; };
    let Some(info) = combat.attacker(provoker) else { return; };
    let defender = info.defending_player;
    let controller = state.objects.get(provoker)
        .map(|o| o.controller).unwrap_or_else(|| state.active_player());
    let candidates: Vec<ObjectId> = state.objects.iter()
        .filter(|o| o.controller == defender
            && o.zone.is_battlefield()
            && state.is_creature_now(o.id))
        .map(|o| o.id)
        .collect();
    if candidates.is_empty() { return; }
    let ctx = match state.currently_resolving {
        Some(e) => crate::actions::ChoiceContext::ResolvingStack(e),
        None => crate::actions::ChoiceContext::Other,
    };
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::Provoke { provoker });
    state.push_pending_choice(
        controller,
        ctx,
        crate::actions::ChoiceKind::PickCards {
            candidates, min: 0, max: 1,
        },
    );
}

fn fight(state: &mut GameState, a: ObjectId, b: ObjectId) {
    let Some(a_power) = state.computed_power(a) else { return; };
    let Some(b_power) = state.computed_power(b) else { return; };
    // Each deals damage equal to its power to the other (CR 701.12).
    if a_power > 0 {
        state.deal_damage(a, DamageTarget::Object(b), a_power as u32, false);
    }
    if b_power > 0 {
        state.deal_damage(b, DamageTarget::Object(a), b_power as u32, false);
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mana::{ManaCost, ManaUnit};
    use crate::stack::{ModeChoice, StackEntry};
    use crate::targets::TargetSelection;

    // --- helpers -------------------------------------------------------------

    fn creature_chars(p: i32, t: i32) -> Characteristics {
        Characteristics {
            mana_cost: Some(ManaCost::parse("{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        }
    }

    fn put_creature(state: &mut GameState, owner: PlayerId, zone: Zone, p: i32, t: i32)
        -> ObjectId
    {
        let id = state.allocate_object_id();
        let mut obj = GameObject::new(id, owner, zone, 1, creature_chars(p, t));
        obj.controller = owner;
        state.objects.insert(obj);
        if let Zone::Library(lib_owner) = zone {
            state.player_mut(lib_owner).library_top_to_bottom.push(id);
        }
        id
    }

    fn put_instant(state: &mut GameState, owner: PlayerId, zone: Zone) -> ObjectId {
        let id = state.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        state.objects.insert(GameObject::new(id, owner, zone, 2, chars));
        if let Zone::Library(lib_owner) = zone {
            state.player_mut(lib_owner).library_top_to_bottom.push(id);
        }
        id
    }

    // --- damage / life ------------------------------------------------------

    #[test]
    fn deal_damage_to_creature_marks_damage() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::DealDamage {
            source: 999,
            target: DamageTarget::Object(c),
            amount: 3,
        }.execute(&mut s);
        assert_eq!(s.objects.get(c).unwrap().damage_marked, 3);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::DamageDealt { target: DamageTarget::Object(id), amount: 3, .. }
                if *id == c)));
    }

    #[test]
    fn deal_damage_to_player_reduces_life_and_emits_life_lost() {
        let mut s = GameState::new(2, 0);
        Effect::DealDamage {
            source: 1, target: DamageTarget::Player(1), amount: 4,
        }.execute(&mut s);
        assert_eq!(s.player(1).life, 16);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::LifeLost { player: 1, amount: 4 })));
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::DamageDealt { target: DamageTarget::Player(1), .. })));
    }

    #[test]
    fn divided_damage_spreads_total_evenly_with_remainder_first() {
        // "4 damage divided among 3 targets" → 2/1/1 (earliest absorbs
        // the remainder); total dealt equals `total`, every target hit.
        let mut s = GameState::new(2, 0);
        let a = put_creature(&mut s, 0, Zone::Battlefield, 5, 5);
        let b = put_creature(&mut s, 0, Zone::Battlefield, 5, 5);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 5, 5);
        Effect::DealDamageDivided {
            source: 999,
            targets: vec![
                DamageTarget::Object(a),
                DamageTarget::Object(b),
                DamageTarget::Object(c),
            ],
            total: 4,
        }.execute(&mut s);
        assert_eq!(s.objects.get(a).unwrap().damage_marked, 2);
        assert_eq!(s.objects.get(b).unwrap().damage_marked, 1);
        assert_eq!(s.objects.get(c).unwrap().damage_marked, 1);
    }

    // --- A1.5hd: what a permanent is now, not what is printed on it --------

    /// A Vehicle an effect has made a creature: printed an artifact only.
    fn put_crewed_vehicle(s: &mut GameState, owner: PlayerId) -> ObjectId {
        let id = put_artifact(s, owner);
        s.add_continuous_effect(crate::layers::ContinuousEffect::add_type(
            id, id, TypeLine::CREATURE.into(), crate::layers::Duration::EndOfTurn));
        id
    }

    fn put_artifact(s: &mut GameState, owner: PlayerId) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::ARTIFACT.into(),
            power: Some(PtValue::Fixed(4)),
            toughness: Some(PtValue::Fixed(4)),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        obj.status.summoning_sick = false;
        s.objects.insert(obj);
        id
    }

    /// The candidates of the choice just posted, which is then taken away.
    fn posted_candidates(s: &mut GameState) -> Vec<ObjectId> {
        let pc = s.pending_choice.take().expect("a choice was posted");
        s.pending_choice_follow_up = None;
        match pc.kind {
            crate::actions::ChoiceKind::PickCards { candidates, .. } => candidates,
            other => panic!("expected PickCards, got {other:?}"),
        }
    }

    fn a_trigger_of(controller: PlayerId) -> crate::triggers::PendingTrigger {
        crate::triggers::PendingTrigger {
            source: 0, trigger_id: 0, controller,
            trigger_event: GameEvent::StepBegins { step: crate::turn::Step::End },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        }
    }

    /// Devour and Enlist offer the creatures their controller has now. A
    /// crewed Vehicle is one; an artifact nobody crewed is not.
    #[test]
    fn devour_and_enlist_offer_what_is_a_creature_now() {
        let mut s = GameState::new(2, 0);
        let source = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let vehicle = put_crewed_vehicle(&mut s, 0);
        let _trinket = put_artifact(&mut s, 0);
        // And a creature card that is not a creature now, as a God short
        // of its devotion is not.
        let god = put_creature(&mut s, 0, Zone::Battlefield, 5, 5);
        s.objects.get_mut(god).unwrap().status.summoning_sick = false;
        s.add_continuous_effect(crate::layers::ContinuousEffect::conditional_self(
            god, crate::layers::SourceCondition::Always,
            crate::layers::SelfModification::RemoveTypes {
                types: TypeLine::CREATURE.into(), subtypes: Default::default() },
            crate::layers::Duration::WhileSourceOnBattlefield));
        assert!(s.is_creature_now(vehicle) && !s.objects.get(vehicle).unwrap().is_creature(),
            "a creature now, and not by what is printed on it");
        assert!(!s.is_creature_now(god) && s.objects.get(god).unwrap().is_creature(),
            "printed a creature, and not one now");

        push_devour_choice(&mut s, source, 1);
        assert_eq!(posted_candidates(&mut s), vec![vehicle]);
        push_enlist_choice(&mut s, source);
        assert_eq!(posted_candidates(&mut s), vec![vehicle]);
    }

    /// "Put a +1/+1 counter on a creature you control" finds a crewed
    /// Vehicle when it is the only creature there is.
    #[test]
    fn the_counter_on_cast_finds_a_creature_by_what_it_is_now() {
        let mut s = GameState::new(2, 0);
        let vehicle = put_crewed_vehicle(&mut s, 0);
        let _trinket = put_artifact(&mut s, 0);
        let effects = each_cast_counter_your_creature(
            &s, &a_trigger_of(0), &crate::registry::CardRegistry::new());
        assert!(matches!(effects.as_slice(),
            [Effect::AddCounters { target, .. }] if *target == vehicle), "{effects:?}");
    }

    /// "Copy a non-Saga token you control" passes over a token an effect
    /// has made a Saga.
    #[test]
    fn the_copy_on_cast_passes_over_a_token_that_is_a_saga_now() {
        let mut reg = crate::registry::CardRegistry::new();
        let saga = reg.interner_mut().intern("Saga");
        let mut s = GameState::new(2, 0);
        let token = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(token).unwrap().is_token = true;
        let copy = |s: &GameState| each_cast_copy_your_token(s, &a_trigger_of(0), &reg);
        assert!(matches!(copy(&s).as_slice(),
            [Effect::CopyPermanent { target }] if *target == token), "a plain token is copied");

        let mut subtypes = crate::types::SubtypeSet::default();
        subtypes.insert(saga);
        s.add_continuous_effect(crate::layers::ContinuousEffect::add_subtypes(
            token, token, subtypes, crate::layers::Duration::EndOfTurn));
        assert!(copy(&s).is_empty(), "a token that is a Saga now is not: {:?}", copy(&s));
    }

    /// Amass grows an Army its controller has, and a creature an effect
    /// has made an Army is one.
    #[test]
    fn amass_grows_a_creature_that_is_an_army_now() {
        const ARMY: SmallString = 100;
        const ZOMBIE: SmallString = 101;
        let mut s = GameState::new(2, 0);
        let existing = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        let mut subtypes = crate::types::SubtypeSet::default();
        subtypes.insert(ARMY);
        s.add_continuous_effect(crate::layers::ContinuousEffect::add_subtypes(
            existing, existing, subtypes, crate::layers::Duration::EndOfTurn));
        Effect::Amass { controller: 0, count: 2, army_subtype: ARMY, race_subtype: ZOMBIE }
            .execute(&mut s);
        assert_eq!(s.objects.iter().filter(|o| o.is_token).count(), 0, "no new Army token");
        assert_eq!(s.objects.get(existing).unwrap().count_counters(CounterKind::PlusOnePlusOne), 2);
    }

    #[test]
    fn amass_creates_a_zero_zero_army_when_none_exists() {
        // No Army on the battlefield → mint a 0/0 black Army token and
        // load it with `count` +1/+1 counters. (SmallString is u32 in
        // tests; the ids only need to be internally consistent.)
        const ARMY: SmallString = 100;
        const ZOMBIE: SmallString = 101;
        let mut s = GameState::new(2, 0);
        Effect::Amass { controller: 0, count: 3, army_subtype: ARMY, race_subtype: ZOMBIE }
            .execute(&mut s);
        let army = s.objects.iter()
            .find(|o| o.is_token && o.characteristics.subtypes.contains(ARMY))
            .expect("an Army token was minted");
        assert!(army.characteristics.subtypes.contains(ZOMBIE), "carries the race subtype");
        assert_eq!(army.count_counters(CounterKind::PlusOnePlusOne), 3);
    }

    #[test]
    fn amass_grows_the_existing_army_instead_of_making_a_new_one() {
        const ARMY: SmallString = 100;
        const ZOMBIE: SmallString = 101;
        let mut s = GameState::new(2, 0);
        let existing = put_creature(&mut s, 0, Zone::Battlefield, 0, 0);
        s.objects.get_mut(existing).unwrap().characteristics.subtypes.0.insert(ARMY);
        Effect::Amass { controller: 0, count: 2, army_subtype: ARMY, race_subtype: ZOMBIE }
            .execute(&mut s);
        // Grew the existing Army; no second Army token minted.
        let armies = s.objects.iter()
            .filter(|o| o.characteristics.subtypes.contains(ARMY)).count();
        assert_eq!(armies, 1, "no new Army token created");
        assert_eq!(s.objects.get(existing).unwrap().count_counters(CounterKind::PlusOnePlusOne), 2);
    }

    #[test]
    fn choose_any_number_posts_pickcards_zero_to_all_with_followup() {
        use crate::actions::{ChoiceKind, ChoiceFollowUp};
        use crate::targets::{ObjectFilter, ControllerConstraint};
        let mut s = GameState::new(2, 0);
        put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        // Needs a stack-resolution context to post the choice.
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        let entry = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        s.currently_resolving = Some(entry);

        Effect::ChooseAnyNumberFromZone {
            chooser: 0,
            zone: Zone::Battlefield,
            filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            action: PickAction::ReturnToHand,
        }.execute(&mut s);

        let pc = s.pending_choice.as_ref().expect("PickCards pushed");
        assert!(matches!(&pc.kind,
            ChoiceKind::PickCards { min: 0, max: 2, .. }),
            "any-number = min 0, max all matching");
        assert!(matches!(s.pending_choice_follow_up,
            Some(ChoiceFollowUp::MoveToZone { destination: Zone::Hand(0), .. })));
    }

    #[test]
    fn impulse_exile_moves_top_n_and_flags_them() {
        let mut s = GameState::new(2, 0);
        // Seed three cards on top of player 0's library.
        let a = put_instant(&mut s, 0, Zone::Library(0));
        let b = put_instant(&mut s, 0, Zone::Library(0));
        let c = put_instant(&mut s, 0, Zone::Library(0));
        s.player_mut(0).library_top_to_bottom = vec![a, b, c];

        Effect::ImpulseExile { player: 0, count: 2 }.execute(&mut s);

        // Top two are in exile and impulse-flagged; the third stays.
        let flagged: Vec<_> = s.objects.iter()
            .filter(|o| o.zone == Zone::Exile && o.play_from_exile.is_some())
            .map(|o| o.id).collect();
        assert_eq!(flagged.len(), 2, "top two exiled + flagged");
        assert_eq!(s.player(0).library_top_to_bottom.len(), 1, "one card left");
    }

    /// "You may play it" is to play a land too (CR 601.1a), "you may cast it"
    /// is not, and the check says what the list does.
    #[test]
    fn a_land_is_played_from_exile_when_the_words_say_play() {
        use crate::actions::Action;
        use crate::legal_actions::{check_action, legal_actions};
        let reg = crate::registry::CardRegistry::new();
        for (effect, playable) in [
            (Effect::ImpulseExile { player: 0, count: 1 }, false),
            (Effect::ExileTopMayPlay { player: 0, count: 1, until: PlayUntil::EndOfTurn }, true),
        ] {
            let mut s = GameState::new(2, 0);
            s.turn.phase = crate::turn::Phase::PreCombatMain;
            s.turn.step = crate::turn::Step::Main;
            s.priority.give_to(0);
            let id = s.allocate_object_id();
            let chars = Characteristics { types: TypeLine::LAND.into(), ..Default::default() };
            s.objects.insert(GameObject::new(id, 0, Zone::Library(0), 3, chars));
            s.player_mut(0).library_top_to_bottom.push(id);
            effect.execute(&mut s);
            let land = s.objects.objects_in_zone(Zone::Exile).next().unwrap().id;
            let play = Action::PlayLand { object_id: land, mdfc_back: false };
            assert_eq!(legal_actions(&s, &reg).contains(&play), playable, "{effect:?}");
            assert_eq!(check_action(&s, &play, &reg).is_ok(), playable, "{effect:?}");
            // Its owner's to play, and nobody else's.
            s.turn.active_player = 1;
            s.priority.give_to(1);
            assert!(!legal_actions(&s, &reg).contains(&play) && check_action(&s, &play, &reg).is_err());
        }
    }

    #[test]
    fn name_card_and_exile_removes_every_copy_of_the_most_copied_name() {
        let mut s = GameState::new(2, 0);
        // Player 1 holds two copies of name 100 (hand + library) and one
        // of name 200 (graveyard). Name 100 is the most-copied → exiled.
        let a = put_instant(&mut s, 1, Zone::Hand(1));
        let b = put_instant(&mut s, 1, Zone::Library(1));
        let c = put_instant(&mut s, 1, Zone::Graveyard(1));
        s.objects.get_mut(a).unwrap().characteristics.name = 100;
        s.objects.get_mut(b).unwrap().characteristics.name = 100;
        s.objects.get_mut(c).unwrap().characteristics.name = 200;
        s.player_mut(1).library_top_to_bottom = vec![b];

        Effect::NameCardAndExile { chooser: 0, target: 1 }.execute(&mut s);

        // Objects re-id on the zone change, so assert by zone scan.
        let exiled_100 = s.objects.iter()
            .filter(|o| o.zone == Zone::Exile && o.characteristics.name == 100)
            .count();
        assert_eq!(exiled_100, 2, "both copies of the named card exiled");
        let yard_200 = s.objects.iter()
            .filter(|o| o.zone == Zone::Graveyard(1) && o.characteristics.name == 200)
            .count();
        assert_eq!(yard_200, 1, "the un-named card (200) is untouched");
    }

    #[test]
    fn grant_triggered_ability_stores_it_on_the_target() {
        use crate::triggers::{TriggeredAbilityDef, TriggerCondition, TriggerFrequency,
            GRANTED_TRIGGER_ID_BASE};
        use crate::turn::Step;
        use crate::targets::ControllerConstraint;
        fn noop_effect(_s: &GameState, _t: &crate::triggers::PendingTrigger,
            _r: &crate::registry::CardRegistry) -> Vec<Effect> { Vec::new() }
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let ability = TriggeredAbilityDef {
            id: GRANTED_TRIGGER_ID_BASE + 1,
            trigger_condition: TriggerCondition::StepBegins {
                step: Step::Upkeep, whose: ControllerConstraint::Any },
            intervening_if: None,
            effect: noop_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        };
        Effect::GrantTriggeredAbility {
            target: creature,
            ability: Box::new(ability),
            duration: crate::layers::Duration::EndOfTurn,
        }.execute(&mut s);
        let granted = &s.objects.get(creature).unwrap().granted_triggered_abilities;
        assert_eq!(granted.len(), 1, "ability stored on the target");
        assert_eq!(granted[0].def.id, GRANTED_TRIGGER_ID_BASE + 1);
        assert_eq!(granted[0].duration, crate::layers::Duration::EndOfTurn);
    }

    /// Two cards grant one creature an ability each, both numbered from the
    /// same base: each keeps an id of its own, so that a pending trigger
    /// finds the ability it came from.
    #[test]
    fn two_granted_abilities_on_one_permanent_keep_their_own_ids() {
        use crate::triggers::{TriggeredAbilityDef, TriggerCondition, TriggerFrequency,
            GRANTED_TRIGGER_ID_BASE};
        fn one(_s: &GameState, t: &crate::triggers::PendingTrigger,
            _r: &crate::registry::CardRegistry) -> Vec<Effect> {
            vec![Effect::GainLife { player: t.controller, amount: 1 }]
        }
        fn two(_s: &GameState, t: &crate::triggers::PendingTrigger,
            _r: &crate::registry::CardRegistry) -> Vec<Effect> {
            vec![Effect::GainLife { player: t.controller, amount: 2 }]
        }
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        for effect in [one as crate::triggers::EffectFn, two, one] {
            Effect::GrantTriggeredAbility {
                target: creature,
                ability: Box::new(TriggeredAbilityDef {
                    id: GRANTED_TRIGGER_ID_BASE + 1,
                    trigger_condition: TriggerCondition::SelfDies,
                    intervening_if: None,
                    effect,
                    trigger_zones: vec![Zone::Battlefield],
                    frequency: TriggerFrequency::EachTime,
                    target_requirements: Vec::new(),
                }),
                duration: crate::layers::Duration::EndOfTurn,
            }.execute(&mut s);
        }
        let granted = &s.objects.get(creature).unwrap().granted_triggered_abilities;
        let ids: Vec<_> = granted.iter().map(|g| g.def.id - GRANTED_TRIGGER_ID_BASE).collect();
        assert_eq!(ids, [1, 2, 3], "each grant has its own id, the same card's second grant too");
        let reg = crate::registry::CardRegistry::new();
        let life = |g: &crate::triggers::GrantedTrigger| {
            let pt = crate::triggers::PendingTrigger {
                effect_override: None, intervening_if: None, affected: None,
                source: creature, trigger_id: g.def.id, controller: 0,
                trigger_event: crate::events::GameEvent::Dies { object_id: creature },
                targets: Default::default(),
            };
            match (g.def.effect)(&s, &pt, &reg).as_slice() {
                [Effect::GainLife { amount, .. }] => *amount,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(granted.iter().map(life).collect::<Vec<_>>(), [1, 2, 1]);
    }

    #[test]
    fn specialize_emits_event_that_fires_the_self_specializes_trigger() {
        use crate::triggers::TriggerCondition;
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::Specialize { target: creature }.execute(&mut s);
        let ev = s.event_log.iter().rev()
            .find(|e| matches!(e, GameEvent::Specialized { object_id } if *object_id == creature))
            .expect("Specialized event emitted");
        // "When this creature specializes" matches the event on its source.
        assert!(TriggerCondition::SelfSpecializes.matches(ev, creature, 0, &s));
        assert!(!TriggerCondition::SelfSpecializes.matches(ev, creature + 99, 0, &s),
            "only the specializing creature's trigger fires");
    }

    #[test]
    fn venture_enters_then_advances_then_completes() {
        use crate::dungeon::DungeonId;
        let mut s = GameState::new(2, 0);
        // First venture → Cave Entrance (room 0) of the default dungeon.
        Effect::Venture { player: 0 }.execute(&mut s);
        let pos = s.player(0).dungeon.expect("entered a dungeon");
        assert_eq!(pos.dungeon, DungeonId::LostMine);
        assert_eq!(pos.room, 0, "first venture enters the first room");
        // Subsequent ventures advance (deterministic first edge):
        // 0 -> 1 -> 3 -> 4 -> 5 (terminal). Four more ventures reach room
        // 5, whose entry completes (clears) the dungeon.
        for _ in 0..4 { Effect::Venture { player: 0 }.execute(&mut s); }
        assert!(s.player(0).dungeon.is_none(),
            "reaching the terminal room completes the dungeon");
    }

    #[test]
    fn choose_any_number_empty_zone_is_noop() {
        use crate::targets::{ObjectFilter, ControllerConstraint};
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        let entry = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        s.currently_resolving = Some(entry);
        Effect::ChooseAnyNumberFromZone {
            chooser: 0,
            zone: Zone::Battlefield,
            filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            action: PickAction::Sacrifice,
        }.execute(&mut s);
        assert!(s.pending_choice.is_none(), "no candidates → no choice posted");
    }

    #[test]
    fn divided_damage_empty_targets_is_noop() {
        let mut s = GameState::new(2, 0);
        Effect::DealDamageDivided { source: 1, targets: vec![], total: 3 }
            .execute(&mut s);
        // No panic, no life change, no events beyond baseline.
        assert_eq!(s.player(0).life, 20);
    }

    #[test]
    fn gain_life_and_lose_life() {
        let mut s = GameState::new(2, 0);
        Effect::GainLife { player: 0, amount: 5 }.execute(&mut s);
        assert_eq!(s.player(0).life, 25);
        Effect::LoseLife { player: 0, amount: 10 }.execute(&mut s);
        assert_eq!(s.player(0).life, 15);
    }

    #[test]
    fn give_player_counters_poison_and_energy() {
        let mut s = GameState::new(2, 0);
        Effect::GivePlayerCounters { player: 1, kind: CounterKind::Poison, count: 3 }
            .execute(&mut s);
        assert_eq!(s.player(1).poison_counters, 3);
        // Stacks; energy routes to the player energy pool.
        Effect::GivePlayerCounters { player: 1, kind: CounterKind::Poison, count: 2 }
            .execute(&mut s);
        assert_eq!(s.player(1).poison_counters, 5);
        Effect::GivePlayerCounters { player: 0, kind: CounterKind::Energy, count: 4 }
            .execute(&mut s);
        assert_eq!(s.player(0).energy, 4);
        // count == 0 and a kind with no player slot are no-ops, not panics.
        Effect::GivePlayerCounters { player: 0, kind: CounterKind::Poison, count: 0 }
            .execute(&mut s);
        Effect::GivePlayerCounters { player: 0, kind: CounterKind::Charge, count: 2 }
            .execute(&mut s);
        assert_eq!(s.player(0).energy, 4);
    }

    #[test]
    fn set_life_total_emits_life_set() {
        let mut s = GameState::new(2, 0);
        Effect::SetLifeTotal { player: 0, amount: 7 }.execute(&mut s);
        assert_eq!(s.player(0).life, 7);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::LifeSet { player: 0, old: 20, new_total: 7 })));
    }

    // --- anthem / grant-keyword / set-base-pt -----------------------------

    #[test]
    fn anthem_buffs_creatures_of_named_controller() {
        use crate::layers::Duration;
        let mut s = GameState::new(2, 0);
        let mine = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let other_mine = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        let theirs = put_creature(&mut s, 1, Zone::Battlefield, 3, 3);

        Effect::Anthem {
            controller: 0, power: 1, toughness: 1,
            duration: Duration::EndOfTurn,
        }.execute(&mut s);

        assert_eq!(s.computed_power(mine), Some(3));
        assert_eq!(s.computed_toughness(mine), Some(3));
        assert_eq!(s.computed_power(other_mine), Some(2));
        assert_eq!(s.computed_power(theirs), Some(3)); // untouched
    }

    #[test]
    fn grant_keyword_adds_keyword_to_target() {
        use crate::layers::Duration;
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::GrantKeyword {
            target: c,
            keyword: KeywordAbility::Flying,
            duration: Duration::EndOfTurn,
        }.execute(&mut s);
        assert!(s.has_keyword(c, &KeywordAbility::Flying));
    }

    #[test]
    fn set_base_pt_overrides_both_power_and_toughness() {
        use crate::layers::Duration;
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 5, 5);
        Effect::SetBasePT {
            target: c, power: 1, toughness: 1,
            duration: Duration::EndOfTurn,
        }.execute(&mut s);
        assert_eq!(s.computed_power(c), Some(1));
        assert_eq!(s.computed_toughness(c), Some(1));
    }

    #[test]
    fn set_base_pt_then_pump_stacks_correctly() {
        // Layer 7b runs before 7c: SetBasePT to 1/1, then pump +2/+2
        // gives 3/3.
        use crate::layers::Duration;
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 5, 5);
        Effect::SetBasePT {
            target: c, power: 1, toughness: 1,
            duration: Duration::EndOfTurn,
        }.execute(&mut s);
        Effect::Pump {
            target: c, power: 2, toughness: 2,
            duration: Duration::EndOfTurn, keywords: vec![],
        }.execute(&mut s);
        assert_eq!(s.computed_power(c), Some(3));
        assert_eq!(s.computed_toughness(c), Some(3));
    }

    // --- goad / forbid-attacking ------------------------------------------

    #[test]
    fn forbid_attacking_installs_cant_attack_restriction() {
        use crate::layers::Duration;
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::ForbidAttacking {
            target: c,
            duration: Duration::EndOfTurn,
        }.execute(&mut s);
        assert!(s.cant_attack(c));
    }

    #[test]
    fn goad_records_goader_in_state() {
        use crate::layers::Duration;
        let mut s = GameState::new(3, 0);
        let c = put_creature(&mut s, 1, Zone::Battlefield, 2, 2);
        Effect::Goad {
            target: c,
            goader: 0,
            duration: Duration::UntilYourNextTurn(0),
        }.execute(&mut s);
        assert_eq!(s.goaders_of(c), vec![0]);
    }

    #[test]
    fn goad_accumulates_multiple_goaders() {
        use crate::layers::Duration;
        let mut s = GameState::new(3, 0);
        let c = put_creature(&mut s, 2, Zone::Battlefield, 2, 2);
        Effect::Goad { target: c, goader: 0, duration: Duration::EndOfTurn }
            .execute(&mut s);
        Effect::Goad { target: c, goader: 1, duration: Duration::EndOfTurn }
            .execute(&mut s);
        let mut gs = s.goaders_of(c);
        gs.sort();
        assert_eq!(gs, vec![0, 1]);
    }

    // --- damage prevention / redirection ----------------------------------

    #[test]
    fn prevent_damage_up_to_absorbs_then_lets_excess_through() {
        use crate::replacement::ReplacementDuration;
        let mut s = GameState::new(2, 0);
        // "Prevent the next 3 damage that would be dealt to player 1."
        Effect::PreventDamage {
            target: DamageTarget::Player(1),
            amount: Some(3),
            duration: ReplacementDuration::EndOfTurn,
        }.execute(&mut s);

        // 5 damage dealt; 3 prevented, 2 gets through.
        Effect::DealDamage {
            source: 99,
            target: DamageTarget::Player(1),
            amount: 5,
        }.execute(&mut s);
        assert_eq!(s.player(1).life, 20 - 2);
    }

    #[test]
    fn prevent_damage_all_blocks_entirely() {
        use crate::replacement::ReplacementDuration;
        let mut s = GameState::new(2, 0);
        Effect::PreventDamage {
            target: DamageTarget::Player(1),
            amount: None,  // prevent all
            duration: ReplacementDuration::EndOfTurn,
        }.execute(&mut s);

        Effect::DealDamage {
            source: 99,
            target: DamageTarget::Player(1),
            amount: 5,
        }.execute(&mut s);
        assert_eq!(s.player(1).life, 20);
    }

    #[test]
    fn prevent_damage_only_shields_named_target() {
        use crate::replacement::ReplacementDuration;
        let mut s = GameState::new(2, 0);
        Effect::PreventDamage {
            target: DamageTarget::Player(1),
            amount: None,
            duration: ReplacementDuration::EndOfTurn,
        }.execute(&mut s);

        // Damage to a different player goes through.
        Effect::DealDamage {
            source: 99, target: DamageTarget::Player(0), amount: 3,
        }.execute(&mut s);
        assert_eq!(s.player(0).life, 17);
    }

    #[test]
    fn prevent_damage_from_filters_by_source() {
        use crate::replacement::ReplacementDuration;
        use crate::targets::{ObjectFilter, TargetFilter};
        let mut s = GameState::new(2, 0);
        let creature_src = put_creature(&mut s, 1, Zone::Battlefield, 3, 3);
        // "Prevent all damage that would be dealt by creatures to you."
        Effect::PreventDamageFrom {
            source_filter: ObjectFilter::creature(),
            target_filter: TargetFilter::Player,
            amount: None,
            duration: ReplacementDuration::EndOfTurn,
        }.execute(&mut s);
        // Creature source → prevented.
        Effect::DealDamage {
            source: creature_src, target: DamageTarget::Player(0), amount: 4,
        }.execute(&mut s);
        assert_eq!(s.player(0).life, 20, "creature damage to the player is prevented");
        // Non-creature source (no matching object) → goes through.
        Effect::DealDamage {
            source: 99999, target: DamageTarget::Player(0), amount: 2,
        }.execute(&mut s);
        assert_eq!(s.player(0).life, 18, "source outside the filter is unaffected");
    }

    #[test]
    fn manifest_puts_top_of_library_onto_battlefield_face_down() {
        let mut s = GameState::new(2, 0);
        // Seed a single card on top of library — originally an instant,
        // to confirm Manifest overrides its characteristics.
        let top = put_instant(&mut s, 0, Zone::Library(0));
        s.player_mut(0).library_top_to_bottom.push(top);

        Effect::Manifest { player: 0 }.execute(&mut s);

        let obj = s.objects.objects_in_zone(Zone::Battlefield).next().unwrap();
        assert!(obj.status.face_down);
        assert!(obj.is_creature());
        assert_eq!(obj.characteristics.power, Some(PtValue::Fixed(2)));
        assert_eq!(obj.characteristics.toughness, Some(PtValue::Fixed(2)));
        // Library empty; the old id is gone from the arena (re-id'd).
        assert!(s.player(0).library_top_to_bottom.is_empty());
        assert!(s.objects.get(top).is_none());
    }

    #[test]
    fn manifest_empty_library_is_noop() {
        let mut s = GameState::new(2, 0);
        Effect::Manifest { player: 0 }.execute(&mut s);
        // No panic, no state change.
        assert_eq!(s.objects.count_in_zone(Zone::Battlefield), 0);
    }

    #[test]
    fn regenerate_saves_creature_from_lethal_damage() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::Regenerate { target: c }.execute(&mut s);

        // Deal lethal damage.
        s.objects.get_mut(c).unwrap().mark_damage(5);
        crate::sba::apply_state_based_actions(&mut s);

        // Creature is still on the battlefield: regenerated.
        assert_eq!(s.objects.get(c).unwrap().zone, Zone::Battlefield);
        // Damage cleared and tapped.
        assert_eq!(s.objects.get(c).unwrap().damage_marked, 0);
        assert!(s.objects.get(c).unwrap().is_tapped());
    }

    #[test]
    fn regenerate_shield_is_consumed_after_firing() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::Regenerate { target: c }.execute(&mut s);

        s.objects.get_mut(c).unwrap().mark_damage(5);
        crate::sba::apply_state_based_actions(&mut s);
        // First lethal: regenerated (no zone change → id stable).
        assert_eq!(s.objects.get(c).unwrap().zone, Zone::Battlefield);
        // Re-damage lethally.
        s.objects.get_mut(c).unwrap().mark_damage(5);
        crate::sba::apply_state_based_actions(&mut s);
        // Shield was consumed → creature now dies and is re-id'd.
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
    }

    #[test]
    fn redirect_damage_moves_damage_to_new_target() {
        use crate::replacement::ReplacementDuration;
        let mut s = GameState::new(2, 0);
        Effect::RedirectDamage {
            from: DamageTarget::Player(0),
            to: DamageTarget::Player(1),
            duration: ReplacementDuration::EndOfTurn,
        }.execute(&mut s);

        Effect::DealDamage {
            source: 99, target: DamageTarget::Player(0), amount: 4,
        }.execute(&mut s);
        // Player 0 untouched; player 1 ate the redirected damage.
        assert_eq!(s.player(0).life, 20);
        assert_eq!(s.player(1).life, 16);
    }

    // --- zone changes -------------------------------------------------------

    #[test]
    fn destroy_creature_goes_to_graveyard_and_emits_dies() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::DestroyPermanent { target: c }.execute(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::Dies { object_id } if *object_id == c)));
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::LeavesBattlefield { .. })));
    }

    #[test]
    fn exile_permanent_goes_to_exile_and_emits_exiled() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::ExilePermanent { target: c }.execute(&mut s);
        assert_eq!(s.zone_count(Zone::Exile), 1);
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::Exiled { from: Zone::Battlefield, .. })));
    }

    #[test]
    fn return_to_hand_respects_owner() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 1, Zone::Battlefield, 2, 2);
        Effect::ReturnToHand { target: c }.execute(&mut s);
        assert_eq!(s.zone_count(Zone::Hand(1)), 1);
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
    }

    #[test]
    fn destroy_noncreature_does_not_emit_dies() {
        let mut s = GameState::new(2, 0);
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::ARTIFACT.into(), ..Default::default()
        };
        s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, chars));
        Effect::DestroyPermanent { target: id }.execute(&mut s);
        assert!(!s.event_log.iter().any(|e| matches!(e, GameEvent::Dies { .. })));
    }

    #[test]
    fn destroy_missing_target_is_noop() {
        let mut s = GameState::new(2, 0);
        Effect::DestroyPermanent { target: 999 }.execute(&mut s);
        assert!(s.event_log.is_empty());
    }

    #[test]
    fn destroy_does_not_remove_indestructible_creature() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Indestructible);
        Effect::DestroyPermanent { target: c }.execute(&mut s);
        assert_eq!(s.objects.get(c).unwrap().zone, Zone::Battlefield);
    }

    // --- library manipulation ----------------------------------------------

    /// Seed `p`'s library with `n` fresh objects, return ids top→bottom.
    fn seed_library(s: &mut GameState, p: PlayerId, n: u32) -> Vec<ObjectId> {
        let mut ids = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let id = s.allocate_object_id();
            let obj = GameObject::new(
                id, p, Zone::Library(p), /*card_id=*/ 0,
                Characteristics::default());
            s.objects.insert(obj);
            s.player_mut(p).library_top_to_bottom.push(id);
            ids.push(id);
        }
        ids
    }

    #[test]
    fn put_on_bottom_of_library_moves_target_to_library_bottom() {
        let mut s = GameState::new(2, 0);
        let existing = seed_library(&mut s, 0, 3);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::PutOnBottomOfLibrary { target: c }.execute(&mut s);
        let lib = &s.player(0).library_top_to_bottom;
        // Re-id means the bottom card has a new id; the card at that
        // slot is the only library object not from the seeded set.
        assert_eq!(lib.len(), 4);
        assert_eq!(&lib[..3], &existing[..]);
        let new_bottom = *lib.last().unwrap();
        assert!(!existing.contains(&new_bottom));
        assert_eq!(s.objects.get(new_bottom).unwrap().zone, Zone::Library(0));
        // Old id is gone from arena.
        assert!(s.objects.get(c).is_none());
    }

    #[test]
    fn shuffle_emits_event_and_permutes_library() {
        let mut s = GameState::new(2, 0);
        let ids = seed_library(&mut s, 0, 12);
        Effect::Shuffle { player: 0 }.execute(&mut s);
        let after: Vec<ObjectId> = s.player(0).library_top_to_bottom.clone();
        assert_eq!(after.len(), ids.len());
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::LibraryShuffled { player: 0 })));
    }

    #[test]
    fn shuffle_is_deterministic_per_seed() {
        let mut a = GameState::new(2, 42);
        let mut b = GameState::new(2, 42);
        seed_library(&mut a, 0, 10);
        seed_library(&mut b, 0, 10);
        Effect::Shuffle { player: 0 }.execute(&mut a);
        Effect::Shuffle { player: 0 }.execute(&mut b);
        assert_eq!(
            a.player(0).library_top_to_bottom,
            b.player(0).library_top_to_bottom,
        );
    }

    /// Scry now pushes an `OrderCards` pending choice and does NOT
    /// mutate the library until the agent answers. These tests cover
    /// the effect-side behavior; end-to-end yield/submit cycles are in
    /// `engine::resolution_choice_framework_tests::scry_*`.
    #[test]
    fn scry_pushes_order_cards_choice_and_leaves_library_untouched() {
        use crate::actions::{CardDestination, ChoiceKind};
        let mut s = GameState::new(2, 0);
        let ids = seed_library(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        Effect::Scry { player: 0, count: 2 }.execute(&mut s);

        // Library unchanged until the choice resolves.
        assert_eq!(s.player(0).library_top_to_bottom, ids);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Scry { player: 0, count: 2 })));

        let pc = s.pending_choice.as_ref()
            .expect("Scry should push a pending choice");
        assert_eq!(pc.choosing_player, 0);
        match &pc.kind {
            ChoiceKind::OrderCards { cards, allowed } => {
                assert_eq!(cards, &ids[..2]);
                assert!(allowed.contains(&CardDestination::TopOfLibrary));
                assert!(allowed.contains(&CardDestination::BottomOfLibrary));
            }
            other => panic!("expected OrderCards, got {other:?}"),
        }
    }

    #[test]
    fn scry_clamps_count_to_library_size() {
        use crate::actions::ChoiceKind;
        let mut s = GameState::new(2, 0);
        seed_library(&mut s, 0, 2);
        s.currently_resolving = Some(999);
        Effect::Scry { player: 0, count: 5 }.execute(&mut s);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Scry { player: 0, count: 2 })));
        let pc = s.pending_choice.as_ref().unwrap();
        if let ChoiceKind::OrderCards { cards, .. } = &pc.kind {
            assert_eq!(cards.len(), 2);
        } else {
            panic!("expected OrderCards");
        }
    }

    #[test]
    fn scry_on_empty_library_emits_zero_and_skips_choice() {
        let mut s = GameState::new(2, 0);
        s.currently_resolving = Some(999);
        Effect::Scry { player: 0, count: 2 }.execute(&mut s);
        assert!(s.pending_choice.is_none(),
            "empty library should not push a choice");
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Scry { player: 0, count: 0 })));
    }

    // --- graveyard returns ------------------------------------------------

    #[test]
    fn exile_until_source_leaves_round_trips_on_jailer_departure() {
        let mut s = GameState::new(2, 0);
        // P0's O-ring (enchantment stand-in), P1's creature.
        let oring = put_creature(&mut s, 0, Zone::Battlefield, 0, 4);
        let victim = put_creature(&mut s, 1, Zone::Battlefield, 3, 3);

        Effect::ExileUntilSourceLeaves { source: oring, target: victim }
            .execute(&mut s);
        let jailed = s.objects.iter()
            .find(|o| o.zone.is_exile())
            .expect("victim should be in exile");
        assert_eq!(jailed.exiled_with, Some(oring));
        assert_eq!(jailed.owner, 1);

        // Jailer leaves → victim returns to the battlefield under its
        // owner's control, immediately (no stack).
        s.move_object_to_zone(
            oring, Zone::Graveyard(0),
            crate::events::MoveCause::StateBasedAction);
        let back = s.objects.iter()
            .find(|o| o.zone.is_battlefield() && o.owner == 1)
            .expect("victim should be back on the battlefield");
        assert_eq!(back.controller, 1);
        assert_eq!(back.exiled_with, None);
        assert!(!s.objects.iter().any(|o| o.zone.is_exile()));
    }

    #[test]
    fn exile_until_source_leaves_noop_when_jailer_already_left() {
        let mut s = GameState::new(2, 0);
        let oring = put_creature(&mut s, 0, Zone::Graveyard(0), 0, 4);
        let victim = put_creature(&mut s, 1, Zone::Battlefield, 3, 3);
        Effect::ExileUntilSourceLeaves { source: oring, target: victim }
            .execute(&mut s);
        // Jailer wasn't on the battlefield: target is never exiled.
        assert!(s.objects.get(victim).unwrap().zone.is_battlefield());
    }

    #[test]
    fn token_multiplier_compounds_and_scopes_by_controller() {
        use crate::replacement::{
            ReplacementCondition, ReplacementEffect, ReplacementKind,
            ReplacementDuration,
        };
        let mut s = GameState::new(2, 0);
        let src = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            src, 0, Zone::Battlefield, 0, Characteristics::default()));
        // Parallel Lives for player 0: tokens under YOUR control x2.
        s.add_replacement_effect(ReplacementEffect {
            source: src, id: 0,
            condition: ReplacementCondition::WouldCreateToken {
                token_filter: ObjectFilter::default()
                    .controlled_by(crate::targets::ControllerConstraint::You),
            },
            kind: ReplacementKind::MultiplyTokens(2),
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceOnBattlefield,
            state_gate: None,
        });
        let tok = TokenDefinition {
            name: Default::default(),
            colors: ColorSet::new(),
            types: TypeLine::CREATURE.into(),
            subtypes: Default::default(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![],
            abilities: vec![],
        };
        let count = |s: &GameState| s.objects.iter()
            .filter(|o| o.is_token && o.zone.is_battlefield()).count();
        // P0 creates one token: doubled.
        Effect::CreateToken { controller: 0, token: tok.clone() }.execute(&mut s);
        assert_eq!(count(&s), 2, "your token doubles");
        // P1 creates one: NOT doubled (controlled_by(You) scopes to P0).
        Effect::CreateToken { controller: 1, token: tok.clone() }.execute(&mut s);
        assert_eq!(count(&s), 3, "opponent token unaffected");
        // Second Parallel Lives: x4 (compounding per CR 614.5).
        s.add_replacement_effect(ReplacementEffect {
            source: src, id: 0,
            condition: ReplacementCondition::WouldCreateToken {
                token_filter: ObjectFilter::default()
                    .controlled_by(crate::targets::ControllerConstraint::You),
            },
            kind: ReplacementKind::MultiplyTokens(2),
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceOnBattlefield,
            state_gate: None,
        });
        Effect::CreateToken { controller: 0, token: tok }.execute(&mut s);
        assert_eq!(count(&s), 7, "two doublers compound to x4");
    }

    #[test]
    fn put_from_hand_pushes_pick_over_own_matching_hand_cards() {
        use crate::actions::{ChoiceFollowUp, ChoiceKind};
        let mut s = GameState::new(2, 0);
        let mine = put_creature(&mut s, 0, Zone::Hand(0), 2, 2);
        let _instant = put_instant(&mut s, 0, Zone::Hand(0));
        let _theirs = put_creature(&mut s, 1, Zone::Hand(1), 3, 3);
        s.currently_resolving = Some(999);

        Effect::PutFromHandOntoBattlefield {
            player: 0,
            filter: ObjectFilter::creature(),
            tapped: true,
        }.execute(&mut s);

        let pc = s.pending_choice.as_ref()
            .expect("should push a PickCards choice");
        assert_eq!(pc.choosing_player, 0);
        match &pc.kind {
            ChoiceKind::PickCards { candidates, min, max } => {
                // Own creature only — not the instant, not the
                // opponent's hand card.
                assert_eq!(candidates, &vec![mine]);
                assert_eq!((*min, *max), (0, 1));
            }
            other => panic!("expected PickCards, got {other:?}"),
        }
        assert!(matches!(s.pending_choice_follow_up,
            Some(ChoiceFollowUp::MoveToBattlefield {
                controller: 0, tapped: true, shuffle_library_owner: None })));
    }

    #[test]
    fn choose_player_then_pushes_pick_player_with_the_rider() {
        use crate::actions::{ChoiceFollowUp, ChoiceKind};
        let mut s = GameState::new(2, 0);
        s.currently_resolving = Some(999);
        Effect::ChoosePlayerThen {
            chooser: 0,
            opponents_only: true,
            then: Box::new(Effect::LoseLife { player: 99, amount: 2 }),
        }.execute(&mut s);
        let pc = s.pending_choice.as_ref().expect("should push PickPlayer");
        assert_eq!(pc.choosing_player, 0);
        match &pc.kind {
            ChoiceKind::PickPlayer { candidates } =>
                assert_eq!(candidates, &vec![1]),
            other => panic!("expected PickPlayer, got {other:?}"),
        }
        // The rider travels in the follow-up; for_player substitutes.
        let Some(ChoiceFollowUp::EffectForChosenPlayer { effect }) =
            s.pending_choice_follow_up.take() else {
                panic!("expected EffectForChosenPlayer follow-up");
            };
        assert!(matches!(effect.for_player(1),
            Effect::LoseLife { player: 1, amount: 2 }));
    }

    /// C-1 regression: retargeted stamps the NULL placeholder across the FULL
    /// object-target surface (not the old 14-variant whitelist), leaves real
    /// fixed ids alone, and recurses through Sequence/Conditional bodies.
    #[test]
    fn retargeted_stamps_placeholder_and_respects_fixed_targets() {
        use crate::objects::NULL_OBJECT_ID;
        let id: ObjectId = 42;

        // Newly-covered variant: Transform was silently skipped before.
        assert!(matches!(
            Effect::Transform { target: NULL_OBJECT_ID }.retargeted(id),
            Effect::Transform { target: 42 }));

        // A real fixed id is the author's choice — never clobbered.
        assert!(matches!(
            Effect::AddCounters { target: 7, kind: CounterKind::PlusOnePlusOne, count: 1 }
                .retargeted(id),
            Effect::AddCounters { target: 7, .. }));

        // Sequence bodies substitute per-element ("tap it AND pump it").
        let seq = Effect::Sequence(vec![
            Effect::Tap { target: NULL_OBJECT_ID },
            Effect::Pump { target: NULL_OBJECT_ID, power: 1, toughness: 1,
                duration: crate::layers::Duration::EndOfTurn, keywords: Vec::new() },
        ]).retargeted(id);
        let Effect::Sequence(inner) = seq else { panic!("expected Sequence") };
        assert!(matches!(inner[0], Effect::Tap { target: 42 }));
        assert!(matches!(inner[1], Effect::Pump { target: 42, .. }));

        // DamageTarget placeholder stamps; a Player target is preserved.
        assert!(matches!(
            Effect::DealDamage { source: 1,
                target: DamageTarget::Object(NULL_OBJECT_ID), amount: 2 }.retargeted(id),
            Effect::DealDamage { target: DamageTarget::Object(42), .. }));
        assert!(matches!(
            Effect::DealDamage { source: 1,
                target: DamageTarget::Player(1), amount: 2 }.retargeted(id),
            Effect::DealDamage { target: DamageTarget::Player(1), .. }));
    }

    /// C-1 regression: for_player swaps EVERY player-acting variant (Manifest /
    /// Search / … were silently skipped before) and recurses Conditional riders.
    #[test]
    fn for_player_covers_full_player_surface() {
        assert!(matches!(
            Effect::Manifest { player: 99 }.for_player(1),
            Effect::Manifest { player: 1 }));
        assert!(matches!(
            Effect::ExtraTurn { player: 99 }.for_player(1),
            Effect::ExtraTurn { player: 1 }));
        let cond = Effect::Conditional {
            condition: Condition::Custom(|_| true),
            then: Box::new(Effect::DrawCards { player: 99, count: 2 }),
            otherwise: Some(Box::new(Effect::LoseLife { player: 99, amount: 1 })),
        }.for_player(1);
        let Effect::Conditional { then, otherwise, .. } = cond else { panic!() };
        assert!(matches!(*then, Effect::DrawCards { player: 1, .. }));
        assert!(matches!(otherwise.as_deref(), Some(Effect::LoseLife { player: 1, .. })));
        // "That player exiles … may cast … if they don't": both halves.
        let cast = Effect::ExileTopMayCast {
            player: 99,
            otherwise: Box::new(Effect::LoseLife { player: 99, amount: 2 }),
        }.for_player(1);
        let Effect::ExileTopMayCast { player: 1, otherwise } = cast else { panic!("{cast:?}") };
        assert!(matches!(*otherwise, Effect::LoseLife { player: 1, .. }));
        assert!(matches!(
            Effect::ExileTopFaceDownLinked { player: 99, link_to: 7 }.for_player(1),
            Effect::ExileTopFaceDownLinked { player: 1, link_to: 7 }));
    }

    #[test]
    fn put_from_hand_attacking_uses_the_attacking_follow_up() {
        use crate::actions::ChoiceFollowUp;
        let mut s = GameState::new(2, 0);
        let _mine = put_creature(&mut s, 0, Zone::Hand(0), 2, 2);
        s.currently_resolving = Some(999);
        Effect::PutFromHandOntoBattlefieldTappedAttacking {
            player: 0,
            filter: ObjectFilter::creature(),
        }.execute(&mut s);
        assert!(s.pending_choice.is_some());
        assert!(matches!(s.pending_choice_follow_up,
            Some(ChoiceFollowUp::MoveToBattlefieldAttacking { controller: 0 })));
    }

    #[test]
    fn put_from_hand_is_silent_noop_with_no_matches() {
        let mut s = GameState::new(2, 0);
        let _instant = put_instant(&mut s, 0, Zone::Hand(0));
        s.currently_resolving = Some(999);
        Effect::PutFromHandOntoBattlefield {
            player: 0,
            filter: ObjectFilter::creature(),
            tapped: false,
        }.execute(&mut s);
        assert!(s.pending_choice.is_none());
    }

    fn put_creature_in_graveyard(
        s: &mut GameState, owner: PlayerId, p: i32, t: i32,
    ) -> ObjectId {
        put_creature(s, owner, Zone::Graveyard(owner), p, t)
    }

    #[test]
    fn return_from_graveyard_to_battlefield_moves_to_bf_and_emits_etb() {
        let mut s = GameState::new(2, 0);
        let c = put_creature_in_graveyard(&mut s, 0, 2, 2);
        Effect::ReturnFromGraveyardToBattlefield { target: c }.execute(&mut s);
        assert_eq!(s.zone_count(Zone::Battlefield), 1);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 0);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::EntersBattlefield { was_cast: false, .. })));
    }

    #[test]
    fn return_from_graveyard_to_battlefield_noop_when_not_in_graveyard() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::ReturnFromGraveyardToBattlefield { target: c }.execute(&mut s);
        // Already on battlefield — still there, no spurious events.
        assert_eq!(s.objects.get(c).unwrap().zone, Zone::Battlefield);
    }

    #[test]
    fn return_from_graveyard_to_hand_sends_to_owner_hand() {
        let mut s = GameState::new(2, 0);
        let _c = put_creature_in_graveyard(&mut s, 1, 2, 2);
        Effect::ReturnFromGraveyardToHand { target: _c }.execute(&mut s);
        assert_eq!(s.zone_count(Zone::Hand(1)), 1);
        assert_eq!(s.zone_count(Zone::Graveyard(1)), 0);
    }

    #[test]
    fn return_from_graveyard_to_hand_noop_when_not_in_graveyard() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::ReturnFromGraveyardToHand { target: c }.execute(&mut s);
        assert_eq!(s.objects.get(c).unwrap().zone, Zone::Battlefield);
    }

    #[test]
    fn exile_from_graveyard_moves_to_exile() {
        let mut s = GameState::new(2, 0);
        let _c = put_creature_in_graveyard(&mut s, 0, 2, 2);
        Effect::ExileFromGraveyard { target: _c }.execute(&mut s);
        assert_eq!(s.zone_count(Zone::Exile), 1);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 0);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::Exiled { from: Zone::Graveyard(0), .. })));
    }

    #[test]
    fn exile_from_graveyard_noop_when_not_in_graveyard() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::ExileFromGraveyard { target: c }.execute(&mut s);
        assert_eq!(s.objects.get(c).unwrap().zone, Zone::Battlefield);
    }

    /// Surveil now pushes an `OrderCards { Top | Graveyard }` choice
    /// and does NOT move cards until the agent answers.
    #[test]
    fn surveil_pushes_order_cards_choice_with_top_and_graveyard() {
        use crate::actions::{CardDestination, ChoiceKind};
        let mut s = GameState::new(2, 0);
        let ids = seed_library(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        Effect::Surveil { player: 0, count: 3 }.execute(&mut s);

        // Library unchanged until the choice resolves.
        assert_eq!(s.player(0).library_top_to_bottom, ids);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Surveil { player: 0, count: 3 })));

        let pc = s.pending_choice.as_ref()
            .expect("Surveil should push a pending choice");
        assert_eq!(pc.choosing_player, 0);
        match &pc.kind {
            ChoiceKind::OrderCards { cards, allowed } => {
                assert_eq!(cards, &ids[..3]);
                assert!(allowed.contains(&CardDestination::TopOfLibrary));
                assert!(allowed.contains(&CardDestination::Graveyard));
                assert!(!allowed.contains(&CardDestination::BottomOfLibrary),
                    "Surveil does not offer Bottom");
            }
            other => panic!("expected OrderCards, got {other:?}"),
        }
    }

    #[test]
    fn surveil_on_empty_library_emits_zero_and_skips_choice() {
        let mut s = GameState::new(2, 0);
        s.currently_resolving = Some(999);
        Effect::Surveil { player: 0, count: 2 }.execute(&mut s);
        assert!(s.pending_choice.is_none());
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Surveil { player: 0, count: 0 })));
    }

    // --- DigTopN (impulse / look-at-top) ------------------------------------

    /// Seed a library where the top `n_creatures` cards are creatures
    /// and the rest are plain (typeless) cards, for filter tests.
    fn seed_library_typed(s: &mut GameState, p: PlayerId, n_creatures: u32, n_other: u32)
        -> Vec<ObjectId>
    {
        let mut ids = Vec::new();
        for i in 0..(n_creatures + n_other) {
            let id = s.allocate_object_id();
            let mut chars = Characteristics::default();
            if i < n_creatures {
                chars.types = TypeLine::CREATURE.into();
            }
            let obj = GameObject::new(id, p, Zone::Library(p), 0, chars);
            s.objects.insert(obj);
            s.player_mut(p).library_top_to_bottom.push(id);
            ids.push(id);
        }
        ids
    }

    #[test]
    fn dig_top_n_pushes_pick_over_filter_matching_subset() {
        use crate::actions::{ChoiceKind, ChoiceFollowUp};
        use crate::targets::ObjectFilter;
        let mut s = GameState::new(2, 0);
        // Top 4: 2 creatures, 2 other.
        let ids = seed_library_typed(&mut s, 0, 2, 2);
        s.currently_resolving = Some(999);
        Effect::DigTopN {
            player: 0,
            count: 4,
            filter: Some(ObjectFilter { types: Some(TypeLine::CREATURE.into()),
                ..ObjectFilter::default() }),
            rest: DigRest::BottomRandom,
        }.execute(&mut s);

        let pc = s.pending_choice.as_ref().expect("dig pushes a pick");
        match &pc.kind {
            ChoiceKind::PickCards { candidates, min, max } => {
                assert_eq!(*min, 0, "the take is optional");
                assert_eq!(*max, 1);
                assert_eq!(candidates, &ids[..2],
                    "only the creature cards in the top 4 are takeable");
            }
            other => panic!("expected PickCards, got {other:?}"),
        }
        assert!(matches!(s.pending_choice_follow_up,
            Some(ChoiceFollowUp::DigTopFinish { player: 0, .. })));
    }

    #[test]
    fn dig_top_n_with_no_match_sweeps_all_to_rest_without_a_choice() {
        use crate::targets::ObjectFilter;
        let mut s = GameState::new(2, 0);
        // Top 3 are all non-creatures; filter wants a creature → no match.
        let ids = seed_library_typed(&mut s, 0, 0, 3);
        s.currently_resolving = Some(999);
        Effect::DigTopN {
            player: 0,
            count: 3,
            filter: Some(ObjectFilter { types: Some(TypeLine::CREATURE.into()),
                ..ObjectFilter::default() }),
            rest: DigRest::Graveyard,
        }.execute(&mut s);
        assert!(s.pending_choice.is_none(), "no takeable card → no choice");
        // All three looked-at cards swept to the graveyard (the zone
        // move re-ids them per CR 400.7, so count by zone, not old id).
        let _ = &ids;
        let in_gy = s.objects.iter()
            .filter(|o| matches!(o.zone, Zone::Graveyard(0))).count();
        assert_eq!(in_gy, 3, "all looked-at cards swept to the graveyard");
        assert!(s.player(0).library_top_to_bottom.is_empty());
    }

    /// Push a card with the given type line onto the TOP of `p`'s
    /// library (so the last pushed is deepest). Returns its id.
    fn push_lib_card(s: &mut GameState, p: PlayerId, type_mask: u16) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics { types: type_mask.into(), ..Default::default() };
        s.objects.insert(GameObject::new(id, p, Zone::Library(p), 0, chars));
        s.player_mut(p).library_top_to_bottom.push(id);
        id
    }

    #[test]
    fn reveal_until_takes_first_match_to_hand_and_sweeps_the_rest() {
        use crate::targets::ObjectFilter;
        let mut s = GameState::new(2, 0);
        // Library top→bottom: land, land, CREATURE, land.
        let l1 = push_lib_card(&mut s, 0, TypeLine::LAND);
        let l2 = push_lib_card(&mut s, 0, TypeLine::LAND);
        let crea = push_lib_card(&mut s, 0, TypeLine::CREATURE);
        let _deep = push_lib_card(&mut s, 0, TypeLine::LAND);
        s.currently_resolving = Some(999);

        Effect::RevealUntil {
            player: 0,
            filter: ObjectFilter { types: Some(TypeLine::CREATURE.into()),
                ..ObjectFilter::default() },
            found_dest: RevealDest::Hand,
            rest: DigRest::Graveyard,
            max_reveal: None,
        }.execute(&mut s);

        // The creature is now in hand (count by zone — move re-ids).
        assert_eq!(s.objects.iter().filter(|o| matches!(o.zone, Zone::Hand(0))).count(), 1);
        assert!(s.objects.iter().any(|o| matches!(o.zone, Zone::Hand(0)) && o.is_creature()));
        // The two lands revealed before it went to the graveyard.
        assert_eq!(s.objects.iter().filter(|o| matches!(o.zone, Zone::Graveyard(0))).count(), 2);
        // The land below the creature was never revealed — still in library.
        assert_eq!(s.player(0).library_top_to_bottom.len(), 1);
        let _ = (l1, l2, crea);
    }

    #[test]
    fn reveal_until_no_match_sweeps_everything() {
        use crate::targets::ObjectFilter;
        let mut s = GameState::new(2, 0);
        push_lib_card(&mut s, 0, TypeLine::LAND);
        push_lib_card(&mut s, 0, TypeLine::LAND);
        s.currently_resolving = Some(999);

        Effect::RevealUntil {
            player: 0,
            filter: ObjectFilter { types: Some(TypeLine::CREATURE.into()),
                ..ObjectFilter::default() },
            found_dest: RevealDest::Hand,
            rest: DigRest::Graveyard,
            max_reveal: None,
        }.execute(&mut s);

        assert_eq!(s.objects.iter().filter(|o| matches!(o.zone, Zone::Hand(0))).count(), 0,
            "no match → nothing to hand");
        assert_eq!(s.objects.iter().filter(|o| matches!(o.zone, Zone::Graveyard(0))).count(), 2,
            "whole revealed library swept to the graveyard");
    }

    #[test]
    fn reveal_until_puts_match_onto_battlefield() {
        use crate::targets::ObjectFilter;
        let mut s = GameState::new(2, 0);
        push_lib_card(&mut s, 0, TypeLine::LAND);
        push_lib_card(&mut s, 0, TypeLine::CREATURE);
        s.currently_resolving = Some(999);

        Effect::RevealUntil {
            player: 0,
            filter: ObjectFilter { types: Some(TypeLine::CREATURE.into()),
                ..ObjectFilter::default() },
            found_dest: RevealDest::Battlefield,
            rest: DigRest::BottomRandom,
            max_reveal: None,
        }.execute(&mut s);

        let bf: Vec<_> = s.objects.iter()
            .filter(|o| o.zone.is_battlefield() && o.is_creature()).collect();
        assert_eq!(bf.len(), 1, "the found creature enters the battlefield");
        assert_eq!(bf[0].controller, 0);
    }

    #[test]
    fn reveal_until_respects_max_reveal_cap() {
        use crate::targets::ObjectFilter;
        let mut s = GameState::new(2, 0);
        // Creature is the 3rd card, but max_reveal = 2 stops short of it.
        push_lib_card(&mut s, 0, TypeLine::LAND);
        push_lib_card(&mut s, 0, TypeLine::LAND);
        push_lib_card(&mut s, 0, TypeLine::CREATURE);
        s.currently_resolving = Some(999);

        Effect::RevealUntil {
            player: 0,
            filter: ObjectFilter { types: Some(TypeLine::CREATURE.into()),
                ..ObjectFilter::default() },
            found_dest: RevealDest::Hand,
            rest: DigRest::Graveyard,
            max_reveal: Some(2),
        }.execute(&mut s);

        assert_eq!(s.objects.iter().filter(|o| matches!(o.zone, Zone::Hand(0))).count(), 0,
            "the creature is below the reveal cap → not found");
        assert_eq!(s.objects.iter().filter(|o| matches!(o.zone, Zone::Graveyard(0))).count(), 2,
            "the 2 revealed lands are swept; the creature stays in library");
        assert_eq!(s.player(0).library_top_to_bottom.len(), 1);
    }

    #[test]
    fn apply_dig_rest_bottom_random_keeps_cards_in_library_at_the_bottom() {
        let mut s = GameState::new(2, 0);
        let ids = seed_library(&mut s, 0, 5);
        // Sweep the top 2 to the bottom; cards 2..5 stay on top, 0..2 move down.
        apply_dig_rest(&mut s, 0, &ids[..2], DigRest::BottomRandom);
        let lib = &s.player(0).library_top_to_bottom;
        assert_eq!(lib.len(), 5, "no cards left the library");
        assert_eq!(&lib[..3], &ids[2..5], "the untouched cards stay on top");
        // The two swept cards are now the bottom two (order is seeded-random).
        let bottom: crate::collections::HashSet<_> = lib[3..].iter().copied().collect();
        assert_eq!(bottom, ids[..2].iter().copied().collect());
    }

    // --- counters -----------------------------------------------------------

    #[test]
    fn add_and_remove_counters() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::AddCounters {
            target: c, kind: CounterKind::PlusOnePlusOne, count: 3,
        }.execute(&mut s);
        assert_eq!(s.objects.get(c).unwrap()
            .count_counters(CounterKind::PlusOnePlusOne), 3);
        Effect::RemoveCounters {
            target: c, kind: CounterKind::PlusOnePlusOne, count: 2,
        }.execute(&mut s);
        assert_eq!(s.objects.get(c).unwrap()
            .count_counters(CounterKind::PlusOnePlusOne), 1);
    }

    #[test]
    fn add_counters_zero_emits_no_event() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::AddCounters {
            target: c, kind: CounterKind::PlusOnePlusOne, count: 0,
        }.execute(&mut s);
        assert!(!s.event_log.iter().any(|e|
            matches!(e, GameEvent::CounterAdded { .. })));
    }

    // --- proliferate / MoveCounter ----------------------------------------

    #[test]
    fn proliferate_adds_one_of_each_existing_kind_to_permanents() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(c).unwrap()
            .add_counters(CounterKind::PlusOnePlusOne, 2);
        s.objects.get_mut(c).unwrap()
            .add_counters(CounterKind::Loyalty, 1);
        // Another permanent with no counters — left alone.
        let untouched = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);

        Effect::Proliferate.execute(&mut s);

        assert_eq!(s.objects.get(c).unwrap()
            .count_counters(CounterKind::PlusOnePlusOne), 3);
        assert_eq!(s.objects.get(c).unwrap()
            .count_counters(CounterKind::Loyalty), 2);
        assert!(s.objects.get(untouched).unwrap().counters.is_empty());
    }

    #[test]
    fn proliferate_bumps_player_poison_energy_experience() {
        let mut s = GameState::new(2, 0);
        s.player_mut(0).poison_counters = 3;
        s.player_mut(0).energy = 2;
        s.player_mut(1).experience = 1;

        Effect::Proliferate.execute(&mut s);

        assert_eq!(s.player(0).poison_counters, 4);
        assert_eq!(s.player(0).energy, 3);
        assert_eq!(s.player(1).experience, 2);
    }

    #[test]
    fn proliferate_ignores_players_with_no_counters() {
        let mut s = GameState::new(2, 0);
        // Both players start at 0 poison/energy/experience.
        Effect::Proliferate.execute(&mut s);
        assert_eq!(s.player(0).poison_counters, 0);
        assert_eq!(s.player(0).energy, 0);
    }

    #[test]
    fn move_counter_transfers_counters() {
        let mut s = GameState::new(2, 0);
        let from = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let to = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(from).unwrap()
            .add_counters(CounterKind::PlusOnePlusOne, 3);

        Effect::MoveCounter {
            from, to, kind: CounterKind::PlusOnePlusOne, count: 2,
        }.execute(&mut s);

        assert_eq!(s.objects.get(from).unwrap()
            .count_counters(CounterKind::PlusOnePlusOne), 1);
        assert_eq!(s.objects.get(to).unwrap()
            .count_counters(CounterKind::PlusOnePlusOne), 2);
    }

    #[test]
    fn move_counter_clamps_to_available() {
        let mut s = GameState::new(2, 0);
        let from = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let to = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(from).unwrap()
            .add_counters(CounterKind::Charge, 1);
        // Asked for 5, only 1 available.
        Effect::MoveCounter {
            from, to, kind: CounterKind::Charge, count: 5,
        }.execute(&mut s);
        assert_eq!(s.objects.get(from).unwrap()
            .count_counters(CounterKind::Charge), 0);
        assert_eq!(s.objects.get(to).unwrap()
            .count_counters(CounterKind::Charge), 1);
    }

    #[test]
    fn move_counter_no_event_when_none_to_move() {
        let mut s = GameState::new(2, 0);
        let from = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let to = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        // No counters on `from`.
        Effect::MoveCounter {
            from, to, kind: CounterKind::Charge, count: 2,
        }.execute(&mut s);
        assert!(!s.event_log.iter().any(|e|
            matches!(e, GameEvent::CounterAdded { .. })));
    }

    // --- tokens -------------------------------------------------------------

    #[test]
    fn create_token_populates_battlefield() {
        let mut s = GameState::new(2, 0);
        let def = TokenDefinition {
            name: 0,
            colors: ColorSet::white(),
            types: TypeLine::CREATURE.into(),
            subtypes: SubtypeSet::new(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![],
            abilities: vec![],
        };
        Effect::CreateToken { controller: 0, token: def }.execute(&mut s);
        let tokens: Vec<_> = s.objects.iter()
            .filter(|o| o.zone.is_battlefield()).collect();
        assert_eq!(tokens.len(), 1);
        assert!(tokens[0].status.summoning_sick);
    }

    #[test]
    fn token_triggered_abilities_attach_to_minted_object() {
        // A token that "when it enters/dies/attacks, …" — its printed
        // triggered ability must land on the minted object's
        // granted_triggered_abilities (tokens have no registry def), with
        // the id remapped into the granted range so collection/resolution
        // route to the def's effect fn. (Firing is the shared granted-
        // trigger path the emblem tests + harness already exercise.)
        fn draw_one(_s: &GameState, trig: &crate::triggers::PendingTrigger,
                    _r: &crate::registry::CardRegistry) -> Vec<Effect> {
            vec![Effect::DrawCards { player: trig.controller, count: 1 }]
        }
        let mut s = GameState::new(2, 0);
        let def = TokenDefinition {
            name: 0,
            colors: ColorSet::white(),
            types: TypeLine::CREATURE.into(),
            subtypes: SubtypeSet::new(),
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            keywords: vec![],
            abilities: vec![crate::triggers::TriggeredAbilityDef {
                id: 1,
                trigger_condition: crate::triggers::TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: draw_one,
                trigger_zones: vec![Zone::Battlefield],
                frequency: crate::triggers::TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }],
        };
        Effect::CreateToken { controller: 0, token: def }.execute(&mut s);
        let tok = s.objects.iter().find(|o| o.is_token).expect("token minted");
        assert_eq!(tok.granted_triggered_abilities.len(), 1,
            "the token's printed triggered ability is attached (was silently dropped before)");
        let g = &tok.granted_triggered_abilities[0];
        assert!(g.def.id >= crate::triggers::GRANTED_TRIGGER_ID_BASE,
            "id remapped into the granted range for non-registry dispatch");
        assert_eq!(g.def.trigger_zones, vec![Zone::Battlefield],
            "the ability keeps its battlefield scope (not Command like an emblem)");
        assert_eq!(g.duration, crate::layers::Duration::WhileSourceOnBattlefield);
    }

    // --- commodity tokens (Treasure / Clue / Food / Powerstone / Incubator) -

    fn commodity_minted_objects(s: &GameState) -> Vec<&GameObject> {
        s.objects.iter().filter(|o| o.zone.is_battlefield()).collect()
    }

    #[test]
    fn create_commodity_clue_mints_token_with_draw_activation() {
        let mut s = GameState::new(2, 0);
        Effect::CreateCommodityToken {
            controller: 0, kind: CommodityToken::Clue, count: 1,
        }.execute(&mut s);
        let tokens = commodity_minted_objects(&s);
        assert_eq!(tokens.len(), 1, "one Clue token minted");
        let clue = tokens[0];
        assert!(clue.is_token, "minted object is flagged as a token");
        assert!(clue.characteristics.types.is_artifact(),
            "Clue is an artifact");
        assert_eq!(clue.intrinsic_activated_abilities.len(), 1,
            "Clue carries one intrinsic activated ability");
        let a = &clue.intrinsic_activated_abilities[0];
        assert!(a.cost.sacrifice, "Clue's cost includes sacrifice-self");
        assert!(a.cost.mana_cost.mana_value() == 2,
            "Clue's mana cost is {{2}}");
        assert!(!a.is_mana_ability, "drawing isn't a mana ability");
    }

    #[test]
    fn create_commodity_blood_and_map_mint_with_activations() {
        let mut s = GameState::new(2, 0);
        Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Blood, count: 1 }
            .execute(&mut s);
        let blood = commodity_minted_objects(&s)[0];
        assert!(blood.is_token && blood.characteristics.types.is_artifact());
        let a = &blood.intrinsic_activated_abilities[0];
        assert!(a.cost.sacrifice && a.cost.tap, "Blood: tap + sac");
        assert!(a.cost.discard_other.is_some(), "Blood: discard a card cost");

        let mut s2 = GameState::new(2, 0);
        Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Map, count: 1 }
            .execute(&mut s2);
        let map = commodity_minted_objects(&s2)[0];
        let a = &map.intrinsic_activated_abilities[0];
        assert!(a.cost.sacrifice && a.cost.tap);
        assert_eq!(a.target_requirements.len(), 1, "Map targets a creature you control");
        assert!(!a.is_instant_speed, "Map is sorcery-speed");
    }

    #[test]
    fn gain_energy_adds_to_pool() {
        let mut s = GameState::new(2, 0);
        Effect::GainEnergy { player: 0, amount: 3 }.execute(&mut s);
        assert_eq!(s.player(0).energy, 3);
        Effect::GainEnergy { player: 0, amount: 2 }.execute(&mut s);
        assert_eq!(s.player(0).energy, 5);
        Effect::GainEnergy { player: 99, amount: 1 }.execute(&mut s); // invalid → no panic
    }

    #[test]
    fn create_commodity_food_mints_with_life_gain_activation() {
        let mut s = GameState::new(2, 0);
        Effect::CreateCommodityToken {
            controller: 0, kind: CommodityToken::Food, count: 1,
        }.execute(&mut s);
        let food = commodity_minted_objects(&s)[0];
        let a = &food.intrinsic_activated_abilities[0];
        assert!(a.cost.tap && a.cost.sacrifice
                && a.cost.mana_cost.mana_value() == 2,
            "Food's cost is {{2}}, {{T}}, Sac");
    }

    #[test]
    fn create_commodity_treasure_mints_as_mana_ability() {
        let mut s = GameState::new(2, 0);
        Effect::CreateCommodityToken {
            controller: 0, kind: CommodityToken::Treasure, count: 1,
        }.execute(&mut s);
        let treasure = commodity_minted_objects(&s)[0];
        let a = &treasure.intrinsic_activated_abilities[0];
        assert!(a.is_mana_ability,
            "Treasure's add-mana activation is a mana ability (skips stack)");
        assert!(a.cost.tap && a.cost.sacrifice,
            "Treasure's cost is {{T}}, Sac");
    }

    #[test]
    fn create_commodity_powerstone_mints_as_mana_ability_no_sacrifice() {
        let mut s = GameState::new(2, 0);
        Effect::CreateCommodityToken {
            controller: 0, kind: CommodityToken::Powerstone, count: 1,
        }.execute(&mut s);
        let ps = commodity_minted_objects(&s)[0];
        let a = &ps.intrinsic_activated_abilities[0];
        assert!(a.is_mana_ability, "Powerstone's tap-for-mana is a mana ability");
        assert!(a.cost.tap && !a.cost.sacrifice,
            "Powerstone's cost is just {{T}} — no sacrifice");
    }

    #[test]
    fn create_commodity_incubator_mints_inert_token() {
        // Incubator's {2}: Transform activation is engine debt;
        // for now the mint just produces a bare token.
        let mut s = GameState::new(2, 0);
        Effect::CreateCommodityToken {
            controller: 0, kind: CommodityToken::Incubator, count: 1,
        }.execute(&mut s);
        let inc = commodity_minted_objects(&s)[0];
        assert!(inc.intrinsic_activated_abilities.is_empty(),
            "Incubator activations are deferred until transform lands");
    }

    #[test]
    fn create_commodity_count_mints_multiple() {
        let mut s = GameState::new(2, 0);
        Effect::CreateCommodityToken {
            controller: 0, kind: CommodityToken::Treasure, count: 3,
        }.execute(&mut s);
        assert_eq!(commodity_minted_objects(&s).len(), 3,
            "count: N produces N tokens");
    }

    // --- tap / untap / transform / control ---------------------------------

    #[test]
    fn tap_and_untap_emit_events() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::Tap { target: c }.execute(&mut s);
        assert!(s.objects.get(c).unwrap().is_tapped());
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Tapped { object_id } if *object_id == c)));

        Effect::Untap { target: c }.execute(&mut s);
        assert!(!s.objects.get(c).unwrap().is_tapped());
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Untapped { object_id } if *object_id == c)));
    }

    #[test]
    fn tap_already_tapped_emits_nothing() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(c).unwrap().tap();
        let before = s.event_log.len();
        Effect::Tap { target: c }.execute(&mut s);
        assert_eq!(s.event_log.len(), before);
    }

    #[test]
    fn change_control_flips_controller() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::ChangeControl {
            target: c, new_controller: 1,
        }.execute(&mut s);
        assert_eq!(s.objects.get(c).unwrap().controller, 1);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::ControlChanged { old: 0, new_ctrl: 1, .. })));
    }

    #[test]
    fn change_control_eot_flips_and_registers_revert() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let before = s.delayed_triggers.len();
        Effect::ChangeControlEot {
            target: c, new_controller: 1,
        }.execute(&mut s);
        // Controller flipped now.
        assert_eq!(s.objects.get(c).unwrap().controller, 1);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::ControlChanged { old: 0, new_ctrl: 1, .. })));
        // A delayed trigger was scheduled to end it.
        assert_eq!(s.delayed_triggers.len(), before + 1);
        // Fire the next end step; the effect ends and control goes back.
        let fired = s.take_matching_delayed_triggers(
            &GameEvent::StepBegins { step: crate::turn::Step::End },
            &crate::registry::CardRegistry::new());
        assert_eq!(fired.len(), 1);
        let revert_effects = (fired[0].trigger_event.clone(), &fired[0]);
        let effects = end_control_given(&s, fired.first().unwrap(), &crate::registry::CardRegistry::new());
        let _ = revert_effects;
        for e in &effects { e.execute(&mut s); }
        assert_eq!(s.objects.get(c).unwrap().controller, 0,
            "revert returned creature to original controller");
    }

    #[test]
    fn change_control_eot_of_ones_own_changes_nothing_and_ends_alike() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let before = s.delayed_triggers.len();
        Effect::ChangeControlEot {
            target: c, new_controller: 0,
        }.execute(&mut s);
        assert_eq!(s.objects.get(c).unwrap().controller, 0);
        assert!(!s.event_log.iter().any(|e| matches!(e, GameEvent::ControlChanged { .. })));
        // It ends when every other control for the turn does.
        assert_eq!(s.delayed_triggers.len(), before + 1);
    }

    #[test]
    fn flip_coin_runs_the_branch_matching_the_emitted_result() {
        // Win branch gains 5 life, lose branch loses 3. Whichever ran
        // must agree with the CoinFlipped event — proves the branch
        // dispatch keys off the actual flip.
        let mut s = GameState::new(2, 0);
        let before = s.player(0).life;
        Effect::FlipCoin {
            player: 0,
            win: Box::new(Effect::GainLife { player: 0, amount: 5 }),
            lose: Some(Box::new(Effect::LoseLife { player: 0, amount: 3 })),
        }.execute(&mut s);

        let won = s.event_log.iter().rev().find_map(|e| match e {
            GameEvent::CoinFlipped { player: 0, won } => Some(*won),
            _ => None,
        }).expect("a CoinFlipped event is emitted");
        if won {
            assert_eq!(s.player(0).life, before + 5, "win branch ran");
        } else {
            assert_eq!(s.player(0).life, before - 3, "lose branch ran");
        }
    }

    #[test]
    fn flip_coin_advances_rng_so_repeated_flips_can_differ() {
        // Over several flips with an advancing seed we must see both
        // outcomes (not a stuck constant) — guards against a fixed seed.
        let mut s = GameState::new(2, 0);
        let mut results = Vec::new();
        for _ in 0..12 {
            Effect::FlipCoin {
                player: 0,
                win: Box::new(Effect::Sequence(vec![])),
                lose: None,
            }.execute(&mut s);
            if let Some(GameEvent::CoinFlipped { won, .. }) = s.event_log.last() {
                results.push(*won);
            }
        }
        assert!(results.iter().any(|&w| w), "saw at least one win");
        assert!(results.iter().any(|&w| !w), "saw at least one loss");
    }

    #[test]
    fn roll_die_fires_the_outcome_bucket_containing_the_result() {
        // AFR-style d20 table: 1–9 gain 1, 10–19 gain 2, 20 gain 3.
        // Whichever bucket ran must contain the emitted result — proves
        // the range dispatch keys off the actual roll.
        let outcomes = vec![
            RollOutcome { min: 1, max: 9,
                effect: Box::new(Effect::GainLife { player: 0, amount: 1 }) },
            RollOutcome { min: 10, max: 19,
                effect: Box::new(Effect::GainLife { player: 0, amount: 2 }) },
            RollOutcome { min: 20, max: 20,
                effect: Box::new(Effect::GainLife { player: 0, amount: 3 }) },
        ];
        for seed in 0..30u64 {
            let mut s = GameState::new(2, seed);
            let before = s.player(0).life;
            Effect::RollDie { player: 0, sides: 20, outcomes: outcomes.clone() }
                .execute(&mut s);
            let result = s.event_log.iter().rev().find_map(|e| match e {
                GameEvent::DieRolled { result, sides: 20, player: 0 } => Some(*result),
                _ => None,
            }).expect("a DieRolled event is emitted");
            assert!((1..=20).contains(&result), "d20 result in range: {result}");
            let gained = (s.player(0).life - before) as u32;
            let expected = match result { 1..=9 => 1, 10..=19 => 2, 20 => 3, _ => 0 };
            assert_eq!(gained, expected,
                "result {result} fired the bucket gaining {expected}");
        }
    }

    #[test]
    fn roll_die_advances_rng_and_covers_the_face_range() {
        // Over many rolls with an advancing seed we see more than one
        // distinct face (not a stuck constant) and never out of range.
        let mut s = GameState::new(2, 0);
        let mut seen = crate::collections::HashSet::default();
        for _ in 0..40 {
            Effect::RollDie { player: 0, sides: 6, outcomes: vec![] }.execute(&mut s);
            if let Some(GameEvent::DieRolled { result, .. }) = s.event_log.last() {
                assert!((1..=6).contains(result));
                seen.insert(*result);
            }
        }
        assert!(seen.len() > 1, "RNG advances → varied d6 faces, got {seen:?}");
    }

    #[test]
    fn roll_die_zero_sides_is_a_noop() {
        let mut s = GameState::new(2, 0);
        let before = s.player(0).life;
        Effect::RollDie {
            player: 0, sides: 0,
            outcomes: vec![RollOutcome { min: 0, max: 0,
                effect: Box::new(Effect::GainLife { player: 0, amount: 9 }) }],
        }.execute(&mut s);
        assert_eq!(s.player(0).life, before, "no roll, no effect");
        assert!(!s.event_log.iter().any(|e| matches!(e, GameEvent::DieRolled { .. })),
            "0-sided die emits no DieRolled event");
    }

    #[test]
    fn transform_toggles_status() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        assert!(!s.objects.get(c).unwrap().status.transformed);
        Effect::Transform { target: c }.execute(&mut s);
        assert!(s.objects.get(c).unwrap().status.transformed);
        Effect::Transform { target: c }.execute(&mut s);
        assert!(!s.objects.get(c).unwrap().status.transformed);
    }

    #[test]
    fn transform_swaps_to_back_face_and_restores() {
        // CR 712 — a transforming DFC: 2/2 front, 5/5 back. The back
        // sheet is seeded into back_face_characteristics (as new_game
        // does from AlternateFace::Transform).
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let mut back = creature_chars(5, 5);
        back.keywords.push(KeywordAbility::Trample);
        s.objects.get_mut(c).unwrap().back_face_characteristics = Some(back);

        // front -> back
        Effect::Transform { target: c }.execute(&mut s);
        let o = s.objects.get(c).unwrap();
        assert_eq!(o.visible_face, 1);
        assert!(o.status.transformed);
        assert_eq!(o.characteristics.power, Some(PtValue::Fixed(5)));
        assert!(o.characteristics.keywords.contains(&KeywordAbility::Trample));
        assert!(o.default_face_characteristics.is_some()); // front snapshot saved

        // back -> front restores the original sheet
        Effect::Transform { target: c }.execute(&mut s);
        let o = s.objects.get(c).unwrap();
        assert_eq!(o.visible_face, 0);
        assert!(!o.status.transformed);
        assert_eq!(o.characteristics.power, Some(PtValue::Fixed(2)));
        assert!(!o.characteristics.keywords.contains(&KeywordAbility::Trample));
    }

    #[test]
    fn transform_into_planeswalker_seeds_loyalty() {
        // CR 113.3c — transforming into a planeswalker enters with
        // loyalty equal to the back face's printed value.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let back = Characteristics {
            types: TypeLine::PLANESWALKER.into(),
            loyalty: Some(3),
            ..Default::default()
        };
        s.objects.get_mut(c).unwrap().back_face_characteristics = Some(back);

        assert_eq!(s.objects.get(c).unwrap().count_counters(CounterKind::Loyalty), 0);
        Effect::Transform { target: c }.execute(&mut s);
        let o = s.objects.get(c).unwrap();
        assert!(o.is_planeswalker());
        assert_eq!(o.count_counters(CounterKind::Loyalty), 3);
    }

    // --- mana / phases ------------------------------------------------------

    #[test]
    fn add_mana_puts_units_in_pool() {
        let mut s = GameState::new(2, 0);
        let mana = vec![
            ManaUnit::plain(ManaColor::Red, 0),
            ManaUnit::plain(ManaColor::Red, 0),
        ];
        Effect::AddMana { player: 0, mana }.execute(&mut s);
        assert_eq!(s.player(0).mana_pool.len(), 2);
    }

    #[test]
    fn extra_turn_queues() {
        let mut s = GameState::new(2, 0);
        Effect::ExtraTurn { player: 1 }.execute(&mut s);
        assert_eq!(s.turn.extra_turns.len(), 1);
        assert_eq!(s.turn.extra_turns.front(), Some(&1));
    }

    #[test]
    fn additional_combat_phase_bumps_counter() {
        let mut s = GameState::new(2, 0);
        assert_eq!(s.turn.extra_combats, 0);
        Effect::AdditionalCombatPhase.execute(&mut s);
        assert_eq!(s.turn.extra_combats, 1);
    }

    // --- fight --------------------------------------------------------------

    #[test]
    fn fight_has_both_creatures_mark_damage() {
        let mut s = GameState::new(2, 0);
        let a = put_creature(&mut s, 0, Zone::Battlefield, 3, 3);
        let b = put_creature(&mut s, 1, Zone::Battlefield, 2, 4);
        Effect::Fight { a, b }.execute(&mut s);
        assert_eq!(s.objects.get(a).unwrap().damage_marked, 2);
        assert_eq!(s.objects.get(b).unwrap().damage_marked, 3);
    }

    // --- composites ---------------------------------------------------------

    #[test]
    fn sequence_runs_in_order() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let seq = Effect::Sequence(vec![
            Effect::AddCounters { target: c, kind: CounterKind::PlusOnePlusOne, count: 2 },
            Effect::Tap { target: c },
            Effect::GainLife { player: 0, amount: 3 },
        ]);
        seq.execute(&mut s);
        let obj = s.objects.get(c).unwrap();
        assert_eq!(obj.count_counters(CounterKind::PlusOnePlusOne), 2);
        assert!(obj.is_tapped());
        assert_eq!(s.player(0).life, 23);
    }

    #[test]
    fn conditional_executes_then_when_true() {
        let mut s = GameState::new(2, 0);
        let cond = Condition::LifeAtOrAbove(0, 20);
        let effect = Effect::Conditional {
            condition: cond,
            then: Box::new(Effect::GainLife { player: 0, amount: 5 }),
            otherwise: None,
        };
        effect.execute(&mut s);
        assert_eq!(s.player(0).life, 25);
    }

    #[test]
    fn conditional_executes_otherwise_when_false() {
        let mut s = GameState::new(2, 0);
        let cond = Condition::LifeAtOrBelow(0, 5);
        let effect = Effect::Conditional {
            condition: cond,
            then: Box::new(Effect::GainLife { player: 0, amount: 5 }),
            otherwise: Some(Box::new(Effect::LoseLife { player: 0, amount: 3 })),
        };
        effect.execute(&mut s);
        assert_eq!(s.player(0).life, 17);
    }

    #[test]
    fn for_each_iterates() {
        // ForEach executes the boxed effect once per target id; the
        // inner effect is assumed pre-specialized. Verify iteration
        // count via side-effect (stacking life gains).
        let mut s = GameState::new(2, 0);
        let effect = Effect::ForEach {
            targets: vec![0, 1, 2], // any ids — iteration is count-driven
            effect: Box::new(Effect::GainLife { player: 0, amount: 1 }),
        };
        effect.execute(&mut s);
        assert_eq!(s.player(0).life, 23);
    }

    #[test]
    fn for_each_substitutes_id_into_per_target_inner_effect() {
        // The canonical idiom: inner effect carries the NULL_OBJECT_ID
        // placeholder; ForEach must stamp each id in so EVERY listed
        // object is affected (regression guard for the "counters on
        // nothing N times" bug — Ridgescale Tusker & ~294 others).
        let mut s = GameState::new(2, 0);
        let a = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let b = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::ForEach {
            targets: vec![a, b],
            effect: Box::new(Effect::AddCounters {
                target: crate::objects::NULL_OBJECT_ID,
                kind: CounterKind::PlusOnePlusOne,
                count: 1,
            }),
        }.execute(&mut s);
        assert_eq!(s.objects.get(a).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);
        assert_eq!(s.objects.get(b).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);
    }

    // --- Condition evaluation ----------------------------------------------

    #[test]
    fn condition_life_checks() {
        let mut s = GameState::new(2, 0);
        assert!(Condition::LifeAtOrAbove(0, 20).evaluate(&s));
        assert!(!Condition::LifeAtOrAbove(0, 21).evaluate(&s));
        s.player_mut(0).life = 5;
        assert!(Condition::LifeAtOrBelow(0, 5).evaluate(&s));
        assert!(!Condition::LifeAtOrBelow(0, 4).evaluate(&s));
    }

    #[test]
    fn condition_is_your_turn() {
        let s = GameState::new(2, 0);
        assert!(Condition::IsYourTurn(0).evaluate(&s));
        assert!(!Condition::IsYourTurn(1).evaluate(&s));
    }

    #[test]
    fn condition_custom_fn_pointer_evaluates() {
        fn has_many_players(s: &GameState) -> bool { s.num_players() > 1 }
        let s = GameState::new(3, 0);
        assert!(Condition::Custom(has_many_players).evaluate(&s));
    }

    #[test]
    fn condition_control_permanent_matching_finds_matches() {
        let mut s = GameState::new(2, 0);
        put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let cond = Condition::ControlPermanentMatching(ObjectFilter::creature());
        assert!(cond.evaluate(&s));
        let cond = Condition::ControlPermanentMatching(
            ObjectFilter::new().with_types(TypeLine::PLANESWALKER.into()));
        assert!(!cond.evaluate(&s));
    }

    #[test]
    fn condition_cards_in_hand() {
        let mut s = GameState::new(2, 0);
        let cond = Condition::CardsInHand(0, CmcCondition::Eq(0));
        assert!(cond.evaluate(&s));
        put_instant(&mut s, 0, Zone::Hand(0));
        let cond = Condition::CardsInHand(0, CmcCondition::Ge(1));
        assert!(cond.evaluate(&s));
    }

    // --- Counter (stack interaction) ---------------------------------------

    // --- Protection / Attach ----------------------------------------------

    #[test]
    fn protection_multicolored_monocolored_match_by_color_count() {
        let chars = |cs: ColorSet| Characteristics { colors: cs, ..Default::default() };
        let mono = chars(ColorSet::red());
        let multi = chars(ColorSet::red() | ColorSet::white());
        let colorless = chars(ColorSet::new());
        assert!(ProtectionQuality::Multicolored.matches_source(&multi));
        assert!(!ProtectionQuality::Multicolored.matches_source(&mono));
        assert!(!ProtectionQuality::Multicolored.matches_source(&colorless));
        assert!(ProtectionQuality::Monocolored.matches_source(&mono));
        assert!(!ProtectionQuality::Monocolored.matches_source(&multi));
        assert!(!ProtectionQuality::Monocolored.matches_source(&colorless));
    }

    #[test]
    fn protection_from_red_prevents_damage_from_red_source() {
        let mut s = GameState::new(2, 0);
        let defender = put_creature(&mut s, 0, Zone::Battlefield, 3, 3);
        s.objects.get_mut(defender).unwrap().characteristics.keywords
            .push(KeywordAbility::Protection(ProtectionQuality::Color(Color::Red)));
        // Red source in the arena — its color matters.
        let src = s.allocate_object_id();
        let red_chars = Characteristics {
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(src, 1, Zone::Stack, 1, red_chars));

        s.deal_damage(src, DamageTarget::Object(defender), 3, false);
        assert_eq!(s.objects.get(defender).unwrap().damage_marked, 0);
    }

    #[test]
    fn protection_from_red_allows_damage_from_non_red_source() {
        let mut s = GameState::new(2, 0);
        let defender = put_creature(&mut s, 0, Zone::Battlefield, 3, 3);
        s.objects.get_mut(defender).unwrap().characteristics.keywords
            .push(KeywordAbility::Protection(ProtectionQuality::Color(Color::Red)));
        let src = s.allocate_object_id();
        let blue_chars = Characteristics {
            colors: ColorSet::blue(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(src, 1, Zone::Stack, 1, blue_chars));

        s.deal_damage(src, DamageTarget::Object(defender), 2, false);
        assert_eq!(s.objects.get(defender).unwrap().damage_marked, 2);
    }

    #[test]
    fn attach_wires_attached_to_and_attachments() {
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let aura = s.allocate_object_id();
        let aura_chars = Characteristics {
            types: TypeLine::new().with(TypeLine::ENCHANTMENT),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(
            aura, 0, Zone::Battlefield, 1, aura_chars));

        Effect::Attach {
            equipment_or_aura: aura, target: creature,
        }.execute(&mut s);

        assert_eq!(s.objects.get(aura).unwrap().attached_to, Some(creature));
        assert_eq!(s.objects.get(creature).unwrap().attachments, vec![aura]);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::AttachedTo { equipment_or_aura, target }
                if *equipment_or_aura == aura && *target == creature)));
    }

    #[test]
    fn attach_moves_from_prior_target() {
        let mut s = GameState::new(2, 0);
        let first = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let second = put_creature(&mut s, 0, Zone::Battlefield, 3, 3);
        let aura = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            aura, 0, Zone::Battlefield, 1, Characteristics {
                types: TypeLine::new().with(TypeLine::ENCHANTMENT),
                ..Default::default()
            }));

        Effect::Attach { equipment_or_aura: aura, target: first }.execute(&mut s);
        Effect::Attach { equipment_or_aura: aura, target: second }.execute(&mut s);

        assert_eq!(s.objects.get(aura).unwrap().attached_to, Some(second));
        assert!(s.objects.get(first).unwrap().attachments.is_empty());
        assert_eq!(s.objects.get(second).unwrap().attachments, vec![aura]);
    }

    #[test]
    fn attach_blocked_when_target_has_protection_from_source() {
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(creature).unwrap().characteristics.keywords
            .push(KeywordAbility::Protection(ProtectionQuality::Color(Color::Red)));
        let red_aura = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            red_aura, 0, Zone::Battlefield, 1, Characteristics {
                colors: ColorSet::red(),
                types: TypeLine::new().with(TypeLine::ENCHANTMENT),
                ..Default::default()
            }));

        Effect::Attach { equipment_or_aura: red_aura, target: creature }
            .execute(&mut s);
        assert!(s.objects.get(red_aura).unwrap().attached_to.is_none());
    }

    #[test]
    fn play_extra_land_bumps_land_plays() {
        let mut s = GameState::new(2, 0);
        assert_eq!(s.player(0).land_plays_remaining, 1);
        Effect::PlayExtraLand { player: 0, amount: 2 }.execute(&mut s);
        assert_eq!(s.player(0).land_plays_remaining, 3);
        assert_eq!(s.player(0).land_plays_per_turn, 3);
    }

    #[test]
    fn planeswalker_animates_into_a_creature_keeping_planeswalker() {
        // Gideon-class "becomes an N/N creature; it's still a
        // planeswalker": AddType(CREATURE) + SetBasePT on self compose
        // through the layers — the object is BOTH a creature and a
        // planeswalker with the set P/T (no engine change needed).
        use crate::layers::Duration;
        let mut s = GameState::new(2, 0);
        let pw = s.allocate_object_id();
        s.objects.insert(GameObject::new(pw, 0, Zone::Battlefield, 1, Characteristics {
            types: TypeLine::PLANESWALKER.into(),
            loyalty: Some(4),
            ..Default::default()
        }));
        Effect::AddType { target: pw, types: TypeLine::CREATURE.into(),
            duration: Duration::EndOfTurn }.execute(&mut s);
        Effect::SetBasePT { target: pw, power: 5, toughness: 5,
            duration: Duration::EndOfTurn }.execute(&mut s);
        let chars = s.compute_characteristics(pw).unwrap();
        assert!(chars.is_creature() && chars.types.is_planeswalker(),
            "animated PW is both creature and planeswalker");
        assert_eq!(s.computed_power(pw), Some(5));
    }

    #[test]
    fn emblem_static_anthem_buffs_controllers_creatures() {
        // "You get an emblem with 'Creatures you control get +2/+2.'"
        // (Elspeth, Gideon class). The static is installed sourced on
        // the command-zone emblem and applies the rest of the game.
        use crate::layers::{ContinuousEffect, Duration};
        let mut s = GameState::new(2, 0);
        let mine = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        let theirs = put_creature(&mut s, 1, Zone::Battlefield, 1, 1);
        Effect::CreateEmblem {
            controller: 0,
            emblem: EmblemDefinition {
                name: 0,
                statics: vec![ContinuousEffect::anthem(
                    crate::objects::NULL_OBJECT_ID, 0, 2, 2, Duration::Permanent)],
                abilities: Vec::new(),
            },
        }.execute(&mut s);
        assert_eq!(s.computed_power(mine), Some(3), "emblem anthem buffs your creature");
        assert_eq!(s.computed_power(theirs), Some(1), "opponent's creature untouched");
    }

    #[test]
    fn emblem_triggered_ability_is_registered_in_command_zone() {
        // Triggered emblem abilities are parked on the emblem's granted
        // list with an id in the granted range and Command in their
        // trigger_zones, so the engine's collection + resolution fire
        // them despite the emblem having no registry def.
        use crate::triggers::{
            TriggerCondition, TriggerFrequency, TriggeredAbilityDef, GRANTED_TRIGGER_ID_BASE,
        };
        fn noop(_: &GameState, _: &crate::triggers::PendingTrigger,
                _: &crate::registry::CardRegistry) -> Vec<Effect> { Vec::new() }
        let mut s = GameState::new(2, 0);
        Effect::CreateEmblem {
            controller: 0,
            emblem: EmblemDefinition {
                name: 0,
                statics: Vec::new(),
                abilities: vec![TriggeredAbilityDef {
                    id: 1,
                    trigger_condition: TriggerCondition::StepBegins {
                        step: crate::turn::Step::End,
                        whose: crate::targets::ControllerConstraint::You,
                    },
                    intervening_if: None,
                    effect: noop,
                    trigger_zones: vec![Zone::Battlefield], // forced to Command at creation
                    frequency: TriggerFrequency::EachTime,
                    target_requirements: Vec::new(),
                }],
            },
        }.execute(&mut s);
        let emblem = s.objects.objects_in_zone(Zone::Command).next().unwrap();
        assert_eq!(emblem.granted_triggered_abilities.len(), 1);
        let g = &emblem.granted_triggered_abilities[0];
        assert!(g.def.id >= GRANTED_TRIGGER_ID_BASE, "id remapped into granted range");
        assert_eq!(g.def.trigger_zones, vec![Zone::Command], "fires from the command zone");
    }

    #[test]
    fn empty_mana_pool_clears_all_colors() {
        let mut s = GameState::new(2, 0);
        s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 3, 0);
        s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 2, 0);
        assert!(!s.player(0).mana_pool.is_empty());
        Effect::EmptyManaPool { player: 0 }.execute(&mut s);
        assert!(s.player(0).mana_pool.is_empty());
    }

    #[test]
    fn create_emblem_spawns_command_zone_object() {
        let mut s = GameState::new(2, 0);
        let before = s.objects.count_in_zone(Zone::Command);
        Effect::CreateEmblem {
            controller: 0,
            emblem: EmblemDefinition {
                name: 0,
                statics: Vec::new(),
                abilities: Vec::new(),
            },
        }.execute(&mut s);
        assert_eq!(s.objects.count_in_zone(Zone::Command), before + 1);
        let emblem_id = s.objects.objects_in_zone(Zone::Command)
            .next().unwrap().id;
        assert_eq!(s.objects.get(emblem_id).unwrap().controller, 0);
    }

    #[test]
    fn cast_from_hand_free_places_spell_on_stack_without_mana() {
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        let before_mana = s.player(0).mana_pool.clone();

        Effect::CastFromHandFree { player: 0, target: card }.execute(&mut s);

        // Hand → stack re-ids the card; the stack entry carries the new id.
        assert_eq!(s.stack_size(), 1);
        let stack_id = s.top_of_stack().unwrap().id;
        assert_eq!(s.objects.get(stack_id).unwrap().zone, Zone::Stack);
        assert!(s.objects.get(card).is_none(), "old id must be gone from arena");
        // Mana pool untouched (cast was free).
        assert_eq!(s.player(0).mana_pool, before_mana);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::SpellCast { object_id, .. } if *object_id == stack_id)));
    }

    #[test]
    fn cast_from_hand_free_noop_when_target_not_in_hand() {
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Graveyard(0));
        Effect::CastFromHandFree { player: 0, target: card }.execute(&mut s);
        // Still in graveyard.
        assert_eq!(s.objects.get(card).unwrap().zone, Zone::Graveyard(0));
        assert_eq!(s.stack_size(), 0);
    }

    #[test]
    fn cast_from_graveyard_places_spell_on_stack() {
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Graveyard(0));
        Effect::CastFromGraveyard { player: 0, target: card }.execute(&mut s);
        assert_eq!(s.stack_size(), 1);
        let stack_id = s.top_of_stack().unwrap().id;
        assert_eq!(s.objects.get(stack_id).unwrap().zone, Zone::Stack);
        assert!(s.objects.get(card).is_none());
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::SpellCast { object_id, .. } if *object_id == stack_id)));
    }

    #[test]
    fn cast_from_graveyard_noop_when_target_not_in_graveyard() {
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        Effect::CastFromGraveyard { player: 0, target: card }.execute(&mut s);
        assert_eq!(s.objects.get(card).unwrap().zone, Zone::Hand(0));
        assert_eq!(s.stack_size(), 0);
    }

    #[test]
    fn cast_from_exile_free_places_spell_on_stack_without_mana() {
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Exile);
        let before_mana = s.player(0).mana_pool.clone();
        Effect::CastFromExileFree { player: 0, target: card }.execute(&mut s);
        assert_eq!(s.stack_size(), 1);
        let stack_id = s.top_of_stack().unwrap().id;
        assert_eq!(s.objects.get(stack_id).unwrap().zone, Zone::Stack);
        assert_eq!(s.player(0).mana_pool, before_mana, "cast was free");
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::SpellCast { object_id, .. } if *object_id == stack_id)));
    }

    #[test]
    fn cast_from_exile_free_noop_when_target_not_in_exile() {
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        Effect::CastFromExileFree { player: 0, target: card }.execute(&mut s);
        assert_eq!(s.objects.get(card).unwrap().zone, Zone::Hand(0));
        assert_eq!(s.stack_size(), 0);
    }

    #[test]
    fn grant_flashback_gives_a_graveyard_card_flashback() {
        let mut s = GameState::new(2, 0);
        // An instant in the graveyard with a printed cost.
        let id = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(crate::mana::ManaCost::parse("{1}{R}").unwrap()),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(id, 0, Zone::Graveyard(0), 0, chars));
        assert!(!s.effective_keywords(id).iter()
            .any(|k| matches!(k, KeywordAbility::Flashback(_))));

        Effect::GrantFlashback { target: id }.execute(&mut s);
        assert!(s.effective_keywords(id).iter().any(|k|
            matches!(k, KeywordAbility::Flashback(c) if c.mana_value() == 2)),
            "granted Flashback equal to its {{1}}{{R}} mana cost");

        // A card with no mana cost (a land) can't gain a flashback cost.
        let land = s.allocate_object_id();
        s.objects.insert(GameObject::new(land, 0, Zone::Graveyard(0), 0,
            Characteristics { types: TypeLine::LAND.into(), ..Default::default() }));
        Effect::GrantFlashback { target: land }.execute(&mut s);
        assert!(!s.effective_keywords(land).iter()
            .any(|k| matches!(k, KeywordAbility::Flashback(_))));
    }

    #[test]
    fn cast_from_hand_free_rejects_lands() {
        let mut s = GameState::new(2, 0);
        let id = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: None,
            types: TypeLine::LAND.into(),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(id, 0, Zone::Hand(0), 1, chars));
        Effect::CastFromHandFree { player: 0, target: id }.execute(&mut s);
        // Still in hand.
        assert_eq!(s.objects.get(id).unwrap().zone, Zone::Hand(0));
        assert_eq!(s.stack_size(), 0);
    }

    #[test]
    fn counter_removes_stack_spell_and_emits_countered() {
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        assert_eq!(s.stack_size(), 1);

        Effect::Counter { target: stack_id }.execute(&mut s);
        assert!(s.stack_is_empty());
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::SpellCountered { object_id } if *object_id == stack_id)));
    }

    #[test]
    fn cant_be_countered_spell_survives_a_counter() {
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        // "This spell can't be countered."
        s.objects.get_mut(card).unwrap().characteristics.cant_be_countered = true;
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        assert_eq!(s.stack_size(), 1);

        Effect::Counter { target: stack_id }.execute(&mut s);
        // The counter does nothing — the spell stays on the stack to resolve.
        assert_eq!(s.stack_size(), 1, "uncounterable spell is not removed");
        assert!(!s.event_log.iter().any(|e|
            matches!(e, GameEvent::SpellCountered { .. })),
            "no SpellCountered event for an uncounterable spell");
    }

    #[test]
    fn counter_unless_pays_prompts_the_spell_controller() {
        use crate::actions::{ChoiceKind, DeclineConsequence};
        let mut s = GameState::new(2, 0);
        // Player 1 casts a spell; player 0's soft counter resolves.
        let card = put_instant(&mut s, 1, Zone::Hand(1));
        let spell = s.announce_spell_on_stack(
            card, 1, TargetSelection::new(), vec![], None, vec![]);
        s.currently_resolving = Some(spell); // any resolving ctx
        Effect::CounterUnlessPays {
            target: spell,
            cost: crate::mana::ManaCost::parse("{2}").unwrap(),
        }.execute(&mut s);

        let pc = s.pending_choice.as_ref().expect("PayOrDecline pushed");
        assert_eq!(pc.choosing_player, 1, "the spell's controller pays");
        match &pc.kind {
            ChoiceKind::PayOrDecline { cost, on_decline } => {
                assert_eq!(*cost,
                    crate::mana::ManaCost::parse("{2}").unwrap());
                assert!(matches!(on_decline,
                    DeclineConsequence::CounterStackEntry(t) if *t == spell));
            }
            other => panic!("expected PayOrDecline, got {other:?}"),
        }
        // The spell is still on the stack — countering happens only
        // on a declined payment, handled by the choice dispatcher.
        assert_eq!(s.stack_size(), 1);
    }

    #[test]
    fn optional_payment_pushes_optional_cost_and_stashes_branches() {
        use crate::actions::{ChoiceFollowUp, ChoiceKind, OptionalPaymentKind};
        let mut s = GameState::new(2, 0);
        // Need a resolving stack entry; any will do.
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        let entry = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        s.currently_resolving = Some(entry);

        Effect::OptionalPayment {
            chooser: 0,
            cost: OptionalPaymentKind::Mana(
                crate::mana::ManaCost::parse("{1}").unwrap()),
            then: Box::new(Effect::GainLife { player: 0, amount: 3 }),
            else_effect: None,
        }.execute(&mut s);

        let pc = s.pending_choice.as_ref().expect("OptionalCost pushed");
        assert_eq!(pc.choosing_player, 0);
        assert!(matches!(&pc.kind,
            ChoiceKind::OptionalCost {
                cost: OptionalPaymentKind::Mana(_) }));
        // The branches are stashed for the dispatcher.
        assert!(matches!(s.pending_choice_follow_up,
            Some(ChoiceFollowUp::OptionalPaymentBranch {
                then: Effect::GainLife { player: 0, amount: 3 },
                else_effect: None,
            })));
    }

    #[test]
    fn optional_payment_life_cost_is_distinct_from_mana() {
        use crate::actions::{ChoiceKind, OptionalPaymentKind};
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        let entry = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        s.currently_resolving = Some(entry);

        Effect::OptionalPayment {
            chooser: 0,
            cost: OptionalPaymentKind::Life(2),
            then: Box::new(Effect::Tap { target: 7 }),
            else_effect: Some(Box::new(Effect::Tap { target: 8 })),
        }.execute(&mut s);

        let pc = s.pending_choice.as_ref().expect("OptionalCost pushed");
        assert!(matches!(&pc.kind,
            ChoiceKind::OptionalCost {
                cost: OptionalPaymentKind::Life(2) }));
    }

    #[test]
    fn explore_with_land_on_top_moves_to_hand() {
        // CR 701.40: if the revealed top card is a land, it goes to
        // hand; no counter on the exploring creature; no prompt.
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        // Put a land on top of player 0's library.
        let land_id = s.allocate_object_id();
        let land_chars = Characteristics {
            types: TypeLine::LAND.into(), ..Default::default()
        };
        s.objects.insert(GameObject::new(
            land_id, 0, Zone::Library(0), 7, land_chars));
        s.player_mut(0).library_top_to_bottom.push(land_id);

        let before_pt = s.objects.get(creature).unwrap()
            .count_counters(CounterKind::PlusOnePlusOne);

        Effect::Explore { player: 0, target: creature }.execute(&mut s);

        // Land moved to hand; library now empty. (CR 400.7 re-ids
        // the object on zone change, so we don't check land_id —
        // instead, check that Hand(0) gained an object.)
        assert!(s.player(0).library_top_to_bottom.is_empty());
        let hand_count = s.objects.objects_in_zone(Zone::Hand(0)).count();
        assert_eq!(hand_count, 1, "land entered hand");
        // No counter on exploring creature.
        assert_eq!(
            s.objects.get(creature).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            before_pt);
        // No pending choice (no "may put in graveyard" — that's only
        // on the nonland branch).
        assert!(s.pending_choice.is_none());
    }

    #[test]
    fn explore_with_nonland_top_adds_counter_and_prompts() {
        // CR 701.40: nonland reveal → +1/+1 counter on exploring
        // creature, then prompt the controller for the may-mill.
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        // Need a resolving stack entry for the choice to attach.
        let dummy_resolving = s.allocate_object_id();
        s.currently_resolving = Some(dummy_resolving);
        // Put a creature card on top of player 0's library.
        let card_id = s.allocate_object_id();
        let card_chars = Characteristics {
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(3)),
            toughness: Some(PtValue::Fixed(3)),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(
            card_id, 0, Zone::Library(0), 8, card_chars));
        s.player_mut(0).library_top_to_bottom.push(card_id);

        Effect::Explore { player: 0, target: creature }.execute(&mut s);

        // Counter placed.
        assert_eq!(
            s.objects.get(creature).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            1);
        // Library top unchanged — the may-mill is in the follow-up.
        assert_eq!(s.player(0).library_top_to_bottom.first(), Some(&card_id));
        // YesNo + ExploreMayMill stash pushed.
        let pc = s.pending_choice.as_ref().expect("YesNo pushed");
        assert_eq!(pc.choosing_player, 0);
        assert!(matches!(pc.kind, crate::actions::ChoiceKind::YesNo { .. }));
        assert!(matches!(s.pending_choice_follow_up,
            Some(crate::actions::ChoiceFollowUp::ExploreMayMill { card, player })
                if card == card_id && player == 0));
    }

    #[test]
    fn suspect_sets_status_flag() {
        // CR 702.176: Effect::Suspect flips obj.status.suspected.
        // Menace + can't-block effects derive from that flag (tested
        // in combat.rs / legal_actions.rs).
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        assert!(!s.objects.get(c).unwrap().status.suspected);
        Effect::Suspect { target: c }.execute(&mut s);
        assert!(s.objects.get(c).unwrap().status.suspected,
            "suspected flag set");
        // Missing target → no-op.
        Effect::Suspect { target: 9999 }.execute(&mut s);
    }

    #[test]
    fn incubate_creates_artifact_token_with_counters() {
        // CR 701.51: a 3-counter Incubator enters the battlefield as
        // an artifact (no P/T, no subtype yet) with 3 +1/+1 counters.
        let mut s = GameState::new(2, 0);
        Effect::Incubate { controller: 0, n: 3 }.execute(&mut s);
        let tokens: Vec<&GameObject> = s.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_token).collect();
        assert_eq!(tokens.len(), 1, "one Incubator minted");
        let t = tokens[0];
        assert!(t.characteristics.types.is_artifact(), "type is artifact");
        assert!(t.characteristics.power.is_none(), "no front-face power");
        assert_eq!(t.count_counters(CounterKind::PlusOnePlusOne), 3,
            "3 +1/+1 counters placed");
    }

    #[test]
    fn incubate_zero_counters_is_still_a_token() {
        // Edge case: Incubate 0 makes a token with no counters.
        let mut s = GameState::new(2, 0);
        Effect::Incubate { controller: 0, n: 0 }.execute(&mut s);
        let tokens: Vec<&GameObject> = s.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_token).collect();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].count_counters(CounterKind::PlusOnePlusOne), 0);
    }

    #[test]
    fn discover_with_hit_pushes_yes_no_and_stashes_pending() {
        // CR 701.49: top is a creature with mv 2; Discover 3 hits it.
        let mut s = GameState::new(2, 0);
        let resolving = s.allocate_object_id();
        s.currently_resolving = Some(resolving);
        // Put a {1}{R} creature (mv=2) on top.
        let card_id = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{1}{R}").unwrap()),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(
            card_id, 0, Zone::Library(0), 9, chars));
        s.player_mut(0).library_top_to_bottom.push(card_id);

        Effect::Discover { player: 0, mana_value: 3 }.execute(&mut s);

        // Card exiled (re-id'd; check pending_discover.hit).
        let pd = s.pending_discover.as_ref()
            .expect("discover pending after hit");
        assert_eq!(pd.controller, 0);
        // YesNo prompt is up.
        let pc = s.pending_choice.as_ref().expect("YesNo pushed");
        assert!(matches!(pc.kind, crate::actions::ChoiceKind::YesNo { .. }));
        // Library now empty.
        assert!(s.player(0).library_top_to_bottom.is_empty());
    }

    #[test]
    fn discover_no_hit_bottoms_everything_no_prompt() {
        // All-land library → discover finds no nonland → exiled
        // cards bottom-shuffle, no prompt.
        let mut s = GameState::new(2, 0);
        let resolving = s.allocate_object_id();
        s.currently_resolving = Some(resolving);
        for _ in 0..2 {
            let id = s.allocate_object_id();
            let land = Characteristics {
                types: TypeLine::LAND.into(), ..Default::default()
            };
            s.objects.insert(GameObject::new(id, 0, Zone::Library(0), 10, land));
            s.player_mut(0).library_top_to_bottom.push(id);
        }
        Effect::Discover { player: 0, mana_value: 3 }.execute(&mut s);
        // No hit → no pending_discover, no prompt; cards back on
        // bottom of library.
        assert!(s.pending_discover.is_none());
        assert!(s.pending_choice.is_none());
        assert_eq!(s.player(0).library_top_to_bottom.len(), 2);
    }

    #[test]
    fn discover_mv_threshold_skips_too_expensive() {
        // Top card mv=4, Discover 2 → skip past it.
        let mut s = GameState::new(2, 0);
        let resolving = s.allocate_object_id();
        s.currently_resolving = Some(resolving);
        let expensive = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{2}{R}{R}").unwrap()),
            types: TypeLine::CREATURE.into(),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(expensive, 0, Zone::Library(0), 11, chars));
        s.player_mut(0).library_top_to_bottom.push(expensive);
        // Cheap creature below.
        let cheap = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            types: TypeLine::CREATURE.into(),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(cheap, 0, Zone::Library(0), 12, chars));
        s.player_mut(0).library_top_to_bottom.push(cheap);

        Effect::Discover { player: 0, mana_value: 2 }.execute(&mut s);

        // The cheap creature is the hit; the expensive one is in
        // `other_exiled`.
        let pd = s.pending_discover.as_ref().expect("hit on cheap");
        assert_eq!(pd.other_exiled.len(), 1, "expensive card skipped");
    }

    #[test]
    fn explore_empty_library_noop() {
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::Explore { player: 0, target: creature }.execute(&mut s);
        // No counter, no pending choice — empty-library is a clean
        // no-op consistent with Effect::execute's defensive posture.
        assert_eq!(
            s.objects.get(creature).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            0);
        assert!(s.pending_choice.is_none());
    }

    #[test]
    fn delayed_action_registers_a_one_shot_trigger() {
        use crate::triggers::TriggerCondition;
        let mut s = GameState::new(2, 0);
        Effect::DelayedAction {
            source: 7, controller: 0,
            when: DelayedWhen::NextEndStep,
            action: DelayedAction::Exile,
        }.execute(&mut s);
        assert_eq!(s.delayed_triggers.len(), 1);
        let t = &s.delayed_triggers[0];
        assert_eq!(t.source, 7);
        assert!(matches!(t.condition,
            TriggerCondition::StepBegins { step: crate::turn::Step::End, .. }));
        assert!(t.fire_once);
        // The callback exiles the firing source.
        let pt = crate::triggers::PendingTrigger {
            source: 7, trigger_id: 0, controller: 0,
            trigger_event: GameEvent::StepBegins { step: crate::turn::Step::End },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        let eff = (t.effect)(&s, &pt, &crate::registry::CardRegistry::new());
        assert!(matches!(eff.as_slice(),
            [Effect::ExilePermanent { target: 7 }]));
    }

    /// "Sacrifice it" is for the delayed ability's controller to do, and a
    /// player can sacrifice only what they control (CR 701.21a): a creature
    /// another player has by then stays. "Its controller sacrifices it" and
    /// "destroy it" do not ask who has it.
    #[test]
    fn a_delayed_sacrifice_is_only_of_a_permanent_you_control() {
        let reg = crate::registry::CardRegistry::new();
        let stays = |action: DelayedAction, controller_then: PlayerId| {
            let mut s = GameState::new(2, 0);
            let it = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
            Effect::DelayedAction {
                source: it, controller: 0,
                when: DelayedWhen::NextEndOfCombat, action,
            }.execute(&mut s);
            s.objects.get_mut(it).unwrap().controller = controller_then;
            let t = s.delayed_triggers[0].clone();
            assert!(matches!(t.condition, crate::triggers::TriggerCondition::StepBegins {
                step: crate::turn::Step::EndCombat, .. }));
            let pt = crate::triggers::PendingTrigger {
                source: t.source, trigger_id: 0, controller: t.controller,
                trigger_event: GameEvent::StepBegins { step: crate::turn::Step::EndCombat },
                targets: crate::targets::TargetSelection::new(),
                effect_override: None,
                intervening_if: None,
                affected: t.affected,
            };
            for e in (t.effect)(&s, &pt, &reg) { e.execute(&mut s); }
            s.objects.get(it).is_some_and(|o| o.zone.is_battlefield())
        };
        assert!(!stays(DelayedAction::Sacrifice, 0), "yours: sacrificed");
        assert!(stays(DelayedAction::Sacrifice, 1), "another player's: you can't");
        assert!(!stays(DelayedAction::ItsControllerSacrifices, 1), "its controller can");
        assert!(!stays(DelayedAction::Destroy, 0));
        assert!(!stays(DelayedAction::Destroy, 1), "destroyed whoever has it");
    }

    /// A delayed ability about another object keeps the source and the
    /// controller of the ability that made it (CR 603.7e), in the canned
    /// form and in the arbitrary one, and hands its effect the object.
    #[test]
    fn a_delayed_ability_about_another_object_keeps_its_source() {
        fn tap_it(
            _s: &GameState, pt: &crate::triggers::PendingTrigger,
            _r: &crate::registry::CardRegistry,
        ) -> Vec<Effect> {
            pt.affected.map(|target| Effect::Tap { target }).into_iter().collect()
        }
        let reg = crate::registry::CardRegistry::new();
        let mut s = GameState::new(2, 0);
        let maker = put_creature(&mut s, 1, Zone::Battlefield, 0, 3);
        let other = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::DelayedActionOn {
            source: maker, affected: other, controller: 1,
            when: DelayedWhen::NextEndOfCombat, action: DelayedAction::ReturnToHand,
        }.execute(&mut s);
        Effect::ScheduleDelayedEffectOn {
            source: maker, affected: other, controller: 1,
            when: DelayedWhen::NextEndOfCombat, effect: tap_it,
        }.execute(&mut s);
        assert_eq!(s.delayed_triggers.len(), 2);
        for t in &s.delayed_triggers {
            assert_eq!((t.source, t.controller, t.affected), (maker, 1, Some(other)),
                "the maker's, its controller's, about the other creature");
            assert!(matches!(t.condition, crate::triggers::TriggerCondition::StepBegins {
                step: crate::turn::Step::EndCombat, .. }));
        }
        let t = s.delayed_triggers[1].clone();
        let pt = crate::triggers::PendingTrigger {
            source: t.source, trigger_id: 0, controller: t.controller,
            trigger_event: GameEvent::StepBegins { step: crate::turn::Step::EndCombat },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: t.affected,
        };
        let due = (t.effect)(&s, &pt, &reg);
        assert!(matches!(due[..], [Effect::Tap { target }] if target == other), "{due:?}");
    }

    /// While a spell or an ability resolves, the delayed ability it makes
    /// is its own (CR 603.7d, 603.7e): the engine reads the source from the
    /// resolving stack entry, whatever object the effect wrote in the slot,
    /// and that object is what the action is done to.
    #[test]
    fn a_delayed_ability_takes_its_source_from_what_is_resolving() {
        use DelayedWhen::*;
        let mut reg = crate::registry::CardRegistry::new();
        let token = TokenDefinition {
            name: reg.interner_mut().intern("Goblin"), colors: ColorSet::red(),
            types: TypeLine::CREATURE.into(), subtypes: Default::default(),
            power: Some(PtValue::Fixed(1)), toughness: Some(PtValue::Fixed(1)),
            keywords: vec![], abilities: vec![],
        };
        let mut s = GameState::new(2, 0);
        let maker = put_creature(&mut s, 1, Zone::Battlefield, 0, 3);
        let other = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let third = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let delayed = |source, when| Effect::DelayedAction {
            source, controller: 1, when, action: DelayedAction::Destroy,
        };
        fn made(s: &mut GameState) -> Vec<(ObjectId, PlayerId, Option<ObjectId>)> {
            s.delayed_triggers.drain(..).map(|t| (t.source, t.controller, t.affected)).collect()
        }

        // Outside a resolution the slot is all there is to go by.
        delayed(other, NextEndStep).execute(&mut s);
        assert_eq!(made(&mut s), [(other, 1, None)]);

        s.currently_resolving_source = Some(maker);
        for when in [NextEndStep, NextUpkeep, NextEndOfCombat] { delayed(other, when).execute(&mut s); }
        assert_eq!(made(&mut s), [(maker, 1, Some(other)); 3], "the maker's, about the other creature");
        // About itself, it is as it was.
        delayed(maker, NextEndStep).execute(&mut s);
        assert_eq!(made(&mut s), [(maker, 1, None)]);
        // "When that creature dies" watches the creature: it stays the source.
        delayed(other, ThisDies).execute(&mut s);
        assert_eq!(made(&mut s), [(other, 1, None)]);
        // The object named apart: the source is still read from what resolves.
        Effect::DelayedActionOn {
            source: other, affected: third, controller: 1,
            when: NextEndStep, action: DelayedAction::ReturnToHand,
        }.execute(&mut s);
        assert_eq!(made(&mut s), [(maker, 1, Some(third))]);
        // A token to be sacrificed at the end step: the maker's ability, about the token.
        Effect::CreateTokenSacEot { controller: 1, token }.execute(&mut s);
        let token_id = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.is_token).unwrap().id;
        assert!(matches!(s.delayed_triggers[..], [ref t] if t.fire_once && matches!(t.condition,
            crate::triggers::TriggerCondition::StepBegins { step: crate::turn::Step::End, .. })));
        let t = s.delayed_triggers[0].clone();
        assert_eq!((t.source, t.controller, t.affected), (maker, 1, Some(token_id)));
        let pt = crate::triggers::PendingTrigger {
            source: t.source, trigger_id: 0, controller: t.controller,
            trigger_event: GameEvent::StepBegins { step: crate::turn::Step::End },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: t.affected,
        };
        let due = (t.effect)(&s, &pt, &reg);
        assert!(matches!(due[..], [Effect::SacrificePermanent { target }] if target == token_id), "{due:?}");
    }

    /// CR 400.7j: an effect that moves or returns a card finds the object
    /// the card became when this same resolution moved it to a public zone.
    /// It finds nothing else: not a card that has left that zone, even one
    /// that is back there; not a card in a hidden zone; not a token
    /// (CR 111.8); not what an earlier resolution moved; and nothing outside
    /// a resolution.
    #[test]
    fn an_effect_finds_the_card_this_resolution_moved() {
        fn only_in(s: &GameState, zone: Zone) -> ObjectId {
            let there: Vec<ObjectId> = s.objects.objects_in_zone(zone).map(|o| o.id).collect();
            assert_eq!(there.len(), 1, "one object in {zone:?}: {there:?}");
            there[0]
        }
        fn none_in(s: &GameState, zone: Zone) -> bool { s.objects.objects_in_zone(zone).next().is_none() }
        fn begin(s: &mut GameState) { s.resolution_began_at = Some(s.event_log.len()); }

        // Exiled and returned by one resolution.
        let mut s = GameState::new(2, 0);
        let card = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        begin(&mut s);
        Effect::ExilePermanent { target: card }.execute(&mut s);
        let exiled = only_in(&s, Zone::Exile);
        assert_eq!(s.moved_in_this_resolution(card), Some(exiled));
        Effect::ReturnFromExileToBattlefield { target: card }.execute(&mut s);
        let back = only_in(&s, Zone::Battlefield);
        assert!(back != card && back != exiled && none_in(&s, Zone::Exile), "back, as a new object");

        // It has left exile. Exiled again, it is not the object the first
        // id became, and that id finds nothing.
        Effect::ExilePermanent { target: back }.execute(&mut s);
        let again = only_in(&s, Zone::Exile);
        assert_eq!(s.moved_in_this_resolution(card), None);
        Effect::ReturnFromExileToBattlefield { target: card }.execute(&mut s);
        assert!(only_in(&s, Zone::Exile) == again && none_in(&s, Zone::Battlefield), "it stays in exile");
        // The id it had as it was exiled this time does find it.
        Effect::ReturnToHand { target: back }.execute(&mut s);
        let in_hand = only_in(&s, Zone::Hand(0));
        assert!(none_in(&s, Zone::Exile));
        // A hand is hidden: nothing finds the card there.
        assert_eq!(s.moved_in_this_resolution(again), None);
        Effect::PutOnTopOfLibrary { target: again }.execute(&mut s);
        assert_eq!(only_in(&s, Zone::Hand(0)), in_hand);

        // A token that has left the battlefield does not come back.
        let mut s = GameState::new(2, 0);
        let token = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(token).unwrap().is_token = true;
        begin(&mut s);
        Effect::ExilePermanent { target: token }.execute(&mut s);
        only_in(&s, Zone::Exile);
        Effect::ReturnFromExileToBattlefield { target: token }.execute(&mut s);
        assert!(none_in(&s, Zone::Battlefield));

        // Outside a resolution nothing is followed, and a later resolution
        // does not find what an earlier one moved.
        let mut s = GameState::new(2, 0);
        let card = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::ExilePermanent { target: card }.execute(&mut s);
        Effect::ReturnFromExileToBattlefield { target: card }.execute(&mut s);
        assert!(none_in(&s, Zone::Battlefield), "outside a resolution");
        begin(&mut s);
        Effect::ReturnFromExileToBattlefield { target: card }.execute(&mut s);
        assert!(none_in(&s, Zone::Battlefield), "moved before this resolution began");
    }

    /// Once a card is back, an effect on one object acts on the permanent
    /// the card is now, when this same resolution moved it (CR 400.7j):
    /// after one move from a graveyard, and after an exile and a return.
    /// Nothing is found for a card that is not on the battlefield, for a
    /// token, outside a resolution, or for a card another resolution moved.
    #[test]
    fn an_effect_on_one_object_finds_the_permanent_its_card_became() {
        fn begin(s: &mut GameState) { s.resolution_began_at = Some(s.event_log.len()); }
        fn newest(s: &GameState, zone: Zone) -> ObjectId {
            s.objects.objects_in_zone(zone).map(|o| o.id).max().expect("an object there")
        }
        fn plus(s: &GameState, id: ObjectId) -> u32 {
            s.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne)
        }
        let counter = |target| Effect::AddCounters { target, kind: CounterKind::PlusOnePlusOne, count: 1 };

        // One move: from a graveyard.
        let mut s = GameState::new(2, 0);
        let dead = put_creature(&mut s, 0, Zone::Graveyard(0), 2, 2);
        begin(&mut s);
        Effect::ReturnFromGraveyardToBattlefield { target: dead }.execute(&mut s);
        let back = newest(&s, Zone::Battlefield);
        assert_ne!(back, dead);
        assert_eq!(s.became_this_resolution(dead), Some(back));
        counter(dead).execute(&mut s);
        Effect::Tap { target: dead }.execute(&mut s);
        Effect::DealDamage { source: back, target: DamageTarget::Object(dead), amount: 1 }.execute(&mut s);
        let it = s.objects.get(back).unwrap();
        assert_eq!((plus(&s, back), it.is_tapped(), it.damage_marked), (1, true, 1), "the counter, the tap and the damage found it");

        // Two moves: exiled, then returned.
        let mut s = GameState::new(2, 0);
        let card = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        begin(&mut s);
        Effect::ExilePermanent { target: card }.execute(&mut s);
        counter(card).execute(&mut s);
        assert_eq!(s.became_this_resolution(card), None, "in exile: not a permanent");
        assert_eq!(s.objects.get(newest(&s, Zone::Exile)).unwrap().count_counters(CounterKind::PlusOnePlusOne), 0);
        Effect::ReturnFromExileToBattlefield { target: card }.execute(&mut s);
        let back = newest(&s, Zone::Battlefield);
        counter(card).execute(&mut s);
        assert_eq!(plus(&s, back), 1, "through both moves");
        // A sequence and a for-each reach it the same way.
        Effect::Sequence(vec![counter(card), counter(card)]).execute(&mut s);
        Effect::ForEach { targets: vec![card], effect: Box::new(counter(crate::objects::NULL_OBJECT_ID)) }.execute(&mut s);
        assert_eq!(plus(&s, back), 4);
        // So does a continuous effect installed on it.
        Effect::InstallContinuousEffect {
            effect: crate::layers::ContinuousEffect::must_attack(card, card, crate::layers::Duration::WhileSourceOnBattlefield),
        }.execute(&mut s);
        let installed = s.continuous_effects.iter().last().expect("an effect");
        assert!(installed.source == back
            && matches!(installed.kind, crate::layers::ContinuousEffectKind::MustAttack { target } if target == back));
        // A delayed ability made now is about the permanent.
        s.currently_resolving_source = Some(back);
        Effect::DelayedActionOn {
            source: back, affected: card, controller: 0,
            when: DelayedWhen::NextEndStep, action: DelayedAction::Sacrifice,
        }.execute(&mut s);
        assert_eq!(s.delayed_triggers[0].affected, Some(back));

        // A token does not come back, and nothing is found for it.
        let mut s = GameState::new(2, 0);
        let token = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(token).unwrap().is_token = true;
        let other = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        begin(&mut s);
        Effect::ExilePermanent { target: token }.execute(&mut s);
        Effect::ReturnFromExileToBattlefield { target: token }.execute(&mut s);
        counter(token).execute(&mut s);
        assert_eq!(s.became_this_resolution(token), None);
        assert_eq!((s.zone_count(Zone::Battlefield), plus(&s, other)), (1, 0), "the token is not back, and no counter went anywhere");
        // Were it put back by the id it has in exile, the id it had on the
        // battlefield would still find nothing.
        let exiled = newest(&s, Zone::Exile);
        Effect::ReturnFromExileToBattlefield { target: exiled }.execute(&mut s);
        let forced = newest(&s, Zone::Battlefield);
        assert!(forced != other && s.objects.get(forced).unwrap().is_token, "the token was put back");
        counter(token).execute(&mut s);
        assert_eq!((s.became_this_resolution(token), plus(&s, forced)), (None, 0));

        // Outside a resolution, and in a later one, the old id finds nothing.
        let mut s = GameState::new(2, 0);
        let card = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        begin(&mut s);
        Effect::ExilePermanent { target: card }.execute(&mut s);
        Effect::ReturnFromExileToBattlefield { target: card }.execute(&mut s);
        let back = newest(&s, Zone::Battlefield);
        s.resolution_began_at = None;
        counter(card).execute(&mut s);
        assert_eq!(plus(&s, back), 0, "outside a resolution");
        begin(&mut s);
        counter(card).execute(&mut s);
        assert_eq!((s.became_this_resolution(card), plus(&s, back)), (None, 0), "it left and came back in another resolution");
    }

    /// What means the object as it last existed still reads that one after
    /// its card is back: a counter condition, and a copy.
    #[test]
    fn last_known_information_is_of_the_object_that_left() {
        let mut s = GameState::new(2, 0);
        let card = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(card).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
        s.resolution_began_at = Some(s.event_log.len());
        Effect::ExilePermanent { target: card }.execute(&mut s);
        Effect::ReturnFromExileToBattlefield { target: card }.execute(&mut s);
        let back = s.objects.objects_in_zone(Zone::Battlefield).next().unwrap().id;
        assert_eq!(s.became_this_resolution(card), Some(back));
        assert_eq!(s.objects.get(back).unwrap().count_counters(CounterKind::PlusOnePlusOne), 0, "the new object has no counter");
        let had = |object| Condition::HasCounters { object, kind: CounterKind::PlusOnePlusOne, at_least: 1 };
        assert!(had(card).evaluate(&s), "the object that left had one");
        assert!(!had(back).evaluate(&s));

        // The permanent it became is 7/7 now; a copy of the one that left is 2/2.
        s.objects.get_mut(back).unwrap().characteristics.power = Some(PtValue::Fixed(7));
        let copy = Effect::CopyPermanent { target: card };
        assert!(copy.object_slot().is_some() && copy.reads_last_known());
        copy.execute(&mut s);
        let token = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.is_token).expect("a token copy");
        assert_eq!(token.characteristics.power, Some(PtValue::Fixed(2)), "a copy of what it was");
    }

    /// "If it's a Spirit": the condition reads the permanent the card is now.
    #[test]
    fn a_condition_on_one_object_follows_its_card() {
        let is_creature = |object| Condition::ObjectMatches { object, filter: ObjectFilter::creature(), you: 0 };
        let is_land = |object| Condition::ObjectMatches {
            object, filter: ObjectFilter::permanent().with_types(TypeLine::LAND.into()), you: 0,
        };
        let mut s = GameState::new(2, 0);
        let card = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        assert!(is_creature(card).evaluate(&s) && !is_land(card).evaluate(&s), "an object that is there");
        s.resolution_began_at = Some(s.event_log.len());
        Effect::ExilePermanent { target: card }.execute(&mut s);
        assert!(!is_creature(card).evaluate(&s), "gone, and not a permanent");
        Effect::ReturnFromExileToBattlefield { target: card }.execute(&mut s);
        assert!(is_creature(card).evaluate(&s) && !is_land(card).evaluate(&s), "the permanent it became");
        s.resolution_began_at = Some(s.event_log.len());
        assert!(!is_creature(card).evaluate(&s), "another resolution");
    }

    /// A delayed action is about the object its card became in this
    /// resolution (CR 400.7j): the card in exile to return, the permanent
    /// that exiled itself, the creature a graveyard card became.
    #[test]
    fn a_delayed_action_is_about_the_object_its_card_became() {
        fn made(s: &mut GameState) -> Vec<(ObjectId, PlayerId, Option<ObjectId>)> {
            s.delayed_triggers.drain(..).map(|t| (t.source, t.controller, t.affected)).collect()
        }
        let newest_in = |s: &GameState, zone: Zone| s.objects.objects_in_zone(zone).map(|o| o.id).max().unwrap();
        let later = |source, action| Effect::DelayedAction {
            source, controller: 1, when: DelayedWhen::NextEndStep, action,
        };
        let mut s = GameState::new(2, 0);
        let maker = put_creature(&mut s, 1, Zone::Battlefield, 0, 3);
        let other = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let dead = put_creature(&mut s, 0, Zone::Graveyard(0), 2, 2);
        s.resolution_began_at = Some(s.event_log.len());
        s.currently_resolving_source = Some(maker);

        Effect::ExilePermanent { target: other }.execute(&mut s);
        let exiled = newest_in(&s, Zone::Exile);
        later(other, DelayedAction::ReturnFromExileToBattlefield).execute(&mut s);
        assert_eq!(made(&mut s), [(maker, 1, Some(exiled))], "the maker's, about the card in exile");

        Effect::ReturnFromGraveyardToBattlefield { target: dead }.execute(&mut s);
        let creature = newest_in(&s, Zone::Battlefield);
        assert_ne!(creature, dead);
        later(dead, DelayedAction::Sacrifice).execute(&mut s);
        assert_eq!(made(&mut s), [(maker, 1, Some(creature))], "about the creature it became");

        Effect::ExilePermanent { target: maker }.execute(&mut s);
        let own = newest_in(&s, Zone::Exile);
        assert_ne!(own, exiled);
        later(maker, DelayedAction::ReturnFromExileToBattlefield).execute(&mut s);
        assert_eq!(made(&mut s), [(maker, 1, Some(own))], "its own, about the card it became");
    }

    /// A card in exile returns as its text says it enters: tapped, with
    /// counters, under the player named, and as a new object. A card that is
    /// not in exile is left alone, and so is one told to enter transformed
    /// that has no back face (CR 712.14a).
    #[test]
    fn a_card_returns_from_exile_as_its_text_says() {
        let back = |target, controller, tapped, transformed, counters: &[(CounterKind, u32)]| Effect::ReturnFromExileAs {
            target, controller, tapped, transformed, counters: counters.to_vec(), becomes: Vec::new(),
        };
        let mut s = GameState::new(2, 0);
        let card = put_creature(&mut s, 0, Zone::Exile, 2, 2);
        back(card, None, true, false, &[(CounterKind::PlusOnePlusOne, 2)]).execute(&mut s);
        assert!(s.objects.get(card).is_none(), "a new object (CR 400.7)");
        let it = s.objects.objects_in_zone(Zone::Battlefield).next().expect("on the battlefield");
        assert!(it.is_tapped(), "tapped");
        assert_eq!(it.count_counters(CounterKind::PlusOnePlusOne), 2, "with its counters");
        assert_eq!((it.owner, it.controller), (0, 0), "under its owner's control");

        let card = put_creature(&mut s, 0, Zone::Exile, 2, 2);
        back(card, Some(1), false, false, &[]).execute(&mut s);
        let it = s.objects.objects_in_zone(Zone::Battlefield).max_by_key(|o| o.id).unwrap();
        assert_eq!((it.owner, it.controller, it.is_tapped()), (0, 1, false), "under the player named, untapped");

        let no_back = put_creature(&mut s, 0, Zone::Exile, 2, 2);
        back(no_back, None, false, true, &[]).execute(&mut s);
        assert_eq!(s.objects.get(no_back).map(|o| o.zone), Some(Zone::Exile), "no back face: it stays in exile");

        let dead = put_creature(&mut s, 0, Zone::Graveyard(0), 2, 2);
        back(dead, None, false, false, &[]).execute(&mut s);
        assert_eq!(s.objects.get(dead).map(|o| o.zone), Some(Zone::Graveyard(0)), "not in exile: left alone");
    }

    /// "Exile it. Return it tapped at the beginning of the next end step":
    /// the delayed effect is about the card this resolution exiled (CR
    /// 400.7j), and returning it there finds it. Outside a resolution, and
    /// for an object that has not moved, the id is kept as written.
    #[test]
    fn a_scheduled_effect_is_about_the_card_this_resolution_exiled() {
        fn back_tapped(
            _s: &GameState, pt: &crate::triggers::PendingTrigger,
            _r: &crate::registry::CardRegistry,
        ) -> Vec<Effect> {
            pt.affected.map(|target| Effect::ReturnFromExileAs {
                target, controller: None, tapped: true, transformed: false,
                counters: Vec::new(), becomes: Vec::new(),
            }).into_iter().collect()
        }
        let later = |affected| Effect::ScheduleDelayedEffectOn {
            source: affected, affected, controller: 1, when: DelayedWhen::NextEndStep, effect: back_tapped,
        };
        let reg = crate::registry::CardRegistry::new();
        let mut s = GameState::new(2, 0);
        let maker = put_creature(&mut s, 1, Zone::Battlefield, 0, 3);
        let other = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let stays = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let earlier = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        Effect::ExilePermanent { target: earlier }.execute(&mut s);
        s.resolution_began_at = Some(s.event_log.len());
        s.currently_resolving_source = Some(maker);

        Effect::ExilePermanent { target: other }.execute(&mut s);
        let exiled = s.objects.objects_in_zone(Zone::Exile).map(|o| o.id).max().unwrap();
        later(other).execute(&mut s);
        later(stays).execute(&mut s);
        later(earlier).execute(&mut s);
        let made: Vec<_> = s.delayed_triggers.iter().map(|t| t.affected).collect();
        assert_eq!(made, [Some(exiled), Some(stays), Some(earlier)],
            "the exiled card; the one that did not move; the one another resolution exiled");

        s.resolution_began_at = None;
        s.currently_resolving_source = None;
        let t = s.delayed_triggers[0].clone();
        let pt = crate::triggers::PendingTrigger {
            source: t.source, trigger_id: 0, controller: t.controller,
            trigger_event: GameEvent::StepBegins { step: crate::turn::Step::End },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: t.affected,
        };
        for e in (t.effect)(&s, &pt, &reg) { e.execute(&mut s); }
        let it = s.objects.objects_in_zone(Zone::Battlefield).max_by_key(|o| o.id).unwrap();
        assert!(it.id > exiled && it.is_tapped(), "back on the battlefield, tapped");
        assert!(s.objects.get(exiled).is_none());
    }

    #[test]
    fn create_token_sac_eot_schedules_delayed_destroy() {
        use crate::triggers::TriggerCondition;
        let mut subtypes = crate::types::SubtypeSet::default();
        let mut s = GameState::new(2, 0);
        // Need an interner for a token name. The seed registry isn't
        // required; we can intern via a fresh interner indirectly by
        // crafting a minimal Token: use any SmallString. Easiest:
        // skip the name path by constructing the symbol via a stub
        // registry.
        let mut reg = crate::registry::CardRegistry::new();
        let name = reg.interner_mut().intern("Goblin");
        subtypes.0.insert(reg.interner_mut().intern("Goblin"));
        let token = TokenDefinition {
            name, colors: ColorSet::red(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![],
            abilities: vec![],
        };
        let before = s.delayed_triggers.len();
        Effect::CreateTokenSacEot { controller: 0, token }.execute(&mut s);
        // One new token on the battlefield + one new delayed trigger.
        assert!(s.objects.objects_in_zone(Zone::Battlefield)
            .any(|o| o.is_token));
        let token_id = s.objects.objects_in_zone(Zone::Battlefield)
            .find(|o| o.is_token).unwrap().id;
        assert_eq!(s.delayed_triggers.len(), before + 1);
        let t = s.delayed_triggers.last().unwrap();
        assert_eq!(t.source, token_id);
        assert!(matches!(t.condition,
            TriggerCondition::StepBegins { step: crate::turn::Step::End, .. }));
        assert!(t.fire_once);
        // The callback sacrifices the token (A1.5bk: a sacrifice, not a
        // destroy, so regeneration and indestructible don't stop it).
        let pt = crate::triggers::PendingTrigger {
            source: token_id, trigger_id: 0, controller: 0,
            trigger_event: GameEvent::StepBegins { step: crate::turn::Step::End },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        let eff = (t.effect)(&s, &pt, &reg);
        assert!(matches!(eff.as_slice(),
            [Effect::SacrificePermanent { target }] if *target == token_id));
    }

    #[test]
    fn return_from_exile_to_battlefield_moves_object() {
        let mut s = GameState::new(2, 0);
        let chars = Characteristics {
            mana_cost: Some(crate::mana::ManaCost::parse("{1}").unwrap()),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        };
        let id = s.allocate_object_id();
        let mut o = GameObject::new(id, 0, Zone::Exile, 1, chars);
        o.controller = 0;
        s.objects.insert(o);
        Effect::ReturnFromExileToBattlefield { target: id }.execute(&mut s);
        // CR 400.7 re-ids on zone move; scan by zone instead.
        assert!(s.objects.objects_in_zone(Zone::Battlefield)
            .any(|o| o.controller == 0),
            "the exiled creature must now be on the battlefield");
        assert_eq!(s.objects.objects_in_zone(Zone::Exile).count(), 0);
    }

    #[test]
    fn delayed_action_dies_uses_selfdies_condition() {
        use crate::triggers::TriggerCondition;
        let mut s = GameState::new(2, 0);
        Effect::DelayedAction {
            source: 3, controller: 1,
            when: DelayedWhen::ThisDies,
            action: DelayedAction::ReturnToHand,
        }.execute(&mut s);
        assert!(matches!(s.delayed_triggers[0].condition,
            TriggerCondition::SelfDies));
    }

    #[test]
    fn counter_unless_pays_noop_when_target_gone() {
        let mut s = GameState::new(2, 0);
        s.currently_resolving = Some(1);
        Effect::CounterUnlessPays {
            target: 4242, // never on the stack
            cost: crate::mana::ManaCost::parse("{1}").unwrap(),
        }.execute(&mut s);
        assert!(s.pending_choice.is_none());
    }

    #[test]
    fn counter_on_ability_stack_entry_only_emits_event() {
        let mut s = GameState::new(2, 0);
        s.push_stack_entry(StackEntry::new_activated_ability(
            42, 10, 0, /*card=*/ 1, /*ability=*/ 1, "T: tap".into(),
            TargetSelection::new(), vec![ModeChoice::empty()], None));
        Effect::Counter { target: 42 }.execute(&mut s);
        assert!(s.stack_is_empty());
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::SpellCountered { object_id: 42 })));
    }

    // --- Mill --------------------------------------------------------------

    #[test]
    fn mill_moves_top_of_library_to_graveyard() {
        let mut s = GameState::new(2, 0);
        let _a = put_instant(&mut s, 0, Zone::Library(0));
        let _b = put_instant(&mut s, 0, Zone::Library(0));
        Effect::Mill { player: 0, count: 1 }.execute(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert_eq!(s.zone_count(Zone::Library(0)), 1);
    }

    // --- Search / Tutor / Sacrifice --------------------------------------
    //
    // These now push a PickCards choice + fill `pending_choice_follow_up`.
    // Module-level tests verify the push shape and follow-up; the
    // end-to-end yield/submit tests live in
    // `engine::resolution_choice_framework_tests`.

    #[test]
    fn search_pushes_pick_cards_choice_with_candidates() {
        use crate::actions::{ChoiceFollowUp, ChoiceKind};
        let mut s = GameState::new(2, 0);
        let _other = put_instant(&mut s, 0, Zone::Library(0));
        let cat = put_creature(&mut s, 0, Zone::Library(0), 1, 1);
        s.currently_resolving = Some(999);
        Effect::Search {
            player: 0,
            zone: Zone::Library(0),
            filter: ObjectFilter::creature(),
            destination: Zone::Hand(0),
            reveal: false,
        }.execute(&mut s);
        let pc = s.pending_choice.as_ref().unwrap();
        match &pc.kind {
            ChoiceKind::PickCards { candidates, min, max } => {
                assert_eq!(*min, 0);
                assert_eq!(*max, 1);
                assert!(candidates.contains(&cat));
            }
            other => panic!("expected PickCards, got {other:?}"),
        }
        match s.pending_choice_follow_up.as_ref().unwrap() {
            ChoiceFollowUp::MoveToZone {
                destination, shuffle_library_owner, ..
            } => {
                assert_eq!(*destination, Zone::Hand(0));
                assert_eq!(*shuffle_library_owner, Some(0));
            }
            other => panic!("expected MoveToZone, got {other:?}"),
        }
    }

    #[test]
    fn tutor_to_hand_no_candidates_shuffles_without_pushing_choice() {
        let mut s = GameState::new(2, 0);
        let inst = put_instant(&mut s, 0, Zone::Library(0));
        s.player_mut(0).library_top_to_bottom.push(inst);
        s.currently_resolving = Some(999);

        Effect::TutorToHand {
            player: 0,
            filter: ObjectFilter::creature(),
            reveal: false,
        }.execute(&mut s);

        assert!(s.pending_choice.is_none(),
            "no candidates → no choice pushed");
        assert_eq!(s.objects.get(inst).unwrap().zone, Zone::Library(0));
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::LibraryShuffled { player: 0 })));
    }

    #[test]
    fn tutor_by_exact_name_finds_only_matching_named_cards() {
        use crate::actions::ChoiceKind;
        use crate::targets::ObjectFilter;
        // Library: two cards named symbol 42, one named symbol 7. A
        // name-filtered tutor (ObjectFilter { name: Some(42) }) — the
        // shape `reg.interner().lookup("X")` produces — must offer only
        // the two name-42 cards. (SmallString is a u32 interner handle.)
        let mut s = GameState::new(2, 0);
        let mk = |s: &mut GameState, name: u32| -> ObjectId {
            let id = s.allocate_object_id();
            let mut chars = creature_chars(2, 2);
            chars.name = name;
            s.objects.insert(GameObject::new(id, 0, Zone::Library(0), 0, chars));
            s.player_mut(0).library_top_to_bottom.push(id);
            id
        };
        let a = mk(&mut s, 42);
        let b = mk(&mut s, 42);
        let _other = mk(&mut s, 7);
        s.currently_resolving = Some(999);

        Effect::TutorToHand {
            player: 0,
            filter: ObjectFilter { name: Some(42), ..ObjectFilter::default() },
            reveal: false,
        }.execute(&mut s);

        let pc = s.pending_choice.as_ref().expect("name tutor pushes a pick");
        match &pc.kind {
            ChoiceKind::PickCards { candidates, .. } => {
                let mut got = candidates.clone(); got.sort();
                let mut want = vec![a, b]; want.sort();
                assert_eq!(got, want, "only the two name-42 cards are tutorable");
            }
            other => panic!("expected PickCards, got {other:?}"),
        }
    }

    #[test]
    fn tutor_to_graveyard_picks_a_matching_card_for_the_graveyard() {
        use crate::actions::{ChoiceFollowUp, ChoiceKind};
        // Entomb: library has a creature and an instant; a creature-filtered
        // tutor-to-graveyard offers only the creature and routes it to the
        // graveyard (then shuffles).
        let mut s = GameState::new(2, 0);
        let _inst = put_instant(&mut s, 0, Zone::Library(0));
        let cat = put_creature(&mut s, 0, Zone::Library(0), 1, 1);
        s.currently_resolving = Some(999);
        Effect::TutorToGraveyard {
            player: 0,
            filter: ObjectFilter::creature(),
            reveal: false,
        }.execute(&mut s);
        match &s.pending_choice.as_ref().unwrap().kind {
            ChoiceKind::PickCards { candidates, min, max } => {
                assert_eq!((*min, *max), (0, 1));
                assert!(candidates.contains(&cat));
                assert_eq!(candidates.len(), 1, "instant is filtered out");
            }
            other => panic!("expected PickCards, got {other:?}"),
        }
        match s.pending_choice_follow_up.as_ref().unwrap() {
            ChoiceFollowUp::MoveToZone { destination, shuffle_library_owner, .. } => {
                assert_eq!(*destination, Zone::Graveyard(0));
                assert_eq!(*shuffle_library_owner, Some(0));
            }
            other => panic!("expected MoveToZone, got {other:?}"),
        }
    }

    #[test]
    fn discard_controller_chooses_pushes_pick_cards_to_self() {
        use crate::actions::{ChoiceFollowUp, ChoiceKind};
        use crate::effects::DiscardChoice;
        let mut s = GameState::new(2, 0);
        let _h1 = put_instant(&mut s, 0, Zone::Hand(0));
        let _h2 = put_instant(&mut s, 0, Zone::Hand(0));
        s.currently_resolving = Some(999);
        Effect::Discard {
            player: 0, count: 1, choice: DiscardChoice::ControllerChooses,
        }.execute(&mut s);
        let pc = s.pending_choice.as_ref().unwrap();
        assert_eq!(pc.choosing_player, 0);
        match &pc.kind {
            ChoiceKind::PickCards { candidates, min, max } => {
                assert_eq!(candidates.len(), 2);
                assert_eq!(*min, 1);
                assert_eq!(*max, 1);
            }
            other => panic!("expected PickCards, got {other:?}"),
        }
        assert!(matches!(s.pending_choice_follow_up.as_ref().unwrap(),
            ChoiceFollowUp::Discard { player: 0 }));
    }

    #[test]
    fn discard_opponent_chooses_pushes_pick_cards_to_opponent() {
        use crate::effects::DiscardChoice;
        let mut s = GameState::new(2, 0);
        let _h1 = put_instant(&mut s, 0, Zone::Hand(0));
        s.currently_resolving = Some(999);
        Effect::Discard {
            player: 0, count: 1, choice: DiscardChoice::OpponentChooses,
        }.execute(&mut s);
        let pc = s.pending_choice.as_ref().unwrap();
        assert_eq!(pc.choosing_player, 1,
            "opponent (player 1) picks which of player 0's cards gets discarded");
    }

    #[test]
    fn discard_random_picks_without_yielding() {
        use crate::effects::DiscardChoice;
        let mut s = GameState::new(2, 0);
        let _h1 = put_instant(&mut s, 0, Zone::Hand(0));
        let _h2 = put_instant(&mut s, 0, Zone::Hand(0));
        Effect::Discard {
            player: 0, count: 1, choice: DiscardChoice::Random,
        }.execute(&mut s);
        assert!(s.pending_choice.is_none(),
            "random discard uses engine RNG, no agent decision");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert_eq!(s.zone_count(Zone::Hand(0)), 1);
    }

    #[test]
    fn sacrifice_pushes_pick_cards_with_exact_count() {
        use crate::actions::{ChoiceFollowUp, ChoiceKind};
        let mut s = GameState::new(2, 0);
        let _a = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        let _b = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.currently_resolving = Some(999);
        Effect::Sacrifice {
            player: 0,
            filter: ObjectFilter::creature(),
            count: 1,
        }.execute(&mut s);
        let pc = s.pending_choice.as_ref().unwrap();
        match &pc.kind {
            ChoiceKind::PickCards { candidates, min, max } => {
                assert_eq!(*min, 1);
                assert_eq!(*max, 1);
                assert_eq!(candidates.len(), 2);
            }
            other => panic!("expected PickCards, got {other:?}"),
        }
        assert!(matches!(
            s.pending_choice_follow_up.as_ref().unwrap(),
            ChoiceFollowUp::Sacrifice { player: 0 },
        ));
    }

    // --- Defensive: missing targets ----------------------------------------

    #[test]
    fn operations_on_missing_target_are_noops() {
        let mut s = GameState::new(2, 0);
        for e in [
            Effect::Tap { target: 999 },
            Effect::Untap { target: 999 },
            Effect::DestroyPermanent { target: 999 },
            Effect::ExilePermanent { target: 999 },
            Effect::ReturnToHand { target: 999 },
            Effect::AddCounters {
                target: 999, kind: CounterKind::PlusOnePlusOne, count: 1,
            },
        ] {
            e.execute(&mut s);
        }
        assert!(s.event_log.is_empty());
    }

    // --- Copy ---------------------------------------------------------------

    #[test]
    fn copy_spell_adds_new_stack_entry() {
        let mut s = GameState::new(2, 0);
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        Effect::CopySpell { target: stack_id }.execute(&mut s);
        assert_eq!(s.stack_size(), 2);
        let ids: Vec<_> = s.stack_entries().iter().map(|e| e.id).collect();
        // Two distinct ids on the stack, and neither is the pre-cast
        // hand id (that one got re-id'd away on announce).
        assert!(ids.iter().all(|id| *id != card));
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn next_cast_this_turn_haste_rider_end_to_end() {
        use crate::events::{GameEvent, MoveCause};
        let reg = crate::registry::CardRegistry::new();
        let mut s = GameState::new(2, 0);

        Effect::NextCastThisTurn {
            controller: 0,
            kind: NextCastKind::Creature,
            rider: NextCastRider::GainsHaste,
        }.execute(&mut s);
        assert_eq!(s.delayed_triggers.len(), 1);
        assert!(s.delayed_triggers[0].expires_end_of_turn);

        // An opponent's creature cast does not fire it.
        let theirs = put_creature(&mut s, 1, Zone::Stack, 2, 2);
        let ev = GameEvent::SpellCast {
            object_id: theirs, card_id: 0, controller: 1,
            targets: TargetSelection::new(),
            mana_spent: 0,
        };
        assert!(s.take_matching_delayed_triggers(&ev, &reg).is_empty());

        // Your NONcreature cast does not fire it (kind filter).
        let instant = put_instant(&mut s, 0, Zone::Stack);
        let ev = GameEvent::SpellCast {
            object_id: instant, card_id: 0, controller: 0,
            targets: TargetSelection::new(),
            mana_spent: 0,
        };
        assert!(s.take_matching_delayed_triggers(&ev, &reg).is_empty());

        // Your creature cast fires it, once.
        let spell = put_creature(&mut s, 0, Zone::Stack, 2, 2);
        let ev = GameEvent::SpellCast {
            object_id: spell, card_id: 0, controller: 0,
            targets: TargetSelection::new(),
            mana_spent: 0,
        };
        let fired = s.take_matching_delayed_triggers(&ev, &reg);
        assert_eq!(fired.len(), 1);
        assert!(s.delayed_triggers.is_empty(), "one-shot consumed");

        // The rider schedules the resolves-to-permanent hop.
        for e in next_cast_gains_haste(&s, &fired[0], &reg) { e.execute(&mut s); }
        assert_eq!(s.delayed_triggers.len(), 1);
        assert!(s.delayed_triggers[0].expires_end_of_turn,
            "a countered spell's rider must lapse with the turn");

        // An unrelated creature entering does NOT fire the hop.
        let other_bf = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        let zc = GameEvent::ZoneChange {
            object_id: 999, from: Zone::Hand(0), to: Zone::Battlefield,
            new_id: other_bf, cause: MoveCause::SpellResolution,
        };
        assert!(s.take_matching_delayed_triggers(&zc, &reg).is_empty());

        // The spell's own resolution fires it; haste lands on the
        // POST-move battlefield id.
        let bf = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let zc = GameEvent::ZoneChange {
            object_id: spell, from: Zone::Stack, to: Zone::Battlefield,
            new_id: bf, cause: MoveCause::SpellResolution,
        };
        let fired2 = s.take_matching_delayed_triggers(&zc, &reg);
        assert_eq!(fired2.len(), 1);
        for e in delayed_grant_haste_eot(&s, &fired2[0], &reg) { e.execute(&mut s); }
        assert!(s.has_keyword(bf, &KeywordAbility::Haste));
        assert!(!s.has_keyword(other_bf, &KeywordAbility::Haste));

        // Expiry: an unfired next-cast watcher lapses at the turn
        // boundary (the engine hook's retain).
        Effect::NextCastThisTurn {
            controller: 0,
            kind: NextCastKind::InstantOrSorcery,
            rider: NextCastRider::Copy,
        }.execute(&mut s);
        assert_eq!(s.delayed_triggers.len(), 1);
        s.delayed_triggers.retain(|t| !t.expires_end_of_turn);
        assert!(s.delayed_triggers.is_empty());
    }

    #[test]
    fn tapped_attacking_riders_join_the_live_combat() {
        use crate::combat::{AttackerInfo, CombatState};
        let mut s = GameState::new(2, 0);
        // An attack by P0 against P1 is underway.
        let attacker = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let mut combat = CombatState::new();
        combat.attackers.push(AttackerInfo {
            object_id: attacker, defending_player: 1,
            defending_planeswalker: None,
            blocked_by: Vec::new(), is_blocked: false,
        });
        s.combat = Some(combat);
        let events_before = s.event_log.len();

        // Token enters tapped and attacking the same defender.
        let token = TokenDefinition {
            name: 0,
            colors: ColorSet::white(),
            types: TypeLine::CREATURE.into(),
            subtypes: SubtypeSet::new(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![],
            abilities: vec![],
        };
        Effect::CreateTokenTappedAttacking { controller: 0, token }
            .execute(&mut s);
        let tok_id = s.objects.iter()
            .filter(|o| o.zone.is_battlefield() && o.is_token)
            .map(|o| o.id).max().unwrap();
        assert!(s.objects.get(tok_id).unwrap().is_tapped());
        let c = s.combat.as_ref().unwrap();
        assert!(c.is_attacker(tok_id));
        assert_eq!(c.attacker(tok_id).unwrap().defending_player, 1);
        // CR 508.3a — never declared: no CreatureAttacks event fired.
        assert!(!s.event_log[events_before..].iter().any(|e| matches!(e,
            crate::events::GameEvent::CreatureAttacks { attacker: a, .. }
                if *a == tok_id)));

        // A card put from hand enters tapped and attacking with a NEW id.
        let in_hand = put_creature(&mut s, 0, Zone::Hand(0), 3, 3);
        Effect::PutOntoBattlefieldTappedAttacking { target: in_hand, controller: 0 }
            .execute(&mut s);
        assert!(s.objects.get(in_hand).is_none(), "re-id'd on zone change");
        let moved = s.objects.objects_in_zone(Zone::Battlefield)
            .map(|o| o.id).max().unwrap();
        assert!(s.objects.get(moved).unwrap().is_tapped());
        assert!(s.combat.as_ref().unwrap().is_attacker(moved));
    }

    #[test]
    fn each_cast_this_turn_fires_repeatedly_and_expires() {
        use crate::events::GameEvent;
        let reg = crate::registry::CardRegistry::new();
        let mut s = GameState::new(2, 0);
        let mine = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);

        Effect::EachCastThisTurn {
            controller: 0,
            kind: NextCastKind::Any,
            rider: EachCastRider::PlusOneCounterOnYourCreature,
        }.execute(&mut s);
        assert_eq!(s.delayed_triggers.len(), 1);
        assert!(!s.delayed_triggers[0].fire_once);
        assert!(s.delayed_triggers[0].expires_end_of_turn);

        // Two successive casts BOTH fire it — the trigger persists.
        for _ in 0..2 {
            let spell = put_instant(&mut s, 0, Zone::Stack);
            let ev = GameEvent::SpellCast {
                object_id: spell, card_id: 0, controller: 0,
                targets: TargetSelection::new(),
                mana_spent: 0,
            };
            let fired = s.take_matching_delayed_triggers(&ev, &reg);
            assert_eq!(fired.len(), 1);
            assert_eq!(s.delayed_triggers.len(), 1, "repeating trigger persists");
            for e in each_cast_counter_your_creature(&s, &fired[0], &reg) {
                e.execute(&mut s);
            }
        }
        assert_eq!(
            s.objects.get(mine).unwrap()
                .count_counters(crate::types::CounterKind::PlusOnePlusOne),
            2, "one counter per cast");

        // Lapses at the turn boundary.
        s.delayed_triggers.retain(|t| !t.expires_end_of_turn);
        assert!(s.delayed_triggers.is_empty());
    }

    #[test]
    fn next_cast_copy_rider_copies_the_cast_spell() {
        use crate::events::GameEvent;
        let reg = crate::registry::CardRegistry::new();
        let mut s = GameState::new(2, 0);
        Effect::NextCastThisTurn {
            controller: 0,
            kind: NextCastKind::InstantOrSorcery,
            rider: NextCastRider::Copy,
        }.execute(&mut s);

        // Cast a real instant so CopySpell has a live stack entry.
        let card = put_instant(&mut s, 0, Zone::Hand(0));
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        let ev = GameEvent::SpellCast {
            object_id: stack_id, card_id: 0, controller: 0,
            targets: TargetSelection::new(),
            mana_spent: 0,
        };
        let fired = s.take_matching_delayed_triggers(&ev, &reg);
        assert_eq!(fired.len(), 1);
        for e in next_cast_copy(&s, &fired[0], &reg) { e.execute(&mut s); }
        assert_eq!(s.stack_size(), 2, "original + copy");
    }

    #[test]
    fn copy_permanent_creates_token_copy() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 3);
        Effect::CopyPermanent { target: c }.execute(&mut s);
        let creatures: Vec<_> = s.objects.iter()
            .filter(|o| o.zone.is_battlefield() && o.is_creature())
            .collect();
        assert_eq!(creatures.len(), 2);
    }
}
