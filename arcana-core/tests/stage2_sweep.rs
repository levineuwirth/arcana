// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Stage-2 card sweep: registered definitions through legal engine actions.
use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{CommodityToken, Effect};
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}
fn table(p: PlayerId) -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = p;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(p);
    s
}
fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = r
        .card_id_by_name(name)
        .unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(
        id,
        p,
        zone,
        card,
        r.get(card).unwrap().initial_characteristics().clone(),
    ));
    if let Zone::Library(p) = zone {
        s.player_mut(p).library_top_to_bottom.push(id);
    }
    id
}
fn fund(s: &mut GameState, p: PlayerId) {
    for c in [
        ManaColor::White,
        ManaColor::Blue,
        ManaColor::Black,
        ManaColor::Red,
        ManaColor::Green,
    ] {
        s.player_mut(p).mana_pool.add_mana(c, 8, 0);
    }
}
fn finish(mut s: GameState, r: &CardRegistry) -> GameState {
    for _ in 0..100 {
        if s.stack_is_empty() && s.pending_choice.is_none() && s.pending_trigger_queue.is_empty() {
            return s;
        }
        let acts = legal_actions(&s, r);
        let a = acts
            .iter()
            .find(|a| a.is_pass())
            .or_else(|| {
                acts.iter().find(|a| {
                    matches!(
                        a,
                        Action::SubmitResolutionChoice {
                            response: ChoiceResponse::YesNo { answer: false },
                            ..
                        }
                    )
                })
            })
            .or_else(|| acts.iter().find(|a| !matches!(a, Action::Concede)))
            .expect("decision")
            .clone();
        s = step(s, a, r).0;
    }
    panic!("resolution did not finish");
}
fn cast(s: GameState, r: &CardRegistry, id: ObjectId, targets: &[ObjectId]) -> GameState {
    let wanted: Vec<_> = targets.iter().map(|id| TargetChoice::Object(*id)).collect();
    let a = legal_actions(&s, r).into_iter().find(|a| matches!(a,
        Action::CastSpell { object_id, targets, .. } if *object_id == id && targets.targets == wanted)).expect("legal cast");
    finish(step(s, a, r).0, r)
}
fn activate(
    s: GameState,
    r: &CardRegistry,
    source: ObjectId,
    index: usize,
    targets: &[ObjectId],
) -> GameState {
    let wanted: Vec<_> = targets.iter().map(|id| TargetChoice::Object(*id)).collect();
    let a = legal_actions(&s, r)
        .into_iter()
        .find(|a| {
            matches!(a,
        Action::ActivateAbility { source: id, ability_index, targets, .. }
        if *id == source && *ability_index == index && targets.targets == wanted)
        })
        .expect("legal activation");
    finish(step(s, a, r).0, r)
}
fn permanent(s: &GameState, r: &CardRegistry, name: &str) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap();
    s.objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == card)
        .expect("permanent")
        .id
}
fn clues(s: &GameState, p: PlayerId) -> Vec<ObjectId> {
    s.objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == p && o.commodity == Some(CommodityToken::Clue))
        .map(|o| o.id)
        .collect()
}

#[test]
fn inspector_investigates_with_a_clue_that_can_be_cracked() {
    let r = registry();
    for p in [0, 1] {
        let mut s = table(p);
        fund(&mut s, p);
        add(&mut s, &r, p, "Forest", Zone::Library(p));
        let card = add(&mut s, &r, p, "Thraben Inspector", Zone::Hand(p));
        let s = cast(s, &r, card, &[]);
        assert_eq!(clues(&s, p).len(), 1);
        let clue = clues(&s, p)[0];
        let s = activate(s, &r, clue, 0, &[]);
        assert!(clues(&s, p).is_empty());
        assert_eq!(s.objects.count_in_zone(Zone::Hand(p)), 1);
    }
}

#[test]
fn jadelight_explores_twice_with_lands_and_with_a_kept_nonland() {
    let r = registry();
    for p in [0, 1] {
        for lands in [true, false] {
            let mut s = table(p);
            fund(&mut s, p);
            for _ in 0..2 {
                add(
                    &mut s,
                    &r,
                    p,
                    if lands { "Forest" } else { "Grizzly Bears" },
                    Zone::Library(p),
                );
            }
            let ranger = add(&mut s, &r, p, "Jadelight Ranger", Zone::Hand(p));
            let s = cast(s, &r, ranger, &[]);
            let ranger = permanent(&s, &r, "Jadelight Ranger");
            assert_eq!(
                s.objects
                    .get(ranger)
                    .unwrap()
                    .count_counters(CounterKind::PlusOnePlusOne),
                if lands { 0 } else { 2 }
            );
            assert_eq!(
                s.objects.count_in_zone(Zone::Hand(p)),
                if lands { 2 } else { 0 }
            );
            assert_eq!(
                s.player(p).library_top_to_bottom.len(),
                if lands { 0 } else { 2 }
            );
        }
    }
}

#[test]
fn declaration_exiles_same_name_creatures_and_investigates_only_for_nontokens() {
    let r = registry();
    for p in [0, 1] {
        let mut s = table(p);
        fund(&mut s, p);
        let foe = 1 - p;
        let first = add(&mut s, &r, foe, "Grizzly Bears", Zone::Battlefield);
        let second = add(&mut s, &r, foe, "Grizzly Bears", Zone::Battlefield);
        let token = add(&mut s, &r, foe, "Grizzly Bears", Zone::Battlefield);
        s.objects.get_mut(token).unwrap().is_token = true;
        let mine = add(&mut s, &r, p, "Grizzly Bears", Zone::Battlefield);
        let other = add(&mut s, &r, foe, "Llanowar Elves", Zone::Battlefield);
        let spell = add(&mut s, &r, p, "Declaration in Stone", Zone::Hand(p));
        let s = cast(s, &r, spell, &[first]);
        for id in [first, second, token] {
            assert!(s.objects.get(id).is_none());
        }
        assert!(s.objects.get(mine).is_some() && s.objects.get(other).is_some());
        assert_eq!(clues(&s, foe).len(), 2);
        assert!(clues(&s, p).is_empty());
    }
}

#[test]
fn oko_makes_food_a_three_three_creature_that_outlives_oko() {
    let r = registry();
    let mut s = table(0);
    let oko = add(&mut s, &r, 0, "Oko, Thief of Crowns", Zone::Battlefield);
    s.objects
        .get_mut(oko)
        .unwrap()
        .add_counters(CounterKind::Loyalty, 4);
    Effect::CreateCommodityToken {
        controller: 0,
        kind: CommodityToken::Food,
        count: 1,
    }
    .execute(&mut s);
    let food = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.commodity == Some(CommodityToken::Food))
        .unwrap()
        .id;
    let mut s = activate(s, &r, oko, 1, &[food]);
    assert!(s.is_creature_now(food));
    assert_eq!(
        (s.computed_power(food), s.computed_toughness(food)),
        (Some(3), Some(3))
    );
    // A1.5iu: "becomes a green Elk creature" sets what it is (CR 205.1a):
    // no artifact, no Food, an Elk.
    assert_eq!(what_it_is(&s, &r, food), (TypeLine::CREATURE, 0, vec!["Elk".to_string()]));
    s.move_object_to_zone(oko, Zone::Graveyard(0), MoveCause::SpellResolution);
    assert!(s.is_creature_now(food));
    assert_eq!(s.computed_power(food), Some(3));
    assert_eq!(what_it_is(&s, &r, food).0, TypeLine::CREATURE);
}

/// The card types, supertypes and subtypes `id` has now.
fn what_it_is(s: &GameState, r: &CardRegistry, id: ObjectId) -> (u16, u8, Vec<String>) {
    let c = s.compute_characteristics(id).expect("the object is in the arena");
    let mut names: Vec<String> = c.subtypes.iter()
        .map(|t| r.interner().resolve(t).unwrap_or("?").to_string()).collect();
    names.sort_unstable();
    (c.types.0, c.supertypes.0, names)
}

/// A1.5iu: Sarkhan's +1 makes him "a legendary 4/4 red Dragon creature"
/// until end of turn. He is no planeswalker meanwhile, so the planeswalker
/// type Sarkhan goes with the card type (CR 205.1a), and he is one again
/// when the turn ends.
#[test]
fn sarkhan_is_a_dragon_creature_and_no_planeswalker_until_end_of_turn() {
    let r = registry();
    let mut s = table(0);
    let sarkhan = add(&mut s, &r, 0, "Sarkhan, the Dragonspeaker", Zone::Battlefield);
    s.objects.get_mut(sarkhan).unwrap().add_counters(CounterKind::Loyalty, 4);
    let printed = what_it_is(&s, &r, sarkhan);
    assert_eq!(printed, (TypeLine::PLANESWALKER, SupertypeSet::LEGENDARY, vec!["Sarkhan".to_string()]));
    let mut s = activate(s, &r, sarkhan, 0, &[]);
    assert_eq!(what_it_is(&s, &r, sarkhan),
        (TypeLine::CREATURE, SupertypeSet::LEGENDARY, vec!["Dragon".to_string()]));
    assert_eq!((s.computed_power(sarkhan), s.computed_toughness(sarkhan)), (Some(4), Some(4)));
    assert_eq!(s.objects.get(sarkhan).unwrap().count_counters(CounterKind::Loyalty), 5);
    s.expire_end_of_turn_effects();
    assert_eq!(what_it_is(&s, &r, sarkhan), printed);
}

#[test]
fn tasigur_can_pay_five_generic_mana_with_delve() {
    let r = registry();
    let mut s = table(0);
    for _ in 0..5 {
        add(&mut s, &r, 0, "Forest", Zone::Graveyard(0));
    }
    s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 1, 0);
    let tasigur = add(&mut s, &r, 0, "Tasigur, the Golden Fang", Zone::Hand(0));
    let s = cast(s, &r, tasigur, &[]);
    assert_eq!(s.objects.count_in_zone(Zone::Exile), 5);
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 0);
    permanent(&s, &r, "Tasigur, the Golden Fang");
}

#[test]
fn kari_zevs_token_enters_tapped_and_attacking() {
    let r = registry();
    let mut s = table(0);
    let kari = add(&mut s, &r, 0, "Kari Zev, Skyship Raider", Zone::Battlefield);
    s.objects.get_mut(kari).unwrap().status.summoning_sick = false;
    s.turn.phase = Phase::Combat;
    s.turn.step = Step::DeclareAttackers;
    s.combat = Some(arcana_core::combat::CombatState {
        phase: arcana_core::combat::CombatPhase::DeclareAttackers,
        ..arcana_core::combat::CombatState::new()
    });
    let attack = legal_actions(&s, &r).into_iter().find(|a| matches!(a,
        Action::DeclareAttackers { attackers } if attackers.len() == 1 && attackers[0].attacker == kari)).expect("Kari can attack");
    let s = finish(step(s, attack, &r).0, &r);
    let token = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.is_token)
        .expect("Ragavan");
    assert!(token.is_tapped());
    assert_eq!(
        token.characteristics.name,
        r.interner().lookup("Ragavan").unwrap()
    );
    assert!(s
        .combat
        .as_ref()
        .unwrap()
        .attackers
        .iter()
        .any(|a| a.object_id == token.id && a.defending_player == 1));
}

#[test]
fn voice_triggers_only_for_opponents_spells_during_its_controllers_turn() {
    let r = registry();
    for own_turn in [true, false] {
        let mut s = table(if own_turn { 0 } else { 1 });
        fund(&mut s, 1);
        add(&mut s, &r, 0, "Voice of Resurgence", Zone::Battlefield);
        add(&mut s, &r, 1, "Forest", Zone::Library(1));
        let spell = add(&mut s, &r, 1, "Opt", Zone::Hand(1));
        s.priority.give_to(1);
        let s = cast(s, &r, spell, &[]);
        assert_eq!(
            s.objects
                .objects_in_zone(Zone::Battlefield)
                .filter(|o| o.is_token)
                .count(),
            usize::from(own_turn)
        );
    }
}

#[test]
fn lava_coil_exiles_instead_of_dying_and_prevents_the_dies_trigger() {
    let r = registry();
    let mut s = table(0);
    fund(&mut s, 0);
    let traveler = add(&mut s, &r, 1, "Doomed Traveler", Zone::Battlefield);
    let coil = add(&mut s, &r, 0, "Lava Coil", Zone::Hand(0));
    let s = cast(s, &r, coil, &[traveler]);
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(1)), 0);
    assert!(s
        .objects
        .objects_in_zone(Zone::Exile)
        .any(|o| o.card_id == r.card_id_by_name("Doomed Traveler").unwrap()));
    assert!(!s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .any(|o| o.is_token));
}

#[test]
fn tracker_counts_only_its_controllers_clue_sacrifices() {
    let r = registry();
    for p in [0, 1] {
        let mut s = table(p);
        fund(&mut s, p);
        let mine = add(&mut s, &r, p, "Tireless Tracker", Zone::Battlefield);
        let theirs = add(&mut s, &r, 1 - p, "Tireless Tracker", Zone::Battlefield);
        add(&mut s, &r, p, "Forest", Zone::Library(p));
        Effect::CreateCommodityToken {
            controller: p,
            kind: CommodityToken::Clue,
            count: 1,
        }
        .execute(&mut s);
        let clue = clues(&s, p)[0];
        let s = activate(s, &r, clue, 0, &[]);
        assert_eq!(
            s.objects
                .get(mine)
                .unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            1
        );
        assert_eq!(
            s.objects
                .get(theirs)
                .unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            0
        );
    }
}

#[test]
fn inferno_gives_each_opponent_an_emblem_that_survives_chandra() {
    let r = registry();
    let mut s = GameState::new(3, 0);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    let chandra = add(
        &mut s,
        &r,
        0,
        "Chandra, Awakened Inferno",
        Zone::Battlefield,
    );
    s.objects
        .get_mut(chandra)
        .unwrap()
        .add_counters(CounterKind::Loyalty, 6);
    for p in 0..3 {
        for _ in 0..3 {
            add(&mut s, &r, p, "Forest", Zone::Library(p));
        }
    }
    let mut s = activate(s, &r, chandra, 0, &[]);
    assert_eq!(s.objects.count_in_zone(Zone::Command), 2);
    s.move_object_to_zone(chandra, Zone::Graveyard(0), MoveCause::SpellResolution);
    for _ in 0..300 {
        if s.active_player() == 2 && s.turn.step == Step::Upkeep && s.stack_is_empty() {
            break;
        }
        let acts = legal_actions(&s, &r);
        let a = acts
            .iter()
            .find(|a| a.is_pass())
            .or_else(|| acts.iter().find(|a| !matches!(a, Action::Concede)))
            .unwrap()
            .clone();
        s = step(s, a, &r).0;
    }
    assert_eq!(s.life_totals(), vec![20, 19, 19]);
}

fn back_jace(s: &mut GameState, r: &CardRegistry, p: PlayerId) -> ObjectId {
    let jace = add(s, r, p, "Jace, Vryn's Prodigy", Zone::Battlefield);
    let card = s.objects.get(jace).unwrap().card_id;
    let arcana_core::registry::AlternateFace::Transform(back) =
        r.get(card).unwrap().alternate_face.as_ref().unwrap()
    else {
        panic!("transform card");
    };
    s.objects.get_mut(jace).unwrap().back_face_characteristics = Some(back.characteristics.clone());
    Effect::Transform { target: jace }.execute(s);
    jace
}

#[test]
fn jace_back_plus_one_lasts_through_opponents_turn_and_expires_on_ours() {
    let r = registry();
    for p in 0..2 {
        let mut s = table(p);
        for who in 0..2 {
            for _ in 0..3 {
                add(&mut s, &r, who, "Forest", Zone::Library(who));
            }
        }
        let jace = back_jace(&mut s, &r, p);
        let bear = add(&mut s, &r, 1 - p, "Grizzly Bears", Zone::Battlefield);
        let mut s = activate(s, &r, jace, 0, &[bear]);
        assert_eq!(s.computed_power(bear), Some(0));
        let mut saw_opponent = false;
        for _ in 0..200 {
            if s.active_player() != p {
                saw_opponent = true;
                assert_eq!(s.computed_power(bear), Some(0));
            }
            if saw_opponent && s.active_player() == p {
                break;
            }
            let acts = legal_actions(&s, &r);
            let a = acts
                .iter()
                .find(|a| a.is_pass())
                .or_else(|| acts.iter().find(|a| !matches!(a, Action::Concede)))
                .unwrap()
                .clone();
            s = step(s, a, &r).0;
        }
        assert!(saw_opponent);
        assert_eq!(s.computed_power(bear), Some(2));
    }
}

#[test]
fn jace_back_plus_one_allows_no_target_and_is_hidden_on_front() {
    let r = registry();
    let mut s = table(0);
    let front = add(&mut s, &r, 0, "Jace, Vryn's Prodigy", Zone::Battlefield);
    assert!(!legal_actions(&s, &r)
        .iter()
        .any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == front)));
    s.move_object_to_zone(front, Zone::Graveyard(0), MoveCause::SpellResolution);
    let back = back_jace(&mut s, &r, 0);
    let s = activate(s, &r, back, 0, &[]);
    assert_eq!(
        s.objects
            .get(back)
            .unwrap()
            .count_counters(CounterKind::Loyalty),
        6
    );
}

fn end_step(mut s: GameState, r: &CardRegistry, player: PlayerId, turn: u32) -> GameState {
    for _ in 0..250 {
        if s.active_player() == player
            && s.turn.turn_number >= turn
            && s.turn.step == Step::End
            && s.stack_is_empty()
            && s.pending_choice.is_none()
            && s.pending_trigger_queue.is_empty()
        {
            return s;
        }
        let acts = legal_actions(&s, r);
        let a = acts
            .iter()
            .find(|a| a.is_pass())
            .or_else(|| acts.iter().find(|a| !matches!(a, Action::Concede)))
            .expect("advance end step")
            .clone();
        s = step(s, a, r).0;
    }
    panic!("did not reach end step");
}

#[test]
fn curious_obsession_is_sacrificed_if_its_controller_did_not_attack() {
    let r = registry();
    for p in 0..2 {
        let mut s = table(p);
        fund(&mut s, p);
        let bear = add(&mut s, &r, p, "Grizzly Bears", Zone::Battlefield);
        let aura = add(&mut s, &r, p, "Curious Obsession", Zone::Hand(p));
        let s = cast(s, &r, aura, &[bear]);
        let aura = permanent(&s, &r, "Curious Obsession");
        let turn = s.turn.turn_number;
        let s = end_step(s, &r, p, turn);
        assert!(s.objects.get(aura).is_none());
        assert_eq!(s.objects.count_in_zone(Zone::Graveyard(p)), 1);
        assert_eq!(s.computed_power(bear), Some(2));
    }
}

#[test]
fn curious_obsession_remembers_a_departed_attacker_but_not_next_turn() {
    let r = registry();
    for p in 0..2 {
        let mut s = table(p);
        fund(&mut s, p);
        for who in 0..2 {
            for _ in 0..4 {
                add(&mut s, &r, who, "Forest", Zone::Library(who));
            }
        }
        let host = add(&mut s, &r, p, "Grizzly Bears", Zone::Battlefield);
        let attacker = add(&mut s, &r, p, "Grizzly Bears", Zone::Battlefield);
        let aura = add(&mut s, &r, p, "Curious Obsession", Zone::Hand(p));
        let mut s = cast(s, &r, aura, &[host]);
        let aura = permanent(&s, &r, "Curious Obsession");
        s.objects.get_mut(attacker).unwrap().status.summoning_sick = false;
        s.turn.phase = Phase::Combat;
        s.turn.step = Step::DeclareAttackers;
        s.combat = Some(arcana_core::combat::CombatState {
            phase: arcana_core::combat::CombatPhase::DeclareAttackers,
            ..arcana_core::combat::CombatState::new()
        });
        let attack=legal_actions(&s,&r).into_iter().find(|a|matches!(a,Action::DeclareAttackers{attackers} if attackers.len()==1 && attackers[0].attacker==attacker)).unwrap();
        s = step(s, attack, &r).0;
        Effect::ChangeControl {
            target: attacker,
            new_controller: 1 - p,
        }
        .execute(&mut s);
        s.move_object_to_zone(attacker, Zone::Graveyard(p), MoveCause::SpellResolution);
        let turn = s.turn.turn_number;
        let s = end_step(s, &r, p, turn);
        assert!(
            s.objects.get(aura).is_some(),
            "this turn's departed attacker still counts"
        );
        assert!(s.lki(attacker).is_none(), "the check cannot depend on LKI");
        let s = end_step(s, &r, p, turn + 1);
        assert!(
            s.objects.get(aura).is_none(),
            "last turn's attack must not count"
        );
    }
}

/// A1.5iw: an Urza-block sleeping enchantment "becomes a 2/2 Soldier
/// creature" when an opponent casts the right spell. Creature is then its
/// only card type and the named types its creature types (CR 205.1a), so
/// "if this permanent is an enchantment" lets it wake once: a second spell
/// puts nothing on the stack and adds no effect.
#[test]
fn a_sleeping_enchantment_wakes_as_a_creature_and_only_once() {
    let r = registry();
    // The enchantment, the opponent's spell that wakes it, its creature
    // types, its power and toughness.
    for (name, spell, kinds, pt) in [
        ("Opal Caryatid", "Walking Corpse", "Soldier", (2, 2)),
        ("Opal Archangel", "Walking Corpse", "Angel", (5, 5)),
        ("Opal Champion", "Walking Corpse", "Knight", (3, 3)),
        ("Opal Gargoyle", "Walking Corpse", "Gargoyle", (2, 2)),
        ("Opal Guardian", "Walking Corpse", "Gargoyle", (3, 4)),
        ("Opal Titan", "Walking Corpse", "Giant", (4, 4)),
        ("Hidden Spider", "Wind Drake", "Spider", (3, 5)),
        ("Hidden Ancients", "Intangible Virtue", "Treefolk", (5, 5)),
        ("Hidden Gibbons", "Opt", "Ape", (4, 4)),
        ("Hidden Guerrillas", "Ornithopter", "Soldier", (5, 3)),
        ("Veil of Birds", "Opt", "Bird", (1, 1)),
        ("Veiled Apparition", "Opt", "Illusion", (3, 3)),
    ] {
        let mut s = table(1);
        fund(&mut s, 1);
        let it = add(&mut s, &r, 0, name, Zone::Battlefield);
        for _ in 0..4 {
            add(&mut s, &r, 1, "Forest", Zone::Library(1));
        }
        assert_eq!(what_it_is(&s, &r, it), (TypeLine::ENCHANTMENT, 0, vec![]), "{name}");
        let first = add(&mut s, &r, 1, spell, Zone::Hand(1));
        let second = add(&mut s, &r, 1, spell, Zone::Hand(1));
        let s = cast(s, &r, first, &[]);
        let woken: Vec<String> = kinds.split(' ').map(str::to_string).collect();
        assert_eq!(what_it_is(&s, &r, it), (TypeLine::CREATURE, 0, woken.clone()), "{name}");
        assert_eq!(
            (s.computed_power(it), s.computed_toughness(it)),
            (Some(pt.0), Some(pt.1)),
            "{name}"
        );
        let from_it = |s: &GameState| s.continuous_effects.iter().filter(|e| e.source == it).count();
        let effects = from_it(&s);
        assert!(effects >= 3, "{name}: card types, creature types and size are three effects");
        let s = cast(s, &r, second, &[]);
        assert_eq!(from_it(&s), effects, "{name} wakes once");
        assert_eq!(what_it_is(&s, &r, it), (TypeLine::CREATURE, 0, woken), "{name}");
    }
}

/// A1.5iw: "target land becomes an Island" sets the land's land types
/// (CR 305.7): a Mountain is then that type and no Mountain, still a basic
/// land, for as long as the text says.
#[test]
fn a_land_made_another_basic_type_is_only_that_type_for_as_long_as_the_text_says() {
    let r = registry();
    // The creature, the ability's index, the type, and whether it ends with
    // the turn.
    for (name, index, kind, ends) in [
        ("Tidal Warrior", 0, "Island", true),
        ("Streambed Aquitects", 1, "Island", true),
        ("Kavu Recluse", 0, "Forest", true),
        ("Slimy Kavu", 0, "Swamp", true),
        ("Zombie Trailblazer", 0, "Swamp", true),
        ("Dreamwinder", 0, "Island", true),
        ("Floodchaser", 0, "Island", true),
        ("Deepwood Elder", 0, "Forest", true),
        ("Thelonite Monk", 0, "Forest", false),
        ("Gaea's Liege", 0, "Forest", false),
        ("Orcish Farmer", 0, "Swamp", false),
    ] {
        let mut s = table(0);
        fund(&mut s, 0);
        let it = add(&mut s, &r, 0, name, Zone::Battlefield);
        {
            let o = s.objects.get_mut(it).unwrap();
            o.status.summoning_sick = false;
            // Floodchaser's cost, and a body for Gaea's Liege with no Forest.
            o.add_counters(CounterKind::PlusOnePlusOne, 2);
        }
        // Dreamwinder's cost.
        add(&mut s, &r, 0, "Island", Zone::Battlefield);
        // Deepwood Elder's cost; its X is the one land.
        add(&mut s, &r, 0, "Opt", Zone::Hand(0));
        // Thelonite Monk's cost.
        let elf = add(&mut s, &r, 0, "Llanowar Elves", Zone::Battlefield);
        s.objects.get_mut(elf).unwrap().status.summoning_sick = false;
        let land = add(&mut s, &r, 1, "Mountain", Zone::Battlefield);
        let mountain = (TypeLine::LAND, SupertypeSet::BASIC, vec!["Mountain".to_string()]);
        let made = (TypeLine::LAND, SupertypeSet::BASIC, vec![kind.to_string()]);
        assert_eq!(what_it_is(&s, &r, land), mountain, "{name}");
        let mut s = activate(s, &r, it, index, &[land]);
        assert_eq!(what_it_is(&s, &r, land), made, "{name}");
        s.expire_end_of_turn_effects();
        assert_eq!(what_it_is(&s, &r, land), if ends { mountain.clone() } else { made.clone() }, "{name}");
        if name == "Gaea's Liege" {
            // "Until this creature leaves the battlefield."
            assert_eq!(s.objects.get(it).map(|o| o.zone), Some(Zone::Battlefield));
            s.move_object_to_zone(it, Zone::Graveyard(0), MoveCause::SpellResolution);
            assert_eq!(what_it_is(&s, &r, land), mountain, "{name}");
        } else if name == "Orcish Farmer" {
            // "Until its controller's next untap step": the land is
            // player 1's, so it lasts through player 0's next turn.
            s.expire_until_next_turn_effects(0);
            assert_eq!(what_it_is(&s, &r, land), made, "{name}");
            s.expire_until_next_turn_effects(1);
            assert_eq!(what_it_is(&s, &r, land), mountain, "{name}");
        } else if !ends {
            // Thelonite Monk's Forest has no end, whether the Monk was
            // its own sacrifice or leaves later.
            if s.objects.get(it).is_some_and(|o| o.zone == Zone::Battlefield) {
                s.move_object_to_zone(it, Zone::Graveyard(0), MoveCause::SpellResolution);
            }
            assert_eq!(what_it_is(&s, &r, land), made, "{name}");
        }
    }
}

/// A1.5iw: "When this creature dies, target land becomes a Swamp", with no
/// end: the Giant's one land and the Titan's two stay Swamps.
#[test]
fn a_cyclopean_dying_makes_its_target_lands_swamps_for_good() {
    let r = registry();
    for (name, lands) in [("Cyclopean Giant", 1), ("Cyclopean Titan", 2)] {
        let mut s = table(0);
        fund(&mut s, 0);
        let it = add(&mut s, &r, 0, name, Zone::Battlefield);
        let made: Vec<ObjectId> =
            (0..lands).map(|_| add(&mut s, &r, 1, "Mountain", Zone::Battlefield)).collect();
        let murder = add(&mut s, &r, 0, "Murder", Zone::Hand(0));
        let mut s = cast(s, &r, murder, &[it]);
        s.expire_end_of_turn_effects();
        for land in made {
            assert_eq!(
                what_it_is(&s, &r, land),
                (TypeLine::LAND, SupertypeSet::BASIC, vec!["Swamp".to_string()]),
                "{name}"
            );
        }
    }
}

/// A1.5iw: Sparkshaper Visionary's chosen planeswalkers "become 3/3 blue
/// Bird creatures … (They're no longer planeswalkers.)" until end of turn:
/// creature is the only card type and Bird the only subtype (CR 205.1a).
#[test]
fn sparkshaper_makes_a_planeswalker_a_bird_creature_and_no_planeswalker() {
    let r = registry();
    let mut s = table(0);
    add(&mut s, &r, 0, "Sparkshaper Visionary", Zone::Battlefield);
    let sarkhan = add(&mut s, &r, 0, "Sarkhan, the Dragonspeaker", Zone::Battlefield);
    s.objects.get_mut(sarkhan).unwrap().add_counters(CounterKind::Loyalty, 4);
    let printed = what_it_is(&s, &r, sarkhan);
    // Pass to the beginning of combat and name Sarkhan as the target.
    for _ in 0..12 {
        if s.turn.phase == Phase::Combat && s.stack_is_empty() && s.pending_choice.is_none() {
            break;
        }
        let acts = legal_actions(&s, &r);
        let a = acts
            .iter()
            .find(|a| {
                matches!(a, Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection }, ..
                } if selection.targets == [TargetChoice::Object(sarkhan)])
            })
            .or_else(|| acts.iter().find(|a| a.is_pass()))
            .expect("a pass or the target")
            .clone();
        s = step(s, a, &r).0;
    }
    assert_eq!(
        what_it_is(&s, &r, sarkhan),
        (TypeLine::CREATURE, SupertypeSet::LEGENDARY, vec!["Bird".to_string()])
    );
    assert_eq!((s.computed_power(sarkhan), s.computed_toughness(sarkhan)), (Some(3), Some(3)));
    s.expire_end_of_turn_effects();
    assert_eq!(what_it_is(&s, &r, sarkhan), printed);
}

fn effects_from(s: &GameState, it: ObjectId) -> usize {
    s.continuous_effects.iter().filter(|e| e.source == it).count()
}
fn upkeep(mut s: GameState, r: &CardRegistry, player: PlayerId, turn: u32) -> GameState {
    for _ in 0..250 {
        if s.active_player() == player
            && s.turn.turn_number >= turn
            && s.turn.step == Step::Upkeep
            && s.stack_is_empty()
            && s.pending_choice.is_none()
            && s.pending_trigger_queue.is_empty()
        {
            return s;
        }
        let acts = legal_actions(&s, r);
        let a = acts
            .iter()
            .find(|a| a.is_pass())
            .or_else(|| acts.iter().find(|a| !matches!(a, Action::Concede)))
            .expect("advance to the upkeep")
            .clone();
        s = step(s, a, r).0;
    }
    panic!("did not reach the upkeep");
}

/// A1.5iw: the sleeping enchantments whose trigger is not a spell cast.
/// Three of them stand in for a state trigger with a condition the engine
/// checks only as the trigger is put on the stack, so "if this permanent is
/// an enchantment" is checked again in the effect: Veiled Crocodile, with
/// two discards and so two triggers on the stack, wakes once.
#[test]
fn the_other_sleeping_enchantments_wake_once_too() {
    let r = registry();
    let woken = |s: &GameState, it: ObjectId, kinds: &[&str], pt: (i32, i32)| {
        let kinds: Vec<String> = kinds.iter().map(|k| k.to_string()).collect();
        assert_eq!(what_it_is(s, &r, it), (TypeLine::CREATURE, 0, kinds));
        assert_eq!((s.computed_power(it), s.computed_toughness(it)), (Some(pt.0), Some(pt.1)));
    };

    // Hidden Herd: an opponent plays a nonbasic land.
    let mut s = table(1);
    let herd = add(&mut s, &r, 0, "Hidden Herd", Zone::Battlefield);
    let wilds = add(&mut s, &r, 1, "Evolving Wilds", Zone::Hand(1));
    let play = legal_actions(&s, &r)
        .into_iter()
        .find(|a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == wilds))
        .expect("the land can be played");
    let s = finish(step(s, play, &r).0, &r);
    woken(&s, herd, &["Beast"], (3, 3));

    // Lurking Skirge: a creature is put into an opponent's graveyard.
    let mut s = table(0);
    fund(&mut s, 0);
    let skirge = add(&mut s, &r, 0, "Lurking Skirge", Zone::Battlefield);
    let corpse = add(&mut s, &r, 1, "Walking Corpse", Zone::Battlefield);
    let murder = add(&mut s, &r, 0, "Murder", Zone::Hand(0));
    let s = cast(s, &r, murder, &[corpse]);
    woken(&s, skirge, &["Imp", "Phyrexian"], (3, 2));

    // Veiled Crocodile: Mind Rot empties its caster's hand and makes the
    // opponent discard twice, so two triggers are on the stack together.
    let mut s = table(0);
    fund(&mut s, 0);
    let crocodile = add(&mut s, &r, 0, "Veiled Crocodile", Zone::Battlefield);
    add(&mut s, &r, 1, "Forest", Zone::Hand(1));
    add(&mut s, &r, 1, "Forest", Zone::Hand(1));
    let rot = add(&mut s, &r, 0, "Mind Rot", Zone::Hand(0));
    let a = legal_actions(&s, &r)
        .into_iter()
        .find(|a| {
            matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == rot && targets.targets == [TargetChoice::Player(1)])
        })
        .expect("legal cast");
    let s = finish(step(s, a, &r).0, &r);
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(1)), 2);
    woken(&s, crocodile, &["Crocodile"], (4, 4));
    assert_eq!(effects_from(&s, crocodile), 3, "card types, creature types and size, once");

    // Opal Avenger at its controller's upkeep with 10 life, and Lurking
    // Jackals at an upkeep with an opponent at 10: each once.
    for (name, kinds, pt, low) in
        [("Opal Avenger", "Soldier", (3, 5), 0), ("Lurking Jackals", "Jackal", (3, 2), 1)]
    {
        let mut s = table(0);
        let it = add(&mut s, &r, 0, name, Zone::Battlefield);
        for p in [0, 1] {
            for _ in 0..8 {
                add(&mut s, &r, p, "Forest", Zone::Library(p));
            }
        }
        s.player_mut(low).life = 10;
        let turn = s.turn.turn_number;
        let s = upkeep(s, &r, 0, turn + 1);
        woken(&s, it, &[kinds], pt);
        assert_eq!(effects_from(&s, it), 3, "{name}");
        let turn = s.turn.turn_number;
        let s = upkeep(s, &r, 0, turn + 1);
        woken(&s, it, &[kinds], pt);
        assert_eq!(effects_from(&s, it), 3, "{name} wakes once");
    }
}

/// A1.5ji: "as long as this creature has three or more +1/+1 counters on
/// it, it has flying and is a Knight in addition to its other types" is a
/// static that reads the counters on its own permanent: off one counter
/// short, on at the count, off again when a counter goes, and blind to
/// counters of another kind.
#[test]
fn a_counter_gated_static_is_on_at_its_count_and_off_below() {
    use arcana_core::effects::KeywordAbility as K;
    let r = registry();
    for (name, at, gained, becomes) in [
        ("Skyknight Squire", 3, vec![K::Flying], Some("Knight")),
        ("Pelt Collector", 3, vec![K::Trample], None),
        ("Angelic Cub", 3, vec![K::Flying], None),
        ("Voice of the Blessed", 4, vec![K::Flying, K::Vigilance], None),
        ("Voice of the Blessed", 10, vec![K::Indestructible], None),
        ("Primordial Hydra", 10, vec![K::Trample], None),
    ] {
        let mut s = table(0);
        let card = add(&mut s, &r, 0, name, Zone::Hand(0));
        let it = s
            .move_object_to_zone(card, Zone::Battlefield, MoveCause::SpellResolution)
            .expect("it enters");
        let printed = what_it_is(&s, &r, it).2;
        let on = |s: &GameState| {
            let kinds = what_it_is(s, &r, it).2;
            let typed = becomes.map(|kind| kinds.contains(&kind.to_string()));
            let keyed: Vec<bool> = gained.iter().map(|k| s.has_keyword(it, k)).collect();
            if let Some(typed) = typed {
                assert_eq!(kinds.len(), printed.len() + usize::from(typed), "{name}: in addition");
                assert!(keyed.iter().all(|k| *k == typed), "{name}: type and keyword together");
            } else {
                assert_eq!(kinds, printed, "{name}");
            }
            assert!(keyed.iter().all(|k| *k == keyed[0]), "{name}: all or none");
            keyed[0]
        };
        s.objects.get_mut(it).unwrap().add_counters(CounterKind::PlusOnePlusOne, at - 1);
        s.objects.get_mut(it).unwrap().add_counters(CounterKind::Charge, 20);
        assert!(!on(&s), "{name} with {} counters", at - 1);
        s.objects.get_mut(it).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
        assert!(on(&s), "{name} with {at} counters");
        s.objects.get_mut(it).unwrap().remove_counters(CounterKind::PlusOnePlusOne, 1);
        assert!(!on(&s), "{name} with a counter gone");
    }
}

/// A1.5ji: the two Threaten spells whose files said there was no
/// temporary-control effect take the creature until end of turn, untapped
/// and hasty, and make the engine's own Treasure and Blood.
#[test]
fn a_threaten_takes_the_creature_until_end_of_turn() {
    use arcana_core::effects::KeywordAbility;
    let r = registry();
    for name in ["Involuntary Employment", "Bloody Betrayal"] {
        let mut s = table(0);
        let cub = add(&mut s, &r, 1, "Bear Cub", Zone::Battlefield);
        s.objects.tap(cub);
        let spell = add(&mut s, &r, 0, name, Zone::Hand(0));
        fund(&mut s, 0);
        let s = cast(s, &r, spell, &[cub]);
        let o = s.objects.get(cub).expect("the Cub stays");
        assert_eq!((o.controller, o.owner, o.is_tapped()), (0, 1, false), "{name}");
        assert!(s.has_keyword(cub, &KeywordAbility::Haste), "{name}");
        // The token is the engine's own (A1.5es): named, typed, with its
        // ability.
        let kind = if name == "Bloody Betrayal" { CommodityToken::Blood } else { CommodityToken::Treasure };
        let tokens: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_token && o.controller == 0).map(|o| o.id).collect();
        assert_eq!(tokens.len(), 1, "{name}");
        let token = s.objects.get(tokens[0]).unwrap();
        assert_eq!(token.commodity, Some(kind), "{name}");
        assert_eq!(r.interner().resolve(token.characteristics.name), Some(kind.display_name()));
        assert_eq!(what_it_is(&s, &r, tokens[0]).2, [kind.display_name()]);
        if kind == CommodityToken::Treasure {
            assert!(
                legal_actions(&s, &r).iter().any(|a| matches!(a,
                    Action::ActivateAbility { source, .. } if *source == tokens[0])),
                "the Treasure can be sacrificed for mana"
            );
        }
        let turn = s.turn.turn_number;
        let s = end_step(s, &r, 0, turn);
        assert_eq!(s.objects.get(cub).expect("the Cub stays").controller, 1, "{name}: back at end of turn");
    }
}

/// Resolve `source`'s last triggered ability with `targets`, without the
/// play that leads to it (a third chapter, an attack).
fn resolve_last_trigger(s: &mut GameState, r: &CardRegistry, source: ObjectId, targets: &[ObjectId]) {
    use arcana_core::events::GameEvent;
    use arcana_core::targets::TargetSelection;
    use arcana_core::triggers::PendingTrigger;
    let card = s.objects.get(source).unwrap().card_id;
    let def = r.get(card).unwrap().triggered_abilities.last().expect("a triggered ability");
    let trig = PendingTrigger {
        source,
        trigger_id: def.id,
        controller: 0,
        trigger_event: GameEvent::EntersBattlefield { object_id: source, from_zone: Zone::Stack, was_cast: true },
        targets: TargetSelection {
            targets: targets.iter().map(|t| TargetChoice::Object(*t)).collect(),
            ..Default::default()
        },
        intervening_if: None,
        affected: None,
        effect_override: None,
    };
    for effect in (def.effect)(s, &trig, r) {
        effect.execute(s);
    }
}

/// A1.5ji: six cards that return a named card and say what it then is.
/// The returned card is a new object, and it is what the text says from
/// the moment it is on the battlefield, with the counters the text gives.
#[test]
fn a_returned_card_is_what_the_text_says() {
    use arcana_core::effects::KeywordAbility;
    use arcana_core::types::ColorSet;
    let r = registry();
    let named = |n: &str| CounterKind::Named(r.interner().lookup(n).expect("an interned counter name"));
    let kinds = |s: &GameState, name: &str| what_it_is(s, &r, permanent(s, &r, name)).2;
    let types = |s: &GameState, name: &str| what_it_is(s, &r, permanent(s, &r, name)).0;

    // Chainer: black and a Nightmare, under the activating player's control.
    let mut s = table(0);
    let chainer = add(&mut s, &r, 0, "Chainer, Dementia Master", Zone::Battlefield);
    let cub = add(&mut s, &r, 0, "Bear Cub", Zone::Graveyard(0));
    fund(&mut s, 0);
    let s = activate(s, &r, chainer, 0, &[cub]);
    assert!(s.objects.get(cub).is_none(), "a new object (CR 400.7)");
    let cub = permanent(&s, &r, "Bear Cub");
    assert_eq!(kinds(&s, "Bear Cub"), ["Bear", "Nightmare"]);
    assert_eq!(s.compute_characteristics(cub).unwrap().colors, ColorSet::black());
    assert_eq!(s.objects.get(cub).unwrap().controller, 0);

    // Xu-Ifit: a Skeleton with no abilities.
    let mut s = table(0);
    let xu = add(&mut s, &r, 0, "Xu-Ifit, Osteoharmonist", Zone::Battlefield);
    let drake = add(&mut s, &r, 0, "Wind Drake", Zone::Graveyard(0));
    let s = activate(s, &r, xu, 0, &[drake]);
    assert_eq!(kinds(&s, "Wind Drake"), ["Drake", "Skeleton"]);
    assert!(!s.has_keyword(permanent(&s, &r, "Wind Drake"), &KeywordAbility::Flying));

    // Ascent of the Worthy III: an Angel Warrior with a flying counter.
    let mut s = table(0);
    let ascent = add(&mut s, &r, 0, "Ascent of the Worthy", Zone::Battlefield);
    let cub = add(&mut s, &r, 0, "Bear Cub", Zone::Graveyard(0));
    resolve_last_trigger(&mut s, &r, ascent, &[cub]);
    assert_eq!(kinds(&s, "Bear Cub"), ["Angel", "Bear", "Warrior"]);
    let cub = permanent(&s, &r, "Bear Cub");
    assert_eq!(s.objects.get(cub).unwrap().count_counters(named("flying")), 1);

    // The War in Heaven III: each an artifact with a necrodermis counter.
    let mut s = table(0);
    let war = add(&mut s, &r, 0, "The War in Heaven", Zone::Battlefield);
    let cub = add(&mut s, &r, 0, "Bear Cub", Zone::Graveyard(0));
    let drake = add(&mut s, &r, 0, "Wind Drake", Zone::Graveyard(0));
    resolve_last_trigger(&mut s, &r, war, &[cub, drake]);
    for name in ["Bear Cub", "Wind Drake"] {
        assert_eq!(types(&s, name), TypeLine::ARTIFACT | TypeLine::CREATURE, "{name}");
        let it = permanent(&s, &r, name);
        assert_eq!(s.objects.get(it).unwrap().count_counters(named("necrodermis")), 1, "{name}");
    }

    // Relive the Past: each a 5/5 Elemental creature and what it was.
    let mut s = table(0);
    let ring = add(&mut s, &r, 0, "Sol Ring", Zone::Graveyard(0));
    let forest = add(&mut s, &r, 0, "Forest", Zone::Graveyard(0));
    let o_ring = add(&mut s, &r, 0, "Intangible Virtue", Zone::Graveyard(0));
    let relive = add(&mut s, &r, 0, "Relive the Past", Zone::Hand(0));
    fund(&mut s, 0);
    let s = cast(s, &r, relive, &[ring, forest, o_ring]);
    for (name, was, kind) in [
        ("Sol Ring", TypeLine::ARTIFACT, vec!["Elemental"]),
        ("Forest", TypeLine::LAND, vec!["Elemental", "Forest"]),
        ("Intangible Virtue", TypeLine::ENCHANTMENT, vec!["Elemental"]),
    ] {
        let it = permanent(&s, &r, name);
        assert_eq!(types(&s, name), was | TypeLine::CREATURE, "{name}");
        assert_eq!(kinds(&s, name), kind, "{name}");
        assert_eq!((s.computed_power(it), s.computed_toughness(it)), (Some(5), Some(5)), "{name}");
    }

    // Excava: a 1/1 Spirit creature with flying and a finality counter.
    let mut s = table(0);
    let excava = add(&mut s, &r, 0, "Excava, the Risen Past", Zone::Battlefield);
    let ring = add(&mut s, &r, 0, "Sol Ring", Zone::Graveyard(0));
    resolve_last_trigger(&mut s, &r, excava, &[ring]);
    let ring = permanent(&s, &r, "Sol Ring");
    assert_eq!(types(&s, "Sol Ring"), TypeLine::ARTIFACT | TypeLine::CREATURE);
    assert_eq!(kinds(&s, "Sol Ring"), ["Spirit"]);
    assert_eq!((s.computed_power(ring), s.computed_toughness(ring)), (Some(1), Some(1)));
    assert!(s.has_keyword(ring, &KeywordAbility::Flying));
    assert_eq!(s.objects.get(ring).unwrap().count_counters(named("finality")), 1);
}

/// A1.5es: the engine's own tokens have their name and their artifact type
/// (CR 111.4, 111.10), so they are told apart by name, and "a Food" is
/// anything with that type: the token, and a card that is a Food.
#[test]
fn a_commodity_token_has_its_name_and_type() {
    let r = registry();
    let mut s = table(0);
    for kind in [
        CommodityToken::Treasure, CommodityToken::Clue, CommodityToken::Food,
        CommodityToken::Powerstone, CommodityToken::Incubator, CommodityToken::Blood,
        CommodityToken::Map,
    ] {
        let before: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).collect();
        Effect::CreateCommodityToken { controller: 0, kind, count: 1 }.execute(&mut s);
        let it = s.objects.objects_in_zone(Zone::Battlefield)
            .find(|o| !before.contains(&o.id)).expect("a token").id;
        let name = s.objects.get(it).unwrap().characteristics.name;
        assert_eq!(r.interner().resolve(name), Some(kind.display_name()));
        assert_eq!(what_it_is(&s, &r, it), (TypeLine::ARTIFACT, 0, vec![kind.display_name().to_string()]));
        assert_eq!(r.interner().lookup(kind.display_name()), Some(kind.subtype()));
    }

    // Wicked Wolf's "Sacrifice a Food" takes a Food card as well as a token.
    let mut s = table(0);
    let wolf = add(&mut s, &r, 0, "Wicked Wolf", Zone::Battlefield);
    let sacrifice_food = |s: &GameState| legal_actions(s, &r).into_iter()
        .filter(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == wolf)).count();
    assert_eq!(sacrifice_food(&s), 0, "no Food, no activation");
    add(&mut s, &r, 0, "Sol Ring", Zone::Battlefield);
    assert_eq!(sacrifice_food(&s), 0, "an artifact is no Food");
    let brute = add(&mut s, &r, 0, "Gingerbrute", Zone::Battlefield);
    assert!(sacrifice_food(&s) > 0, "Gingerbrute is a Food");
    s.move_object_to_zone(brute, Zone::Graveyard(0), MoveCause::SpellResolution);
    assert_eq!(sacrifice_food(&s), 0);
    Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Food, count: 1 }.execute(&mut s);
    assert!(sacrifice_food(&s) > 0, "so is a Food token");
}
