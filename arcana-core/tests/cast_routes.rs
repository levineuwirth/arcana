// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Every way to cast a spell asks the same questions (audit L3-3; A1.5z,
//! A1.5aj, A1.5av; Comprehensive Rules of November 6, 2026).
//!
//! A card is cast from hand, from the top of the library, for its flashback
//! or madness cost, as a modal double-faced back, as the right half of a
//! split card, as an Adventure, as the creature of an Adventure in exile, or
//! by an impulse permission. Each test asks one question of all nine: is the
//! limit on casts met (601.3), may this type of spell be cast (601.3), is it
//! the time (601.3b, 702.8a), what does it cost after increases, reductions,
//! kicker and X (601.2f, 118.9d), which modes and targets (601.2b-c), and
//! what may be tapped or exiled to pay (702.51, 702.66, 702.126). Only the
//! face being cast is read (709.3a, 716.3a).
//!
//! The cards here are made for the test.

use arcana_core::actions::{Action, AdditionalCostPayment, CastModifier};
use arcana_core::effects::{Effect, KeywordAbility as K};
use arcana_core::engine::step;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::{casts_without_paying, legal_actions};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, PlayFromExile, PlayUntil};
use arcana_core::registry::{
    CardDefinition, CardFace, CardRegistry, CastRestriction, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way { Hand, Library, Flashback, Madness, Back, RightHalf, Adventure, AdventureCreature, Impulse }
use Way::*;

const WAYS: [Way; 9] =
    [Hand, Library, Flashback, Madness, Back, RightHalf, Adventure, AdventureCreature, Impulse];

const INSTANT: u16 = TypeLine::INSTANT;
const SORCERY: u16 = TypeLine::SORCERY;
const CREATURE: u16 = TypeLine::CREATURE;
/// What the impulse way gives a card in exile.
const MAY_PLAY: Option<PlayFromExile> = Some(PlayFromExile { lands: true, until: PlayUntil::EndOfTurn, since: 0, one_of: None });
/// What the other face costs: more than any pool here holds.
const DEAR: &str = "{9}{9}";

impl Way {
    fn modifier(self) -> CastModifier {
        match self {
            Hand => CastModifier::None,
            Library => CastModifier::TopOfLibrary,
            Flashback => CastModifier::Flashback,
            Madness => CastModifier::Madness,
            Back => CastModifier::MdfcBack,
            RightHalf => CastModifier::SplitRight,
            Adventure => CastModifier::Adventure,
            AdventureCreature => CastModifier::AdventureCreature,
            Impulse => CastModifier::ImpulsePlay,
        }
    }
    fn zone(self) -> Zone {
        match self {
            Hand | Back | RightHalf | Adventure => Zone::Hand(0),
            Library => Zone::Library(0),
            Flashback => Zone::Graveyard(0),
            Madness | AdventureCreature | Impulse => Zone::Exile,
        }
    }
}

/// The face that is cast. On the way that casts the creature of an
/// Adventure it is a creature whatever `types` says.
#[derive(Clone)]
struct Spell { types: u16, cost: &'static str, keywords: Vec<K>, modal: bool }

fn spell(types: u16, cost: &'static str) -> Spell { Spell { types, cost, keywords: Vec::new(), modal: false } }

fn cost(s: &str) -> ManaCost { ManaCost::parse(s).unwrap() }

/// Gains 1 life, or 1 for the first mode and 10 for the second.
fn gain(_: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    let first = [0];
    let modes: &[usize] = e.modes.first().map_or(&first[..], |m| &m.mode_indices);
    modes.iter().map(|&m| Effect::GainLife { player: e.controller, amount: 10u32.pow(m as u32) }).collect()
}

fn ability(modal: bool) -> SpellAbilityDef {
    let clause = |n: u32| ModeClause { text: format!("You gain {n} life."), target_requirements: Vec::new() };
    SpellAbilityDef {
        text: "You gain life.".into(),
        target_requirements: Vec::new(),
        modal: modal.then(|| ModalSpec { min_modes: 1, max_modes: 1, clauses: vec![clause(1), clause(10)] }),
        effect: gain,
    }
}

fn sheet(reg: &mut CardRegistry, name: &str, types: u16, mana: &str, keywords: Vec<K>) -> Characteristics {
    let creature = types & CREATURE != 0;
    Characteristics {
        name: reg.interner_mut().intern(name),
        types: TypeLine(types),
        mana_cost: Some(cost(mana)),
        keywords,
        power: creature.then_some(PtValue::Fixed(2)),
        toughness: creature.then_some(PtValue::Fixed(2)),
        ..Default::default()
    }
}

/// The card that is cast as `sp` this way. The face not cast is a creature
/// or, on a split card, a sorcery; `front` gives it a modal ability.
fn card(reg: &mut CardRegistry, way: Way, sp: &Spell, modal_front: bool) -> CardId {
    let types = if way == AdventureCreature { CREATURE } else { sp.types };
    let one_sheet = matches!(way, Hand | Library | Flashback | Madness | AdventureCreature | Impulse);
    if one_sheet {
        let mut keywords = sp.keywords.clone();
        let mana = match way {
            Flashback => { keywords.push(K::Flashback(cost(sp.cost))); DEAR }
            Madness => { keywords.push(K::Madness(cost(sp.cost))); DEAR }
            _ => sp.cost,
        };
        let chars = sheet(reg, "The spell", types, mana, keywords);
        let mut def = CardDefinition::new(chars.name, chars);
        if types & CREATURE == 0 { def = def.with_spell_ability(ability(sp.modal)); }
        if way == AdventureCreature {
            let a = sheet(reg, "Its adventure", INSTANT, DEAR, Vec::new());
            def = def.with_adventure(CardFace { name: a.name, characteristics: a, spell_ability: Some(ability(false)) });
        }
        return reg.register(def);
    }
    let front = sheet(reg, "The other face", if way == RightHalf { SORCERY } else { CREATURE }, DEAR, Vec::new());
    let mut def = CardDefinition::new(front.name, front);
    if way == RightHalf || modal_front { def = def.with_spell_ability(ability(modal_front)); }
    let chars = sheet(reg, "The spell", types, sp.cost, sp.keywords.clone());
    let spell_ability = (types & CREATURE == 0).then(|| ability(sp.modal));
    let face = CardFace { name: chars.name, characteristics: chars, spell_ability };
    reg.register(match way {
        Back => def.with_mdfc_back(face),
        RightHalf => def.with_split_right(face),
        _ => def.with_adventure(face),
    })
}

struct Table { reg: CardRegistry, s: GameState, id: ObjectId, way: Way }

fn put(s: &mut GameState, reg: &CardRegistry, p: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, p, zone, card, chars));
    if zone == Zone::Library(p) { s.player_mut(p).library_top_to_bottom.insert(0, id); }
    id
}

/// Player 0 has priority with `red` red mana in the main phase of `active`,
/// and the card where this way casts it from.
fn table_with(way: Way, sp: &Spell, modal_front: bool, active: PlayerId, red: u32) -> Table {
    let mut reg = CardRegistry::new();
    let the_card = card(&mut reg, way, sp, modal_front);
    let mut s = GameState::new(2, 7);
    s.turn.turn_number = 3;
    s.turn.active_player = active;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    let id = put(&mut s, &reg, 0, the_card, way.zone());
    let obj = s.objects.get_mut(id).unwrap();
    match way {
        Madness => obj.madness_pending = true,
        AdventureCreature => obj.adventure_exile_pending = true,
        Impulse => obj.play_from_exile = MAY_PLAY,
        _ => {}
    }
    let mut t = Table { reg, s, id, way };
    if way == Library {
        t.rule(0, |src| ContinuousEffect::play_from_top_of_library(src, Duration::WhileSourceOnBattlefield));
    }
    if red > 0 { t.s.player_mut(0).mana_pool.add_mana(ManaColor::Red, red, 0); }
    t
}

fn table(way: Way, sp: &Spell, active: PlayerId, red: u32) -> Table { table_with(way, sp, false, active, red) }

impl Table {
    /// A new card of these types in `zone`, player `p`'s.
    fn thing(&mut self, p: PlayerId, zone: Zone, types: u16) -> ObjectId {
        let name = format!("Thing {}", self.reg.len());
        let chars = sheet(&mut self.reg, &name, types, "{1}", Vec::new());
        let card = self.reg.register(CardDefinition::new(chars.name, chars));
        put(&mut self.s, &self.reg, p, card, zone)
    }
    /// An enchantment of player `p` with this effect.
    fn rule(&mut self, p: PlayerId, effect: impl Fn(ObjectId) -> ContinuousEffect) {
        let src = self.thing(p, Zone::Battlefield, TypeLine::ENCHANTMENT);
        self.s.add_continuous_effect(effect(src));
    }
    fn casts(&self) -> Vec<Action> {
        legal_actions(&self.s, &self.reg).into_iter()
            .filter(|a| matches!(a, Action::CastSpell { object_id, cast_modifier, .. }
                if *object_id == self.id && *cast_modifier == self.way.modifier()))
            .collect()
    }
    fn offered(&self) -> bool { !self.casts().is_empty() }
    /// Take the first offered cast that `pick` likes; it must reach the stack.
    fn cast(&self, pick: impl Fn(&Action) -> bool) -> GameState {
        let casts = self.casts();
        let a = casts.iter().find(|a| pick(a))
            .unwrap_or_else(|| panic!("{:?}: no such cast among {casts:?}", self.way)).clone();
        let after = step(self.s.clone(), a.clone(), &self.reg).0;
        assert_eq!(after.stack.len(), 1, "{:?}: an offered cast puts the spell on the stack: {a:?}", self.way);
        after
    }
}

/// The ways on which `f` finds something wrong, with what it says.
fn check(f: impl Fn(Way) -> Result<(), String>) {
    let bad: Vec<String> = WAYS.iter().filter_map(|&w| f(w).err().map(|e| format!("{w:?}: {e}"))).collect();
    assert!(bad.is_empty(), "{} of {} ways:\n{}", bad.len(), WAYS.len(), bad.join("\n"));
}

fn want(ok: bool, what: &str) -> Result<(), String> { if ok { Ok(()) } else { Err(what.to_string()) } }

const ALWAYS: Duration = Duration::WhileSourceOnBattlefield;

/// Player 0 casts a free instant from hand and it resolves.
fn cast_another(t: &mut Table) {
    let chars = sheet(&mut t.reg, "Another spell", INSTANT, "{0}", Vec::new());
    let def = CardDefinition::new(chars.name, chars).with_spell_ability(ability(false));
    let card = t.reg.register(def);
    let id = put(&mut t.s, &t.reg, 0, card, Zone::Hand(0));
    let a = legal_actions(&t.s, &t.reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id)).expect("the free instant");
    t.s = step(t.s.clone(), a, &t.reg).0;
    while !t.s.stack_is_empty() { t.s = step(t.s.clone(), Action::PassPriority, &t.reg).0; }
}

/// Rule of Law: "Each player can't cast more than one spell each turn."
#[test]
fn a_limit_on_casts_holds_every_way() {
    check(|way| {
        let mut t = table(way, &spell(INSTANT, "{R}"), 0, 1);
        cast_another(&mut t);
        want(t.offered(), "a second spell is offered with no limit out")?;
        t.rule(1, |src| ContinuousEffect::spell_cast_limit(
            src, ObjectFilter::default(), ControllerConstraint::Any, 1, ALWAYS));
        want(!t.offered(), "a second spell is offered past the limit of one")
    });
}

/// Deafening Silence: only the face being cast counts as noncreature.
#[test]
fn a_limit_on_casts_reads_the_face_being_cast() {
    check(|way| {
        let mut t = table(way, &spell(INSTANT, "{R}"), 0, 1);
        cast_another(&mut t);
        let creatures = || ObjectFilter { types: Some(TypeLine(CREATURE)), ..ObjectFilter::default() };
        t.rule(1, |src| ContinuousEffect::spell_cast_limit(src, creatures(), ControllerConstraint::Any, 0, ALWAYS));
        want(t.offered() == (way != AdventureCreature), "a limit on creature spells read the wrong face")
    });
}

/// "You can't cast noncreature spells", or creature spells.
#[test]
fn a_ban_on_a_type_of_spell_holds_every_way() {
    check(|way| for_ban(way, CastRestriction::Noncreature, way != AdventureCreature)
        .and_then(|()| for_ban(way, CastRestriction::Creatures, way == AdventureCreature)));
}

fn for_ban(way: Way, ban: CastRestriction, stopped: bool) -> Result<(), String> {
    let mut t = table(way, &spell(INSTANT, "{R}"), 0, 1);
    let chars = sheet(&mut t.reg, "The ban", TypeLine::ENCHANTMENT, "{1}", Vec::new());
    let def = CardDefinition::new(chars.name, chars).with_cant_cast(ban);
    let card = t.reg.register(def);
    put(&mut t.s, &t.reg, 0, card, Zone::Battlefield);
    want(t.offered() != stopped, &format!("{ban:?}: offered is {}", t.offered()))
}

/// Vedalken Orrery: "You may cast spells as though they had flash."
#[test]
fn a_flash_permission_holds_every_way() {
    check(|way| {
        let mut t = table(way, &spell(SORCERY, "{R}"), 1, 1);
        want(!t.offered(), "a sorcery or creature is offered on the other player's turn")?;
        t.rule(0, |src| ContinuousEffect::cast_as_though_flash(src, ObjectFilter::default(), ALWAYS));
        want(t.offered(), "not offered as though it had flash")
    });
}

/// Yeva: "You may cast creature spells as though they had flash" is about
/// the face being cast, not the card's other one.
#[test]
fn a_flash_permission_reads_the_face_being_cast() {
    check(|way| {
        let mut t = table(way, &spell(SORCERY, "{R}"), 1, 1);
        let creatures = ObjectFilter { types: Some(TypeLine(CREATURE)), ..ObjectFilter::default() };
        t.rule(0, |src| ContinuousEffect::cast_as_though_flash(src, creatures.clone(), ALWAYS));
        want(t.offered() == (way == AdventureCreature), "flash for creature spells read the wrong face")
    });
}

/// A face that itself has flash.
#[test]
fn flash_holds_every_way() {
    check(|way| {
        let mut sp = spell(SORCERY, "{R}");
        sp.keywords.push(K::Flash);
        want(table(way, &sp, 1, 1).offered(), "a face with flash waits for its caster's main phase")
    });
}

/// A sorcery half is a sorcery though the other half is an instant (709.3a).
#[test]
fn a_split_cards_left_half_keeps_its_own_time() {
    let mut reg = CardRegistry::new();
    let left = sheet(&mut reg, "Left", SORCERY, "{R}", Vec::new());
    let right = sheet(&mut reg, "Right", INSTANT, "{R}", Vec::new());
    let card = reg.register(CardDefinition::new(left.name, left).with_spell_ability(ability(false))
        .with_split_right(CardFace { name: right.name, characteristics: right, spell_ability: Some(ability(false)) }));
    let mut s = GameState::new(2, 7);
    s.turn.active_player = 1;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);
    let id = put(&mut s, &reg, 0, card, Zone::Hand(0));
    let ways: Vec<CastModifier> = legal_actions(&s, &reg).iter().filter_map(|a| match a {
        Action::CastSpell { object_id, cast_modifier, .. } if *object_id == id => Some(*cast_modifier),
        _ => None,
    }).collect();
    assert_eq!(ways, [CastModifier::SplitRight], "only the instant half on the other player's turn");
}

/// From the top of the library or impulse exile a split card is cast as its
/// left half: that half's cost, and that half on the stack (709.3b).
#[test]
fn a_split_card_is_cast_as_a_half_from_anywhere() {
    for way in [Hand, Library, Impulse] {
        let mut t = table(way, &spell(INSTANT, "{R}"), 0, 1);
        let left = sheet(&mut t.reg, "Left", INSTANT, "{R}", Vec::new());
        let right = sheet(&mut t.reg, "Right", INSTANT, "{4}{R}", Vec::new());
        let name = left.name;
        let card = t.reg.register(CardDefinition::new(name, left).with_spell_ability(ability(false))
            .with_split_right(CardFace { name: right.name, characteristics: right, spell_ability: Some(ability(false)) }));
        t.id = put(&mut t.s, &t.reg, 0, card, way.zone());
        t.s.objects.get_mut(t.id).unwrap().play_from_exile = MAY_PLAY.filter(|_| way == Impulse);
        let after = t.cast(|_| true);
        assert_eq!(after.objects.get(after.stack.iter().next().unwrap().source).unwrap().characteristics.name, name,
            "{way:?}: the left half alone is on the stack");
    }
}

fn mana_spent(s: &GameState) -> u32 { s.stack.iter().next().unwrap().mana_spent }

/// Sphere of Resistance: "Spells cost {1} more to cast."
#[test]
fn a_tax_is_paid_every_way() {
    check(|way| {
        let tax = |t: &mut Table| t.rule(1, |src| ContinuousEffect::spell_cost_modifier(
            src, ObjectFilter::default(), ControllerConstraint::Any, 1, ALWAYS));
        let mut t = table(way, &spell(INSTANT, "{R}"), 0, 1);
        tax(&mut t);
        want(!t.offered(), "offered without the tax")?;
        let mut t = table(way, &spell(INSTANT, "{R}"), 0, 2);
        tax(&mut t);
        want(t.offered() && mana_spent(&t.cast(|_| true)) == 2, "the tax is not paid")
    });
}

fn cheaper(t: &mut Table, by: i32) {
    t.rule(0, |src| ContinuousEffect::spell_cost_modifier(
        src, ObjectFilter::default(), ControllerConstraint::You, -by, ALWAYS));
}

/// "Spells you cast cost {1} less to cast."
#[test]
fn a_reduction_is_given_every_way() {
    check(|way| {
        let mut t = table(way, &spell(INSTANT, "{1}{R}"), 0, 1);
        want(!t.offered(), "{1}{R} is offered for one mana")?;
        cheaper(&mut t, 1);
        want(t.offered(), "not reduced")
    });
}

/// The reduction comes off the total, X included (601.2f).
#[test]
fn a_reduction_reaches_x_every_way() {
    check(|way| {
        let mut t = table(way, &spell(INSTANT, "{X}{R}"), 0, 3);
        cheaper(&mut t, 1);
        let most = t.casts().iter().filter_map(|a| match a {
            Action::CastSpell { x_value, .. } => *x_value, _ => None }).max();
        want(most == Some(3), &format!("the greatest X for three mana is {most:?}, not 3"))
    });
}

fn is_kicked(a: &Action) -> bool {
    matches!(a, Action::CastSpell { additional_costs, .. } if additional_costs.contains(&AdditionalCostPayment::Kicker))
}

/// Kicker is an additional cost, so it goes with any cost (118.9d, 702.33a).
#[test]
fn a_kicker_may_be_paid_every_way() {
    check(|way| {
        let mut sp = spell(INSTANT, "{R}");
        sp.keywords.push(K::Kicker(cost("{2}")));
        let t = table(way, &sp, 0, 3);
        want(t.casts().iter().any(|a| !is_kicked(a)), "no cast without the kicker")?;
        want(t.casts().iter().any(is_kicked), "no kicked cast")?;
        let after = t.cast(is_kicked);
        want(after.stack.iter().next().unwrap().kicked && mana_spent(&after) == 3, "kicked, but not paid for")
    });
}

/// The creature's kicker is not its Adventure's (716.3a), paid or free.
#[test]
fn a_kicker_belongs_to_the_face_that_has_it() {
    let mut reg = CardRegistry::new();
    let front = sheet(&mut reg, "Kicked creature", CREATURE, "{R}", vec![K::Kicker(cost("{1}"))]);
    let a = sheet(&mut reg, "Plain adventure", INSTANT, "{R}", Vec::new());
    let card = reg.register(CardDefinition::new(front.name, front)
        .with_adventure(CardFace { name: a.name, characteristics: a, spell_ability: Some(ability(false)) }));
    let mut s = GameState::new(2, 7);
    s.priority.give_to(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 3, 0);
    let id = put(&mut s, &reg, 0, card, Zone::Exile);
    let free = casts_without_paying(&s, &reg, 0, id);
    let kicked: Vec<CastModifier> = free.iter().filter(|a| is_kicked(a)).map(|a| match a {
        Action::CastSpell { cast_modifier, .. } => *cast_modifier, _ => unreachable!() }).collect();
    assert_eq!(free.len(), 3, "the creature with and without its kicker, and the Adventure: {free:?}");
    assert_eq!(kicked, [CastModifier::WithoutPayingManaCost { face: arcana_core::actions::CastFace::Main }]);
}

/// Each mode is offered, and the one chosen happens (601.2b, 700.2a).
#[test]
fn a_mode_is_chosen_every_way() {
    check(|way| {
        if way == AdventureCreature { return Ok(()); } // a creature spell has no modes
        let mut sp = spell(INSTANT, "{R}");
        sp.modal = true;
        let t = table(way, &sp, 0, 1);
        for (mode, life) in [(0, 21), (1, 30)] {
            let named = |a: &Action| matches!(a, Action::CastSpell { modes, .. }
                if modes.len() == 1 && modes[0].mode_indices == [mode]);
            want(t.casts().iter().any(named), &format!("mode {mode} is not offered"))?;
            let mut s = t.cast(named);
            while !s.stack_is_empty() { s = step(s, Action::PassPriority, &t.reg).0; }
            want(s.player(0).life == life, &format!("mode {mode}: {} life, not {life}", s.player(0).life))?;
        }
        Ok(())
    });
}

/// The modes asked for are those of the face being cast.
#[test]
fn a_modal_front_does_not_stop_the_other_face() {
    for way in [Back, RightHalf, Adventure] {
        let t = table_with(way, &spell(INSTANT, "{R}"), true, 0, 1);
        t.cast(|_| true);
    }
}

fn with_keyword(way: Way, k: K) -> Table {
    let mut sp = spell(INSTANT, "{2}{R}");
    sp.keywords.push(k);
    table(way, &sp, 0, 1)
}

/// Convoke applies to the total cost, whatever is being paid (702.51b).
#[test]
fn creatures_convoke_every_way() {
    check(|way| {
        let mut t = with_keyword(way, K::Convoke);
        want(!t.offered(), "offered with nothing to tap")?;
        let helpers = [t.thing(0, Zone::Battlefield, CREATURE), t.thing(0, Zone::Battlefield, CREATURE)];
        want(t.offered(), "not offered with two creatures to tap")?;
        let after = t.cast(|_| true);
        want(helpers.iter().all(|&h| after.objects.get(h).unwrap().is_tapped()), "the creatures are not tapped")
    });
}

/// So does improvise (702.126b).
#[test]
fn artifacts_improvise_every_way() {
    check(|way| {
        let mut t = with_keyword(way, K::Improvise);
        want(!t.offered(), "offered with nothing to tap")?;
        let helpers = [t.thing(0, Zone::Battlefield, TypeLine::ARTIFACT), t.thing(0, Zone::Battlefield, TypeLine::ARTIFACT)];
        want(t.offered(), "not offered with two artifacts to tap")?;
        let after = t.cast(|_| true);
        want(helpers.iter().all(|&h| after.objects.get(h).unwrap().is_tapped()), "the artifacts are not tapped")
    });
}

/// And delve (702.66b). A card cast from the graveyard is on the stack when
/// costs are paid, so it is not one of the cards exiled for it.
#[test]
fn the_graveyard_is_delved_every_way() {
    check(|way| {
        let mut t = with_keyword(way, K::Delve);
        want(!t.offered(), "offered with nothing to exile")?;
        for n in 1..=2 {
            t.thing(0, Zone::Graveyard(0), CREATURE);
            if n == 1 { want(!t.offered(), "offered with one card to exile for two mana")?; }
        }
        want(t.offered(), "not offered with two cards to exile")?;
        let after = t.cast(|_| true);
        want(after.objects.objects_in_zone(Zone::Graveyard(0)).count() == 0, "the cards are not exiled")
    });
}

/// Delve and improvise pay for generic mana in the whole total: the X that
/// is chosen, the kicker and the tax with it (601.2f, 702.66b, 702.126b).
/// Every cast on offer happens.
#[test]
fn what_is_exiled_or_tapped_pays_the_whole_generic_total() {
    for (keyword, zone, types) in
        [(K::Delve, Zone::Graveyard(0), CREATURE), (K::Improvise, Zone::Battlefield, TypeLine::ARTIFACT)]
    {
        check(|way| {
            let mut sp = spell(INSTANT, "{X}{1}");
            sp.keywords = vec![keyword.clone(), K::Kicker(cost("{1}"))];
            let mut t = table(way, &sp, 0, 1);
            t.rule(1, |src| ContinuousEffect::spell_cost_modifier(
                src, ObjectFilter::default(), ControllerConstraint::Any, 1, ALWAYS));
            for _ in 0..4 { t.thing(0, zone, types); }
            let mut most = 0;
            for a in t.casts() {
                let Action::CastSpell { cost_reductions: r, .. } = &a else { unreachable!() };
                most = most.max(r.delve_exiles.as_ref().map_or(0, Vec::len))
                    .max(r.improvise_taps.as_ref().map_or(0, Vec::len));
                let after = step(t.s.clone(), a.clone(), &t.reg).0;
                want(after.stack.len() == 1, &format!("{keyword:?}: nothing happens: {a:?}"))?;
            }
            // The total is X + 1 + 1, and 1 more kicked. X goes to 3, for the
            // four and the one mana in the pool.
            want(most == 4, &format!("{keyword:?} pays {most} of 4"))
        });
    }
}

/// Every X on offer, once each, in order.
fn x_values(t: &Table) -> Vec<u32> {
    let mut xs: Vec<u32> = t.casts().iter().filter_map(|a| match a {
        Action::CastSpell { x_value, .. } => *x_value,
        _ => None,
    }).collect();
    xs.sort_unstable();
    xs.dedup();
    xs
}

fn with_x(a: &Action, x: u32) -> bool { matches!(a, Action::CastSpell { x_value: Some(v), .. } if *v == x) }

/// X is chosen before the total cost is known (601.2b, 601.2f), and convoke,
/// improvise and delve pay for the total, X included (702.51b, 702.126b,
/// 702.66b). With {X}{R}, one red mana and five to tap or exile, X may be 5.
#[test]
fn x_reaches_what_can_be_tapped_or_exiled_every_way() {
    for (keyword, zone, types) in [
        (K::Convoke, Zone::Battlefield, CREATURE),
        (K::Improvise, Zone::Battlefield, TypeLine::ARTIFACT),
        (K::Delve, Zone::Graveyard(0), CREATURE),
    ] {
        check(|way| {
            let mut sp = spell(INSTANT, "{X}{R}");
            sp.keywords.push(keyword.clone());
            let mut t = table(way, &sp, 0, 1);
            let helpers: Vec<ObjectId> = (0..5).map(|_| t.thing(0, zone, types)).collect();
            let xs = x_values(&t);
            want(xs == [0, 1, 2, 3, 4, 5], &format!("{keyword:?}: X may be {xs:?}, not 0 to 5"))?;
            let after = t.cast(|a| with_x(a, 5));
            want(after.stack[0].x_value == Some(5), "X is not 5 on the stack")?;
            want(after.player(0).mana_pool.is_empty(), "the red mana is not spent")?;
            want(helpers.iter().all(|&h| after.objects.get(h).is_none_or(|o| o.is_tapped() || o.zone != zone)),
                &format!("{keyword:?}: five are not used"))
        });
    }
}

/// What a reduction takes off, X need not be paid for (601.2f): with {X}{R},
/// three red mana and a reduction of 3, X may be 5.
#[test]
fn x_reaches_what_a_reduction_takes_off_every_way() {
    check(|way| {
        let mut t = table(way, &spell(INSTANT, "{X}{R}"), 0, 3);
        cheaper(&mut t, 3);
        let xs = x_values(&t);
        want(xs == [0, 1, 2, 3, 4, 5], &format!("X may be {xs:?}, not 0 to 5"))?;
        let after = t.cast(|a| with_x(a, 5));
        want(mana_spent(&after) == 3 && after.stack[0].x_value == Some(5), "X = 5 is not cast for three mana")
    });
}

/// The X on offer are those that can be paid, and no others, over small
/// pools, numbers of creatures, reductions and taxes. The creatures have no
/// color, so red mana pays each {R}.
#[test]
fn x_is_offered_when_it_can_be_paid_and_only_then() {
    // The cost, how many {X}, the generic part and the red part.
    let costs = [("{X}", 1, 0, 0), ("{X}{R}", 1, 0, 1), ("{X}{X}{R}", 2, 0, 1), ("{X}{2}{R}", 1, 2, 1),
        // Two life pays for the Phyrexian symbol (107.4f).
        ("{X}{R/P}", 1, 0, 0)];
    let mut wrong = Vec::new();
    for (mana, per_x, generic, red_part) in costs {
        for red in 0..4u32 {
            for creatures in 0..4u32 {
                for change in [-3i32, -1, 0, 2] {
                    let mut sp = spell(INSTANT, mana);
                    sp.keywords.push(K::Convoke);
                    let mut t = table(Hand, &sp, 0, red);
                    for _ in 0..creatures { t.thing(0, Zone::Battlefield, CREATURE); }
                    if change != 0 { cheaper(&mut t, -change); }
                    let payable: Vec<u32> = (0..30).filter(|x| {
                        let owed = (per_x * x + generic) as i32 + change;
                        red >= red_part && owed.max(0) as u32 <= red - red_part + creatures
                    }).collect();
                    let xs = x_values(&t);
                    if xs != payable {
                        wrong.push(format!("{mana}, {red} red, {creatures} creatures, {change:+}: {xs:?}, not {payable:?}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} of 320 boards:\n{}", wrong.len(), wrong.join("\n"));
}
