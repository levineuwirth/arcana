// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Three rules the engine lacked (roadmap A1.5jg): one search that finds
//! several cards (CR 701.23), permanents that untap during another player's
//! untap step (CR 502.3), and mana that lasts until end of combat. Played
//! through `legal_actions` and `step` with cards made for the purpose.
use arcana_cards::lea::{forest, grizzly_bears, island, mountain, plains, swamp};
use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{Effect, SearchFor, SearchTo};
use arcana_core::engine::step;
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ManaColor, PlayerId, PtValue, SupertypeSet, TypeLine};
use arcana_core::view::{library_shuffled_by_pending_choice, shown_by_pending_choice};
use arcana_core::zones::Zone;

fn basic_land() -> ObjectFilter {
    ObjectFilter::new()
        .with_types(TypeLine::LAND.into())
        .with_supertypes(SupertypeSet(SupertypeSet::BASIC))
}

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

fn sorcery(r: &mut CardRegistry, name: &str, effect: fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>) -> CardId {
    let name = r.interner_mut().intern(name);
    r.register(CardDefinition::new(name, Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    }).with_spell_ability(SpellAbilityDef {
        text: String::new(), target_requirements: Vec::new(), modal: None, effect,
    }))
}

/// Cast `card` from `p`'s hand and let it resolve to its first question.
fn cast(mut s: GameState, r: &CardRegistry, p: PlayerId, card: CardId) -> GameState {
    let id = put(&mut s, r, p, card, Zone::Hand(p));
    s = act(s, r, "cast", |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id));
    for _ in 0..2 {
        s = act(s, r, "pass", |a| matches!(a, Action::PassPriority));
    }
    s
}

/// The single cards the open pick offers.
fn offered(s: &GameState, r: &CardRegistry) -> Vec<ObjectId> {
    legal_actions(s, r).iter().filter_map(|a| match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. }
            if picked.len() == 1 => Some(picked[0]),
        _ => None,
    }).collect()
}

fn find(s: GameState, r: &CardRegistry, card: Option<ObjectId>) -> GameState {
    let want: Vec<ObjectId> = card.into_iter().collect();
    act(s, r, "that find", |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::PickCards { picked }, .. } if *picked == want))
}

fn searches_and_shuffles(s: &GameState) -> (usize, usize) {
    (
        s.event_log.iter().filter(|e| matches!(e, GameEvent::SearchedLibrary { .. })).count(),
        s.event_log.iter().filter(|e| matches!(e, GameEvent::LibraryShuffled { .. })).count(),
    )
}

fn count(s: &GameState, zone: Zone, p: PlayerId, card: CardId) -> usize {
    s.objects.objects_in_zone(zone).filter(|o| o.owner == p && o.card_id == card).count()
}

fn two_basics_tapped(_: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::SearchLibrary {
        player: e.controller,
        find: vec![SearchFor::up_to(2, basic_land(), SearchTo::Battlefield { tapped: true })],
        different_names: false,
    }]
}

fn one_each_way(_: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::SearchLibrary {
        player: e.controller,
        find: vec![SearchFor {
            filter: basic_land(),
            to: vec![SearchTo::Battlefield { tapped: true }, SearchTo::Hand { reveal: true }],
        }],
        different_names: false,
    }]
}

fn a_basic_and_a_creature(_: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::SearchLibrary {
        player: e.controller,
        find: vec![
            SearchFor::up_to(1, basic_land(), SearchTo::Hand { reveal: true }),
            SearchFor::up_to(1, ObjectFilter::creature(), SearchTo::Hand { reveal: true }),
        ],
        different_names: false,
    }]
}

fn three_different_lands(_: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::SearchLibrary {
        player: e.controller,
        find: vec![SearchFor::up_to(3, basic_land(), SearchTo::Graveyard)],
        different_names: true,
    }]
}

#[test]
fn one_search_finds_two_from_a_library_full_of_basics() {
    let mut r = CardRegistry::new();
    let spell = sorcery(&mut r, "Two Basics", two_basics_tapped);
    let (wood, bear) = (forest::register(&mut r), grizzly_bears::register(&mut r));
    let mut s = table(1, Phase::PreCombatMain, Step::Main);
    // 40 basics make 820 pairs: every card must still be offered.
    let woods: Vec<_> = (0..40).map(|_| put(&mut s, &r, 1, wood, Zone::Library(1))).collect();
    put(&mut s, &r, 1, bear, Zone::Library(1));
    let theirs = put(&mut s, &r, 0, wood, Zone::Library(0));
    s = cast(s, &r, 1, spell);
    assert_eq!(offered(&s, &r), woods);
    assert_eq!(library_shuffled_by_pending_choice(&s), Some(1));
    s = find(s, &r, Some(woods[7]));
    assert_eq!(count(&s, Zone::Battlefield, 1, wood), 0, "nothing moves until the search ends");
    assert!(!offered(&s, &r).contains(&woods[7]) && !offered(&s, &r).contains(&theirs));
    assert!(shown_by_pending_choice(&s, 1).contains(&woods[7]), "the first find is still known");
    assert!(shown_by_pending_choice(&s, 0).is_empty());
    s = find(s, &r, Some(woods[30]));
    assert!(s.pending_choice.is_none());
    let entered: Vec<_> = s.objects.objects_in_zone(Zone::Battlefield).collect();
    assert_eq!(entered.len(), 2);
    assert!(entered.iter().all(|o| o.is_tapped() && o.controller == 1));
    assert_eq!(searches_and_shuffles(&s), (1, 1));
}

#[test]
fn a_search_may_stop_early_or_find_nothing_and_still_shuffles() {
    let mut r = CardRegistry::new();
    let spell = sorcery(&mut r, "Two Basics", two_basics_tapped);
    let (wood, bear) = (forest::register(&mut r), grizzly_bears::register(&mut r));
    for (basics, take, want) in [(3, 1, 1), (3, 0, 0), (1, 1, 1), (0, 0, 0)] {
        let mut s = table(0, Phase::PreCombatMain, Step::Main);
        let woods: Vec<_> = (0..basics).map(|_| put(&mut s, &r, 0, wood, Zone::Library(0))).collect();
        put(&mut s, &r, 0, bear, Zone::Library(0));
        s = cast(s, &r, 0, spell);
        for w in woods.iter().take(take) { s = find(s, &r, Some(*w)); }
        if s.pending_choice.is_some() { s = find(s, &r, None); }
        assert!(s.pending_choice.is_none(), "{basics} basics, {take} taken");
        assert_eq!(count(&s, Zone::Battlefield, 0, wood), want);
        assert_eq!(searches_and_shuffles(&s), (1, 1), "{basics} basics, {take} taken");
    }
}

#[test]
fn the_finds_can_go_to_different_places_in_order() {
    let mut r = CardRegistry::new();
    let spell = sorcery(&mut r, "One Each Way", one_each_way);
    let (wood, sea) = (forest::register(&mut r), island::register(&mut r));
    for second in [true, false] {
        let mut s = table(1, Phase::PreCombatMain, Step::Main);
        let w = put(&mut s, &r, 1, wood, Zone::Library(1));
        let i = put(&mut s, &r, 1, sea, Zone::Library(1));
        s = cast(s, &r, 1, spell);
        s = find(s, &r, Some(i));
        s = find(s, &r, second.then_some(w));
        assert_eq!(count(&s, Zone::Battlefield, 1, sea), 1, "a lone find enters");
        assert_eq!(count(&s, Zone::Hand(1), 1, wood), usize::from(second));
        for h in s.objects.objects_in_zone(Zone::Hand(1)) {
            assert!(s.player(0).known_cards.contains(&h.id), "it was revealed");
        }
    }
}

#[test]
fn declining_one_kind_of_card_still_looks_for_the_next() {
    let mut r = CardRegistry::new();
    let spell = sorcery(&mut r, "A Basic and a Creature", a_basic_and_a_creature);
    let (wood, bear) = (forest::register(&mut r), grizzly_bears::register(&mut r));
    let mut s = table(0, Phase::PreCombatMain, Step::Main);
    put(&mut s, &r, 0, wood, Zone::Library(0));
    let b = put(&mut s, &r, 0, bear, Zone::Library(0));
    s = cast(s, &r, 0, spell);
    s = find(s, &r, None);
    assert_eq!(offered(&s, &r), [b]);
    s = find(s, &r, Some(b));
    assert_eq!((count(&s, Zone::Hand(0), 0, wood), count(&s, Zone::Hand(0), 0, bear)), (0, 1));
    assert_eq!(searches_and_shuffles(&s), (1, 1));
}

#[test]
fn different_names_leaves_out_the_other_copies() {
    let mut r = CardRegistry::new();
    let spell = sorcery(&mut r, "Three Lands", three_different_lands);
    let lands = [forest::register(&mut r), island::register(&mut r), plains::register(&mut r),
        swamp::register(&mut r), mountain::register(&mut r)];
    let mut s = table(1, Phase::PreCombatMain, Step::Main);
    let ids: Vec<_> = lands.iter().flat_map(|&l| [l, l])
        .map(|l| put(&mut s, &r, 1, l, Zone::Library(1))).collect();
    s = cast(s, &r, 1, spell);
    s = find(s, &r, Some(ids[0]));
    assert_eq!(offered(&s, &r), ids[2..], "no second Forest");
    s = find(s, &r, Some(ids[4]));
    s = find(s, &r, Some(ids[6]));
    assert!(s.pending_choice.is_none(), "three is the most");
    assert_eq!(s.objects.objects_in_zone(Zone::Graveyard(1)).count(), 4, "three lands and the spell");
}

/// A creature that untaps `filter` during each other player's untap step.
fn muse(r: &mut CardRegistry, name: &str, filter: ObjectFilter) -> CardId {
    let name = r.interner_mut().intern(name);
    r.register(CardDefinition::new(name, Characteristics {
        name,
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    }).with_static(vec![ContinuousEffect::untap_in_others_untap_step(
        NULL_OBJECT_ID, filter, Duration::WhileSourceOnBattlefield)]))
}

/// Pass priority until `who`'s upkeep.
fn to_upkeep_of(mut s: GameState, r: &CardRegistry, who: PlayerId) -> GameState {
    let turn = s.turn.turn_number;
    for _ in 0..60 {
        if s.turn.turn_number > turn && s.active_player() == who && s.turn.step == Step::Upkeep {
            return s;
        }
        s = act(s, r, "pass", |a| matches!(a, Action::PassPriority)
            || matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty()));
    }
    panic!("no upkeep of {who}");
}

fn tap(s: &mut GameState, id: ObjectId) { s.objects.get_mut(id).unwrap().status.tapped = true; }

fn tapped(s: &GameState, id: ObjectId) -> bool { s.objects.get(id).unwrap().is_tapped() }

#[test]
fn a_muse_untaps_its_controllers_permanents_in_the_others_untap_step() {
    let mut r = CardRegistry::new();
    let all = muse(&mut r, "Muse of All", ObjectFilter::new().controlled_by(ControllerConstraint::You));
    let own = muse(&mut r, "Muse of Itself", ObjectFilter::this_object());
    let wood = forest::register(&mut r);
    // `keeper` controls the Muse; the other player's turn comes next.
    for keeper in [0, 1] {
        let other = 1 - keeper;
        for whole in [true, false] {
            let mut s = table(keeper, Phase::Ending, Step::End);
            for p in [0, 1] { for _ in 0..9 { put(&mut s, &r, p, wood, Zone::Library(p)); } }
            let m = put(&mut s, &r, keeper, if whole { all } else { own }, Zone::Battlefield);
            let land = put(&mut s, &r, keeper, wood, Zone::Battlefield);
            let held = put(&mut s, &r, keeper, wood, Zone::Battlefield);
            // "Doesn't untap during its controller's untap step" says
            // nothing about this one.
            s.add_continuous_effect(ContinuousEffect::dont_untap(held, held, Duration::Permanent));
            for id in [m, land, held] { tap(&mut s, id); }
            s.objects.get_mut(m).unwrap().status.summoning_sick = true;
            s = to_upkeep_of(s, &r, other);
            assert_eq!([m, land, held].map(|id| tapped(&s, id)), [false, !whole, !whole]);
            assert!(s.objects.get(m).unwrap().status.summoning_sick,
                "its controller's turn has not begun");
            assert_eq!(s.stack_size(), 0, "it is no trigger");
        }
    }
}

#[test]
fn a_muse_untaps_permanents_in_the_order_they_came() {
    let mut r = CardRegistry::new();
    let all = muse(&mut r, "Muse of All", ObjectFilter::new().controlled_by(ControllerConstraint::You));
    let wood = forest::register(&mut r);
    let mut s = table(0, Phase::Ending, Step::End);
    for p in [0, 1] { for _ in 0..9 { put(&mut s, &r, p, wood, Zone::Library(p)); } }
    put(&mut s, &r, 0, all, Zone::Battlefield);
    let lands: Vec<_> = (0..40).map(|_| put(&mut s, &r, 0, wood, Zone::Battlefield)).collect();
    for &id in &lands { tap(&mut s, id); }
    s = to_upkeep_of(s, &r, 1);
    let untapped: Vec<_> = s.event_log.iter().filter_map(|e| match e {
        GameEvent::Untapped { object_id } => Some(*object_id),
        _ => None,
    }).collect();
    assert_eq!(untapped, lands);
}

#[test]
fn a_search_with_nothing_to_find_asks_nothing_and_shuffles() {
    let mut s = GameState::new(2, 1);
    Effect::SearchLibrary {
        player: 0,
        find: vec![SearchFor::up_to(2, basic_land(), SearchTo::Hand { reveal: true })],
        different_names: false,
    }.execute(&mut s);
    assert!(s.pending_choice.is_none());
    assert_eq!(searches_and_shuffles(&s), (1, 1));
}

#[test]
fn a_muse_that_has_left_untaps_nothing() {
    let mut r = CardRegistry::new();
    let all = muse(&mut r, "Muse of All", ObjectFilter::new().controlled_by(ControllerConstraint::You));
    let wood = forest::register(&mut r);
    let mut s = table(0, Phase::Ending, Step::End);
    for p in [0, 1] { for _ in 0..9 { put(&mut s, &r, p, wood, Zone::Library(p)); } }
    let m = put(&mut s, &r, 0, all, Zone::Battlefield);
    let land = put(&mut s, &r, 0, wood, Zone::Battlefield);
    tap(&mut s, land);
    s.move_object_to_zone(m, Zone::Exile, arcana_core::events::MoveCause::SpellResolution);
    s = to_upkeep_of(s, &r, 1);
    assert!(tapped(&s, land));
}

fn two_red_for_the_combat(_: &GameState, t: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: t.controller,
        mana: vec![ManaUnit::plain(ManaColor::Red, t.source).keep_until_end_of_combat(); 2],
    }]
}

#[test]
fn combat_mana_lasts_to_the_end_of_combat_step_and_no_further() {
    let mut r = CardRegistry::new();
    let name = r.interner_mut().intern("Bender");
    let bender = r.register(CardDefinition::new(name, Characteristics {
        name,
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    }).with_triggered_ability(TriggeredAbilityDef {
        id: 1,
        trigger_condition: TriggerCondition::SelfAttacks,
        intervening_if: None,
        effect: two_red_for_the_combat,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    }));
    let wood = forest::register(&mut r);
    for extra in [false, true] {
        let mut s = table(1, Phase::PreCombatMain, Step::Main);
        for p in [0, 1] { for _ in 0..9 { put(&mut s, &r, p, wood, Zone::Library(p)); } }
        let b = put(&mut s, &r, 1, bender, Zone::Battlefield);
        let mut seen = Vec::new();
        let mut attacked = false;
        for _ in 0..40 {
            if attacked && s.stack_size() == 0 && s.pending_choice.is_none() {
                let at = (s.turn.step, s.player(1).mana_pool.count_color(ManaColor::Red));
                if seen.last() != Some(&at) { seen.push(at); }
                if matches!(s.turn.step, Step::Main | Step::BeginCombat) { break; }
            }
            let legal = legal_actions(&s, &r);
            let attack = legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers }
                if attackers.iter().any(|x| x.attacker == b))).cloned();
            let next = match attack {
                Some(a) => {
                    attacked = true;
                    if extra { Effect::AdditionalCombatPhase.execute(&mut s); }
                    a
                }
                None => legal.iter().find(|a| matches!(a, Action::PassPriority)
                    || matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty()))
                    .unwrap_or_else(|| panic!("{legal:?}")).clone(),
            };
            s = step(s, next, &r).0;
        }
        let (last, during) = seen.split_last().unwrap();
        assert!(during.iter().any(|(at, _)| *at == Step::EndCombat), "{seen:?}");
        // The first look can be before the trigger is on the stack.
        assert!(during[1..].iter().all(|(_, n)| *n == 2), "{seen:?}");
        assert_eq!(last.1, 0, "{seen:?}");
        assert_eq!(last.0, if extra { Step::BeginCombat } else { Step::Main }, "{seen:?}");
    }
}
