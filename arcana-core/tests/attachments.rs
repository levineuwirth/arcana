// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! When an attachment comes off, and when nothing happens.
//!
//! An Equipment whose creature has left becomes unattached as a state-based
//! action (CR 704.5n), in the check after the one that moved the creature,
//! since all the actions of one check happen at once (CR 704.3). The move
//! itself used to clear the link, silently and before the check could see it.
//! Attaching a permanent to what it is already on does nothing (CR 701.3b).

use arcana_core::effects::Effect;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::sba::apply_state_based_actions;
use arcana_core::state::GameState;
use arcana_core::types::{PtValue, TypeLine};
use arcana_core::zones::Zone;

fn put(s: &mut GameState, types: u16, chars: Characteristics) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 0,
        Characteristics { types: TypeLine(types), ..chars }));
    id
}
fn creature(s: &mut GameState) -> ObjectId {
    put(s, TypeLine::CREATURE, Characteristics {
        power: Some(PtValue::Fixed(2)), toughness: Some(PtValue::Fixed(2)), ..Default::default() })
}
fn equipment(s: &mut GameState) -> ObjectId { put(s, TypeLine::ARTIFACT, Characteristics::default()) }
fn attach(s: &mut GameState, what: ObjectId, to: ObjectId) {
    Effect::Attach { equipment_or_aura: what, target: to }.execute(s);
}
fn host(s: &GameState, id: ObjectId) -> Option<ObjectId> { s.objects.get(id).unwrap().attached_to }
fn at(s: &GameState, f: impl Fn(&GameEvent) -> bool) -> Vec<usize> {
    s.event_log.iter().enumerate().filter(|(_, e)| f(e)).map(|(i, _)| i).collect()
}
fn came_off(s: &GameState, id: ObjectId, host: ObjectId) -> Vec<usize> {
    at(s, |e| matches!(e, GameEvent::Detached { equipment_or_aura, from }
        if *equipment_or_aura == id && *from == host))
}

#[test]
fn equipment_comes_off_in_the_check_after_its_creature_leaves() {
    let mut s = GameState::new(2, 0);
    let (c, e) = (creature(&mut s), equipment(&mut s));
    attach(&mut s, e, c);
    s.move_object_to_zone(c, Zone::Graveyard(0), MoveCause::SpellResolution);
    assert_eq!(host(&s, e), Some(c), "nothing has checked yet");
    assert!(came_off(&s, e, c).is_empty());
    apply_state_based_actions(&mut s);
    assert_eq!(host(&s, e), None);
    assert_eq!(came_off(&s, e, c).len(), 1);
    assert!(s.objects.get(e).unwrap().zone.is_battlefield());
}

/// Two Equipment on two creatures that die in one check: both creatures are
/// gone before either comes off, because the coming off is the next check's.
#[test]
fn both_creatures_of_a_check_die_before_any_equipment_comes_off() {
    let mut s = GameState::new(2, 0);
    let pairs = [(); 2].map(|()| (creature(&mut s), equipment(&mut s)));
    for (c, e) in pairs {
        attach(&mut s, e, c);
        s.objects.get_mut(c).unwrap().damage_marked = 2;
    }
    apply_state_based_actions(&mut s);
    let last_death = *at(&s, |e| matches!(e, GameEvent::Dies { .. })).last().unwrap();
    for (c, e) in pairs {
        let off = came_off(&s, e, c);
        assert_eq!(off.len(), 1);
        assert!(off[0] > last_death);
    }
}

/// Anything that is attached and isn't an Aura comes off (CR 704.5n, 704.5p),
/// an artifact that is an enchantment too among them.
#[test]
fn whatever_kind_it_is_it_does_not_stay_on_a_creature_that_is_gone() {
    for (types, fort) in [(TypeLine::ARTIFACT, false), (TypeLine::ARTIFACT | TypeLine::ENCHANTMENT, false),
        (TypeLine::ENCHANTMENT, false), (TypeLine::ARTIFACT | TypeLine::CREATURE, false), (TypeLine::ARTIFACT, true)]
    {
        let mut s = GameState::new(2, 0);
        let c = if fort { put(&mut s, TypeLine::LAND, Characteristics::default()) } else { creature(&mut s) };
        let e = put(&mut s, types, Characteristics { is_fortification: fort,
            toughness: Some(PtValue::Fixed(1)), ..Default::default() });
        attach(&mut s, e, c);
        s.move_object_to_zone(c, Zone::Exile, MoveCause::SpellResolution);
        apply_state_based_actions(&mut s);
        assert_eq!(host(&s, e), None, "types {types}");
        assert_eq!(came_off(&s, e, c).len(), 1, "types {types}");
        assert!(s.objects.get(e).unwrap().zone.is_battlefield());
    }
}

/// An Aura goes to the graveyard, and is remembered as it last was: on the
/// creature that left (CR 603.10a).
#[test]
fn an_aura_follows_and_remembers_its_creature() {
    let mut s = GameState::new(2, 0);
    let c = creature(&mut s);
    let a = put(&mut s, TypeLine::ENCHANTMENT, Characteristics { is_aura: true, ..Default::default() });
    attach(&mut s, a, c);
    s.move_object_to_zone(c, Zone::Graveyard(0), MoveCause::SpellResolution);
    apply_state_based_actions(&mut s);
    assert!(s.objects.get(a).is_none());
    assert_eq!(s.zone_count(Zone::Graveyard(0)), 2);
    assert_eq!(s.lki(a).unwrap().attached_to, Some(c));
    assert!(came_off(&s, a, c).is_empty());
}

#[test]
fn attaching_to_the_same_object_does_nothing() {
    let mut s = GameState::new(2, 0);
    let (c, other, e) = (creature(&mut s), creature(&mut s), equipment(&mut s));
    attach(&mut s, e, c);
    let before = (s.event_log.len(), s.objects.get(e).unwrap().timestamp);
    attach(&mut s, e, c);
    assert_eq!((s.event_log.len(), s.objects.get(e).unwrap().timestamp), before);
    assert_eq!(s.objects.get(c).unwrap().attachments, vec![e]);
    attach(&mut s, e, other);
    assert_eq!(came_off(&s, e, c).len(), 1, "a real move still says so");
    assert_eq!(host(&s, e), Some(other));
}
