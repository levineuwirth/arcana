// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for Wave 12 (`fin` — Final Fantasy):
//! - Job Select Equipments (`Bard's Bow`, `Machinist's Arsenal`, `Black Mage's Rod`,
//!   `Dragoon's Lance`): CreateTokenAndAttach Hero token, attached_pt_per_match,
//!   attached_grant_triggered noncreature ping, controller-turn Flying
//! - `Dark Knight's Greatsword`: Equip—Pay 3 life (CR 119.4 gate, once-per-turn)
//! - `The Wind Crystal`: white spell discount, synchronous `.with_replacement` 2× life gain,
//!   activation granting Flying + Lifelink
//! - `The Earth Crystal`: green spell discount, `.with_replacement` 2× +1/+1 counters,
//!   `TargetCount::Between(1, 2)` distribution across 1 vs 2 targets
//! - Flashback-vs-copy distinction (`The Final Days`, `From Father to Son`, `Nibelheim Aflame`):
//!   cast from graveyard gets bonus, spell copy (`is_spell_copy`) does not
//! - `Genji Glove`: Double Strike static, untap + extra combat on first combat only
//!   (covers `behavioral_allowlist.txt` entry)
//! - `Shantotto, Tactician Magician`: `mana_spent()` +X/+0 and draw at >= 4
//! - `Queen Brahne`: Prowess + attack Wizard token with noncreature ping
//! - `Sorceress's Schemes`: graveyard instant/sorcery + exiled flashback targeting,
//!   cannot target itself on Flashback
//! - `Phoenix Down` & `Rydia's Return`: graveyard ownership (`owned_by(You)`) and modes
//! - `Clash of the Eikons`: multi-mode target offsets across all three modes `[0, 1, 2]`
//! - `Zidane, Tantalus Thief`: Threaten ETB + Treasure trigger when control reverts at End step,
//!   plus Treasure for the former controller when Zidane itself is stolen (`Wrangle`)
//! - `Adventurer's Airship` (Crew -> Artifact Creature + attack loot) & `Sleep Magic`
//!   (ETB tap, doesn't untap, sacrifices on damage)

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, CombatPhase, CombatState, DefendingEntity};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine;
use arcana_core::events::GameEvent;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::CardRegistry;
use arcana_core::stack::{ModeChoice, StackEntry};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetSelection};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn setup_phase(active: PlayerId, phase: Phase, step: Step) -> GameState {
    let mut s = GameState::new(2, 42);
    s.turn.active_player = active;
    s.turn.phase = phase;
    s.turn.step = step;
    s.priority.give_to(active);
    s
}

fn setup_main_phase(active: PlayerId) -> GameState {
    setup_phase(active, Phase::PreCombatMain, Step::Main)
}

fn add_mana(s: &mut GameState, player: PlayerId, color: ManaColor, count: usize) {
    for _ in 0..count {
        s.player_mut(player)
            .mana_pool
            .add(ManaUnit::plain(color, NULL_OBJECT_ID));
    }
}

fn put_card(
    s: &mut GameState,
    reg: &CardRegistry,
    owner: PlayerId,
    zone: Zone,
    cid: CardId,
) -> ObjectId {
    let id = s.allocate_object_id();
    let def = reg.get(cid).expect("card registered");
    let obj = GameObject::new(id, owner, zone, cid, def.base_characteristics.clone());
    s.objects.insert(obj);
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    } else if let Zone::Library(p) = zone {
        s.player_mut(p).library_top_to_bottom.push(id);
    }
    id
}

fn step_matching<F>(s: GameState, reg: &CardRegistry, pred: F, what: &str) -> GameState
where
    F: Fn(&Action) -> bool,
{
    let legal = legal_actions(&s, reg);
    let act = legal
        .iter()
        .find(|a| pred(a))
        .unwrap_or_else(|| {
            panic!(
                "missing legal action `{what}`; pending_choice={:?}, step={:?}, legal={:?}",
                s.pending_choice, s.turn.step, legal
            )
        })
        .clone();
    let (ns, _) = engine::step(s, act, reg);
    ns
}

fn pass_once(s: GameState, reg: &CardRegistry) -> GameState {
    step_matching(s, reg, |a| matches!(a, Action::PassPriority), "pass priority")
}

fn pass_until_stack_empty(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..48 {
        if s.pending_choice.is_some() || s.stack_size() == 0 {
            break;
        }
        s = pass_once(s, reg);
    }
    s
}

fn cast_and_resolve(mut s: GameState, reg: &CardRegistry, card_obj: ObjectId) -> GameState {
    s = step_matching(
        s,
        reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card_obj),
        "cast spell",
    );
    // Queen Brahne's prowess and her Wizard's ability: in the order offered.
    while let Some(first) = Catchup::new(false).missing(&s) { s = engine::step(s, first, reg).0; }
    pass_until_stack_empty(s, reg)
}

#[test]
fn job_select_equipments_attach_hero_and_apply_statics() {
    let mut reg = CardRegistry::new();
    let bard_cid = arcana_cards::fin::bard_s_bow::register(&mut reg);
    let mach_cid = arcana_cards::fin::machinist_s_arsenal::register(&mut reg);
    let rod_cid = arcana_cards::fin::black_mage_s_rod::register(&mut reg);
    let lance_cid = arcana_cards::fin::dragoon_s_lance::register(&mut reg);
    let insp_cid = arcana_cards::fin::auron_s_inspiration::register(&mut reg);
    let mut s = setup_main_phase(0);

    // 1. Cast Bard's Bow -> Job select creates 1/1 colorless Hero and attaches -> 3/3 Reach Bard.
    let bow_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), bard_cid);
    add_mana(&mut s, 0, ManaColor::Green, 3);
    s = cast_and_resolve(s, &reg, bow_hand);
    let bow_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == bard_cid)
        .expect("Bard's Bow on battlefield")
        .id;
    let hero1 = s
        .objects
        .get(bow_bf)
        .unwrap()
        .attached_to
        .expect("Bard's Bow attached to Hero");
    assert_eq!(s.computed_power(hero1), Some(3));
    assert_eq!(s.computed_toughness(hero1), Some(3));
    assert!(s.has_keyword(hero1, &KeywordAbility::Reach));
    let bard_sym = reg.interner().lookup("Bard").unwrap();
    assert!(s.characteristics_view(hero1).unwrap().subtypes.0.contains(&bard_sym));

    // 2. Cast Machinist's Arsenal -> now 2 artifacts you control (Bow + Arsenal), so Hero gets +4/+4 -> 5/5.
    let mach_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), mach_cid);
    add_mana(&mut s, 0, ManaColor::White, 5);
    s = cast_and_resolve(s, &reg, mach_hand);
    let mach_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == mach_cid)
        .unwrap()
        .id;
    let hero2 = s.objects.get(mach_bf).unwrap().attached_to.unwrap();
    assert_eq!(s.computed_power(hero2), Some(5));
    assert_eq!(s.computed_toughness(hero2), Some(5));

    // 3. Cast Black Mage's Rod -> attached Hero gets +1/+0 and pings opponent on noncreature spell.
    let rod_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), rod_cid);
    add_mana(&mut s, 0, ManaColor::Black, 2);
    s = cast_and_resolve(s, &reg, rod_hand);
    let rod_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == rod_cid)
        .unwrap()
        .id;
    let hero3 = s.objects.get(rod_bf).unwrap().attached_to.unwrap();
    assert_eq!(s.computed_power(hero3), Some(2));
    assert_eq!(s.computed_toughness(hero3), Some(1));

    let insp_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), insp_cid);
    add_mana(&mut s, 0, ManaColor::White, 3);
    let opp_life_before = s.player(1).life;
    s = cast_and_resolve(s, &reg, insp_hand);
    assert_eq!(s.player(1).life, opp_life_before - 1);

    // 4. Dragoon's Lance grants Flying on controller's turn, NOT on opponent's turn.
    let lance_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), lance_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);
    s = cast_and_resolve(s, &reg, lance_hand);
    let lance_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == lance_cid)
        .expect("Dragoon's Lance on battlefield")
        .id;
    let lance_hero = s.objects.get(lance_bf).unwrap().attached_to.unwrap();
    assert!(s.has_keyword(lance_hero, &KeywordAbility::Flying));
    s.turn.active_player = 1;
    assert!(!s.has_keyword(lance_hero, &KeywordAbility::Flying));
}

#[test]
fn dark_knights_greatsword_equip_life_gate_and_once_per_turn() {
    let mut reg = CardRegistry::new();
    let sword_cid = arcana_cards::fin::dark_knight_s_greatsword::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(0);

    let sword_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), sword_cid);
    let bear1 = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    let bear2 = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    add_mana(&mut s, 0, ManaColor::Black, 3);
    s = cast_and_resolve(s, &reg, sword_hand);
    let sword = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == sword_cid)
        .unwrap()
        .id;

    // At 2 life, CR 119.4 forbids paying 3 life -> no equip action legal.
    s.player_mut(0).life = 2;
    assert!(!legal_actions(&s, &reg).iter().any(|a| matches!(
        a,
        Action::ActivateAbility { source, .. } if *source == sword
    )));

    // At 10 life, equip bear1 -> life drops to 7, bear1 is 5/2 Knight.
    s.player_mut(0).life = 10;
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, targets, .. }
                if *source == sword && targets.targets == vec![TargetChoice::Object(bear1)]
        ),
        "equip bear1",
    );
    s = pass_until_stack_empty(s, &reg);
    assert_eq!(s.player(0).life, 7);
    assert_eq!(s.objects.get(sword).unwrap().attached_to, Some(bear1));
    assert_eq!(s.computed_power(bear1), Some(5));

    // Once per turn: cannot activate again to move to bear2 this turn.
    assert!(!legal_actions(&s, &reg).iter().any(|a| matches!(
        a,
        Action::ActivateAbility { source, targets, .. }
            if *source == sword && targets.targets == vec![TargetChoice::Object(bear2)]
    )));
}

#[test]
fn the_wind_crystal_discounts_doubles_life_and_grants_keywords() {
    let mut reg = CardRegistry::new();
    let wind_cid = arcana_cards::fin::the_wind_crystal::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let white_cid = arcana_cards::fin::magitek_armor::register(&mut reg); // {3}{W}
    let mut s = setup_main_phase(0);

    let wind_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), wind_cid);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    add_mana(&mut s, 0, ManaColor::White, 4);
    s = cast_and_resolve(s, &reg, wind_hand);
    let wind_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == wind_cid)
        .unwrap()
        .id;

    // Printed replacement installed synchronously: gaining 3 life becomes 6.
    let life_before = s.player(0).life;
    s.gain_life(0, 3);
    assert_eq!(s.player(0).life, life_before + 6);

    // White spell {3}{W} discounted by {1} -> castable for {2}{W} (3 mana total).
    let armor_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), white_cid);
    add_mana(&mut s, 0, ManaColor::White, 3);
    assert!(legal_actions(&s, &reg).iter().any(|a| matches!(
        a,
        Action::CastSpell { object_id, .. } if *object_id == armor_hand
    )));
    s.player_mut(0).mana_pool.clear();

    // Activate {4}{W}{W}, {T}: creatures you control gain flying and lifelink until end of turn.
    add_mana(&mut s, 0, ManaColor::White, 6);
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::ActivateAbility { source, .. } if *source == wind_bf),
        "activate Wind Crystal",
    );
    s = pass_until_stack_empty(s, &reg);
    assert!(s.has_keyword(bear, &KeywordAbility::Flying));
    assert!(s.has_keyword(bear, &KeywordAbility::Lifelink));
}

#[test]
fn the_earth_crystal_doubles_counters_across_one_or_two_targets() {
    let mut reg = CardRegistry::new();
    let earth_cid = arcana_cards::fin::the_earth_crystal::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(0);

    let earth_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), earth_cid);
    let b1 = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    let b2 = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    add_mana(&mut s, 0, ManaColor::Green, 4);
    s = cast_and_resolve(s, &reg, earth_hand);
    let earth_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == earth_cid)
        .unwrap()
        .id;

    // 1 target: 2 counters doubled -> 4 counters on b1.
    add_mana(&mut s, 0, ManaColor::Green, 6);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, targets, .. }
                if *source == earth_bf && targets.targets == vec![TargetChoice::Object(b1)]
        ),
        "activate Earth Crystal on 1 target",
    );
    s = pass_until_stack_empty(s, &reg);
    assert_eq!(s.objects.get(b1).unwrap().count_counters(CounterKind::PlusOnePlusOne), 4);
    assert_eq!(s.objects.get(b2).unwrap().count_counters(CounterKind::PlusOnePlusOne), 0);

    // Untap crystal and activate on 2 targets: 1 counter each doubled -> +2 each.
    s.objects.get_mut(earth_bf).unwrap().status.tapped = false;
    add_mana(&mut s, 0, ManaColor::Green, 6);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, targets, .. }
                if *source == earth_bf
                    && targets.targets.len() == 2
                    && targets.targets.contains(&TargetChoice::Object(b1))
                    && targets.targets.contains(&TargetChoice::Object(b2))
        ),
        "activate Earth Crystal on 2 targets",
    );
    s = pass_until_stack_empty(s, &reg);
    assert_eq!(s.objects.get(b1).unwrap().count_counters(CounterKind::PlusOnePlusOne), 6);
    assert_eq!(s.objects.get(b2).unwrap().count_counters(CounterKind::PlusOnePlusOne), 2);
}

#[test]
fn flashback_bonus_applies_to_graveyard_cast_but_not_spell_copy() {
    let mut reg = CardRegistry::new();
    let final_days_cid = arcana_cards::fin::the_final_days::register(&mut reg);
    let father_cid = arcana_cards::fin::from_father_to_son::register(&mut reg);
    let nibel_cid = arcana_cards::fin::nibelheim_aflame::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let airship_cid = arcana_cards::fin::adventurer_s_airship::register(&mut reg);

    // 1. The Final Days: 4 creatures in GY -> flashbacked creates 4 tapped tokens, copy creates 2.
    {
        let mut s = setup_main_phase(0);
        for _ in 0..4 {
            put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear_cid);
        }
        let fd_def = reg.get(final_days_cid).unwrap();
        let spell_fn = fd_def.spell_ability.as_ref().unwrap().effect;

        // Real cast from graveyard
        let real_id = put_card(&mut s, &reg, 0, Zone::Stack, final_days_cid);
        let mut entry = StackEntry::new_spell(
            real_id,
            0,
            final_days_cid,
            fd_def.base_characteristics.clone(),
            TargetSelection::new(),
            Vec::new(),
            None,
        );
        entry.cast_from_zone = Zone::Graveyard(0);
        let fx_real = spell_fn(&s, &entry, &reg);
        assert_eq!(fx_real.len(), 4, "flashbacked The Final Days must create 4 tokens");

        // Spell copy of the flashbacked spell
        let copy_id = put_card(&mut s, &reg, 0, Zone::Stack, final_days_cid);
        s.objects.get_mut(copy_id).unwrap().is_spell_copy = true;
        entry.id = copy_id;
        entry.source = copy_id;
        let fx_copy = spell_fn(&s, &entry, &reg);
        assert_eq!(fx_copy.len(), 2, "copy of flashbacked The Final Days must create 2 tokens");
    }

    // 2. From Father to Son: flashbacked -> TutorToBattlefield, copy -> TutorToHand.
    {
        let mut s = setup_main_phase(0);
        put_card(&mut s, &reg, 0, Zone::Library(0), airship_cid);
        let def = reg.get(father_cid).unwrap();
        let spell_fn = def.spell_ability.as_ref().unwrap().effect;

        let real_id = put_card(&mut s, &reg, 0, Zone::Stack, father_cid);
        let mut entry = StackEntry::new_spell(
            real_id,
            0,
            father_cid,
            def.base_characteristics.clone(),
            TargetSelection::new(),
            Vec::new(),
            None,
        );
        entry.cast_from_zone = Zone::Graveyard(0);
        let fx_real = spell_fn(&s, &entry, &reg);
        assert!(matches!(fx_real.as_slice(), [arcana_core::effects::Effect::TutorToBattlefield { .. }]));

        let copy_id = put_card(&mut s, &reg, 0, Zone::Stack, father_cid);
        s.objects.get_mut(copy_id).unwrap().is_spell_copy = true;
        entry.id = copy_id;
        entry.source = copy_id;
        let fx_copy = spell_fn(&s, &entry, &reg);
        assert!(matches!(fx_copy.as_slice(), [arcana_core::effects::Effect::TutorToHand { .. }]));
    }

    // 3. Nibelheim Aflame: flashbacked includes DrawCards(4), copy does not.
    {
        let mut s = setup_main_phase(0);
        let mine = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
        let _theirs = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        let def = reg.get(nibel_cid).unwrap();
        let spell_fn = def.spell_ability.as_ref().unwrap().effect;

        let real_id = put_card(&mut s, &reg, 0, Zone::Stack, nibel_cid);
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Object(mine));
        let mut entry = StackEntry::new_spell(
            real_id,
            0,
            nibel_cid,
            def.base_characteristics.clone(),
            targets,
            Vec::new(),
            None,
        );
        entry.cast_from_zone = Zone::Graveyard(0);
        let fx_real = spell_fn(&s, &entry, &reg);
        assert!(fx_real.iter().any(|e| matches!(e, arcana_core::effects::Effect::DrawCards { count: 4, .. })));

        let copy_id = put_card(&mut s, &reg, 0, Zone::Stack, nibel_cid);
        s.objects.get_mut(copy_id).unwrap().is_spell_copy = true;
        entry.id = copy_id;
        entry.source = copy_id;
        let fx_copy = spell_fn(&s, &entry, &reg);
        assert!(!fx_copy.iter().any(|e| matches!(e, arcana_core::effects::Effect::DrawCards { .. })));
    }
}

#[test]
fn genji_glove_grants_double_strike_untaps_and_adds_one_extra_combat() {
    let mut reg = CardRegistry::new();
    let glove_cid = arcana_cards::fin::genji_glove::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(0);
    let glove_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), glove_cid);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    add_mana(&mut s, 0, ManaColor::Colorless, 8);
    s = cast_and_resolve(s, &reg, glove_hand);
    let glove = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == glove_cid)
        .unwrap()
        .id;
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, targets, .. }
                if *source == glove && targets.targets == vec![TargetChoice::Object(bear)]
        ),
        "equip Genji Glove to bear",
    );
    s = pass_until_stack_empty(s, &reg);
    assert!(s.has_keyword(bear, &KeywordAbility::DoubleStrike));

    // Move into first combat DeclareAttackers.
    s.turn.phase = Phase::Combat;
    s.turn.step = Step::DeclareAttackers;
    s.priority.give_to(0);
    s.emit(GameEvent::PhaseBegins { phase: Phase::Combat });

    // Attack in first combat: Genji Glove triggers -> untaps bear + adds 1 extra combat phase.
    s.combat = Some(CombatState {
        phase: CombatPhase::DeclareAttackers,
        ..CombatState::default()
    });
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::DeclareAttackers { attackers }
                if attackers == &[AttackerDeclaration {
                    attacker: bear,
                    defending: DefendingEntity::Player(1),
                }]
        ),
        "declare bear attacker",
    );
    assert!(s.objects.get(bear).unwrap().status.tapped);
    assert_eq!(s.stack_size(), 1, "Genji Glove trigger must be on stack");
    s = pass_until_stack_empty(s, &reg);
    assert!(!s.objects.get(bear).unwrap().status.tapped, "Genji Glove must untap attacker");
    assert_eq!(s.turn.extra_combats, 1, "Genji Glove must schedule 1 additional combat phase");

    // Second combat phase of the same turn: intervening-if is false -> no trigger!
    s.emit(GameEvent::PhaseBegins { phase: Phase::Combat });
    s.turn.phase = Phase::Combat;
    s.turn.step = Step::DeclareAttackers;
    s.priority.give_to(0);
    s.combat = Some(CombatState {
        phase: CombatPhase::DeclareAttackers,
        ..CombatState::default()
    });
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::DeclareAttackers { attackers }
                if attackers == &[AttackerDeclaration {
                    attacker: bear,
                    defending: DefendingEntity::Player(1),
                }]
        ),
        "declare bear attacker in 2nd combat",
    );
    assert_eq!(s.stack_size(), 0, "Genji Glove must not trigger in second combat phase");
    assert_eq!(s.turn.extra_combats, 1);
}

#[test]
fn shantotto_scales_with_mana_spent_and_draws_at_four() {
    let mut reg = CardRegistry::new();
    let shan_cid = arcana_cards::fin::shantotto_tactician_magician::register(&mut reg);
    let bolt_cid = arcana_cards::lea::lightning_bolt::register(&mut reg);
    let eject_cid = arcana_cards::fin::eject::register(&mut reg);
    let mut s = setup_main_phase(0);

    let shan = put_card(&mut s, &reg, 0, Zone::Battlefield, shan_cid);
    put_card(&mut s, &reg, 0, Zone::Library(0), bolt_cid);
    let bolt = put_card(&mut s, &reg, 0, Zone::Hand(0), bolt_cid);
    let eject = put_card(&mut s, &reg, 0, Zone::Hand(0), eject_cid);

    // Cast 1-mana Lightning Bolt -> Shantotto becomes 1/4, no card drawn.
    add_mana(&mut s, 0, ManaColor::Red, 1);
    let hand_before = s.objects.objects_in_zone(Zone::Hand(0)).count();
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == bolt),
        "cast Bolt",
    );
    s = pass_until_stack_empty(s, &reg);
    assert_eq!(s.computed_power(shan), Some(1));
    assert_eq!(s.objects.objects_in_zone(Zone::Hand(0)).count(), hand_before - 1);

    // Cast 4-mana Eject targeting Shantotto -> Shantotto trigger resolves first (+4/+0 -> 5/4 + draw 1!).
    add_mana(&mut s, 0, ManaColor::Blue, 4);
    let hand_before_2 = s.objects.objects_in_zone(Zone::Hand(0)).count();
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == eject && targets.targets == vec![TargetChoice::Object(shan)]
        ),
        "cast Eject",
    );
    // Resolve Shantotto's trigger only (top of stack).
    s = pass_once(s, &reg);
    s = pass_once(s, &reg);
    assert_eq!(s.computed_power(shan), Some(5));
    assert_eq!(
        s.objects.objects_in_zone(Zone::Hand(0)).count(),
        hand_before_2, // -1 cast Eject, +1 Shantotto draw
        "Shantotto must draw a card when X >= 4"
    );
}

#[test]
fn queen_brahne_prowess_and_wizard_token_ping() {
    let mut reg = CardRegistry::new();
    let queen_cid = arcana_cards::fin::queen_brahne::register(&mut reg);
    let insp_cid = arcana_cards::fin::auron_s_inspiration::register(&mut reg);
    let mut s = setup_phase(0, Phase::Combat, Step::DeclareAttackers);

    let queen = put_card(&mut s, &reg, 0, Zone::Battlefield, queen_cid);
    let insp = put_card(&mut s, &reg, 0, Zone::Hand(0), insp_cid);

    s.combat = Some(CombatState {
        phase: CombatPhase::DeclareAttackers,
        ..CombatState::default()
    });
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::DeclareAttackers { attackers }
                if attackers == &[AttackerDeclaration {
                    attacker: queen,
                    defending: DefendingEntity::Player(1),
                }]
        ),
        "attack with Queen Brahne",
    );
    s = pass_until_stack_empty(s, &reg);

    // 0/1 black Wizard token created.
    let wiz_sym = reg.interner().lookup("Wizard").unwrap();
    let wizard = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.is_token && o.characteristics.subtypes.0.contains(&wiz_sym))
        .expect("Wizard token created")
        .id;
    assert_eq!(s.computed_power(wizard), Some(0));
    assert_eq!(s.computed_toughness(wizard), Some(1));

    // Cast Auron's Inspiration (+2/+0 to attacking creatures) -> Queen Brahne gets
    // Prowess (+1/+1) + Auron's Inspiration (+2/+0) = 5/2, and Wizard pings opponent for 1.
    add_mana(&mut s, 0, ManaColor::White, 3);
    let opp_life = s.player(1).life;
    s = cast_and_resolve(s, &reg, insp);
    assert_eq!(s.computed_power(queen), Some(5));
    assert_eq!(s.computed_toughness(queen), Some(2));
    assert_eq!(s.player(1).life, opp_life - 1);
}

#[test]
fn sorceress_schemes_excludes_self_on_flashback_and_returns_gy_or_exile_flashback() {
    let mut reg = CardRegistry::new();
    let schemes_cid = arcana_cards::fin::sorceress_s_schemes::register(&mut reg);
    let bolt_cid = arcana_cards::lea::lightning_bolt::register(&mut reg);
    let laguna_cid = arcana_cards::fin::dreams_of_laguna::register(&mut reg);
    let mut s = setup_main_phase(0);

    // 1. Only Sorceress's Schemes in GY -> cannot flash back targeting itself!
    let schemes_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), schemes_cid);
    add_mana(&mut s, 0, ManaColor::Red, 5);
    assert!(
        !legal_actions(&s, &reg).iter().any(|a| matches!(
            a,
            Action::CastSpell { object_id, .. } if *object_id == schemes_gy
        )),
        "Sorceress's Schemes must NOT target itself during Flashback"
    );

    // 2. Add exiled flashback card you own -> now legal to flash back and return it + add {R}.
    let exiled_fb = put_card(&mut s, &reg, 0, Zone::Exile, laguna_cid);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == schemes_gy && targets.targets == vec![TargetChoice::Object(exiled_fb)]
        ),
        "flashback Sorceress's Schemes targeting exiled flashback card",
    );
    s = pass_until_stack_empty(s, &reg);
    assert!(
        s.objects
            .objects_in_zone(Zone::Hand(0))
            .any(|o| o.card_id == laguna_cid),
        "exiled flashback card returned to hand"
    );
    assert_eq!(s.player(0).mana_pool.total(), 1, "must add {{R}}");

    // 3. Cast from hand targeting instant in GY -> returns it to hand + adds {R}.
    let bolt_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), bolt_cid);
    let schemes_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), schemes_cid);
    s.player_mut(0).mana_pool.clear();
    add_mana(&mut s, 0, ManaColor::Red, 4);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == schemes_hand && targets.targets == vec![TargetChoice::Object(bolt_gy)]
        ),
        "cast Sorceress's Schemes targeting GY instant",
    );
    s = pass_until_stack_empty(s, &reg);
    assert!(s.objects.objects_in_zone(Zone::Hand(0)).any(|o| o.card_id == bolt_cid));
    assert_eq!(s.player(0).mana_pool.total(), 1);
}

#[test]
fn phoenix_down_and_rydias_return_respect_graveyard_ownership() {
    let mut reg = CardRegistry::new();
    let pd_cid = arcana_cards::fin::phoenix_down::register(&mut reg);
    let rr_cid = arcana_cards::fin::rydia_s_return::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let behemoth_cid = arcana_cards::fin::coliseum_behemoth::register(&mut reg); // CMC 7
    let mut s = setup_main_phase(0);

    let pd = put_card(&mut s, &reg, 0, Zone::Battlefield, pd_cid);
    let opp_bear_gy = put_card(&mut s, &reg, 1, Zone::Graveyard(1), bear_cid);
    let big_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), behemoth_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);

    // Cannot target opponent's GY creature or own CMC-7 creature.
    assert!(!legal_actions(&s, &reg).iter().any(|a| matches!(
        a,
        Action::ActivateAbility { source, targets, .. }
            if *source == pd
                && (targets.targets == vec![TargetChoice::Object(opp_bear_gy)]
                    || targets.targets == vec![TargetChoice::Object(big_gy)])
    )));

    // Add own Grizzly Bears to GY -> legal, exiles Phoenix Down and reanimates Bear tapped.
    let my_bear_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear_cid);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, targets, .. }
                if *source == pd && targets.targets == vec![TargetChoice::Object(my_bear_gy)]
        ),
        "activate Phoenix Down reanimate",
    );
    s = pass_until_stack_empty(s, &reg);
    assert!(s.objects.objects_in_zone(Zone::Exile).any(|o| o.card_id == pd_cid));
    let reanimated = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == bear_cid && o.controller == 0)
        .expect("Bear reanimated");
    assert!(reanimated.status.tapped);

    // Rydia's Return mode 1 can target own big_gy, NEVER opp_bear_gy.
    let rr = put_card(&mut s, &reg, 0, Zone::Hand(0), rr_cid);
    add_mana(&mut s, 0, ManaColor::Green, 5);
    let legal = legal_actions(&s, &reg);
    assert!(legal.iter().any(|a| matches!(
        a,
        Action::CastSpell { object_id, modes, targets, .. }
            if *object_id == rr
                && modes == &vec![ModeChoice::new(vec![1])]
                && targets.targets == vec![TargetChoice::Object(big_gy)]
    )));
    assert!(!legal.iter().any(|a| matches!(
        a,
        Action::CastSpell { object_id, targets, .. }
            if *object_id == rr && targets.targets.contains(&TargetChoice::Object(opp_bear_gy))
    )));
}

#[test]
fn clash_of_the_eikons_all_three_modes_target_offsets() {
    let mut reg = CardRegistry::new();
    let clash_cid = arcana_cards::fin::clash_of_the_eikons::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    // Any Saga in catalog (e.g. dom/history_of_benalia)
    let saga_cid = arcana_cards::dom::history_of_benalia::register(&mut reg);
    let mut s = setup_main_phase(0);

    let clash = put_card(&mut s, &reg, 0, Zone::Hand(0), clash_cid);
    let my_bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    let saga1 = put_card(&mut s, &reg, 0, Zone::Battlefield, saga_cid);
    let saga2 = put_card(&mut s, &reg, 0, Zone::Battlefield, saga_cid);
    s.objects.get_mut(saga1).unwrap().add_counters(CounterKind::Lore, 2);
    s.objects.get_mut(saga2).unwrap().add_counters(CounterKind::Lore, 1);

    add_mana(&mut s, 0, ManaColor::Green, 1);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == clash
                    && modes == &vec![ModeChoice::new(vec![0, 1, 2])]
                    && targets.targets == vec![
                        TargetChoice::Object(my_bear),
                        TargetChoice::Object(opp_bear),
                        TargetChoice::Object(saga1),
                        TargetChoice::Object(saga2),
                    ]
        ),
        "cast Clash of the Eikons with all 3 modes",
    );
    s = pass_until_stack_empty(s, &reg);

    // Mode 0: both 2/2 Bears fought and died.
    assert!(s.objects.objects_in_zone(Zone::Battlefield).all(|o| o.card_id != bear_cid));
    // Mode 1: removed 1 lore counter from saga1 (2 -> 1).
    assert_eq!(s.objects.get(saga1).unwrap().count_counters(CounterKind::Lore), 1);
    // Mode 2: added 1 lore counter to saga2 (1 -> 2).
    assert_eq!(s.objects.get(saga2).unwrap().count_counters(CounterKind::Lore), 2);
}

#[test]
fn zidane_threatens_and_creates_treasure_when_control_reverts() {
    let mut reg = CardRegistry::new();
    let zidane_cid = arcana_cards::fin::zidane_tantalus_thief::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(0);

    let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    s.objects.get_mut(opp_bear).unwrap().status.tapped = true;
    let zidane_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), zidane_cid);
    add_mana(&mut s, 0, ManaColor::Red, 4);
    add_mana(&mut s, 0, ManaColor::White, 1);

    // Cast Zidane -> ETB targets opp_bear.
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == zidane_hand),
        "cast Zidane",
    );
    // Resolve Zidane creature spell -> ETB target choice prompted.
    s = pass_once(s, &reg);
    s = pass_once(s, &reg);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection },
                ..
            } if selection.targets == vec![TargetChoice::Object(opp_bear)]
        ),
        "target opp_bear with Zidane ETB",
    );
    s = pass_until_stack_empty(s, &reg);

    assert_eq!(s.objects.get(opp_bear).unwrap().controller, 0);
    assert!(!s.objects.get(opp_bear).unwrap().status.tapped);
    assert!(s.has_keyword(opp_bear, &KeywordAbility::Haste));
    assert!(s.has_keyword(opp_bear, &KeywordAbility::Lifelink));

    // Advance to End step -> ChangeControlEot reverts opp_bear to player 1 -> Zidane creates Treasure!
    let mut reached_end = false;
    for _ in 0..64 {
        if s.turn.step == Step::End && s.stack_size() == 0 && s.objects.get(opp_bear).unwrap().controller == 1 {
            reached_end = true;
            break;
        }
        let legal = legal_actions(&s, &reg);
        let act = if let Some(p) = legal.iter().find(|a| matches!(a, Action::PassPriority)) {
            p.clone()
        } else if let Some(d) = legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())) {
            d.clone()
        } else {
            legal[0].clone()
        };
        let (ns, _) = engine::step(s, act, &reg);
        s = ns;
    }
    assert!(reached_end, "must reach End step and revert control");
    assert!(
        s.objects
            .objects_in_zone(Zone::Battlefield)
            .any(|o| o.controller == 0 && o.commodity == Some(arcana_core::effects::CommodityToken::Treasure)),
        "Zidane must create a Treasure token when opponent regains control of the threatened creature"
    );
}

#[test]
fn zidane_creates_treasure_for_former_controller_when_zidane_is_stolen() {
    let mut reg = CardRegistry::new();
    let zidane_cid = arcana_cards::fin::zidane_tantalus_thief::register(&mut reg);
    let wrangle_cid = arcana_cards::aer::wrangle::register(&mut reg);
    let mut s = setup_main_phase(1);

    let zidane = put_card(&mut s, &reg, 0, Zone::Battlefield, zidane_cid);
    let wrangle = put_card(&mut s, &reg, 1, Zone::Hand(1), wrangle_cid);
    add_mana(&mut s, 1, ManaColor::Red, 2);

    // Opponent (player 1) casts Wrangle stealing player 0's Zidane (power 3 <= 4).
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == wrangle && targets.targets == vec![TargetChoice::Object(zidane)]
        ),
        "cast Wrangle targeting Zidane",
    );
    s = pass_until_stack_empty(s, &reg);

    assert_eq!(s.objects.get(zidane).unwrap().controller, 1);
    let p0_treasures = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| {
            o.controller == 0
                && o.commodity == Some(arcana_core::effects::CommodityToken::Treasure)
        })
        .count();
    let p1_treasures = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| {
            o.controller == 1
                && o.commodity == Some(arcana_core::effects::CommodityToken::Treasure)
        })
        .count();
    assert_eq!(p0_treasures, 1, "former controller (P0) must get 1 Treasure when Zidane is stolen");
    assert_eq!(p1_treasures, 0, "thief (P1) must NOT get the Treasure");
}

#[test]
fn adventurers_airship_crew_and_sleep_magic_damage_sacrifice() {
    let mut reg = CardRegistry::new();
    let ship_cid = arcana_cards::fin::adventurer_s_airship::register(&mut reg);
    let sleep_cid = arcana_cards::fin::sleep_magic::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let bolt_cid = arcana_cards::lea::lightning_bolt::register(&mut reg);
    let mut s = setup_main_phase(0);

    // Adventurer's Airship Crew 2 -> becomes Artifact Creature.
    let ship = put_card(&mut s, &reg, 0, Zone::Battlefield, ship_cid);
    let _bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    assert!(!s.is_creature_now(ship));
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::ActivateAbility { source, .. } if *source == ship),
        "crew Adventurer's Airship",
    );
    s = pass_until_stack_empty(s, &reg);
    let cv = s.characteristics_view(ship).unwrap();
    assert!(cv.types.is_artifact() && cv.types.is_creature());

    // Sleep Magic: enchants opponent's creature, taps it on ETB, sacrifices itself on damage.
    let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    let sleep_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), sleep_cid);
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == sleep_hand && targets.targets == vec![TargetChoice::Object(opp_bear)]
        ),
        "cast Sleep Magic on opp_bear",
    );
    s = pass_until_stack_empty(s, &reg);
    assert!(s.objects.get(opp_bear).unwrap().status.tapped, "Sleep Magic ETB taps host");
    let sleep_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == sleep_cid)
        .expect("Sleep Magic on battlefield")
        .id;

    // Deal damage to opp_bear via Lightning Bolt (put a +1/+1 counter on bear so it survives 3 dmg?
    // Or simpler: put 2 +1/+1 counters on opp_bear so it's 4/4, bolt deals 3 -> Sleep Magic sacrifices itself
    // from damage trigger rather than SBA!).
    s.objects.get_mut(opp_bear).unwrap().add_counters(CounterKind::PlusOnePlusOne, 2);
    let bolt = put_card(&mut s, &reg, 0, Zone::Hand(0), bolt_cid);
    add_mana(&mut s, 0, ManaColor::Red, 1);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == bolt
                    && targets.targets
                        == vec![TargetChoice::ObjectOrPlayer(arcana_core::targets::ObjectOrPlayer::Object(opp_bear))]
        ),
        "bolt opp_bear",
    );
    s = pass_until_stack_empty(s, &reg);
    assert!(s.objects.get(opp_bear).unwrap().zone == Zone::Battlefield, "4/4 bear survives 3 damage");
    let still_on_bf = s
        .objects
        .get(sleep_bf)
        .is_some_and(|o| o.zone == Zone::Battlefield);
    assert!(!still_on_bf, "Sleep Magic must sacrifice itself when enchanted creature takes damage");
}
