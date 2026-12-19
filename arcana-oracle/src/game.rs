//! Setting a scenario up and playing it through.
//!
//! Moves go through [`legal_actions`], as any other host's do: a move is
//! legal if the engine lists it. The three `pass_to_*` functions work around
//! engine defects so that the rest of a scenario can still be checked. Each
//! names the roadmap item it covers and goes when that item is repaired.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use arcana_core::actions::{
    Action, AdditionalCostPayment, CardDestination, CastModifier, ChoiceAction, ChoiceKind,
    ChoiceResponse, OptionalPaymentKind,
};
use arcana_core::combat::{CombatPhase, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::GameEvent;
use arcana_core::layers::Duration;
use arcana_core::legal_actions::{auto_tap_for, is_mana_activation, legal_actions};
use arcana_core::mana::ManaCost;
use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::replacement::ReplacementDuration;
use arcana_core::state::{GameResult, GameState};
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetSelection};
use arcana_core::triggers::{PendingTrigger, TriggerCondition};
use arcana_core::turn::{Phase, Step as TurnStep};
use arcana_core::types::{Color, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;
use serde_yaml_ng::{Mapping, Value};

use crate::answers::{Answers, PICKS};
use crate::expected::{NEVER_ASKED, NO_ABILITY};
use crate::scenario::{item_spec, Act, Play, Script, Step, PLAYERS};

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
enum Declaring { Attackers, Blockers, Order, Damage }

struct Game<'a> {
    state: GameState,
    registry: &'a CardRegistry,
    /// Every id each label has had, the current one last (CR 400.7).
    labels: HashMap<String, Vec<ObjectId>>,
    events_seen: usize,
    unchecked: BTreeSet<String>,
    /// The last action was taken in the first-strike damage step.
    in_first_strike: bool,
    answers: [Answers; 2],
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

/// Each target of `selection` is one of the choices its label stands for.
/// `None` when the scenario leaves the targets open.
fn aims_at(selection: &TargetSelection, wanted: &Option<Vec<Vec<TargetChoice>>>) -> bool {
    wanted.as_ref().is_none_or(|w| selection.targets.len() == w.len()
        && selection.targets.iter().zip(w).all(|(t, any)| any.contains(&plain(t))))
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

fn same_set(a: &[ObjectId], b: &[ObjectId]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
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
        state.turn.phase = if turn["step"].as_str() == Some("postcombat_main") {
            Phase::PostCombatMain
        } else {
            Phase::PreCombatMain
        };
        state.turn.step = TurnStep::Main;
        state.priority.give_to(active);
        let mut g = Game {
            state, registry, labels: HashMap::new(), events_seen: 0, unchecked: BTreeSet::new(),
            in_first_strike: false, answers: Default::default(),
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
        let placed: Vec<_> = g.state.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).collect();
        for id in placed { g.install_statics(id); }
        g.events_seen = g.state.event_log.len();
        Ok(g)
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
                affected: None,
            }, self.registry))
            .filter(|e| match e {
                Effect::InstallContinuousEffect { effect } => matches!(effect.duration,
                    Duration::WhileSourceOnBattlefield | Duration::WhileSourceShowsFace(_)
                        | Duration::WhileControllerTurn | Duration::WhileCondition(_)),
                Effect::InstallReplacementEffect { effect } =>
                    effect.duration == ReplacementDuration::WhileSourceOnBattlefield,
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
        let card = spec.as_str().or_else(|| spec["card"].as_str())
            .ok_or_else(|| Unsupported("setup.object".into()))?;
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
            let id = self.put(card, p, to)?;
            if let Some(l) = label { self.labels.insert(l.to_string(), vec![id]); }
            if to != Zone::Battlefield { continue; }
            self.state.after_enter_battlefield(id);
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
        self.in_first_strike = self.state.turn.step == TurnStep::CombatDamage;
        if std::env::var_os("PREME_ORACLE_TRACE").is_some() {
            let mut what = format!("{a:?}");
            what.truncate(200);
            let t = &self.state.turn;
            eprintln!("  T{} {:?}/{:?} priority={} stack={} :: {what}", t.turn_number, t.phase,
                t.step, self.state.priority_player(), self.state.stack.len());
        }
        let state = std::mem::replace(&mut self.state, GameState::new(1, 0));
        self.state = engine::step(state, a, self.registry).0;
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
        let Some(open) = self.state.pending_choice.clone() else { return self.discard_to_size() };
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
                let a = &mut self.answers[p];
                let Some(answer) = a.may().or_else(|| a.pay_cost()) else { return Ok(false) };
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
    /// the card it is paid with.
    fn pay_or_not(&mut self, p: usize, cost: Option<ManaCost>, by: Option<&str>) -> Result<bool> {
        fn pays(a: &Action) -> bool {
            matches!(a, Action::SubmitResolutionChoice {
                response: ChoiceResponse::PayOrDecline { pay: true }
                    | ChoiceResponse::OptionalCost { pay: true }, .. })
        }
        let plan = |g: &Self| g.tap_plan(p as PlayerId, cost.as_ref(), &pays);
        if self.answers[p].refused_pay_cost() == Some(true) && plan(self).is_some() {
            return Err(Fail("accepted a cost that can't be paid".into()));
        }
        let a = &mut self.answers[p];
        let named = by.and_then(|k| Some((k, a.labels(k)?)));
        let pay = match a.pay_cost().or_else(|| a.may()) {
            Some(pay) => pay,
            None => match named {
                Some((_, l)) if !l.is_empty() => true,
                Some((k, _)) => { a.use_labels(k, &[]); false }
                None => return Ok(false),
            },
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

    /// The `trigger_targets` entry for the ability at this place on the stack.
    fn trigger_entry(&self, p: usize, on_stack: ObjectId)
        -> Option<(usize, crate::answers::TriggerTargets)>
    {
        let source = self.state.find_stack_entry(on_stack)?.source;
        self.answers[p].trigger_targets().into_iter().enumerate()
            .find(|(_, t)| self.was(&t.trigger, source))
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
            Action::OrderBlockers { .. } => Declaring::Order,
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
            Some(Declaring::Order) => self.pass_the_blocker_order(),
            Some(Declaring::Damage) => self.assign_damage()?,
            None => self.act(Action::PassPriority),
        }
        self.settle()
    }

    /// A1.5cs: Arcana asks for an order the rules no longer have. Blockers
    /// that the scenario's division kills go first, which is the order that
    /// lets Arcana accept it when any does.
    fn pass_the_blocker_order(&mut self) {
        let wanted: Vec<_> = self.answers.iter().filter_map(Answers::damage).flatten().collect();
        let killed = |attacker: ObjectId, blocker: ObjectId| wanted.iter().any(|(source, to)|
            self.was(source, attacker) && to.iter().any(|(l, n)| self.was(l, blocker)
                && self.state.objects.get(blocker).is_some_and(|o| *n as i32
                    >= self.state.computed_toughness(blocker).unwrap_or(0) - o.damage_marked as i32)));
        let late = |a: &Action| match a {
            Action::OrderBlockers { orderings } => orderings.iter().map(|(attacker, order)| {
                let dead: Vec<_> = order.iter().map(|b| killed(*attacker, *b)).collect();
                dead.windows(2).filter(|w| !w[0] && w[1]).count()
            }).sum(),
            _ => usize::MAX,
        };
        let best = self.legal().into_iter().min_by_key(late).expect("an order is pending");
        self.act(best);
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
        let start = self.at();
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
                "combat_damage" => self.pass_to_dealt_damage(start),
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

    /// A1.5ct: Arcana deals combat damage on leaving the damage step, so the
    /// players who should have priority in it have it one step later.
    fn pass_to_dealt_damage(&self, start: (u32, Phase, TurnStep, PlayerId)) -> bool {
        match self.state.turn.step {
            TurnStep::CombatDamageRegular => self.in_first_strike
                && (start.1, start.2, start.3) != (self.at().1, self.at().2, self.at().3),
            step => step == TurnStep::EndCombat,
        }
    }

    /// A1.5ct: the active player gets priority in the declare blockers step
    /// before blocks, so passes until the engine asks for them. `false` if
    /// it is too late to block.
    fn pass_to_the_blocks(&mut self) -> Result<bool> {
        for _ in 0..30 {
            if self.declaring() == Some(Declaring::Blockers) { break; }
            let open = matches!(self.state.combat.as_ref().map(|c| c.phase),
                Some(CombatPhase::PreDeclareAttackers | CombatPhase::DeclareAttackers
                    | CombatPhase::PostDeclareAttackers | CombatPhase::DeclareBlockers));
            if !open { return Ok(false); }
            self.act(Action::PassPriority);
            self.settle()?;
        }
        Ok(true)
    }

    // --- Steps ---------------------------------------------------------------

    /// `false` if the engine refuses the move.
    fn step(&mut self, step: &Step) -> Result<bool> {
        self.answers = PLAYERS.map(|p| Answers::of(&step.choices, p));
        let done = self.take(&step.act)?;
        self.unchecked.extend(self.answers.iter().flat_map(Answers::left)
            .map(|k| format!("{NEVER_ASKED}{k}")));
        Ok(done)
    }

    fn take(&mut self, act: &Act) -> Result<bool> {
        if let Act::Expect(want) = act { self.expect(want)?; return Ok(true); }
        if let Act::PassUntil(goal) = act { self.pass_until(goal)?; return Ok(true); }
        if let Act::Illegal(inner) = act {
            let before = (self.state.clone(), self.labels.clone(), self.events_seen,
                self.in_first_strike);
            if self.take(inner)? { return Err(Fail(format!("accepted an illegal move: {inner:?}"))); }
            // An attack or a block is refused where it is declared, and the
            // scenario goes on from there.
            if !matches!(**inner, Act::Attack(_) | Act::Block(_)) {
                (self.state, self.labels, self.events_seen, self.in_first_strike) = before;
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
                let wanted = self.targets(&play.targets)?;
                let x = play.x;
                let card = self.state.objects.get(id)
                    .ok_or_else(|| Unsupported("a cast of nothing".into()))?;
                let cost = card.characteristics.mana_cost.clone();
                let chosen = self.choose_play(play, cost, &|a| matches!(a,
                    Action::CastSpell { object_id, targets, x_value, .. } if *object_id == id
                        && aims_at(targets, &wanted) && (x.is_none() || *x_value == x)))?;
                self.act_if(chosen)
            }
            Act::Activate(play) => {
                let id = self.id(&play.card)?;
                let wanted = self.targets(&play.targets)?;
                let o = self.state.objects.get(id)
                    .ok_or_else(|| Unsupported("an activation of nothing".into()))?;
                let abilities = o.intrinsic_activated_abilities.len() + self.registry.get(o.card_id)
                    .map_or(0, |d| d.activated_abilities.len());
                if abilities > 1 { return Err(Unsupported("which ability".into())); }
                let none = abilities == 0 && !o.characteristics.types.is_land();
                let chosen = self.choose_play(play, None, &|a| matches!(a,
                    Action::ActivateAbility { source, targets, .. }
                        if *source == id && aims_at(targets, &wanted)))?;
                // Refused, but perhaps only because the card file lacks it.
                if none && chosen.is_none() { self.unchecked.insert(NO_ABILITY.into()); }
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
        let (sacrifice, discard) = (named(self, "sacrifice"), named(self, "discard"));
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
        let Some(chosen) = found.into_iter().next() else { return Ok(None) };

        let paid = cost_cards(&chosen);
        for (k, paid, other) in [("sacrifice", paid.0, false), ("discard", paid.1, true)] {
            if paid.is_empty() { continue; }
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
        let Some(taps) = self.tap_plan(p, cost, is_it) else { return Ok(Vec::new()) };
        for a in taps {
            if is_it(&a) { break; }
            self.act(a);
        }
        Ok(self.legal().into_iter().filter(|a| is_it(a)).collect())
    }

    /// The taps for a play whose payment the scenario leaves open, from lands
    /// alone if they are enough (`docs/SCENARIOS.md`: "the adapter may use
    /// available lands"). The planner itself would as soon tap a creature that
    /// a later step needs.
    fn tap_plan(&self, p: PlayerId, cost: Option<&ManaCost>, is_it: &dyn Fn(&Action) -> bool)
        -> Option<Vec<Action>>
    {
        let mut lands_only = self.state.clone();
        let others: Vec<ObjectId> = self.state.objects.iter()
            .filter(|o| o.zone.is_battlefield() && !o.characteristics.types.is_land())
            .map(|o| o.id).collect();
        for id in others { lands_only.objects.tap(id); }
        auto_tap_for(&lands_only, self.registry, p, cost, is_it)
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
        for (k, w) in want {
            let k = k.as_str().unwrap_or("?");
            match k {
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
        let object = self.state.objects.get(id);
        for (k, w) in want {
            let k = k.as_str().unwrap_or_default();
            let mut no = |got: String| wrong.push(format!("{label} {k} is {got}, not {}", show(w)));
            match (k, object) {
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
                ("has" | "lacks", Some(_)) => for name in w.as_sequence().into_iter().flatten() {
                    match name.as_str().and_then(keyword) {
                        Some(kw) => if self.state.has_keyword(id, &kw) != (k == "has") {
                            wrong.push(format!("{label} {} {}", if k == "has" { "lacks" } else { "has" }, show(name)));
                        },
                        None => { self.unchecked.insert(format!("object.{k}")); }
                    }
                },
                _ => { self.unchecked.insert(format!("object.{k}")); }
            }
        }
    }
}

/// A value as it would be written on one line.
fn show(v: &Value) -> String {
    serde_yaml_ng::to_string(v).unwrap_or_default().trim().replace('\n', ", ")
}
