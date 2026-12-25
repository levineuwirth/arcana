// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Printed cards that search for several cards at once, untap in the other
//! players' untap steps, or add mana that lasts until end of combat.

use arcana_cards::{clb, ddj, fdn, lea, lrw, soc, tla, usg};
use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::engine::step;
use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::replacement::{
    CounterKindFilter, ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn table(active: PlayerId, phase: Phase, at: Step) -> GameState {
    let mut s = GameState::new(2, 20261224);
    s.turn.active_player = active;
    s.turn.phase = phase;
    s.turn.step = at;
    s.priority.give_to(active);
    s
}

fn put(s: &mut GameState, r: &CardRegistry, p: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = r.get(card).unwrap().base_characteristics.clone();
    s.objects.insert(GameObject::new(id, p, zone, card, chars));
    match zone {
        Zone::Battlefield => {
            s.after_enter_battlefield(id);
            s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        }
        Zone::Library(owner) => s.player_mut(owner).library_top_to_bottom.push(id),
        _ => {}
    }
    id
}

fn act(s: GameState, r: &CardRegistry, what: &str, pick: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, r);
    let action = legal.iter().find(|a| pick(a))
        .unwrap_or_else(|| panic!("no {what} at {:?}: {legal:?}", s.turn.step))
        .clone();
    step(s, action, r).0
}

/// Seat 1 casts the sorcery in its main phase; it resolves to its search.
fn search_with(r: &CardRegistry, card: CardId, library: &[CardId]) -> (GameState, Vec<ObjectId>) {
    let mut s = table(1, Phase::PreCombatMain, Step::Main);
    let ids = library.iter().map(|c| put(&mut s, r, 1, *c, Zone::Library(1))).collect();
    let spell = put(&mut s, r, 1, card, Zone::Hand(1));
    s.player_mut(1).mana_pool.add_mana(ManaColor::Green, 9, NULL_OBJECT_ID);
    s = act(s, r, "cast", |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell));
    for _ in 0..2 { s = act(s, r, "pass", |a| matches!(a, Action::PassPriority)); }
    (s, ids)
}

fn offered(s: &GameState, r: &CardRegistry) -> Vec<ObjectId> {
    let mut ids: Vec<ObjectId> = legal_actions(s, r).iter().filter_map(|a| match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. }
            if picked.len() == 1 => Some(picked[0]),
        _ => None,
    }).collect();
    ids.sort_unstable();
    ids
}

fn find(s: GameState, r: &CardRegistry, card: ObjectId) -> GameState {
    act(s, r, "that find", |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::PickCards { picked }, .. } if *picked == [card]))
}

/// How many of seat 1's `card`s are in `zone`, and how many of them are tapped.
fn count(s: &GameState, zone: Zone, card: CardId) -> (usize, usize) {
    let there: Vec<_> = s.objects.objects_in_zone(zone)
        .filter(|o| o.owner == 1 && o.card_id == card).collect();
    (there.len(), there.iter().filter(|o| o.is_tapped()).count())
}

fn shuffles(s: &GameState) -> usize {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::LibraryShuffled { .. })).count()
}

#[test]
fn cultivate_is_one_search_for_basics() {
    let mut r = CardRegistry::new();
    let cultivate = soc::cultivate::register(&mut r);
    let (wood, isle) = (lea::forest::register(&mut r), lea::island::register(&mut r));
    let gate = fdn::azorius_guildgate::register(&mut r);
    let (s, ids) = search_with(&r, cultivate, &[wood, gate, isle, wood]);
    assert_eq!(offered(&s, &r), [ids[0], ids[2], ids[3]], "a Guildgate is no basic land");
    let s = find(s, &r, ids[2]);
    assert_eq!(offered(&s, &r), [ids[0], ids[3]]);
    let s = find(s, &r, ids[0]);
    assert_eq!(count(&s, Zone::Battlefield, isle), (1, 1), "the first, tapped");
    assert_eq!(count(&s, Zone::Hand(1), wood).0, 1, "the other");
    assert_eq!(shuffles(&s), 1);
}

#[test]
fn circuitous_route_finds_basics_and_gates() {
    let mut r = CardRegistry::new();
    let route = fdn::circuitous_route::register(&mut r);
    let wood = lea::forest::register(&mut r);
    let gate = fdn::azorius_guildgate::register(&mut r);
    let other = clb::blighted_woodland::register(&mut r);
    let (s, ids) = search_with(&r, route, &[other, gate, wood, gate]);
    assert_eq!(offered(&s, &r), ids[1..], "a nonbasic land that is no Gate is left out");
    let s = find(s, &r, ids[1]);
    assert_eq!(offered(&s, &r), ids[2..]);
    let s = find(s, &r, ids[3]);
    assert_eq!(count(&s, Zone::Battlefield, gate), (2, 2), "two Gates are two cards");
    assert_eq!(shuffles(&s), 1);
}

/// CR 702.73a, 205.3: every creature type, and no land type or enchantment type.
#[test]
fn a_changeling_is_no_forest() {
    let mut r = CardRegistry::new();
    let bounty = usg::gaea_s_bounty::register(&mut r);
    let wood = lea::forest::register(&mut r);
    let changeling = lrw::woodland_changeling::register(&mut r);
    let (s, ids) = search_with(&r, bounty, &[changeling, wood]);
    assert_eq!(offered(&s, &r), [ids[1]]);
}

#[test]
fn drumbellower_untaps_its_controllers_creatures_and_not_their_lands() {
    let mut r = CardRegistry::new();
    let bat = soc::drumbellower::register(&mut r);
    let wood = lea::forest::register(&mut r);
    let mut s = table(1, Phase::Ending, Step::End);
    for p in [0, 1] { for _ in 0..9 { put(&mut s, &r, p, wood, Zone::Library(p)); } }
    let mine = put(&mut s, &r, 1, bat, Zone::Battlefield);
    let land = put(&mut s, &r, 1, wood, Zone::Battlefield);
    for id in [mine, land] { s.objects.get_mut(id).unwrap().status.tapped = true; }
    for _ in 0..20 {
        if s.active_player() == 0 && s.turn.step == Step::Upkeep { break; }
        s = act(s, &r, "pass", |a| matches!(a, Action::PassPriority));
    }
    assert_eq!((s.active_player(), s.turn.step), (0, Step::Upkeep));
    let tapped = |id| s.objects.get(id).unwrap().is_tapped();
    assert_eq!((tapped(mine), tapped(land)), (false, true));
}

#[test]
fn sun_warriors_firebending_pays_for_nothing_after_combat() {
    let mut r = CardRegistry::new();
    let warriors = tla::sun_warriors::register(&mut r);
    let wood = lea::forest::register(&mut r);
    let mut s = table(1, Phase::PreCombatMain, Step::Main);
    for p in [0, 1] { for _ in 0..9 { put(&mut s, &r, p, wood, Zone::Library(p)); } }
    let it = put(&mut s, &r, 1, warriors, Zone::Battlefield);
    put(&mut s, &r, 1, warriors, Zone::Battlefield);
    let mut red_at = Vec::new();
    for _ in 0..40 {
        if s.turn.phase == Phase::PostCombatMain { break; }
        let legal = legal_actions(&s, &r);
        let next = legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers }
                if attackers.len() == 1 && attackers[0].attacker == it))
            .or_else(|| legal.iter().find(|a| matches!(a, Action::PassPriority)
                || matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty())))
            .unwrap_or_else(|| panic!("{legal:?}")).clone();
        s = step(s, next, &r).0;
        red_at.push((s.turn.step, s.player(1).mana_pool.count_color(ManaColor::Red)));
    }
    assert!(red_at.contains(&(Step::CombatDamageRegular, 2)), "X is two creatures: {red_at:?}");
    assert_eq!((s.turn.phase, s.player(1).mana_pool.count_color(ManaColor::Red)),
        (Phase::PostCombatMain, 0));
}

/// "If {R} was spent to cast it."
#[test]
fn steamcore_weird_deals_damage_only_for_red() {
    let mut r = CardRegistry::new();
    let weird = ddj::steamcore_weird::register(&mut r);
    let swamp = lea::swamp::register(&mut r);
    // A Weird that dies as it enters is asked what was spent on it, too.
    for (paid, stack, dies) in [(ManaColor::Red, 1, false), (ManaColor::Green, 0, false),
        (ManaColor::Red, 1, true), (ManaColor::Green, 0, true)]
    {
        let mut s = table(1, Phase::PreCombatMain, Step::Main);
        if dies {
            let gloom = put(&mut s, &r, 0, swamp, Zone::Battlefield);
            s.add_continuous_effect(ContinuousEffect::filtered_pump(gloom,
                ObjectFilter::creature(), -3, -3, Duration::Permanent));
        }
        let id = put(&mut s, &r, 1, weird, Zone::Hand(1));
        s.player_mut(1).mana_pool.add_mana(ManaColor::Blue, 1, NULL_OBJECT_ID);
        s.player_mut(1).mana_pool.add_mana(paid, 3, NULL_OBJECT_ID);
        s = act(s, &r, "cast", |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id));
        for _ in 0..2 { s = act(s, &r, "pass", |a| matches!(a, Action::PassPriority)); }
        if stack == 1 {
            s = act(s, &r, "target", |a| matches!(a, Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection }, .. }
                if selection.targets == [TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(0))]));
            assert_eq!(s.stack_size(), 1);
            for _ in 0..2 { s = act(s, &r, "pass", |a| matches!(a, Action::PassPriority)); }
        }
        assert_eq!((s.stack_size(), s.player(0).life), (0, 20 - 2 * stack), "{paid:?}");
        assert_eq!(count(&s, Zone::Graveyard(1), weird).0, usize::from(dies));
    }
}

#[test]
fn ordeal_of_nylea_counts_the_counters_on_its_own_creature() {
    let mut r = CardRegistry::new();
    let ordeal = fdn::ordeal_of_nylea::register(&mut r);
    let bear = lea::grizzly_bears::register(&mut r);
    // How many it has already, whether it can get one, is the Aura gone?
    for (before, gets_one, gone) in [(1, true, false), (2, true, true), (2, false, false), (3, false, true)] {
        let mut s = table(1, Phase::PreCombatMain, Step::Main);
        let aura = put(&mut s, &r, 1, ordeal, Zone::Battlefield);
        let host = put(&mut s, &r, 1, bear, Zone::Battlefield);
        let another = put(&mut s, &r, 0, bear, Zone::Battlefield);
        Effect::Attach { equipment_or_aura: aura, target: host }.execute(&mut s);
        s.objects.get_mut(host).unwrap().add_counters(CounterKind::PlusOnePlusOne, before);
        if !gets_one {
            s.add_replacement_effect(ReplacementEffect {
                id: 0,
                source: host,
                condition: ReplacementCondition::WouldPlaceCounters {
                    object_filter: ObjectFilter::new().controlled_by(ControllerConstraint::You), kinds: CounterKindFilter::Any,
                },
                kind: ReplacementKind::MultiplyCounters(0),
                is_self_replacement: false,
                duration: ReplacementDuration::Permanent,
                state_gate: None,
            });
        }
        while s.stack_size() == 0 {
            let legal = legal_actions(&s, &r);
            let next = legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers }
                    if attackers.len() == 1 && attackers[0].attacker == host))
                .or_else(|| legal.iter().find(|a| matches!(a, Action::PassPriority)))
                .unwrap_or_else(|| panic!("{legal:?}")).clone();
            s = step(s, next, &r).0;
        }
        s = act(s, &r, "pass", |a| matches!(a, Action::PassPriority));
        // The last thing to happen is another creature's third counter.
        Effect::AddCounters { target: another, kind: CounterKind::PlusOnePlusOne, count: 3 }
            .execute(&mut s);
        s = act(s, &r, "pass", |a| matches!(a, Action::PassPriority));
        assert_eq!(s.objects.get(host).unwrap().count_counters(CounterKind::PlusOnePlusOne),
            before + u32::from(gets_one));
        assert_eq!(s.objects.get(aura).is_none(), gone, "{before} {gets_one}");
    }
}
