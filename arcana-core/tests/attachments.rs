// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Attaching a permanent to what it is already on does nothing (CR 701.3b).

use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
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
