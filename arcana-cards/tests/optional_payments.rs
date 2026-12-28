// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cards that ask for something as they resolve: "you may pay … If you do",
//! "unless you pay", "you may discard a card. If you do", a plain "you may",
//! and "unless any player …". Each test plays the card and answers yes and no;
//! the payment asked for, its payer and what each answer leads to are checked.

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse, OptionalPaymentKind};
use arcana_core::combat::DefendingEntity;
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

type Register = fn(&mut CardRegistry) -> CardId;
type SpellFn = fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>;

// ---- a small game to play the cards in --------------------------------------

/// A question put to a player as something resolved.
#[derive(Clone, Debug, PartialEq)]
enum Asked {
    May(PlayerId),
    Pay(PlayerId, OptionalPaymentKind),
}

fn mana(cost: &str) -> OptionalPaymentKind {
    OptionalPaymentKind::Mana(ManaCost::parse(cost).unwrap())
}

struct Game {
    reg: CardRegistry,
    /// Empty only while an action is applied.
    state: Option<GameState>,
    /// The answer to every "you may" and every payment.
    yes: bool,
    /// Targets and picks take the first of these on offer.
    prefer: Vec<TargetChoice>,
    asked: Vec<Asked>,
    /// How many times [`Game::cause`] has named a new spell.
    causes: u32,
}

impl Game {
    fn new(yes: bool) -> Self {
        let mut s = GameState::new(2, 42);
        s.turn.active_player = 0;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        let mut g = Game {
            reg: CardRegistry::new(), state: Some(s), yes, prefer: vec![], asked: vec![],
            causes: 0,
        };
        // Something for each player to draw.
        let filler = g.vanilla("Filler", TypeLine::SORCERY, &[], ColorSet::new());
        for player in 0..2 {
            for _ in 0..12 { g.put(player, Zone::Library(player), filler); }
        }
        g
    }

    fn s(&self) -> &GameState { self.state.as_ref().unwrap() }
    fn s_mut(&mut self) -> &mut GameState { self.state.as_mut().unwrap() }

    fn vanilla(&mut self, name: &str, types: u16, subtypes: &[&str], colors: ColorSet) -> CardId {
        let chars = self.chars(name, types, subtypes, colors);
        self.reg.register(CardDefinition::new(chars.name, chars))
    }

    fn chars(&mut self, name: &str, types: u16, subtypes: &[&str], colors: ColorSet) -> Characteristics {
        let name = self.reg.interner_mut().intern(name);
        let mut st = SubtypeSet::default();
        for sub in subtypes { st.0.insert(self.reg.interner_mut().intern(sub)); }
        let creature = types & TypeLine::CREATURE != 0;
        Characteristics {
            name,
            mana_cost: (types & TypeLine::LAND == 0).then(|| ManaCost::parse("{0}").unwrap()),
            colors,
            types: TypeLine(types),
            subtypes: st,
            power: creature.then_some(PtValue::Fixed(2)),
            toughness: creature.then_some(PtValue::Fixed(2)),
            ..Default::default()
        }
    }

    fn put(&mut self, owner: PlayerId, zone: Zone, card: CardId) -> ObjectId {
        let chars = self.reg.get(card).unwrap().initial_characteristics().clone();
        let s = self.s_mut();
        let id = s.allocate_object_id();
        s.objects.insert(GameObject::new(id, owner, zone, card, chars));
        if zone == Zone::Battlefield {
            s.after_enter_battlefield(id);
            s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        } else if let Zone::Library(p) = zone {
            s.player_mut(p).library_top_to_bottom.push(id);
        }
        id
    }

    /// The card, registered and on player 0's battlefield.
    fn play(&mut self, register: Register) -> ObjectId {
        let card = register(&mut self.reg);
        self.put(0, Zone::Battlefield, card)
    }

    fn creature(&mut self, owner: PlayerId, name: &str) -> ObjectId {
        let card = self.vanilla(name, TypeLine::CREATURE, &["Bear"], ColorSet::green());
        self.put(owner, Zone::Battlefield, card)
    }

    fn hand(&mut self, owner: PlayerId, name: &str) -> ObjectId {
        let card = self.vanilla(name, TypeLine::SORCERY, &[], ColorSet::new());
        self.put(owner, Zone::Hand(owner), card)
    }

    fn act(&mut self, what: &str, pred: impl Fn(&Action) -> bool) {
        let s = self.state.take().unwrap();
        let legal = legal_actions(&s, &self.reg);
        let Some(action) = legal.iter().find(|a| pred(a)).cloned() else {
            panic!("no legal action `{what}`; pending {:?}, step {:?}, legal {legal:?}",
                s.pending_choice.as_ref().map(|c| &c.kind), s.turn.step);
        };
        self.state = Some(engine::step(s, action, &self.reg).0);
    }

    fn fund(&mut self, player: PlayerId) {
        for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
            for _ in 0..3 {
                self.s_mut().player_mut(player).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID));
            }
        }
    }

    fn cast(&mut self, card: ObjectId) {
        self.fund(0);
        let prefer = self.prefer.clone();
        self.act("cast", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == card
                && (targets.targets.is_empty() || targets.targets.iter().any(|t| prefer.contains(t)))));
        // Only an answer below pays for anything more.
        self.s_mut().player_mut(0).mana_pool = Default::default();
    }

    /// Player 0 casts a free sorcery that does `effect`, and everything resolves.
    fn cause(&mut self, effect: SpellFn) {
        self.causes += 1;
        let name = format!("Cause {}", self.causes);
        let chars = self.chars(&name, TypeLine::SORCERY, &[], ColorSet::new());
        let card = self.reg.register(CardDefinition::new(chars.name, chars).with_spell_ability(
            SpellAbilityDef { text: "Test.".into(), target_requirements: vec![], modal: None, effect },
        ));
        let id = self.put(0, Zone::Hand(0), card);
        self.cast(id);
        self.settle();
    }

    /// Puts a card in player 0's hand and casts it; everything resolves.
    fn cast_from_hand(&mut self, card: CardId) -> ObjectId {
        let id = self.put(0, Zone::Hand(0), card);
        self.cast(id);
        self.settle();
        id
    }

    fn activate(&mut self, source: ObjectId) {
        self.fund(0);
        let prefer = self.prefer.clone();
        self.act("activate", |a| matches!(a, Action::ActivateAbility { source: s, targets, .. }
            if *s == source
                && (targets.targets.is_empty() || targets.targets.iter().any(|t| prefer.contains(t)))));
        self.s_mut().player_mut(0).mana_pool = Default::default();
        self.settle();
    }

    /// Passes and answers until nothing is pending and the stack is empty.
    fn settle(&mut self) {
        for _ in 0..200 {
            if self.s().pending_choice.is_some() {
                self.answer();
            } else if self.s().stack.is_empty() {
                return;
            } else {
                self.act("pass", |a| matches!(a, Action::PassPriority));
            }
        }
        panic!("never settled: {:?}", self.s().pending_choice);
    }

    fn answer(&mut self) {
        let pending = self.s().pending_choice.clone().unwrap();
        let (chooser, yes, prefer) = (pending.choosing_player, self.yes, self.prefer.clone());
        match pending.kind {
            ChoiceKind::YesNo { .. } => {
                self.asked.push(Asked::May(chooser));
                self.act("yes or no", |a| matches!(a, Action::SubmitResolutionChoice {
                    response: ChoiceResponse::YesNo { answer }, .. } if *answer == yes));
            }
            ChoiceKind::OptionalCost { cost } => {
                self.asked.push(Asked::Pay(chooser, cost.clone()));
                if let (true, OptionalPaymentKind::Mana(cost)) = (yes, &cost) {
                    self.fund(chooser);
                    let before = self.s().player(chooser).mana_pool.total();
                    self.pay(true);
                    let spent = before - self.s().player(chooser).mana_pool.total();
                    assert_eq!(spent as u32, cost.mana_value(), "paid the printed cost");
                    self.s_mut().player_mut(chooser).mana_pool = Default::default();
                } else {
                    self.pay(yes);
                }
            }
            ChoiceKind::PayOrDecline { cost, .. } => {
                self.asked.push(Asked::Pay(chooser, OptionalPaymentKind::Mana(cost)));
                if yes { self.fund(chooser); }
                self.act("pay or decline", |a| matches!(a, Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PayOrDecline { pay }, .. } if *pay == yes));
            }
            ChoiceKind::ChooseTargets { .. } => {
                let legal = legal_actions(self.s(), &self.reg);
                let wanted = legal.iter().find(|a| matches!(a, Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection }, .. }
                    if !selection.targets.is_empty()
                        && selection.targets.iter().all(|t| prefer.contains(t)))).cloned();
                let wanted = wanted.expect("a preferred target is on offer");
                self.act("targets", |a| *a == wanted);
            }
            _ => {
                let legal = legal_actions(self.s(), &self.reg);
                let picks = |a: &&Action| matches!(a, Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked }, .. }
                    if picked.iter().any(|p| prefer.contains(&TargetChoice::Object(*p))));
                let wanted = legal.iter().find(picks)
                    .or_else(|| legal.iter().find(|a| matches!(a, Action::SubmitResolutionChoice { .. })))
                    .unwrap_or_else(|| panic!("no answer to {:?}", self.s().pending_choice)).clone();
                self.act("pick", |a| *a == wanted);
            }
        }
    }

    fn pay(&mut self, yes: bool) {
        self.act("optional cost", |a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::OptionalCost { pay }, .. } if *pay == yes));
    }

    /// On to `step`, settling what triggers on the way there.
    fn to_step(&mut self, step: Step) {
        for _ in 0..60 {
            if self.s().turn.step == step { self.settle(); return; }
            if self.s().pending_choice.is_some() { self.answer(); continue; }
            self.act("pass or no combat", |a| match a {
                Action::PassPriority => true,
                Action::DeclareAttackers { attackers } => attackers.is_empty(),
                Action::DeclareBlockers { blockers } => blockers.is_empty(),
                _ => false,
            });
        }
        panic!("never reached {step:?}");
    }

    /// `attacker` attacks player 1 alone; what triggers resolves.
    fn attack(&mut self, attacker: ObjectId) {
        self.to_step(Step::DeclareAttackers);
        self.act("attack", |a| matches!(a, Action::DeclareAttackers { attackers }
            if attackers.len() == 1 && attackers[0].attacker == attacker
                && attackers[0].defending == DefendingEntity::Player(1)));
        self.settle();
    }

    fn block(&mut self, blocker: ObjectId) {
        self.to_step(Step::DeclareBlockers);
        self.act("block", |a| matches!(a, Action::DeclareBlockers { blockers }
            if blockers.len() == 1 && blockers[0].blocker == blocker));
        self.settle();
    }

    /// Player 1's end step to player 0's upkeep.
    fn to_own_upkeep(&mut self) {
        let s = self.s_mut();
        s.turn.active_player = 1;
        s.turn.phase = Phase::Ending;
        s.turn.step = Step::End;
        s.priority.give_to(1);
        self.to_step(Step::Upkeep);
        assert_eq!(self.s().turn.active_player, 0);
    }

    fn here(&self, id: ObjectId) -> bool { script::still_on_battlefield(self.s(), id) }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.s().computed_power(id).unwrap(), self.s().computed_toughness(id).unwrap())
    }
    fn life(&self) -> (i32, i32) { (self.s().player(0).life, self.s().player(1).life) }
    fn hand_size(&self) -> u32 { script::hand_size(self.s(), 0) }
    fn graveyard(&self) -> u32 { script::graveyard_size(self.s(), 0) }
    fn plus_counters(&self, id: ObjectId) -> u32 {
        self.s().objects.get(id).map_or(0, |o| o.count_counters(CounterKind::PlusOnePlusOne))
    }
    fn has(&self, id: ObjectId, keyword: arcana_core::effects::KeywordAbility) -> bool {
        self.s().has_keyword(id, &keyword)
    }
    fn tokens(&self) -> Vec<ObjectId> {
        script::ids_matching(self.s(), &ObjectFilter::permanent().tokens_only(), 0)
    }
}

/// Runs `test` with every question answered yes, then no.
fn both(test: impl Fn(&mut Game)) {
    for yes in [true, false] { test(&mut Game::new(yes)); }
}

fn obj(id: ObjectId) -> TargetChoice { TargetChoice::Object(id) }

fn destroy_creatures(s: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::ForEach {
        targets: script::ids_matching(s, &ObjectFilter::creature(), e.controller),
        effect: Box::new(Effect::DestroyPermanent { target: NULL_OBJECT_ID }),
    }]
}
fn destroy_a_bear(s: &GameState, e: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    script::ids_matching(s, &script::subtype_filter(reg, "Bear"), e.controller).into_iter().take(1)
        .map(|target| Effect::DestroyPermanent { target }).collect()
}
fn draw_one(_: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::DrawCards { player: e.controller, count: 1 }]
}
fn gain_one(_: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::GainLife { player: e.controller, amount: 1 }]
}

// ---- "you may pay … If you do" ----------------------------------------------

#[test]
fn attack_payments_grant_their_keyword() {
    use arcana_core::effects::KeywordAbility::{Flying, Indestructible};
    let cards: [(Register, &str, _); 3] = [
        (arcana_cards::vow::estwald_shieldbasher::register, "{1}", Indestructible),
        (arcana_cards::grn::skyline_scout::register, "{1}{W}", Flying),
        (arcana_cards::mor::order_of_the_golden_cricket::register, "{W}", Flying),
    ];
    for (register, cost, keyword) in cards {
        both(|g| {
            let it = g.play(register);
            g.attack(it);
            assert_eq!(g.asked, [Asked::Pay(0, mana(cost))]);
            assert_eq!(g.has(it, keyword.clone()), g.yes);
        });
    }
}

#[test]
fn an_unpayable_cost_can_only_be_declined() {
    let mut g = Game::new(false);
    let it = g.play(arcana_cards::vow::estwald_shieldbasher::register);
    g.to_step(Step::DeclareAttackers);
    g.act("attack", |a| matches!(a, Action::DeclareAttackers { attackers } if attackers.len() == 1));
    while g.s().pending_choice.is_none() {
        g.act("pass", |a| matches!(a, Action::PassPriority));
    }
    let can_pay = legal_actions(g.s(), &g.reg).iter().any(|a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::OptionalCost { pay: true }, .. }));
    assert!(!can_pay, "there is no mana for {{1}}");
    g.settle();
    assert!(!g.has(it, arcana_core::effects::KeywordAbility::Indestructible));
}

#[test]
fn haazda_snare_squad_taps_only_when_paid() {
    both(|g| {
        let squad = g.play(arcana_cards::dgm::haazda_snare_squad::register);
        let theirs = g.creature(1, "Theirs");
        g.prefer = vec![obj(theirs)];
        g.attack(squad);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{W}"))]);
        assert_eq!(g.s().objects.get(theirs).unwrap().status.tapped, g.yes);
    });
}

#[test]
fn jubilant_mascot_supports_two_others_when_paid() {
    both(|g| {
        let mascot = g.play(arcana_cards::bbd::jubilant_mascot::register);
        let (a, b) = (g.creature(0, "A"), g.creature(0, "B"));
        g.prefer = vec![obj(a), obj(b)];
        g.to_step(Step::BeginCombat);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{3}{W}"))]);
        let total = g.plus_counters(a) + g.plus_counters(b);
        assert_eq!(total > 0, g.yes);
        assert_eq!(g.plus_counters(mascot), 0);
    });
}

#[test]
fn militia_s_pride_token_is_tapped_and_attacking() {
    both(|g| {
        g.play(arcana_cards::lrw::militia_s_pride::register);
        let bear = g.creature(0, "Mine");
        g.attack(bear);
        // The token attacks without having been declared, so it asks nothing more.
        assert_eq!(g.asked, [Asked::Pay(0, mana("{W}"))]);
        let tokens = g.tokens();
        assert_eq!(tokens.len(), g.yes as usize);
        for token in tokens { assert!(g.s().objects.get(token).unwrap().status.tapped); }
        g.to_step(Step::EndCombat);
        assert_eq!(g.life().1, if g.yes { 17 } else { 18 });
    });
}

#[test]
fn cast_triggers_pay_as_they_resolve() {
    // Lifesmith: an artifact spell.
    both(|g| {
        g.play(arcana_cards::som::lifesmith::register);
        let relic = g.vanilla("Relic", TypeLine::ARTIFACT, &[], ColorSet::new());
        g.cast_from_hand(relic);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}"))]);
        assert_eq!(g.life().0, if g.yes { 23 } else { 20 });
    });
    // Nurturer Initiate: a green spell, whoever casts it.
    both(|g| {
        g.play(arcana_cards::shm::nurturer_initiate::register);
        let bear = g.creature(0, "Mine");
        g.prefer = vec![obj(bear)];
        let green = g.vanilla("Green", TypeLine::SORCERY, &[], ColorSet::green());
        g.cast_from_hand(green);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}"))]);
        assert_eq!(g.pt(bear), if g.yes { (3, 3) } else { (2, 2) });
    });
    // Moku: a noncreature spell; a creature spell asks nothing.
    both(|g| {
        use arcana_core::effects::KeywordAbility::Haste;
        let moku = g.play(arcana_cards::tle::moku_meandering_drummer::register);
        let bear = g.creature(0, "Mine");
        let other = g.vanilla("Other", TypeLine::CREATURE, &["Bear"], ColorSet::green());
        g.cast_from_hand(other);
        assert_eq!(g.asked, []);
        g.cause(gain_one);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}"))]);
        assert_eq!(g.pt(moku), if g.yes { (4, 3) } else { (2, 2) });
        assert_eq!((g.has(moku, Haste), g.has(bear, Haste)), (g.yes, g.yes));
    });
}

#[test]
fn enters_triggers_pay_as_they_resolve() {
    // Mentor of the Meek: power 2 or less, and not itself.
    both(|g| {
        g.play(arcana_cards::inr::mentor_of_the_meek::register);
        let bear = g.vanilla("Bear", TypeLine::CREATURE, &["Bear"], ColorSet::green());
        g.cast_from_hand(bear);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}"))]);
        assert_eq!(g.hand_size(), g.yes as u32);
    });
    both(|g| {
        let pangolin = g.play(arcana_cards::eoe::oreplate_pangolin::register);
        let relic = g.vanilla("Relic", TypeLine::ARTIFACT, &[], ColorSet::new());
        g.cast_from_hand(relic);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}"))]);
        assert_eq!(g.plus_counters(pangolin), g.yes as u32);
    });
    // Bramble Sovereign: the copy is a token, so it does not trigger again.
    both(|g| {
        g.play(arcana_cards::clb::bramble_sovereign::register);
        let bear = g.vanilla("Bear", TypeLine::CREATURE, &["Bear"], ColorSet::green());
        g.cast_from_hand(bear);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}{G}"))]);
        assert_eq!(g.tokens().len(), g.yes as usize);
    });
}

#[test]
fn draw_and_life_gain_triggers_pay_as_they_resolve() {
    both(|g| {
        let kraken = g.play(arcana_cards::mkc::nadir_kraken::register);
        g.cause(draw_one);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}"))]);
        assert_eq!(g.plus_counters(kraken), g.yes as u32);
        assert_eq!(g.tokens().len(), g.yes as usize);
    });
    both(|g| {
        let steward = g.play(arcana_cards::bfz::serene_steward::register);
        g.prefer = vec![obj(steward)];
        g.cause(gain_one);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{W}"))]);
        assert_eq!(g.plus_counters(steward), g.yes as u32);
    });
}

#[test]
fn merfolk_seer_draws_when_paid() {
    both(|g| {
        g.play(arcana_cards::mir::merfolk_seer::register);
        g.cause(destroy_creatures);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}{U}"))]);
        assert_eq!(g.hand_size(), g.yes as u32);
    });
}

#[test]
fn kalastria_highborn_counts_itself_and_other_vampires_only() {
    both(|g| {
        g.play(arcana_cards::fdn::kalastria_highborn::register);
        let vampire = g.vanilla("Vampire", TypeLine::CREATURE, &["Vampire"], ColorSet::black());
        g.put(0, Zone::Battlefield, vampire);
        g.put(1, Zone::Battlefield, vampire);
        g.creature(0, "Not a Vampire");
        g.prefer = vec![TargetChoice::Player(1)];
        g.cause(destroy_creatures);
        assert_eq!(g.asked, vec![Asked::Pay(0, mana("{B}")); 2]);
        assert_eq!(g.life(), if g.yes { (24, 16) } else { (20, 20) });
    });
}

#[test]
fn sludge_strider_sees_artifacts_enter_and_leave() {
    fn bounce_relic(s: &GameState, e: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
        let relic = script::subtype_filter(reg, "Relic");
        script::ids_matching(s, &relic, e.controller).into_iter()
            .map(|target| Effect::ReturnToHand { target }).collect()
    }
    both(|g| {
        g.play(arcana_cards::hop::sludge_strider::register);
        g.prefer = vec![TargetChoice::Player(1)];
        let relic = g.vanilla("Relic", TypeLine::ARTIFACT, &["Relic"], ColorSet::new());
        g.cast_from_hand(relic);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}"))]);
        assert_eq!(g.life(), if g.yes { (21, 19) } else { (20, 20) });
        // To the hand, not the graveyard: it leaves all the same.
        g.cause(bounce_relic);
        assert_eq!(g.asked.len(), 2);
        assert_eq!(g.life(), if g.yes { (22, 18) } else { (20, 20) });
        // Another player's artifact, and its own departure, ask nothing.
        g.put(1, Zone::Battlefield, relic);
        g.cause(bounce_relic);
        g.cause(destroy_creatures);
        assert_eq!(g.asked.len(), 2);
    });
}

#[test]
fn furious_forebear_returns_when_another_creature_dies() {
    both(|g| {
        let card = arcana_cards::tdm::furious_forebear::register(&mut g.reg);
        g.put(0, Zone::Graveyard(0), card);
        g.creature(0, "Mine");
        g.cause(destroy_a_bear);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}{W}"))]);
        assert_eq!(g.hand_size(), g.yes as u32);
    });
    // It dies itself: it was not in the graveyard to see that.
    let mut g = Game::new(true);
    g.play(arcana_cards::tdm::furious_forebear::register);
    g.cause(destroy_creatures);
    assert_eq!(g.asked, []);
    // From then on it watches, once for each death.
    g.creature(0, "Mine");
    g.cause(destroy_a_bear);
    assert_eq!(g.asked, [Asked::Pay(0, mana("{1}{W}"))]);
    assert_eq!(g.hand_size(), 1);
}

// ---- "unless … pays" --------------------------------------------------------

#[test]
fn upkeep_costs_keep_the_creature() {
    let cards: [(Register, &str); 3] = [
        (arcana_cards::pcy::darba::register, "{G}{G}"),
        (arcana_cards::me1::hungry_mist::register, "{G}{G}"),
        (arcana_cards::con::wild_leotau::register, "{G}"),
    ];
    for (register, cost) in cards {
        both(|g| {
            let it = g.play(register);
            let bystander = g.creature(0, "Bystander");
            g.prefer = vec![obj(bystander)];
            g.to_own_upkeep();
            assert_eq!(g.asked, [Asked::Pay(0, mana(cost))]);
            // Declined, it is this creature that goes and no other.
            assert_eq!((g.here(it), g.here(bystander)), (g.yes, true));
        });
    }
}

#[test]
fn hasran_ogress_hits_its_controller_unless_paid() {
    both(|g| {
        let ogress = g.play(arcana_cards::me4::hasran_ogress::register);
        g.attack(ogress);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{2}"))]);
        assert_eq!(g.life(), if g.yes { (20, 20) } else { (17, 20) });
    });
}

#[test]
fn soul_charmer_asks_the_damaged_creature_s_controller() {
    both(|g| {
        let charmer = g.play(arcana_cards::pcy::soul_charmer::register);
        // Both 2/2s die: the payer is read as the creature last was.
        let blocker = g.creature(1, "Blocker");
        g.attack(charmer);
        g.block(blocker);
        g.to_step(Step::EndCombat);
        assert!(!g.here(blocker));
        assert_eq!(g.asked, [Asked::Pay(1, mana("{2}"))]);
        assert_eq!(g.life().0, if g.yes { 20 } else { 22 });
    });
}

#[test]
fn chancellor_of_the_annex_taxes_an_opponent_s_spell() {
    both(|g| {
        let card = arcana_cards::nph::chancellor_of_the_annex::register(&mut g.reg);
        g.put(1, Zone::Battlefield, card);
        g.cause(gain_one);
        assert_eq!(g.asked, [Asked::Pay(0, mana("{1}"))]);
        assert_eq!(g.life().0, if g.yes { 21 } else { 20 });
    });
}

#[test]
fn any_player_may_pay_and_the_first_to_do_so_ends_it() {
    // Yes: the active player is asked first, and paying asks nobody else.
    // No: both are asked, and the effect happens once.
    fn questions(yes: bool) -> Vec<Asked> {
        if yes { vec![Asked::Pay(0, mana("{2}"))] }
        else { vec![Asked::Pay(0, mana("{2}")), Asked::Pay(1, mana("{2}"))] }
    }
    both(|g| {
        let shade = g.play(arcana_cards::pcy::nakaya_shade::register);
        g.activate(shade);
        assert_eq!(g.asked, questions(g.yes));
        assert_eq!(g.pt(shade), if g.yes { (1, 1) } else { (2, 2) });
    });
    both(|g| {
        let might = arcana_cards::pcy::wild_might::register(&mut g.reg);
        let bear = g.creature(0, "Mine");
        g.prefer = vec![obj(bear)];
        g.cast_from_hand(might);
        assert_eq!(g.asked, questions(g.yes));
        assert_eq!(g.pt(bear), if g.yes { (3, 3) } else { (7, 7) });
    });
    both(|g| {
        let tutor = arcana_cards::pcy::rhystic_tutor::register(&mut g.reg);
        g.cast_from_hand(tutor);
        assert_eq!(g.asked, questions(g.yes));
        assert_eq!(g.hand_size(), !g.yes as u32);
    });
}

#[test]
fn barbarian_bully_and_dwarven_driller_offer_their_damage() {
    both(|g| {
        let bully = g.play(arcana_cards::jud::barbarian_bully::register);
        g.hand(0, "Fodder");
        g.activate(bully);
        if g.yes {
            assert_eq!((g.asked.clone(), g.life()), (vec![Asked::May(0)], (16, 20)));
            assert_eq!(g.pt(bully), (2, 2));
        } else {
            assert_eq!((g.asked.clone(), g.life()), (vec![Asked::May(0), Asked::May(1)], (20, 20)));
            assert_eq!(g.pt(bully), (4, 4));
        }
    });
    both(|g| {
        let driller = g.play(arcana_cards::jud::dwarven_driller::register);
        let card = g.vanilla("Land", TypeLine::LAND, &[], ColorSet::new());
        let land = g.put(1, Zone::Battlefield, card);
        g.prefer = vec![obj(land)];
        g.activate(driller);
        assert_eq!(g.asked, [Asked::May(1)]);
        assert_eq!(g.here(land), g.yes);
        assert_eq!(g.life().1, if g.yes { 18 } else { 20 });
    });
}

// ---- "you may discard a card. If you do, draw a card" -----------------------

fn discarded_for_a_card(g: &Game, asked: usize) {
    assert_eq!(g.asked, vec![Asked::Pay(0, OptionalPaymentKind::Discard(1)); asked]);
}

#[test]
fn rummaging_is_optional() {
    // Tapped by attacking.
    let tapped: [Register; 2] = [
        arcana_cards::tdm::rescue_leopard::register,
        arcana_cards::spm::spider_gwen_free_spirit::register,
    ];
    for register in tapped {
        both(|g| {
            let it = g.play(register);
            g.hand(0, "Fodder");
            g.attack(it);
            discarded_for_a_card(g, 1);
            assert_eq!((g.hand_size(), g.graveyard()), (1, g.yes as u32));
        });
    }
    both(|g| {
        let predator = arcana_cards::j22::plundering_predator::register(&mut g.reg);
        g.hand(0, "Fodder");
        g.cast_from_hand(predator);
        discarded_for_a_card(g, 1);
        assert_eq!((g.hand_size(), g.graveyard()), (1, g.yes as u32));
    });
    // Tweeze: the damage is not optional. The spell itself is in the graveyard too.
    both(|g| {
        let tweeze = arcana_cards::ecl::tweeze::register(&mut g.reg);
        g.hand(0, "Fodder");
        g.prefer = vec![
            TargetChoice::Player(1),
            TargetChoice::ObjectOrPlayer(arcana_core::targets::ObjectOrPlayer::Player(1)),
        ];
        g.cast_from_hand(tweeze);
        discarded_for_a_card(g, 1);
        assert_eq!(g.life().1, 17);
        assert_eq!((g.hand_size(), g.graveyard()), (1, 1 + g.yes as u32));
    });
}

#[test]
fn boundary_lands_ranger_needs_power_four() {
    both(|g| {
        g.play(arcana_cards::woe::boundary_lands_ranger::register);
        g.hand(0, "Fodder");
        g.to_step(Step::BeginCombat);
        assert_eq!(g.asked, []);
    });
    both(|g| {
        g.play(arcana_cards::woe::boundary_lands_ranger::register);
        let big = g.creature(0, "Big");
        g.s_mut().objects.get_mut(big).unwrap().characteristics.power = Some(PtValue::Fixed(4));
        g.hand(0, "Fodder");
        g.to_step(Step::BeginCombat);
        discarded_for_a_card(g, 1);
        assert_eq!((g.hand_size(), g.graveyard()), (1, g.yes as u32));
    });
}

#[test]
fn an_empty_hand_cannot_rummage() {
    let mut g = Game::new(false);
    let leopard = g.play(arcana_cards::tdm::rescue_leopard::register);
    g.attack(leopard);
    assert_eq!(g.hand_size(), 0, "no card was drawn for a card not discarded");
}

// ---- "you may" --------------------------------------------------------------

#[test]
fn battle_rattle_shaman_may_pump() {
    both(|g| {
        let shaman = g.play(arcana_cards::fdn::battle_rattle_shaman::register);
        g.prefer = vec![obj(shaman)];
        g.to_step(Step::BeginCombat);
        assert_eq!(g.asked, [Asked::May(0)]);
        assert_eq!(g.pt(shaman), if g.yes { (4, 2) } else { (2, 2) });
    });
}

#[test]
fn daring_saboteur_may_loot() {
    both(|g| {
        let saboteur = g.play(arcana_cards::lcc::daring_saboteur::register);
        g.attack(saboteur);
        g.to_step(Step::EndCombat);
        assert_eq!(g.asked, [Asked::May(0)]);
        // One drawn, one discarded.
        assert_eq!((g.hand_size(), g.graveyard()), (0, g.yes as u32));
    });
}

#[test]
fn ambergris_may_discard_the_hand() {
    both(|g| {
        let ambergris = g.play(arcana_cards::hbg::ambergris_agent_of_destruction::register);
        for name in ["A", "B", "C"] { g.hand(0, name); }
        g.attack(ambergris);
        assert_eq!(g.asked, [Asked::May(0)]);
        assert_eq!((g.hand_size(), g.life().1), if g.yes { (2, 17) } else { (3, 20) });
    });
    // With no hand there is still a yes: nothing discarded, two drawn, X is 0.
    let mut g = Game::new(true);
    let ambergris = g.play(arcana_cards::hbg::ambergris_agent_of_destruction::register);
    g.attack(ambergris);
    assert_eq!((g.hand_size(), g.life().1), (2, 20));
}

#[test]
fn fetid_gargantua_adapts_once_and_may_draw() {
    both(|g| {
        let gargantua = g.play(arcana_cards::mh3::fetid_gargantua::register);
        g.activate(gargantua);
        assert_eq!(g.asked, [Asked::May(0)]);
        assert_eq!(g.plus_counters(gargantua), 2);
        assert_eq!((g.hand_size(), g.life().0), if g.yes { (2, 18) } else { (0, 20) });
        // It has counters now, so adapting again puts none and asks nothing.
        g.activate(gargantua);
        assert_eq!((g.asked.len(), g.plus_counters(gargantua)), (1, 2));
    });
}

#[test]
fn nazar_may_spend_three_feeding_counters() {
    for (counters, asked) in [(2, 0), (4, 1)] {
        both(|g| {
            let nazar = g.play(arcana_cards::j25::nazar_the_velvet_fang::register);
            for _ in 0..counters { g.cause(gain_one); }
            let feeding = CounterKind::Named(g.reg.interner().lookup("feeding").unwrap());
            let on_nazar = |g: &Game| g.s().objects.get(nazar).unwrap().count_counters(feeding);
            assert_eq!(on_nazar(g), counters);
            let life = g.life().0;
            g.attack(nazar);
            assert_eq!(g.asked, vec![Asked::May(0); asked]);
            let took = g.yes && asked == 1;
            assert_eq!(on_nazar(g), if took { counters - 3 } else { counters });
            assert_eq!((g.hand_size(), g.life().0), if took { (3, life - 3) } else { (0, life) });
        });
    }
}

#[test]
fn noosegraf_mob_makes_a_zombie_only_for_a_counter() {
    let mut g = Game::new(true);
    let mob = g.play(arcana_cards::bbd::noosegraf_mob::register);
    // A 0/0 with one counter to give, kept alive without it.
    let o = g.s_mut().objects.get_mut(mob).unwrap();
    o.characteristics.toughness = Some(PtValue::Fixed(1));
    o.counters.clear();
    o.counters.insert(CounterKind::PlusOnePlusOne, 1);
    g.cause(gain_one);
    assert_eq!((g.plus_counters(mob), g.tokens().len()), (0, 1));
    g.cause(gain_one);
    assert_eq!(g.tokens().len(), 1, "no counter came off, so no second Zombie");
}

#[test]
fn master_skald_exiles_a_creature_card_to_return_another() {
    both(|g| {
        let skald = arcana_cards::khm::master_skald::register(&mut g.reg);
        let relic = g.vanilla("Relic", TypeLine::ARTIFACT, &[], ColorSet::new());
        let relic = g.put(0, Zone::Graveyard(0), relic);
        let bear = g.vanilla("Bear", TypeLine::CREATURE, &["Bear"], ColorSet::green());
        g.put(0, Zone::Graveyard(0), bear);
        g.prefer = vec![obj(relic)];
        g.cast_from_hand(skald);
        assert_eq!(g.asked, [Asked::May(0)]);
        assert_eq!((g.hand_size(), g.graveyard()), if g.yes { (1, 0) } else { (0, 2) });
    });
    // Without a creature card there is nothing to exile, so nothing returns.
    let mut g = Game::new(true);
    let skald = arcana_cards::khm::master_skald::register(&mut g.reg);
    let relic = g.vanilla("Relic", TypeLine::ARTIFACT, &[], ColorSet::new());
    let relic = g.put(0, Zone::Graveyard(0), relic);
    g.prefer = vec![obj(relic)];
    g.cast_from_hand(skald);
    assert_eq!((g.asked.len(), g.hand_size(), g.graveyard()), (0, 0, 1));
}

#[test]
fn imoen_may_exile_an_instant_or_sorcery_for_a_zombie() {
    both(|g| {
        let imoen = g.play(arcana_cards::hbg::imoen_occult_trickster::register);
        let bear = g.vanilla("Bear", TypeLine::CREATURE, &["Bear"], ColorSet::green());
        g.put(0, Zone::Graveyard(0), bear);
        let bolt = g.vanilla("Bolt", TypeLine::INSTANT, &[], ColorSet::red());
        g.put(0, Zone::Graveyard(0), bolt);
        g.attack(imoen);
        g.to_step(Step::EndCombat);
        assert_eq!(g.asked, [Asked::May(0)]);
        assert_eq!((g.tokens().len(), g.graveyard()), if g.yes { (1, 1) } else { (0, 2) });
        for zombie in g.tokens() { assert_eq!(g.pt(zombie), (2, 2)); }
    });
}

#[test]
fn ultimecia_needs_eight_cards_as_well_as_the_mana() {
    for (cards, asked) in [(7, 0), (9, 1)] {
        both(|g| {
            let ultimecia =
                g.play(arcana_cards::fin::ultimecia_time_sorceress_ultimecia_omnipotent::register);
            let card = g.vanilla("Fuel", TypeLine::SORCERY, &[], ColorSet::new());
            for _ in 0..cards { g.put(0, Zone::Graveyard(0), card); }
            g.to_step(Step::End);
            assert_eq!(g.asked, vec![Asked::Pay(0, mana("{4}{U}{U}{B}{B}")); asked]);
            let took = g.yes && asked == 1;
            assert_eq!(g.graveyard(), if took { cards - 8 } else { cards });
            assert_eq!(g.s().objects.get(ultimecia).unwrap().status.transformed, took);
        });
    }
}

#[test]
fn pippin_s_bravery_is_bigger_for_a_food() {
    both(|g| {
        let bravery = arcana_cards::ltr::pippin_s_bravery::register(&mut g.reg);
        let bear = g.creature(0, "Mine");
        let food = g.vanilla("Food", TypeLine::ARTIFACT, &["Food"], ColorSet::new());
        let food = g.put(0, Zone::Battlefield, food);
        g.prefer = vec![obj(bear)];
        g.cast_from_hand(bravery);
        assert_eq!(g.asked, [Asked::May(0)]);
        assert_eq!((g.pt(bear), g.here(food)), if g.yes { ((6, 6), false) } else { ((4, 4), true) });
    });
    // No Food, no question, and the smaller bonus.
    let mut g = Game::new(true);
    let bravery = arcana_cards::ltr::pippin_s_bravery::register(&mut g.reg);
    let bear = g.creature(0, "Mine");
    g.prefer = vec![obj(bear)];
    g.cast_from_hand(bravery);
    assert_eq!((g.asked.len(), g.pt(bear)), (0, (4, 4)));
}
