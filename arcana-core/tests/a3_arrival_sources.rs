// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Which permanents watch an arrival. The trigger scan offers a moved object
//! as a source under the id it left with, through last-known information, so
//! that its own departure and those beside it are seen (CR 603.10a). An
//! arrival or a cast is not looked back on (CR 603.6a, 603.10): the old id
//! must not watch one from a zone the ability does not work in, or after it
//! has gone.

use arcana_core::actions::Action;
use arcana_core::effects::Effect;
use arcana_core::engine::step;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::record::Catchup;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

/// "Whenever a creature you control enters, you gain 1 life."
const GREETER: &str = "Arrival Test Greeter";
/// "Whenever a creature you control dies, you gain 1 life."
const MOURNER: &str = "Arrival Test Mourner";
/// "Whenever another creature you control dies, you gain 1 life."
const KIN: &str = "Arrival Test Kin";
/// "Whenever you sacrifice another creature, you gain 1 life."
const PRIEST: &str = "Arrival Test Priest";
/// "Whenever you cast a creature spell, you gain 1 life."
const HERALD: &str = "Arrival Test Herald";
const OX: &str = "Arrival Test Ox";

fn gain(_: &GameState, t: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::GainLife { player: t.controller, amount: 1 }]
}

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    let mine = || ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    for (name, condition) in [
        (OX, None),
        (GREETER, Some(TriggerCondition::ZoneChange { filter: mine(), from: None, to: Zone::Battlefield })),
        (MOURNER, Some(TriggerCondition::ZoneChange {
            filter: mine(), from: Some(Zone::Battlefield), to: Zone::Graveyard(0) })),
        (KIN, Some(TriggerCondition::ZoneChange {
            filter: mine().excluding_source(), from: Some(Zone::Battlefield), to: Zone::Graveyard(0) })),
        (PRIEST, Some(TriggerCondition::Sacrificed { filter: mine().excluding_source() })),
        (HERALD, Some(TriggerCondition::SpellCast {
            filter: Some(ObjectFilter::creature()), caster: ControllerConstraint::You })),
    ] {
        let name = r.interner_mut().intern(name);
        let mut card = CardDefinition::new(name, Characteristics {
            name,
            mana_cost: Some(ManaCost::parse("{U}").unwrap()),
            colors: ColorSet::blue(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            ..Default::default()
        });
        if let Some(trigger_condition) = condition {
            card = card.with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition,
                intervening_if: None,
                effect: gain,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            });
        }
        r.register(card);
    }
    r
}

fn table(r: &CardRegistry, active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 20261218);
    s.turn.active_player = active;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    for p in [0, 1] {
        for _ in 0..6 { add(&mut s, r, p, OX, Zone::Library(p)); }
    }
    s
}

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap();
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, zone, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    if let Zone::Library(owner) = zone {
        s.player_mut(owner).library_top_to_bottom.push(id);
    }
    id
}

fn go(s: &mut GameState, id: ObjectId, to: Zone) -> ObjectId {
    s.move_object_to_zone(id, to, MoveCause::SpellResolution).expect("moved")
}

fn act(s: GameState, r: &CardRegistry, pick: impl Fn(&Action) -> bool) -> GameState {
    let a = legal_actions(&s, r).into_iter().find(|a| pick(a)).expect("a legal action");
    step(s, a, r).0
}

/// Life `p` gains once everything that has happened is answered, in the
/// engine's own order.
fn gained(s: GameState, r: &CardRegistry, p: PlayerId) -> i32 {
    let before = s.player(p).life;
    let mut s = act(s, r, Action::is_pass);
    for _ in 0..60 {
        if s.stack_is_empty() && s.pending_trigger_queue.is_empty() { break; }
        s = match Catchup::new(false).missing(&s) {
            Some(first) => step(s, first, r).0,
            None => act(s, r, Action::is_pass),
        };
    }
    assert!(s.stack_is_empty() && s.pending_trigger_queue.is_empty(), "unsettled stack");
    s.player(p).life - before
}

#[test]
fn a_permanent_that_counts_its_own_entry_counts_it_once_from_any_zone() {
    let r = registry();
    for p in [0, 1] {
        for from in [Zone::Hand(p), Zone::Graveyard(p), Zone::Exile, Zone::Library(p)] {
            let mut s = table(&r, p);
            let id = add(&mut s, &r, p, GREETER, from);
            go(&mut s, id, Zone::Battlefield);
            assert_eq!(gained(s, &r, p), 1, "seat {p}, from {from:?}");
        }
    }
}

#[test]
fn a_cast_creature_sees_its_entry_once_and_its_casting_not_at_all() {
    let r = registry();
    for p in [0, 1] {
        for (name, want) in [(GREETER, 1), (HERALD, 0)] {
            let mut s = table(&r, p);
            let id = add(&mut s, &r, p, name, Zone::Hand(p));
            s.player_mut(p).mana_pool.add_mana(ManaColor::Blue, 1, 0);
            let before = s.player(p).life;
            let s = act(s, &r, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id));
            let so_far = s.player(p).life - before;
            assert_eq!(so_far + gained(s, &r, p), want, "seat {p}: {name}");
        }
    }
}

#[test]
fn creatures_entering_together_each_see_every_one_of_them_once() {
    let r = registry();
    for p in [0, 1] {
        let mut s = table(&r, p);
        let ids = [GREETER, GREETER, OX].map(|n| add(&mut s, &r, p, n, Zone::Graveyard(p)));
        for id in ids { go(&mut s, id, Zone::Battlefield); }
        assert_eq!(gained(s, &r, p), 6, "seat {p}: two watchers, three arrivals");
    }
}

#[test]
fn a_blinked_watcher_sees_its_return_once() {
    let r = registry();
    for p in [0, 1] {
        let mut s = table(&r, p);
        let id = add(&mut s, &r, p, GREETER, Zone::Battlefield);
        let id = go(&mut s, id, Zone::Exile);
        go(&mut s, id, Zone::Battlefield);
        assert_eq!(gained(s, &r, p), 1, "seat {p}");
    }
}

#[test]
fn a_watcher_sees_what_entered_before_it_left_and_nothing_after() {
    let r = registry();
    for p in [0, 1] {
        for (ox_first, want) in [(true, 1), (false, 0)] {
            let mut s = table(&r, p);
            let greeter = add(&mut s, &r, p, GREETER, Zone::Battlefield);
            let ox = add(&mut s, &r, p, OX, Zone::Hand(p));
            if ox_first { go(&mut s, ox, Zone::Battlefield); }
            go(&mut s, greeter, Zone::Graveyard(p));
            if !ox_first { go(&mut s, ox, Zone::Battlefield); }
            assert_eq!(gained(s, &r, p), want, "seat {p}, Ox first {ox_first}");
        }
    }
}

#[test]
fn a_watcher_discarded_after_an_arrival_never_watched_it() {
    let r = registry();
    for p in [0, 1] {
        let mut s = table(&r, p);
        let greeter = add(&mut s, &r, p, GREETER, Zone::Hand(p));
        let ox = add(&mut s, &r, p, OX, Zone::Hand(p));
        go(&mut s, ox, Zone::Battlefield);
        go(&mut s, greeter, Zone::Graveyard(p));
        assert_eq!(gained(s, &r, p), 0, "seat {p}");
    }
}

/// The look back that departures do have is left alone.
#[test]
fn creatures_dying_together_are_each_seen_by_a_watcher_among_them() {
    let r = registry();
    for p in [0, 1] {
        for mourner_first in [true, false] {
            let mut s = table(&r, p);
            let mourner = add(&mut s, &r, p, MOURNER, Zone::Battlefield);
            let ox = add(&mut s, &r, p, OX, Zone::Battlefield);
            let order = if mourner_first { [mourner, ox] } else { [ox, mourner] };
            for id in order { go(&mut s, id, Zone::Graveyard(p)); }
            assert_eq!(gained(s, &r, p), 2, "seat {p}, Mourner first {mourner_first}");
        }
    }
}

/// "Another" in a departure: the watcher looks back on what went with it and
/// not on itself.
#[test]
fn a_watcher_of_others_deaths_and_sacrifices_leaves_out_its_own() {
    let r = registry();
    for p in [0, 1] {
        for (watcher, sacrificed) in [(KIN, false), (PRIEST, true)] {
            for (with, want) in [(vec![], 0), (vec![OX], 1), (vec![watcher], 2)] {
                for watcher_first in [true, false] {
                    let mut s = table(&r, p);
                    let mut ids = vec![add(&mut s, &r, p, watcher, Zone::Battlefield)];
                    ids.extend(with.iter().map(|n| add(&mut s, &r, p, n, Zone::Battlefield)));
                    if !watcher_first { ids.reverse(); }
                    for id in ids {
                        go(&mut s, id, Zone::Graveyard(p));
                        if sacrificed { s.emit(GameEvent::Sacrifice { player: p, object_id: id }); }
                    }
                    assert_eq!(gained(s, &r, p), want, "seat {p}: {watcher} with {with:?}, first {watcher_first}");
                }
            }
        }
    }
}

/// "When you cast this spell" belongs to the spell on the stack. These were
/// written as permanents that watch casts, and met their own only under the
/// id they had in hand.
#[test]
fn when_you_cast_this_spell_answers_its_own_casting_and_no_other() {
    let mut r = registry();
    arcana_cards::register_all::register_all(&mut r);
    for name in ["Prossh, Skyraider of Kher", "Blight Herder", "Enigma Sphinx", "Desolation Twin",
        "Innocuous Insect", "Hatchery Spider", "It of the Horrid Swarm", "Thief of Existence",
        "Eldrazi Obligator", "Vile Redeemer", "The Master, Formed Anew"]
    {
        let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
        let cast = r.get(card).unwrap().triggered_abilities.iter()
            .find(|a| matches!(a.trigger_condition, TriggerCondition::Custom(_)))
            .unwrap_or_else(|| panic!("{name}: no own-cast trigger")).id;
        let fired = |s: &GameState| s.stack.iter()
            .filter(|e| matches!(&e.kind, StackEntryKind::TriggeredAbility { trigger_id, .. } if *trigger_id == cast))
            .count() + s.pending_trigger_queue.len();
        for (casting, want) in [(name, 1), (OX, 0)] {
            let mut s = table(&r, 0);
            // Something for the targeted ones to choose.
            add(&mut s, &r, 1, OX, Zone::Battlefield);
            if casting == OX { add(&mut s, &r, 0, name, Zone::Battlefield); }
            let id = add(&mut s, &r, 0, casting, Zone::Hand(0));
            for c in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red,
                ManaColor::Green, ManaColor::Colorless]
            {
                s.player_mut(0).mana_pool.add_mana(c, 10, 0);
            }
            let s = act(s, &r, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id));
            assert_eq!(fired(&s), want, "{name}, casting {casting}");
        }
    }
}
