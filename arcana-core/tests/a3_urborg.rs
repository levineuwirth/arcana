// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A3, Urborg, Tomb of Yawgmoth: "Each land is a Swamp in addition to its
//! other land types." A layer 4 filtered subtype grant, and the mana
//! abilities a land has from basic land types it gains (CR 305.6), derived
//! from its computed land types after every printed, intrinsic and granted
//! ability.
use arcana_core::actions::Action;
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::Effect;
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::layers::Duration;
use arcana_core::legal_actions::{legal_actions, playable_cards};
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;

const URBORG: &str = "Urborg, Tomb of Yawgmoth";
const BASICS: [(&str, ManaColor); 5] = [
    ("Plains", ManaColor::White),
    ("Island", ManaColor::Blue),
    ("Swamp", ManaColor::Black),
    ("Mountain", ManaColor::Red),
    ("Forest", ManaColor::Green),
];
const COLORS: [ManaColor; 6] = [
    ManaColor::White, ManaColor::Blue, ManaColor::Black,
    ManaColor::Red, ManaColor::Green, ManaColor::Colorless,
];

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}

/// `p`'s precombat main phase, `p` with priority, nothing in any pool.
fn table(p: PlayerId) -> GameState {
    let mut s = GameState::new(2, 20261209);
    s.turn.active_player = p;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(p);
    s
}

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, zone, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    id
}

/// Put a card onto the battlefield through the zone mover, so the engine
/// installs its statics, then treat the entry as old news.
fn enter(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = add(s, r, p, name, Zone::Hand(p));
    let id = s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution)
        .expect("entered");
    s.trigger_event_cursor = s.event_log.len();
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

/// What each activated ability `id`'s controller may activate now adds, in
/// ability-index order: one entry per ability, the colors its activation
/// put in the pool.
fn produced(s: &GameState, r: &CardRegistry, id: ObjectId) -> Vec<(usize, Vec<ManaColor>)> {
    let p = s.objects.get(id).unwrap().controller;
    let mut s = s.clone();
    s.priority.give_to(p);
    let mut acts: Vec<(usize, Action)> = legal_actions(&s, r).into_iter().filter_map(|a| match &a {
        Action::ActivateAbility { source, ability_index, .. } if *source == id =>
            Some((*ability_index, a.clone())),
        _ => None,
    }).collect();
    acts.sort_by_key(|(i, _)| *i);
    acts.into_iter().map(|(i, act)| {
        let before: Vec<usize> = COLORS.iter().map(|&c| s.player(p).mana_pool.count_color(c)).collect();
        let (after, _) = step(s.clone(), act, r);
        let gained = COLORS.iter().zip(before).filter_map(|(&c, b)|
            (after.player(p).mana_pool.count_color(c) > b).then_some(c)).collect();
        (i, gained)
    }).collect()
}

fn is_swamp(s: &GameState, r: &CardRegistry, id: ObjectId) -> bool {
    let swamp = r.interner().lookup("Swamp").expect("Swamp is interned");
    s.compute_characteristics(id).is_some_and(|c| c.subtypes.contains(swamp))
}

#[test]
fn a_plains_taps_for_black_and_so_does_urborg() {
    let r = registry();
    let mut s = table(0);
    let plains = enter(&mut s, &r, 0, "Plains");
    assert_eq!(produced(&s, &r, plains), vec![(0, vec![ManaColor::White])],
        "a Plains alone taps for {{W}}");
    let urborg = enter(&mut s, &r, 0, URBORG);
    // The printed ability keeps index 0; the Swamp's follows it.
    assert_eq!(produced(&s, &r, plains),
        vec![(0, vec![ManaColor::White]), (1, vec![ManaColor::Black])]);
    assert_eq!(produced(&s, &r, urborg), vec![(0, vec![ManaColor::Black])],
        "Urborg prints no mana ability and is a Swamp itself");
}

#[test]
fn a_land_that_enters_later_taps_for_black() {
    let r = registry();
    let mut s = table(0);
    enter(&mut s, &r, 0, URBORG);
    let forest = enter(&mut s, &r, 0, "Forest");
    assert_eq!(produced(&s, &r, forest),
        vec![(0, vec![ManaColor::Green]), (1, vec![ManaColor::Black])]);
}

#[test]
fn every_land_is_a_swamp_the_opponents_too() {
    let r = registry();
    let mut s = table(0);
    enter(&mut s, &r, 0, URBORG);
    let theirs = enter(&mut s, &r, 1, "Island");
    assert!(is_swamp(&s, &r, theirs), "\"each land\" includes the opponent's");
    assert_eq!(produced(&s, &r, theirs),
        vec![(0, vec![ManaColor::Blue]), (1, vec![ManaColor::Black])]);
}

#[test]
fn a_swamp_keeps_one_black_ability() {
    let r = registry();
    let mut s = table(0);
    let swamp = enter(&mut s, &r, 0, "Swamp");
    enter(&mut s, &r, 0, URBORG);
    assert!(is_swamp(&s, &r, swamp));
    assert_eq!(produced(&s, &r, swamp), vec![(0, vec![ManaColor::Black])],
        "no second {{T}}: Add {{B}} from a type it already prints");
}

/// A1.5iu: a Forest whose land types are set to Island (Spreading Seas,
/// "Enchanted land is an Island") is an Island and no Forest (CR 305.7),
/// and taps for {U} by its new type. The same rule takes the ability the
/// card prints, and the engine does not: index 0 still adds {G}.
#[test]
fn a_forest_made_an_island_is_no_forest_and_taps_for_blue() {
    use arcana_core::layers::ContinuousEffect;
    use arcana_core::types::SubtypeSet;
    let r = registry();
    let mut s = table(0);
    let forest = enter(&mut s, &r, 0, "Forest");
    let mut island = SubtypeSet::default();
    island.0.insert(r.interner().lookup("Island").expect("a land type is interned"));
    s.add_continuous_effect(ContinuousEffect::set_land_types(forest, forest, island, Duration::EndOfTurn));
    let now = s.compute_characteristics(forest).expect("on the battlefield");
    let names: Vec<&str> = now.subtypes.iter().map(|t| r.interner().resolve(t).unwrap()).collect();
    assert_eq!(names, ["Island"]);
    assert!(now.types.is_land() && now.supertypes.has(arcana_core::types::SupertypeSet::BASIC),
        "its card type and supertype stay");
    assert_eq!(produced(&s, &r, forest),
        vec![(0, vec![ManaColor::Green]), (1, vec![ManaColor::Blue])],
        "{{U}} by the type it has; the printed {{G}} is not yet taken");
    s.expire_end_of_turn_effects();
    assert_eq!(produced(&s, &r, forest), vec![(0, vec![ManaColor::Green])]);
}

#[test]
fn a_plains_card_in_the_library_is_not_a_swamp() {
    let r = registry();
    let mut s = table(0);
    enter(&mut s, &r, 0, URBORG);
    let in_library = add(&mut s, &r, 0, "Plains", Zone::Library(0));
    let in_hand = add(&mut s, &r, 0, "Plains", Zone::Hand(0));
    assert!(!is_swamp(&s, &r, in_library));
    assert!(!is_swamp(&s, &r, in_hand));
}

#[test]
fn a_land_stops_being_a_swamp_after_urborg_leaves() {
    let r = registry();
    let mut s = table(0);
    let plains = enter(&mut s, &r, 0, "Plains");
    let urborg = enter(&mut s, &r, 0, URBORG);
    assert!(is_swamp(&s, &r, plains));
    s.move_object_to_zone(urborg, Zone::Graveyard(0), MoveCause::AbilityResolution).expect("moved");
    assert!(!is_swamp(&s, &r, plains));
    assert_eq!(produced(&s, &r, plains), vec![(0, vec![ManaColor::White])]);
}

#[test]
fn a_land_that_loses_all_abilities_has_no_swamp_ability() {
    let r = registry();
    let mut s = table(0);
    let plains = enter(&mut s, &r, 0, "Plains");
    enter(&mut s, &r, 0, URBORG);
    Effect::LoseAllAbilities { target: plains, duration: Duration::EndOfTurn }.execute(&mut s);
    assert!(is_swamp(&s, &r, plains), "it keeps the type, which is layer 4");
    assert!(produced(&s, &r, plains).iter().all(|(_, c)| !c.contains(&ManaColor::Black)),
        "but not the ability the type gives, which layer 6 removes");
}

#[test]
fn swampwalk_works_against_a_plains() {
    let r = registry();
    let mut s = table(1);
    enter(&mut s, &r, 0, "Plains");
    let walker = enter(&mut s, &r, 1, "Blistergrub");
    let blocker = enter(&mut s, &r, 0, "Grizzly Bears");
    let blocks_offered = |s: &GameState| -> usize {
        let mut s = s.clone();
        s.begin_combat();
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: walker, defending: DefendingEntity::Player(0) }]);
        s.enter_declare_blockers();
        s.turn.phase = Phase::Combat;
        s.turn.step = Step::DeclareBlockers;
        s.priority.give_to(0);
        legal_actions(&s, &r).iter().filter(|a| matches!(a,
            Action::DeclareBlockers { blockers } if blockers.iter().any(|b| b.blocker == blocker)))
            .count()
    };
    assert_eq!(blocks_offered(&s), 1, "without Urborg the Bears may block");
    // Urborg on the attacker's side still makes the defender's Plains a Swamp.
    enter(&mut s, &r, 1, URBORG);
    assert_eq!(blocks_offered(&s), 0, "a Plains that is a Swamp lets swampwalk through");
}

#[test]
fn the_planner_pays_black_from_a_plains() {
    let r = registry();
    let mut s = table(0);
    enter(&mut s, &r, 0, "Plains");
    let akuba = add(&mut s, &r, 0, "Wicked Akuba", Zone::Hand(0));
    assert!(!playable_cards(&s, 0, &r).contains(&akuba), "{{B}}{{B}} from one Plains: no");
    enter(&mut s, &r, 0, URBORG);
    assert!(playable_cards(&s, 0, &r).contains(&akuba),
        "Urborg's {{B}} and the Plains' {{B}} pay {{B}}{{B}}");
}

/// The derived abilities leave out a land's printed basic land types on the
/// assumption that its card prints their mana abilities. Every registered
/// land with a printed basic land type must tap for that type's color.
#[test]
fn every_printed_basic_land_type_has_its_mana_ability() {
    let r = registry();
    let mut missing = Vec::new();
    let mut checked = 0;
    for (_, def) in r.iter() {
        let chars = def.initial_characteristics();
        if !chars.types.is_land() { continue; }
        let types: Vec<(&str, ManaColor)> = BASICS.iter().copied()
            .filter(|(n, _)| r.interner().lookup(n).is_some_and(|t| chars.subtypes.contains(t)))
            .collect();
        if types.is_empty() { continue; }
        let name = r.interner().resolve(chars.name).unwrap_or("?").to_string();
        let mut s = table(0);
        let id = enter(&mut s, &r, 0, &name);
        let colors: Vec<ManaColor> = produced(&s, &r, id).into_iter().flat_map(|(_, c)| c).collect();
        checked += 1;
        for (t, c) in types {
            if !colors.contains(&c) { missing.push(format!("{name}: {t}")); }
        }
    }
    assert!(checked > 20, "the audit reached only {checked} lands");
    assert!(missing.is_empty(), "printed land types without their mana ability: {missing:?}");
}
