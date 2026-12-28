// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Another target", "other target" and "target ... other than this creature":
//! every ability in `another_target.tsv` is played twice, once with nothing
//! else to target and once beside a second copy of the same card. It never
//! offers the card itself. Alone, an ability that needs its target is removed
//! (CR 603.3d) or can't be activated (CR 602.2b), and "up to one" offers no
//! target. With the second copy, that copy can be chosen, which also shows that
//! the first game gave the ability its chance.
//!
//! The list was read from the printed text. An ability is named by its trigger
//! id or its place among the card's activated abilities.

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{CommodityToken, Effect};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::layers::Duration;
use arcana_core::legal_actions::{legal_actions, legal_attack_declaration};
use arcana_core::mana::{ManaCost, ManaCostComponent as Pip, ManaUnit};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationZone, CardDefinition, CardRegistry};
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetCount, TargetFilter, TargetRequirement, TargetSelection};
use arcana_core::triggers::{TriggerCondition as When, TriggerSelf};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

const LIST: &str = include_str!("another_target.tsv");

struct Game<'a> { r: &'a CardRegistry, s: GameState }

impl Game<'_> {
    fn put(&mut self, player: u8, zone: Zone, name: &str) -> ObjectId {
        let id = self.s.allocate_object_id();
        let card = self.r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
        self.s.objects.insert(instantiate_card_object(self.r, id, player, zone, card));
        self.s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        id
    }

    fn pay_for(&mut self, cost: &ManaCost) {
        for pip in &cost.components {
            let (color, n) = match pip {
                Pip::Generic(n) => (ManaColor::Colorless, *n),
                Pip::X | Pip::MonoHybrid(_) => (ManaColor::Colorless, 2),
                Pip::Colorless | Pip::Snow => (ManaColor::Colorless, 1),
                Pip::Colored(c) | Pip::Hybrid(c, _) | Pip::PhyrexianColored(c) | Pip::PhyrexianHybrid(c, _) =>
                    (match c {
                        Color::White => ManaColor::White, Color::Blue => ManaColor::Blue,
                        Color::Black => ManaColor::Black, Color::Red => ManaColor::Red,
                        Color::Green => ManaColor::Green,
                    }, 1),
            };
            for _ in 0..n { self.s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
        }
    }

    fn act(&mut self, a: Action) {
        let s = std::mem::replace(&mut self.s, GameState::new(2, 0));
        self.s = step(s, a, self.r).0;
    }

    /// Cast the card from hand, with exactly its mana.
    fn cast(&mut self, id: ObjectId) {
        let cost = self.s.objects.get(id).unwrap().characteristics.mana_cost.clone().unwrap_or_default();
        self.pay_for(&cost);
        let cast = legal_actions(&self.s, self.r).into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
            .expect("the card can be cast");
        self.act(cast);
    }

    /// The next step of a game in which nobody does anything, except that
    /// those of the `attackers` that can attack do, on player 0's turns.
    fn drift(&mut self, attackers: &[ObjectId]) {
        let legal = legal_actions(&self.s, self.r);
        if legal.iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
            let attackers = attackers.iter()
                .map(|&attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) })
                .filter(|a| legal_attack_declaration(&self.s, 0, std::slice::from_ref(a)).is_some())
                .collect();
            return self.act(Action::DeclareAttackers { attackers });
        }
        let pass = legal.iter().find(|a| matches!(a, Action::PassPriority | Action::DeclareBlockers { .. }));
        let next = pass.or(legal.first()).expect("the game goes on").clone();
        self.act(next);
    }

    /// What the ability of `source` is offered now, if it is choosing.
    fn asked(&self, source: ObjectId, trigger: u32) -> Option<Vec<TargetSelection>> {
        let Some(ChoiceKind::ChooseTargets { source: entry }) = self.s.pending_choice.as_ref().map(|c| &c.kind)
            else { return None };
        let e = self.s.find_stack_entry(*entry)?;
        if e.source != source || !matches!(e.kind, StackEntryKind::TriggeredAbility { trigger_id, .. } if trigger_id == trigger) { return None; }
        Some(legal_actions(&self.s, self.r).into_iter().filter_map(|a| match a {
            Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } => Some(selection),
            _ => None,
        }).collect())
    }
}

fn object(t: &TargetChoice) -> Option<ObjectId> {
    match t {
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Some(*id),
        _ => None,
    }
}

/// What the ability called `trig<id>` or `act<place>` targets.
fn clauses<'a>(def: &'a CardDefinition, ability: &str) -> &'a [TargetRequirement] {
    match ability.strip_prefix("act") {
        Some(place) => &def.activated_abilities[place.parse::<usize>().unwrap()].target_requirements,
        None => &def.triggered_abilities.iter().find(|a| ability == format!("trig{}", a.id)).unwrap().target_requirements,
    }
}

/// Play `name` until `ability` has had its chance, beside as many more copies
/// of the card as it needs targets if `beside`. Returns what it was offered, if
/// anything, the game and the copies.
fn play(r: &CardRegistry, name: &str, ability: &str, beside: bool) -> (Vec<TargetSelection>, GameState, Vec<ObjectId>) {
    let mut s = GameState::new(2, 1);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    let mut g = Game { r, s };
    for player in [0, 1] {
        for _ in 0..20 {
            let id = g.put(player, Zone::Library(player), "Forest");
            g.s.put_on_top_of_library(id, player);
        }
    }
    let card = r.card_id_by_name(name).unwrap();
    let def = r.get(card).unwrap();
    let trigger = ability.strip_prefix("trig").map(|n| n.parse::<u32>().unwrap());
    let activated = ability.strip_prefix("act").map(|n| n.parse::<usize>().unwrap());
    let clauses = clauses(def, ability);
    let when = trigger.map(|id| &def.triggered_abilities.iter().find(|a| a.id == id).unwrap().trigger_condition);
    let paid = activated.map(|i| &def.activated_abilities[i]);
    let back = trigger.map_or_else(|| paid.unwrap().face_gate, |id| def.trigger_face_gate(id)) == Some(1);

    // Where the card starts, and where another copy could be chosen.
    let enters = matches!(when, Some(When::SelfEntersBattlefield)) && !back;
    let from = match paid.map(|a| a.activation_zone) {
        Some(ActivationZone::Hand) => Zone::Hand(0),
        Some(ActivationZone::Graveyard) => Zone::Graveyard(0),
        _ if enters => Zone::Hand(0),
        _ if back && matches!(when, Some(When::SelfEntersBattlefield)) => Zone::Graveyard(0),
        _ => Zone::Battlefield,
    };
    let source = g.put(0, from, name);
    // Betor's other clause takes a card in a graveyard; the rest that do are "another".
    let zone = if name != "Betor, Ancestor's Voice" && clauses.iter().any(|q| matches!(q.filter, TargetFilter::Card { .. }))
        { Zone::Graveyard(0) } else { Zone::Battlefield };
    let most = clauses.iter().map(|q| if let TargetCount::Exactly(n) = q.count { n } else { 1 }).max().unwrap_or(1);
    let copies: Vec<_> = (0..if beside { most } else { 0 }).map(|_| g.put(0, zone, name)).collect();
    let on_table: Vec<_> = copies.iter().copied().chain([source])
        .filter(|&id| g.s.objects.get(id).unwrap().zone == Zone::Battlefield).collect();

    // What some abilities also need.
    match name {
        // "If you control another snow permanent": it can be chosen too.
        "Blizzard Strix" => { g.put(0, Zone::Battlefield, "Arctic Flats"); }
        // Descend 4.
        "Council of Echoes" => for _ in 0..4 { g.put(0, Zone::Graveyard(0), "Grizzly Bears"); },
        // It fights a creature an opponent controls.
        "Bloodrage Alpha" => { g.put(1, Zone::Battlefield, "Grizzly Bears"); }
        _ => {}
    }

    for &id in &on_table {
        if back { Effect::Transform { target: id }.execute(&mut g.s); }
        let types = g.s.objects.get(id).unwrap().characteristics.types;
        if matches!(when, Some(When::SelfAttacks)) && !types.is_creature() {
            Effect::AddType { target: id, types: TypeLine::CREATURE.into(), duration: Duration::EndOfTurn }.execute(&mut g.s);
        }
        if types.is_planeswalker() {
            Effect::AddCounters { target: id, kind: CounterKind::Loyalty, count: 10 }.execute(&mut g.s);
        } else if let Some((kind, _)) = paid.and_then(|a| a.cost.remove_self_counter) {
            Effect::AddCounters { target: id, kind, count: 1 }.execute(&mut g.s);
        }
    }
    // Under names of their own, which a copy effect can give, or the legend rule
    // would take all but one.
    for (&id, own) in copies.iter().zip(["Grizzly Bears", "Hill Giant"]) {
        g.s.objects.get_mut(id).unwrap().characteristics.name = r.interner().lookup(own).unwrap();
    }

    if let (Some(index), Some(a)) = (activated, paid) {
        g.pay_for(&a.cost.mana_cost);
        if a.cost.discard_other.is_some() { g.put(0, Zone::Hand(0), "Forest"); }
        if a.text.contains("Sacrifice an artifact:") {
            g.put(0, Zone::Battlefield, "Sol Ring");
        } else if a.cost.sacrifice_other.is_some() {
            let id = g.put(0, Zone::Battlefield, "Grizzly Bears");
            let saproling = r.interner().lookup("Saproling").expect("a creature type");
            g.s.objects.get_mut(id).unwrap().characteristics.subtypes.0.insert(saproling);
        }
        let offers = legal_actions(&g.s, r).into_iter().filter_map(|a| match a {
            Action::ActivateAbility { source: s, ability_index, targets, .. } if s == source && ability_index == index => Some(targets),
            _ => None,
        }).collect();
        return (offers, g.s, copies);
    }

    // Make the ability trigger.
    let (trigger, when) = (trigger.unwrap(), when.unwrap());
    let mut attackers = Vec::new();
    match when {
        When::SelfEntersBattlefield if back => Effect::ReturnFromGraveyardAs {
            target: source, controller: None, tapped: false, transformed: true, counters: Vec::new(), becomes: Vec::new(),
        }.execute(&mut g.s),
        When::SelfEntersBattlefield => g.cast(source),
        When::SelfAttacks | When::DamageDealt { combat_only: true, .. } => attackers = on_table.clone(),
        When::StepBegins { .. } | When::PhaseBegins { .. } => {}
        When::SelfDies | When::SelfLeavesBattlefield | When::ZoneChange { to: Zone::Graveyard(_), .. } =>
            Effect::SacrificePermanent { target: source }.execute(&mut g.s),
        // Landfall.
        When::ZoneChange { to: Zone::Battlefield, .. } => {
            let land = g.put(0, Zone::Hand(0), "Forest");
            g.act(Action::PlayLand { object_id: land, mdfc_back: false });
        }
        When::SelfBecomesTapped => Effect::Tap { target: source }.execute(&mut g.s),
        // Its file writes "is turned face up" as a transformation, which a card
        // with one face can't make, so the event is given.
        When::SelfTransforms { .. } if name == "Unyielding Gatekeeper" => g.s.emit(GameEvent::Transformed { object_id: source }),
        When::SelfTransforms { .. } => Effect::Transform { target: source }.execute(&mut g.s),
        When::DamageDealt { .. } =>
            Effect::DealDamage { source, target: DamageTarget::Player(1), amount: 1 }.execute(&mut g.s),
        When::CounterAdded { on: TriggerSelf::Source, kind, chapter } => {
            // Chapter N is reached with N counters at once.
            let count = chapter.unwrap_or(1);
            Effect::AddCounters { target: source, kind: kind.unwrap_or(CounterKind::PlusOnePlusOne), count }.execute(&mut g.s);
        }
        When::CounterAdded { .. } => {
            let saga = g.put(0, Zone::Battlefield, "History of Benalia");
            Effect::AddCounters { target: saga, kind: CounterKind::Lore, count: 1 }.execute(&mut g.s);
        }
        When::SpellCast { .. } => {
            let lesson = g.put(0, Zone::Hand(0), "Environmental Sciences");
            g.cast(lesson);
        }
        When::Sacrificed { filter } if filter.is_token == Some(false) => {
            let land = g.put(0, Zone::Battlefield, "Forest");
            Effect::SacrificePermanent { target: land }.execute(&mut g.s);
        }
        When::Sacrificed { .. } => {
            Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Clue, count: 1 }.execute(&mut g.s);
            let clue = g.s.objects_in_zone(Zone::Battlefield).map(|o| o.id).max().unwrap();
            Effect::SacrificePermanent { target: clue }.execute(&mut g.s);
        }
        other => panic!("{name} {ability}: nothing here makes {other:?} happen"),
    }
    // A permanent has a new id once it has entered.
    let source = if from == Zone::Battlefield { Some(source) } else { None };
    for _ in 0..60 {
        let own = source.or_else(|| g.s.objects_in_zone(Zone::Battlefield)
            .find(|o| o.card_id == card && !copies.contains(&o.id)).map(|o| o.id));
        if let Some(offers) = own.and_then(|id| g.asked(id, trigger)) { return (offers, g.s, copies); }
        assert!(!g.s.stack.iter().any(|e| Some(e.source) == own
            && matches!(e.kind, StackEntryKind::TriggeredAbility { trigger_id, .. } if trigger_id == trigger)),
            "{name} {ability}: on the stack without choosing");
        if g.s.is_game_over() { break; }
        g.drift(&attackers);
    }
    (Vec::new(), g.s, copies)
}

#[test]
fn another_target_is_never_the_card_itself() {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    let (mut wrong, mut removed, mut empty) = (Vec::new(), 0, 0);
    for line in LIST.lines() {
        let (name, ability) = line.split_once('\t').unwrap();
        let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
        // The same card in any zone, whatever id it has there.
        let same = |s: &GameState, t: &TargetChoice| object(t)
            .filter(|&id| s.objects.get(id).is_some_and(|o| o.card_id == card));

        let (offers, s, _) = play(&r, name, ability, false);
        if offers.iter().any(|o| o.targets.iter().any(|t| same(&s, t).is_some())) {
            wrong.push(format!("{name} {ability}: chooses itself"));
        }
        let needed = clauses(r.get(card).unwrap(), ability).iter().any(|q| !matches!(q.count, TargetCount::UpTo(_) | TargetCount::Any));
        match (needed, offers.is_empty()) {
            (true, true) => removed += 1,
            (true, false) if name != "Blizzard Strix" => wrong.push(format!("{name} {ability}: not removed: {offers:?}")),
            (false, true) => wrong.push(format!("{name} {ability}: never offered")),
            (false, false) => empty += 1,
            _ => {}
        }

        let (offers, s, copies) = play(&r, name, ability, true);
        let chosen: Vec<_> = offers.iter().flat_map(|o| &o.targets).filter_map(|t| same(&s, t)).collect();
        if chosen.iter().any(|id| !copies.contains(id)) { wrong.push(format!("{name} {ability}: chooses itself beside a copy")); }
        if !copies.iter().all(|id| chosen.contains(id)) { wrong.push(format!("{name} {ability}: can't choose the copy: {offers:?}")); }
    }
    println!("{} abilities: {removed} removed or not activated, {empty} offered no target", LIST.lines().count());
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}
