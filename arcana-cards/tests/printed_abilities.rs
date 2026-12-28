// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5iw: a land whose land types an effect sets loses its printed
//! abilities (CR 305.7), of every kind, and has them again when the effect
//! ends. Shown with Spreading Seas on lands, and with Song of the Dryads,
//! which makes any permanent a Forest land.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceKind};
use arcana_core::effects::{CommodityToken, Effect, KeywordAbility, TokenDefinition};
use arcana_core::engine::{instantiate_card_object, step, try_step};
use arcana_core::events::MoveCause;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::{usable_sources, legal_actions};
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectOrPlayer, TargetChoice};
use arcana_core::triggers::{PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef, GRANTED_TRIGGER_ID_BASE};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;
use ManaColor::{Black, Blue, Colorless, Green, Red, White};

const SEAS: &str = "Spreading Seas";
const SONG: &str = "Song of the Dryads";
const COLORS: [ManaColor; 6] = [White, Blue, Black, Red, Green, Colorless];

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

struct Game { s: GameState }

impl Game {
    /// Player 0's main phase, with twenty Plains in each library.
    fn new() -> Self {
        let mut g = Game { s: GameState::new(2, 1) };
        g.s.turn.turn_number = 3;
        g.s.turn.phase = Phase::PreCombatMain;
        g.s.turn.step = Step::Main;
        g.s.priority.give_to(0);
        for p in [0, 1] {
            for _ in 0..20 {
                let id = g.put(p, Zone::Library(p), "Plains");
                g.s.player_mut(p).library_top_to_bottom.push(id);
            }
        }
        g
    }

    fn put(&mut self, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
        let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
        let id = self.s.allocate_object_id();
        self.s.objects.insert(instantiate_card_object(catalog(), id, player, zone, card));
        id
    }

    /// `name` on the battlefield as if long ago: its static abilities work,
    /// it isn't summoning sick, and nothing has seen it come.
    fn enter(&mut self, player: PlayerId, name: &str) -> ObjectId {
        let id = self.put(player, Zone::Hand(player), name);
        let id = self.s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).unwrap();
        self.s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        self.s.trigger_event_cursor = self.s.event_log.len();
        id
    }

    fn act(&mut self, what: &str, is: impl Fn(&Action) -> bool) {
        let action = legal_actions(&self.s, catalog()).into_iter().find(is).unwrap_or_else(|| panic!("{what} is legal"));
        self.s = step(self.s.clone(), action, catalog()).0;
    }

    /// Play until the stack is empty, giving the first answer to any question.
    fn resolve(&mut self) {
        loop {
            if self.s.pending_choice.is_some() {
                self.act("an answer", |a| !a.is_concede());
            } else if !self.s.stack.is_empty() {
                self.act("a pass", Action::is_pass);
            } else {
                return;
            }
        }
    }

    /// What has just happened to the state is noticed: its triggers go on the
    /// stack and resolve. Then player 0 has priority again.
    fn notice(&mut self) {
        self.act("a pass", Action::is_pass);
        self.resolve();
        self.s.priority.give_to(0);
    }

    /// Player 0 casts `name`, at `target` if it has one, and it resolves.
    /// What the card is then: its newest permanent of that name, if any.
    fn cast(&mut self, name: &str, target: Option<ObjectId>) -> Option<ObjectId> {
        let card = self.put(0, Zone::Hand(0), name);
        for color in COLORS {
            for _ in 0..3 { self.s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
        }
        self.act(name, |a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == card && targets.targets.first().and_then(object) == target));
        self.resolve();
        self.s.objects.objects_in_zone(Zone::Battlefield).filter(|o| self.name(o.id) == name).map(|o| o.id).max()
    }

    fn on(&mut self, aura: &str, host: ObjectId) -> ObjectId { self.cast(aura, Some(host)).expect("on the battlefield") }

    fn name(&self, id: ObjectId) -> &str {
        catalog().interner().resolve(self.s.objects.get(id).unwrap().characteristics.name).unwrap()
    }

    /// The colors each ability `id`'s controller can activate now adds, in
    /// the order of the abilities.
    fn taps_for(&self, id: ObjectId) -> Vec<Vec<ManaColor>> {
        let mut s = self.s.clone();
        let p = s.objects.get(id).unwrap().controller;
        s.priority.give_to(p);
        let mut acts: Vec<(usize, Action)> = legal_actions(&s, catalog()).into_iter().filter_map(|a| match &a {
            Action::ActivateAbility { source, ability_index, .. } if *source == id => Some((*ability_index, a.clone())),
            _ => None,
        }).collect();
        acts.sort_by_key(|(i, _)| *i);
        acts.into_iter().map(|(_, a)| {
            let after = step(s.clone(), a, catalog()).0;
            COLORS.into_iter().filter(|&c| after.player(p).mana_pool.count_color(c) > s.player(p).mana_pool.count_color(c)).collect()
        }).collect()
    }

    fn size(&self, id: ObjectId) -> Option<(i32, i32)> { self.s.computed_power(id).zip(self.s.computed_toughness(id)) }

    fn is(&self, id: ObjectId, types: u16) -> bool { self.s.characteristics_view(id).unwrap().types.0 & types == types }

    /// How many permanents of this name there are.
    fn count(&self, name: &str) -> usize {
        self.s.objects.objects_in_zone(Zone::Battlefield).filter(|o| self.name(o.id) == name).count()
    }

    fn lore(&self, id: ObjectId) -> Option<u32> { self.s.objects.get(id).map(|o| o.count_counters(CounterKind::Lore)) }

    fn add_lore(&mut self, id: ObjectId, count: u32) {
        Effect::AddCounters { target: id, kind: CounterKind::Lore, count }.execute(&mut self.s);
        self.notice();
    }

    /// Play on without doing anything until `done`.
    fn until(&mut self, done: impl Fn(&GameState) -> bool) {
        for _ in 0..400 {
            if done(&self.s) { return; }
            let legal = legal_actions(&self.s, catalog());
            let action = legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty()))
                .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty())))
                .or_else(|| legal.iter().find(|a| a.is_pass()))
                .or_else(|| legal.iter().find(|a| !a.is_concede())).expect("an action").clone();
            self.s = step(self.s.clone(), action, catalog()).0;
        }
        panic!("never got there: turn {} {:?}", self.s.turn.turn_number, self.s.turn.step);
    }

    fn main_phase_of_turn(&mut self, turn: u32) {
        self.until(|s| s.turn.turn_number == turn && s.turn.phase == Phase::PreCombatMain && s.stack.is_empty());
    }
}

fn object(t: &TargetChoice) -> Option<ObjectId> {
    match t {
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Some(*id),
        _ => None,
    }
}

/// The land taps for the new type's mana and nothing else, also if it
/// printed that type, and as before when the Aura has gone.
#[test]
fn an_island_taps_for_blue_alone() {
    for (name, before) in [
        ("Forest", vec![vec![Green]]), ("Island", vec![vec![Blue]]),
        ("Llanowar Wastes", vec![vec![Colorless], vec![Black], vec![Green]]),
    ] {
        let mut g = Game::new();
        let land = g.enter(0, name);
        assert_eq!(g.taps_for(land), before, "{name}");
        let printed = legal_actions(&g.s, catalog()).into_iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, ability_index: 0, .. } if *source == land)).unwrap();
        let seas = g.on(SEAS, land);
        assert_eq!(g.taps_for(land), [[Blue]], "{name}");
        assert!(try_step(&g.s, printed, catalog()).is_err(), "{name}: the engine refuses the old ability");
        g.cast("Demystify", Some(seas));
        assert_eq!(g.taps_for(land), before, "{name}, the Aura gone");
    }
}

/// Until end of turn is until then.
#[test]
fn the_abilities_come_back_as_the_turn_ends() {
    let mut g = Game::new();
    let land = g.enter(0, "Llanowar Wastes");
    let warrior = g.enter(0, "Tidal Warrior");
    g.act("Tidal Warrior", |a| matches!(a, Action::ActivateAbility { source, targets, .. }
        if *source == warrior && targets.targets.first().and_then(object) == Some(land)));
    g.resolve();
    assert_eq!(g.taps_for(land), [[Blue]]);
    g.main_phase_of_turn(4);
    assert_eq!(g.taps_for(land), [[Colorless], [Black], [Green]]);
}

/// An ability that isn't a mana ability goes too, and the land isn't shown
/// as one that has such an ability.
#[test]
fn a_land_loses_its_other_abilities() {
    let mut g = Game::new();
    let port = g.enter(0, "Rishadan Port");
    g.enter(1, "Plains");
    for _ in 0..2 { g.enter(0, "Forest"); }
    assert!(usable_sources(&g.s, 0, catalog()).contains(&port));
    let seas = g.on(SEAS, port);
    assert!(!usable_sources(&g.s, 0, catalog()).contains(&port));
    g.cast("Demystify", Some(seas));
    assert!(usable_sources(&g.s, 0, catalog()).contains(&port));
}

/// "Each land is a Swamp in addition" takes nothing.
#[test]
fn a_type_in_addition_takes_nothing() {
    let mut g = Game::new();
    let (land, citadel, forest) = (g.enter(0, "Llanowar Wastes"), g.enter(0, "Darksteel Citadel"), g.enter(0, "Forest"));
    g.enter(0, "Urborg, Tomb of Yawgmoth");
    assert_eq!(g.taps_for(land), [[Colorless], [Black], [Green], [Black]]);
    assert_eq!(g.taps_for(forest), [[Green], [Black]]);
    assert!(g.s.has_keyword(citadel, &KeywordAbility::Indestructible));
    // A land made an Island later is no Swamp any more, by timestamp, and one
    // made an Island before is both.
    g.on(SEAS, land);
    assert_eq!(g.taps_for(land), [[Blue]]);

    let mut g = Game::new();
    let land = g.enter(0, "Llanowar Wastes");
    g.on(SEAS, land);
    g.enter(0, "Urborg, Tomb of Yawgmoth");
    assert_eq!(g.taps_for(land), [[Blue], [Black]]);
}

/// Urborg made an Island makes no Swamps, itself included.
#[test]
fn urborg_made_an_island_makes_no_swamps() {
    let mut g = Game::new();
    let (forest, urborg) = (g.enter(1, "Forest"), g.enter(0, "Urborg, Tomb of Yawgmoth"));
    assert_eq!(g.taps_for(forest), [[Green], [Black]]);
    let seas = g.on(SEAS, urborg);
    assert_eq!((g.taps_for(forest), g.taps_for(urborg)), (vec![vec![Green]], vec![vec![Blue]]));
    g.cast("Demystify", Some(seas));
    assert_eq!((g.taps_for(forest), g.taps_for(urborg)), (vec![vec![Green], vec![Black]], vec![vec![Black]]));
}

/// What another effect gave the land stays, whichever came first: activated
/// abilities and a keyword.
#[test]
fn granted_abilities_stay() {
    for growth_first in [true, false] {
        let mut g = Game::new();
        let citadel = g.enter(0, "Darksteel Citadel");
        let gift = |g: &mut Game| {
            g.on("Unbridled Growth", citadel);
            g.s.add_continuous_effect(ContinuousEffect::grant_keyword(citadel, citadel, KeywordAbility::Hexproof, Duration::Permanent));
        };
        if growth_first { gift(&mut g); }
        let seas = g.on(SEAS, citadel);
        if !growth_first { gift(&mut g); }
        assert_eq!(g.taps_for(citadel), [[White], [Blue], [Black], [Red], [Green], [Blue]], "{growth_first}");
        assert_eq!(g.s.effective_keywords(citadel), [KeywordAbility::Hexproof], "{growth_first}: not indestructible");
        assert!(!g.s.has_keyword(citadel, &KeywordAbility::Indestructible));
        g.cast("Demystify", Some(seas));
        assert_eq!(g.taps_for(citadel).len(), 6);
        assert!(g.s.has_keyword(citadel, &KeywordAbility::Indestructible));
    }
}

/// With no other effect that writes keywords, they are still not read off
/// the card.
#[test]
fn a_printed_keyword_goes_by_itself() {
    let mut g = Game::new();
    let citadel = g.enter(1, "Darksteel Citadel");
    g.on(SEAS, citadel);
    assert!(!g.s.has_keyword(citadel, &KeywordAbility::Indestructible));
    assert!(g.s.effective_keywords(citadel).is_empty());
}

/// Static abilities of a later layer, and those that start in layer 4 and go
/// on in a later one: under the Song neither part applies.
#[test]
fn static_abilities_end() {
    for (name, before, under) in [
        ("Glorious Anthem", (Some((3, 3)), false), (Some((2, 2)), false)),
        ("March of the World Ooze", (Some((6, 6)), false), (Some((2, 2)), false)),
        ("Living Plane", (Some((2, 2)), true), (Some((2, 2)), false)),
    ] {
        let mut g = Game::new();
        let (bear, plains) = (g.enter(0, "Grizzly Bears"), g.enter(0, "Plains"));
        let enchantment = g.enter(0, name);
        let ooze = |g: &Game| catalog().interner().lookup("Ooze")
            .is_some_and(|t| g.s.characteristics_view(bear).unwrap().subtypes.contains(t));
        assert_eq!((g.size(bear), g.is(plains, TypeLine::CREATURE)), before, "{name}");
        assert_eq!(ooze(&g), name == "March of the World Ooze");
        let song = g.on(SONG, enchantment);
        assert_eq!((g.size(bear), g.is(plains, TypeLine::CREATURE)), under, "{name} under the Song");
        assert!(g.is(enchantment, TypeLine::LAND) && !g.is(enchantment, TypeLine::CREATURE), "{name}");
        assert!(!ooze(&g));
        g.cast("Demystify", Some(song));
        assert_eq!((g.size(bear), g.is(plains, TypeLine::CREATURE)), before, "{name}, the Song gone");
    }
}

/// The restrictions on casting that are read off the permanents.
#[test]
fn casting_restrictions_end() {
    let mut g = Game::new();
    let teferi = g.enter(0, "Teferi, Time Raveler");
    assert!(g.s.casts_restricted_to_sorcery_timing(1));
    g.on(SONG, teferi);
    assert!(!g.s.casts_restricted_to_sorcery_timing(1));

    let mut g = Game::new();
    let codie = g.enter(0, "Codie, Vociferous Codex");
    let bear = g.put(0, Zone::Hand(0), "Grizzly Bears");
    let castable = |g: &Game| {
        let mut s = g.s.clone();
        for _ in 0..2 { s.player_mut(0).mana_pool.add(ManaUnit::plain(Green, NULL_OBJECT_ID)); }
        legal_actions(&s, catalog()).iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == bear))
    };
    assert!(!castable(&g));
    // Codie forbids its controller the Song, so it comes from elsewhere.
    let song = g.enter(1, SONG);
    g.s.objects.get_mut(song).unwrap().attached_to = Some(codie);
    g.s.objects.get_mut(codie).unwrap().attachments.push(song);
    let forest = SubtypeSet([catalog().interner().lookup("Forest").unwrap()].into_iter().collect());
    g.s.add_continuous_effect(ContinuousEffect::attached_set_card_types(song, TypeLine::LAND.into(), Duration::WhileSourceOnBattlefield));
    g.s.add_continuous_effect(ContinuousEffect::attached_set_land_types(song, forest, Duration::WhileSourceOnBattlefield));
    assert!(castable(&g));
}

/// "Creatures your opponents control enter tapped", and the life for each.
#[test]
fn a_replacement_effect_and_a_trigger_end() {
    for song in [false, true] {
        let mut g = Game::new();
        let authority = g.enter(1, "Authority of the Consuls");
        if song { g.on(SONG, authority); }
        let life = g.s.player(1).life;
        let bear = g.cast("Grizzly Bears", None).unwrap();
        assert_eq!((g.s.objects.get(bear).unwrap().is_tapped(), g.s.player(1).life - life),
            if song { (false, 0) } else { (true, 1) });
    }
}

/// A permanent that has left is asked for its abilities as it last was. The
/// Song goes with it, and doesn't come between it and its trigger if it has
/// gone before.
#[test]
fn a_leaves_trigger_looks_back() {
    for (song, removed, beasts) in [(false, false, 1), (true, false, 0), (true, true, 1)] {
        let mut g = Game::new();
        let (first, second) = (g.enter(0, "Thragtusk"), g.enter(0, "Thragtusk"));
        let song = song.then(|| g.on(SONG, first));
        if removed { g.cast("Demystify", song); }
        g.cast("Vindicate", Some(first));
        assert_eq!(g.count("Beast"), beasts, "Song {song:?}, removed {removed}");
        g.cast("Vindicate", Some(second));
        assert_eq!(g.count("Beast"), beasts + 1, "the other one has its own");
    }
}

/// A Saga without its chapter abilities gets no lore counter, does nothing
/// for one, and isn't sacrificed for having them all (CR 715.3c, 715.4); it
/// goes on where it was when the Aura has gone.
#[test]
fn a_saga_stands_still() {
    for (saga, aura) in [("History of Benalia", SONG), ("Urza's Saga", SEAS)] {
        let mut g = Game::new();
        let saga_id = g.enter(0, saga);
        g.add_lore(saga_id, 1);
        let on = g.on(aura, saga_id);
        let (lore, tokens) = (g.lore(saga_id).unwrap(), g.count("Knight") + g.count("Construct"));
        g.main_phase_of_turn(5);
        assert_eq!(g.lore(saga_id), Some(lore), "{saga}: a turn later");
        g.add_lore(saga_id, 3 - lore);
        assert_eq!(g.lore(saga_id), Some(3), "{saga}: all its counters, and still there");
        assert_eq!(g.count("Knight") + g.count("Construct"), tokens, "{saga}: no chapter");
        g.cast("Demystify", Some(on));
        assert_eq!(g.lore(saga_id), None, "{saga}: over");
    }
}

/// The Saga of the test before without the Aura, so that it shows something.
#[test]
fn a_saga_goes_on_otherwise() {
    let mut g = Game::new();
    let saga = g.enter(0, "History of Benalia");
    g.add_lore(saga, 1);
    let (lore, knights) = (g.lore(saga).unwrap(), g.count("Knight"));
    g.main_phase_of_turn(5);
    assert!(g.lore(saga) == Some(lore + 1) && g.count("Knight") == knights + 1);
}

/// "You may exert this creature as it attacks": under the Song and Nature's
/// Revolt, Glorybringer attacks as a 2/2 land and isn't asked.
#[test]
fn an_attacker_without_its_text_is_not_exerted() {
    for song in [false, true] {
        let mut g = Game::new();
        let glorybringer = g.enter(0, "Glorybringer");
        g.enter(0, "Nature's Revolt");
        if song { g.on(SONG, glorybringer); }
        assert_eq!(g.size(glorybringer), Some(if song { (2, 2) } else { (4, 4) }));
        g.until(|s| legal_actions(s, catalog()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })));
        g.act("the attack", |a| matches!(a, Action::DeclareAttackers { attackers }
            if attackers.len() == 1 && attackers[0].attacker == glorybringer));
        let asked = g.s.pending_choice.as_ref().is_some_and(|c| matches!(c.kind, ChoiceKind::Exert { .. }));
        assert_eq!(asked, !song);
    }
}

/// A Treasure's ability is on the token and not in the catalog.
#[test]
fn a_treasure_under_the_song_is_a_forest() {
    let mut g = Game::new();
    Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Treasure, count: 1 }.execute(&mut g.s);
    let treasure = g.s.objects.objects_in_zone(Zone::Battlefield).next().unwrap().id;
    assert_eq!(g.taps_for(treasure).len(), 1);
    let song = g.on(SONG, treasure);
    assert_eq!(g.taps_for(treasure), [[Green]]);
    let action = legal_actions(&g.s, catalog()).into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == treasure)).unwrap();
    assert!(step(g.s.clone(), action, catalog()).0.objects.get(treasure).is_some(), "not sacrificed");
    g.cast("Demystify", Some(song));
    g.act("the Treasure", |a| matches!(a, Action::ActivateAbility { source, .. } if *source == treasure));
    assert!(g.s.objects.get(treasure).is_none_or(|o| !o.zone.is_battlefield()), "sacrificed");
}

fn whenever_you_gain_life(effect: fn(&GameState, &PendingTrigger, &CardRegistry) -> Vec<Effect>, id: u32) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        id,
        trigger_condition: TriggerCondition::LifeGained { player: ControllerConstraint::You },
        intervening_if: None,
        effect,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    }
}

fn drain_one(_: &GameState, _: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> { vec![Effect::LoseLife { player: 1, amount: 1 }] }

fn drain_four(_: &GameState, _: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> { vec![Effect::LoseLife { player: 1, amount: 4 }] }

/// A token's own trigger goes and one that an effect gave it stays, though
/// both are on the token. A copy of the token has its own again.
#[test]
fn a_token_keeps_what_it_was_given() {
    let mut g = Game::new();
    let token = TokenDefinition {
        name: catalog().interner().lookup("Bear").unwrap(), colors: ColorSet::green(), types: TypeLine::CREATURE.into(),
        subtypes: SubtypeSet::default(), power: Some(PtValue::Fixed(2)), toughness: Some(PtValue::Fixed(2)),
        keywords: Vec::new(), abilities: vec![whenever_you_gain_life(drain_one, 1)],
    };
    Effect::CreateToken { controller: 0, token }.execute(&mut g.s);
    let bear = g.s.objects.objects_in_zone(Zone::Battlefield).next().unwrap().id;
    Effect::GrantTriggeredAbility { target: bear, duration: Duration::EndOfTurn,
        ability: Box::new(whenever_you_gain_life(drain_four, GRANTED_TRIGGER_ID_BASE + 100)) }.execute(&mut g.s);
    let lost = |g: &mut Game| {
        let before = g.s.player(1).life;
        g.s.gain_life(0, 1);
        g.notice();
        before - g.s.player(1).life
    };
    assert_eq!(lost(&mut g), 5);
    let song = g.on(SONG, bear);
    assert_eq!(lost(&mut g), 4);
    Effect::CopyPermanent { target: bear }.execute(&mut g.s);
    assert_eq!(lost(&mut g), 5, "the copy's own");
    g.cast("Demystify", Some(song));
    assert_eq!(lost(&mut g), 6);
}

/// A copy of a land is a land with that text: one made an Island loses it,
/// and one copied from an Island that lost it has it (CR 707.2).
#[test]
fn copies_have_the_text_and_can_lose_it() {
    let mut g = Game::new();
    let land = g.enter(0, "Llanowar Wastes");
    let printed = [[Colorless], [Black], [Green]];
    let copy_of = |g: &mut Game, id| {
        Effect::CopyPermanent { target: id }.execute(&mut g.s);
        g.s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).max().unwrap()
    };
    let copy = copy_of(&mut g, land);
    assert_eq!(g.taps_for(copy), printed);
    g.on(SEAS, copy);
    assert_eq!((g.taps_for(copy), g.taps_for(land)), (vec![vec![Blue]], printed.map(Vec::from).to_vec()));
    let second = copy_of(&mut g, copy);
    assert_eq!(g.taps_for(second), printed);
}
