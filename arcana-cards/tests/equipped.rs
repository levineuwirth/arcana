// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5of: "equipped" is asked of what is attached to a creature at the
//! moment, so it changes as soon as an Equipment is attached, moves or leaves.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::effects::Effect;
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn add(s: &mut GameState, name: &str, owner: PlayerId) -> ObjectId {
    let id = add_to(s, name, Zone::Battlefield, owner);
    s.after_enter_battlefield(id);
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

fn add_to(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let card = registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    let chars = registry().get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

fn attach(s: &mut GameState, equipment_or_aura: ObjectId, target: ObjectId) {
    Effect::Attach { equipment_or_aura, target }.execute(s);
    assert_eq!(s.objects.get(equipment_or_aura).unwrap().attached_to, Some(target), "attached");
}

/// Keywords in a fixed order, with repeats, and power and toughness.
fn looks(s: &GameState, id: ObjectId) -> (Vec<String>, i32, i32) {
    let mut keywords: Vec<_> = s.compute_characteristics(id).unwrap().keywords.iter().map(|k| format!("{k:?}")).collect();
    keywords.sort();
    (keywords, s.computed_power(id).unwrap(), s.computed_toughness(id).unwrap())
}

/// `player` has priority in their own first main phase, with mana to spend.
fn main_phase(s: &mut GameState, player: PlayerId) {
    s.turn.active_player = player;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(player);
}

/// Take the one legal action `wanted` picks, and pass until the stack is empty.
fn play(mut s: GameState, wanted: impl Fn(&Action) -> bool) -> GameState {
    let actions: Vec<_> = legal_actions(&s, registry()).into_iter().filter(|a| wanted(a)).collect();
    assert!(!actions.is_empty(), "no such action");
    s = step(s, actions[0].clone(), registry()).0;
    for _ in 0..8 {
        if s.stack.is_empty() { break }
        s = step(s, Action::PassPriority, registry()).0;
    }
    assert!(s.stack.is_empty());
    s
}

#[test]
fn blacksmith_s_talent_gives_its_keywords_to_equipped_creatures_in_your_turn() {
    for you in [0, 1] {
        let mut s = GameState::new(2, 7);
        let card = add_to(&mut s, "Blacksmith's Talent", Zone::Hand(you), you);
        let [bearer, other, theirs] = [you, you, 1 - you].map(|p| add(&mut s, "Grizzly Bears", p));
        let sword = add(&mut s, "Bonesplitter", you);
        let shield = add(&mut s, "Bonesplitter", 1 - you);
        attach(&mut s, shield, theirs);
        main_phase(&mut s, you);
        s.player_mut(you).mana_pool.add_mana(ManaColor::Red, 9, card);
        let gains = |s: &GameState| [bearer, other, theirs].map(|id| looks(s, id).0);
        let none = || Vec::<String>::new();
        let both = || vec!["DoubleStrike".to_string(), "Haste".to_string()];

        s = play(s, |a| matches!(a, Action::CastSpell { .. }));
        let talent = s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).max().unwrap();
        for level in 1..=3 {
            assert_eq!(s.objects.get(talent).unwrap().count_counters(CounterKind::Level), level);
            assert_eq!(gains(&s), [none(), none(), none()], "level {level}");
            if level < 3 {
                s = play(s, |a| matches!(a, Action::ActivateAbility { source, ability_index, .. }
                    if *source == talent && *ability_index == level as usize - 1));
            }
        }
        attach(&mut s, sword, bearer);
        assert_eq!(gains(&s), [both(), none(), none()], "as soon as it is attached");
        s.turn.active_player = 1 - you;
        assert_eq!(gains(&s), [none(), none(), none()], "not in the other turn");
        s.turn.active_player = you;

        // Moved by its own equip ability.
        s = play(s, |a| matches!(a, Action::ActivateAbility { source, targets, .. }
            if *source == sword && targets.targets.iter().any(|t| t.object_id() == Some(other))));
        assert_eq!(gains(&s), [none(), both(), none()], "it moved");
        s.move_object_to_zone(sword, Zone::Graveyard(you), MoveCause::StateBasedAction);
        assert_eq!(gains(&s), [none(), none(), none()], "it left");
    }
}
