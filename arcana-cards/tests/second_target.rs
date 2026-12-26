// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cards with more than one target, by what their text says of the second.
//!
//! "Target creature fights another target creature", "any other target" and "a
//! second target" can't have what an earlier target is, and neither can the
//! targets of one "two target creatures" (CR 601.2c). Two targets with no such
//! word may be the same object, and those cards are marked `same`.
//!
//! Every ability in `second_target.tsv` is offered on boards from empty to five
//! creatures. What the game offers must be exactly the choices the text allows,
//! which the test works out for itself from each clause's legal targets. With
//! too few to go round a spell can't be cast (CR 601.2c), an ability can't be
//! activated (CR 602.2b) and a trigger is removed (CR 603.3d). The list was
//! read from the printed text.

use std::collections::BTreeSet;

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::effects::Effect;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaCostComponent as Pip, ManaUnit};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement, TargetSelection};
use arcana_core::triggers::PendingTrigger;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor};
use arcana_core::zones::Zone;

const LIST: &str = include_str!("second_target.tsv");

/// A target, whichever way the choice writes it.
type Target = (Option<ObjectId>, Option<u8>);

fn target(t: &TargetChoice) -> Target { (t.object_id(), t.player_id()) }

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}

fn put(r: &CardRegistry, s: &mut GameState, player: u8, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(r, id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

/// Exactly the mana of `cost`, and 2 for each X. With more in the pool the game
/// would list every X and every way to pay.
fn pay_for(s: &mut GameState, cost: &ManaCost) {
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
        let mut unit = ManaUnit::plain(color, NULL_OBJECT_ID);
        unit.restrictions.is_snow = matches!(pip, Pip::Snow);
        for _ in 0..n { s.player_mut(0).mana_pool.add(unit.clone()); }
    }
}

/// A main phase with `n` creatures of everybody's.
fn board(r: &CardRegistry, n: usize) -> GameState {
    let mut s = GameState::new(2, 1);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    // Two of them artifacts, one a token, one a Merfolk.
    let creatures = [(0, "Grizzly Bears"), (1, "Ornithopter"), (0, "Ornithopter"), (1, "Merfolk of the Pearl Trident"), (1, "Grizzly Bears")];
    for &(player, name) in &creatures[..n] {
        let id = put(r, &mut s, player, Zone::Battlefield, name);
        s.objects.get_mut(id).unwrap().is_token = (player, name) == (1, "Grizzly Bears");
        put(r, &mut s, player, Zone::Graveyard(player), "Grizzly Bears");
    }
    s
}

/// The clauses of `ability`, and what it is offered on this board.
fn offers(r: &CardRegistry, mut s: GameState, name: &str, ability: &str)
    -> (Vec<TargetRequirement>, Vec<TargetSelection>, GameState, ObjectId)
{
    let def = r.get(r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"))).unwrap();
    let source = put(r, &mut s, 0, if ability == "spell" { Zone::Hand(0) } else { Zone::Battlefield }, name);
    if def.base_characteristics.types.is_planeswalker() {
        Effect::AddCounters { target: source, kind: CounterKind::Loyalty, count: 5 }.execute(&mut s);
    }
    if ability == "spell" {
        pay_for(&mut s, def.base_characteristics.mana_cost.as_ref().unwrap());
        let found = legal_actions(&s, r).into_iter().filter_map(|a| match a {
            Action::CastSpell { object_id, targets, .. } if object_id == source => Some(targets),
            _ => None,
        }).collect();
        return (def.spell_ability.as_ref().unwrap().target_requirements.clone(), found, s, source);
    }
    if let Some(place) = ability.strip_prefix("act") {
        let place: usize = place.parse().unwrap();
        pay_for(&mut s, &def.activated_abilities[place].cost.mana_cost);
        let found = legal_actions(&s, r).into_iter().filter_map(|a| match a {
            Action::ActivateAbility { source: x, ability_index, targets, .. } if (x, ability_index) == (source, place) => Some(targets),
            _ => None,
        }).collect();
        return (def.activated_abilities[place].target_requirements.clone(), found, s, source);
    }
    let trigger = def.triggered_abilities.iter().find(|a| ability == format!("trig{}", a.id)).unwrap();
    s.pending_trigger_queue.push_back(PendingTrigger {
        source, trigger_id: trigger.id, controller: 0, targets: Default::default(), effect_override: None,
        intervening_if: None, affected: None, trigger_event: GameEvent::EntersBattlefield { object_id: source, from_zone: Zone::Hand(0), was_cast: false },
    });
    let s = step(s, Action::PassPriority, r).0;
    let found: Vec<_> = legal_actions(&s, r).into_iter().filter_map(|a| match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } => Some(selection),
        _ => None,
    }).collect();
    let asked = matches!(s.pending_choice.as_ref().map(|c| &c.kind), Some(ChoiceKind::ChooseTargets { .. }));
    let removed = s.event_log.iter().any(|e| matches!(e, GameEvent::TriggerRemoved { source: x, .. } if *x == source));
    assert_eq!((asked, removed), (!found.is_empty(), found.is_empty()), "{name}: removed when it has no target, and only then");
    (trigger.target_requirements.clone(), found, s, source)
}

/// How many targets a clause may have: "1", "2", "up to 2".
fn sizes(clause: &str) -> std::ops::RangeInclusive<usize> {
    match clause.strip_prefix("up to ") {
        Some(n) => 0..=n.parse().unwrap(),
        None => { let n = clause.parse().unwrap(); n..=n }
    }
}

/// Every choice the text allows: for each clause a set of its legal targets,
/// none of them an earlier clause's unless `same`.
fn allowed(shape: &[&str], legal: &[BTreeSet<Target>], same: bool) -> BTreeSet<Vec<Vec<Target>>> {
    let mut all = BTreeSet::from([Vec::new()]);
    for (clause, legal) in shape.iter().zip(legal) {
        let mut sets = vec![Vec::new()];
        for &t in legal {
            let with: Vec<Vec<Target>> = sets.iter().filter(|x| x.len() < *sizes(clause).end())
                .map(|x| [&x[..], &[t]].concat()).collect();
            sets.extend(with);
        }
        sets.retain(|x| sizes(clause).contains(&x.len()));
        all = all.iter().flat_map(|before: &Vec<Vec<Target>>| sets.iter()
            .filter(|x| same || !x.iter().any(|t| before.concat().contains(t)))
            .map(|x| [&before[..], &[x.clone()]].concat())).collect();
    }
    all
}

#[test]
fn a_second_target_is_what_the_text_allows() {
    let r = registry();
    let (mut wrong, mut unavailable, mut twice) = (Vec::new(), BTreeSet::new(), BTreeSet::new());
    for line in LIST.lines() {
        let row: Vec<&str> = line.split('\t').collect();
        let (name, ability, same) = (row[0], row[1], row.get(3) == Some(&"same"));
        let shape: Vec<&str> = row[2].split(", ").collect();
        let mut most = 0;
        for n in 0..=5 {
            let (clauses, offers, s, source) = offers(&r, board(&r, n), name, ability);
            if clauses.len() != shape.len() {
                wrong.push(format!("{name}: {} clauses, not {}", clauses.len(), shape.len()));
                continue;
            }
            let legal: Vec<BTreeSet<Target>> = clauses.iter().map(|q| q.filter.enumerate_legal(&s, source, 0).iter()
                .filter(|t| q.matches_choice(t, &s, source, 0)).map(target).collect()).collect();
            let allowed = allowed(&shape, &legal, same);
            let offered: BTreeSet<Vec<Vec<Target>>> = offers.iter().map(|o| {
                let mut left = o.targets.iter().map(target);
                let lengths = if o.clause_lengths.is_empty() { vec![1; shape.len()] } else { o.clause_lengths.clone() };
                lengths.iter().map(|&k| { let mut x: Vec<_> = left.by_ref().take(k as usize).collect(); x.sort(); x }).collect()
            }).collect();
            if offered != allowed {
                wrong.push(format!("{name}, {n} creatures: {} offered, {} allowed", offered.len(), allowed.len()));
            }
            if allowed.is_empty() && legal.iter().all(|l| !l.is_empty()) { unavailable.insert(name); }
            if offered.iter().any(|x| { let all = x.concat(); (1..all.len()).any(|i| all[..i].contains(&all[i])) }) { twice.insert(name); }
            most = most.max(offered.iter().map(|x| x.concat().len()).max().unwrap_or(0));
        }
        let full: usize = shape.iter().map(|c| *sizes(c).end()).sum();
        if most != full { wrong.push(format!("{name}: at most {most} targets, not {full}")); }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
    // The boards did what they are for: most cards lacked a second target
    // somewhere, and every card marked `same` was offered one object twice.
    let same: BTreeSet<_> = LIST.lines().filter(|l| l.ends_with("\tsame")).map(|l| l.split('\t').next().unwrap()).collect();
    assert_eq!(twice, same);
    println!("{} abilities, {} of them unavailable for want of another target", LIST.lines().count(), unavailable.len());
    assert!(unavailable.len() > 30, "{unavailable:?}");
}

/// Screaming Nemesis: "it deals that much damage to any other target". Every
/// creature and player but itself, and a second Nemesis too.
#[test]
fn any_other_target_is_not_the_source() {
    let r = registry();
    let mut s = board(&r, 0);
    let [me, twin] = [0, 0].map(|p| put(&r, &mut s, p, Zone::Battlefield, "Screaming Nemesis"));
    Effect::DealDamage { source: twin, target: DamageTarget::Object(me), amount: 1 }.execute(&mut s);
    let s = step(s, Action::PassPriority, &r).0;
    let mut offered: Vec<_> = legal_actions(&s, &r).into_iter().filter_map(|a| match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } => Some(target(&selection.targets[0])),
        _ => None,
    }).collect();
    offered.sort();
    assert_eq!(offered, [(None, Some(0)), (None, Some(1)), (Some(twin), None)]);
}
