// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nd: typecycling, "Plainscycling {2}" or "Basic landcycling {1}" (CR
//! 702.29e). Before, these cards drew a card like plain cycling, wrote the
//! search by hand without the keyword, or had no such ability; and what asks
//! for cycling (a card "with cycling", an effect that changes its cost) could
//! not see all of it.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::effects::{CyclingFor, Effect, KeywordAbility, KeywordKind};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::GameEvent;
use arcana_core::layers::{AbilityScope, ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationZone, CardRegistry, CyclingAbility};
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

/// Every registered card with typecycling: what it finds, and its cost. Not
/// here is Sojourner's Enforcermite, whose affinitycycling asks for a keyword
/// that no card carries.
#[rustfmt::skip]
const PRINTED: &[(&str, &[(&str, &str)])] = &[
    ("Alabaster Host Intercessor", &[("Plains", "{2}")]),
    ("Angel of the Ruins", &[("Plains", "{2}")]),
    ("Apex Witchstalker", &[("basic land", "{2}")]),
    ("Ash Barrens", &[("basic land", "{1}")]),
    ("Awaken the Inferno", &[("basic land", "{2}")]),
    ("Balamb T-Rexaur", &[("Forest", "{2}")]),
    ("Bedhead Beastie", &[("Mountain", "{2}")]),
    ("Canyon Crawler", &[("Swamp", "{2}")]),
    ("Chartooth Cougar", &[("Mountain", "{2}")]),
    ("Cloudbound Moogle", &[("Plains", "{2}")]),
    ("Cragsmasher Yeti", &[("Mountain", "{2}")]),
    ("Daggermaw Megalodon", &[("Island", "{2}")]),
    ("Eagles of the North", &[("Plains", "{1}")]),
    ("Elvish Aberration", &[("Forest", "{2}")]),
    ("Eternal Dragon", &[("Plains", "{2}")]),
    ("Furnace Host Charger", &[("Mountain", "{2}")]),
    ("Generous Ent", &[("Forest", "{1}")]),
    ("Giant Koi", &[("Island", "{2}")]),
    ("Gloomfang Mauler", &[("Swamp", "{2}")]),
    ("Hill Gigas", &[("Mountain", "{2}")]),
    ("Hobbit Hole", &[("Halfling", "{4}")]),
    ("Homing Sliver", &[("Sliver", "{3}")]),
    ("Ice Flan", &[("Island", "{2}")]),
    ("Igneous Pouncer", &[("Swamp", "{2}"), ("Mountain", "{2}")]),
    ("Injector Crocodile", &[("Swamp", "{2}")]),
    ("Jennika, Bad Apple Big Sister", &[("Plains", "{2}")]),
    ("Jhessian Zombies", &[("Island", "{2}"), ("Swamp", "{2}")]),
    ("Kulrath Zealot", &[("basic land", "{1}{R}")]),
    ("Landscaper Colos", &[("basic land", "{1}{W}")]),
    ("Lunar Hatchling", &[("basic land", "{2}")]),
    ("Malboro", &[("Swamp", "{2}")]),
    ("Marauding Brinefang", &[("Island", "{2}")]),
    ("Mongoose Lizard", &[("Mountain", "{2}")]),
    ("Monstrosity of the Lake", &[("Island", "{2}")]),
    ("Noble Templar", &[("Plains", "{2}")]),
    ("Nurturing Bristleback", &[("Forest", "{2}")]),
    ("Oliphaunt", &[("Mountain", "{1}")]),
    ("Orchard Strider", &[("basic land", "{1}{G}")]),
    ("Pale Recluse", &[("Forest", "{2}"), ("Plains", "{2}")]),
    ("Rabaroo Troop", &[("Plains", "{2}")]),
    ("Rampaging Spiketail", &[("Swamp", "{2}")]),
    ("Rocksteady, Crash Courser", &[("Forest", "{2}")]),
    ("Roxxon Brutes", &[("basic land", "{2}")]),
    ("Ruin Grinder", &[("Mountain", "{2}")]),
    ("Saber-Tooth Moose-Lion", &[("Forest", "{2}")]),
    ("Seismic Monstrosaur", &[("Mountain", "{2}")]),
    ("Shardless Outlander", &[("basic land", "{2}")]),
    ("Shepherding Spirits", &[("Plains", "{2}")]),
    ("Shoreline Ranger", &[("Island", "{2}")]),
    ("Soaring Sandwing", &[("Plains", "{2}")]),
    ("Sojourner's Companion", &[("artifact land", "{2}")]),
    ("Spectral Snatcher", &[("Swamp", "{2}")]),
    ("Stratosoarer", &[("basic land", "{1}{U}")]),
    ("Tidal Terror", &[("Island", "{2}")]),
    ("Timberland Ancient", &[("Forest", "{2}")]),
    ("Timeless Dragon", &[("Plains", "{2}")]),
    ("Topiary Panther", &[("basic land", "{1}{G}")]),
    ("Twisted Abomination", &[("Swamp", "{2}")]),
    ("Valley Rannet", &[("Mountain", "{2}"), ("Forest", "{2}")]),
    ("Vedalken Aethermage", &[("Wizard", "{3}")]),
    ("Wirewood Guardian", &[("Forest", "{2}")]),
    ("World-Weary", &[("basic land", "{1}{B}")]),
    ("Zog, Triceraton Castaway", &[("Mountain", "{2}")]),
];

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

struct Game {
    s: GameState,
    /// The answer to "you may".
    yes: bool,
    /// What a trigger is to target; if not said, the first thing it can.
    aim: Option<ObjectId>,
    /// The card to find in a search, if it is there; otherwise none.
    find: Option<ObjectId>,
    /// The cards or targets last offered.
    offered: Vec<ObjectId>,
}

impl Game {
    /// Player 0's first main phase, with Grizzly Bears to draw.
    fn new() -> Self {
        let mut s = GameState::new(2, 1);
        s.turn.turn_number = 3;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        let mut g = Self { s, yes: true, aim: None, find: None, offered: Vec::new() };
        for player in [0, 1] {
            for _ in 0..8 { g.library(player, "Grizzly Bears"); }
        }
        g
    }

    fn put(&mut self, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
        let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
        let id = self.s.allocate_object_id();
        self.s.objects.insert(instantiate_card_object(catalog(), id, player, zone, card));
        self.s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        id
    }

    fn hand(&mut self, player: PlayerId, name: &str) -> ObjectId { self.put(player, Zone::Hand(player), name) }

    fn creature(&mut self, player: PlayerId, name: &str) -> ObjectId { self.put(player, Zone::Battlefield, name) }

    /// Put a card on top of the library.
    fn library(&mut self, player: PlayerId, name: &str) -> ObjectId {
        let id = self.put(player, Zone::Library(player), name);
        self.s.put_on_top_of_library(id, player);
        id
    }

    fn act(&mut self, a: Action) {
        let s = std::mem::replace(&mut self.s, GameState::new(2, 0));
        self.s = step(s, a, catalog()).0;
    }

    /// What `player` could do with priority and this mana.
    fn legal(&mut self, player: PlayerId, mana: &[(ManaColor, usize)]) -> Vec<Action> {
        self.s.priority.give_to(player);
        self.s.player_mut(player).mana_pool = Default::default();
        for &(color, n) in mana {
            for _ in 0..n { self.s.player_mut(player).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
        }
        legal_actions(&self.s, catalog())
    }

    /// The abilities of `id` that its owner can activate, with all the mana
    /// one could want.
    fn abilities(&mut self, id: ObjectId) -> Vec<Action> {
        use ManaColor::{Black, Blue, Green, Red, White};
        let player = self.s.objects.get(id).unwrap().controller;
        self.legal(player, &[White, Blue, Black, Red, Green].map(|c| (c, 4))).into_iter()
            .filter(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == id)).collect()
    }

    /// Cycle a card in a hand by its only ability there, and leave the
    /// ability on the stack.
    fn announce(&mut self, id: ObjectId) {
        let mut abilities = self.abilities(id);
        assert_eq!(abilities.len(), 1, "one way to cycle it");
        self.act(abilities.remove(0));
    }

    fn cycle(&mut self, id: ObjectId) {
        self.announce(id);
        self.settle();
    }

    fn cast(&mut self, id: ObjectId) {
        use ManaColor::{Black, Blue, Green, Red, White};
        let cast = self.legal(0, &[White, Blue, Black, Red, Green].map(|c| (c, 4))).into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id)).expect("it can be cast");
        self.act(cast);
    }

    /// The least mana, all of it green, with which `id` has an ability to
    /// activate.
    fn cost(&mut self, id: ObjectId) -> usize {
        let player = self.s.objects.get(id).unwrap().controller;
        (0..12).find(|&n| self.legal(player, &[(ManaColor::Green, n)]).iter()
            .any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == id))).expect("it has an ability")
    }

    /// Pass, and answer what is asked, until the stack is empty.
    fn settle(&mut self) { self.until(|_| true); }

    /// Go on, doing nothing but what is asked, until `there` with the stack
    /// empty.
    fn until(&mut self, there: impl Fn(&GameState) -> bool) {
        for _ in 0..200 {
            if self.s.stack.is_empty() && self.s.pending_choice.is_none() && there(&self.s) { return; }
            self.next();
        }
        panic!("the game did not get there");
    }

    fn next(&mut self) {
        let legal = legal_actions(&self.s, catalog());
        let asked = self.s.pending_choice.as_ref().map(|c| c.kind.clone());
        let answer = |want: &dyn Fn(&ChoiceResponse) -> bool| legal.iter()
            .find(|a| matches!(a, Action::SubmitResolutionChoice { response, .. } if want(response))).cloned();
        let action = match asked {
            Some(ChoiceKind::ChooseTargets { .. }) => {
                self.offered = legal.iter().filter_map(|a| match a {
                    Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. }
                        if selection.targets.len() == 1 => object(&selection.targets[0]),
                    _ => None,
                }).collect();
                let aim = self.aim;
                answer(&|r| matches!(r, ChoiceResponse::ChooseTargets { selection }
                    if selection.targets.first().is_some_and(|t| aim.is_none() || object(t) == aim))).expect("the target is legal")
            }
            Some(ChoiceKind::YesNo { .. }) => {
                let yes = self.yes;
                answer(&|r| *r == ChoiceResponse::YesNo { answer: yes }).expect("yes or no")
            }
            Some(ChoiceKind::PickCards { candidates, .. }) => {
                let want: Vec<ObjectId> = self.find.into_iter().filter(|id| candidates.contains(id)).collect();
                self.offered = candidates;
                answer(&|r| matches!(r, ChoiceResponse::PickCards { picked } if *picked == want)).expect("it can find that")
            }
            Some(_) => legal[0].clone(),
            None if legal.iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) =>
                Action::DeclareAttackers { attackers: Vec::new() },
            None => legal.iter().find(|a| a.is_pass()).or(legal.first()).expect("the game goes on").clone(),
        };
        self.act(action);
    }

    fn in_zone(&self, zone: Zone, name: &str) -> usize {
        let name = catalog().interner().lookup(name).unwrap();
        self.s.objects.objects_in_zone(zone).filter(|o| o.characteristics.name == name).count()
    }

    fn count(&self, zone: Zone) -> usize { self.s.objects.objects_in_zone(zone).count() }

    fn shuffled(&self, player: PlayerId) -> bool {
        self.s.event_log.iter().any(|e| matches!(e, GameEvent::LibraryShuffled { player: p } if *p == player))
    }
}

fn object(t: &TargetChoice) -> Option<ObjectId> {
    match t {
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Some(*id),
        _ => None,
    }
}

fn finds(what: &str) -> CyclingFor {
    match what {
        "basic land" => CyclingFor::BASIC_LAND,
        "artifact land" => CyclingFor::ARTIFACT_LAND,
        subtype => CyclingFor::Subtype(catalog().interner().lookup(subtype).unwrap()),
    }
}

#[test]
fn each_card_has_the_typecycling_it_prints() {
    for (name, printed) in PRINTED {
        let def = catalog().get(catalog().card_id_by_name(name).unwrap()).unwrap();
        let want: Vec<_> = printed.iter().map(|(what, cost)| (finds(what), ManaCost::parse(cost).unwrap())).collect();
        let keywords: Vec<_> = def.base_characteristics.keywords.iter().filter(|k| KeywordKind::Cycling.includes(k))
            .map(|k| match k {
                KeywordAbility::Typecycling(t) => (t.find, t.cost.clone()),
                _ => panic!("{name} has plain cycling"),
            }).collect();
        assert_eq!(keywords, want, "{name}");
        let abilities: Vec<_> = def.activated_abilities.iter().filter(|a| a.activation_zone == ActivationZone::Hand)
            .map(|a| {
                assert!(a.cost.discard_self && a.is_instant_speed, "{name}");
                match a.cost.cycling {
                    Some(CyclingAbility::Find(find)) => (find, a.cost.mana_cost.clone()),
                    other => panic!("{name}: {other:?}"),
                }
            }).collect();
        assert_eq!(abilities, want, "{name}");
    }
    let others: Vec<_> = catalog().iter()
        .filter(|(_, d)| d.base_characteristics.keywords.iter().any(|k| matches!(k, KeywordAbility::Typecycling(_))))
        .filter_map(|(_, d)| catalog().interner().resolve(d.name))
        .filter(|name| !PRINTED.iter().any(|(n, _)| n == name)).collect();
    assert!(others.is_empty(), "add to the table: {others:?}");
}

/// A card has a cycling ability for each cycling keyword and no other, so
/// what asks for the keyword and what asks for the ability agree.
#[test]
fn every_cycling_keyword_has_its_ability() {
    let mut cards = 0;
    for (_, def) in catalog().iter() {
        let keywords = def.base_characteristics.keywords.iter().filter(|k| KeywordKind::Cycling.includes(k)).count();
        let marked: Vec<_> = def.activated_abilities.iter().filter(|a| a.cost.cycling.is_some()).collect();
        assert_eq!(marked.len(), keywords, "{:?}", catalog().interner().resolve(def.name));
        assert!(marked.iter().all(|a| a.cost.discard_self && a.activation_zone == ActivationZone::Hand));
        cards += usize::from(keywords > 0);
    }
    assert!(cards >= 183, "{cards}");
}

/// It finds any card with the subtype, in place of the draw (CR 702.29e).
#[test]
fn mountaincycling_finds_a_mountain_basic_or_not() {
    let mut g = Game::new();
    let mountain = g.library(0, "Mountain");
    let badlands = g.library(0, "Badlands");
    for name in ["Forest", "Mountain Goat", "Seat of the Synod"] { g.library(0, name); }
    let cougar = g.hand(0, "Chartooth Cougar");
    let library = g.count(Zone::Library(0));
    g.find = Some(badlands);
    g.cycle(cougar);
    assert_eq!(g.offered, [mountain, badlands]);
    assert_eq!((g.in_zone(Zone::Hand(0), "Badlands"), g.count(Zone::Hand(0))), (1, 1), "and no card drawn");
    assert_eq!(g.in_zone(Zone::Graveyard(0), "Chartooth Cougar"), 1);
    assert_eq!(g.count(Zone::Library(0)), library - 1);
    let found = g.s.objects.objects_in_zone(Zone::Hand(0)).next().unwrap().id;
    assert!(g.s.players.iter().all(|p| p.known_cards.contains(&found)), "revealed");
    assert!(g.shuffled(0) && !g.shuffled(1));
}

#[test]
fn landcycling_finds_a_basic_land_or_an_artifact_land() {
    for (name, wanted) in [("Topiary Panther", ["Mountain", "Forest"]), ("Sojourner's Companion", ["Seat of the Synod", "Darksteel Citadel"])] {
        let mut g = Game::new();
        for other in ["Badlands", "Ornithopter", "Mountain Goat"] { g.library(0, other); }
        let mut lands = Vec::new();
        for land in ["Mountain", "Forest", "Seat of the Synod", "Darksteel Citadel"] {
            let id = g.library(0, land);
            if wanted.contains(&land) { lands.push(id); }
        }
        let card = g.hand(0, name);
        g.find = Some(lands[0]);
        g.cycle(card);
        assert_eq!(g.offered, lands, "{name}");
        assert_eq!((g.in_zone(Zone::Hand(0), wanted[0]), g.count(Zone::Hand(0))), (1, 1), "{name}");
    }
}

/// "A Wizard card" is a changeling and an instant that is a Shapeshifter
/// with changeling as well (CR 702.73a).
#[test]
fn a_creature_type_finds_every_card_of_that_type() {
    for (name, own) in [("Vedalken Aethermage", "Drannith Stinger"), ("Homing Sliver", "Metallic Sliver"), ("Hobbit Hole", "Prosperous Innkeeper")] {
        let mut g = Game::new();
        let cards = [own, "Woodland Changeling", "Crib Swap"].map(|n| g.library(0, n));
        for other in ["Mountain", "Elvish Mystic", "Lightning Bolt"] { g.library(0, other); }
        let card = g.hand(0, name);
        g.find = Some(cards[2]);
        g.cycle(card);
        assert_eq!(g.offered, cards, "{name}");
        assert_eq!((g.in_zone(Zone::Hand(0), "Crib Swap"), g.count(Zone::Hand(0))), (1, 1), "{name}");
    }
}

/// The search is for a card with a quality, so it may find none though one is
/// there (CR 701.23b); with none there it still shuffles.
#[test]
fn typecycling_may_find_nothing() {
    for there in [true, false] {
        let mut g = Game::new();
        if there { g.library(0, "Mountain"); }
        let cougar = g.hand(0, "Chartooth Cougar");
        let library = g.count(Zone::Library(0));
        g.cycle(cougar);
        assert_eq!(g.offered.len(), usize::from(there));
        assert_eq!((g.count(Zone::Hand(0)), g.count(Zone::Library(0))), (0, library), "nothing found or drawn: {there}");
        assert!(g.shuffled(0), "{there}");
    }
}

#[test]
fn a_card_with_two_typecycling_abilities_has_a_choice() {
    let mut g = Game::new();
    let swamp = g.library(0, "Swamp");
    let mountain = g.library(0, "Mountain");
    let before = g.s.clone();
    for (n, land) in [swamp, mountain].into_iter().enumerate() {
        g.s = before.clone();
        let pouncer = g.hand(0, "Igneous Pouncer");
        let mut abilities = g.abilities(pouncer);
        assert_eq!(abilities.len(), 2);
        g.act(abilities.remove(n));
        g.settle();
        assert_eq!(g.offered, [land]);
    }
}

/// What asks for a card "with cycling" finds plain cycling, typecycling, and
/// a cycling cost that is not mana (CR 702.29f).
#[test]
fn a_card_with_cycling_is_one_with_any_kind_of_it() {
    const WITH: [&str; 4] = ["Censor", "Chartooth Cougar", "Awaken the Inferno", "Street Wraith"];
    let graveyard = |g: &mut Game| {
        g.put(1, Zone::Graveyard(1), "Censor");
        for other in ["Lightning Bolt", "Grizzly Bears"] { g.put(0, Zone::Graveyard(0), other); }
        WITH.map(|name| g.put(0, Zone::Graveyard(0), name))
    };

    let mut g = Game::new();
    let with = graveyard(&mut g);
    let excavation = g.hand(0, "Sacred Excavation");
    let mut targets: Vec<_> = g.legal(0, &[(ManaColor::Blue, 4)]).iter().filter_map(|a| match a {
        Action::CastSpell { object_id, targets, .. } if *object_id == excavation => Some(targets.targets.iter().filter_map(object).collect::<Vec<_>>()),
        _ => None,
    }).flatten().collect();
    targets.sort_unstable();
    targets.dedup();
    assert_eq!(targets, with, "Sacred Excavation");

    let mut g = Game::new();
    graveyard(&mut g);
    let flare = g.hand(0, "Zenith Flare");
    let life = [g.s.players[0].life, g.s.players[1].life];
    let bolt = g.legal(0, &[(ManaColor::White, 2), (ManaColor::Red, 2)]).into_iter().find(|a| matches!(a,
        Action::CastSpell { object_id, targets, .. } if *object_id == flare
            && matches!(targets.targets[0], TargetChoice::Player(1) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))))).unwrap();
    g.act(bolt);
    g.settle();
    assert_eq!([g.s.players[0].life, g.s.players[1].life], [life[0] + 4, life[1] - 4], "Zenith Flare");

    let mut g = Game::new();
    graveyard(&mut g);
    let vile = g.hand(0, "Vile Manifestation");
    g.cast(vile);
    g.settle();
    let vile = g.s.objects.objects_in_zone(Zone::Battlefield).next().unwrap().id;
    assert_eq!((g.s.computed_power(vile), g.s.computed_toughness(vile)), (Some(4), Some(4)), "Vile Manifestation");
}

/// "If you cast it": put onto the battlefield, it returns nothing.
#[test]
fn herald_of_the_forgotten_returns_permanent_cards_with_cycling_if_cast() {
    for cast in [true, false] {
        let mut g = Game::new();
        let cougar = g.put(0, Zone::Graveyard(0), "Chartooth Cougar");
        let wraith = g.put(0, Zone::Graveyard(0), "Street Wraith");
        for (player, other) in [(0, "Censor"), (0, "Grizzly Bears"), (1, "Chartooth Cougar")] { g.put(player, Zone::Graveyard(player), other); }
        g.aim = Some(cougar);
        if cast {
            let herald = g.hand(0, "Herald of the Forgotten");
            g.cast(herald);
        } else {
            let herald = g.put(0, Zone::Graveyard(0), "Herald of the Forgotten");
            Effect::ReturnFromGraveyardToBattlefield { target: herald }.execute(&mut g.s);
            g.next();
        }
        g.settle();
        assert_eq!(g.in_zone(Zone::Battlefield, "Herald of the Forgotten"), 1);
        assert_eq!(g.offered, if cast { vec![cougar, wraith] } else { vec![] }, "cast: {cast}");
        assert_eq!(g.in_zone(Zone::Battlefield, "Chartooth Cougar"), usize::from(cast));
    }
}

#[test]
fn censor_and_street_wraith_cycle_for_a_card() {
    let mut g = Game::new();
    let [censor, wraith] = ["Censor", "Street Wraith"].map(|n| g.hand(0, n));
    let life = g.s.players[0].life;
    g.cycle(censor);
    assert_eq!((g.in_zone(Zone::Hand(0), "Grizzly Bears"), g.s.players[0].life), (1, life));
    g.cycle(wraith);
    assert_eq!((g.in_zone(Zone::Hand(0), "Grizzly Bears"), g.s.players[0].life), (2, life - 2));
    assert_eq!(g.count(Zone::Graveyard(0)), 2);
}

/// "Cycling abilities you activate cost {2} less" (Fluctuator, which has no
/// card file) reaches typecycling, its costs being cycling costs (CR
/// 702.29f), and no other ability of a card in a hand.
#[test]
fn an_effect_on_the_cost_of_cycling_reaches_typecycling() {
    let mut g = Game::new();
    let source = g.creature(0, "Grizzly Bears");
    let ids = ["Fuel the Flames", "Chartooth Cougar", "Homing Sliver", "Street Wraith", "Boseiju, Who Endures"].map(|n| g.hand(0, n));
    let rootwalla = g.creature(0, "Rootwalla");
    let theirs = g.hand(1, "Chartooth Cougar");
    let costs = |g: &mut Game| (ids.map(|id| g.cost(id)), g.cost(rootwalla), g.cost(theirs));
    // Boseiju's channel needs a target.
    g.creature(1, "Ornithopter");
    assert_eq!(costs(&mut g), ([2, 2, 3, 0, 2], 2, 2));
    g.s.add_continuous_effect(ContinuousEffect::ability_cost_modifier_for(source, AbilityScope::Cycling,
        ObjectFilter::new().controlled_by(ControllerConstraint::You), -2, Duration::WhileSourceOnBattlefield));
    assert_eq!(costs(&mut g), ([0, 0, 1, 0, 2], 2, 2));
}

/// "Activated abilities of creatures you control" are of permanents (CR
/// 109.2), so not the cycling of a creature card in a hand; "abilities you
/// activate" and "activated abilities" are all of them.
#[test]
fn cost_changers_reach_a_hand_only_when_they_say_so() {
    for (enchantment, want) in [("Training Grounds", [3, 3, 1]), ("Zirda, the Dawnwaker", [1, 1, 1]), ("Suppression Field", [5, 5, 4])] {
        let mut g = Game::new();
        let ids = [g.hand(0, "Homing Sliver"), g.hand(0, "Haze of Pollen"), g.creature(0, "Rootwalla")];
        assert_eq!(ids.map(|id| g.cost(id)), [3, 3, 2]);
        let changer = g.hand(0, enchantment);
        g.cast(changer);
        g.settle();
        assert_eq!(ids.map(|id| g.cost(id)), want, "{enchantment}");
    }
}

// What triggers on cycling. Before, "whenever you cycle a card" triggered on
// any discard, and "when you cycle this card" was left out.

impl Game {
    /// Discard the only card in player 0's hand to pay Wild Mongrel's cost.
    fn discard(&mut self) {
        let mongrel = self.creature(0, "Wild Mongrel");
        assert_eq!(self.count(Zone::Hand(0)), 1);
        let discard = self.abilities(mongrel).remove(0);
        self.act(discard);
        assert_eq!(self.count(Zone::Hand(0)), 0);
    }

    /// The triggered abilities of `source` on the stack, once their targets
    /// are chosen.
    fn triggers(&mut self, source: ObjectId) -> usize {
        while self.s.pending_choice.is_some() { self.next(); }
        self.s.stack.iter().filter(|e| e.source == source && matches!(e.kind, StackEntryKind::TriggeredAbility { .. })).count()
    }
}

#[test]
fn cycling_a_card_is_an_event_of_its_own() {
    let mut g = Game::new();
    let cougar = g.hand(0, "Chartooth Cougar");
    let boseiju = g.hand(0, "Boseiju, Who Endures");
    g.creature(1, "Ornithopter");
    let start = g.s.event_log.len();
    g.announce(cougar);
    let seen: Vec<_> = g.s.event_log[start..].iter().filter(|e| matches!(e, GameEvent::Discarded { .. } | GameEvent::Cycled { .. })).cloned().collect();
    assert_eq!(seen, [GameEvent::Discarded { player: 0, object_id: cougar }, GameEvent::Cycled { player: 0, object_id: cougar }]);
    // Channel discards the card too.
    g.settle();
    g.announce(boseiju);
    assert_eq!(g.s.event_log.iter().filter(|e| matches!(e, GameEvent::Cycled { .. })).count(), 1);
}

#[test]
fn a_cycle_trigger_sees_cycling_and_no_other_discard() {
    for (name, any_player) in [
        ("Invigorating Boon", true), ("Lightning Rift", true), ("Warped Researcher", true), ("Astral Slide", true), ("Stoic Champion", true),
        ("Drannith Healer", false), ("Drannith Stinger", false), ("Escape Protocol", false), ("Prickly Marmoset", false),
        ("Reptilian Reflection", false), ("Snare Tactician", false),
    ] {
        let mut start = Game::new();
        let watcher = start.creature(0, name);
        for player in [0, 1] { start.creature(player, "Ornithopter"); }
        let mut seen = Vec::new();
        for (player, card) in [(0, "Fuel the Flames"), (0, "Chartooth Cougar"), (1, "Fuel the Flames")] {
            let mut g = Game { s: start.s.clone(), ..Game::new() };
            let card = g.hand(player, card);
            g.announce(card);
            seen.push(g.triggers(watcher));
        }
        let mut g = start;
        g.hand(0, "Fuel the Flames");
        g.discard();
        seen.push(g.triggers(watcher));
        assert_eq!(seen, [1, 1, usize::from(any_player), 0], "{name}: cycling, typecycling, an opponent's, a discard");
    }
}

/// It goes on the stack above the cycling ability, so it resolves before the
/// card is drawn.
#[test]
fn a_cycle_trigger_resolves_before_the_cycling_ability() {
    let mut g = Game::new();
    let healer = g.creature(0, "Drannith Healer");
    let card = g.hand(0, "Fuel the Flames");
    let life = g.s.players[0].life;
    g.announce(card);
    assert_eq!((g.triggers(healer), g.s.stack.len()), (1, 2));
    while g.s.stack.len() == 2 { g.next(); }
    assert_eq!((g.s.players[0].life, g.count(Zone::Hand(0))), (life + 1, 0));
    g.settle();
    assert_eq!((g.s.players[0].life, g.count(Zone::Hand(0))), (life + 1, 1));
}

/// "Whenever you cycle or discard a card" triggers once for a card cycled
/// (CR 702.29d).
#[test]
fn cycle_or_discard_triggers_once() {
    for cycle in [true, false] {
        let mut g = Game::new();
        let curator = g.creature(0, "Curator of Mysteries");
        let card = g.hand(0, "Fuel the Flames");
        if cycle { g.announce(card) } else { g.discard() }
        assert_eq!(g.triggers(curator), 1, "cycled: {cycle}");
    }
}

/// "When you cycle this card and when this creature dies, you may": two
/// abilities, of which each event is one.
#[test]
fn a_sojourner_triggers_as_it_is_cycled_and_as_it_dies() {
    for name in ["Bant Sojourners", "Esper Sojourners", "Grixis Sojourners", "Jund Sojourners", "Naya Sojourners"] {
        for (cycled, yes) in [(true, true), (true, false), (false, true), (false, false)] {
            let mut g = Game::new();
            g.yes = yes;
            let bears = g.creature(1, "Grizzly Bears");
            let bolt = g.put(1, Zone::Graveyard(1), "Lightning Bolt");
            g.aim = Some(if name == "Grixis Sojourners" { bolt } else { bears });
            let sojourners = g.put(0, if cycled { Zone::Hand(0) } else { Zone::Battlefield }, name);
            if cycled {
                g.announce(sojourners);
            } else {
                Effect::DestroyPermanent { target: sojourners }.execute(&mut g.s);
                g.next();
            }
            assert_eq!(g.triggers(sojourners), 1, "{name}, cycled: {cycled}");
            g.settle();
            let soldiers = g.s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.controller == 0).count();
            let bears = g.s.objects.get(bears).unwrap();
            let did = [soldiers, g.count(Zone::Exile), bears.damage_marked as usize, bears.count_counters(CounterKind::PlusOnePlusOne) as usize];
            let mut want = [0; 4];
            // Esper's "tap or untap" is not written.
            if let Some(n) = ["Bant", "Grixis", "Jund", "Naya"].iter().position(|n| name.starts_with(n)) { want[n] = usize::from(yes); }
            assert_eq!(did, want, "{name}, cycled: {cycled}, yes: {yes}");
            assert_eq!(g.count(Zone::Hand(0)), usize::from(cycled));
        }
    }
}

/// It triggers wherever the card goes from the hand (CR 702.29c), and only
/// when it is cycled.
#[test]
fn when_you_cycle_this_card_asks_only_that_it_was_cycled() {
    let mut g = Game::new();
    let sojourners = g.hand(0, "Bant Sojourners");
    g.s.objects.get_mut(sojourners).unwrap().characteristics.keywords
        .push(KeywordAbility::Madness(ManaCost::parse("{9}").unwrap()));
    g.announce(sojourners);
    assert_eq!((g.count(Zone::Exile), g.count(Zone::Graveyard(0))), (1, 0), "madness exiles it");
    assert!(g.s.stack.iter().any(|e| e.source == sojourners && matches!(e.kind, StackEntryKind::TriggeredAbility { .. })));

    let mut g = Game::new();
    let sojourners = g.hand(0, "Bant Sojourners");
    let another = g.creature(0, "Bant Sojourners");
    g.discard();
    assert_eq!((g.triggers(sojourners), g.triggers(another)), (0, 0), "discarded");
    let [card, waiting] = ["Fuel the Flames", "Bant Sojourners"].map(|n| g.hand(0, n));
    g.announce(card);
    assert_eq!([sojourners, another, waiting].map(|id| g.triggers(id)), [0, 0, 0], "another card");
}

/// "When you cast or cycle this spell": casting another spell while it is on
/// the stack is neither.
#[test]
fn drownyard_lurker_triggers_as_it_is_cast_or_cycled() {
    let tokens = |g: &Game| g.in_zone(Zone::Battlefield, "Eldrazi Spawn");
    let mut g = Game::new();
    let lurker = g.hand(0, "Drownyard Lurker");
    g.cycle(lurker);
    assert_eq!(tokens(&g), 1);

    let mut g = Game::new();
    let [lurker, inquiry] = ["Drownyard Lurker", "Opt"].map(|n| g.hand(0, n));
    g.cast(lurker);
    g.cast(inquiry);
    g.settle();
    assert_eq!(tokens(&g), 1);
}

#[test]
fn spellpyre_phoenix_returns_if_you_cycled_two_cards() {
    // Cards cycled by player 0, by player 1, and one of player 0's discarded.
    for (mine, theirs, discard) in [(0, 0, false), (1, 1, true), (0, 2, false), (2, 0, false), (3, 1, false)] {
        let mut g = Game::new();
        g.put(0, Zone::Graveyard(0), "Spellpyre Phoenix");
        if discard {
            g.hand(0, "Fuel the Flames");
            g.discard();
            g.settle();
        }
        for (player, n) in [(0, mine), (1, theirs)] {
            for _ in 0..n {
                let card = g.hand(player, "Fuel the Flames");
                g.cycle(card);
            }
        }
        g.until(|s| s.turn.step == Step::End);
        assert_eq!(g.in_zone(Zone::Hand(0), "Spellpyre Phoenix"), usize::from(mine >= 2), "{mine}, {theirs}, {discard}");
    }
}
