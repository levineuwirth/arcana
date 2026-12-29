// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Setting a scenario up and playing it through.
//!
//! Moves go through [`legal_actions`], as any other host's do: a move is
//! legal if the engine lists it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use arcana_core::actions::{
    Action, AdditionalCostPayment, CardDestination, CastModifier, ChoiceAction, ChoiceFollowUp,
    ChoiceKind, ChoiceResponse, OptionalPaymentKind, WaitingTrigger,
};
use arcana_core::combat::DefendingEntity;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::GameEvent;
use arcana_core::layers::Duration;
use arcana_core::legal_actions::{auto_tap_for, auto_tap_ways, check_action, is_mana_activation, legal_actions};
use arcana_core::mana::ManaCost;
use arcana_core::priority::SpecialAction;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::replacement::ReplacementDuration;
use arcana_core::stack::{ModeChoice, StackEntryKind};
use arcana_core::state::{GameResult, GameState};
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetSelection};
use arcana_core::triggers::{PendingTrigger, TriggerCondition};
use arcana_core::turn::{Phase, Step as TurnStep};
use arcana_core::types::{Color, CounterKind, ManaColor, PlayerId, SupertypeSet, TriggerId, TypeLine};
use arcana_core::zones::Zone;
use serde_yaml_ng::{Mapping, Value};

use crate::answers::{Answers, Pick, PICKS};
use crate::expected::{NEVER_ASKED, WANTING};
use crate::printed::{self, Printed};
use crate::scenario::{item_spec, starts, Act, Play, Script, Step, PLAYERS};
use crate::tokens;

/// Why a scenario stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The engine did something other than what the scenario says.
    Fail(String),
    /// The engine asked something the scenario does not answer.
    Prompt(String),
    /// This crate cannot do what the scenario asks.
    Unsupported(String),
}
use Stop::{Fail, Prompt, Unsupported};

type Result<T = ()> = std::result::Result<T, Stop>;

/// How a scenario that ran to its end came out.
#[derive(Clone, Debug, Default)]
pub struct Checked {
    /// Assertions and refusals that held.
    pub held: usize,
    /// Assertions this crate cannot check, and answers the engine never
    /// asked for.
    pub unchecked: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Declaring { Attackers, Blockers, Damage }

/// How many sets of mana abilities [`Game::can_ever`] tries before it gives
/// up: twelve lands with one ability each are 4,096.
const WAYS_TRIED: usize = 4096;

struct Game<'a> {
    state: GameState,
    registry: &'a CardRegistry,
    /// Every id each label has had, the current one last (CR 400.7).
    labels: HashMap<String, Vec<ObjectId>>,
    events_seen: usize,
    unchecked: BTreeSet<String>,
    answers: [Answers; 2],
    /// The setup gives the opening hands, so nobody is asked about them.
    hands_kept: bool,
    /// Whose triggered abilities went on the stack in this step, and of what.
    arrived: Vec<(PlayerId, ObjectId)>,
    /// Which ability a line of a permanent's text is, where an order said.
    lines: HashMap<(ObjectId, u64), TriggerId>,
}

/// Plays `script`. `Err` carries the index and name of the step it stopped at.
pub fn play(script: &Script, registry: &CardRegistry)
    -> std::result::Result<Checked, (String, Stop)>
{
    let mut game = Game::set_up(&script.setup, registry).map_err(|e| ("setup".to_string(), e))?;
    let mut held = 0;
    for (n, step) in script.steps.iter().enumerate() {
        let at = || format!("step {n} {}", step.act.name());
        if !game.step(step).map_err(|e| (at(), e))? {
            return Err((at(), Fail(format!("refused a legal move: {:?}", step.act))));
        }
        if matches!(step.act, Act::Expect(_) | Act::Illegal(_)) { held += 1; }
    }
    Ok(Checked { held, unchecked: game.unchecked })
}

fn player(name: &str) -> Option<PlayerId> {
    PLAYERS.iter().position(|p| *p == name).map(|i| i as PlayerId)
}

fn keyword(name: &str) -> Option<KeywordAbility> {
    use KeywordAbility as K;
    Some(match name {
        "flying" => K::Flying,
        "first strike" => K::FirstStrike,
        "double strike" => K::DoubleStrike,
        "deathtouch" => K::Deathtouch,
        "haste" => K::Haste,
        "hexproof" => K::Hexproof,
        "indestructible" => K::Indestructible,
        "lifelink" => K::Lifelink,
        "menace" => K::Menace,
        "reach" => K::Reach,
        "trample" => K::Trample,
        "vigilance" => K::Vigilance,
        "flash" => K::Flash,
        "defender" => K::Defender,
        "shroud" => K::Shroud,
        "prowess" => K::Prowess,
        _ => return None,
    })
}

fn color(name: &str) -> Option<Color> {
    Some(match name {
        "white" => Color::White,
        "blue" => Color::Blue,
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        _ => return None,
    })
}

/// `ObjectOrPlayer` folded into the plain choice it stands for.
fn plain(t: &TargetChoice) -> TargetChoice {
    match t {
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(i)) => TargetChoice::Object(*i),
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) => TargetChoice::Player(*p),
        other => other.clone(),
    }
}

/// Does `selection` aim at what the labels stand for? `None` when the
/// scenario leaves the targets open.
///
/// The labels go to the clauses in the card's order, to each as many as the
/// selection has targets for it. Inside a clause they fit in any order: the
/// targets of one "target" are chosen together and have none (CR 601.2c,
/// 115.3), and the engine offers each set of them once.
fn aims_at(selection: &TargetSelection, wanted: &Option<Vec<Vec<TargetChoice>>>) -> bool {
    let Some(wanted) = wanted else { return true };
    if selection.targets.len() != wanted.len() { return false; }
    if selection.clause_lengths.is_empty() {
        return selection.targets.iter().zip(wanted).all(|(t, label)| label.contains(&plain(t)));
    }
    let (mut targets, mut labels) = (&selection.targets[..], &wanted[..]);
    selection.clause_lengths.iter().all(|&n| {
        let (mine, my_labels);
        (mine, targets) = targets.split_at(n as usize);
        (my_labels, labels) = labels.split_at(n as usize);
        pair_up(mine, my_labels.iter().collect())
    })
}

/// Do the first modes of a spell's text get as many targets as the scenario
/// gives them? `modes` has each mode's number of "target"s and the labels it
/// is given. Without this a target could pass for that of the next mode.
fn shares(selection: &TargetSelection, modes: &[(usize, usize)]) -> bool {
    if selection.clause_lengths.is_empty() {
        return modes.iter().all(|(clauses, labels)| clauses == labels);
    }
    let mut lengths = selection.clause_lengths.iter().map(|&n| n as usize);
    modes.iter().all(|&(clauses, labels)| lengths.by_ref().take(clauses).sum::<usize>() == labels)
}

/// The modes a cast chooses, in the card file's order.
fn chosen_modes(modes: &[ModeChoice]) -> Vec<usize> {
    modes.iter().flat_map(|m| m.mode_indices.iter().copied()).collect()
}

/// Can every target have a label of its own?
fn pair_up(targets: &[TargetChoice], labels: Vec<&Vec<TargetChoice>>) -> bool {
    let Some((first, rest)) = targets.split_first() else { return true };
    let first = plain(first);
    (0..labels.len()).filter(|&i| labels[i].contains(&first)).any(|i| {
        let mut left = labels.clone();
        left.remove(i);
        pair_up(rest, left)
    })
}

/// What an action sacrifices and discards as its cost, its own source aside.
fn cost_cards(a: &Action) -> (Vec<ObjectId>, Vec<ObjectId>) {
    let (own, costs) = match a {
        Action::CastSpell { object_id, additional_costs, .. } => (object_id, additional_costs),
        Action::ActivateAbility { source, additional_costs, .. } => (source, additional_costs),
        _ => return Default::default(),
    };
    let pick = |f: fn(&AdditionalCostPayment) -> Option<ObjectId>|
        costs.iter().filter_map(f).filter(|id| id != own).collect();
    (pick(|c| match c { AdditionalCostPayment::Sacrifice(i) => Some(*i), _ => None }),
     pick(|c| match c { AdditionalCostPayment::Discard(i) => Some(*i), _ => None }))
}

/// Does `effect` search a library?
fn searches(effect: &Effect) -> bool {
    match effect {
        Effect::Search { .. } | Effect::SearchLibrary { .. } | Effect::TutorToHand { .. }
        | Effect::TutorToBattlefield { .. } | Effect::TutorToGraveyard { .. } => true,
        Effect::Sequence(all) => all.iter().any(searches),
        Effect::Conditional { then, .. } => searches(then),
        _ => false,
    }
}

/// Does `effect` have `player` sacrifice something they pick?
fn sacrifices(effect: &Effect, player: PlayerId) -> bool {
    match effect {
        Effect::Sacrifice { player: who, .. } => *who == player,
        Effect::Sequence(all) => all.iter().any(|e| sacrifices(e, player)),
        Effect::Conditional { then, .. } => sacrifices(then, player),
        _ => false,
    }
}

fn same_set(a: &[ObjectId], b: &[ObjectId]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

/// A mode a scenario chooses: its place among the card file's modes, its
/// number of "target"s, and its place in the scenario's own list.
struct Mode {
    index: usize,
    clauses: usize,
    given: usize,
}

/// The two keys of an expectation that give a label to an object found by
/// its description.
const BIND_ANY: &str = "bind_any";
const BINDS: [&str; 2] = ["bind", BIND_ANY];

/// How the suite writes a reference into text it leaves out
/// (`LOCAL-card-<hash>-<from>-<to>`).
const LOCAL: &str = "LOCAL-";

/// The suite's words for the card types, the supertypes and the colors.
const TYPES: [(&str, u16); 9] = [
    ("Artifact", TypeLine::ARTIFACT), ("Battle", TypeLine::BATTLE), ("Creature", TypeLine::CREATURE),
    ("Enchantment", TypeLine::ENCHANTMENT), ("Instant", TypeLine::INSTANT), ("Kindred", TypeLine::KINDRED),
    ("Land", TypeLine::LAND), ("Planeswalker", TypeLine::PLANESWALKER), ("Sorcery", TypeLine::SORCERY),
];
const SUPERTYPES: [(&str, u8); 4] = [
    ("Basic", SupertypeSet::BASIC), ("Legendary", SupertypeSet::LEGENDARY),
    ("Snow", SupertypeSet::SNOW), ("World", SupertypeSet::WORLD),
];
const COLORS: [(&str, Color); 5] = [
    ("white", Color::White), ("blue", Color::Blue), ("black", Color::Black),
    ("red", Color::Red), ("green", Color::Green),
];

/// Every word the suite has for `key` (`types`, `supertypes` or `colors`),
/// each with whether `c` is that.
fn words(key: &str, c: &Characteristics) -> Vec<(&'static str, bool)> {
    match key {
        "types" => TYPES.iter().map(|(w, t)| (*w, c.types.has(*t))).collect(),
        "supertypes" => SUPERTYPES.iter().map(|(w, s)| (*w, c.supertypes.has(*s))).collect(),
        _ => COLORS.iter().map(|(w, color)| (*w, c.colors.contains(*color))).collect(),
    }
}

/// A list of names as a set. `None` for anything else.
fn names(v: &Value) -> Option<BTreeSet<&str>> {
    v.as_sequence()?.iter().map(Value::as_str).collect()
}

/// A set of names as the suite would write the list.
fn list(names: &BTreeSet<&str>) -> String {
    format!("[{}]", names.iter().copied().collect::<Vec<_>>().join(", "))
}

impl<'a> Game<'a> {
    // --- Setup ---------------------------------------------------------------

    /// Puts every object straight into its zone. A permanent does not enter
    /// the battlefield, so nothing that triggers on entering does;
    /// [`Self::install_statics`] makes up for the cards that need it.
    fn set_up(setup: &Value, registry: &'a CardRegistry) -> Result<Self> {
        let mut state = GameState::new(2, 0);
        let turn = &setup["turn"];
        let active = turn["active"].as_str().and_then(player).unwrap_or(0);
        state.turn.active_player = active;
        state.turn.turn_number = 3;
        // The step has begun, and what happens as it begins is over: nothing
        // triggers on it, and the turn's draw is made.
        (state.turn.phase, state.turn.step) = match turn["step"].as_str() {
            Some("upkeep") => (Phase::Beginning, TurnStep::Upkeep),
            Some("draw") => (Phase::Beginning, TurnStep::Draw),
            Some("beginning_of_combat") => (Phase::Combat, TurnStep::BeginCombat),
            Some("postcombat_main") => (Phase::PostCombatMain, TurnStep::Main),
            Some("end") => (Phase::Ending, TurnStep::End),
            _ => (Phase::PreCombatMain, TurnStep::Main),
        };
        if state.turn.step == TurnStep::BeginCombat { state.begin_combat(); }
        state.priority.give_to(active);
        let mut g = Game {
            state, registry, labels: HashMap::new(), events_seen: 0, unchecked: BTreeSet::new(),
            answers: Default::default(), hands_kept: false, arrived: Vec::new(), lines: HashMap::new(),
        };

        let mut attached: Vec<(ObjectId, String)> = Vec::new();
        for zone in ["library", "graveyard", "hand", "exile", "battlefield"] {
            for (p, name) in PLAYERS.iter().enumerate() {
                let p = p as PlayerId;
                for item in setup[*name][zone].as_sequence().into_iter().flatten() {
                    let (label, spec) = item_spec(item).map_err(Unsupported)?;
                    g.place(p, zone, label, spec, &mut attached)?;
                }
                if zone == "library" {
                    for _ in 0..setup[*name]["filler"].as_u64().unwrap_or(20) {
                        g.put("Plains", p, Zone::Library(p))?;
                    }
                }
            }
        }
        for (p, name) in PLAYERS.iter().enumerate() {
            if let Some(life) = setup[*name]["life"].as_i64() {
                g.state.player_mut(p as PlayerId).life = life as i32;
            }
            g.state.player_mut(p as PlayerId).reset_land_plays();
        }
        for (id, host) in attached {
            let host = g.id(&host)?;
            g.state.objects.get_mut(id).expect("just placed").attached_to = Some(host);
            g.state.objects.get_mut(host).expect("a label's object").attachments.push(id);
        }
        if starts(setup) {
            g.deal(turn["chooser"].as_str().and_then(player).unwrap_or(0));
            return Ok(g);
        }
        if turn["step"].as_str() == Some("pregame") {
            // The hands are drawn and the mulligans over: `active` is about
            // to begin the game's first turn (CR 103.8).
            g.state.turn = GameState::new(2, 0).turn;
            g.state.turn.active_player = active;
            g.state.priority.begin_special_action(SpecialAction::MulliganDecision, active);
            g.hands_kept = true;
        }
        let placed: Vec<_> = g.state.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).collect();
        for id in &placed { g.state.install_printed_replacements(*id); }
        for id in placed { g.install_statics(id); }
        g.events_seen = g.state.event_log.len();
        Ok(g)
    }

    /// The game as it stands before anyone decides anything: the decks are
    /// shuffled and the opening hands drawn, as `engine::new_game` does it,
    /// and `chooser` says who goes first (CR 103.1).
    fn deal(&mut self, chooser: PlayerId) {
        self.state.turn = GameState::new(2, 0).turn;
        for p in 0..2 { self.state.shuffle_library(p); }
        self.events_seen = self.state.event_log.len();
        for p in 0..2 {
            for _ in 0..self.state.format.starting_hand_size { self.state.draw_one_card(p); }
        }
        self.follow_labels();
        self.state.priority.begin_special_action(SpecialAction::ChooseFirstPlayer, chooser);
    }

    /// Are the players still deciding who goes first and what to keep?
    fn before_the_game(&self) -> bool {
        matches!(self.state.priority.special_action, Some(SpecialAction::ChooseFirstPlayer
            | SpecialAction::MulliganDecision | SpecialAction::LondonMulliganBottomCards(_)))
    }

    /// Many cards install their static abilities through an enters trigger,
    /// which placing them does not fire. This carries out only that part of
    /// such a trigger: effects that last while the permanent stays.
    fn install_statics(&mut self, id: ObjectId) {
        let o = self.state.objects.get(id).expect("just placed");
        let (controller, card) = (o.controller, o.card_id);
        let Some(def) = self.registry.get(card) else { return };
        let effects: Vec<Effect> = def.triggered_abilities.iter()
            .filter(|t| matches!(t.trigger_condition, TriggerCondition::SelfEntersBattlefield)
                && t.intervening_if.is_none() && t.target_requirements.is_empty())
            .flat_map(|t| (t.effect)(&self.state, &PendingTrigger {
                source: id,
                trigger_id: t.id,
                controller,
                trigger_event: GameEvent::EntersBattlefield {
                    object_id: id, from_zone: Zone::Hand(controller), was_cast: false,
                },
                targets: TargetSelection::new(),
                effect_override: None,
                intervening_if: None,
                affected: None,
            }, self.registry))
            .filter(|e| match e {
                Effect::InstallContinuousEffect { effect } => matches!(effect.duration,
                    Duration::WhileSourceOnBattlefield | Duration::WhileSourceShowsFace(_)
                        | Duration::WhileControllerTurn | Duration::WhileSourceEquipped
                        | Duration::WhileCondition(_)),
                Effect::InstallReplacementEffect { effect } => matches!(
                    effect.duration,
                    ReplacementDuration::WhileSourceOnBattlefield
                        | ReplacementDuration::WhileSourceShowsFace(_)
                ),
                _ => false,
            })
            .collect();
        for e in effects { e.execute(&mut self.state); }
    }

    fn put(&mut self, card: &str, p: PlayerId, zone: Zone) -> Result<ObjectId> {
        let card_id = self.registry.card_id_by_name(card)
            .ok_or_else(|| Unsupported(format!("card {card}")))?;
        let id = self.state.allocate_object_id();
        self.state.objects.insert(
            engine::instantiate_card_object(self.registry, id, p, zone, card_id));
        if let Zone::Library(p) = zone {
            self.state.player_mut(p).library_top_to_bottom.push(id);
        }
        Ok(id)
    }

    fn place(&mut self, p: PlayerId, zone: &str, label: Option<&str>, spec: &Value,
             attached: &mut Vec<(ObjectId, String)>) -> Result
    {
        let token = spec["token_of"].as_str()
            .map(|maker| tokens::token_of(self.registry, maker, spec["token_name"].as_str()))
            .transpose().map_err(|why| Unsupported(format!("token_of: {why}")))?;
        let card = spec.as_str().or_else(|| spec["card"].as_str());
        let mut counters = Vec::new();
        for (k, n) in spec.get("counters").and_then(Value::as_mapping).into_iter().flatten() {
            let kind = k.as_str().and_then(|k| self.counter(k))
                .ok_or_else(|| Unsupported("counter kind".into()))?;
            counters.push((kind, n.as_u64().unwrap_or(0) as u32));
        }
        let to = match zone {
            "library" => Zone::Library(p),
            "graveyard" => Zone::Graveyard(p),
            "hand" => Zone::Hand(p),
            "exile" => Zone::Exile,
            _ => Zone::Battlefield,
        };
        for _ in 0..spec.get("count").and_then(Value::as_u64).unwrap_or(1) {
            let id = match (&token, card) {
                (Some(token), _) => tokens::put_as(token, &mut self.state, p as usize),
                (None, Some(card)) => self.put(card, p, to)?,
                (None, None) => return Err(Unsupported("setup.object".into())),
            };
            if let Some(l) = label { self.labels.insert(l.to_string(), vec![id]); }
            if to != Zone::Battlefield {
                // A suspended card has its time counters in exile.
                self.state.objects.get_mut(id).expect("just placed")
                    .counters.extend(counters.iter().cloned());
                continue;
            }
            // Its printed replacement effects wait until the whole board is
            // down (`set_up`): a Doubling Season listed first would double the
            // loyalty of a planeswalker listed after it.
            self.state.after_placed_on_battlefield(id);
            let flag = |k: &str| spec.get(k).and_then(Value::as_bool).unwrap_or(false);
            let (tapped, sick) = (flag("tapped"), flag("sick"));
            let own_counters = spec.get("counters").is_none();
            let o = self.state.objects.get_mut(id).expect("just placed");
            // Loyalty and defense are the card's own unless the scenario
            // counts them itself.
            o.counters.retain(|k, _|
                own_counters && matches!(k, CounterKind::Loyalty | CounterKind::Defense));
            o.counters.extend(counters.iter().cloned());
            o.status.tapped = tapped;
            o.status.summoning_sick = sick;
            if let Some(host) = spec.get("attached_to").and_then(Value::as_str) {
                attached.push((id, host.to_string()));
            }
        }
        Ok(())
    }

    fn counter(&self, name: &str) -> Option<CounterKind> {
        Some(match name {
            "+1/+1" => CounterKind::PlusOnePlusOne,
            "-1/-1" => CounterKind::MinusOneMinusOne,
            "loyalty" => CounterKind::Loyalty,
            "charge" => CounterKind::Charge,
            "time" => CounterKind::Time,
            "fade" => CounterKind::Fade,
            "quest" => CounterKind::Quest,
            "study" => CounterKind::Study,
            "shield" => CounterKind::Shield,
            "stun" => CounterKind::Stun,
            "lore" => CounterKind::Lore,
            "defense" => CounterKind::Defense,
            "level" => CounterKind::Level,
            other => CounterKind::Named(self.registry.interner().lookup(other)?),
        })
    }

    // --- Labels --------------------------------------------------------------

    fn id(&self, label: &str) -> Result<ObjectId> {
        self.labels.get(label).and_then(|ids| ids.last()).copied()
            .ok_or_else(|| Unsupported(format!("label {label}")))
    }

    fn ids(&self, labels: &[String]) -> Result<Vec<ObjectId>> {
        labels.iter().map(|l| self.id(l)).collect()
    }

    /// `label` is the object with this id, or was.
    fn was(&self, label: &str, id: ObjectId) -> bool {
        self.labels.get(label).is_some_and(|ids| ids.contains(&id))
    }

    /// A card gets a new id in each zone; its label follows it.
    fn follow_labels(&mut self) {
        if self.events_seen > self.state.event_log.len() { self.events_seen = 0; }
        for e in &self.state.event_log[self.events_seen..] {
            if let GameEvent::ZoneChange { object_id, new_id, .. } = e {
                for ids in self.labels.values_mut() {
                    if ids.last() == Some(object_id) && object_id != new_id { ids.push(*new_id); }
                }
            }
        }
        self.events_seen = self.state.event_log.len();
    }

    /// What a target label can mean: a player, an object, or the stack entry
    /// that object is or is the source of.
    fn target(&self, label: &str) -> Result<Vec<TargetChoice>> {
        if let Some(p) = player(label) { return Ok(vec![TargetChoice::Player(p)]); }
        let id = self.id(label)?;
        let mut out = vec![TargetChoice::Object(id)];
        for e in &self.state.stack {
            if e.source == id || e.id == id {
                out.push(TargetChoice::Object(e.id));
                out.push(TargetChoice::Object(e.source));
            }
        }
        Ok(out)
    }

    fn targets(&self, labels: &Option<Vec<String>>) -> Result<Option<Vec<Vec<TargetChoice>>>> {
        labels.as_ref().map(|l| l.iter().map(|x| self.target(x)).collect()).transpose()
    }

    // --- Acting --------------------------------------------------------------

    fn legal(&self) -> Vec<Action> { legal_actions(&self.state, self.registry) }

    fn find(&self, f: impl Fn(&Action) -> bool) -> Option<Action> {
        self.legal().into_iter().find(f)
    }

    fn act(&mut self, a: Action) {
        if std::env::var_os("PREME_ORACLE_TRACE").is_some() {
            let mut what = format!("{a:?}");
            what.truncate(200);
            let t = &self.state.turn;
            eprintln!("  T{} {:?}/{:?} priority={} stack={} :: {what}", t.turn_number, t.phase,
                t.step, self.state.priority_player(), self.state.stack.len());
        }
        let state = std::mem::replace(&mut self.state, GameState::new(1, 0));
        let before: HashSet<ObjectId> = state.stack.iter().map(|e| e.id).collect();
        self.state = engine::step(state, a, self.registry).0;
        self.arrived.extend(self.state.stack.iter()
            .filter(|e| e.is_triggered() && !before.contains(&e.id)).map(|e| (e.controller, e.source)));
        self.follow_labels();
    }

    /// Answers whatever the engine is asking, until it asks nothing. A
    /// question with one possible answer is answered without the scenario.
    fn settle(&mut self) -> Result {
        for _ in 0..60 {
            if self.state.is_game_over()
                || (self.state.pending_choice.is_none()
                    && self.state.priority.special_action.is_none())
            {
                return Ok(());
            }
            if self.answer()? { continue; }
            let mut options: Vec<_> = self.legal().into_iter()
                .filter(|a| !matches!(a, Action::Concede)).collect();
            if options.len() == 1 {
                self.act(options.remove(0));
                continue;
            }
            return Err(Prompt(self.state.pending_choice.as_ref()
                .map_or("special action".into(), |c| {
                    let kind = format!("{:?}", c.kind);
                    format!("{} asked of {}", kind.split([' ', '{', '(']).next().unwrap_or_default(),
                        PLAYERS[c.choosing_player as usize])
                })));
        }
        Err(Unsupported("more than 60 questions in a row".into()))
    }

    fn submit(&mut self, response: ChoiceResponse) {
        let id = self.state.pending_choice.as_ref().expect("a question is open").id;
        self.act(Action::SubmitResolutionChoice { id, response });
    }

    /// The listed answer `f` picks out.
    fn option(&self, f: impl Fn(&ChoiceResponse) -> bool) -> Option<ChoiceResponse> {
        self.legal().into_iter().find_map(|a| match a {
            Action::SubmitResolutionChoice { response, .. } if f(&response) => Some(response),
            _ => None,
        })
    }

    /// Answers the open question from the step's `choices`. `false` if they
    /// do not speak to it.
    fn answer(&mut self) -> Result<bool> {
        let Some(open) = self.state.pending_choice.clone() else {
            return match self.state.priority.special_action {
                Some(SpecialAction::ChooseFirstPlayer) => self.choose_who_starts(),
                Some(SpecialAction::MulliganDecision) => self.keep_or_mulligan(),
                Some(SpecialAction::LondonMulliganBottomCards(_)) => self.bottom_cards(),
                _ => self.discard_to_size(),
            };
        };
        let p = open.choosing_player as usize;
        match open.kind {
            ChoiceKind::PickCards { candidates, min, max } =>
                self.pick_cards(p, &candidates, min as usize, max as usize),
            ChoiceKind::OrderCards { cards, allowed } => self.order_cards(p, &cards, &allowed),
            ChoiceKind::PayOrDecline { cost, .. } => self.pay_or_not(p, Some(cost), None),
            ChoiceKind::OptionalCost { cost } => match cost {
                OptionalPaymentKind::Mana(cost) => self.pay_or_not(p, Some(cost), None),
                OptionalPaymentKind::Sacrifice(_) => self.pay_or_not(p, None, Some("sacrifice")),
                OptionalPaymentKind::Discard(_) => self.pay_or_not(p, None, Some("discard")),
                _ => self.pay_or_not(p, None, None),
            },
            ChoiceKind::YesNo { .. } => {
                let me = p as PlayerId;
                let (to_search, to_sacrifice) = match &self.state.pending_choice_follow_up {
                    Some(ChoiceFollowUp::MayBranch { then, otherwise }) => (searches(then),
                        sacrifices(then, me) && !otherwise.as_ref().is_some_and(|e| sacrifices(e, me))),
                    _ => (false, false),
                };
                let a = &mut self.answers[p];
                // What to find says yes to "you may search".
                let said = a.may().or_else(|| a.pay_cost())
                    .or_else(|| (to_search && a.has("search")).then_some(true));
                // And what to sacrifice says yes to "you may sacrifice": the
                // pick that follows takes the names. An empty list is a no.
                let named = if to_sacrifice { a.labels("sacrifice") } else { None };
                let answer = match (said, named) {
                    (Some(answer), _) => answer,
                    (None, Some(l)) if l.is_empty() => { a.use_labels("sacrifice", &[]); false }
                    (None, Some(_)) => true,
                    (None, None) => return Ok(false),
                };
                self.submit(ChoiceResponse::YesNo { answer });
                Ok(true)
            }
            ChoiceKind::Exert { .. } => {
                let Some(exert) = self.answers[p].may() else { return Ok(false) };
                self.submit(ChoiceResponse::Exert { exert });
                Ok(true)
            }
            ChoiceKind::PickPlayer { candidates } => {
                let Some(l) = self.answers[p].labels("choose") else { return Ok(false) };
                let Some(picked) = l.first().and_then(|l| player(l)) else { return Ok(false) };
                if !candidates.contains(&picked) {
                    return Err(Fail(format!("refused the choice of {}", l[0])));
                }
                self.answers[p].use_labels("choose", &l[..1]);
                self.submit(ChoiceResponse::PickPlayer { picked });
                Ok(true)
            }
            ChoiceKind::ChooseColor => {
                if let Some(c) = self.answers[p].refused_color() {
                    if color(&c).is_some() { return Err(Fail(format!("accepted the color {c}"))); }
                }
                let Some(c) = self.answers[p].color() else { return Ok(false) };
                let color = color(&c).ok_or_else(|| Unsupported(format!("color {c}")))?;
                self.submit(ChoiceResponse::ChooseColor { color });
                Ok(true)
            }
            ChoiceKind::NextTrigger { options } => self.next_trigger(p, &options),
            ChoiceKind::ChooseTargets { source } => self.choose_targets(p, source),
            ChoiceKind::ChooseTriggerMode { source, modes } => {
                let offered = |m: usize| modes.iter().any(|(i, _)| i + 1 == m);
                if let Some(m) = self.answers[p].refused_mode() {
                    if offered(m) { return Err(Fail(format!("accepted mode {m}"))); }
                }
                let entry = self.trigger_entry(p, source);
                let from_entry = entry.as_ref().and_then(|(_, t)| t.mode);
                let Some(mode) = from_entry.or_else(|| self.answers[p].mode()) else {
                    return Ok(false);
                };
                if !offered(mode) { return Err(Fail(format!("refused mode {mode}"))); }
                if let Some((i, t)) = entry {
                    if t.targets.is_empty() { self.answers[p].use_trigger_targets(i); }
                }
                self.submit(ChoiceResponse::ChooseTriggerMode { mode: mode - 1 });
                Ok(true)
            }
            ChoiceKind::CastWithoutPaying { .. } | ChoiceKind::CastDuringResolution { .. } =>
                self.cast_in_resolution(p),
            ChoiceKind::DistributeCounters { .. } | ChoiceKind::DistributeDamage { .. } =>
                Ok(false),
        }
    }

    /// Puts a waiting triggered ability on the stack. A scenario lists them
    /// from the top of the stack down, so its last entry goes first, and one
    /// that says nothing of the order leaves it to the engine.
    fn next_trigger(&mut self, p: usize, options: &[WaitingTrigger]) -> Result<bool> {
        let order = self.answers[p].trigger_order();
        let Some(next) = order.last() else {
            self.submit(ChoiceResponse::NextTrigger { pick: 0 });
            return Ok(true);
        };
        let at = |o: &WaitingTrigger| o.at.iter().map(|&i| &self.state.pending_trigger_queue[i]).collect::<Vec<_>>();
        let mut fit: Vec<usize> = (0..options.len())
            .filter(|&i| at(&options[i]).iter().any(|t| self.was(&next.trigger, t.source))).collect();
        if fit.is_empty() {
            // One that nothing tells apart from another card's, which is
            // listed once under either.
            let card = |id: ObjectId| self.state.object_or_lki(id).map(|o| o.card_id);
            let named = self.labels.get(&next.trigger).and_then(|ids| card(*ids.last()?));
            fit = (0..options.len()).filter(|&i| options[i].at.len() > 1 && card(options[i].source) == named).collect();
        }
        if let Some(on) = &next.on {
            let of: Vec<usize> = fit.iter().copied().filter(|&i| at(&options[i]).iter()
                .any(|t| t.trigger_event.subject().is_some_and(|s| self.was(on, s)))).collect();
            if !of.is_empty() { fit = of; }
        }
        // The engine numbers a card's abilities as they are printed, so with
        // every line of the card's that is waiting named, the lines in order
        // are the numbers in order. One the engine makes from a keyword, as it
        // does prowess, is not among them, and a card prints its keywords
        // first.
        let mut lines: Vec<u64> = order.iter().filter(|w| w.trigger == next.trigger).filter_map(|w| w.line).collect();
        let mut ids: Vec<_> = fit.iter().map(|&i| {
            let (source, id) = (options[i].source, options[i].trigger_id);
            let numbered = self.state.object_or_lki(source).and_then(|o| self.registry.get(o.card_id))
                .is_some_and(|d| d.triggered_abilities.iter().any(|a| a.id == id));
            (numbered, id)
        }).collect();
        lines.sort_unstable();
        lines.dedup();
        ids.sort_unstable();
        ids.dedup();
        if let (Some(line), true) = (next.line, lines.len() == ids.len()) {
            let known: Vec<_> = lines.into_iter().zip(ids.into_iter().map(|(_, id)| id)).collect();
            let id = known.iter().find(|(l, _)| *l == line).expect("its own line is listed").1;
            fit.retain(|&i| options[i].trigger_id == id);
            if let Some(&i) = fit.first() {
                let source = options[i].source;
                self.lines.extend(known.into_iter().map(|(line, id)| ((source, line), id)));
            }
        }
        let Some(&pick) = fit.first() else { return Err(Fail(format!("no waiting trigger is {next:?}"))) };
        self.answers[p].use_trigger_order(order.len() - 1);
        self.submit(ChoiceResponse::NextTrigger { pick });
        Ok(true)
    }

    /// What is left of an order when the engine asked nothing more: abilities
    /// between which there is no difference, or the last one. It holds if all
    /// of them went on the stack.
    fn finish_trigger_order(&mut self, p: usize) {
        let mut arrived: Vec<ObjectId> = self.arrived.iter().filter(|(c, _)| *c as usize == p).map(|(_, s)| *s).collect();
        let all = self.answers[p].trigger_order().iter().all(|w| {
            let i = arrived.iter().position(|s| self.was(&w.trigger, *s));
            i.map(|i| arrived.remove(i)).is_some()
        });
        if all { self.answers[p].use_trigger_order(0); }
    }

    fn choose_who_starts(&mut self) -> Result<bool> {
        let p = self.state.priority_player() as usize;
        let Some(first) = self.answers[p].starting_player() else { return Ok(false) };
        let first = player(&first).expect("checked when parsed");
        let a = self.find(|a| matches!(a, Action::MakeChoice(ChoiceAction::ChoosePlayer(q)) if *q == first))
            .ok_or_else(|| Fail(format!("refused {} as the starting player", PLAYERS[first as usize])))?;
        self.act(a);
        Ok(true)
    }

    fn keep_or_mulligan(&mut self) -> Result<bool> {
        let p = self.state.priority_player() as usize;
        let asked = if self.hands_kept { Some(false) } else { self.answers[p].mulligan() };
        let Some(again) = asked else {
            // Even a hand of no cards is asked about, and a player who has
            // kept must not be.
            return Err(Prompt(format!("a mulligan offered to {}", PLAYERS[p])));
        };
        let a = if again { Action::MulliganAgain } else { Action::MulliganKeep };
        let a = self.find(|b| *b == a)
            .ok_or_else(|| Fail(format!("refused {a:?} of {}", PLAYERS[p])))?;
        self.act(a);
        Ok(true)
    }

    /// The engine lists one set of cards for the bottom and takes any legal
    /// one.
    fn bottom_cards(&mut self) -> Result<bool> {
        let p = self.state.priority_player();
        let Some((refused, chosen)) = self.answers[p as usize].bottom() else { return Ok(false) };
        let takes = |g: &Self, ids: &[ObjectId]|
            check_action(&g.state, &Action::BottomCards(ids.to_vec()), g.registry).is_ok();
        if let Some(no) = refused {
            if takes(self, &self.picked(p, &no)?) {
                return Err(Fail(format!("accepted {no:?} for the bottom")));
            }
        }
        let ids = self.picked(p, &chosen)?;
        if !takes(self, &ids) { return Err(Fail(format!("refused {chosen:?} for the bottom"))); }
        self.act(Action::BottomCards(ids));
        Ok(true)
    }

    /// The cards `picks` names. A name is a card in `p`'s hand that no
    /// earlier pick took.
    fn picked(&self, p: PlayerId, picks: &[Pick]) -> Result<Vec<ObjectId>> {
        let mut out: Vec<ObjectId> = Vec::new();
        for pick in picks {
            let id = match pick {
                Pick::Label(l) => self.id(l)?,
                Pick::Named(name) => {
                    let card = self.registry.card_id_by_name(name);
                    self.state.objects.ids_in_zone_sorted(Zone::Hand(p)).into_iter()
                        .find(|id| !out.contains(id)
                            && self.state.objects.get(*id).map(|o| o.card_id) == card)
                        .ok_or_else(|| Fail(format!("{} holds no {name}", PLAYERS[p as usize])))?
                }
            };
            out.push(id);
        }
        Ok(out)
    }

    /// Cleanup's discard, asked one card at a time (CR 514.1).
    fn discard_to_size(&mut self) -> Result<bool> {
        let p = self.state.priority_player() as usize;
        let Some(labels) = self.answers[p].labels("discard") else { return Ok(false) };
        let Some(first) = labels.first() else { return Ok(false) };
        let id = self.id(first)?;
        let Some(a) = self.find(|a|
            matches!(a, Action::MakeChoice(ChoiceAction::ChooseObject(o)) if *o == id))
            else { return Ok(false) };
        self.answers[p].use_labels("discard", &labels[..1]);
        self.act(a);
        Ok(true)
    }

    /// The engine does not say what the cards are picked for, so the first
    /// answer whose cards are all candidates is the one.
    fn pick_cards(&mut self, p: usize, candidates: &[ObjectId], min: usize, max: usize)
        -> Result<bool>
    {
        let mut unfit = Vec::new();
        for k in PICKS {
            let Some(labels) = self.answers[p].labels(k) else { continue };
            let now = &labels[..labels.len().min(max)];
            // A label that names no object yet cannot be a candidate.
            let picked: Option<Vec<_>> = now.iter().map(|l| self.id(l).ok()).collect();
            let Some(picked) = picked.filter(|ids|
                ids.len() >= min && ids.iter().all(|i| candidates.contains(i)))
                else { unfit.push(format!("{k} {labels:?}")); continue };
            if let Some(no) = self.answers[p].refused_labels(k) {
                let ids: Option<Vec<_>> = no.iter().map(|l| self.id(l).ok()).collect();
                if ids.is_some_and(|ids| (min..=max).contains(&ids.len())
                    && ids.iter().all(|i| candidates.contains(i)))
                {
                    return Err(Fail(format!("accepted {k} {no:?}")));
                }
            }
            self.answers[p].use_labels(k, now);
            // "You may" and what to pick are one question here.
            if min == 0 && !picked.is_empty() { self.answers[p].use_plain_yes(); }
            self.submit(ChoiceResponse::PickCards { picked });
            return Ok(true);
        }
        // A search asks again after each find, up to its number.
        let searching = matches!(self.state.pending_choice_follow_up,
            Some(ChoiceFollowUp::SearchPicks { .. }));
        if searching && unfit.is_empty() && self.answers[p].search_is_over {
            self.submit(ChoiceResponse::PickCards { picked: Vec::new() });
            return Ok(true);
        }
        if min == 0 && unfit.is_empty() {
            let picked = match (self.answers[p].may(), candidates) {
                (Some(false), _) => Vec::new(),
                (Some(true), [only]) => vec![*only],
                _ => return Ok(false),
            };
            self.submit(ChoiceResponse::PickCards { picked });
            return Ok(true);
        }
        match unfit.is_empty() {
            true => Ok(false),
            false => Err(Fail(format!("refused {}", unfit.join(", ")))),
        }
    }

    fn order_cards(&mut self, p: usize, cards: &[ObjectId], allowed: &[CardDestination])
        -> Result<bool>
    {
        let mut placements: Vec<(ObjectId, CardDestination)> = Vec::new();
        if let Some(order) = self.answers[p].labels("library_order") {
            let to = if allowed.contains(&CardDestination::TopOfLibrary) {
                CardDestination::TopOfLibrary
            } else {
                CardDestination::BottomOfLibrary
            };
            placements.extend(self.ids(&order)?.into_iter().map(|i| (i, to)));
            self.answers[p].use_labels("library_order", &order);
        } else if let Some((kind, top, away)) = self.answers[p].piles() {
            let out = if kind == "scry" {
                CardDestination::BottomOfLibrary
            } else {
                CardDestination::Graveyard
            };
            let (top, away) = (self.ids(&top)?, self.ids(&away)?);
            // Cards the scenario leaves out go with the pile it leaves out.
            let rest = if away.is_empty() && !top.is_empty() {
                out
            } else {
                CardDestination::TopOfLibrary
            };
            placements.extend(top.iter().map(|i| (*i, CardDestination::TopOfLibrary)));
            placements.extend(cards.iter()
                .filter(|i| !top.contains(i) && !away.contains(i)).map(|i| (*i, rest)));
            placements.extend(away.iter().map(|i| (*i, out)));
        } else {
            return Ok(false);
        }
        let placed: Vec<_> = placements.iter().map(|(i, _)| *i).collect();
        if !same_set(&placed, cards) || placements.iter().any(|(_, d)| !allowed.contains(d)) {
            return Err(Fail("refused the order of the cards".into()));
        }
        self.submit(ChoiceResponse::OrderCards { placements });
        Ok(true)
    }

    /// A cost offered during a resolution. Mana is tapped for if it is paid.
    /// `by` is the answer that implies paying when the scenario only names
    /// the card it is paid with. A scenario that says nothing is not
    /// answered for, unless the cost cannot be paid: then there is one
    /// answer, as for any other question `settle` meets with one.
    fn pay_or_not(&mut self, p: usize, cost: Option<ManaCost>, by: Option<&str>) -> Result<bool> {
        fn pays(a: &Action) -> bool {
            matches!(a, Action::SubmitResolutionChoice {
                response: ChoiceResponse::PayOrDecline { pay: true }
                    | ChoiceResponse::OptionalCost { pay: true }, .. })
        }
        let plan = |g: &Self| g.tap_plan(p as PlayerId, cost.as_ref(), &[], &pays);
        if self.answers[p].refused_pay_cost() == Some(true) && plan(self).is_some() {
            return Err(Fail("accepted a cost that can't be paid".into()));
        }
        let a = &mut self.answers[p];
        let named = by.and_then(|k| Some((k, a.labels(k)?)));
        let said = match a.pay_cost().or_else(|| a.may()) {
            Some(pay) => Some(pay),
            None => match named {
                Some((_, l)) if !l.is_empty() => Some(true),
                Some((k, _)) => { a.use_labels(k, &[]); Some(false) }
                None => None,
            },
        };
        let pay = match said {
            Some(pay) => pay,
            None if self.can_ever(&pays) == Some(false) => false,
            None => return Ok(false),
        };
        if pay {
            for tap in plan(self).ok_or_else(|| Fail("refused a cost that can be paid".into()))? {
                if pays(&tap) { break; }
                self.act(tap);
            }
        }
        let open = self.option(|r| matches!(r,
            ChoiceResponse::PayOrDecline { pay: q } | ChoiceResponse::OptionalCost { pay: q }
                if *q == pay))
            .ok_or_else(|| Fail("refused a cost that can be paid".into()))?;
        self.submit(open);
        Ok(true)
    }

    /// Whether the player being asked can reach an answer `is_it` picks out,
    /// by any use of the mana abilities the engine lists for them: every
    /// source they could still tap, in every order, and not the lands alone.
    /// The answer has to be listed, so the engine decides what pays, and
    /// where it is wrong about a source (its Treasure makes colorless mana)
    /// this is wrong with it. `None` if there are more ways than
    /// [`WAYS_TRIED`], or if a mana ability asks a question of its own: then
    /// nothing is known.
    fn can_ever(&self, is_it: &dyn Fn(&Action) -> bool) -> Option<bool> {
        let asked = self.state.pending_choice.as_ref()?.id;
        // The mana abilities used so far, without their order: the same ones
        // in another order leave the same mana.
        let mut tried: HashSet<Vec<String>> = HashSet::new();
        let mut to_try = vec![(self.state.clone(), Vec::new())];
        while let Some((state, used)) = to_try.pop() {
            if state.pending_choice.as_ref().map(|c| c.id) != Some(asked) { return None; }
            let legal = legal_actions(&state, self.registry);
            if legal.iter().any(is_it) { return Some(true); }
            for a in legal {
                if !is_mana_activation(&state, &a, self.registry) { continue; }
                let mut used: Vec<String> = used.clone();
                used.push(format!("{a:?}"));
                used.sort_unstable();
                if !tried.insert(used.clone()) { continue; }
                if tried.len() > WAYS_TRIED { return None; }
                to_try.push((engine::step(state.clone(), a, self.registry).0, used));
            }
        }
        Some(false)
    }

    /// The `trigger_targets` entry for the ability at this place on the stack.
    fn trigger_entry(&self, p: usize, on_stack: ObjectId)
        -> Option<(usize, crate::answers::TriggerTargets)>
    {
        let entry = self.state.find_stack_entry(on_stack)?;
        let (source, id) = (entry.source, match &entry.kind {
            StackEntryKind::TriggeredAbility { trigger_id, .. } => Some(*trigger_id),
            _ => None,
        });
        // An order that named the card's lines said which ability each is.
        let another = |line: Option<u64>| line.and_then(|l| self.lines.get(&(source, l))).is_some_and(|k| Some(*k) != id);
        self.answers[p].trigger_targets().into_iter().enumerate()
            .find(|(_, t)| self.was(&t.trigger, source) && !another(t.line))
    }

    fn choose_targets(&mut self, p: usize, on_stack: ObjectId) -> Result<bool> {
        let offered = |g: &Self, labels: Vec<String>| -> Result<Option<ChoiceResponse>> {
            let wanted = g.targets(&Some(labels))?;
            Ok(g.option(|r| matches!(r,
                ChoiceResponse::ChooseTargets { selection } if aims_at(selection, &wanted))))
        };
        let Some(entry) = self.state.find_stack_entry(on_stack) else { return Ok(false) };
        let (source, is_spell) = (entry.source, entry.is_spell());
        if is_spell {
            let Some(labels) = self.answers[p].labels("new_targets") else { return Ok(false) };
            if let Some(no) = self.answers[p].refused_labels("new_targets") {
                if offered(self, no.clone())?.is_some() {
                    return Err(Fail(format!("accepted new targets {no:?}")));
                }
            }
            let response = offered(self, labels.clone())?
                .ok_or_else(|| Fail(format!("refused new targets {labels:?}")))?;
            self.answers[p].use_labels("new_targets", &labels);
            self.submit(response);
            return Ok(true);
        }
        let history = self.labels.clone();
        let no = self.answers[p].refused_trigger_targets(
            |l| history.get(l).is_some_and(|ids| ids.contains(&source)));
        for t in no {
            if offered(self, t.targets.clone())?.is_some() {
                return Err(Fail(format!("accepted targets {:?} for {}", t.targets, t.trigger)));
            }
        }
        let Some((i, t)) = self.trigger_entry(p, on_stack) else { return Ok(false) };
        let response = offered(self, t.targets.clone())?
            .ok_or_else(|| Fail(format!("refused targets {:?} for {}", t.targets, t.trigger)))?;
        self.answers[p].use_trigger_targets(i);
        self.submit(response);
        Ok(true)
    }

    fn cast_in_resolution(&mut self, p: usize) -> Result<bool> {
        fn cast(r: &ChoiceResponse) -> Option<&Option<Box<Action>>> {
            match r {
                ChoiceResponse::CastWithoutPaying { cast }
                    | ChoiceResponse::CastDuringResolution { cast } => Some(cast),
                _ => None,
            }
        }
        let offered = |g: &Self, card: &str, targets: &Option<Vec<String>>|
            -> Result<Option<ChoiceResponse>>
        {
            let (id, wanted) = (g.id(card)?, g.targets(targets)?);
            Ok(g.option(|r| cast(r).is_some_and(|c| matches!(c.as_deref(),
                Some(Action::CastSpell { object_id, targets, .. })
                    if *object_id == id && aims_at(targets, &wanted)))))
        };
        for (card, targets) in self.answers[p].refused_casts() {
            if offered(self, &card, &targets)?.is_some() {
                return Err(Fail(format!("accepted the cast of {card}")));
            }
        }
        let response = match self.answers[p].cast() {
            Some(Some((card, targets))) => offered(self, &card, &targets)?
                .ok_or_else(|| Fail(format!("refused the cast of {card}")))?,
            Some(None) => self.option(|r| cast(r) == Some(&None))
                .ok_or_else(|| Fail("refused to cast nothing".into()))?,
            None => match self.answers[p].may() {
                Some(false) => self.option(|r| cast(r) == Some(&None))
                    .ok_or_else(|| Fail("refused to cast nothing".into()))?,
                _ => return Ok(false),
            },
        };
        self.submit(response);
        Ok(true)
    }

    // --- Passing and combat --------------------------------------------------

    fn declaring(&self) -> Option<Declaring> {
        self.legal().iter().find_map(|a| Some(match a {
            Action::DeclareAttackers { .. } => Declaring::Attackers,
            Action::DeclareBlockers { .. } => Declaring::Blockers,
            Action::AssignCombatDamage { .. } => Declaring::Damage,
            _ => return None,
        }))
    }

    /// One pass, or one declaration: no attackers, no blockers, and damage as
    /// the scenario divides it.
    fn advance(&mut self) -> Result {
        self.settle()?;
        if self.state.is_game_over() { return Ok(()); }
        match self.declaring() {
            Some(Declaring::Attackers) => {
                let none = self.find(|a| matches!(a,
                    Action::DeclareAttackers { attackers } if attackers.is_empty()))
                    .ok_or_else(|| Fail("refused to attack with nothing".into()))?;
                self.act(none);
            }
            Some(Declaring::Blockers) => {
                let none = self.find(|a| matches!(a,
                    Action::DeclareBlockers { blockers } if blockers.is_empty()))
                    .ok_or_else(|| Fail("refused to block with nothing".into()))?;
                self.act(none);
            }
            Some(Declaring::Damage) => self.assign_damage()?,
            None => self.act(Action::PassPriority),
        }
        self.settle()
    }

    fn assign_damage(&mut self) -> Result {
        type Division = [(String, Vec<(String, u32)>)];
        let options: Vec<Action> = self.legal().into_iter()
            .filter(|a| matches!(a, Action::AssignCombatDamage { .. })).collect();
        // Does `a` divide each named attacker's damage as `wanted` does? The
        // defending player's share is whatever is not assigned to blockers.
        let divides = |g: &Self, a: &Action, wanted: &Division| -> bool {
            let Action::AssignCombatDamage { distributions } = a else { return false };
            wanted.iter().all(|(source, to)| {
                let Some(d) = distributions.iter().find(|d| g.was(source, d.attacker))
                    else { return true };
                let given = |id: ObjectId| d.distribution.iter()
                    .filter(|(i, _)| *i == id).map(|(_, n)| n).sum::<u32>();
                let through = (g.state.computed_power(d.attacker).unwrap_or(0).max(0) as u32)
                    .saturating_sub(d.distribution.iter().map(|(_, n)| n).sum());
                to.iter().all(|(l, n)| match player(l) {
                    Some(_) => through == *n,
                    None => g.id(l).is_ok_and(|i| given(i) == *n),
                }) && d.distribution.iter().all(|(i, n)| *n == 0 || to.iter().any(|(l, _)| g.was(l, *i)))
            })
        };
        let concerns = |g: &Self, wanted: &Division| options.iter().any(|a| matches!(a,
            Action::AssignCombatDamage { distributions } if distributions.iter()
                .any(|d| wanted.iter().any(|(s, _)| g.was(s, d.attacker)))));
        for p in 0..2 {
            let Some(wanted) = self.answers[p].damage().filter(|w| concerns(self, w))
                else { continue };
            if let Some(no) = self.answers[p].refused_damage() {
                if concerns(self, &no) && options.iter().any(|a| divides(self, a, &no)) {
                    return Err(Fail(format!("accepted the damage {no:?}")));
                }
            }
            let chosen = options.iter().find(|a| divides(self, a, &wanted)).cloned()
                .ok_or_else(|| Fail(format!("refused the damage {wanted:?}")))?;
            let used: Vec<String> = match &chosen {
                Action::AssignCombatDamage { distributions } => wanted.iter()
                    .filter(|(s, _)| distributions.iter().any(|d| self.was(s, d.attacker)))
                    .map(|(s, _)| s.clone()).collect(),
                _ => unreachable!("filtered above"),
            };
            self.answers[p].use_damage(&used);
            self.act(chosen);
            return Ok(());
        }
        match <[Action; 1]>::try_from(options) {
            Ok([only]) => { self.act(only); Ok(()) }
            Err(_) => Err(Prompt("AssignCombatDamage".into())),
        }
    }

    fn at(&self) -> (u32, Phase, TurnStep, PlayerId) {
        let t = &self.state.turn;
        (t.turn_number, t.phase, t.step, self.state.active_player())
    }

    fn pass_until(&mut self, goal: &str) -> Result {
        // The decisions before the game lead into its first upkeep, which is
        // one to stop at.
        let before = self.before_the_game().then(|| self.at());
        self.settle()?;
        if goal == "stack_empty" {
            for _ in 0..200 {
                if self.state.is_game_over() || self.state.stack.is_empty() { return Ok(()); }
                self.advance()?;
            }
            return Err(Unsupported("the stack never emptied".into()));
        }
        if goal == "end_of_combat" && self.state.turn.step == TurnStep::EndCombat {
            while !self.state.stack.is_empty() && !self.state.is_game_over() { self.advance()?; }
            return Ok(());
        }
        let start = before.unwrap_or_else(|| self.at());
        for _ in 0..400 {
            if self.state.is_game_over() { return Ok(()); }
            let (_, phase, step, _) = self.at();
            let there = match goal {
                "upkeep" => step == TurnStep::Upkeep,
                "draw" => step == TurnStep::Draw,
                "precombat_main" => phase == Phase::PreCombatMain,
                "postcombat_main" => phase == Phase::PostCombatMain,
                "beginning_of_combat" => step == TurnStep::BeginCombat,
                "declare_attackers" => step == TurnStep::DeclareAttackers,
                "declare_blockers" => step == TurnStep::DeclareBlockers,
                "combat_damage" => matches!(step, TurnStep::CombatDamage | TurnStep::CombatDamageRegular),
                "end_of_combat" => step == TurnStep::EndCombat,
                "end" => step == TurnStep::End,
                other => return Err(Unsupported(format!("pass_until {other}"))),
            };
            if there && self.at() != start && self.declaring().is_none()
                && self.state.pending_choice.is_none()
            {
                return Ok(());
            }
            self.advance()?;
        }
        Err(Unsupported(format!("never reached {goal}")))
    }

    /// A scenario may go from the attack straight to the blocks, so both
    /// players pass until the engine asks for them. `false` if it is too late
    /// to block.
    fn pass_to_the_blocks(&mut self) -> Result<bool> {
        for _ in 0..30 {
            if self.declaring() == Some(Declaring::Blockers) { return Ok(true); }
            if !matches!(self.state.turn.step, TurnStep::BeginCombat | TurnStep::DeclareAttackers) { break; }
            self.act(Action::PassPriority);
            self.settle()?;
        }
        Ok(false)
    }

    // --- Steps ---------------------------------------------------------------

    /// `false` if the engine refuses the move.
    fn step(&mut self, step: &Step) -> Result<bool> {
        self.answers = PLAYERS.map(|p| Answers::of(&step.choices, p));
        self.arrived.clear();
        let done = self.take(&step.act)?;
        for p in 0..PLAYERS.len() { self.finish_trigger_order(p); }
        self.unchecked.extend(self.answers.iter().flat_map(Answers::left)
            .map(|k| format!("{NEVER_ASKED}{k}")));
        Ok(done)
    }

    fn take(&mut self, act: &Act) -> Result<bool> {
        if let Act::Expect(want) = act { self.expect(want)?; return Ok(true); }
        if let Act::PassUntil(goal) = act { self.pass_until(goal)?; return Ok(true); }
        if let Act::Illegal(inner) = act {
            let before = (self.state.clone(), self.labels.clone(), self.events_seen);
            if self.take(inner)? { return Err(Fail(format!("accepted an illegal move: {inner:?}"))); }
            // An attack or a block is refused where it is declared, and the
            // scenario goes on from there.
            if !matches!(**inner, Act::Attack(_) | Act::Block(_)) {
                (self.state, self.labels, self.events_seen) = before;
            }
            return Ok(true);
        }
        self.settle()?;
        let done = match act {
            Act::Pass(who) => {
                let p = player(who).ok_or_else(|| Unsupported("pass".into()))?;
                if self.state.is_game_over() { return Err(Fail("the game is over".into())); }
                if !matches!(self.declaring(), None | Some(Declaring::Damage)) { self.advance()?; }
                if self.state.priority_player() != p {
                    return Err(Fail(format!("{who} does not have priority")));
                }
                self.act(Action::PassPriority);
                true
            }
            Act::PlayLand(card) => {
                let id = self.id(card)?;
                let play = self.find(|a| matches!(a,
                    Action::PlayLand { object_id, mdfc_back: false } if *object_id == id));
                self.act_if(play)
            }
            Act::Cast(play) => {
                let id = self.id(&play.card)?;
                let mut wanted = self.targets(&play.targets)?;
                let modes = self.which_modes(id, &play.modes, self.printed(id))?;
                // The engine has the targets in the order of the card file's
                // modes, the scenario in that of its own list.
                if let (Some(modes), Some(all)) = (&modes, &mut wanted) {
                    let mut left = std::mem::take(all).into_iter();
                    let mut each: Vec<_> = play.modes.iter().map(|&(_, n)| left.by_ref().take(n).collect::<Vec<_>>()).collect();
                    all.extend(modes.iter().flat_map(|m| std::mem::take(&mut each[m.given])));
                }
                let of_modes = modes.map(|modes| (
                    modes.iter().map(|m| m.index).collect::<Vec<_>>(),
                    modes.iter().map(|m| (m.clauses, play.modes[m.given].1)).collect::<Vec<_>>()));
                let x = play.x;
                let card = self.state.objects.get(id)
                    .ok_or_else(|| Unsupported("a cast of nothing".into()))?;
                let cost = card.characteristics.mana_cost.clone();
                let chosen = self.choose_play(play, cost, &|a| matches!(a,
                    Action::CastSpell { object_id, targets, x_value, modes, .. } if *object_id == id
                        && of_modes.as_ref().is_none_or(|(which, each)| chosen_modes(modes) == *which
                            && (wanted.is_none() || shares(targets, each)))
                        && aims_at(targets, &wanted) && (x.is_none() || *x_value == x)))?;
                self.act_if(chosen)
            }
            Act::Activate(play) => {
                let id = self.id(&play.card)?;
                let wanted = self.targets(&play.targets)?;
                let which = self.which_ability(id, play.line, self.printed(id))?;
                let sacrifice = play.sacrifice.as_ref().map(|s| self.ids(s)).transpose()?;
                let itself = self.sacrifices_itself(id);
                let chosen = self.choose_play(play, None, &|a| matches!(a,
                    Action::ActivateAbility { source, ability_index, targets, additional_costs, .. }
                        if *source == id && which.as_ref().is_none_or(|w| w.contains(ability_index))
                            && aims_at(targets, &wanted)
                            && sacrifice.as_ref().is_none_or(|named| {
                                let mut all: Vec<_> = additional_costs.iter().filter_map(|c| match c {
                                    AdditionalCostPayment::Sacrifice(i) => Some(*i),
                                    _ => None,
                                }).collect();
                                same_set(named, &all) || itself.contains(ability_index) && {
                                    all.retain(|i| *i != id);
                                    same_set(named, &all)
                                }
                            })))?;
                self.act_if(chosen)
            }
            Act::Attack(with) => return self.attack(with),
            Act::Block(with) => {
                let pairs = with.iter().map(|(b, a)| Ok((self.id(b)?, self.id(a)?)))
                    .collect::<Result<Vec<_>>>()?;
                if !self.pass_to_the_blocks()? { return Ok(pairs.is_empty()); }
                let block = self.find(|a| matches!(a, Action::DeclareBlockers { blockers }
                    if blockers.len() == pairs.len() && pairs.iter().all(|(b, a)|
                        blockers.iter().any(|d| d.blocker == *b && d.blocking == *a))));
                self.act_if(block)
            }
            Act::Expect(_) | Act::PassUntil(_) | Act::Illegal(_) => unreachable!("taken above"),
        };
        if done { self.settle()?; }
        Ok(done)
    }

    /// The `printed.tsv` row of the card this object is.
    fn printed(&self, id: ObjectId) -> Option<&'static Printed> {
        let card = self.registry.get(self.state.objects.get(id)?.card_id)?;
        printed::of(self.registry.interner().resolve(card.name)?)
    }

    /// The abilities of an object, by their place in the engine's list, whose
    /// cost says "sacrifice this". A scenario leaves that one unnamed, and
    /// names the source where it is chosen for "sacrifice a creature".
    fn sacrifices_itself(&self, id: ObjectId) -> Vec<usize> {
        let Some(o) = self.state.objects.get(id) else { return Vec::new() };
        self.registry.get(o.card_id).into_iter().flat_map(|d| &d.activated_abilities)
            .chain(&o.intrinsic_activated_abilities)
            .enumerate().filter(|(_, a)| a.cost.sacrifice).map(|(i, _)| i).collect()
    }

    /// The abilities `line` of the card's text can mean, by their place in
    /// the engine's list: every one that is printed there. No ability if the
    /// line prints none, or if the card file lacks it, which is noted since
    /// the refusal to come may then be a gap in the file. `None` where there
    /// is only one to mean.
    fn which_ability(&mut self, id: ObjectId, line: Option<usize>, row: Option<&Printed>)
        -> Result<Option<Vec<usize>>>
    {
        let o = self.state.objects.get(id)
            .ok_or_else(|| Unsupported("an activation of nothing".into()))?;
        let of_the_card = self.registry.get(o.card_id).map_or(0, |d| d.activated_abilities.len());
        let all = of_the_card + o.intrinsic_activated_abilities.len();
        if let (Some(row), Some(line)) = (row, line) {
            if row.abilities.len() != of_the_card {
                return Err(Unsupported("which ability: printed.tsv does not fit the card file".into()));
            }
            if row.missing.contains(&line) {
                self.unchecked.insert(format!("{WANTING}the ability on line {line}"));
            }
            return Ok(Some((0..of_the_card).filter(|&i| row.abilities[i] == line).collect()));
        }
        if all > 1 { return Err(Unsupported("which ability".into())); }
        if all == 0 && !o.characteristics.types.is_land() {
            self.unchecked.insert(format!("{WANTING}any activated ability"));
        }
        Ok(None)
    }

    /// The modes of the card file that the scenario's `modes` are, in the
    /// file's order; `None` where it names none. A mode named twice is there
    /// twice, and the engine offers no such cast.
    fn which_modes(&mut self, id: ObjectId, modes: &[(usize, usize)], row: Option<&Printed>)
        -> Result<Option<Vec<Mode>>>
    {
        if modes.is_empty() { return Ok(None); }
        let o = self.state.objects.get(id).ok_or_else(|| Unsupported("a cast of nothing".into()))?;
        let modal = self.registry.get(o.card_id)
            .and_then(|d| d.spell_ability.as_ref()?.modal.as_ref());
        let row = row.map_or(&[][..], |r| &r.modes);
        let clauses = modal.map_or(&[][..], |m| &m.clauses);
        if row.is_empty() || row.len() != clauses.len() {
            return Err(Unsupported("which mode: printed.tsv does not have the card file's modes".into()));
        }
        let mut out = Vec::new();
        for (given, &(bullet, _)) in modes.iter().enumerate() {
            let index = row.iter().position(|&b| b == bullet)
                .ok_or_else(|| Unsupported(format!("which mode: no bullet {bullet}")))?;
            out.push(Mode { index, clauses: clauses[index].target_requirements.len(), given });
        }
        out.sort_by_key(|m| m.index);
        Ok(Some(out))
    }

    fn act_if(&mut self, a: Option<Action>) -> bool {
        a.map(|a| self.act(a)).is_some()
    }

    fn attack(&mut self, with: &[(String, Option<String>)]) -> Result<bool> {
        let foe = DefendingEntity::Player(1 - self.state.active_player());
        let pairs = with.iter().map(|(a, d)| Ok((self.id(a)?, match d {
            None => foe,
            Some(d) => match player(d) {
                Some(p) => DefendingEntity::Player(p),
                None => DefendingEntity::Planeswalker(self.id(d)?),
            },
        }))).collect::<Result<Vec<_>>>()?;
        let turn = self.state.turn.turn_number;
        let before = self.state.clone();
        for _ in 0..30 {
            if self.declaring() == Some(Declaring::Attackers) { break; }
            if self.state.turn.phase == Phase::PostCombatMain
                || self.state.turn.turn_number != turn || self.state.is_game_over()
            {
                self.state = before;
                self.events_seen = self.state.event_log.len();
                return Ok(false);
            }
            self.act(Action::PassPriority);
            self.settle()?;
        }
        let attack = self.find(|a| matches!(a, Action::DeclareAttackers { attackers }
            if attackers.len() == pairs.len() && pairs.iter().all(|(i, d)|
                attackers.iter().any(|q| q.attacker == *i && q.defending == *d))));
        let done = self.act_if(attack);
        if done { self.settle()?; }
        Ok(done)
    }

    /// Taps for a spell or an ability and returns the version of it the
    /// scenario means: `is_it` is the play, and the step's `sacrifice` and
    /// `discard` say what pays a cost that asks for cards.
    fn choose_play(&mut self, play: &Play, cost: Option<ManaCost>, is_it: &dyn Fn(&Action) -> bool)
        -> Result<Option<Action>>
    {
        let p = self.state.priority_player();
        let named = |g: &Self, k: &str| -> Option<Vec<ObjectId>> {
            g.answers[p as usize].labels(k)
                .map(|l| l.iter().filter_map(|l| g.id(l).ok()).collect())
        };
        // What an activation names in its own `sacrifice` is compared by
        // `is_it`; the step's choice is then for something that resolves.
        let own = play.sacrifice.is_some();
        let sacrifice = if own { None } else { named(self, "sacrifice") };
        let discard = named(self, "discard");
        let paid_by = |paid: &[ObjectId], with: &Option<Vec<ObjectId>>|
            with.as_ref().is_none_or(|w| paid.iter().all(|i| w.contains(i)));
        let wanted = |a: &Action| is_it(a) && {
            let (s, d) = cost_cards(a);
            paid_by(&s, &sacrifice) && paid_by(&d, &discard)
        };
        let (before, seen) = (self.state.clone(), self.events_seen);
        let mut found = self.tap_and_list(play, p, cost.as_ref(), &wanted)?;
        // The plainest way to cast comes first: no alternative cost, then no
        // additional one.
        found.sort_by_key(|a| std::cmp::Reverse(match a {
            Action::CastSpell { additional_costs, cast_modifier, .. } =>
                i32::from(additional_costs.is_empty())
                    + 2 * i32::from(*cast_modifier == CastModifier::None),
            _ => 0,
        }));
        if play.targets.is_none() {
            let mut aims: Vec<String> = found.iter().filter_map(|a| match a {
                Action::CastSpell { targets, .. } | Action::ActivateAbility { targets, .. } =>
                    Some(format!("{:?}", targets.targets)),
                _ => None,
            }).collect();
            aims.sort();
            aims.dedup();
            if aims.len() > 1 { return Err(Prompt("targets left out".into())); }
        }
        // One printed ability can be several in the engine, one to a color,
        // and here the scenario has not said which.
        let mut abilities: Vec<usize> = found.iter().filter_map(|a| match a {
            Action::ActivateAbility { ability_index, .. } => Some(*ability_index),
            _ => None,
        }).collect();
        abilities.sort_unstable();
        abilities.dedup();
        if abilities.len() > 1 {
            return Err(Unsupported(format!("which ability: line {} is {} of them",
                play.line.unwrap_or(0), abilities.len())));
        }
        // A modal spell is cast with modes the scenario names, or not at all.
        if play.modes.is_empty() && found.iter()
            .any(|a| matches!(a, Action::CastSpell { modes, .. } if !chosen_modes(modes).is_empty()))
        {
            return Err(Unsupported("which mode: none is named".into()));
        }
        // Nor is a sacrifice chosen for it.
        if matches!(found.first(), Some(Action::ActivateAbility { .. })) && !own && sacrifice.is_none() {
            let first = cost_cards(&found[0]).0;
            if found.iter().any(|a| !same_set(&cost_cards(a).0, &first)) {
                return Err(Unsupported("which sacrifice: none is named".into()));
            }
        }
        let Some(chosen) = found.into_iter().next() else { return Ok(None) };

        let paid = cost_cards(&chosen);
        for (k, paid, other) in [("sacrifice", paid.0, false), ("discard", paid.1, true)] {
            if paid.is_empty() || (own && k == "sacrifice") { continue; }
            if let Some(no) = self.answers[p as usize].refused_labels(k) {
                let no_ids: Vec<_> = no.iter().filter_map(|l| self.id(l).ok()).collect();
                let refused = |a: &Action| is_it(a) && {
                    let (s, d) = cost_cards(a);
                    same_set(if other { &d } else { &s }, &no_ids)
                };
                let after = (std::mem::replace(&mut self.state, before.clone()), self.events_seen);
                self.events_seen = seen;
                let accepted = !self.tap_and_list(play, p, cost.as_ref(), &refused)?.is_empty();
                (self.state, self.events_seen) = after;
                if accepted { return Err(Fail(format!("accepted {k} {no:?} as a cost"))); }
            }
            let used: Vec<String> = self.answers[p as usize].labels(k).unwrap_or_default()
                .into_iter().filter(|l| self.id(l).is_ok_and(|i| paid.contains(&i))).collect();
            self.answers[p as usize].use_labels(k, &used);
        }
        Ok(Some(chosen))
    }

    /// Taps mana until a play `is_it` picks out is legal, and lists them all:
    /// from the permanents the scenario names, or as the auto-tapper does.
    fn tap_and_list(&mut self, play: &Play, p: PlayerId, cost: Option<&ManaCost>,
                    is_it: &dyn Fn(&Action) -> bool) -> Result<Vec<Action>>
    {
        if let Some(pay) = &play.pay {
            let sources = self.ids(pay)?;
            return Ok(match self.tap_each(self.state.clone(), &sources, is_it) {
                Some((state, found)) => {
                    self.state = state;
                    self.follow_labels();
                    found
                }
                None => Vec::new(),
            });
        }
        // What is activated or sacrificed is not tapped for that cost while
        // anything else can pay it.
        let mut keep = self.ids(play.sacrifice.as_deref().unwrap_or_default())?;
        keep.push(self.id(&play.card)?);
        let Some(taps) = self.tap_plan(p, cost, &keep, is_it) else { return Ok(Vec::new()) };
        for a in taps {
            if is_it(&a) { break; }
            self.act(a);
        }
        Ok(self.legal().into_iter().filter(|a| is_it(a)).collect())
    }

    /// The taps for a play whose payment the scenario leaves open, from lands
    /// alone if they are enough (`docs/SCENARIOS.md`: "the adapter may use
    /// available lands"). The planner itself would as soon tap a creature that
    /// a later step needs. Nor does it know that a land with "{4}, {T}: …"
    /// must not be tapped for the four: what is in `keep` pays only if the
    /// play cannot be made without it.
    fn tap_plan(&self, p: PlayerId, cost: Option<&ManaCost>, keep: &[ObjectId], is_it: &dyn Fn(&Action) -> bool)
        -> Option<Vec<Action>>
    {
        let mut lands_only = self.state.clone();
        let others: Vec<ObjectId> = self.state.objects.iter()
            .filter(|o| o.zone.is_battlefield() && !o.characteristics.types.is_land())
            .map(|o| o.id).collect();
        for id in others { lands_only.objects.tap(id); }
        let sparing = |state: &GameState| -> Option<Vec<Action>> {
            let spared = |a: &Action| matches!(a, Action::ActivateAbility { source, .. } if keep.contains(source));
            if !self.legal().iter().any(|a| spared(a) && is_mana_activation(&self.state, a, self.registry)) {
                return None;
            }
            let ways = auto_tap_ways(state, self.registry, p, cost,
                |_, legal| legal.iter().filter(|a| is_it(a)).cloned().collect(), |a| !spared(a), |_, _| ());
            ways.into_iter().next().map(|(mut taps, play, ())| { taps.push(play); taps })
        };
        sparing(&lands_only).or_else(|| sparing(&self.state))
            .or_else(|| auto_tap_for(&lands_only, self.registry, p, cost, is_it))
            .or_else(|| auto_tap_for(&self.state, self.registry, p, cost, is_it))
    }

    /// Taps each source in turn, trying every mana ability it has.
    fn tap_each(&self, state: GameState, sources: &[ObjectId], is_it: &dyn Fn(&Action) -> bool)
        -> Option<(GameState, Vec<Action>)>
    {
        let Some((first, rest)) = sources.split_first() else {
            let found: Vec<_> = legal_actions(&state, self.registry).into_iter()
                .filter(|a| is_it(a)).collect();
            return if found.is_empty() { None } else { Some((state, found)) };
        };
        legal_actions(&state, self.registry).into_iter()
            .filter(|a| matches!(a, Action::ActivateAbility { source, .. } if source == first)
                && is_mana_activation(&state, a, self.registry))
            .find_map(|a| {
                let (next, _) = engine::step(state.clone(), a, self.registry);
                self.tap_each(next, rest, is_it)
            })
    }

    // --- Assertions ----------------------------------------------------------

    fn expect(&mut self, want: &Mapping) -> Result {
        let mut wrong: Vec<String> = Vec::new();
        // First, so that the rest of this expectation can use the labels;
        // `bind` before `bind_any`, as the suite's checker reads them.
        for kind in BINDS {
            for (label, fit) in want.get(kind).and_then(Value::as_mapping).into_iter().flatten() {
                if let (Some(label), Some(fit)) = (label.as_str(), fit.as_mapping()) {
                    self.bind(label, fit, kind == BIND_ANY, &mut wrong)?;
                }
            }
        }
        for (k, w) in want {
            let k = k.as_str().unwrap_or("?");
            match k {
                _ if BINDS.contains(&k) => {}
                // Only how many objects are on the stack.
                "stack" => if let Some(a) = w.as_sequence() {
                    if a.len() != self.state.stack.len() {
                        wrong.push(format!("{} on the stack, not {}", self.state.stack.len(), a.len()));
                    }
                },
                "priority" => if let Some(p) = w.as_str().and_then(player) {
                    if self.state.priority_player() != p { wrong.push(format!("priority is not {}'s", PLAYERS[p as usize])); }
                },
                "winner" => {
                    let won = match &self.state.result {
                        None => None,
                        Some(GameResult::Win(p)) => Some(PLAYERS.get(*p as usize).copied().unwrap_or("?")),
                        Some(GameResult::Draw) => Some("draw"),
                        Some(_) => Some("?"),
                    };
                    if w.as_str() != won { wrong.push(format!("the winner is {won:?}")); }
                }
                _ => match (player(k), w.as_mapping()) {
                    (Some(p), Some(w)) => self.expect_player(p, w, &mut wrong),
                    (None, Some(w)) if self.labels.contains_key(k) => self.expect_object(k, w, &mut wrong),
                    (Some(_), None) => {}
                    _ => { self.unchecked.insert(k.to_string()); }
                },
            }
        }
        if wrong.is_empty() { Ok(()) } else { Err(Fail(wrong.join("; "))) }
    }

    fn expect_player(&mut self, p: PlayerId, want: &Mapping, wrong: &mut Vec<String>) {
        let name = PLAYERS[p as usize];
        for (k, w) in want {
            let k = k.as_str().unwrap_or_default();
            let zone = match k {
                "hand" => Zone::Hand(p),
                "graveyard" => Zone::Graveyard(p),
                "library" => Zone::Library(p),
                "battlefield" => Zone::Battlefield,
                "life" => {
                    let life = i64::from(self.state.player(p).life);
                    if w.as_i64() != Some(life) { wrong.push(format!("{name} has {life} life, not {}", show(w))); }
                    continue;
                }
                "mana_pool" => {
                    let mut pool: BTreeMap<&str, u64> = BTreeMap::new();
                    for unit in self.state.player(p).mana_pool.iter() {
                        *pool.entry(match unit.color {
                            ManaColor::White => "W",
                            ManaColor::Blue => "U",
                            ManaColor::Black => "B",
                            ManaColor::Red => "R",
                            ManaColor::Green => "G",
                            ManaColor::Colorless => "C",
                        }).or_default() += 1;
                    }
                    let want = w.as_mapping().cloned().unwrap_or_default();
                    if want.len() != pool.len() || want.iter().any(|(c, n)|
                        c.as_str().and_then(|c| pool.get(c)).copied() != n.as_u64())
                    {
                        wrong.push(format!("{name}'s mana is {pool:?}, not {}", show(w)));
                    }
                    continue;
                }
                _ => { self.unchecked.insert(format!("player.{k}")); continue }
            };
            let ids: Vec<_> = match zone {
                Zone::Library(_) => self.state.player(p).library_top_to_bottom.iter().copied().collect(),
                _ => self.state.objects.objects_in_zone(zone)
                    .filter(|o| zone != Zone::Battlefield || o.controller == p).map(|o| o.id).collect(),
            };
            for (test, w) in w.as_mapping().into_iter().flatten() {
                let test = test.as_str().unwrap_or("?");
                if test == "count" {
                    if w.as_u64() != Some(ids.len() as u64) {
                        wrong.push(format!("{name}'s {k} has {} cards, not {}", ids.len(), show(w)));
                    }
                    continue;
                }
                if test == "tokens" && zone == Zone::Battlefield {
                    self.expect_tokens(name, &ids, w, wrong);
                    continue;
                }
                let labels: Option<Vec<(&str, ObjectId)>> = w.as_sequence().and_then(|a| a.iter()
                    .map(|l| { let l = l.as_str()?; Some((l, self.id(l).ok()?)) }).collect());
                let Some(labels) = labels else {
                    self.unchecked.insert(format!("player.{k}.{test}"));
                    continue;
                };
                let n = labels.len();
                let at = |i: usize| match test {
                    "top" => ids.get(i),
                    _ => (ids.len() + i).checked_sub(n).and_then(|i| ids.get(i)),
                };
                for (i, (l, id)) in labels.iter().enumerate() {
                    let holds = match test {
                        "includes" => ids.contains(id),
                        "excludes" => !ids.contains(id),
                        "top" | "bottom" if zone == Zone::Library(p) => at(i) == Some(id),
                        _ => { self.unchecked.insert(format!("player.{k}.{test}")); break }
                    };
                    if !holds { wrong.push(format!("{name}'s {k}: {l} breaks {test}")); }
                }
            }
        }
    }

    /// Every token among `ids`, by name. Arcana calls a Treasure token
    /// "Treasure", the suite "Treasure Token" (CR 111.4).
    fn expect_tokens(&self, name: &str, ids: &[ObjectId], want: &Value, wrong: &mut Vec<String>) {
        let bare = |n: &str| n.strip_suffix(" Token").unwrap_or(n).to_string();
        let mut has: BTreeMap<String, u64> = BTreeMap::new();
        for o in ids.iter().filter_map(|i| self.state.objects.get(*i)).filter(|o| o.is_token) {
            let n = self.registry.interner().resolve(o.characteristics.name).unwrap_or("?");
            *has.entry(bare(n)).or_default() += 1;
        }
        let mut wanted: BTreeMap<String, u64> = BTreeMap::new();
        for t in want.as_sequence().into_iter().flatten() {
            *wanted.entry(bare(t["name"].as_str().unwrap_or("?"))).or_default() +=
                t.get("count").and_then(Value::as_u64).unwrap_or(1);
        }
        if has != wanted { wrong.push(format!("{name}'s tokens are {has:?}, not {wanted:?}")); }
    }

    fn expect_object(&mut self, label: &str, want: &Mapping, wrong: &mut Vec<String>) {
        let id = *self.labels[label].last().expect("a label has an id");
        let (faults, unread) = self.object_faults(label, id, want);
        wrong.extend(faults);
        self.unchecked.extend(unread.into_iter().map(|k| format!("object.{k}")));
    }

    /// `expect.bind`: `label` is from here on the one object that fits and has
    /// no label yet. `bind_any` takes the oldest of several, so two of them
    /// with the same words name two of a kind. A part of `fit` this adapter
    /// does not read is left unchecked; if more than one object fits what it
    /// does read, it cannot tell which is meant.
    fn bind(&mut self, label: &str, fit: &Mapping, any: bool, wrong: &mut Vec<String>) -> Result {
        let labeled: Vec<ObjectId> = self.labels.values().filter_map(|ids| ids.last().copied()).collect();
        let mut fits: Vec<ObjectId> = Vec::new();
        let mut unread: BTreeSet<String> = BTreeSet::new();
        for id in self.state.objects.ids() {
            if labeled.contains(&id) { continue; }
            let (faults, skipped) = self.object_faults(label, id, fit);
            unread.extend(skipped);
            if faults.is_empty() { fits.push(id); }
        }
        fits.sort_unstable();
        match (fits.first(), fits.len()) {
            (None, _) => {
                // What it might have been: the tokens that have no label.
                let mut tokens: Vec<&str> = self.state.objects.iter()
                    .filter(|o| o.is_token && !labeled.contains(&o.id))
                    .map(|o| self.registry.interner().resolve(o.characteristics.name).unwrap_or("?"))
                    .collect();
                tokens.sort_unstable();
                tokens.truncate(6);
                wrong.push(format!("nothing fits {label}: {}; tokens without a label: {tokens:?}",
                    show(&Value::Mapping(fit.clone()))));
            }
            (Some(id), n) if n == 1 || any => { self.labels.insert(label.to_string(), vec![*id]); }
            (_, n) => match unread.first() {
                Some(k) => return Err(Unsupported(format!("bind.{k}"))),
                None => wrong.push(format!("{n} objects fit {label}")),
            },
        }
        self.unchecked.extend(unread.into_iter().map(|k| format!("bind.{k}")));
        Ok(())
    }

    /// What the object does not meet of `want`, and the keys of `want` that
    /// are not read.
    fn object_faults(&self, label: &str, id: ObjectId, want: &Mapping)
        -> (Vec<String>, Vec<String>)
    {
        let (mut wrong, mut unread) = (Vec::new(), Vec::new());
        let object = self.state.objects.get(id);
        // What the object is now, under every effect on it (CR 613).
        let now = self.state.characteristics_view(id);
        let now = now.as_deref();
        for (k, w) in want {
            let k = k.as_str().unwrap_or_default();
            let mut no = |got: String| wrong.push(format!("{label} {k} is {got}, not {}", show(w)));
            match (k, object) {
                ("token", Some(o)) => if w.as_bool() != Some(o.is_token) { no(o.is_token.to_string()); },
                // Arcana calls a Treasure token "Treasure", the suite
                // "Treasure Token" (CR 111.4).
                // A name the suite gives as a reference into card text it
                // does not ship cannot be read here.
                ("name", Some(_)) if w.as_str().is_some_and(|n| n.starts_with(LOCAL)) => unread.push(k.to_string()),
                // An emblem has no name (CR 114.3). The suite calls one after
                // its maker ("Vivien Reid Emblem"), and Arcana keeps the
                // maker of none.
                ("name", Some(o)) if o.zone == Zone::Command
                    && w.as_str().is_some_and(|n| n.ends_with(" Emblem")) => unread.push(k.to_string()),
                ("name", Some(o)) => {
                    let name = now.map_or(o.characteristics.name, |c| c.name);
                    let name = self.registry.interner().resolve(name).unwrap_or("?");
                    fn bare(n: &str, token: bool) -> &str {
                        if token { n.strip_suffix(" Token").unwrap_or(n) } else { n }
                    }
                    // `name: null` is an object with no name (a face-down one).
                    let holds = match w {
                        Value::Null => name.is_empty(),
                        _ => w.as_str().map(|n| bare(n, o.is_token)) == Some(bare(name, o.is_token)),
                    };
                    if !holds { no(format!("{name:?}")); }
                }
                ("zone", o) => {
                    let zone = o.map(|o| match o.zone {
                        Zone::Library(_) => "library",
                        Zone::Hand(_) => "hand",
                        Zone::Battlefield => "battlefield",
                        Zone::Graveyard(_) => "graveyard",
                        Zone::Stack => "stack",
                        Zone::Exile => "exile",
                        Zone::Command => "command",
                    });
                    if w.as_str() != zone { no(zone.unwrap_or("nowhere").into()); }
                }
                ("power", _) | ("toughness", _) => {
                    let n = if k == "power" { self.state.computed_power(id) } else { self.state.computed_toughness(id) };
                    if w.as_i64() != n.map(i64::from) { no(format!("{n:?}")); }
                }
                ("tapped", Some(o)) => if w.as_bool() != Some(o.is_tapped()) { no(o.is_tapped().to_string()); },
                ("damage", Some(o)) => if w.as_u64() != Some(u64::from(o.damage_marked)) { no(o.damage_marked.to_string()); },
                ("controller", Some(o)) => if w.as_str().and_then(player) != Some(o.controller) { no(format!("player {}", o.controller)); },
                ("owner", Some(o)) => if w.as_str().and_then(player) != Some(o.owner) { no(format!("player {}", o.owner)); },
                ("attached_to", Some(o)) => {
                    let host = w.as_str().and_then(|l| self.labels.get(l)).and_then(|ids| ids.last()).copied();
                    if host != o.attached_to { no(format!("{:?}", o.attached_to)); }
                }
                ("counters", Some(o)) => {
                    let has: HashMap<CounterKind, u64> = o.counters.iter()
                        .filter(|(_, n)| **n > 0).map(|(k, n)| (*k, u64::from(*n))).collect();
                    let want = w.as_mapping().cloned().unwrap_or_default();
                    if want.len() != has.len() || want.iter().any(|(k, n)|
                        k.as_str().and_then(|k| self.counter(k)).and_then(|k| has.get(&k)).copied() != n.as_u64())
                    {
                        let mut has: Vec<_> = has.iter().map(|(k, n)| format!("{k:?}: {n}")).collect();
                        has.sort();
                        no(format!("{{{}}}", has.join(", ")));
                    }
                }
                // A list is all of them: `colors: []` is a colorless object.
                ("types" | "supertypes" | "colors", Some(_)) => match (now, names(w)) {
                    (Some(c), Some(want)) => {
                        let words = words(k, c);
                        let has: BTreeSet<&str> = words.iter().filter(|(_, is)| *is).map(|(w, _)| *w).collect();
                        if want.iter().any(|n| !words.iter().any(|(w, _)| w == n)) {
                            // A word this crate has no reading of.
                            unread.push(k.to_string());
                        } else if has != want {
                            wrong.push(format!("{label} {k} is {}, not {}", list(&has), list(&want)));
                        }
                    }
                    _ => unread.push(k.to_string()),
                },
                // A list is all of them; `includes` and `excludes` name some.
                ("subtypes", Some(_)) => {
                    let Some(c) = now else { unread.push(k.to_string()); continue };
                    let has: BTreeSet<&str> = c.subtypes.iter()
                        .filter_map(|s| self.registry.interner().resolve(s)).collect();
                    fn part<'v>(m: &'v Mapping, key: &str) -> Option<BTreeSet<&'v str>> {
                        m.get(key).map_or(Some(BTreeSet::new()), names)
                    }
                    let asked = match w {
                        Value::Mapping(m) if m.keys().all(|k| matches!(k.as_str(), Some("includes" | "excludes")))
                            => part(m, "includes").zip(part(m, "excludes")).map(|(i, e)| (i, e, false)),
                        _ => names(w).map(|all| (all, BTreeSet::new(), true)),
                    };
                    let Some((includes, excludes, all)) = asked else { unread.push(k.to_string()); continue };
                    // An object that is every creature type (CR 702.73a) has
                    // each of the rules' creature types, whether or not it
                    // lists it.
                    let every = c.every_creature_type;
                    let is = |n: &str| has.contains(n) || (every
                        && self.registry.interner().lookup(n).is_some_and(arcana_core::types::is_rules_creature_type));
                    let shown = format!("{}{}", list(&has), if every { " and every creature type" } else { "" });
                    if let Some(out) = excludes.iter().find(|n| is(n)) {
                        wrong.push(format!("{label} subtypes is {shown}, {out} among them"));
                    } else if all && (every || has != includes) {
                        wrong.push(format!("{label} subtypes is {shown}, not {}", list(&includes)));
                    } else if let Some(lacks) = includes.iter().find(|n| !is(n)) {
                        wrong.push(format!("{label} subtypes is {shown}, without {lacks}"));
                    }
                }
                ("mana_value", Some(o)) => match now {
                    Some(c) => {
                        // The X of a spell on the stack counts (CR 202.3e),
                        // and the state reads that from the object.
                        let n = if o.zone == Zone::Stack { self.state.mana_value_of(o) }
                            else { c.mana_cost.as_ref().map_or(0, ManaCost::mana_value) };
                        if w.as_u64() != Some(u64::from(n)) { no(n.to_string()); }
                    }
                    None => unread.push(k.to_string()),
                },
                ("has" | "lacks", Some(_)) => for name in w.as_sequence().into_iter().flatten() {
                    match name.as_str().and_then(keyword) {
                        Some(kw) => if self.state.has_keyword(id, &kw) != (k == "has") {
                            wrong.push(format!("{label} {} {}", if k == "has" { "lacks" } else { "has" }, show(name)));
                        },
                        None => unread.push(k.to_string()),
                    }
                },
                _ => unread.push(k.to_string()),
            }
        }
        (wrong, unread)
    }
}

/// A value as it would be written on one line.
fn show(v: &Value) -> String {
    serde_yaml_ng::to_string(v).unwrap_or_default().trim().replace('\n', ", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A board is put down, not entered: a replacement effect printed on one
    /// permanent does not change the counters another is placed with, in
    /// either order, and is in force once the board is down.
    #[test]
    fn setup_places_a_board_without_one_card_changing_another() {
        let mut registry = CardRegistry::new();
        arcana_cards::register_all::register_all(&mut registry);
        for order in ["[Doubling Season, {walker: Basri Ket}]", "[{walker: Basri Ket}, Doubling Season]"] {
            let setup: Value = serde_yaml_ng::from_str(&format!(
                "turn: {{active: alice}}\nalice: {{battlefield: {order}}}\nbob: {{}}\n")).unwrap();
            let g = Game::set_up(&setup, &registry).unwrap_or_else(|_| panic!("{order} sets up"));
            let walker = g.id("walker").unwrap_or_else(|_| panic!("{order} labels the walker"));
            let loyalty = g.state.objects.get(walker).unwrap().count_counters(CounterKind::Loyalty);
            assert_eq!(loyalty, 3, "{order}: Basri Ket is placed with his printed loyalty");
            assert!(!g.state.replacement_effects.is_empty(), "{order}: Doubling Season is in force");
        }
    }

    fn registry() -> CardRegistry {
        let mut registry = CardRegistry::new();
        arcana_cards::register_all::register_all(&mut registry);
        registry
    }

    /// Alice casts Dragon Fodder, which makes two 1/1 Goblin tokens, and the
    /// scenario goes on with `then`. The game as it stood at the end, and
    /// what stopped it.
    fn after_dragon_fodder<'a>(registry: &'a CardRegistry, then: &str) -> (Game<'a>, Result) {
        played(registry, &format!(
            "setup:\n  alice:\n    hand: [{{fodder: Dragon Fodder}}]\n    \
             battlefield: [{{m1: Mountain}}, {{card: Mountain, count: 2}}]\n  bob: {{}}\n\
             steps:\n  - cast: {{card: fodder}}\n  - pass_until: stack_empty\n{then}"))
    }

    /// The scenario `text` played through: the game as it stood at the end,
    /// and what stopped it.
    fn played<'a>(registry: &'a CardRegistry, text: &str) -> (Game<'a>, Result) {
        let doc: Value = serde_yaml_ng::from_str(text).expect("valid YAML");
        let script = crate::scenario::script(&doc).expect("a scenario this crate reads");
        let mut game = Game::set_up(&script.setup, registry).unwrap_or_else(|_| panic!("sets up"));
        let mut stop = Ok(());
        for step in &script.steps {
            match game.step(step) {
                Ok(true) => {}
                Ok(false) => { stop = Err(Fail("refused".into())); break }
                Err(e) => { stop = Err(e); break }
            }
        }
        (game, stop)
    }

    /// A game from its start: Alice's deck is seven different cards, so her
    /// hand is all of it, and Bob's is 20 Plains.
    fn from_the_start<'a>(registry: &'a CardRegistry, alice: &str, bob: &str) -> (Game<'a>, Result) {
        played(registry, &format!(
            "setup:\n  turn: {{step: start, chooser: bob}}\n  alice:\n    filler: 0\n    library: \
             [{{a1: Plains}}, {{a2: Island}}, {{a3: Swamp}}, {{a4: Mountain}}, {{a5: Forest}}, \
             {{a6: Bear Cub}}, {{a7: Savannah Lions}}]\n  bob: {{}}\nsteps:\n  \
             - pass_until: upkeep\n    choices:\n      alice: {alice}\n      bob: {bob}\n"))
    }

    /// The chooser picks who goes first; each mulligan's cards go to the
    /// bottom in the order given; and what may not go there is refused.
    #[test]
    fn a_scenario_can_begin_before_the_game() {
        let registry = registry();
        let (g, stop) = from_the_start(&registry,
            "{mulligans: 2, illegal: {bottom: [[a1, a2], [a2, a2]]}, bottom: [[a1], [a3, a2]]}",
            "{starting_player: alice, mulligans: 1, bottom: [[{match: {name: Plains}}]]}");
        stop.expect("plays to the first upkeep");
        assert_eq!((g.state.active_player(), g.state.turn.step), (0, TurnStep::Upkeep));
        let hands = [0, 1].map(|p| g.state.objects.count_in_zone(Zone::Hand(p)));
        assert_eq!(hands, [5, 6]);
        let library: Vec<_> = g.state.player(0).library_top_to_bottom.iter().copied().collect();
        assert_eq!(library, [g.id("a3").ok().unwrap(), g.id("a2").ok().unwrap()]);
        assert!(g.answers.iter().all(|a| a.left().next().is_none()), "every answer was asked for");
        // A set that may not go there fails the scenario that calls it legal,
        // and so does a legal one called illegal.
        let bob = "{starting_player: bob, mulligans: 0}";
        for bad in ["bottom: [[a1, a2]]", "bottom: [[]]", "illegal: {bottom: [[a2]]}, bottom: [[a1]]"] {
            let (_, stop) = from_the_start(&registry, &format!("{{mulligans: 1, {bad}}}"), bob);
            assert!(matches!(stop, Err(Fail(_))), "{bad}: {stop:?}");
        }
        // Nobody who has kept is asked again: Bob's one answer is enough.
        let (_, stop) = from_the_start(&registry, "{mulligans: 1, bottom: [[a1]]}", bob);
        assert_eq!(stop, Ok(()));
    }

    /// Seven mulligans leave no hand, and an eighth is not offered.
    #[test]
    fn an_eighth_mulligan_is_refused() {
        let registry = registry();
        let bottom = "[a1], [a1, a2], [a1, a2, a3], [a1, a2, a3, a4], [a1, a2, a3, a4, a5], \
            [a1, a2, a3, a4, a5, a6], [a7, a6, a5, a4, a3, a2, a1]";
        let bob = "{starting_player: bob, mulligans: 7}";
        let (g, stop) = from_the_start(&registry, &format!("{{mulligans: 7, bottom: [{bottom}]}}"), bob);
        stop.expect("plays to the first upkeep");
        let hands = [0, 1].map(|p| g.state.objects.count_in_zone(Zone::Hand(p)));
        assert_eq!(hands, [0, 0]);
        let (_, stop) = from_the_start(&registry, &format!("{{mulligans: 8, bottom: [{bottom}]}}"), bob);
        assert_eq!(stop, Err(Fail("refused MulliganAgain of alice".into())));
    }

    /// `line` picks the ability printed there, in whatever order the card
    /// file has them: Cranial Plating's has "Equip {1}", the last line, first.
    #[test]
    fn a_line_names_the_ability_printed_there() {
        let registry = registry();
        let plating = |line: usize, swamps: usize| {
            let (game, stop) = played(&registry, &format!(
                "setup:\n  alice:\n    battlefield: [{{plating: Cranial Plating}}, {{cub: Bear Cub}}, \
                 {{card: Swamp, count: {swamps}}}]\n  bob: {{}}\nsteps:\n  \
                 - activate: {{card: plating, line: {line}, targets: [cub]}}\n  \
                 - expect: {{stack: [{{ability: plating}}]}}\n  - pass_until: stack_empty\n  \
                 - expect: {{plating: {{attached_to: cub}}}}\n"));
            let lands = game.state.objects.iter().filter(|o| o.is_tapped()).count();
            (stop, lands)
        };
        assert_eq!(plating(3, 2), (Ok(()), 1), "Equip {{1}}");
        assert_eq!(plating(2, 2), (Ok(()), 2), "{{B}}{{B}}: Attach");
        assert_eq!(plating(2, 1).0, Err(Fail("refused".into())), "one Swamp does not pay {{B}}{{B}}");
        assert_eq!(plating(1, 2).0, Err(Fail("refused".into())), "a static ability is not activated");
    }

    /// Distorting Lens has one printed ability and five in the engine, one
    /// to a color. The scenario does not say which, so none is taken.
    #[test]
    fn a_line_that_is_several_abilities_is_not_guessed() {
        let registry = registry();
        let (_, stop) = played(&registry, "setup:\n  alice:\n    battlefield: [{lens: Distorting Lens}, {cub: Bear Cub}]\n  \
            bob: {}\nsteps:\n  - activate: {card: lens, line: 1, targets: [cub]}\n");
        assert_eq!(stop, Err(Unsupported("which ability: line 1 is 5 of them".into())));
    }

    /// An ability that the card prints and its file lacks cannot be
    /// activated, and the refusal says so; a line with no activated ability
    /// is refused without more. A row that does not fit the file says nothing.
    #[test]
    fn a_line_without_an_ability_is_refused() {
        let registry = registry();
        let (mut game, _) = played(&registry,
            "setup:\n  alice:\n    battlefield: [{passage: Rogue's Passage}]\n  bob: {}\nsteps: []\n");
        let id = game.id("passage").unwrap();
        let row = Printed { abilities: vec![1, 2], missing: vec![4], modes: vec![] };
        let mut which = |line: usize, row: &Printed| {
            let which = game.which_ability(id, Some(line), Some(row));
            (which, std::mem::take(&mut game.unchecked).into_iter().collect::<Vec<_>>())
        };
        assert_eq!(which(2, &row), (Ok(Some(vec![1])), vec![]));
        assert_eq!(which(3, &row), (Ok(Some(vec![])), vec![]));
        assert_eq!(which(4, &row), (Ok(Some(vec![])), vec!["refused for want of the ability on line 4".to_string()]));
        let old = Printed { abilities: vec![1], ..row };
        assert!(matches!(which(1, &old).0, Err(Unsupported(_))));
    }

    /// Rogue's Passage makes mana and has a "{4}, {T}: …": it is not tapped
    /// for the four while four other lands are there, and with three it
    /// cannot be activated at all.
    #[test]
    fn what_is_activated_does_not_pay_for_itself() {
        let registry = registry();
        for (plains, held) in [(4, Ok(())), (3, Err(Fail("refused".into())))] {
            let (_, stop) = played(&registry, &format!(
                "setup:\n  alice:\n    battlefield: [{{passage: Rogue's Passage}}, {{cub: Bear Cub}}, \
                 {{card: Plains, count: {plains}}}]\n  bob: {{}}\nsteps:\n  \
                 - activate: {{card: passage, line: 2, targets: [cub]}}\n"));
            assert_eq!(stop, held, "{plains} Plains");
        }
    }

    /// A scenario that starts in a step has priority there. What begins with
    /// the step has happened: Verdant Force, which makes a Saproling at the
    /// beginning of each upkeep, makes none for the upkeep it starts in and
    /// one for the next.
    #[test]
    fn a_scenario_can_begin_in_a_step() {
        let registry = registry();
        let run = |step: &str, then: &str| played(&registry, &format!(
            "setup:\n  turn: {{active: alice, step: {step}}}\n  alice:\n    hand: [{{bolt: Lightning Bolt}}]\n    \
             battlefield: [{{force: Verdant Force}}, {{cub: Bear Cub}}, Mountain]\n  bob: {{}}\nsteps:\n{then}"));
        use TurnStep as T;
        for (step, at) in [("upkeep", T::Upkeep), ("draw", T::Draw), ("precombat_main", T::Main),
            ("beginning_of_combat", T::BeginCombat), ("postcombat_main", T::Main), ("end", T::End)]
        {
            let (game, stop) = run(step, "  - cast: {card: bolt, targets: [bob]}\n  - pass_until: stack_empty\n  \
                - expect: {priority: alice, stack: [], bob: {life: 17}, alice: {hand: {count: 0}, battlefield: {tokens: []}}}\n");
            assert_eq!(stop, Ok(()), "{step}");
            assert!(game.state.turn.is_valid() && game.state.turn.step == at, "{step}");
        }
        let next = "  - pass_until: upkeep\n  - expect: {priority: bob, stack: [{trigger: force}]}\n";
        for step in ["upkeep", "end"] { assert_eq!(run(step, next).1, Ok(()), "{step}"); }
        let (_, stop) = run("beginning_of_combat", "  - attack: [cub]\n  - pass_until: combat_damage\n  - expect: {bob: {life: 18}}\n");
        assert_eq!(stop, Ok(()));
    }

    /// A card outside the battlefield has the counters the setup gives it.
    #[test]
    fn a_card_in_exile_has_its_counters() {
        let registry = registry();
        let (_, stop) = played(&registry,
            "setup:\n  alice:\n    exile: [{cub: {card: Bear Cub, counters: {time: 2}}}]\n  bob: {}\nsteps:\n  \
             - expect: {cub: {zone: exile, counters: {time: 2}}}\n");
        assert_eq!(stop, Ok(()));
    }

    /// `pregame`: the hands are as given, and the game's first turn begins.
    /// The player who takes it does not draw (CR 103.8a).
    #[test]
    fn a_scenario_can_begin_with_the_hands_kept() {
        let registry = registry();
        let (game, stop) = played(&registry,
            "setup:\n  turn: {active: bob, step: pregame}\n  alice: {hand: [{a: Bear Cub}]}\n  bob: {hand: [{b: Bear Cub}]}\n\
             steps:\n  - pass_until: upkeep\n  - expect: {priority: bob, bob: {hand: {count: 1}}}\n  \
             - pass_until: precombat_main\n  - expect: {priority: bob, bob: {hand: {count: 1}}}\n  \
             - pass_until: precombat_main\n  - expect: {priority: alice, alice: {hand: {count: 2, includes: [a]}}}\n");
        assert_eq!(stop, Ok(()));
        assert_eq!(game.state.turn.turn_number, 2);
    }

    /// Kolaghan's Command has its modes in another order in its card file:
    /// `mode` counts the printed bullets, and each mode takes its own list of
    /// targets, whichever comes first.
    #[test]
    fn a_mode_is_named_by_its_bullet() {
        let registry = registry();
        let command = |cast: &str, then: &str| {
            let (game, stop) = played(&registry, &format!(
                "setup:\n  alice:\n    battlefield: [Swamp, Mountain, Mountain]\n    hand: [{{command: Kolaghan's Command}}]\n    \
                 graveyard: [{{dead: Bear Cub}}]\n  bob:\n    battlefield: [{{axe: Bearded Axe}}, {{cub: Bear Cub}}]\n    \
                 hand: [Plains]\nsteps:\n  - cast: {{card: command, {cast}}}\n  - pass_until: stack_empty\n  - expect: {then}\n"));
            drop(game);
            stop
        };
        // Return a creature card; two damage. In the file: the other way.
        let then = "{dead: {zone: hand}, cub: {zone: graveyard}, axe: {zone: battlefield}, bob: {hand: {count: 1}}}";
        assert_eq!(command("mode: [1, 4], targets: [[dead], [cub]]", then), Ok(()));
        assert_eq!(command("mode: [4, 1], targets: [[cub], [dead]]", then), Ok(()));
        // Discard; destroy an artifact.
        let then = "{axe: {zone: graveyard}, cub: {zone: battlefield}, dead: {zone: graveyard}, bob: {hand: {count: 0}}}";
        assert_eq!(command("mode: [2, 3], targets: [[bob], [axe]]", then), Ok(()));
        let refused = Err(Fail("refused".into()));
        for cast in ["mode: [3, 4], targets: [[cub], [axe]]", "mode: [3, 4], targets: [[], [axe, cub]]",
            "mode: [4, 4], targets: [[bob], [cub]]", "mode: [4], targets: [[bob]]", "mode: [1, 2, 4], targets: [[dead], [bob], [cub]]"]
        {
            assert_eq!(command(cast, "{}"), refused, "{cast}");
        }
        for (cast, why) in [("targets: [cub]", None), ("mode: 5, targets: [cub]", Some("which mode: no bullet 5"))] {
            let stop = command(cast, "{}");
            assert!(match why {
                Some(why) => stop == Err(Unsupported(why.into())),
                None => stop != Ok(()),
            }, "{cast}: {stop:?}");
        }
    }

    /// An emblem is found where it is, and what the suite calls it is
    /// reported as unread: it has no name (CR 114.3).
    #[test]
    fn an_emblem_is_found_without_its_name() {
        let registry = registry();
        let (game, stop) = played(&registry,
            "setup:\n  alice:\n    battlefield: [{vivien: {card: Vivien Reid, counters: {loyalty: 8}}}, {cub: Bear Cub}]\n  bob: {}\nsteps:\n  \
             - activate: {card: vivien, line: 3}\n  - pass_until: stack_empty\n  \
             - expect: {bind: {emblem: {zone: command, name: Vivien Reid Emblem, owner: alice}}, cub: {power: 4}}\n");
        assert_eq!(stop, Ok(()));
        assert_eq!(game.unchecked.into_iter().collect::<Vec<_>>(), ["bind.name"]);
    }

    /// A modal spell cast without saying how is not given a mode.
    #[test]
    fn a_mode_left_out_is_not_guessed() {
        let registry = registry();
        let (_, stop) = played(&registry, "setup:\n  alice:\n    battlefield: [{card: Mountain, count: 3}]\n    \
            hand: [{storm: Slagstorm}]\n  bob: {}\nsteps:\n  - cast: {card: storm}\n");
        assert_eq!(stop, Err(Unsupported("which mode: none is named".into())));
    }

    /// A setup can have a token on the battlefield: named by its maker, in
    /// the state it is given, and with the abilities it has.
    #[test]
    fn a_setup_can_have_tokens() {
        let registry = registry();
        let (game, stop) = played(&registry,
            "setup:\n  alice:\n    battlefield:\n      - food: {token_of: Midnight Snack}\n      - {token_of: Dragon Fodder, count: 2}\n      \
               - goblin: {token_of: Dragon Fodder, tapped: true, counters: {+1/+1: 1}}\n      - {card: Forest, count: 2}\n  \
             bob: {}\nsteps:\n  - expect:\n      goblin: {token: true, name: Goblin Token, tapped: true, power: 2, types: [Creature]}\n      \
             alice: {battlefield: {tokens: [{name: Goblin Token, count: 3}, {name: Food Token}]}}\n  \
             - activate: {card: food, line: 1}\n  - pass_until: stack_empty\n  \
             - expect: {alice: {life: 23, battlefield: {tokens: [{name: Goblin Token, count: 3}]}}}\n");
        assert_eq!((stop, game.unchecked), (Ok(()), BTreeSet::new()));
        let doc: Value = serde_yaml_ng::from_str(
            "setup: {alice: {battlefield: [{token_of: Cat Collector}]}, bob: {}}\nsteps: []\n").unwrap();
        let script = crate::scenario::script(&doc).expect("a scenario this crate reads");
        assert_eq!(Game::set_up(&script.setup, &registry).err(),
            Some(Unsupported("token_of: Cat Collector makes 2 kinds".into())));
    }

    /// `sacrifice` is all that pays "Sacrifice a creature", the source itself
    /// if it is named, and nothing else will do.
    #[test]
    fn an_activation_sacrifices_what_is_named() {
        let registry = registry();
        let imp = |sacrifice: &str, then: &str| played(&registry, &format!(
            "setup:\n  alice:\n    battlefield: [{{imp: Flesh-Eater Imp}}, {{a: Bear Cub}}, {{b: Bear Cub}}, {{land: Forest}}]\n  \
             bob:\n    battlefield: [{{c: Bear Cub}}]\nsteps:\n  - activate: {{card: imp, line: 3{sacrifice}}}\n  - expect: {then}\n")).1;
        assert_eq!(imp(", sacrifice: [b]", "{a: {zone: battlefield}, b: {zone: graveyard}}"), Ok(()));
        assert_eq!(imp(", sacrifice: [imp]", "{a: {zone: battlefield}, imp: {zone: graveyard}}"), Ok(()));
        for no in ["[land]", "[c]", "[a, b]", "[]"] {
            assert_eq!(imp(&format!(", sacrifice: {no}"), "{}"), Err(Fail("refused".into())), "{no}");
        }
        assert_eq!(imp("", "{}"), Err(Unsupported("which sacrifice: none is named".into())));
    }

    /// "Sacrifice this" is not named, and is not missed.
    #[test]
    fn sacrifice_this_is_not_named() {
        let registry = registry();
        let (_, stop) = played(&registry,
            "setup:\n  alice:\n    battlefield: [{food: {token_of: Midnight Snack}}, {forest: Forest}, Forest]\n  bob: {}\nsteps:\n  \
             - illegal: {activate: {card: food, line: 1, sacrifice: [forest]}}\n  - activate: {card: food, line: 1, sacrifice: []}\n  \
             - expect: {alice: {battlefield: {tokens: []}}}\n");
        assert_eq!(stop, Ok(()));
    }

    /// Flamewake Phoenix in Alice's graveyard asks her for {R} at the
    /// beginning of combat, beside `sources` on her battlefield. The scenario
    /// says nothing of the cost.
    fn phoenix<'a>(registry: &'a CardRegistry, sources: &str) -> (Game<'a>, Result) {
        played(registry, &format!(
            "setup:\n  alice:\n    battlefield: [{{vampire: Highborn Vampire}}{sources}]\n    \
             graveyard: [{{phoenix: Flamewake Phoenix}}]\n  bob: {{}}\nsteps:\n  \
             - pass_until: beginning_of_combat\n  - expect: {{stack: [{{trigger: phoenix}}]}}\n  \
             - pass_until: stack_empty\n  - expect: {{phoenix: {{zone: graveyard}}}}\n"))
    }

    /// A cost the player has no way to pay has one answer, and the scenario
    /// need not give it: nothing of Alice's makes red mana, whether she has
    /// no mana ability, a Plains, a creature that taps for green, or a Signet
    /// with nothing to pay its {1}. Nothing is tapped for it.
    #[test]
    fn a_cost_nobody_can_pay_is_declined() {
        let registry = registry();
        for sources in ["", ", Plains", ", Plains, Forest, Llanowar Elves", ", Boros Signet"] {
            let (game, stop) = phoenix(&registry, sources);
            assert_eq!(stop, Ok(()), "{sources}");
            assert!(game.state.objects.iter().all(|o| !o.status.tapped), "{sources}: something is tapped");
        }
    }

    /// A cost the player could pay is theirs to decide, so a scenario that
    /// says nothing stops there. The red mana may come from a land, a
    /// creature, an artifact to sacrifice, one of a land's two colors, or a
    /// Signet that the Plains pays for: the engine's mana abilities are
    /// tried, not the lands.
    #[test]
    fn a_cost_somebody_can_pay_is_still_asked() {
        let registry = registry();
        for sources in [", Mountain", ", Plains, Iron Myr", ", Lotus Petal",
                        ", Plains, Battlefield Forge", ", Plains, Boros Signet"] {
            let (game, stop) = phoenix(&registry, sources);
            assert_eq!(stop, Err(Prompt("OptionalCost asked of alice".into())), "{sources}");
            assert!(game.state.objects.iter().all(|o| !o.status.tapped), "{sources}: something is tapped");
        }
    }

    /// "You may sacrifice another creature or artifact" is one question and
    /// then a pick: Comet Crawler, a 2/3, gets +2/+0 for it. `sacrifice` answers
    /// both, an empty list says no, and what the pick does not offer is
    /// refused there. Without it the scenario has not said.
    #[test]
    fn what_to_sacrifice_says_yes_to_you_may_sacrifice() {
        let registry = registry();
        let crawler = |choices: &str, then: &str| played(&registry, &format!(
            "setup:\n  alice:\n    battlefield: [{{crawler: Comet Crawler}}, {{a: Bear Cub}}, {{b: Bear Cub}}]\n  \
             bob:\n    battlefield: [{{c: Bear Cub}}]\nsteps:\n  - attack: [crawler]\n  \
             - pass_until: stack_empty{choices}\n  - expect: {then}\n")).1;
        let alice = |answer: &str| format!("\n    choices: {{alice: {{{answer}}}}}");
        assert_eq!(crawler(&alice("sacrifice: [b]"),
            "{a: {zone: battlefield}, b: {zone: graveyard}, crawler: {power: 4}}"), Ok(()));
        assert_eq!(crawler(&alice("sacrifice: []"),
            "{a: {zone: battlefield}, b: {zone: battlefield}, crawler: {power: 2}}"), Ok(()));
        assert_eq!(crawler(&alice("sacrifice: [c]"), "{}"), Err(Fail("refused sacrifice [\"c\"]".into())));
        assert_eq!(crawler("", "{}"), Err(Prompt("YesNo asked of alice".into())));
    }

    /// The same for a cost that is not optional. Bob's Stab is countered by
    /// Cackling Prowler's ward {2} when one Swamp is left to him, and with
    /// two left he is asked.
    #[test]
    fn ward_nobody_can_pay_is_not_asked_about() {
        let registry = registry();
        let stab = |left: usize| played(&registry, &format!(
            "setup:\n  alice:\n    battlefield: [{{prowler: Cackling Prowler}}]\n  bob:\n    \
             battlefield: [{{first: Swamp}}, {{card: Swamp, count: {left}}}]\n    hand: [{{stab: Stab}}]\n\
             steps:\n  - pass: alice\n  - cast: {{card: stab, targets: [prowler], pay: [first]}}\n  \
             - pass_until: stack_empty\n  \
             - expect: {{stab: {{zone: graveyard}}, prowler: {{zone: battlefield, power: 4, toughness: 3}}}}\n")).1;
        assert_eq!(stab(1), Ok(()));
        assert_eq!(stab(2), Err(Prompt("PayOrDecline asked of bob".into())));
    }

    /// Past [`WAYS_TRIED`] nothing is known, and the scenario has to say.
    #[test]
    fn too_many_ways_to_try_are_not_guessed() {
        let registry = registry();
        assert_eq!(phoenix(&registry, ", {card: Plains, count: 12}").1, Ok(()));
        assert_eq!(phoenix(&registry, ", {card: Plains, count: 13}").1,
            Err(Prompt("OptionalCost asked of alice".into())));
    }

    const GOBLIN: &str = "{token: true, name: Goblin Token, controller: alice}";

    /// `bind_any` names one of several objects that fit, and the next one
    /// names another: the scenarios write `dog_1` and `dog_2` this way.
    #[test]
    fn bind_any_gives_each_label_a_token_of_its_own() {
        let registry = registry();
        let (game, stop) = after_dragon_fodder(&registry, &format!(
            "  - expect:\n      bind_any:\n        a: {GOBLIN}\n\
             \x20 - expect:\n      bind_any:\n        b: {GOBLIN}\n\
             \x20 - expect:\n      a: {{zone: battlefield, power: 1, token: true, name: Goblin Token}}\n\
             \x20     b: {{zone: battlefield, controller: alice, name: Goblin}}\n"));
        assert_eq!(stop, Ok(()));
        let (a, b) = (game.id("a").expect("a is bound"), game.id("b").expect("b is bound"));
        assert_ne!(a, b, "two labels, two tokens");
        assert!(game.state.objects.get(a).unwrap().is_token && game.state.objects.get(b).unwrap().is_token);
        assert!(game.unchecked.is_empty(), "{:?}", game.unchecked);
    }

    /// The label can be used in the expectation that binds it, whichever
    /// comes first in the file, and what it says of the object is checked.
    #[test]
    fn a_bound_label_is_read_in_the_same_expectation() {
        let registry = registry();
        let held = format!("  - expect:\n      a: {{power: 1, toughness: 1}}\n      bind_any:\n        a: {GOBLIN}\n");
        assert_eq!(after_dragon_fodder(&registry, &held).1, Ok(()));
        let broken = format!("  - expect:\n      a: {{power: 5}}\n      bind_any:\n        a: {GOBLIN}\n");
        let (_, stop) = after_dragon_fodder(&registry, &broken);
        assert!(matches!(&stop, Err(Fail(why)) if why.contains("a power")), "{stop:?}");
        let misnamed = format!("  - expect:\n      a: {{name: Elf Token}}\n      bind_any:\n        a: {GOBLIN}\n");
        let (_, stop) = after_dragon_fodder(&registry, &misnamed);
        assert!(matches!(&stop, Err(Fail(why)) if why.contains("a name")), "{stop:?}");
    }

    /// `bind` is for the one object that fits: two is a failure, none is a
    /// failure, and an object that has a label already is not taken.
    #[test]
    fn bind_wants_exactly_one_object_without_a_label() {
        let registry = registry();
        let two = format!("  - expect:\n      bind:\n        a: {GOBLIN}\n");
        let (_, stop) = after_dragon_fodder(&registry, &two);
        assert!(matches!(&stop, Err(Fail(why)) if why.contains("2 objects fit a")), "{stop:?}");
        let second = format!("  - expect:\n      bind_any:\n        a: {GOBLIN}\n\
            \x20 - expect:\n      bind:\n        b: {GOBLIN}\n");
        let (game, stop) = after_dragon_fodder(&registry, &second);
        assert_eq!(stop, Ok(()), "with one Goblin labeled, one is left to fit");
        assert_ne!(game.id("a"), game.id("b"));
        let none = "  - expect:\n      bind:\n        a: {token: true, name: Elf Warrior Token}\n";
        let (_, stop) = after_dragon_fodder(&registry, none);
        assert!(matches!(&stop, Err(Fail(why)) if why.contains("nothing fits a") && why.contains("Goblin")), "{stop:?}");
        // Three Mountains, one labeled in the setup, two tapped for the
        // spell: one untapped Mountain without a label is left.
        let land = "  - expect:\n      bind:\n        m: {name: Mountain, zone: battlefield, tapped: false}\n";
        let (game, stop) = after_dragon_fodder(&registry, land);
        assert_eq!(stop, Ok(()));
        assert_ne!(game.id("m"), game.id("m1"));
        let all = "  - expect:\n      bind:\n        m: {name: Mountain, zone: battlefield}\n";
        let (_, stop) = after_dragon_fodder(&registry, all);
        assert!(matches!(&stop, Err(Fail(why)) if why.contains("2 objects fit m")), "{stop:?}");
    }

    /// A name the suite gives only as a reference into card text is not
    /// read: the bind is made on the rest and reported as unchecked, and
    /// where the rest fits two objects the scenario cannot be run.
    #[test]
    fn a_name_the_suite_leaves_out_is_not_guessed() {
        let registry = registry();
        let local = "{token: true, name: LOCAL-card-0123456789abcdef01234567-0-5}";
        let (game, stop) = after_dragon_fodder(&registry, &format!("  - expect:\n      bind_any:\n        a: {local}\n"));
        assert_eq!(stop, Ok(()));
        assert!(game.unchecked.contains("bind.name"), "{:?}", game.unchecked);
        let (_, stop) = after_dragon_fodder(&registry, &format!("  - expect:\n      bind:\n        a: {local}\n"));
        assert_eq!(stop, Err(Unsupported("bind.name".into())));
    }

    /// One expectation of `label` after Dragon Fodder, with a Goblin bound
    /// as `a`: what stopped the scenario, and what was left unchecked.
    fn goblin_is(registry: &CardRegistry, label: &str, what: &str) -> (Result, BTreeSet<String>) {
        let (game, stop) = after_dragon_fodder(registry, &format!(
            "  - expect:\n      bind_any:\n        a: {GOBLIN}\n  - expect:\n      {label}: {what}\n"));
        (stop, game.unchecked)
    }

    /// A1.5iq: what an object is, by its types, supertypes, subtypes, colors
    /// and mana value. A list is all of them, so an empty one says the
    /// object has none.
    #[test]
    fn an_objects_types_colors_and_mana_value_are_read() {
        let registry = registry();
        for (label, what) in [
            ("a", "{types: [Creature], supertypes: [], subtypes: [Goblin], colors: [red], mana_value: 0}"),
            ("m1", "{types: [Land], supertypes: [Basic], subtypes: [Mountain], colors: [], mana_value: 0}"),
            ("fodder", "{zone: graveyard, types: [Sorcery], subtypes: [], colors: [red], mana_value: 2}"),
        ] {
            assert_eq!(goblin_is(&registry, label, what), (Ok(()), BTreeSet::new()), "{label}: {what}");
        }
        for (label, what, why) in [
            ("a", "{types: [Artifact, Creature]}", "a types is [Creature], not [Artifact, Creature]"),
            ("a", "{types: []}", "a types is [Creature], not []"),
            ("m1", "{supertypes: []}", "m1 supertypes is [Basic], not []"),
            ("m1", "{supertypes: [Basic, Snow]}", "m1 supertypes is [Basic], not [Basic, Snow]"),
            ("a", "{subtypes: [Goblin, Warrior]}", "a subtypes is [Goblin], not [Goblin, Warrior]"),
            ("a", "{subtypes: []}", "a subtypes is [Goblin], not []"),
            ("a", "{colors: []}", "a colors is [red], not []"),
            ("a", "{colors: [black, red]}", "a colors is [red], not [black, red]"),
            ("m1", "{colors: [red]}", "m1 colors is [], not [red]"),
            ("fodder", "{mana_value: 0}", "fodder mana_value is 2, not 0"),
        ] {
            let (stop, _) = goblin_is(&registry, label, what);
            assert!(matches!(&stop, Err(Fail(said)) if said.contains(why)), "{label}: {what}: {stop:?}");
        }
    }

    /// `includes` and `excludes` say something of an object's subtypes
    /// without listing them all.
    #[test]
    fn some_subtypes_are_asked_for_without_the_rest() {
        let registry = registry();
        for what in ["{includes: [Goblin]}", "{excludes: [Warrior]}", "{includes: [Goblin], excludes: [Warrior, Elf]}"] {
            assert_eq!(goblin_is(&registry, "a", &format!("{{subtypes: {what}}}")), (Ok(()), BTreeSet::new()), "{what}");
        }
        for (what, why) in [
            ("{includes: [Goblin, Warrior]}", "a subtypes is [Goblin], without Warrior"),
            ("{excludes: [Goblin]}", "a subtypes is [Goblin], Goblin among them"),
            ("{includes: [Goblin], excludes: [Goblin]}", "Goblin among them"),
        ] {
            let (stop, _) = goblin_is(&registry, "a", &format!("{{subtypes: {what}}}"));
            assert!(matches!(&stop, Err(Fail(said)) if said.contains(why)), "{what}: {stop:?}");
        }
    }

    /// What this crate has no reading of is left unchecked, not passed: a
    /// word it does not know and a shape it does not know. An object that
    /// is every creature type (CR 702.73a) has the creature types and no
    /// other subtype it does not list (A1.5ir).
    #[test]
    fn a_type_this_crate_cannot_read_is_left_unchecked() {
        let registry = registry();
        let left = |key: &str| (Ok(()), BTreeSet::from([format!("object.{key}")]));
        assert_eq!(goblin_is(&registry, "a", "{types: [Dungeon]}"), left("types"));
        assert_eq!(goblin_is(&registry, "a", "{colors: red}"), left("colors"));
        assert_eq!(goblin_is(&registry, "a", "{subtypes: {only: [Goblin]}}"), left("subtypes"));

        let changeling = |what: &str| {
            let (game, stop) = played(&registry, &format!(
                "setup:\n  alice:\n    battlefield: [{{w: Woodland Changeling}}]\n  bob: {{}}\n\
                 steps:\n  - expect:\n      w: {{subtypes: {what}}}\n"));
            (stop, game.unchecked)
        };
        for held in ["{includes: [Shapeshifter]}", "{includes: [Shapeshifter, Elf, Time Lord]}",
            "{excludes: [Forest, Equipment]}", "{includes: [Goblin], excludes: [Aura]}"]
        {
            assert_eq!(changeling(held), (Ok(()), BTreeSet::new()), "{held}");
        }
        for (broken, why) in [
            ("{excludes: [Shapeshifter]}", "Shapeshifter among them"),
            ("{excludes: [Elf]}", "[Shapeshifter] and every creature type, Elf among them"),
            ("{includes: [Elf, Forest]}", "without Forest"),
            // A type only a card outside the rules prints is none of them.
            ("{includes: [Elf, Donkey]}", "without Donkey"),
            ("[Shapeshifter]", "and every creature type, not [Shapeshifter]"),
        ] {
            let (stop, _) = changeling(broken);
            assert!(matches!(&stop, Err(Fail(said)) if said.contains(why)), "{broken}: {stop:?}");
        }
    }

    /// A1.5ir: an Aura whose text has no "in addition" sets what it names.
    /// One card of each kind the sweep touched: a color and a creature type
    /// (Frogify), a color alone (Sinister Strength), no color (Noggle the
    /// Mind), and a land made a creature, which keeps its land type (Wind
    /// Zendikon, on a land that already had a color and a creature type).
    /// Then the cards whose text sets card types or land types.
    #[test]
    fn an_aura_without_in_addition_sets_what_it_names() {
        let registry = registry();
        for (aura, land, host, is) in [
            ("Frogify", "Island", "Leonin Skyhunter", "{subtypes: [Frog], colors: [blue]}"),
            ("Sinister Strength", "Swamp", "Leonin Skyhunter", "{subtypes: [Cat, Knight], colors: [black]}"),
            ("Noggle the Mind", "Island", "Leonin Skyhunter", "{subtypes: [Noggle], colors: []}"),
            ("Wind Zendikon", "Island", "Dryad Arbor",
                "{types: [Land, Creature], subtypes: [Forest, Elemental], colors: [blue]}"),
            // A1.5iu: "is a Frog creature" sets the card types too, and the
            // land type goes with the land; "is an Island" sets the land
            // types and nothing else.
            ("Frogify", "Island", "Dryad Arbor", "{types: [Creature], subtypes: [Frog], colors: [blue]}"),
            ("Reprobation", "Plains", "Dryad Arbor", "{types: [Creature], subtypes: [Coward]}"),
            ("Darksteel Mutation", "Plains", "Dryad Arbor", "{types: [Artifact, Creature], subtypes: [Insect]}"),
            ("Song of the Dryads", "Forest", "Leonin Skyhunter",
                "{types: [Land], supertypes: [], subtypes: [Forest], colors: []}"),
            ("Spreading Seas", "Island", "Dryad Arbor",
                "{types: [Land, Creature], subtypes: [Island, Dryad], colors: [green]}"),
            ("Lush Growth", "Forest", "Island", "{types: [Land], subtypes: [Mountain, Forest, Plains]}"),
            ("Evil Presence", "Swamp", "Dryad Arbor", "{subtypes: [Swamp, Dryad]}"),
        ] {
            let (game, stop) = played(&registry, &format!(
                "setup:\n  alice:\n    hand: [{{aura: {aura}}}]\n    battlefield: [{{card: {land}, count: 3}}]\n\
                 \x20 bob:\n    battlefield: [{{host: {host}}}]\n\
                 steps:\n  - cast: {{card: aura, targets: [host]}}\n  - pass_until: stack_empty\n\
                 \x20 - expect:\n      aura: {{zone: battlefield, attached_to: host}}\n      host: {is}\n"));
            assert_eq!(stop, Ok(()), "{aura}");
            assert!(game.unchecked.is_empty(), "{aura}: {:?}", game.unchecked);
        }
    }

    /// Inside one "target" the labels fit in any order (CR 601.2c, 115.3);
    /// from one "target" to the next they keep the card's.
    #[test]
    fn targets_of_one_clause_have_no_order() {
        let object = |i| TargetChoice::Object(i);
        let aims = |lengths: &[u32], chosen: &[ObjectId], labels: &[&[ObjectId]]| aims_at(
            &TargetSelection { targets: chosen.iter().map(|&i| object(i)).collect(), clause_lengths: lengths.to_vec() },
            &Some(labels.iter().map(|l| l.iter().map(|&i| object(i)).collect()).collect()));
        // "Two target creatures".
        assert!(aims(&[2], &[1, 2], &[&[1], &[2]]));
        assert!(aims(&[2], &[1, 2], &[&[2], &[1]]), "the other way round");
        assert!(!aims(&[2], &[1, 2], &[&[1], &[3]]));
        assert!(!aims(&[2], &[1, 2], &[&[1], &[1]]), "one label each, and 2 has none");
        assert!(!aims(&[2], &[1, 2], &[&[1]]), "one label too few");
        // "Target creature you control ... target creature you don't", with
        // and without the lengths written out.
        for lengths in [&[1, 1][..], &[]] {
            assert!(aims(lengths, &[1, 2], &[&[1], &[2]]));
            assert!(!aims(lengths, &[1, 2], &[&[2], &[1]]), "{lengths:?}: each target has its own words");
        }
        // One target, then up to two others.
        assert!(aims(&[1, 2], &[1, 2, 3], &[&[1], &[3], &[2]]));
        assert!(!aims(&[1, 2], &[1, 2, 3], &[&[2], &[1], &[3]]));
        // A label that stands for a spell and for its source takes the one
        // that leaves the other label a target.
        assert!(aims(&[2], &[1, 2], &[&[1, 2], &[1]]));
        // A scenario that leaves the targets open takes any.
        assert!(aims_at(&TargetSelection::new(), &None));
    }

    /// A description that binds a label is read with the same keys.
    #[test]
    fn a_bind_fits_by_type_and_color() {
        let registry = registry();
        let (game, stop) = after_dragon_fodder(&registry,
            "  - expect:\n      bind:\n        m: {types: [Land], subtypes: [Mountain], zone: battlefield, tapped: false}\n\
             \x20 - expect:\n      bind_any:\n        g: {types: [Creature], colors: [red], mana_value: 0}\n");
        assert_eq!(stop, Ok(()));
        assert!(game.unchecked.is_empty(), "{:?}", game.unchecked);
        assert_ne!(game.id("m"), game.id("m1"));
        assert!(game.state.objects.get(game.id("g").expect("g is bound")).unwrap().is_token);
        let (_, stop) = after_dragon_fodder(&registry, "  - expect:\n      bind_any:\n        g: {types: [Creature], colors: [green]}\n");
        assert!(matches!(&stop, Err(Fail(said)) if said.contains("nothing fits g")), "{stop:?}");
    }
}
