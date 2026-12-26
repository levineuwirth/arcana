// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5jr: cards that say "gain control of target creature until end of turn"
//! do it. The creature changes sides, can attack at once, and is back under
//! its controller's control when the turn is over (CR 611.2a, 613.1b).

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine;
use arcana_core::events::GameEvent;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetSelection};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId, TypeLine};
use arcana_core::zones::Zone;

/// The sixteen cards of the sweep, and what a 2/2 they take deals.
const TAKES_FOR_THE_TURN: [(&str, i32); 16] = [
    ("Awaken the Sleeper", 2), ("Bond of Passion", 2), ("Coercive Recruiter", 2),
    ("Flash Conscription", 2), ("Furnace Reins", 2), ("Goatnap", 2), ("Hammer Helper", 2),
    ("Mark of Mutiny", 3), ("Price of Loyalty", 2), ("Ray of Command", 2),
    ("Shackles of Treachery", 2), ("Sibling Rivalry", 2), ("Threaten", 2),
    ("Traitorous Instinct", 4), ("Traumatic Prank", 2), ("Vengeful Possession", 2),
];

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put_card(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let reg = catalog();
    let (cid, def) = reg.iter().find(|(_, d)| reg.interner().resolve(d.name) == Some(name))
        .unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, player, zone, cid, def.base_characteristics.clone()));
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, catalog());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}, legal {legal:?}", s.pending_choice))
        .clone();
    engine::step(s, action, catalog()).0
}

/// Pass, and declare nothing, until `stop`.
fn go_on(mut s: GameState, what: &str, stop: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..200 {
        if stop(&s) { return s; }
        s = act(s, what, |a| match a {
            Action::PassPriority => true,
            Action::DeclareAttackers { attackers } => attackers.is_empty(),
            Action::DeclareBlockers { blockers } => blockers.is_empty(),
            _ => false,
        });
    }
    panic!("never reached {what}");
}

/// `creature` first, and the opponent for a second target if there is one.
fn aimed(sel: &TargetSelection, creature: ObjectId) -> bool {
    matches!(sel.targets.as_slice(), [TargetChoice::Object(c)] | [TargetChoice::Object(c),
        TargetChoice::Player(1) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))]
        if *c == creature)
}

fn who(s: &GameState, id: ObjectId) -> PlayerId { s.objects.get(id).unwrap().controller }

/// Player 0 casts `name` at a tapped 2/2 of player 1's, and it resolves.
fn take(name: &str) -> (GameState, ObjectId) {
    let mut s = GameState::new(2, 42);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] { for _ in 0..5 {
        let id = put_card(&mut s, p, Zone::Library(p), "Forest");
        s.player_mut(p).library_top_to_bottom.push(id);
    } }
    let bear = put_card(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    s.objects.tap(bear);
    let spell = put_card(&mut s, 0, Zone::Hand(0), name);
    for color in [ManaColor::Blue, ManaColor::Red] {
        for _ in 0..5 { s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
    let creature = s.objects.get(spell).unwrap().characteristics.types.has(TypeLine::CREATURE);
    s = act(s, "cast", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && (creature || aimed(targets, bear))));
    if creature {
        // Its ability triggers as it enters, and then asks for the target.
        s = go_on(s, "its trigger", |s| s.pending_choice.is_some());
        s = act(s, "target", |a| matches!(a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } if aimed(selection, bear)));
    }
    (go_on(s, "an empty stack", |s| s.stack_size() == 0 && s.pending_choice.is_none()), bear)
}

/// What goes wrong with `name`, if anything does.
fn wrong(name: &str, damage: i32) -> Option<String> {
    let (mut s, bear) = take(name);
    if who(&s, bear) != 0 { return Some("control does not change".into()); }
    if s.objects.get(bear).unwrap().is_tapped() || !s.has_keyword(bear, &KeywordAbility::Haste) {
        return Some("it is tapped or has no haste".into());
    }
    let attack = |a: &Action| matches!(a, Action::DeclareAttackers { attackers }
        if *attackers == [AttackerDeclaration { attacker: bear, defending: DefendingEntity::Player(1) }]);
    s = go_on(s, "attackers", |s| legal_actions(s, catalog()).iter()
        .any(|a| matches!(a, Action::DeclareAttackers { .. })));
    if !legal_actions(&s, catalog()).iter().any(attack) { return Some("it can't attack".into()); }
    let before = s.player(1).life;
    s = go_on(act(s, "attack", attack), "the second main phase", |s| s.turn.phase == Phase::PostCombatMain);
    if before - s.player(1).life != damage {
        return Some(format!("it dealt {}, not {damage}", before - s.player(1).life));
    }
    if who(&s, bear) != 0 { return Some("control ends too early".into()); }
    s = go_on(s, "the next turn", |s| s.turn.active_player == 1 && s.turn.step == Step::Upkeep);
    let changes: Vec<_> = s.event_log.iter().filter_map(|e| match e {
        GameEvent::ControlChanged { object_id, old, new_ctrl } => Some((*object_id, *old, *new_ctrl)),
        _ => None,
    }).collect();
    (who(&s, bear) != 1 || changes != [(bear, 1, 0), (bear, 0, 1)])
        .then(|| format!("under {} on the next turn, after {changes:?}", who(&s, bear)))
}

#[test]
fn each_card_takes_a_creature_for_the_turn() {
    let wrong: Vec<_> = TAKES_FOR_THE_TURN.iter()
        .filter_map(|(name, damage)| wrong(name, *damage).map(|w| format!("{name}: {w}")))
        .collect();
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), TAKES_FOR_THE_TURN.len(), wrong.join("\n"));
}
