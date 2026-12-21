// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Damage prevented "to you" is prevented to its controller only, not to
//! every player (A1.5et). A shield that a spell or an ability sets up is
//! its controller's, also when that is not player 0.

use arcana_core::actions::Action;
use arcana_core::engine;
use arcana_core::events::{DamageTarget, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const INSTANT: &str = "Test Instant";
const CREATURE: &str = "Test Creature";

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let instant = reg.interner_mut().intern(INSTANT);
    reg.register(CardDefinition::new(instant, Characteristics {
        name: instant,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    }).with_spell_ability(SpellAbilityDef {
        text: INSTANT.into(), target_requirements: Vec::new(), modal: None, effect: |_, _, _| Vec::new(),
    }));
    let creature = reg.interner_mut().intern(CREATURE);
    reg.register(CardDefinition::new(creature, Characteristics {
        name: creature,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    }));
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).expect("a registered card");
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player 0's main phase, libraries stocked.
fn table(reg: &CardRegistry) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] { for _ in 0..10 { put(&mut s, reg, p, Zone::Library(p), CREATURE); } }
    s.priority.give_to(0);
    s
}

/// Pass, or take the first action where there is no passing, until the
/// stack is empty.
fn resolve_all(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..200 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        let acts = legal_actions(&s, reg);
        let act = acts.iter().find(|a| a.is_pass()).or_else(|| acts.first())
            .expect("an action").clone();
        (s, _) = engine::step(s, act, reg);
    }
    panic!("the stack never emptied");
}

/// Take the first legal action `pick` accepts, as `p`, and resolve it.
fn act(mut s: GameState, reg: &CardRegistry, p: PlayerId, what: &str,
       pick: impl Fn(&Action) -> bool) -> GameState {
    s.priority.give_to(p);
    let action = legal_actions(&s, reg).into_iter().find(pick)
        .unwrap_or_else(|| panic!("{what} is legal"));
    resolve_all(engine::step(s, action, reg).0, reg)
}

/// A five-color artifact creature: every shield here matches it.
fn any_source(s: &mut GameState, reg: &CardRegistry, controller: PlayerId) -> ObjectId {
    let id = put(s, reg, controller, Zone::Battlefield, CREATURE);
    let chars = &mut s.objects.get_mut(id).unwrap().characteristics;
    chars.colors = ColorSet(0b11111);
    chars.types = TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE);
    id
}

/// The life of `you` and of the other player after a source the other
/// player controls deals 3 damage to each of them.
fn hit_both(s: &mut GameState, reg: &CardRegistry, you: PlayerId) -> (i32, i32) {
    let source = any_source(s, reg, 1 - you);
    s.deal_damage(source, DamageTarget::Player(you), 3, false);
    s.deal_damage(source, DamageTarget::Player(1 - you), 3, false);
    (s.player(you).life, s.player(1 - you).life)
}

#[test]
fn a_sphere_prevents_damage_to_its_controller_only() {
    let reg = registry();
    for (name, prevents) in [
        ("Sphere of Duty", 2), ("Sphere of Grace", 2), ("Sphere of Law", 2),
        ("Sphere of Reason", 2), ("Sphere of Truth", 2), ("Sphere of Purity", 1),
        ("Protection of the Hekma", 1),
    ] {
        for you in [0, 1] {
            let mut s = table(&reg);
            let id = put(&mut s, &reg, you, Zone::Hand(you), name);
            s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution);
            // Its enters trigger resolves along with an instant.
            let instant = put(&mut s, &reg, 0, Zone::Hand(0), INSTANT);
            s = act(s, &reg, 0, INSTANT,
                |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == instant));
            assert_eq!(hit_both(&mut s, &reg, you), (17 + prevents, 17), "{name}, you: {you}");
        }
    }
}

/// A shield a spell or an ability sets up guards whoever cast or activated
/// it, and "sources your opponents control" are that player's opponents'.
#[test]
fn a_shield_guards_whoever_made_it() {
    let reg = registry();
    let cast = |name: &str, mana: &[(ManaColor, u32)], ability: bool, you: PlayerId| {
        let mut s = table(&reg);
        for (color, n) in mana { s.player_mut(you).mana_pool.add_mana(*color, *n, 0); }
        let card = if ability {
            put(&mut s, &reg, you, Zone::Battlefield, name)
        } else {
            put(&mut s, &reg, you, Zone::Hand(you), name)
        };
        let s = act(s, &reg, you, name, |a| match a {
            Action::CastSpell { object_id, .. } => !ability && *object_id == card,
            Action::ActivateAbility { source, .. } => ability && *source == card,
            _ => false,
        });
        assert!(s.player(you).mana_pool.total() == 0, "{name} was paid for");
        s
    };
    for you in [0, 1] {
        for (name, mana, ability) in [
            ("Druid's Deliverance", &[(ManaColor::Green, 2)][..], false),
            ("Judgment of Alexander", &[(ManaColor::White, 3)][..], false),
            ("Inkshield", &[(ManaColor::White, 4), (ManaColor::Black, 1)][..], false),
            ("Al-abara's Carpet", &[(ManaColor::Colorless, 5)][..], true),
            ("The Stasis Coffin", &[(ManaColor::Colorless, 2)][..], true),
        ] {
            let mut s = cast(name, mana, ability, you);
            assert_eq!(hit_both(&mut s, &reg, you), (20, 17), "{name}, you: {you}");
        }
        // Your own source is not one your opponents control.
        let mut s = cast("Judgment of Alexander", &[(ManaColor::White, 3)], false, you);
        let own = any_source(&mut s, &reg, you);
        s.deal_damage(own, DamageTarget::Player(you), 3, false);
        assert_eq!(s.player(you).life, 17, "you: {you}");
    }
}
