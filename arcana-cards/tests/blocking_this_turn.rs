// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Can't be blocked this turn" and "can't block this turn" (A1.5ly).
//!
//! `Effect::CantBeBlocked` and `Effect::ForbidBlocking` are old parts of the
//! engine. The cards in `blocking_this_turn.tsv` printed one of the two
//! sentences and either left it out, with a note that the engine had no such
//! effect, or wrote `Effect::ForbidAttacking` for "can't block". Each row says
//! what the card prints: which restriction (`cbb` can't be blocked, `cb` can't
//! block, `cab` can't attack or block) and on what (`target`, `self`, `theirs`
//! for the creatures of the other player, `all` creatures, `cowards`). The
//! three spells that installed a filtered effect are in it too: the effect
//! died with the spell and stopped nothing (A1.5lz). A third column names
//! each clause's target where the default won't do: `v` the other player's
//! creature, `m` my own, `-` none.
//!
//! The table test asks every ability of the card for its effects, carries out
//! the restrictions among them, and reads from the game who can't be blocked,
//! can't block and can't attack. It must be what the row says and nothing
//! more. The tests after it play some of the cards through a combat.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::Effect;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaCostComponent as Pip, ManaUnit};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationContext, CardRegistry};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetCount, TargetFilter, TargetRequirement, TargetSelection};
use arcana_core::triggers::PendingTrigger;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, ManaColor, PlayerId, PtValue, SubtypeSet};
use arcana_core::zones::Zone;

const LIST: &str = include_str!("blocking_this_turn.tsv");

fn reg() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

/// My main phase, with Grizzly Bears of mine and of the other player's.
fn board() -> (GameState, ObjectId, ObjectId) {
    let mut s = GameState::new(2, 1);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    let mine = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let victim = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    (s, mine, victim)
}

/// (can't be blocked, can't block, can't attack)
fn restricted(s: &GameState, id: ObjectId) -> (bool, bool, bool) {
    (s.cant_be_blocked(id), s.cant_block(id), s.cant_attack(id))
}

/// One target for each clause, or as many as a clause must have.
fn targets(clauses: &[TargetRequirement], named: Option<&str>, mine: ObjectId, victim: ObjectId) -> TargetSelection {
    let mut selection = TargetSelection::default();
    for (i, clause) in clauses.iter().enumerate() {
        let player = matches!(clause.filter, TargetFilter::Player | TargetFilter::PlayerIs(_));
        let choice = match named.and_then(|n| n.split(' ').nth(i)).unwrap_or(if player { "p" } else { "v" }) {
            "v" => Some(TargetChoice::Object(victim)),
            "m" => Some(TargetChoice::Object(mine)),
            "p" => Some(TargetChoice::Player(1)),
            "-" => None,
            other => panic!("no such target: {other}"),
        };
        let n = match (choice.is_some(), &clause.count) {
            (false, _) => 0,
            (true, TargetCount::Exactly(n)) => *n,
            (true, _) => 1,
        };
        selection.targets.extend(choice.iter().cycle().take(n as usize).cloned());
        selection.clause_lengths.push(n);
    }
    selection
}

/// The effects of `e` with every choice taken both ways.
fn leaves(e: &Effect, out: &mut Vec<Effect>) {
    let both = |a: &Effect, b: Option<&Effect>, out: &mut Vec<Effect>| {
        leaves(a, out);
        if let Some(b) = b { leaves(b, out); }
    };
    match e {
        Effect::Sequence(all) => all.iter().for_each(|e| leaves(e, out)),
        Effect::May { then, otherwise, .. } => both(then, otherwise.as_deref(), out),
        Effect::OptionalPayment { then, else_effect, .. } => both(then, else_effect.as_deref(), out),
        Effect::Conditional { then, otherwise, .. } => both(then, otherwise.as_deref(), out),
        e => out.push(e.clone()),
    }
}

/// Every ability of `name` is asked for its effects, and the restrictions
/// among them are carried out. Returns the game, the card, my creature and
/// the other player's.
fn after_every_ability(name: &str, named: Option<&str>, coward: bool) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let r = reg();
    let (mut s, mine, victim) = board();
    if coward { make_coward(&mut s, victim); }
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let def = r.get(card).unwrap();
    let source = put(&mut s, 0, Zone::Battlefield, name);
    let mut effects = Vec::new();
    let other = def.alternate_face.clone().and_then(|mut f| f.face_mut().spell_ability.take());
    for spell in def.spell_ability.iter().chain(other.iter()).filter(|a| a.modal.is_none()) {
        let entry = StackEntry::new_spell(source, 0, card, def.base_characteristics.clone(),
            targets(&spell.target_requirements, named, mine, victim), Vec::new(), Some(1));
        effects.extend((spell.effect)(&s, &entry, r));
    }
    for a in &def.triggered_abilities {
        let trigger = PendingTrigger {
            source, trigger_id: a.id, controller: 0,
            trigger_event: GameEvent::CreatureAttacks { attacker: source, defending: DefendingEntity::Player(1) },
            targets: targets(&a.target_requirements, named, mine, victim),
            effect_override: None, intervening_if: None, affected: None,
        };
        effects.extend((a.effect)(&s, &trigger, r));
    }
    for (i, a) in def.activated_abilities.iter().enumerate() {
        let ctx = ActivationContext {
            source, controller: 0, ability_index: i,
            targets: targets(&a.target_requirements, named, mine, victim),
            x_value: Some(1), card_id: card, sacrificed: Vec::new(), exiled: Vec::new(),
        };
        effects.extend((a.effect)(&s, &ctx, r));
    }
    let mut found = Vec::new();
    effects.iter().for_each(|e| leaves(e, &mut found));
    for e in found.iter().filter(|e| matches!(e, Effect::CantBeBlocked { .. } | Effect::ForbidBlocking { .. }
        | Effect::ForbidAttacking { .. } | Effect::InstallContinuousEffect { .. }))
    {
        e.execute(&mut s);
    }
    (s, source, mine, victim)
}

fn make_coward(s: &mut GameState, id: ObjectId) {
    let mut coward = SubtypeSet::default();
    coward.0.insert(reg().interner().lookup("Coward").expect("a card names Cowards"));
    Effect::InstallContinuousEffect {
        effect: ContinuousEffect::add_subtypes(id, id, coward, Duration::Permanent),
    }.execute(s);
}

#[test]
fn every_swept_card_restricts_what_its_text_names() {
    let mut wrong = Vec::new();
    for line in LIST.lines() {
        let row: Vec<&str> = line.split('\t').collect();
        let (name, kind, on, named) = (row[0], row[1], row[2], row.get(3).copied());
        let (s, source, mine, victim) = after_every_ability(name, named, on == "cowards");
        let printed = match kind {
            "cbb" => (true, false, false),
            "cb" => (false, true, false),
            "cab" => (false, true, true),
            other => panic!("{name}: no such restriction: {other}"),
        };
        let none = (false, false, false);
        let want = match on {
            "target" | "theirs" | "cowards" => [none, none, printed],
            "all" => [none, printed, printed],
            "self" => [printed, none, none],
            other => panic!("{name}: on what: {other}"),
        };
        if on == "cowards" {
            // With no Coward about, nothing is stopped.
            let (s, source, mine, victim) = after_every_ability(name, named, false);
            let free = [source, mine, victim].map(|id| restricted(&s, id));
            if free != [none; 3] { wrong.push(format!("{name}, no Cowards: {free:?}")); }
        }
        let got = [source, mine, victim].map(|id| restricted(&s, id));
        if got != want {
            wrong.push(format!("{name}{}: itself, mine, theirs {got:?}, printed {want:?}",
                named.map(|n| format!(" ({n})")).unwrap_or_default()));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
    assert_eq!(LIST.lines().count(), 86);
}

// ---------------------------------------------------------------------------
// Played through
// ---------------------------------------------------------------------------

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, reg());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}; legal {legal:?}", s.pending_choice.as_ref().map(|c| &c.kind)))
        .clone();
    step(s, action, reg()).0
}

/// Exactly the mana of `cost`, in my pool.
fn pay_for(s: &mut GameState, cost: &str) {
    for pip in &ManaCost::parse(cost).expect("a cost").components {
        let (color, n) = match pip {
            Pip::Generic(n) => (ManaColor::Colorless, *n),
            Pip::Colored(Color::Red) => (ManaColor::Red, 1),
            Pip::Colored(Color::Blue) => (ManaColor::Blue, 1),
            other => panic!("not paid for here: {other:?}"),
        };
        for _ in 0..n { s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
}

/// Players pass until the stack is empty or somebody is asked something.
fn resolve(mut s: GameState) -> GameState {
    for _ in 0..20 {
        if s.stack.is_empty() || s.pending_choice.is_some() { return s; }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("the stack never emptied: {:?}", s.stack);
}

fn aim(s: GameState, at: ObjectId) -> GameState {
    assert!(matches!(s.pending_choice.as_ref().map(|c| &c.kind), Some(ChoiceKind::ChooseTargets { .. })),
        "asked for a target: {:?}", s.pending_choice.as_ref().map(|c| &c.kind));
    act(s, "the target", |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::ChooseTargets { selection }, .. } if selection.targets == [TargetChoice::Object(at)]))
}

fn activate(s: GameState, source: ObjectId, at: &[ObjectId]) -> GameState {
    let at: Vec<TargetChoice> = at.iter().map(|id| TargetChoice::Object(*id)).collect();
    resolve(act(s, "the ability", |a| matches!(a, Action::ActivateAbility { source: x, targets, .. }
        if *x == source && targets.targets == at)))
}

fn cast(s: GameState, spell: ObjectId, at: &[TargetChoice]) -> GameState {
    resolve(act(s, "the spell", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && targets.targets == at)))
}

/// From my main phase: I attack with `attacker`.
fn attack(mut s: GameState, attacker: ObjectId) -> GameState {
    let want = vec![AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }];
    for _ in 0..20 {
        if legal_actions(&s, reg()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
            return act(s, "the attack", |a| matches!(a, Action::DeclareAttackers { attackers } if *attackers == want));
        }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to attack: {:?}", s.turn.step);
}

/// The blocks the defending player is offered, each as (blocker, attacker).
fn blocks(mut s: GameState) -> Vec<Vec<(ObjectId, ObjectId)>> {
    for _ in 0..20 {
        let offered: Vec<_> = legal_actions(&s, reg()).into_iter().filter_map(|a| match a {
            Action::DeclareBlockers { blockers } => Some(blockers.iter().map(|b| (b.blocker, b.blocking)).collect::<Vec<_>>()),
            _ => None,
        }).collect();
        if !offered.is_empty() { return offered; }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to block: {:?}", s.turn.step);
}

/// Goblin Tunneler: "{T}: Target creature with power 2 or less can't be
/// blocked this turn." The Bears attack and nothing may block them; without
/// the ability the other Bears may.
#[test]
fn goblin_tunneler_sends_a_creature_past_the_blockers() {
    for used in [false, true] {
        let (mut s, mine, victim) = board();
        let tunneler = put(&mut s, 0, Zone::Battlefield, "Goblin Tunneler");
        if used { s = activate(s, tunneler, &[mine]); }
        assert_eq!(s.cant_be_blocked(mine), used);
        let offered = blocks(attack(s, mine));
        assert_eq!(offered.contains(&vec![(victim, mine)]), !used, "{offered:?}");
        assert!(offered.contains(&Vec::new()));
    }
}

/// Sower of Chaos: "{2}{R}: Target creature can't block this turn." The file
/// forbade the attack instead.
#[test]
fn sower_of_chaos_stops_a_block_and_not_an_attack() {
    let (mut s, _, victim) = board();
    let sower = put(&mut s, 0, Zone::Battlefield, "Sower of Chaos");
    pay_for(&mut s, "{2}{R}");
    let s = activate(s, sower, &[victim]);
    assert_eq!(restricted(&s, victim), (false, true, false));
    assert_eq!(blocks(attack(s, sower)), [Vec::new()]);
}

/// Ahn-Crop Crasher: "You may exert this creature as it attacks. When you
/// do, target creature can't block this turn." Not exerted, nothing triggers.
#[test]
fn ahn_crop_crasher_exerted_stops_a_blocker() {
    for exerted in [false, true] {
        let (mut s, _, victim) = board();
        let crasher = put(&mut s, 0, Zone::Battlefield, "Ahn-Crop Crasher");
        s = attack(s, crasher);
        assert!(matches!(s.pending_choice.as_ref().map(|c| &c.kind), Some(ChoiceKind::Exert { .. })));
        s = act(s, "the exert answer", |a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::Exert { exert }, .. } if *exert == exerted));
        if exerted { s = resolve(aim(s, victim)); }
        assert!(s.stack.is_empty() && s.pending_choice.is_none());
        assert_eq!(s.cant_block(victim), exerted);
        // Menace: one blocker is never enough, so only the restriction shows.
        assert_eq!(s.objects.get(crasher).unwrap().is_exerted_by(0), exerted);
    }
}

/// Hammerhand: "When this Aura enters, target creature can't block this
/// turn. Enchanted creature gets +1/+1 and has haste." The Aura is put on my
/// creature and its trigger is aimed at theirs. The file has a second enters
/// trigger, for what the Aura grants, so I am asked which goes on the stack
/// first (CR 603.3b); either order ends the same.
#[test]
fn hammerhand_enchants_one_creature_and_stops_another() {
    let (mut s, mine, victim) = board();
    let aura = put(&mut s, 0, Zone::Hand(0), "Hammerhand");
    pay_for(&mut s, "{R}");
    let mut s = cast(s, aura, &[TargetChoice::Object(mine)]);
    for _ in 0..8 {
        s = match s.pending_choice.as_ref().map(|c| &c.kind) {
            Some(ChoiceKind::ChooseTargets { .. }) => aim(s, victim),
            Some(ChoiceKind::NextTrigger { .. }) => act(s, "the first trigger", |a| matches!(a,
                Action::SubmitResolutionChoice { response: ChoiceResponse::NextTrigger { pick: 0 }, .. })),
            Some(other) => panic!("asked {other:?}"),
            None if s.stack.is_empty() => break,
            None => resolve(act(s, "a pass", |a| a.is_pass())),
        };
    }
    assert_eq!(restricted(&s, victim), (false, true, false));
    assert_eq!(restricted(&s, mine), (false, false, false));
    let power = |id| s.compute_characteristics(id).unwrap().power;
    assert_eq!((power(mine), power(victim)), (Some(PtValue::Fixed(3)), Some(PtValue::Fixed(2))), "the Aura is on my creature");
}

/// The four sorceries for {3}{R} that stop a side from blocking, cast and
/// resolved, with the card in the graveyard by the time blockers are named.
/// Cosmotronic Wave and Hazardous Blast: "Creatures your opponents control
/// can't block this turn." Tectonic Rift and Fire of Orthanc destroy a land:
/// "Creatures without flying can't block this turn." What becomes of a
/// creature that arrives after the spell is in `effect_controller.rs`.
#[test]
fn a_resolved_spell_still_stops_the_blockers() {
    let mut wrong = Vec::new();
    for (name, everybody) in [("Cosmotronic Wave", false), ("Hazardous Blast", false),
        ("Tectonic Rift", true), ("Fire of Orthanc", true)]
    {
        let (mut s, mine, victim) = board();
        let land = put(&mut s, 1, Zone::Battlefield, "Forest");
        let spell = put(&mut s, 0, Zone::Hand(0), name);
        pay_for(&mut s, "{3}{R}");
        let at = if everybody { vec![TargetChoice::Object(land)] } else { Vec::new() };
        let s = cast(s, spell, &at);
        assert!(s.stack.is_empty() && s.pending_choice.is_none(), "{name}");
        let stopped = [victim, mine].map(|id| s.cant_block(id));
        let offered = blocks(attack(s, mine));
        if (stopped, &offered[..]) != ([true, everybody], &[Vec::new()][..]) {
            wrong.push(format!("{name}: theirs and mine can't block {stopped:?}, blocks offered {offered:?}"));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// Pyrophobia: "Pyrophobia deals 3 damage to target creature. Cowards can't
/// block this turn." The Coward can't block and the creature beside it can.
#[test]
fn pyrophobia_stops_the_cowards() {
    let (mut s, mine, victim) = board();
    let other = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    make_coward(&mut s, victim);
    let spell = put(&mut s, 0, Zone::Hand(0), "Pyrophobia");
    pay_for(&mut s, "{1}{R}");
    let s = cast(s, spell, &[TargetChoice::Object(mine)]);
    assert!(s.stack.is_empty() && s.pending_choice.is_none());
    assert_eq!([victim, other].map(|id| s.cant_block(id)), [true, false]);
}
