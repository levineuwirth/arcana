// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! UI-agnostic interactive game session — the shared core for human play,
//! reused as-is by the CLI now and a GUI later.
//!
//! The naive approach (a `HumanPolicy: StatePolicy` that blocks on stdin inside
//! `choose`) can't back a GUI, which is event-driven and can't sit inside a
//! blocking call. So this is a RESUMABLE driver instead of a loop:
//!
//! * [`Session::advance`] runs the engine through every BOT decision and every
//!   trivial decision (a single legal action, or "pass / concede") on its own,
//!   then returns control with a [`Turn`] — either `AwaitingHuman` (whose move
//!   it is, that player's projected view, the legal actions, and the decision
//!   context) or `GameOver`.
//! * [`Session::apply`] applies the human's chosen action; the caller then calls
//!   `advance` again.
//!
//! Both `Turn` payloads are STRUCTURED data ([`ObservableState`] + `Vec<Action>`),
//! never rendered strings — a GUI reads the fields directly; the CLI renders
//! them. Hidden information is handled here: each human decision exposes
//! [`project`]ed state (own hand visible, opponents' hidden). Every action is
//! recorded into a [`GameRecord`] for replay.

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse, DecisionContext};
use arcana_core::engine::{new_game_first_player, try_step, EngineYield};
use arcana_core::legal_actions::Illegal;
use arcana_core::record::{Catchup, GameRecord};
use arcana_core::registry::CardRegistry;
use arcana_core::render::render_action;
use arcana_core::state::{GameResult, GameState};
use arcana_core::types::{CardId, PlayerId};

use crate::information_set::{project, ObservableState};
use crate::search::StatePolicy;

/// Who controls a seat: a human (the frontend prompts) or a bot policy.
pub enum Seat {
    Human,
    Bot(Box<dyn StatePolicy>),
}

/// What [`Session::advance`] surfaces: a human decision (with everything the
/// frontend needs to present it) or the finished game.
pub enum Turn {
    AwaitingHuman {
        player: PlayerId,
        /// The deciding player's view (own hand visible, opponents anonymized).
        view: ObservableState,
        /// The legal actions to choose among (length ≥ 2; trivial decisions are
        /// auto-resolved and never surfaced).
        legal: Vec<Action>,
        context: DecisionContext,
    },
    GameOver(GameResult),
}

/// How a HUMAN's priority windows are surfaced. Bots are unaffected (they choose
/// via their policy). A "dead" window is one where the human has no meaningful
/// play — only passing or tapping mana with nothing to spend it on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AutoPass {
    /// Smart default: auto-pass a dead window; stop ONLY when the human actually
    /// holds a decision — a castable spell or non-mana ability, including
    /// instant-speed responses on the opponent's turn ([`has_meaningful_play`]).
    /// What the opponent did flows into the passive action feed
    /// ([`Session::recent_actions`]) without halting the human to acknowledge
    /// something they cannot act on. This is the fix for the "why did it stop me
    /// here?" false stop.
    ///
    /// [`has_meaningful_play`]: arcana_core::legal_actions::has_meaningful_play
    #[default]
    Default,
    /// Full manual control: stop at EVERY priority window that offers any legal
    /// non-pass option (including mana-only windows) — for bluffing, holding up
    /// mana, or acting at an unusual window. Toggled by the full-control key.
    FullControl,
}

/// Overhaul step 2 — the "pass until \<phase\>" one-shot skip directive
/// (MTGO/Forge model). While armed for a seat, that human's priority windows
/// are auto-passed EVEN when they hold a meaningful play — that's the point:
/// skip your own dead-but-castable main phase — until the checkpoint arrives
/// or a safety interrupt takes over:
///
/// * **Checkpoint reached** → the window SURFACES (even a dead one — you asked
///   to be stopped there, e.g. to act at end of turn), and the directive
///   disarms.
/// * **Non-empty stack** → the skip pauses and the normal [`AutoPass`] rules
///   decide (a window with a real response surfaces; a dead one auto-passes
///   and the skip resumes once the stack clears). Surfacing disarms.
/// * **Your own declare-attackers while skipping past combat** → declares no
///   attackers automatically when legal; a must-attack creature makes that
///   illegal, which disarms and surfaces the declaration.
/// * **Any other non-priority decision** (declare blockers, a resolution
///   choice, …) → disarms and surfaces. Never skips a real decision.
///
/// Whatever the exit, ANY surfaced decision disarms — the directive is
/// one-shot, never a standing mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassUntil {
    /// Stop at this turn's combat phase (the beginning-of-combat window).
    Combat,
    /// Stop at this turn's end step.
    EndOfTurn,
    /// Stop at this seat's own next turn, skipping the rest of this one and
    /// the opponent's turn.
    MyNextTurn,
}

/// A [`PassUntil`] armed for a seat, remembering the turn it was issued on so
/// the checkpoint test can't wrap around ("this turn's combat" armed after
/// combat degrades to "start of next turn", never a whole extra cycle).
#[derive(Clone, Copy, Debug)]
struct ArmedPassUntil {
    target: PassUntil,
    armed_turn: u32,
}

impl ArmedPassUntil {
    /// Has the skip reached its stop point?
    fn reached(&self, turn: &arcana_core::turn::TurnState, seat: PlayerId) -> bool {
        match self.target {
            // Past the armed turn counts as reached: the backstop that keeps
            // a late-armed directive from skipping into the NEXT cycle.
            PassUntil::Combat =>
                turn.turn_number > self.armed_turn || turn.phase.is_combat(),
            PassUntil::EndOfTurn =>
                turn.turn_number > self.armed_turn || turn.phase.is_ending(),
            PassUntil::MyNextTurn =>
                turn.active_player == seat && turn.turn_number > self.armed_turn,
        }
    }
}

/// When a stop set at a step surfaces the human's priority window there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StopWhen {
    /// No stop: the window is passed.
    #[default]
    Off,
    /// Stop only when the human has a play there ([`has_meaningful_play`]).
    ///
    /// [`has_meaningful_play`]: arcana_core::legal_actions::has_meaningful_play
    WithPlay,
    /// Stop whenever the human gets priority there with more than passing to
    /// choose from (a window with nothing but pass is never surfaced).
    Always,
}

/// The steps a stop can be set at, in turn order, by their wire names.
/// The untap and cleanup steps have no priority, so no stop. Both combat
/// damage steps are "damage".
pub const STOP_STEPS: [&str; 10] = [
    "upkeep", "draw", "main1", "combat", "attackers", "blockers", "damage",
    "endcombat", "main2", "end",
];

/// One human's stops, by step, for their own turn and for an opponent's
/// (the MTGO and Forge model). With the stack empty, the session surfaces
/// the human's priority window only at a step that has a stop: the steps in
/// between pass by, and what the opponent did there is in the log.
///
/// What goes on the stack is decided apart from the steps:
/// * an opponent's spell or activated ability is always shown, once: the
///   window surfaces when the human could respond, and otherwise as a
///   "shown only" window ([`Session::shown_only`]) that a client may pass on
///   its own after a moment;
/// * an opponent's triggered ability surfaces only when the human could
///   respond;
/// * the human's own spells and abilities resolve without a stop.
///
/// The attackers, blockers and damage stops apply only when creatures are
/// attacking. Declarations and choices are decisions, not priority
/// windows, and always surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stops {
    /// Stops on the human's own turn, indexed as [`STOP_STEPS`].
    pub mine: [StopWhen; 10],
    /// Stops on an opponent's turn, indexed as [`STOP_STEPS`].
    pub theirs: [StopWhen; 10],
}

impl Default for Stops {
    /// Your first main phase always; your second, and the window after
    /// blocks in your combat, when you have a play. On their turn, after
    /// they attack, after blocks, and their end step, when you have a play.
    fn default() -> Self {
        use StopWhen::*;
        let mut mine = [Off; 10];
        let mut theirs = [Off; 10];
        mine[2] = Always;
        mine[5] = WithPlay;
        mine[8] = WithPlay;
        theirs[4] = WithPlay;
        theirs[5] = WithPlay;
        theirs[9] = WithPlay;
        Self { mine, theirs }
    }
}

impl Stops {
    /// The [`STOP_STEPS`] index of the current step, or `None` for a step
    /// without priority (untap, cleanup).
    pub fn step_index(turn: &arcana_core::turn::TurnState) -> Option<usize> {
        use arcana_core::turn::Step;
        Some(match turn.step {
            Step::Upkeep => 0,
            Step::Draw => 1,
            Step::Main if turn.phase.is_post_combat_main() => 8,
            Step::Main => 2,
            Step::BeginCombat => 3,
            Step::DeclareAttackers => 4,
            Step::DeclareBlockers => 5,
            Step::CombatDamage | Step::CombatDamageRegular => 6,
            Step::EndCombat => 7,
            Step::End => 9,
            Step::Untap | Step::Cleanup => return None,
        })
    }

    /// The stop at `turn`'s step, on the human's own turn or an opponent's.
    pub fn at(&self, own_turn: bool, turn: &arcana_core::turn::TurnState) -> StopWhen {
        Self::step_index(turn)
            .map_or(StopWhen::Off, |i| if own_turn { self.mine[i] } else { self.theirs[i] })
    }

    /// The wire form: twenty characters, the human's own turn's steps then
    /// an opponent's, in [`STOP_STEPS`] order; `.` no stop, `p` with a play,
    /// `a` always. The default is `..a..p..p.....pp...p`.
    pub fn code(&self) -> String {
        self.mine.iter().chain(&self.theirs).map(|w| match w {
            StopWhen::Off => '.',
            StopWhen::WithPlay => 'p',
            StopWhen::Always => 'a',
        }).collect()
    }

    /// Reads [`code`](Self::code)'s form; `None` for anything else.
    pub fn from_code(code: &str) -> Option<Self> {
        let each: Vec<StopWhen> = code.chars().map(|c| match c {
            '.' => Some(StopWhen::Off),
            'p' => Some(StopWhen::WithPlay),
            'a' => Some(StopWhen::Always),
            _ => None,
        }).collect::<Option<_>>()?;
        if each.len() != 20 {
            return None;
        }
        let mut s = Self { mine: [StopWhen::Off; 10], theirs: [StopWhen::Off; 10] };
        s.mine.copy_from_slice(&each[..10]);
        s.theirs.copy_from_slice(&each[10..]);
        Some(s)
    }
}

/// An interactive session over one game. Borrows the registry for its lifetime.
pub struct Session<'a> {
    state: GameState,
    yld: EngineYield,
    registry: &'a CardRegistry,
    seats: Vec<Seat>,
    record: GameRecord,
    /// What the opponent(s) did since the human last acted: notable bot actions
    /// from the most recent [`Self::advance`], each as `(player, description)`.
    /// Descriptions are rendered AT APPLY TIME (the engine re-ids objects on zone
    /// change, so the id is stale by the time the frontend would render it) from
    /// the full state — correct since a played/cast/attacking card is public.
    /// Cleared each `advance`; passes and empty declarations are not recorded.
    log: Vec<(PlayerId, String)>,
    /// Per-seat: how that HUMAN's priority windows are surfaced ([`AutoPass`]).
    /// Each defaults to [`AutoPass::Default`] (the smart middle ground); in a
    /// two-human game one player's choice never changes the other's. Bots are
    /// unaffected.
    auto_pass: Vec<AutoPass>,
    /// Per-seat armed "pass until \<phase\>" directive ([`PassUntil`]); `None`
    /// when idle. One-shot: consumed by reaching its checkpoint or by ANY
    /// decision surfacing to that seat.
    pass_until: Vec<Option<ArmedPassUntil>>,
    /// Per-seat [`Stops`], used at the [`AutoPass::Default`] level.
    stops: Vec<Stops>,
    /// Per-seat: the last opponent's stack object shown to that human as a
    /// "shown only" window, so it is shown once, not again after a response.
    shown_top: Vec<Option<arcana_core::objects::ObjectId>>,
    /// Per-seat: whether the window now surfaced to that human was surfaced
    /// only to show an opponent's spell or ability ([`Session::shown_only`]).
    shown_only: Vec<bool>,
    /// Per-seat: the transcript length when a decision was last surfaced to
    /// that human. While it is unchanged the same decision is pending, and
    /// [`Self::advance`] surfaces it again as it was, whatever the settings
    /// say now: a poll, or a change of stops, never passes for the player.
    surfaced_at: Vec<Option<usize>>,
    /// Per-seat: the batch of triggered abilities that human has left in the
    /// engine's order from here on ([`Self::leave_order`]), named by where the
    /// scan for the next batch starts.
    order_left: Vec<Option<usize>>,
    /// Every ability put on the stack, in order, as it was when it arrived:
    /// whose, from what, and its text. A bot's ability often resolves before
    /// any human is asked anything; this is how a table can still show it.
    /// Kept for the whole game; a reader keeps its own place in it.
    abilities: Vec<AbilityOnStack>,
}

/// An ability as it went on the stack ([`Session::abilities`]).
#[derive(Clone, Debug)]
pub struct AbilityOnStack {
    /// The stack object, while it is there.
    pub id: arcana_core::objects::ObjectId,
    pub by: PlayerId,
    pub triggered: bool,
    pub text: String,
    /// Its source as it looked then.
    pub card: arcana_core::view::CardView,
}

/// Worth showing in the opponent log: not a pass, not an empty attack/block.
fn is_notable(a: &Action) -> bool {
    match a {
        Action::PassPriority => false,
        Action::DeclareAttackers { attackers } => !attackers.is_empty(),
        Action::DeclareBlockers { blockers } => !blockers.is_empty(),
        // The abilities themselves show on the stack.
        Action::SubmitResolutionChoice { response: ChoiceResponse::NextTrigger { .. }, .. } => false,
        _ => true,
    }
}

/// A decision the engine can resolve without prompting: a single legal action,
/// "nothing to do but pass" (only pass/concede → pass), or a forced resolution
/// choice with a single legal response (e.g. the only legal target is the
/// opponent — don't make the player click the one option). Applied to humans AND
/// bots so neither is pestered with non-decisions. Concede never counts as a real
/// option here (it's always available, never forced).
fn auto_action(legal: &[Action]) -> Option<Action> {
    if legal.len() <= 1 {
        return legal.first().cloned();
    }
    if legal.iter().all(|a| matches!(a, Action::PassPriority | Action::Concede)) {
        return legal.iter().find(|a| matches!(a, Action::PassPriority)).cloned();
    }
    // A pending resolution choice always offers Concede alongside the responses;
    // when only ONE response is legal it isn't a decision, so resolve it. (A
    // single optional priority action like one Cast is NOT auto-taken — those
    // come with PassPriority, which is a second non-Concede option.)
    let mut responses = legal.iter().filter(|a| !matches!(a, Action::Concede));
    if let (Some(only), None) = (responses.next(), responses.next()) {
        if matches!(only, Action::SubmitResolutionChoice { .. }) {
            return Some(only.clone());
        }
    }
    None
}

impl<'a> Session<'a> {
    /// Start a game. `seats[p]` controls player `p`; `decks.len()` must equal
    /// `seats.len()`.
    pub fn new(
        decks: Vec<Vec<CardId>>,
        registry: &'a CardRegistry,
        seats: Vec<Seat>,
        seed: u64,
    ) -> Self {
        Self::new_first_player(decks, registry, seats, seed, 0)
    }

    /// Like [`Session::new`] but `first` (a seat index) takes turn 1 — the
    /// play/draw choice. `first == 0` is exactly [`Session::new`].
    pub fn new_first_player(
        decks: Vec<Vec<CardId>>,
        registry: &'a CardRegistry,
        seats: Vec<Seat>,
        seed: u64,
        first: PlayerId,
    ) -> Self {
        assert_eq!(decks.len(), seats.len(), "one seat per deck");
        let record = GameRecord::new(decks.clone(), seed);
        let (state, yld) = new_game_first_player(decks, registry, seed, first);
        let auto_pass = vec![AutoPass::default(); seats.len()];
        let pass_until = vec![None; seats.len()];
        let n = seats.len();
        Self { state, yld, registry, seats, record, log: Vec::new(),
               auto_pass, pass_until, stops: vec![Stops::default(); n],
               shown_top: vec![None; n], shown_only: vec![false; n],
               surfaced_at: vec![None; n], order_left: vec![None; n], abilities: Vec::new() }
    }

    /// Set how `seat`'s priority windows surface (default
    /// [`AutoPass::Default`]); the other seats keep their own. See [`AutoPass`].
    pub fn set_auto_pass(&mut self, seat: PlayerId, level: AutoPass) {
        if let Some(slot) = self.auto_pass.get_mut(seat as usize) {
            *slot = level;
        }
    }

    /// `seat`'s current auto-pass level.
    pub fn auto_pass(&self, seat: PlayerId) -> AutoPass {
        self.auto_pass.get(seat as usize).copied().unwrap_or_default()
    }

    /// Set `seat`'s [`Stops`] (default [`Stops::default`]); the other seats
    /// keep their own.
    pub fn set_stops(&mut self, seat: PlayerId, stops: Stops) {
        if let Some(slot) = self.stops.get_mut(seat as usize) {
            *slot = stops;
        }
    }

    /// `seat`'s current [`Stops`].
    pub fn stops(&self, seat: PlayerId) -> Stops {
        self.stops.get(seat as usize).copied().unwrap_or_default()
    }

    /// Whether the priority window now surfaced to `seat` was surfaced only
    /// to show an opponent's spell or ability: `seat` has nothing to respond
    /// with, and passing is the only real choice. A client may pass it on its
    /// own after a moment. False for every other decision.
    pub fn shown_only(&self, seat: PlayerId) -> bool {
        self.shown_only.get(seat as usize).copied().unwrap_or(false)
    }

    /// Arm (or clear, with `None`) a one-shot [`PassUntil`] skip for `seat`.
    /// Call [`advance`](Self::advance) afterward to let it run; in a
    /// multi-human game the directive persists on the session and consumes
    /// `seat`'s windows as opponents drive the game forward.
    pub fn set_pass_until(&mut self, seat: PlayerId, target: Option<PassUntil>) {
        // A skip asked for at a decision applies to that decision too.
        if let Some(at) = self.surfaced_at.get_mut(seat as usize) {
            *at = None;
        }
        if let Some(slot) = self.pass_until.get_mut(seat as usize) {
            *slot = target.map(|t| ArmedPassUntil {
                target: t,
                armed_turn: self.state.turn.turn_number,
            });
        }
    }

    /// The armed [`PassUntil`] for `seat`, if any — lets a UI show "skipping
    /// to …" and offer a cancel.
    pub fn pass_until(&self, seat: PlayerId) -> Option<PassUntil> {
        self.pass_until.get(seat as usize).copied().flatten().map(|a| a.target)
    }

    /// Whether `seat` is being asked which of its triggered abilities goes on
    /// the stack next (CR 603.3b) with perhaps more to ask after it, so that
    /// [`leave_order`](Self::leave_order) can save a question.
    pub fn may_leave_order(&self, seat: PlayerId) -> bool {
        self.state.pending_choice.as_ref().is_some_and(|c| c.choosing_player == seat
            && matches!(&c.kind, ChoiceKind::NextTrigger { options } if options.iter().map(|o| o.at.len()).sum::<usize>() > 2))
    }

    /// `seat` does not mind the order of these abilities: the engine's own
    /// answers this question and the rest of them. Their modes and targets
    /// are still asked, and so is the order of the next ones that trigger.
    /// Nothing happens unless the question is open. Call
    /// [`advance`](Self::advance) afterward.
    pub fn leave_order(&mut self, seat: PlayerId) {
        if self.may_leave_order(seat) {
            self.order_left[seat as usize] = Some(self.state.trigger_event_cursor);
        }
    }

    /// The current (full, un-projected) game state — for spectator rendering.
    pub fn state(&self) -> &GameState { &self.state }
    /// Whose decision is pending and the actions the engine lists for it, or
    /// `None` once the game is over.
    pub fn pending(&self) -> Option<(PlayerId, &[Action])> {
        match &self.yld {
            EngineYield::PendingDecision { player, legal_actions, .. } => Some((*player, legal_actions)),
            EngineYield::GameOver(_) => None,
        }
    }
    /// The action transcript so far (replayable via `arcana_core::record`).
    pub fn record(&self) -> &GameRecord { &self.record }
    /// What the opponent(s) did during the most recent [`Self::advance`]:
    /// `(player, human-readable description)` for each notable bot action, in
    /// order — for showing the human what just happened.
    pub fn recent_actions(&self) -> &[(PlayerId, String)] { &self.log }

    /// Every ability put on the stack so far this game, oldest first.
    pub fn abilities(&self) -> &[AbilityOnStack] { &self.abilities }

    /// Drive the game through bot + trivial decisions until a human must choose
    /// or the game ends.
    pub fn advance(&mut self) -> Turn {
        self.log.clear();
        loop {
            let (player, legal, context) = match &self.yld {
                EngineYield::GameOver(r) => {
                    let r = r.clone();
                    self.record.result = Some(r.clone());
                    return Turn::GameOver(r);
                }
                EngineYield::PendingDecision { player, legal_actions, context } => {
                    (*player, legal_actions.clone(), context.clone())
                }
            };

            // The human does not mind the order of the rest of this batch.
            if let Some(open) = self.state.pending_choice.as_ref().filter(|c| matches!(c.kind, ChoiceKind::NextTrigger { .. })) {
                if self.order_left[player as usize] == Some(self.state.trigger_event_cursor) {
                    let id = open.id;
                    self.apply_internal(Action::SubmitResolutionChoice { id, response: ChoiceResponse::NextTrigger { pick: 0 } });
                    continue;
                }
            }

            // The decision last surfaced to this human is still pending: surface
            // it again as it was.
            let pending = self.record.actions.len();
            if matches!(self.seats[player as usize], Seat::Human)
                && self.surfaced_at[player as usize] == Some(pending)
            {
                return Turn::AwaitingHuman {
                    player,
                    view: project(&self.state, player),
                    legal,
                    context,
                };
            }

            // An opponent's spell or activated ability not yet shown to a HUMAN
            // is shown, even when passing is all there is to do: otherwise a
            // player with no response never sees it ([`Stops`]). Not while an
            // armed skip is passing for them.
            let mut shown_only = false;
            if matches!(self.seats[player as usize], Seat::Human)
                && self.pass_until[player as usize].is_none()
                && legal.iter().any(|a| matches!(a, Action::PassPriority))
                && !arcana_core::legal_actions::has_meaningful_play(
                    &self.state, player, self.registry)
            {
                if let Some(top) = self.state.stack.last() {
                    if top.controller != player && !top.is_triggered()
                        && self.shown_top[player as usize] != Some(top.id)
                    {
                        self.shown_top[player as usize] = Some(top.id);
                        shown_only = true;
                    }
                }
            }

            if let (false, Some(action)) = (shown_only, auto_action(&legal)) {
                // A human's London-mulligan bottoming is offered as a single
                // canonical BottomCards, but it's a real choice (which cards to
                // keep) — surface it instead of auto-resolving. Bots auto-bottom.
                let human_bottoming = matches!(self.seats[player as usize], Seat::Human)
                    && matches!(action, Action::BottomCards(_));
                if !human_bottoming {
                    self.apply_internal(action);
                    continue;
                }
            }

            // Overhaul step 2: an armed "pass until <phase>" skip for this
            // seat. Runs BEFORE the dead-window logic because it passes even
            // windows that hold a meaningful play — that's what "skip my main
            // phase" means. See [`PassUntil`] for the interrupt contract.
            let mut at_checkpoint = false;
            if matches!(self.seats[player as usize], Seat::Human) {
                if let Some(armed) = self.pass_until[player as usize] {
                    if armed.reached(&self.state.turn, player) {
                        // Surface this window even if it's dead — the player
                        // asked to be stopped here. Disarm; fall through.
                        self.pass_until[player as usize] = None;
                        at_checkpoint = true;
                    } else if !self.state.stack.is_empty() {
                        // Something is on the stack: let the normal AutoPass
                        // rules decide this window (a real response surfaces —
                        // and surfacing disarms below). The skip resumes if
                        // the window was dead and the stack clears.
                    } else if matches!(context, DecisionContext::DeclareAttackers) {
                        // Skipping past our own combat: declare no attackers
                        // when that's legal; a must-attack creature makes it
                        // illegal → disarm and surface the declaration.
                        let none = legal.iter().find(|a| matches!(
                            a, Action::DeclareAttackers { attackers } if attackers.is_empty()
                        )).cloned();
                        match none {
                            Some(a) => {
                                self.apply_internal(a);
                                continue;
                            }
                            None => self.pass_until[player as usize] = None,
                        }
                    } else if legal.iter().any(|a| matches!(a, Action::PassPriority)) {
                        self.apply_internal(Action::PassPriority);
                        continue;
                    } else {
                        // A decision the skip can't answer (blockers, a
                        // choice, a cast sub-step): disarm and surface.
                        self.pass_until[player as usize] = None;
                    }
                }
            }

            // A HUMAN's priority window at the default level surfaces only for
            // a reason: a stop at this step, or something an opponent put on
            // the stack ([`Stops`] has the rules). Full control surfaces every
            // window that offers more than passing. Bots are unaffected. Gated
            // on a priority window so it never short-circuits mulligans,
            // combat declarations, or choices. A just-reached PassUntil
            // checkpoint window always surfaces.
            if !shown_only && !at_checkpoint
                && matches!(self.seats[player as usize], Seat::Human)
                && matches!(self.auto_pass[player as usize], AutoPass::Default)
                && legal.iter().any(|a| matches!(a, Action::PassPriority))
            {
                let p = player as usize;
                let can_play = || arcana_core::legal_actions::has_meaningful_play(
                    &self.state, player, self.registry);
                let surface = match self.state.stack.last() {
                    // An armed skip with something on the stack: stop only to
                    // respond. Showing what passes by is not what a skip is for.
                    Some(_) if self.pass_until[p].is_some() => can_play(),
                    Some(top) if top.controller == player => false,
                    // An opponent's object: a spell or activated ability not
                    // yet shown was shown above; otherwise stop to respond.
                    Some(_) => can_play(),
                    None => {
                        let turn = &self.state.turn;
                        let attacking = self.state.combat.as_ref()
                            .is_some_and(|c| !c.attackers.is_empty());
                        let in_combat = matches!(Stops::step_index(turn), Some(4..=6));
                        if in_combat && !attacking {
                            false
                        } else {
                            match self.stops[p].at(turn.active_player == player, turn) {
                                StopWhen::Off => false,
                                StopWhen::WithPlay => can_play(),
                                StopWhen::Always => true,
                            }
                        }
                    }
                };
                if !surface {
                    self.apply_internal(Action::PassPriority);
                    continue;
                }
            }

            // Either surface the human decision or let the bot choose. The match
            // evaluates to the bot's action; the human arm returns early.
            let action = match &mut self.seats[player as usize] {
                Seat::Human => {
                    // Any surfaced decision consumes the seat's PassUntil —
                    // it's a one-shot directive, never a standing mode.
                    self.pass_until[player as usize] = None;
                    self.shown_only[player as usize] = shown_only;
                    self.surfaced_at[player as usize] = Some(self.record.actions.len());
                    // Whatever of the opponent's is on top has now been seen.
                    if let Some(top) = self.state.stack.last().filter(|t| t.controller != player) {
                        self.shown_top[player as usize] = Some(top.id);
                    }
                    return Turn::AwaitingHuman {
                        player,
                        view: project(&self.state, player),
                        legal,
                        context,
                    };
                }
                Seat::Bot(policy) => policy.choose(&self.state, self.registry, player, &legal),
            };
            // Render the description NOW, while the object is still live (apply
            // re-ids it on zone change), and log it only once the action has
            // been applied.
            let desc = is_notable(&action)
                .then(|| render_action(&action, &self.state, self.registry));
            self.apply_internal(action);
            if let Some(desc) = desc {
                self.log.push((player, desc));
            }
        }
    }

    /// Apply the human's chosen `action` (from the most recent `AwaitingHuman`).
    /// Call `advance` afterward to continue. Panics if no decision is pending
    /// or the action is not legal. If the engine panics on the action, the
    /// session is left as it was before the call: same position, same pending
    /// decision, same transcript.
    pub fn apply(&mut self, action: Action) {
        assert!(matches!(self.yld, EngineYield::PendingDecision { .. }),
            "Session::apply called with no pending decision");
        self.apply_internal(action);
    }

    fn apply_internal(&mut self, action: Action) {
        if let Err(why) = self.try_apply(&action) { panic!("illegal action: {why}: {action:?}"); }
    }

    /// [`apply`](Self::apply) for an action that may not be legal, such as
    /// one a player put together or one from a transcript another build wrote.
    /// If it isn't, says why and changes nothing.
    pub fn try_apply(&mut self, action: &Action) -> Result<(), Illegal> {
        // The engine is given a copy of the state and can panic part-way
        // through an action (an engine invariant, a card script). The action
        // is recorded only once it has been applied, so a host that contains
        // the panic still holds the position and the transcript from before.
        let before: Vec<arcana_core::objects::ObjectId> =
            self.state.stack.iter().map(|e| e.id).collect();
        let (s, y) = try_step(&self.state, action.clone(), self.registry)?;
        self.state = s;
        self.yld = y;
        self.record.actions.push(action.clone());
        for e in &self.state.stack {
            if before.contains(&e.id) { continue; }
            let triggered = match &e.kind {
                arcana_core::stack::StackEntryKind::ActivatedAbility { .. } => false,
                arcana_core::stack::StackEntryKind::TriggeredAbility { .. } => true,
                _ => continue,
            };
            let text = arcana_core::render::stack_ability_text(&self.state, self.registry, e).unwrap_or_default();
            // A face-down source is named to nobody (CR 708.2).
            if self.state.objects.get(e.source).is_some_and(|o| o.status.face_down) { continue; }
            self.abilities.push(AbilityOnStack {
                id: e.id, by: e.controller, triggered, text,
                card: arcana_core::view::object_view(&self.state, self.registry, e.source),
            });
        }
        Ok(())
    }

    /// Rebuild game state by replaying a recorded action transcript — the FULL
    /// linear `step` sequence [`advance`](Self::advance) records (auto-passes and
    /// auto-resolutions included), so replay is a plain linear re-run, NOT
    /// advance-then-apply. Construct a fresh session with the SAME decks + seed,
    /// then `replay(record.actions, …)` to resume a persisted game. Stops early if
    /// the transcript ends or the game ends (a well-formed transcript keeps one
    /// decision pending between actions). `asks_order` is the transcript's
    /// ([`GameRecord::asks_order`]); an older one gets the answers it lacks
    /// ([`Catchup`]). Panics on a move that is not legal: for a transcript
    /// another build may have written, make each move with
    /// [`try_apply`](Self::try_apply).
    pub fn replay(&mut self, actions: &[Action], asks_order: bool) {
        let mut catchup = Catchup::new(asks_order);
        for a in actions {
            while let Some(first) = catchup.missing(&self.state) { self.apply_internal(first); }
            if !matches!(self.yld, EngineYield::PendingDecision { .. }) {
                break;
            }
            self.apply_internal(catchup.renumber(a));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::RandomStatePolicy;

    /// `new_first_player(first)` puts that seat on the play: it takes the opening
    /// mulligan decision (turn 1), and `first == 0` is the default.
    #[test]
    fn first_player_choice_starts_the_chosen_seat() {
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        for first in [0u8, 1] {
            let seats = vec![Seat::Human, Seat::Human];
            let mut s = Session::new_first_player(
                vec![deck.clone(), deck.clone()], &reg, seats, 3, first);
            // The chosen seat owns turn 1 (the definitive "on the play" signal —
            // holds even when a bot's mulligan auto-resolves in the solo path).
            assert_eq!(s.state().turn.active_player, first,
                "seat {first} chosen → owns turn 1");
            // …and its mulligan is the first decision surfaced.
            match s.advance() {
                Turn::AwaitingHuman { player, .. } =>
                    assert_eq!(player, first, "seat {first} on the play acts first"),
                Turn::GameOver(_) => panic!("game shouldn't be over at the opening mulligan"),
            }
        }
    }

    /// A scripted "human" (progress-biased: keep mulligans, never concede, first
    /// real action) drives a Session against a bot to completion — validates the
    /// advance/apply core end-to-end without real I/O.
    #[test]
    fn scripted_human_vs_bot_completes() {
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let seats = vec![Seat::Human, Seat::Bot(Box::new(RandomStatePolicy::new(2)))];
        let mut session = Session::new(vec![deck.clone(), deck], &reg, seats, 42);

        let mut human_decisions = 0;
        let mut guard = 0;
        let result = loop {
            guard += 1;
            assert!(guard < 100_000, "session failed to terminate");
            match session.advance() {
                Turn::GameOver(r) => break r,
                Turn::AwaitingHuman { legal, player, .. } => {
                    human_decisions += 1;
                    assert_eq!(player, 0, "only P0 is human");
                    assert!(legal.len() >= 2, "trivial decisions should be auto-resolved");
                    // Pick: keep a mulligan, else first non-concede.
                    let pick = legal.iter()
                        .position(|a| matches!(a, Action::MulliganKeep))
                        .or_else(|| legal.iter().position(|a| !a.is_concede()))
                        .unwrap_or(0);
                    session.apply(legal[pick].clone());
                }
            }
        };
        let _ = result;
        assert!(human_decisions > 0, "the human should have faced real decisions");
        // The transcript replays (record was populated + result set).
        assert!(session.record().result.is_some());
        assert!(!session.record().actions.is_empty());
    }

    /// A forced resolution choice with a single legal response (only the
    /// opponent is a legal target) auto-resolves; with two options it doesn't.
    #[test]
    fn single_forced_choice_auto_resolves() {
        use arcana_core::actions::ChoiceResponse;
        let one = vec![
            Action::SubmitResolutionChoice { id: 1, response: ChoiceResponse::YesNo { answer: true } },
            Action::Concede,
        ];
        assert!(matches!(auto_action(&one), Some(Action::SubmitResolutionChoice { .. })),
            "a lone forced choice is resolved, not surfaced");

        let two = vec![
            Action::SubmitResolutionChoice { id: 1, response: ChoiceResponse::YesNo { answer: true } },
            Action::SubmitResolutionChoice { id: 1, response: ChoiceResponse::YesNo { answer: false } },
            Action::Concede,
        ];
        assert!(auto_action(&two).is_none(), "a real choice with two options is surfaced");

        // An optional priority action (one Cast + Pass + Concede) is NOT auto-taken.
        let prio = vec![Action::PassPriority, Action::Concede];
        assert!(matches!(auto_action(&prio), Some(Action::PassPriority)));
    }

    /// Auto-pass (default on) must never surface a "dead" priority window — one
    /// where the human has nothing to do but pass or tap mana with nothing to
    /// spend it on. Such windows genuinely occur (proven by the full-control
    /// run), so auto-pass is doing real work, not a no-op.
    #[test]
    fn auto_pass_skips_dead_priority_windows() {
        use arcana_core::legal_actions::has_meaningful_play;

        // Returns whether any *surfaced* priority window had no meaningful play.
        fn run(level: AutoPass) -> bool {
            let reg = arcana_cards::build_catalog();
            let deck = crate::deckeval::sample_deck(&reg, 7);
            let seats = vec![Seat::Human, Seat::Human];
            let mut session = Session::new(vec![deck.clone(), deck], &reg, seats, 7);
            session.set_auto_pass(0, level);
            session.set_auto_pass(1, level);
            // Only "with a play" stops: an "always" stop surfaces a window
            // without a play by request.
            let smart = Stops::from_code("..p..p..p.....pp...p").unwrap();
            session.set_stops(0, smart);
            session.set_stops(1, smart);

            let mut saw_dead = false;
            let mut guard = 0;
            loop {
                guard += 1;
                assert!(guard < 100_000, "session must terminate");
                match session.advance() {
                    Turn::GameOver(_) => break,
                    Turn::AwaitingHuman { legal, player, .. } => {
                        let is_priority = legal.iter().any(|a| matches!(a, Action::PassPriority));
                        if is_priority && !session.shown_only(player)
                            && !has_meaningful_play(session.state(), player, &reg)
                        {
                            saw_dead = true;
                        }
                        // Develop where possible, else pass; keep mulligans.
                        let pick = legal.iter()
                            .position(|a| matches!(a, Action::MulliganKeep))
                            .or_else(|| legal.iter().position(|a|
                                matches!(a, Action::PlayLand { .. } | Action::CastSpell { .. })))
                            .or_else(|| legal.iter().position(|a| matches!(a, Action::PassPriority)))
                            .unwrap_or(0);
                        session.apply(legal[pick].clone());
                    }
                }
            }
            saw_dead
        }

        assert!(run(AutoPass::FullControl),
            "full control must surface at least one no-play window");
        assert!(!run(AutoPass::Default),
            "the default must never surface a no-play priority window");
    }

    /// Two humans, two levels: each seat's windows follow its OWN level. The
    /// full-control seat is stopped at dead windows while the default seat in
    /// the same game never is — tried both ways round, so a shared level
    /// (either seat's choice applying to both) fails one of them.
    #[test]
    fn auto_pass_level_is_per_seat() {
        use arcana_core::legal_actions::has_meaningful_play;
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);

        // Dead priority windows surfaced to each seat, under the given levels.
        let run = |levels: [AutoPass; 2]| -> [usize; 2] {
            let seats = vec![Seat::Human, Seat::Human];
            let mut session = Session::new(vec![deck.clone(), deck.clone()], &reg, seats, 7);
            session.set_auto_pass(0, levels[0]);
            session.set_auto_pass(1, levels[1]);
            assert_eq!([session.auto_pass(0), session.auto_pass(1)], levels);
            let smart = Stops::from_code("..p..p..p.....pp...p").unwrap();
            session.set_stops(0, smart);
            session.set_stops(1, smart);
            let mut dead = [0usize; 2];
            let mut guard = 0;
            loop {
                guard += 1;
                assert!(guard < 100_000, "session must terminate");
                match session.advance() {
                    Turn::GameOver(_) => break,
                    Turn::AwaitingHuman { legal, player, .. } => {
                        let is_priority = legal.iter().any(|a| matches!(a, Action::PassPriority));
                        if is_priority && !session.shown_only(player)
                            && !has_meaningful_play(session.state(), player, &reg)
                        {
                            dead[player as usize] += 1;
                        }
                        let pick = legal.iter()
                            .position(|a| matches!(a, Action::MulliganKeep))
                            .or_else(|| legal.iter().position(|a|
                                matches!(a, Action::PlayLand { .. } | Action::CastSpell { .. })))
                            .or_else(|| legal.iter().position(|a| matches!(a, Action::PassPriority)))
                            .unwrap_or(0);
                        session.apply(legal[pick].clone());
                    }
                }
            }
            dead
        };

        let (full, default) = (AutoPass::FullControl, AutoPass::Default);
        let dead = run([full, default]);
        assert!(dead[0] > 0, "seat 0 chose full control and is stopped at dead windows");
        assert_eq!(dead[1], 0, "seat 1 kept the default; seat 0's choice must not reach it");
        let dead = run([default, full]);
        assert_eq!(dead[0], 0, "seat 0 kept the default; seat 1's choice must not reach it");
        assert!(dead[1] > 0, "seat 1 chose full control and is stopped at dead windows");
    }

    /// Overhaul step 2: "pass until <phase>" skips windows the player COULD
    /// act in (that's the point — the human below holds castable Bolts the
    /// whole way), stops at the first window at-or-after the checkpoint, and
    /// disarms once consumed. With an instant in hand the engine yields the
    /// combat/end-step windows, so the stops land EXACTLY on the checkpoint;
    /// with nothing to do there the engine never yields such a window and the
    /// stop degrades to the next real one (consistent with the no-false-stop
    /// model — never present a decision-less halt).
    #[test]
    fn pass_until_skips_to_the_checkpoint_and_disarms() {
        use arcana_core::turn::{Phase, Step};
        let reg = arcana_cards::build_catalog();
        let find = |n: &str| reg.iter()
            .find(|(_, d)| reg.interner().resolve(d.name) == Some(n))
            .map(|(id, _)| id)
            .unwrap_or_else(|| panic!("{n} in catalog"));
        let mountain = find("Mountain");
        let bolt = find("Lightning Bolt");
        // Human: Bolts to hold up (meaningful play at every window, so the
        // engine yields the checkpoint windows). Bot: all lands (can't win,
        // so the skip-my-next-turn run can't be cut short by a loss).
        let human_deck: Vec<CardId> = std::iter::repeat(mountain).take(24)
            .chain(std::iter::repeat(bolt).take(36)).collect();
        let bot_deck: Vec<CardId> = vec![mountain; 60];

        // Drive to the human's turn-1 main-phase window AFTER a land drop
        // (so a Bolt is genuinely castable from then on), then arm + advance.
        let run = |target: PassUntil| {
            let seats = vec![Seat::Human, Seat::Bot(Box::new(
                crate::search::RandomStatePolicy::new(11)))];
            let mut session = Session::new(
                vec![human_deck.clone(), bot_deck.clone()], &reg, seats, 7);
            let mut guard = 0;
            loop {
                guard += 1;
                assert!(guard < 10_000, "must reach the post-land main window");
                match session.advance() {
                    Turn::GameOver(r) => panic!("game ended during setup: {r:?}"),
                    Turn::AwaitingHuman { legal, .. } => {
                        if let Some(i) = legal.iter()
                            .position(|a| matches!(a, Action::MulliganKeep)) {
                            session.apply(legal[i].clone());
                            continue;
                        }
                        if let Some(i) = legal.iter()
                            .position(|a| matches!(a, Action::PlayLand { .. })) {
                            session.apply(legal[i].clone());
                            continue;
                        }
                        let t = &session.state().turn;
                        assert!(t.active_player == 0 && t.phase.is_pre_combat_main(),
                            "setup should still be in our first main");
                        break;
                    }
                }
            }
            let armed_turn = session.state().turn.turn_number;
            session.set_pass_until(0, Some(target));
            match session.advance() {
                Turn::GameOver(r) => panic!("mono-land bot can't end the game: {r:?}"),
                Turn::AwaitingHuman { player, .. } => {
                    assert_eq!(player, 0, "the bot never surfaces");
                    assert_eq!(session.pass_until(0), None,
                        "surfacing a decision must disarm the directive");
                    (session.state().turn.clone(), armed_turn)
                }
            }
        };

        // Castable Bolt in hand → the engine yields the exact checkpoint
        // windows, so each stop lands precisely.
        let (t, armed) = run(PassUntil::Combat);
        assert_eq!((t.turn_number, t.phase), (armed, Phase::Combat),
            "stopped at this turn's combat");
        let (t, armed) = run(PassUntil::EndOfTurn);
        assert_eq!((t.turn_number, t.phase, t.step), (armed, Phase::Ending, Step::End),
            "stopped at this turn's end step");
        let (t, armed) = run(PassUntil::MyNextTurn);
        assert!(t.active_player == 0 && t.turn_number > armed,
            "stopped on our own later turn (got t{} ap={})", t.turn_number, t.active_player);
    }

    /// A scripted human that DEVELOPS (plays lands/spells) and ATTACKS, building
    /// its combat declarations via the `arcana_core::combat` incremental helpers
    /// against the engine's real enumerated legal lists. Validates that a built
    /// "attack with everything" declaration always matches a legal action, and
    /// that block-with-nothing always matches — the combat-UX path end-to-end.
    #[test]
    fn scripted_human_develops_and_attacks() {
        use arcana_core::combat::{attacker_options, match_attack, match_block, AttackerDeclaration};
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);

        // The human dispatches on the actual legal-action SHAPES (exactly like
        // the CLI frontend), not the DecisionContext — so the test exercises the
        // real "build attack/block, match to a legal action" path through the
        // Session. For non-combat decisions it takes any REAL action (like the
        // random bot: tap lands for mana, play lands, cast — passive land-only
        // play never generates mana, so never develops creatures, so never
        // attacks). Whenever a DeclareAttackers decision arises the build MUST
        // match (the `.expect`); the "attacks happened" check spans seeds.
        let mut total_attacks = 0;
        for seed in 0u64..6 {
            let seats = vec![Seat::Human, Seat::Bot(Box::new(RandomStatePolicy::new(seed * 7 + 1)))];
            let mut session = Session::new(vec![deck.clone(), deck.clone()], &reg, seats, seed);
            let mut guard = 0;
            loop {
                guard += 1;
                assert!(guard < 200_000, "session failed to terminate");
                let legal = match session.advance() {
                    Turn::GameOver(_) => break,
                    Turn::AwaitingHuman { legal, .. } => legal,
                };
                let action = if legal.iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
                    let decls: Vec<AttackerDeclaration> = attacker_options(&legal).iter()
                        .map(|(id, defs)| AttackerDeclaration { attacker: *id, defending: defs[0] })
                        .collect();
                    let action = match_attack(&legal, &decls)
                        .expect("an attack-with-everything build must match a legal declaration");
                    if !decls.is_empty() { total_attacks += 1; }
                    action
                } else if legal.iter().any(|a| matches!(a, Action::DeclareBlockers { .. })) {
                    match_block(&legal, &[]).expect("block-with-nothing must be legal")
                } else {
                    // Any real action (tap mana / play land / cast), else pass.
                    legal.iter()
                        .find(|a| !matches!(a, Action::PassPriority | Action::Concede | Action::MulliganAgain))
                        .or_else(|| legal.iter().find(|a| matches!(a, Action::PassPriority)))
                        .cloned().unwrap_or_else(|| legal[0].clone())
                };
                session.apply(action);
            }
        }
        assert!(total_attacks > 0, "expected the human to declare attackers in some game");
    }

    /// Repro for "can't declare attackers/blockers under Full control": Full
    /// control surfaces EXTRA (dead) priority windows, but combat declarations
    /// are not priority windows, so they must still surface. If the human can
    /// attack under the default they must be able to under full control too.
    #[test]
    fn full_control_still_surfaces_combat_declarations() {
        // Full control surfaces EXTRA (dead) priority windows, but combat
        // declarations are not priority windows, so they must still surface.
        // Pass dead mana-only windows (like tapping Space in the UI) instead
        // of burning all lands during upkeep/draw before main phase.
        use arcana_core::combat::{attacker_options, match_attack, match_block, AttackerDeclaration};
        use arcana_core::legal_actions::has_meaningful_play;
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let mut total_attacks = 0;
        let mut dead_windows = 0;
        for seed in 0u64..6 {
            let seats = vec![Seat::Human, Seat::Bot(Box::new(RandomStatePolicy::new(seed*7+1)))];
            let mut session = Session::new(vec![deck.clone(), deck.clone()], &reg, seats, seed);
            session.set_auto_pass(0, AutoPass::FullControl);
            let mut guard = 0;
            loop {
                guard += 1; assert!(guard < 400_000, "session must terminate");
                let legal = match session.advance() {
                    Turn::GameOver(_) => break,
                    Turn::AwaitingHuman { legal, .. } => legal,
                };
                let is_dead_priority = legal.iter().any(|a| matches!(a, Action::PassPriority))
                    && !has_meaningful_play(session.state(), 0, &reg);
                let action = if legal.iter().any(|a| matches!(a, Action::DeclareAttackers{..})) {
                    let decls: Vec<AttackerDeclaration> = attacker_options(&legal).iter()
                        .map(|(id,defs)| AttackerDeclaration{attacker:*id,defending:defs[0]}).collect();
                    if !decls.is_empty() { total_attacks += 1; }
                    match_attack(&legal,&decls).expect("attack build must match a legal action")
                } else if legal.iter().any(|a| matches!(a, Action::DeclareBlockers{..})) {
                    match_block(&legal,&[]).expect("block-with-nothing must be legal")
                } else if is_dead_priority {
                    dead_windows += 1;
                    Action::PassPriority
                } else {
                    legal.iter()
                        .find(|a| !matches!(a, Action::PassPriority | Action::Concede | Action::MulliganAgain))
                        .or_else(|| legal.iter().find(|a| matches!(a, Action::PassPriority)))
                        .cloned().unwrap_or_else(|| legal[0].clone())
                };
                session.apply(action);
            }
        }
        assert!(dead_windows > 0, "full control must surface dead priority windows");
        assert!(total_attacks > 0, "the human must be able to attack under full control");
    }

    /// All-bot seats: advance() runs the whole game with no human stop.
    #[test]
    fn all_bots_runs_to_completion() {
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 3);
        let seats = vec![
            Seat::Bot(Box::new(RandomStatePolicy::new(1))),
            Seat::Bot(Box::new(RandomStatePolicy::new(2))),
        ];
        let mut session = Session::new(vec![deck.clone(), deck], &reg, seats, 7);
        match session.advance() {
            Turn::GameOver(_) => {}
            Turn::AwaitingHuman { .. } => panic!("no human seats — should not await"),
        }
    }

    #[test]
    fn stops_read_and_write_their_code() {
        assert_eq!(Stops::default().code(), "..a..p..p.....pp...p");
        let every = Stops::from_code("aaaaaaaaaapppppppppp").unwrap();
        assert_eq!(every.mine, [StopWhen::Always; 10]);
        assert_eq!(every.theirs, [StopWhen::WithPlay; 10]);
        assert_eq!(Stops::from_code(&every.code()), Some(every));
        assert_eq!(Stops::from_code("..a.."), None, "too short");
        assert_eq!(Stops::from_code("..x..p..p.....pp...p"), None, "unknown mark");
    }

    /// A human who could cast a Bolt at every window (the old default stopped
    /// at each one) is stopped, with the stack empty, only at the steps that
    /// have a stop. Every step marked "always" stops there even so.
    #[test]
    fn a_human_is_stopped_only_at_steps_with_a_stop() {
        let reg = arcana_cards::build_catalog();
        let find = |n: &str| reg.iter()
            .find(|(_, d)| reg.interner().resolve(d.name) == Some(n))
            .map(|(id, _)| id)
            .unwrap_or_else(|| panic!("{n} in catalog"));
        let (mountain, bolt) = (find("Mountain"), find("Lightning Bolt"));
        let human: Vec<CardId> = std::iter::repeat(mountain).take(30)
            .chain(std::iter::repeat(bolt).take(30)).collect();
        let bot: Vec<CardId> = vec![mountain; 60];

        // The steps (own turn?, STOP_STEPS index) where seat 0 was stopped
        // with the stack empty, over the first eight turns.
        let run = |stops: Stops| {
            let seats = vec![Seat::Human, Seat::Bot(Box::new(crate::search::RandomStatePolicy::new(5)))];
            let mut session = Session::new(vec![human.clone(), bot.clone()], &reg, seats, 11);
            session.set_stops(0, stops);
            let mut seen = std::collections::BTreeSet::new();
            while session.state().turn.turn_number <= 8 {
                let Turn::AwaitingHuman { legal, .. } = session.advance() else { break };
                let state = session.state();
                if legal.iter().any(|a| matches!(a, Action::PassPriority)) && state.stack.is_empty() {
                    let i = Stops::step_index(&state.turn).expect("a step with priority");
                    seen.insert((state.turn.active_player == 0, i));
                }
                // Keep the hand, hold the Bolts: play lands, otherwise pass.
                let pick = legal.iter().position(|a| matches!(a, Action::MulliganKeep))
                    .or_else(|| legal.iter().position(|a| matches!(a, Action::PlayLand { .. })))
                    .or_else(|| legal.iter().position(|a| matches!(a, Action::PassPriority)))
                    .unwrap_or(0);
                session.apply(legal[pick].clone());
            }
            seen
        };

        let default = Stops::default();
        let seen = run(default);
        assert!(!seen.is_empty());
        for &(own, i) in &seen {
            let when = if own { default.mine[i] } else { default.theirs[i] };
            assert_ne!(when, StopWhen::Off,
                "stopped at {} of {} turn, which has no stop", STOP_STEPS[i], if own { "its own" } else { "their" });
        }
        assert!(seen.contains(&(true, 2)), "the first main phase is a stop: {seen:?}");
        assert!(seen.contains(&(false, 9)), "their end step, holding a Bolt: {seen:?}");

        let every = run(Stops::from_code("aaaaaaaaaaaaaaaaaaaa").unwrap());
        for (own, i) in [(true, 0), (true, 1), (false, 0), (false, 1), (false, 3)] {
            assert!(every.contains(&(own, i)),
                "an \"always\" stop at {} of {} turn stops there: {every:?}",
                STOP_STEPS[i], if own { "its own" } else { "their" });
        }
    }

    /// An opponent's spell is shown to a human who cannot respond to it, once,
    /// as a "shown only" window with that spell on top of the stack; without
    /// a response it would otherwise pass by unseen.
    #[test]
    fn an_opponents_spell_is_shown_once_to_a_human_who_cannot_respond() {
        let reg = arcana_cards::build_catalog();
        let find = |n: &str| reg.iter()
            .find(|(_, d)| reg.interner().resolve(d.name) == Some(n))
            .map(|(id, _)| id)
            .unwrap_or_else(|| panic!("{n} in catalog"));
        let (forest, bears) = (find("Forest"), find("Grizzly Bears"));
        let bot: Vec<CardId> = std::iter::repeat(forest).take(24)
            .chain(std::iter::repeat(bears).take(36)).collect();
        // The human has lands only: nothing to respond with, ever.
        let human: Vec<CardId> = vec![forest; 60];
        // A bot that casts what it can: a spell, else a land, else, in its
        // main phase, mana (a pool empties as each step ends).
        struct Caster;
        impl crate::search::StatePolicy for Caster {
            fn choose(&mut self, state: &GameState, _: &CardRegistry, _: PlayerId, legal: &[Action]) -> Action {
                let main = state.turn.phase.is_main();
                let first = |f: &dyn Fn(&Action) -> bool| legal.iter().find(|a| f(a)).cloned();
                first(&|a| matches!(a, Action::MulliganKeep | Action::CastSpell { .. }))
                    .or_else(|| first(&|a| matches!(a, Action::PlayLand { .. })))
                    .or_else(|| first(&|a| main && matches!(a, Action::ActivateAbility { .. })))
                    .or_else(|| first(&|a| matches!(a, Action::PassPriority)))
                    .unwrap_or_else(|| legal.iter().find(|a| !a.is_concede()).unwrap_or(&legal[0]).clone())
            }
        }
        let seats = vec![Seat::Human, Seat::Bot(Box::new(Caster))];
        let mut session = Session::new(vec![human, bot], &reg, seats, 21);
        let mut shown = Vec::new();
        while session.state().turn.turn_number <= 10 {
            let Turn::AwaitingHuman { legal, .. } = session.advance() else { break };
            if session.shown_only(0) {
                let top = session.state().stack.last().expect("something is shown");
                assert_eq!(top.controller, 1, "only the opponent's objects are shown");
                assert!(!top.is_triggered(), "a trigger is shown only to respond to it");
                assert!(!shown.contains(&top.id), "each is shown once");
                shown.push(top.id);
                // Asked again (a poll), the session shows the same window,
                // and does not pass it for the player.
                let again = session.advance();
                assert!(matches!(again, Turn::AwaitingHuman { player: 0, .. }));
                assert!(session.shown_only(0), "still shown");
                assert_eq!(session.state().stack.last().map(|t| t.id), shown.last().copied());
            }
            let pick = legal.iter().position(|a| matches!(a, Action::MulliganKeep))
                .or_else(|| legal.iter().position(|a| matches!(a, Action::PlayLand { .. })))
                .or_else(|| legal.iter().position(|a| matches!(a, Action::PassPriority)))
                .unwrap_or(0);
            session.apply(legal[pick].clone());
        }
        assert!(!shown.is_empty(), "the bot cast a Grizzly Bears in ten turns, and it was shown");
    }
}
