// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5hc: an ability with X targets is offered its targets.
//!
//! "{X}, {T}: Untap X target lands" was offered for each affordable X with no
//! targets at all, and "return up to that many target permanents" could be
//! answered only with none, because the enumeration never learned X. An
//! activation now pairs each X with the choices of exactly X targets, a
//! trigger's prompt reads the X its entry carries, and "up to that many" is
//! its own count.

use arcana_core::actions::{Action, AdditionalCostPayment, ChoiceKind, ChoiceResponse};
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::events::DamageTarget;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetCount, TargetFilter, TargetRequirement, TargetSelection,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const LAND: &str = "Test Land";
const ROCK: &str = "Test Rock";
const BEAR: &str = "Test Bear";
/// "When this enters, tap two target lands": exactly X, X from its resolver.
const EXACT: &str = "Test Exact";
/// The same choice as one mode of two.
const MODAL: &str = "Test Modal";
/// "{X}: Tap X target lands", a sorcery.
const SWEEP: &str = "Test Sweep";
/// "Copy the spell under this one", an instant.
const COPY: &str = "Test Copy";

fn lands(count: TargetCount) -> Vec<TargetRequirement> {
    vec![TargetRequirement {
        filter: TargetFilter::Permanent(ObjectFilter::new().with_types(TypeLine::LAND.into())),
        count,
        controller: None,
    }]
}

fn tap_targets(targets: &TargetSelection) -> Vec<Effect> {
    targets.targets.iter()
        .filter_map(|t| t.object_id())
        .map(|target| Effect::Tap { target })
        .collect()
}

fn tap_chosen(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    tap_targets(&trig.targets)
}

fn nothing(_: &GameState, _: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> { Vec::new() }

fn tap_swept(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    tap_targets(&entry.targets)
}

/// Copies the spell this one was cast over.
fn copy_the_other(s: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    let target = s.stack.iter().find(|e| e.id != entry.id).expect("a spell to copy").id;
    vec![Effect::CopySpell { target }]
}

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    for register in [
        arcana_cards::afr::froghemoth::register,
        arcana_cards::bbd::magus_of_the_candelabra::register,
        arcana_cards::dst::synod_artificer::register,
        arcana_cards::mh2::ghost_lit_drifter::register,
        arcana_cards::s10e::cephalid_constable::register,
        arcana_cards::tdc::shigeki_jukai_visionary::register,
        arcana_cards::tdm::rot_curse_rakshasa::register,
        arcana_cards::wth::orcish_settlers::register,
    ] {
        register(&mut reg);
    }
    for (name, types) in [(LAND, TypeLine::LAND), (ROCK, TypeLine::ARTIFACT), (BEAR, TypeLine::CREATURE)] {
        let sym = reg.interner_mut().intern(name);
        let creature = types == TypeLine::CREATURE;
        reg.register(CardDefinition::new(sym, Characteristics {
            name: sym,
            types: types.into(),
            colors: ColorSet::colorless(),
            power: creature.then_some(PtValue::Fixed(2)),
            toughness: creature.then_some(PtValue::Fixed(2)),
            ..Default::default()
        }));
    }
    let enters = |effect| TriggeredAbilityDef {
        id: 1,
        trigger_condition: TriggerCondition::SelfEntersBattlefield,
        intervening_if: None,
        effect,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    };
    for name in [EXACT, MODAL] {
        let sym = reg.interner_mut().intern(name);
        let card = CardDefinition::new(sym, Characteristics {
            name: sym,
            types: TypeLine::ARTIFACT.into(),
            colors: ColorSet::colorless(),
            ..Default::default()
        });
        reg.register(if name == EXACT {
            card.with_triggered_ability(TriggeredAbilityDef {
                target_requirements: lands(TargetCount::X), ..enters(tap_chosen)
            })
        } else {
            card.with_triggered_ability(enters(nothing)).with_trigger_modes(1, vec![
                TriggerMode {
                    description: "tap two".into(),
                    target_requirements: lands(TargetCount::X),
                    effect: tap_chosen,
                },
                TriggerMode {
                    description: "nothing".into(),
                    target_requirements: Vec::new(),
                    effect: nothing,
                },
            ])
        }.with_trigger_dynamic_x(1, |_| 2));
    }
    for (name, cost, types, target_requirements, effect) in [
        (SWEEP, "{X}", TypeLine::SORCERY, lands(TargetCount::X),
            tap_swept as fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>),
        (COPY, "{0}", TypeLine::INSTANT, Vec::new(), copy_the_other),
    ] {
        let sym = reg.interner_mut().intern(name);
        reg.register(CardDefinition::new(sym, Characteristics {
            name: sym,
            mana_cost: Some(ManaCost::parse(cost).unwrap()),
            types: types.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: name.into(), target_requirements, modal: None, effect,
        }));
    }
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).expect("a registered card");
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if zone.is_battlefield() {
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

fn table() -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s
}

fn three(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> Vec<ObjectId> {
    (0..3).map(|_| put(s, reg, owner, zone, name)).collect()
}

fn float(s: &mut GameState, color: ManaColor, amount: u32) {
    s.player_mut(0).mana_pool.add_mana(color, amount, arcana_core::objects::NULL_OBJECT_ID);
}

fn sorted(targets: &TargetSelection) -> Vec<ObjectId> {
    let mut ids: Vec<ObjectId> = targets.targets.iter().filter_map(|t| t.object_id()).collect();
    ids.sort();
    ids
}

/// Every activation of `source`'s ability `index` on offer: the X it pays
/// and the targets it names, sorted.
fn offered(s: &GameState, reg: &CardRegistry, source: ObjectId, index: usize) -> Vec<(u32, Vec<ObjectId>)> {
    let mut out: Vec<(u32, Vec<ObjectId>)> = legal_actions(s, reg).iter().filter_map(|a| match a {
        Action::ActivateAbility { source: from, ability_index, targets, additional_costs, .. }
            if *from == source && *ability_index == index =>
        {
            let x = additional_costs.iter().find_map(|c| match c {
                AdditionalCostPayment::ActivationX(x) => Some(*x),
                _ => None,
            }).expect("an X");
            Some((x, sorted(targets)))
        }
        _ => None,
    }).collect();
    out.sort();
    out.dedup();
    out
}

/// What an ability of X targets should be offered over three candidates
/// with mana for X up to `max_x`: nothing at 0, each one, each pair, all.
fn subsets(candidates: &[ObjectId], max_x: u32) -> Vec<(u32, Vec<ObjectId>)> {
    let [a, b, c] = candidates else { panic!("three candidates") };
    let all = vec![
        (0, vec![]),
        (1, vec![*a]), (1, vec![*b]), (1, vec![*c]),
        (2, vec![*a, *b]), (2, vec![*a, *c]), (2, vec![*b, *c]),
        (3, vec![*a, *b, *c]),
    ];
    all.into_iter().filter(|(x, _)| *x <= max_x).collect()
}

fn step(s: GameState, reg: &CardRegistry, pick: impl Fn(&Action) -> bool) -> GameState {
    let action = legal_actions(&s, reg).into_iter().find(|a| pick(a)).expect("the action on offer");
    engine::step(s, action, reg).0
}

/// Passes until the stack is empty or somebody has a choice to make.
fn settle(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..20 {
        if s.pending_choice.is_some() || s.stack_is_empty() { return s; }
        s = step(s, reg, Action::is_pass);
    }
    panic!("the stack did not settle");
}

/// The target choices a pending prompt offers, each sorted.
fn prompted(s: &GameState, reg: &CardRegistry) -> Vec<Vec<ObjectId>> {
    assert!(matches!(s.pending_choice.as_ref().expect("a prompt").kind, ChoiceKind::ChooseTargets { .. }));
    let mut out: Vec<Vec<ObjectId>> = legal_actions(s, reg).iter().filter_map(|a| match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } =>
            Some(sorted(selection)),
        _ => None,
    }).collect();
    out.sort();
    out
}

fn choose(s: GameState, reg: &CardRegistry, targets: &[ObjectId]) -> GameState {
    step(s, reg, |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::ChooseTargets { selection }, .. } if sorted(selection) == targets))
}

fn tapped(s: &GameState, id: ObjectId) -> bool { s.objects.get(id).unwrap().status.tapped }

/// Each card that activates for X targets is offered every choice of
/// exactly X of them, for each X it can pay, and no other.
#[test]
fn an_activation_for_x_targets_names_exactly_x() {
    let reg = registry();
    // The card, the zone it activates from, its ability, the colored part of
    // the cost, how many `{X}` it pays, and what it targets.
    for (name, zone, index, colored, xs, what) in [
        ("Magus of the Candelabra", Zone::Battlefield, 0, None, 1, LAND),
        ("Synod Artificer", Zone::Battlefield, 0, None, 1, ROCK),
        ("Synod Artificer", Zone::Battlefield, 1, None, 1, ROCK),
        ("Orcish Settlers", Zone::Battlefield, 0, Some((ManaColor::Red, 1)), 2, LAND),
        ("Ghost-Lit Drifter", Zone::Hand(0), 1, Some((ManaColor::Blue, 1)), 1, BEAR),
        ("Shigeki, Jukai Visionary", Zone::Hand(0), 0, Some((ManaColor::Green, 2)), 2, "graveyard"),
        ("Rot-Curse Rakshasa", Zone::Graveyard(0), 0, Some((ManaColor::Black, 2)), 1, BEAR),
    ] {
        let mut s = table();
        let source = put(&mut s, &reg, 0, zone, name);
        let candidates = match what {
            "graveyard" => three(&mut s, &reg, 0, Zone::Graveyard(0), BEAR),
            _ => three(&mut s, &reg, 1, Zone::Battlefield, what),
        };
        if let Some((color, amount)) = colored { float(&mut s, color, amount); }
        // Mana for X = 2 and no more.
        float(&mut s, ManaColor::Colorless, 2 * xs);
        assert_eq!(offered(&s, &reg, source, index), subsets(&candidates, 2), "{name}, ability {index}");
    }
}

/// X is bounded by the targets there are: with mana for five and three
/// lands, three is the most.
#[test]
fn x_is_no_more_than_the_targets_there_are() {
    let reg = registry();
    let mut s = table();
    let magus = put(&mut s, &reg, 0, Zone::Battlefield, "Magus of the Candelabra");
    let lands = three(&mut s, &reg, 0, Zone::Battlefield, LAND);
    float(&mut s, ManaColor::Colorless, 5);
    assert_eq!(offered(&s, &reg, magus, 0), subsets(&lands, 3));
}

#[test]
fn magus_of_the_candelabra_untaps_the_lands_it_names() {
    let reg = registry();
    let mut s = table();
    let magus = put(&mut s, &reg, 0, Zone::Battlefield, "Magus of the Candelabra");
    let lands = three(&mut s, &reg, 0, Zone::Battlefield, LAND);
    for land in &lands { s.objects.get_mut(*land).unwrap().status.tapped = true; }
    float(&mut s, ManaColor::Colorless, 2);
    let pair = vec![lands[0], lands[2]];
    s = step(s, &reg, |a| matches!(a, Action::ActivateAbility { source, targets, .. }
        if *source == magus && sorted(targets) == pair));
    s = settle(s, &reg);
    assert_eq!(lands.iter().map(|l| tapped(&s, *l)).collect::<Vec<_>>(), vec![false, true, false]);
}

/// Cephalid Constable's hit for two: any none, one or two of the three
/// permanents that player controls, and the two chosen go back.
#[test]
fn up_to_that_many_offers_each_number_up_to_the_damage() {
    let reg = registry();
    let mut s = table();
    let constable = put(&mut s, &reg, 0, Zone::Battlefield, "Cephalid Constable");
    let theirs = three(&mut s, &reg, 1, Zone::Battlefield, LAND);
    s.deal_damage(constable, DamageTarget::Player(1), 2, true);
    s = step(s, &reg, Action::is_pass);
    let expected: Vec<Vec<ObjectId>> = subsets(&theirs, 2).into_iter().map(|(_, t)| t).collect();
    assert_eq!(prompted(&s, &reg), { let mut e = expected; e.sort(); e });
    s = choose(s, &reg, &[theirs[0], theirs[1]]);
    s = settle(s, &reg);
    let land = reg.card_id_by_name(LAND).unwrap();
    let count = |zone: Zone| s.objects.iter().filter(|o| o.card_id == land && o.zone == zone).count();
    assert_eq!((count(Zone::Battlefield), count(Zone::Hand(1))), (1, 2));
    assert!(s.objects.get(theirs[2]).is_some_and(|o| o.zone.is_battlefield()), "the one not named stays");
}

/// "Up to" is not "exactly": a hit for three with one thing to choose
/// still offers that one, and none. Cephalid Constable chooses among that
/// player's permanents, Froghemoth among the cards in their graveyard.
#[test]
fn up_to_that_many_with_fewer_to_choose() {
    let reg = registry();
    for (name, zone) in [("Cephalid Constable", Zone::Battlefield), ("Froghemoth", Zone::Graveyard(1))] {
        let mut s = table();
        let hitter = put(&mut s, &reg, 0, Zone::Battlefield, name);
        let only = put(&mut s, &reg, 1, zone, LAND);
        s.deal_damage(hitter, DamageTarget::Player(1), 3, true);
        s = step(s, &reg, Action::is_pass);
        assert_eq!(prompted(&s, &reg), vec![vec![], vec![only]], "{name}");
    }
}

/// An enters trigger of exactly two target lands.
fn exact_enters(reg: &CardRegistry, name: &str, lands: usize) -> (GameState, Vec<ObjectId>) {
    let mut s = table();
    let ids = (0..lands).map(|_| put(&mut s, reg, 1, Zone::Battlefield, LAND)).collect();
    let card = put(&mut s, reg, 0, Zone::Hand(0), name);
    s.move_object_to_zone(card, Zone::Battlefield, arcana_core::events::MoveCause::SpellResolution);
    (step(s, reg, Action::is_pass), ids)
}

#[test]
fn a_trigger_of_exactly_x_targets_asks_for_x() {
    let reg = registry();
    let (mut s, lands) = exact_enters(&reg, EXACT, 3);
    let pairs: Vec<Vec<ObjectId>> = subsets(&lands, 2).into_iter()
        .filter(|(x, _)| *x == 2).map(|(_, t)| t).collect();
    assert_eq!(prompted(&s, &reg), pairs);
    s = choose(s, &reg, &[lands[1], lands[2]]);
    s = settle(s, &reg);
    assert_eq!(lands.iter().map(|l| tapped(&s, *l)).collect::<Vec<_>>(), vec![false, true, true]);
}

/// CR 603.3d: with one land where two are needed the ability is removed
/// from the stack, and nobody is asked a question with no answer.
#[test]
fn a_trigger_of_exactly_x_targets_with_too_few_is_not_put_on_the_stack() {
    let reg = registry();
    let (s, _) = exact_enters(&reg, EXACT, 1);
    assert!(s.pending_choice.is_none(), "no prompt: {:?}", s.pending_choice);
    assert!(s.stack_is_empty());
}

/// A mode whose X targets cannot be had is not on offer.
#[test]
fn a_mode_of_exactly_x_targets_with_too_few_is_not_offered() {
    let reg = registry();
    let modes = |lands| {
        let (s, _) = exact_enters(&reg, MODAL, lands);
        match &s.pending_choice.as_ref().expect("a choice of mode").kind {
            ChoiceKind::ChooseTriggerMode { modes, .. } =>
                modes.iter().map(|(_, text)| text.clone()).collect::<Vec<_>>(),
            other => panic!("not a choice of mode: {other:?}"),
        }
    };
    assert_eq!(modes(3), vec!["tap two", "nothing"]);
    assert_eq!(modes(1), vec!["nothing"]);
}

/// A copy keeps its spell's X. With lands enough its controller picks X new
/// ones; with too few there is no prompt and the copy keeps what it had.
///
/// The original is cast for X = 2 with no targets, which the list offers
/// only because the cast sites do not yet read X (A1.5hc, not done). Once
/// they do, the one-land cast will not be on offer and this needs another
/// way to put the spell on the stack.
#[test]
fn a_copy_of_a_spell_with_x_targets_asks_only_when_x_can_be_had() {
    let reg = registry();
    for lands in [3usize, 1] {
        let mut s = table();
        let ids: Vec<ObjectId> = (0..lands).map(|_| put(&mut s, &reg, 1, Zone::Battlefield, LAND)).collect();
        let sweep = put(&mut s, &reg, 0, Zone::Hand(0), SWEEP);
        let copy = put(&mut s, &reg, 0, Zone::Hand(0), COPY);
        s.turn.active_player = 0;
        float(&mut s, ManaColor::Colorless, 2);
        s = step(s, &reg, |a| matches!(a, Action::CastSpell { object_id, x_value: Some(2), .. } if *object_id == sweep));
        s = step(s, &reg, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == copy));
        // The copying spell resolves; the copy goes on the stack.
        s = step(s, &reg, Action::is_pass);
        s = step(s, &reg, Action::is_pass);
        if lands == 3 {
            let pairs: Vec<Vec<ObjectId>> = subsets(&ids, 2).into_iter()
                .filter(|(x, _)| *x == 2).map(|(_, t)| t).collect();
            assert_eq!(prompted(&s, &reg), pairs);
        } else {
            assert!(s.pending_choice.is_none(), "no prompt: {:?}", s.pending_choice);
            assert_eq!(s.stack.len(), 2, "the spell and its copy");
        }
    }
}
