// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5iy: in layer 4 an effect on permanents of a type waits for what gives
//! or takes that type (CR 613.8), and its power and toughness follow the
//! permanents it applied to there (CR 613.6). A1.5iw: a printed ability of
//! a land waits for what sets the land's type and so ends it (CR 305.7).
//! Shown with made-up statics.

use arcana_core::layers::{push_static_ability, ContinuousEffect, Duration, StaticAbilityDef};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{Color, ColorSet, PtValue, SmallString, StringInterner, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

const FOREST: SmallString = 7;
const OOZE: SmallString = 8;
const FROG: SmallString = 9;
const WHILE: Duration = Duration::WhileSourceOnBattlefield;

struct Board { s: GameState }

/// What a permanent is, as the tests ask: land, creature, its subtypes of the
/// three above, and its size.
type Is = (bool, bool, Vec<SmallString>, Option<(i32, i32)>);

impl Board {
    fn new() -> Self { Board { s: GameState::new(2, 0) } }

    fn enter(&mut self, chars: Characteristics) -> ObjectId {
        let id = self.s.allocate_object_id();
        self.s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, chars));
        self.s.stamp_object(id, None);
        self.s.install_printed_statics(id);
        id
    }

    fn permanent(&mut self, types: u16, size: Option<(i32, i32)>) -> ObjectId {
        self.enter(Characteristics {
            colors: ColorSet::green(),
            types: TypeLine(types),
            power: size.map(|(p, _)| PtValue::Fixed(p)),
            toughness: size.map(|(_, t)| PtValue::Fixed(t)),
            ..Default::default()
        })
    }

    fn creature(&mut self) -> ObjectId { self.permanent(TypeLine::CREATURE, Some((1, 1))) }

    fn land(&mut self) -> ObjectId { self.permanent(TypeLine::LAND, None) }

    /// An enchantment with one static ability of these parts.
    fn enchantment(&mut self, parts: Vec<ContinuousEffect>) -> ObjectId { self.enchantment_with(vec![parts]) }

    fn enchantment_with(&mut self, abilities: Vec<Vec<ContinuousEffect>>) -> ObjectId {
        let mut chars = Characteristics { types: TypeLine::ENCHANTMENT.into(), ..Default::default() };
        for parts in abilities { push_static_ability(&mut chars, StaticAbilityDef::new(parts)); }
        self.enter(chars)
    }

    fn is(&self, id: ObjectId) -> Is {
        let c = self.s.compute_characteristics(id).unwrap();
        (c.types.is_land(), c.types.is_creature(),
            [FOREST, OOZE, FROG].into_iter().filter(|t| c.subtypes.0.contains(t)).collect(),
            self.s.computed_power(id).zip(self.s.computed_toughness(id)))
    }
}

fn subtype(t: SmallString) -> SubtypeSet { SubtypeSet([t].into_iter().collect()) }

fn lands() -> ObjectFilter { ObjectFilter { types: Some(TypeLine::LAND.into()), ..ObjectFilter::default() } }

/// "Creatures are Forest lands in addition to their other types" (Ashaya).
fn creatures_are_forests() -> Vec<ContinuousEffect> {
    vec![
        ContinuousEffect::filtered_add_type(NULL_OBJECT_ID, ObjectFilter::creature(), TypeLine::LAND.into(), WHILE),
        ContinuousEffect::filtered_add_subtypes(NULL_OBJECT_ID, ObjectFilter::creature(), subtype(FOREST), WHILE),
    ]
}

/// "All lands are 2/2 creatures that are still lands" (Nature's Revolt).
fn lands_are_creatures() -> Vec<ContinuousEffect> {
    vec![
        ContinuousEffect::filtered_add_type(NULL_OBJECT_ID, lands(), TypeLine::CREATURE.into(), WHILE),
        ContinuousEffect::filtered_set_base_pt(NULL_OBJECT_ID, lands(), 2, 2, WHILE),
    ]
}

/// "Creatures have base power and toughness 6/6 and are Oozes in addition to
/// their other types" (March of the World Ooze).
fn creatures_are_oozes() -> Vec<ContinuousEffect> {
    vec![
        ContinuousEffect::filtered_add_subtypes(NULL_OBJECT_ID, ObjectFilter::creature(), subtype(OOZE), WHILE),
        ContinuousEffect::filtered_set_base_pt(NULL_OBJECT_ID, ObjectFilter::creature(), 6, 6, WHILE),
    ]
}

/// With a creature and a land, each of the two makes something the other
/// applies to, so they go by timestamp (CR 613.8b). Neither permanent shows
/// that by itself: for the land alone only the first waits, and for the
/// creature alone only the second.
#[test]
fn two_abilities_that_wait_for_each_other_go_by_timestamp() {
    let mut b = Board::new();
    let (creature, land) = (b.creature(), b.land());
    b.enchantment(creatures_are_forests());
    b.enchantment(lands_are_creatures());
    assert_eq!(b.is(creature), (true, true, vec![FOREST], Some((2, 2))));
    assert_eq!(b.is(land), (true, true, vec![], Some((2, 2))), "no creature when Forests were made");

    let mut b = Board::new();
    let (creature, land) = (b.creature(), b.land());
    b.enchantment(lands_are_creatures());
    b.enchantment(creatures_are_forests());
    assert_eq!(b.is(creature), (true, true, vec![FOREST], Some((1, 1))), "no land when 2/2s were made");
    assert_eq!(b.is(land), (true, true, vec![FOREST], Some((2, 2))));
}

/// Without a creature the second does not wait, and the first does. The
/// answer for the land changes as the creature comes and goes.
#[test]
fn what_waits_depends_on_the_whole_board() {
    let mut b = Board::new();
    let land = b.land();
    b.enchantment(creatures_are_forests());
    b.enchantment(lands_are_creatures());
    let forest = (true, true, vec![FOREST], Some((2, 2)));
    assert_eq!(b.is(land), forest);
    let creature = b.creature();
    assert_eq!(b.is(land), (true, true, vec![], Some((2, 2))));
    b.s.objects.remove(creature);
    assert_eq!(b.is(land), forest);
}

/// "Creatures are Oozes" waits for what makes something a creature, and its
/// 6/6 goes to the same permanents, also when their types change again.
#[test]
fn power_and_toughness_follow_the_types() {
    for early in [true, false] {
        let mut b = Board::new();
        let vehicle = b.permanent(TypeLine::ARTIFACT, Some((3, 3)));
        if early { b.enchantment(creatures_are_oozes()); }
        b.s.add_continuous_effect(ContinuousEffect::add_type(vehicle, vehicle, TypeLine::CREATURE.into(), Duration::EndOfTurn));
        if !early { b.enchantment(creatures_are_oozes()); }
        assert_eq!(b.is(vehicle), (false, true, vec![OOZE], Some((6, 6))), "{early}");
        b.s.add_continuous_effect(ContinuousEffect::set_creature_types(vehicle, vehicle, subtype(FROG), Duration::EndOfTurn));
        assert_eq!(b.is(vehicle), (false, true, vec![FROG], Some((6, 6))), "a Frog, and still 6/6");
        b.s.expire_end_of_turn_effects();
        assert_eq!(b.is(vehicle), (false, false, vec![], Some((3, 3))));
    }
}

/// "Lands that aren't Forests are 2/2 creatures" waits for nothing, and
/// "creatures are Forests" waits for it. The land is a Forest when the layer
/// is done, and still the 2/2 it was made in the first of them.
#[test]
fn power_and_toughness_ask_nothing_again() {
    let not_forests = || ObjectFilter { not_subtypes: Some(vec![FOREST]), ..lands() };
    let creatures_of_them = || vec![
        ContinuousEffect::filtered_add_type(NULL_OBJECT_ID, not_forests(), TypeLine::CREATURE.into(), WHILE),
        ContinuousEffect::filtered_set_base_pt(NULL_OBJECT_ID, not_forests(), 2, 2, WHILE),
    ];
    let forests_of_them = || vec![
        ContinuousEffect::filtered_add_subtypes(NULL_OBJECT_ID, ObjectFilter::creature(), subtype(FOREST), WHILE)];
    for early in [true, false] {
        let mut b = Board::new();
        let land = b.land();
        for first in [early, !early] { b.enchantment(if first { creatures_of_them() } else { forests_of_them() }); }
        assert_eq!(b.is(land), (true, true, vec![FOREST], Some((2, 2))), "{early}");
    }
}

/// What waits for what is asked again after each ability (CR 613.8c). "Lands
/// are Forests" has nothing to apply to until something is a land, and only
/// then does "Forests are creatures" wait for it.
#[test]
fn a_dependency_can_start_part_way() {
    let forests_are_creatures = || vec![ContinuousEffect::filtered_add_type(NULL_OBJECT_ID,
        ObjectFilter { subtypes: Some(vec![FOREST]), ..ObjectFilter::default() }, TypeLine::CREATURE.into(), WHILE)];
    let lands_are_forests = || vec![ContinuousEffect::filtered_add_subtypes(NULL_OBJECT_ID, lands(), subtype(FOREST), WHILE)];
    for land_first in [true, false] {
        let mut b = Board::new();
        let relic = b.permanent(TypeLine::ARTIFACT, None);
        let becomes_a_land = ContinuousEffect::add_type(relic, relic, TypeLine::LAND.into(), Duration::EndOfTurn);
        if land_first { b.s.add_continuous_effect(becomes_a_land.clone()); }
        b.enchantment(forests_are_creatures());
        if !land_first { b.s.add_continuous_effect(becomes_a_land); }
        b.enchantment(lands_are_forests());
        // First of all, "Forests are creatures" waits for nothing and finds
        // nothing.
        assert_eq!(b.is(relic), (true, land_first, vec![FOREST], None));
    }
}

/// Two abilities of one permanent are two steps, and one can wait for the
/// other.
#[test]
fn an_ability_waits_for_another_of_the_same_card() {
    let mut b = Board::new();
    let relic = b.permanent(TypeLine::ARTIFACT, None);
    let artifacts = ObjectFilter { types: Some(TypeLine::ARTIFACT.into()), ..ObjectFilter::default() };
    b.enchantment_with(vec![creatures_are_oozes(),
        vec![ContinuousEffect::filtered_add_type(NULL_OBJECT_ID, artifacts, TypeLine::CREATURE.into(), WHILE)]]);
    assert_eq!(b.is(relic), (false, true, vec![OOZE], Some((6, 6))));
}

/// The effects of one spell wait if any of them asks for what another changes,
/// and are waited for if any of them changes it, whatever came between.
#[test]
fn every_effect_of_a_spell_counts() {
    let mut b = Board::new();
    let (relic, land) = (b.permanent(TypeLine::ARTIFACT, None), b.land());
    let artifacts = || ObjectFilter { types: Some(TypeLine::ARTIFACT.into()), ..ObjectFilter::default() };
    let becomes = |filter, t| ContinuousEffect::filtered_add_subtypes(land, filter, subtype(t), Duration::EndOfTurn);
    for (spell, effects) in [
        // The second asks for creatures, and the first does not.
        (90, vec![becomes(lands(), FROG), becomes(ObjectFilter::creature(), OOZE)]),
        // This has nothing to do with either of the others.
        (91, vec![ContinuousEffect::add_subtypes(land, land, subtype(FOREST), Duration::EndOfTurn)]),
        // The second makes creatures, and the first does not.
        (92, vec![becomes(artifacts(), FROG),
            ContinuousEffect::filtered_add_type(land, artifacts(), TypeLine::CREATURE.into(), Duration::EndOfTurn)]),
    ] {
        b.s.currently_resolving = Some(spell);
        for effect in effects { b.s.add_continuous_effect(effect); }
    }
    b.s.currently_resolving = None;
    assert_eq!(b.is(relic), (false, true, vec![OOZE, FROG], None));
    assert_eq!(b.is(land), (true, false, vec![FOREST, FROG], None));
}

/// Whatever a filter asks of types, subtypes or supertypes, an effect that
/// comes later and changes the answer goes first.
#[test]
fn every_question_about_types_waits() {
    const LEGENDARY: SupertypeSet = SupertypeSet(SupertypeSet::LEGENDARY);
    const END: Duration = Duration::EndOfTurn;
    let artifact: fn(ObjectId) -> ContinuousEffect = |id| ContinuousEffect::add_type(id, id, TypeLine::ARTIFACT.into(), END);
    let ooze: fn(ObjectId) -> ContinuousEffect = |id| ContinuousEffect::add_subtypes(id, id, subtype(OOZE), END);
    let legendary: fn(ObjectId) -> ContinuousEffect = |id| ContinuousEffect::add_supertypes(id, id, LEGENDARY, END);
    let any = ObjectFilter::default;
    for (n, (filter, change, after)) in [
        (ObjectFilter { types_any: Some(TypeLine::ARTIFACT.into()), ..any() }, artifact, true),
        (ObjectFilter { not_types: Some(TypeLine::ARTIFACT.into()), ..ObjectFilter::creature() }, artifact, false),
        (ObjectFilter { subtypes: Some(vec![OOZE]), ..any() }, ooze, true),
        (ObjectFilter { subtypes_any: Some(vec![OOZE]), ..any() }, ooze, true),
        (ObjectFilter { not_subtypes: Some(vec![OOZE]), ..ObjectFilter::creature() }, ooze, false),
        (ObjectFilter { supertypes: Some(LEGENDARY), ..any() }, legendary, true),
        (ObjectFilter { not_supertypes: Some(LEGENDARY), ..ObjectFilter::creature() }, legendary, false),
    ].into_iter().enumerate() {
        let mut b = Board::new();
        let creature = b.creature();
        b.enchantment(vec![ContinuousEffect::filtered_add_subtypes(NULL_OBJECT_ID, filter, subtype(FROG), WHILE)]);
        assert_eq!(b.is(creature).2.contains(&FROG), !after, "{n}, before");
        b.s.add_continuous_effect(change(creature));
        assert_eq!(b.is(creature).2.contains(&FROG), after, "{n}, after");
    }
}

/// "Becomes an Island" for `land`, until end of turn.
fn becomes_an_island(land: ObjectId) -> ContinuousEffect {
    ContinuousEffect::set_land_types(land, land, island(), Duration::EndOfTurn)
}

fn island() -> SubtypeSet { subtype(StringInterner::new().lookup("Island").unwrap()) }

impl Board {
    /// A land with one printed static ability of these parts.
    fn land_with(&mut self, parts: Vec<ContinuousEffect>) -> ObjectId {
        let mut chars = Characteristics { types: TypeLine::LAND.into(), ..Default::default() };
        push_static_ability(&mut chars, StaticAbilityDef::new(parts));
        self.enter(chars)
    }

    fn attach(&mut self, attachment: ObjectId, host: ObjectId) {
        self.s.objects.get_mut(attachment).unwrap().attached_to = Some(host);
        self.s.objects.get_mut(host).unwrap().attachments.push(attachment);
    }
}

/// A land with "all lands are 2/2 creatures" that becomes an Island loses
/// that, and it never applied, whichever came first: "existence" in CR
/// 613.8a. Neither does its power and toughness, in a later layer.
#[test]
fn a_printed_ability_waits_for_what_ends_it() {
    for ability_first in [true, false] {
        let mut b = Board::new();
        let (plain, source) = (b.land(), b.land_with(lands_are_creatures()));
        let made = (true, true, vec![], Some((2, 2)));
        assert_eq!((b.is(plain), b.is(source)), (made.clone(), made.clone()));
        b.s.add_continuous_effect(becomes_an_island(source));
        if !ability_first { b.s.stamp_object(source, None); }
        let bare = (true, false, vec![], None);
        assert_eq!((b.is(plain), b.is(source)), (bare.clone(), bare), "{ability_first}");
        assert!(!b.s.has_printed_abilities(source) && b.s.has_printed_abilities(plain));
        b.s.expire_end_of_turn_effects();
        assert_eq!((b.is(plain), b.is(source)), (made.clone(), made));
        assert!(b.s.has_printed_abilities(source));
    }
}

/// Only a land loses its abilities so. An effect aimed at one that is a land
/// no more takes nothing from it.
#[test]
fn what_is_no_land_keeps_its_abilities() {
    use arcana_core::effects::KeywordAbility::Flying;
    let mut b = Board::new();
    for (types, keeps) in [(TypeLine::CREATURE, true), (TypeLine::CREATURE | TypeLine::LAND, false)] {
        let id = b.enter(Characteristics { types: TypeLine(types), keywords: vec![Flying], ..Default::default() });
        b.s.add_continuous_effect(becomes_an_island(id));
        assert_eq!((b.s.has_printed_abilities(id), b.s.has_keyword(id, &Flying)), (keeps, keeps));
    }
}

/// Two lands, each with "the land this is attached to is an Island", on each
/// other. Each would end the other's ability, so they go by timestamp, and
/// the first to apply ends the second.
#[test]
fn abilities_that_end_each_other_go_by_timestamp() {
    let mut b = Board::new();
    let [one, two] = [(); 2].map(|_|
        b.land_with(vec![ContinuousEffect::attached_set_land_types(NULL_OBJECT_ID, island(), WHILE)]));
    b.attach(one, two);
    b.attach(two, one);
    let have = |b: &Board| [one, two].map(|id| b.s.has_printed_abilities(id));
    assert_eq!(have(&b), [true, false]);
    b.s.stamp_object(one, None);
    assert_eq!(have(&b), [false, true]);
}

/// An ability that starts after layer 4 ends, and one that started before it
/// goes on (CR 613.6).
#[test]
fn only_an_ability_that_has_not_started_ends() {
    let mut b = Board::new();
    let creature = b.creature();
    let red = b.land_with(vec![ContinuousEffect::attached_set_colors(NULL_OBJECT_ID, ColorSet::red(), WHILE)]);
    let control = b.land_with(vec![ContinuousEffect::attached_control(NULL_OBJECT_ID, WHILE)]);
    for land in [red, control] { b.attach(land, creature); }
    let color = |b: &Board| b.s.compute_characteristics(creature).unwrap().colors;
    let live = |b: &Board| [red, control].map(|id| b.s.continuous_effects.iter()
        .find(|e| e.source == id && e.printed.is_some()).unwrap().is_live(&b.s));
    assert_eq!((color(&b), live(&b)), (ColorSet::red(), [true, true]));
    for land in [red, control] { b.s.add_continuous_effect(becomes_an_island(land)); }
    assert_eq!((color(&b), live(&b)), (ColorSet::green(), [false, true]));
}

/// "Has protection from red" from a land that has become an Island takes no
/// red Aura off, though another protection is there that spares it.
#[test]
fn an_ended_protection_removes_nothing() {
    use arcana_core::effects::ProtectionQuality;
    use arcana_core::layers::ProtectionExemption;
    let from_red = |spares| vec![ContinuousEffect::attached_protection(
        NULL_OBJECT_ID, ProtectionQuality::Color(Color::Red), spares, WHILE)];
    let mut b = Board::new();
    let creature = b.creature();
    let land = b.land_with(from_red(ProtectionExemption::None));
    let aura = b.enchantment(from_red(ProtectionExemption::SourceAura));
    b.s.objects.get_mut(aura).unwrap().characteristics.colors = ColorSet::red();
    for attachment in [land, aura] { b.attach(attachment, creature); }
    assert!(b.s.is_protected_from_attachment(creature, aura));
    b.s.add_continuous_effect(becomes_an_island(land));
    assert!(!b.s.is_protected_from_attachment(creature, aura));
}
