// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cards whose condition is about what happened earlier: this turn, last turn,
//! or in this combat. Each is put where its ability works, something happens,
//! and the ability triggers or not (CR 603.4).

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, BlockerDeclaration, DefendingEntity};
use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::{DamageTarget, MoveCause};
use arcana_core::layers::Duration;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;
use std::collections::BTreeSet;

/// A 2/2 with no abilities, a land, an artifact creature and a Wizard.
const BEAR: &str = "Grizzly Bears";
const FOREST: &str = "Forest";
const THOPTER: &str = "Ornithopter";
const WIZARD: &str = "Fissure Wizard";

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    for register in [
        arcana_cards::a25::dark_ritual::register,
        arcana_cards::a25::erg_raiders::register,
        arcana_cards::afr::death_priest_of_myrkul::register,
        arcana_cards::afr::eccentric_apprentice::register,
        arcana_cards::afr::loyal_warhound::register,
        arcana_cards::afr::minion_of_the_mighty::register,
        arcana_cards::afr::wandering_troubadour::register,
        arcana_cards::all::fyndhorn_druid::register,
        arcana_cards::blb::waterspout_warden::register,
        arcana_cards::blc::rapid_augmenter::register,
        arcana_cards::c19::anje_falkenrath::register,
        arcana_cards::c20::glademuse::register,
        arcana_cards::c20::majestic_myriarch::register,
        arcana_cards::clb::firkraag_cunning_instigator::register,
        arcana_cards::clb::guildsworn_prowler::register,
        arcana_cards::clb::lulu_loyal_hollyphant::register,
        arcana_cards::clb::pegasus_guardian_rescue_the_foal::register,
        arcana_cards::clu::syndicate_heavy::register,
        arcana_cards::clu::unruly_krasis::register,
        arcana_cards::cmm::shirei_shizo_s_caretaker::register,
        arcana_cards::cmr::first_response::register,
        arcana_cards::dmc::o_kagachi_vengeful_kami::register,
        arcana_cards::dmc::xira_the_golden_sting::register,
        arcana_cards::dmr::ornithopter::register,
        arcana_cards::dmr::wild_dogs::register,
        arcana_cards::dmu::raff_weatherlight_stalwart::register,
        arcana_cards::dom::mox_amber::register,
        arcana_cards::dsk::enduring_innocence::register,
        arcana_cards::ecc::blowfly_infestation::register,
        arcana_cards::ecl::wary_farmer::register,
        arcana_cards::eoe::insatiable_skittermaw::register,
        arcana_cards::eoe::interceptor_mechan::register,
        arcana_cards::eoe::kavaron_skywarden::register,
        arcana_cards::exo::zealots_en_dal::register,
        arcana_cards::fdn::wardens_of_the_cycle::register,
        arcana_cards::fic::gau_feral_youth::register,
        arcana_cards::fic::lord_jyscal_guado::register,
        arcana_cards::fic::y_shtola_night_s_blessed::register,
        arcana_cards::fin::serah_farron_crystallized_serah::register,
        arcana_cards::ice::seizures::register,
        arcana_cards::ima::angelic_accord::register,
        arcana_cards::jmp::lightning_phoenix::register,
        arcana_cards::lci::preacher_of_the_schism::register,
        arcana_cards::lea::forest::register,
        arcana_cards::lea::grizzly_bears::register,
        arcana_cards::lea::llanowar_elves::register,
        arcana_cards::lrw::faerie_tauntings::register,
        arcana_cards::ltc::gwaihir_greatest_of_the_eagles::register,
        arcana_cards::ltr::elanor_gardner::register,
        arcana_cards::m14::guardian_of_the_ages::register,
        arcana_cards::m14::witchstalker::register,
        arcana_cards::m15::feast_on_the_fallen::register,
        arcana_cards::m20::knight_of_the_ebon_legion::register,
        arcana_cards::m21::basri_s_lieutenant::register,
        arcana_cards::mat::samut_vizier_of_naktamun::register,
        arcana_cards::me3::rasputin_dreamweaver::register,
        arcana_cards::me4::urza_s_miter::register,
        arcana_cards::mh2::glorious_enforcer::register,
        arcana_cards::mh3::conduit_goblin::register,
        arcana_cards::mic::liliana_s_devotee::register,
        arcana_cards::moc::acclaimed_contender::register,
        arcana_cards::mom::botanical_brawler::register,
        arcana_cards::mom::fairgrounds_trumpeter::register,
        arcana_cards::ncc::angelic_sleuth::register,
        arcana_cards::ody::mad_dog::register,
        arcana_cards::onc::contaminant_grafter::register,
        arcana_cards::one::malcator_purity_overseer::register,
        arcana_cards::ons::thoughtbound_primoc::register,
        arcana_cards::rex::compy_swarm::register,
        arcana_cards::rix::paladin_of_atonement::register,
        arcana_cards::s40k::lictor::register,
        arcana_cards::snc::celestial_regulator::register,
        arcana_cards::soc::relic_retriever::register,
        arcana_cards::som::tunnel_ignus::register,
        arcana_cards::tdc::scourge_of_the_throne::register,
        arcana_cards::tdm::host_of_the_hereafter::register,
        arcana_cards::tmt::lord_dregg_insect_invader::register,
        arcana_cards::tor::fiery_temper::register,
        arcana_cards::vow::courier_bat::register,
        arcana_cards::vow::skulking_killer::register,
        arcana_cards::who::thijarian_witness::register,
        arcana_cards::woe::discerning_financier::register,
        arcana_cards::woe::lady_of_laughter::register,
        arcana_cards::woe::tenacious_tomeseeker::register,
        arcana_cards::znr::fissure_wizard::register,
    ] {
        register(&mut reg);
    }
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    let mut object = GameObject::new(id, owner, zone, card, chars);
    if let Some(back) = reg.get(card).unwrap().alternate_face.as_ref().and_then(|a| a.as_transform()) {
        object.back_face_characteristics = Some(back.characteristics.clone());
    }
    s.objects.insert(object);
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// `p`'s first main phase, libraries stocked with Forests.
fn turn_of(reg: &CardRegistry, p: PlayerId) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.active_player = p;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] { for _ in 0..10 { put(&mut s, reg, p, Zone::Library(p), FOREST); } }
    s.priority.give_to(p);
    s
}

/// A permanent that has been there since before this turn.
fn has(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    put(s, reg, p, Zone::Battlefield, name)
}

/// `name` enters the battlefield under `p`'s control, uncast.
fn enters(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = put(s, reg, p, Zone::Hand(p), name);
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("it enters")
}

fn dies(s: &mut GameState, id: ObjectId) {
    Effect::DestroyPermanent { target: id }.execute(s);
}

/// A permanent of `p`'s goes to the graveyard.
fn loses_a(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) {
    let id = has(s, reg, p, name);
    Effect::SacrificePermanent { target: id }.execute(s);
}

fn hurt(s: &mut GameState, p: PlayerId, amount: u32) {
    Effect::DealDamage { source: NULL_OBJECT_ID, target: DamageTarget::Player(p), amount }.execute(s);
}

fn gains(s: &mut GameState, p: PlayerId, amount: u32) { Effect::GainLife { player: p, amount }.execute(s) }

fn plus(s: &mut GameState, id: ObjectId, count: u32) {
    Effect::AddCounters { target: id, kind: CounterKind::PlusOnePlusOne, count }.execute(s);
}

fn counters(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).map_or(0, |o| o.count_counters(CounterKind::PlusOnePlusOne))
}

fn hand(s: &GameState, p: PlayerId) -> u32 { script::hand_size(s, p) }

fn on_the_battlefield(s: &GameState, reg: &CardRegistry, name: &str) -> Option<ObjectId> {
    let card = reg.card_id_by_name(name).expect("a registered card");
    s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == card).map(|o| o.id)
}

fn tokens(s: &GameState, p: PlayerId) -> usize {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token && o.controller == p).count()
}

fn mana(s: &mut GameState, p: PlayerId) {
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(p).mana_pool.add_mana(color, 5, 0);
    }
}

/// One step: say yes, else pass, attack and block with nothing, else give the
/// longest answer there is.
fn go_on(s: GameState, reg: &CardRegistry) -> GameState {
    let acts = legal_actions(&s, reg);
    let act = acts.iter()
        .find(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::YesNo { answer: true } | ChoiceResponse::PayOrDecline { pay: true }
                | ChoiceResponse::OptionalCost { pay: true }, .. }))
        .or_else(|| acts.iter().find(|a| a.is_pass()))
        .or_else(|| acts.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())
            || matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty())))
        .or_else(|| acts.iter().max_by_key(|a| format!("{a:?}").len()))
        .expect("an action").clone();
    engine::step(s, act, reg).0
}

/// The abilities of `source` now on the stack.
fn abilities_of(s: &GameState, source: ObjectId) -> impl Iterator<Item = ObjectId> + '_ {
    s.stack.iter().filter(move |e| e.source == source
        && matches!(e.kind, StackEntryKind::TriggeredAbility { .. })).map(|e| e.id)
}

/// Play on until `stop`, and count the abilities of `source` that triggered.
fn play_until(
    mut s: GameState, reg: &CardRegistry, source: ObjectId, stop: impl Fn(&GameState) -> bool,
) -> (GameState, usize) {
    let mut seen = BTreeSet::new();
    for _ in 0..400 {
        seen.extend(abilities_of(&s, source));
        if s.pending_choice.is_none() && s.stack_is_empty() && stop(&s) { return (s, seen.len()); }
        s = go_on(s, reg);
    }
    panic!("never reached");
}

/// Let what has happened trigger, and resolve it all. Somebody has to act first.
fn settle(s: GameState, reg: &CardRegistry, source: ObjectId) -> (GameState, usize) {
    let s = go_on(s, reg);
    play_until(s, reg, source, |_| true)
}

/// Take the action `want` describes, passing until there is one.
fn act(mut s: GameState, reg: &CardRegistry, want: impl Fn(&Action) -> bool) -> GameState {
    for _ in 0..60 {
        if let Some(a) = legal_actions(&s, reg).iter().find(|a| want(a)) {
            return engine::step(s, a.clone(), reg).0;
        }
        s = go_on(s, reg);
    }
    panic!("never offered");
}

/// The active player attacks the other with exactly `with`.
fn attack(s: GameState, reg: &CardRegistry, with: &[ObjectId]) -> GameState {
    let defending = DefendingEntity::Player(1 - s.turn.active_player);
    act(s, reg, |a| matches!(a, Action::DeclareAttackers { attackers } if attackers.len() == with.len()
        && with.iter().all(|&w| attackers.contains(&AttackerDeclaration { attacker: w, defending: defending.clone() }))))
}

fn block(s: GameState, reg: &CardRegistry, blocker: ObjectId, blocking: ObjectId) -> GameState {
    act(s, reg, |a| matches!(a, Action::DeclareBlockers { blockers }
        if *blockers == [BlockerDeclaration { blocker, blocking }]))
}

fn combat_is_over(s: &GameState) -> bool { s.turn.phase == Phase::PostCombatMain }

type Happens = fn(&mut GameState, &CardRegistry, ObjectId);

/// One ability with a condition: player 0 has `card` in `zone`, one of the two
/// things happens in player 0's main phase, and play goes on for `turns`.
struct Case {
    card: &'static str,
    zone: Zone,
    turns: u32,
    no: Happens,
    yes: Happens,
}

const fn this_turn(card: &'static str, no: Happens, yes: Happens) -> Case {
    Case { card, zone: Zone::Battlefield, turns: 1, no, yes }
}

/// The condition is about the turn before, or about each upkeep.
const fn later(card: &'static str, turns: u32, no: Happens, yes: Happens) -> Case {
    Case { card, zone: Zone::Battlefield, turns, no, yes }
}

fn nothing(_: &mut GameState, _: &CardRegistry, _: ObjectId) {}
fn a_land_goes(s: &mut GameState, reg: &CardRegistry, _: ObjectId) { loses_a(s, reg, 0, FOREST) }
fn a_creature_dies(s: &mut GameState, reg: &CardRegistry, _: ObjectId) { loses_a(s, reg, 1, BEAR) }
fn a_card_leaves(s: &mut GameState, reg: &CardRegistry, p: PlayerId) {
    let card = put(s, reg, p, Zone::Graveyard(p), BEAR);
    s.move_object_to_zone(card, Zone::Exile, MoveCause::SpellResolution);
}

const CASES: &[Case] = &[
    this_turn("Kavaron Skywarden", a_land_goes, a_creature_dies),
    this_turn("Gau, Feral Youth", |s, r, _| a_card_leaves(s, r, 1), |s, r, _| a_card_leaves(s, r, 0)),
    this_turn("Relic Retriever", |s, r, _| a_card_leaves(s, r, 1), |s, r, _| a_card_leaves(s, r, 0)),
    this_turn("Fairgrounds Trumpeter",
        |s, r, _| { let id = has(s, r, 1, BEAR); plus(s, id, 1) },
        |s, r, _| { let id = has(s, r, 0, BEAR); plus(s, id, 1) }),
    // Two doses of damage add up, and life paid is no damage.
    Case { card: "Lightning Phoenix", zone: Zone::Graveyard(0), turns: 1,
        no: |s, _, _| { hurt(s, 1, 2); Effect::LoseLife { player: 1, amount: 5 }.execute(s) },
        yes: |s, _, _| { hurt(s, 1, 2); hurt(s, 1, 1) } },
    later("First Response", 2, |s, _, _| hurt(s, 1, 1), |s, _, _| hurt(s, 0, 1)),
    later("Paladin of Atonement", 2, nothing, |s, _, _| hurt(s, 0, 1)),
    later("Feast on the Fallen", 2, |s, _, _| hurt(s, 0, 1), |s, r, _| { has(s, r, 0, BEAR); hurt(s, 1, 1) }),
    later("Zealots en-Dal", 3, |s, r, _| { has(s, r, 0, BEAR); }, |s, r, _| { has(s, r, 0, FOREST); has(s, r, 1, BEAR); }),
    later("Rasputin Dreamweaver", 3,
        // Tapped on the opponent's turn, it is untapped only after its
        // controller's turn has begun.
        |s, _, id| { s.objects.get_mut(id).unwrap().status.tapped = true; }, nothing),
    // Life gained and lost: the total counts, and four is not three.
    this_turn("Angelic Accord", |s, _, _| gains(s, 0, 3), |s, _, _| { gains(s, 0, 3); gains(s, 0, 1) }),
    this_turn("Syndicate Heavy", |s, _, _| { gains(s, 0, 3); gains(s, 1, 4) }, |s, _, _| gains(s, 0, 4)),
    this_turn("Gwaihir, Greatest of the Eagles", |s, _, _| gains(s, 0, 2), |s, _, _| gains(s, 0, 3)),
    this_turn("Knight of the Ebon Legion", |s, _, _| { hurt(s, 0, 3); hurt(s, 1, 3) }, |s, _, _| hurt(s, 0, 4)),
    this_turn("Y'shtola, Night's Blessed", |s, _, _| { hurt(s, 0, 3); hurt(s, 1, 3) }, |s, _, _| hurt(s, 1, 4)),
    // Something left the battlefield.
    this_turn("Insatiable Skittermaw", a_land_goes, a_creature_dies),
    this_turn("Interceptor Mechan", a_land_goes, a_creature_dies),
    this_turn("Lord Dregg, Insect Invader", a_creature_dies, a_land_goes),
    this_turn("Pegasus Guardian", a_creature_dies, a_land_goes),
    this_turn("Lulu, Loyal Hollyphant", a_creature_dies, a_land_goes),
    this_turn("Compy Swarm", a_land_goes, a_creature_dies),
    this_turn("Liliana's Devotee", a_land_goes, a_creature_dies),
    this_turn("Death-Priest of Myrkul", a_land_goes, a_creature_dies),
    this_turn("Wardens of the Cycle", a_land_goes, a_creature_dies),
    this_turn("Elanor Gardner", a_creature_dies, |s, _, _| {
        Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Food, count: 1 }.execute(s);
        let food = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.is_token).unwrap().id;
        Effect::SacrificePermanent { target: food }.execute(s);
    }),
    // Something entered.
    this_turn("Lady of Laughter",
        |s, r, _| { enters(s, r, 0, BEAR); enters(s, r, 0, FOREST); enters(s, r, 1, BEAR); },
        |s, r, _| { enters(s, r, 0, BEAR); enters(s, r, 0, BEAR); }),
    this_turn("Malcator, Purity Overseer",
        |s, r, _| { for _ in 0..2 { enters(s, r, 0, THOPTER); } enters(s, r, 0, BEAR); },
        |s, r, _| for _ in 0..3 { enters(s, r, 0, THOPTER); }),
    this_turn("Wandering Troubadour",
        |s, r, _| { enters(s, r, 0, BEAR); enters(s, r, 1, FOREST); }, |s, r, _| { enters(s, r, 0, FOREST); }),
    this_turn("Wary Farmer",
        |s, r, _| { enters(s, r, 1, BEAR); enters(s, r, 0, FOREST); }, |s, r, _| { enters(s, r, 0, BEAR); }),
    // The rest of the turn.
    this_turn("Mad Dog", |s, _, id| {
        Effect::ChangeControl { target: id, new_controller: 1 }.execute(s);
        Effect::ChangeControl { target: id, new_controller: 0 }.execute(s);
    }, nothing),
    this_turn("Contaminant Grafter", |s, _, _| s.player_mut(1).poison_counters = 2, |s, _, _| s.player_mut(1).poison_counters = 3),
    this_turn("Lord Jyscal Guado",
        |s, r, _| { let id = has(s, r, 0, FOREST); plus(s, id, 1) },
        |s, r, _| { let id = has(s, r, 0, BEAR); plus(s, id, 1) }),
    // At the beginning of combat.
    this_turn("Glorious Enforcer", nothing, |s, _, _| gains(s, 0, 1)),
    this_turn("Serah Farron",
        |s, r, _| { has(s, r, 0, "Mad Dog"); has(s, r, 0, "Elanor Gardner"); },
        |s, r, _| { has(s, r, 0, "Lord Jyscal Guado"); has(s, r, 0, "Elanor Gardner"); }),
    this_turn("Eccentric Apprentice", nothing, |s, _, _| s.player_mut(0).dungeons_completed = 1),
    // At the next upkeep of player 0.
    later("Discerning Financier", 3, |s, r, _| { has(s, r, 0, FOREST); has(s, r, 1, FOREST); }, |s, r, _| { has(s, r, 1, FOREST); }),
    later("Thoughtbound Primoc", 3,
        |s, r, _| { has(s, r, 0, WIZARD); has(s, r, 1, WIZARD); }, |s, r, _| { has(s, r, 1, WIZARD); }),
    later("Wild Dogs", 3, nothing, |s, _, _| gains(s, 1, 1)),
];

#[test]
fn each_condition_is_asked() {
    let reg = registry();
    for c in CASES {
        for (happens, times) in [(c.no, false), (c.yes, true)] {
            let mut s = turn_of(&reg, 0);
            let id = put(&mut s, &reg, 0, c.zone, c.card);
            happens(&mut s, &reg, id);
            let end = s.turn.turn_number + c.turns;
            // Feast on the Fallen and its like are asked at every upkeep.
            let (_, fired) = play_until(s, &reg, id, |s| s.turn.turn_number >= end
                && !matches!(s.turn.step, Step::Untap | Step::Upkeep) || s.turn.turn_number > end);
            assert_eq!(fired > 0, times, "{}, met: {times}, triggered {fired} times", c.card);
        }
    }
}

// --- Attacking and blocking.

/// Preacher of the Schism: whoever has the most life, one ability or the other
/// triggers, and both on a tie.
#[test]
fn the_preacher_asks_who_has_the_most_life() {
    let reg = registry();
    for (mine, theirs, vampires, drawn) in [(20, 21, 1, 0), (20, 20, 1, 1), (21, 20, 0, 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Preacher of the Schism");
        s.player_mut(0).life = mine;
        s.player_mut(1).life = theirs;
        let before = hand(&s, 0);
        let (s, _) = play_until(attack(s, &reg, &[id]), &reg, id, combat_is_over);
        assert_eq!((tokens(&s, 0), hand(&s, 0) - before), (vampires, drawn), "{mine} to {theirs}");
    }
}

/// Neither of the Preacher's abilities has an "if": the life totals are asked
/// as it attacks, and whatever they become with both abilities on the stack,
/// both still happen.
#[test]
fn the_preacher_does_not_ask_again() {
    let reg = registry();
    for (mine, theirs) in [(30, 10), (10, 30)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Preacher of the Schism");
        let before = hand(&s, 0);
        let mut s = attack(s, &reg, &[id]);
        for _ in 0..10 {
            if abilities_of(&s, id).count() == 2 { break; }
            s = go_on(s, &reg);
        }
        assert_eq!(abilities_of(&s, id).count(), 2, "both trigger on a tie");
        s.player_mut(0).life = mine;
        s.player_mut(1).life = theirs;
        let (s, _) = play_until(s, &reg, id, combat_is_over);
        assert_eq!((tokens(&s, 0), hand(&s, 0) - before), (1, 1), "{mine} to {theirs}");
        assert_eq!(s.player(0).life, mine - 1, "the card costs 1 life");
    }
}

/// Scourge of the Throne: its first attack of the turn earns a second combat,
/// and the second attack earns no third.
#[test]
fn the_scourge_attacks_twice_and_no_more() {
    let reg = registry();
    for (theirs, attacks) in [(30, 2), (19, 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Scourge of the Throne");
        s.player_mut(1).life = theirs;
        for n in 1..=attacks {
            s = attack(s, &reg, &[id]);
            (s, _) = play_until(s, &reg, id, |s| s.turn.phase != Phase::Combat || s.turn.step == Step::BeginCombat
                || s.turn.step == Step::EndCombat);
            assert_eq!(script::times_attacked_this_turn(&s, id), n);
        }
        let turn = s.turn.turn_number;
        let (s, _) = play_until(s, &reg, id, |s| combat_is_over(s) || s.turn.turn_number > turn);
        assert_eq!(script::times_attacked_this_turn(&s, id), attacks, "against {theirs} life");
        assert_eq!(s.turn.turn_number, turn);
    }
}

/// Minion of the Mighty: total power six or more, the minion's included.
#[test]
fn pack_tactics_adds_up_the_attackers() {
    let reg = registry();
    for (bears, triggers) in [(2, 0), (3, 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Minion of the Mighty");
        let mut with = vec![id];
        for _ in 0..bears { with.push(has(&mut s, &reg, 0, BEAR)); }
        // One that stays at home is no help.
        has(&mut s, &reg, 0, "Kavaron Skywarden");
        let (_, fired) = play_until(attack(s, &reg, &with), &reg, id, combat_is_over);
        assert_eq!(fired, triggers, "beside {bears} bears");
    }
}

/// Guildsworn Prowler ("if it wasn't blocking") and Fyndhorn Druid ("if it was
/// blocked this turn") remember the combat they died in.
#[test]
fn a_dead_creature_remembers_its_combat() {
    let reg = registry();
    for (card, on_its_own, blocking, blocked) in
        [("Guildsworn Prowler", 1, 0, 1), ("Fyndhorn Druid", 0, 0, 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, card);
        dies(&mut s, id);
        assert_eq!(settle(s, &reg, id).1, on_its_own, "{card} dies in a main phase");

        let mut s = turn_of(&reg, 1);
        let id = has(&mut s, &reg, 0, card);
        let big = has(&mut s, &reg, 1, "Kavaron Skywarden");
        let s = block(attack(s, &reg, &[big]), &reg, id, big);
        assert_eq!(play_until(s, &reg, id, combat_is_over).1, blocking, "{card} blocks");

        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, card);
        let big = has(&mut s, &reg, 1, "Kavaron Skywarden");
        let s = block(attack(s, &reg, &[id]), &reg, big, id);
        assert_eq!(play_until(s, &reg, id, combat_is_over).1, blocked, "{card} is blocked");
    }
}

/// Thijarian Witness: "if it was attacking or blocking alone".
#[test]
fn the_witness_mourns_only_the_lone_fighter() {
    let reg = registry();
    for (attackers, clues) in [(1, 1), (2, 0)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Thijarian Witness");
        let with: Vec<_> = (0..attackers).map(|_| has(&mut s, &reg, 0, BEAR)).collect();
        let big = has(&mut s, &reg, 1, "Kavaron Skywarden");
        let s = block(attack(s, &reg, &with), &reg, big, with[0]);
        let (s, fired) = play_until(s, &reg, id, combat_is_over);
        assert_eq!((fired, tokens(&s, 0)), (clues, clues), "{attackers} attack");
        assert_eq!(s.zone_count(Zone::Exile), clues);
    }
    // "Another creature": it does not mourn itself.
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Thijarian Witness");
    let big = has(&mut s, &reg, 1, "Kavaron Skywarden");
    let s = block(attack(s, &reg, &[id]), &reg, big, id);
    assert_eq!(play_until(s, &reg, id, combat_is_over).1, 0);
}

/// Guardian of the Ages wakes once: then it no longer has defender.
#[test]
fn the_guardian_wakes_once() {
    let reg = registry();
    let mut s = turn_of(&reg, 1);
    let id = has(&mut s, &reg, 0, "Guardian of the Ages");
    let with: Vec<_> = (0..2).map(|_| has(&mut s, &reg, 1, BEAR)).collect();
    let (s, fired) = play_until(attack(s, &reg, &with), &reg, id, combat_is_over);
    assert_eq!(fired, 2, "each attacker, as both are declared at once");
    assert!(!s.has_keyword(id, &KeywordAbility::Defender) && s.has_keyword(id, &KeywordAbility::Trample));
    let (mut s, _) = play_until(s, &reg, id, |s| s.turn.active_player == 0 && s.turn.phase == Phase::PostCombatMain);
    let late = has(&mut s, &reg, 1, BEAR);
    let (s, _) = play_until(s, &reg, id, |s| s.turn.active_player == 1 && s.turn.phase == Phase::PreCombatMain);
    assert_eq!(play_until(attack(s, &reg, &[late]), &reg, id, combat_is_over).1, 0);
}

/// O-Kagachi: "if that player attacked you during their last turn".
#[test]
fn o_kagachi_repays_an_attack() {
    let reg = registry();
    for attacked in [true, false] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "O-Kagachi, Vengeful Kami");
        let bear = has(&mut s, &reg, 1, BEAR);
        let (mut s, _) = play_until(s, &reg, id, |s| s.turn.active_player == 1 && s.turn.phase == Phase::PreCombatMain);
        if attacked { s = attack(s, &reg, &[bear]); }
        let (s, _) = play_until(s, &reg, id, |s| s.turn.active_player == 0 && s.turn.phase == Phase::PreCombatMain);
        let (s, fired) = play_until(attack(s, &reg, &[id]), &reg, id, combat_is_over);
        assert_eq!((fired, s.objects.get(bear).is_none()), (usize::from(attacked), attacked));
    }
}

/// Samut: "if that creature entered this turn".
#[test]
fn samut_draws_for_the_newcomers() {
    let reg = registry();
    for (new, drawn) in [(true, 1), (false, 0)] {
        let mut s = turn_of(&reg, 0);
        // Samut herself has haste.
        let id = if new { enters(&mut s, &reg, 0, "Samut, Vizier of Naktamun") }
            else { has(&mut s, &reg, 0, "Samut, Vizier of Naktamun") };
        let before = hand(&s, 0);
        let (s, _) = play_until(attack(s, &reg, &[id]), &reg, id, combat_is_over);
        assert_eq!(hand(&s, 0) - before, drawn, "new: {new}");
    }
}

// --- Entering, dying and counters.

/// Tunnel Ignus: a player's second land of the turn, and not their first.
#[test]
fn the_second_land_burns() {
    let reg = registry();
    let mut s = turn_of(&reg, 1);
    let id = has(&mut s, &reg, 0, "Tunnel Ignus");
    enters(&mut s, &reg, 0, FOREST);
    enters(&mut s, &reg, 1, FOREST);
    let (mut s, fired) = settle(s, &reg, id);
    assert_eq!(fired, 0, "one land each");
    enters(&mut s, &reg, 1, FOREST);
    let (s, _) = settle(s, &reg, id);
    assert_eq!((s.player(0).life, s.player(1).life), (20, 17));
}

/// Botanical Brawler: the first counters on each permanent each turn.
#[test]
fn the_brawler_grows_once_for_each_permanent() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Botanical Brawler");
    plus(&mut s, id, 2);
    let bears = [0, 0, 1].map(|p| has(&mut s, &reg, p, BEAR));
    for (on, total) in [(bears[0], 3), (bears[0], 3), (bears[1], 4), (bears[2], 4), (id, 5)] {
        plus(&mut s, on, 1);
        s = settle(s, &reg, id).0;
        assert_eq!(counters(&s, id), total);
    }
}

/// Host of the Hereafter: only a creature that had counters, and all of them.
#[test]
fn the_host_passes_the_counters_on() {
    let reg = registry();
    for n in [0, 3] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Host of the Hereafter");
        let bear = has(&mut s, &reg, 0, BEAR);
        if n > 0 { plus(&mut s, bear, n); }
        dies(&mut s, bear);
        let (s, fired) = settle(s, &reg, id);
        assert_eq!((fired, counters(&s, id)), (usize::from(n > 0), n));
    }
}

/// Blowfly Infestation: "if it had a -1/-1 counter on it".
#[test]
fn the_flies_need_a_minus_counter() {
    let reg = registry();
    for kind in [CounterKind::PlusOnePlusOne, CounterKind::MinusOneMinusOne] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Blowfly Infestation");
        has(&mut s, &reg, 1, "Kavaron Skywarden");
        let bear = has(&mut s, &reg, 1, BEAR);
        Effect::AddCounters { target: bear, kind, count: 1 }.execute(&mut s);
        dies(&mut s, bear);
        assert_eq!(settle(s, &reg, id).1, usize::from(kind == CounterKind::MinusOneMinusOne));
    }
}

/// Enduring Innocence comes back as an enchantment and no creature, so the
/// second time it stays dead.
#[test]
fn enduring_innocence_returns_once() {
    let reg = registry();
    let name = "Enduring Innocence";
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, name);
    dies(&mut s, id);
    let (mut s, _) = settle(s, &reg, id);
    let back = on_the_battlefield(&s, &reg, name).expect("it returned");
    assert!(!s.is_creature_now(back));
    dies(&mut s, back);
    let (s, fired) = settle(s, &reg, back);
    assert_eq!((fired, on_the_battlefield(&s, &reg, name)), (0, None));
}

/// Shirei returns what had power one or less, at the end step, while Shirei is
/// still there.
#[test]
fn shirei_returns_the_small_ones() {
    let reg = registry();
    for (card, shirei_lives, returns) in
        [("Minion of the Mighty", true, true), ("Minion of the Mighty", false, false), (BEAR, true, false)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Shirei, Shizo's Caretaker");
        let small = has(&mut s, &reg, 0, card);
        dies(&mut s, small);
        let (mut s, _) = settle(s, &reg, id);
        if !shirei_lives { dies(&mut s, id); }
        let turn = s.turn.turn_number;
        let (s, _) = play_until(s, &reg, id, |s| s.turn.turn_number > turn);
        assert_eq!(on_the_battlefield(&s, &reg, card).is_some(), returns, "{card}, {shirei_lives}");
    }
}

/// Rapid Augmenter: base power, so counters do not matter, and "wasn't cast".
#[test]
fn rapid_augmenter_reads_base_power() {
    let reg = registry();
    for (card, haste) in [("Shirei, Shizo's Caretaker", false), ("Llanowar Elves", true)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Rapid Augmenter");
        let new = enters(&mut s, &reg, 0, card);
        plus(&mut s, new, 1);
        let (s, _) = settle(s, &reg, id);
        assert_eq!(s.has_keyword(new, &KeywordAbility::Haste), haste, "{card}");
        assert_eq!(counters(&s, id), 1, "it was not cast");
    }
    let mut s = turn_of(&reg, 0);
    let id = enters(&mut s, &reg, 0, "Rapid Augmenter");
    assert_eq!(settle(s, &reg, id).1, 0, "another creature, so not itself");
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Rapid Augmenter");
    let elves = put(&mut s, &reg, 0, Zone::Hand(0), "Llanowar Elves");
    mana(&mut s, 0);
    let s = act(s, &reg, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == elves));
    let (s, fired) = play_until(s, &reg, id, |_| true);
    assert_eq!((fired, counters(&s, id)), (1, 0), "haste for the elves, and no counter");
}

/// Skulking Killer: "if that opponent controls no other creatures".
#[test]
fn the_killer_wants_a_creature_alone() {
    let reg = registry();
    for alone in [true, false] {
        let mut s = turn_of(&reg, 0);
        let bear = has(&mut s, &reg, 1, BEAR);
        has(&mut s, &reg, 0, BEAR);
        if !alone { has(&mut s, &reg, 1, BEAR); }
        let id = enters(&mut s, &reg, 0, "Skulking Killer");
        let (s, _) = settle(s, &reg, id);
        let left = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.controller == 1).count();
        assert_eq!((left, s.objects.get(bear).is_none() && !alone), (if alone { 0 } else { 2 }, false));
    }
}

// --- What the condition lets happen, for cards that needed more than one.

/// The abilities of `card` as it enters after `happens`.
fn as_it_enters(reg: &CardRegistry, card: &str, happens: Happens) -> (GameState, usize) {
    let mut s = turn_of(reg, 0);
    happens(&mut s, reg, NULL_OBJECT_ID);
    let id = enters(&mut s, reg, 0, card);
    settle(s, reg, id)
}

#[test]
fn an_entering_creature_asks_what_came_before() {
    let reg = registry();
    let a_wizard_is_buried: Happens = |s, r, _| { put(s, r, 0, Zone::Graveyard(0), BEAR); };
    let cases: [(&str, Happens, Happens); 4] = [
        ("Lictor", |s, r, _| { has(s, r, 1, BEAR); enters(s, r, 0, BEAR); }, |s, r, _| { enters(s, r, 1, BEAR); }),
        ("Loyal Warhound", nothing, |s, r, _| { has(s, r, 1, FOREST); }),
        ("Acclaimed Contender", nothing, |s, r, _| { has(s, r, 0, "Tenacious Tomeseeker"); }),
        ("Courier Bat", a_wizard_is_buried, |s, r, _| { put(s, r, 0, Zone::Graveyard(0), BEAR); gains(s, 0, 1) }),
    ];
    for (card, no, yes) in cases {
        assert_eq!(as_it_enters(&reg, card, no).1, 0, "{card}");
        assert_eq!(as_it_enters(&reg, card, yes).1, 1, "{card}");
    }
    let (s, _) = as_it_enters(&reg, "Lictor", |s, r, _| { enters(s, r, 1, BEAR); });
    assert_eq!(tokens(&s, 0), 1);
    let (s, _) = as_it_enters(&reg, "Courier Bat", |s, r, _| { put(s, r, 0, Zone::Graveyard(0), BEAR); gains(s, 0, 1) });
    assert_eq!(hand(&s, 0), 1);
}

/// Acclaimed Contender finds a legendary artifact as well as a Knight, and no
/// other artifact or legend.
#[test]
fn the_contender_finds_either_kind() {
    let reg = registry();
    for (card, found) in [("Tenacious Tomeseeker", 1), ("Mox Amber", 1), (THOPTER, 0), ("Elanor Gardner", 0)] {
        let mut s = turn_of(&reg, 0);
        has(&mut s, &reg, 0, "Tenacious Tomeseeker");
        let top = put(&mut s, &reg, 0, Zone::Library(0), card);
        s.player_mut(0).library_top_to_bottom.retain(|id| *id != top);
        s.player_mut(0).library_top_to_bottom.insert(0, top);
        let id = enters(&mut s, &reg, 0, "Acclaimed Contender");
        let (s, _) = settle(s, &reg, id);
        assert_eq!(hand(&s, 0), found, "{card}");
    }
}

/// Erg Raiders: no damage on the turn they come under your control, or if they
/// attacked.
#[test]
fn the_raiders_want_to_attack() {
    let reg = registry();
    for (new, attacks, life) in [(false, false, 18), (true, false, 20), (false, true, 20)] {
        let mut s = turn_of(&reg, 0);
        let id = if new { enters(&mut s, &reg, 0, "Erg Raiders") } else { has(&mut s, &reg, 0, "Erg Raiders") };
        if attacks { s = attack(s, &reg, &[id]); }
        let turn = s.turn.turn_number;
        let (s, _) = play_until(s, &reg, id, |s| s.turn.turn_number > turn);
        assert_eq!(s.player(0).life, life, "new: {new}, attacks: {attacks}");
    }
}

/// Compy Swarm's copy enters tapped, and it is a copy: it has the ability.
#[test]
fn the_swarm_copies_itself_tapped() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Compy Swarm");
    loses_a(&mut s, &reg, 1, BEAR);
    let turn = s.turn.turn_number;
    let (s, _) = play_until(s, &reg, id, |s| s.turn.turn_number > turn);
    let copy = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.is_token).expect("a copy");
    assert!(copy.is_tapped() && copy.card_id == s.objects.get(id).unwrap().card_id);
}

/// "Whenever one or more Dragons you control attack an opponent": once for two
/// Dragons. And only a creature that had to attack is worth a card.
#[test]
fn firkraag_goads_once_and_draws_for_the_goaded() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Firkraag, Cunning Instigator");
    let other = has(&mut s, &reg, 0, "Scourge of the Throne");
    let bear = has(&mut s, &reg, 1, BEAR);
    s.player_mut(1).life = 15;
    let (s, fired) = play_until(attack(s, &reg, &[id, other]), &reg, id, |s| s.turn.step == Step::EndCombat);
    assert_eq!((fired, counters(&s, id)), (1, 0));
    assert!(s.must_attack(bear));

    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Firkraag, Cunning Instigator");
    let bear = has(&mut s, &reg, 0, BEAR);
    Effect::Goad { target: bear, goader: 1, duration: Duration::EndOfTurn }.execute(&mut s);
    let before = hand(&s, 0);
    let (s, _) = play_until(attack(s, &reg, &[bear]), &reg, id, combat_is_over);
    assert_eq!((counters(&s, id), hand(&s, 0) - before), (1, 1));
}

/// "Whenever one or more creatures you control deal combat damage": once.
#[test]
fn the_grafter_proliferates_once() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Contaminant Grafter");
    let bears = [has(&mut s, &reg, 0, BEAR), has(&mut s, &reg, 0, BEAR)];
    plus(&mut s, bears[0], 1);
    let (s, fired) = play_until(attack(s, &reg, &bears), &reg, id, combat_is_over);
    assert_eq!((fired, counters(&s, bears[0])), (1, 2));
}

/// Waterspout Warden: "another creature", so not itself.
#[test]
fn the_warden_flies_with_company() {
    let reg = registry();
    for (company, flies) in [(false, false), (true, true)] {
        let mut s = turn_of(&reg, 0);
        let id = enters(&mut s, &reg, 0, "Waterspout Warden");
        Effect::GrantKeyword { target: id, keyword: KeywordAbility::Haste, duration: Duration::EndOfTurn }.execute(&mut s);
        if company { enters(&mut s, &reg, 0, BEAR); }
        let (s, _) = play_until(attack(s, &reg, &[id]), &reg, id, |s| s.turn.step == Step::EndCombat);
        assert_eq!(s.has_keyword(id, &KeywordAbility::Flying), flies);
    }
}

/// Majestic Myriarch has what its fellows have, in each combat.
#[test]
fn the_myriarch_shares_keywords() {
    let reg = registry();
    let mut s = turn_of(&reg, 1);
    let id = has(&mut s, &reg, 0, "Majestic Myriarch");
    has(&mut s, &reg, 0, THOPTER);
    has(&mut s, &reg, 0, "Insatiable Skittermaw");
    has(&mut s, &reg, 1, "Kavaron Skywarden");
    let (s, _) = play_until(s, &reg, id, |s| s.turn.step == Step::BeginCombat);
    let has = [KeywordAbility::Flying, KeywordAbility::Menace, KeywordAbility::Reach].map(|k| s.has_keyword(id, &k));
    assert_eq!(has, [true, true, false]);
}

// --- What the ability needs to know about another object.

#[test]
fn a_departed_permanent_is_known_by_its_counters() {
    let reg = registry();
    for (card, any_kind) in [("Angelic Sleuth", true), ("Basri's Lieutenant", false)] {
        for (kind, fires) in [(None, false), (Some(CounterKind::Stun), any_kind), (Some(CounterKind::PlusOnePlusOne), true)] {
            let mut s = turn_of(&reg, 0);
            let id = has(&mut s, &reg, 0, card);
            let bear = has(&mut s, &reg, 0, BEAR);
            if let Some(kind) = kind { Effect::AddCounters { target: bear, kind, count: 1 }.execute(&mut s); }
            dies(&mut s, bear);
            let (s, fired) = settle(s, &reg, id);
            assert_eq!((fired, tokens(&s, 0)), (usize::from(fires), usize::from(fires)), "{card}, {kind:?}");
        }
    }
}

/// "Another permanent": counters on the Sleuth itself are no matter.
#[test]
fn the_sleuth_is_no_case_of_its_own() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Angelic Sleuth");
    plus(&mut s, id, 1);
    dies(&mut s, id);
    assert_eq!(settle(s, &reg, id).1, 0);
    // Any way of leaving will do.
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Angelic Sleuth");
    let bear = has(&mut s, &reg, 0, BEAR);
    plus(&mut s, bear, 1);
    Effect::ReturnToHand { target: bear }.execute(&mut s);
    assert_eq!(settle(s, &reg, id).1, 1);
}

#[test]
fn the_miter_ignores_a_sacrifice() {
    let reg = registry();
    for sacrificed in [true, false] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Urza's Miter");
        let thopter = has(&mut s, &reg, 0, THOPTER);
        if sacrificed { Effect::SacrificePermanent { target: thopter }.execute(&mut s); } else { dies(&mut s, thopter); }
        assert_eq!(settle(s, &reg, id).1, usize::from(!sacrificed));
    }
}

#[test]
fn anje_untaps_for_madness() {
    let reg = registry();
    for (card, fires) in [(BEAR, 0), ("Fiery Temper", 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Anje Falkenrath");
        put(&mut s, &reg, 0, Zone::Hand(0), card);
        // "{T}, Discard a card: Draw a card."
        let s = act(s, &reg, |a| matches!(a, Action::ActivateAbility { source, .. } if *source == id));
        let (s, fired) = play_until(s, &reg, id, |_| true);
        assert_eq!((fired, s.objects.get(id).unwrap().is_tapped()), (fires, fires == 0), "{card}");
    }
}

/// Xira: no second egg on the same creature, and the egg hatches as it dies.
#[test]
fn xira_lays_one_egg_on_each() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Xira, the Golden Sting");
    let bear = has(&mut s, &reg, 1, BEAR);
    let (s, fired) = play_until(attack(s, &reg, &[id]), &reg, id, combat_is_over);
    assert_eq!(fired, 1);
    let (s, _) = play_until(s, &reg, id, |s| s.turn.turn_number == 3 && s.turn.phase == Phase::PreCombatMain);
    let (mut s, fired) = play_until(attack(s, &reg, &[id]), &reg, id, combat_is_over);
    assert_eq!(fired, 0, "the only other creature has an egg on it");
    let before = hand(&s, 0);
    dies(&mut s, bear);
    let (s, _) = settle(s, &reg, id);
    assert_eq!((hand(&s, 0) - before, tokens(&s, 0)), (1, 1));
}

// --- Whose turn it is.

/// Player `caster` casts Ornithopter in player `turn`'s main phase, with `card`
/// on player 0's side.
fn a_thopter_is_cast(reg: &CardRegistry, card: &str, spell: &str, turn: PlayerId, caster: PlayerId) -> (GameState, usize, ObjectId) {
    let mut s = turn_of(reg, turn);
    let id = has(&mut s, reg, 0, card);
    let spell = put(&mut s, reg, caster, Zone::Hand(caster), spell);
    mana(&mut s, caster);
    s.priority.give_to(caster);
    let s = act(s, reg, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell));
    let (s, fired) = play_until(s, reg, id, |_| true);
    (s, fired, id)
}

#[test]
fn a_spell_is_cast_on_someones_turn() {
    let reg = registry();
    // The printed colors of these flash creatures and instants matter to one card.
    for (card, spell, turn, caster, fires) in [
        ("Glademuse", "Fiery Temper", 0, 1, 1), ("Glademuse", "Fiery Temper", 1, 1, 0),
        ("Glademuse", "Fiery Temper", 1, 0, 1),
        ("Faerie Tauntings", "Fiery Temper", 0, 0, 0), ("Faerie Tauntings", "Fiery Temper", 1, 0, 1),
        ("Witchstalker", "Fiery Temper", 0, 1, 0), ("Witchstalker", "Dark Ritual", 0, 1, 1),
        ("Witchstalker", "Dark Ritual", 1, 1, 0), ("Witchstalker", "Dark Ritual", 0, 0, 0),
    ] {
        let (_, fired, _) = a_thopter_is_cast(&reg, card, spell, turn, caster);
        assert_eq!(fired, fires, "{card}: player {caster} casts {spell} on player {turn}'s turn");
    }
}

/// Raff: two untapped creatures, or no card.
#[test]
fn raff_taps_two_to_draw() {
    let reg = registry();
    for (bears, tapped, drawn) in [(0, 0, 0), (2, 2, 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Raff, Weatherlight Stalwart");
        for _ in 0..bears { has(&mut s, &reg, 0, BEAR); }
        let spell = put(&mut s, &reg, 0, Zone::Hand(0), "Dark Ritual");
        mana(&mut s, 0);
        let s = act(s, &reg, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell));
        let (s, _) = play_until(s, &reg, id, |_| true);
        let now = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_tapped()).count();
        assert_eq!((now, hand(&s, 0)), (tapped, drawn), "{bears} bears");
    }
}

// --- Effects the notes had called impossible.

#[test]
fn seizures_can_be_paid_for() {
    let reg = registry();
    for (pays, life) in [(false, 17), (true, 20)] {
        let mut s = turn_of(&reg, 0);
        let bear = has(&mut s, &reg, 1, BEAR);
        let id = has(&mut s, &reg, 0, "Seizures");
        Effect::Attach { equipment_or_aura: id, target: bear }.execute(&mut s);
        if pays { mana(&mut s, 1); }
        Effect::Tap { target: bear }.execute(&mut s);
        let (s, fired) = settle(s, &reg, id);
        assert_eq!((fired, s.player(1).life), (1, life), "pays: {pays}");
    }
}

#[test]
fn the_regulator_holds_it_down_with_a_counter() {
    let reg = registry();
    for n in [0, 1] {
        let mut s = turn_of(&reg, 0);
        let bear = has(&mut s, &reg, 1, BEAR);
        let mine = has(&mut s, &reg, 0, BEAR);
        if n > 0 { plus(&mut s, mine, n); }
        let id = enters(&mut s, &reg, 0, "Celestial Regulator");
        let (s, _) = settle(s, &reg, id);
        let bear = s.objects.get(bear).unwrap();
        assert_eq!((bear.is_tapped(), bear.count_counters(CounterKind::Stun)), (true, n));
    }
}

#[test]
fn conduit_goblin_pays_energy() {
    let reg = registry();
    for (energy, power) in [(0, 2), (1, 3)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Conduit Goblin");
        let bear = has(&mut s, &reg, 0, BEAR);
        s.player_mut(0).energy = energy;
        let (s, _) = play_until(s, &reg, id, |s| s.turn.step == Step::BeginCombat);
        assert_eq!((script::power_of(&s, bear), s.player(0).energy), (power, 0));
    }
}

/// Unruly Krasis: Adapt 3 once, and its power shared with another attacker.
#[test]
fn the_krasis_adapts_once() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Unruly Krasis");
    let bear = has(&mut s, &reg, 0, BEAR);
    for _ in 0..2 {
        mana(&mut s, 0);
        s = act(s, &reg, |a| matches!(a, Action::ActivateAbility { source, .. } if *source == id));
        s = play_until(s, &reg, id, |_| true).0;
        assert_eq!(counters(&s, id), 3);
    }
    let (s, _) = play_until(attack(s, &reg, &[id]), &reg, id, |s| s.turn.step == Step::EndCombat);
    assert_eq!(script::power_of(&s, bear), 7);
}

/// Thoughtbound Primoc and Wild Dogs go to whoever has the most.
#[test]
fn they_go_to_whoever_has_the_most() {
    let reg = registry();
    for card in ["Thoughtbound Primoc", "Wild Dogs"] {
        let mut s = turn_of(&reg, 1);
        let id = has(&mut s, &reg, 0, card);
        has(&mut s, &reg, 1, WIZARD);
        gains(&mut s, 1, 1);
        let (s, _) = play_until(s, &reg, id, |s| s.turn.active_player == 0 && s.turn.phase == Phase::PreCombatMain);
        assert_eq!(s.objects.get(id).unwrap().controller, 1, "{card}");
    }
}

#[test]
fn the_financier_gives_a_treasure_away() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Discerning Financier");
    Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Treasure, count: 1 }.execute(&mut s);
    mana(&mut s, 0);
    let s = act(s, &reg, |a| matches!(a, Action::ActivateAbility { source, .. } if *source == id));
    let (s, _) = play_until(s, &reg, id, |_| true);
    assert_eq!((tokens(&s, 0), tokens(&s, 1), hand(&s, 0)), (0, 1, 1));
}

/// Serah Farron: the first legendary creature spell of the turn costs {2}
/// less, and Crystallized Serah helps legendary creatures.
#[test]
fn serah_helps_the_first_legend_and_then_all() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = enters(&mut s, &reg, 0, "Serah Farron");
    let legends = [0, 1].map(|_| put(&mut s, &reg, 0, Zone::Hand(0), "Elanor Gardner"));
    // Elanor costs {3}{G}.
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 2, 0);
    let casts = |s: &GameState, card| legal_actions(s, &reg).iter()
        .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card));
    assert!(casts(&s, legends[0]));
    let s = act(s, &reg, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == legends[0]));
    let (mut s, _) = play_until(s, &reg, id, |_| true);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 2, 0);
    s.priority.give_to(0);
    assert!(!casts(&s, legends[1]), "the second is at full price");
    let elanor = on_the_battlefield(&s, &reg, "Elanor Gardner").unwrap();
    has(&mut s, &reg, 0, "Lord Jyscal Guado");
    let (s, _) = play_until(s, &reg, id, |s| s.turn.step == Step::EndCombat);
    assert_eq!(s.objects.get(id).unwrap().visible_face, 1);
    assert_eq!(script::power_of(&s, elanor), 4);
}
