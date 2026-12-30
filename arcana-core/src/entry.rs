// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Battlefield entry that can pause before the move for a decision its
//! controller makes as the permanent enters: an optional life payment
//! (A1.5bj), the reveal of a card from hand or a color. The request owns the entry
//! modifiers; a continuation owns the rest of the instruction, including
//! internal multi-entry loops.

use crate::actions::{ChoiceContext, ChoiceKind, OptionalPaymentKind};
use crate::effects::{DigRest, Effect};
use crate::events::{GameEvent, MoveCause};
use crate::objects::{Characteristics, ObjectId};
use crate::registry::{CardRegistry, EntersWithSpec};
use crate::state::GameState;
use crate::types::{CardId, Color, ColorSet, CounterKind, PlayerId};
use crate::zones::Zone;

#[derive(Clone, Debug)]
pub(crate) struct BattlefieldEntry {
    pub object_id: ObjectId,
    pub controller: PlayerId,
    pub cause: MoveCause,
    pub clauses: Option<Vec<EntersWithSpec>>,
    pub x_value: Option<u32>,
    pub delve_count: u32,
    pub tapped: bool,
    pub attacking: bool,
    pub face_down: bool,
    /// Enters with its back face up (CR 712.14a), which is not transforming.
    pub transformed: bool,
    pub counters: Vec<(CounterKind, u32)>,
    pub colors_spent: Option<ColorSet>,
    /// The spell that became this permanent was kicked (CR 702.33d).
    pub kicked: bool,
    /// The answer to the entry's [`EntryDecision::Color`].
    pub chosen_color: Option<Color>,
    pub attached_to: Option<ObjectId>,
    pub was_cast: bool,
    pub resolved_spell: Option<ObjectId>,
    pub reveal: bool,
    /// The entering permanent's timestamp, drawn ahead for permanents that
    /// enter together (CR 613.7m). `None` draws one as the entry finishes.
    pub timestamp: Option<u64>,
    /// What the instruction says the permanent is or has once it is on the
    /// battlefield ("It's a Demon in addition to its other types", "It has
    /// flying"): effects written against the
    /// [`crate::objects::NULL_OBJECT_ID`] placeholder, run on the permanent
    /// before anything can see that it entered. The entry has to carry
    /// them, because the move gives the card a new id (CR 400.7).
    pub becomes: Vec<Effect>,
}

impl BattlefieldEntry {
    pub fn new(object_id: ObjectId, controller: PlayerId, cause: MoveCause) -> Self {
        Self {
            object_id,
            controller,
            cause,
            clauses: None,
            x_value: None,
            delve_count: 0,
            tapped: false,
            attacking: false,
            face_down: false,
            transformed: false,
            counters: Vec::new(),
            colors_spent: None,
            kicked: false,
            chosen_color: None,
            attached_to: None,
            was_cast: false,
            resolved_spell: None,
            reveal: false,
            timestamp: None,
            becomes: Vec::new(),
        }
    }
}

/// One decision an entering permanent's controller makes before it moves,
/// in the order the card's clauses list them (CR 614.12).
#[derive(Clone, Debug)]
pub(crate) enum EntryDecision {
    /// "You may pay N life. If you don't, it enters tapped."
    PayLife(u32),
    /// "You may reveal a [filter] card from your hand. If you don't, it
    /// enters tapped." Boxed: a filter is far larger than a life amount.
    Reveal(Box<crate::targets::ObjectFilter>),
    /// "Choose a color."
    Color,
}

impl EntryDecision {
    /// The decisions a clause list asks for, in the list's order.
    fn asked_by(clauses: &[EntersWithSpec]) -> std::collections::VecDeque<EntryDecision> {
        clauses
            .iter()
            .filter_map(|s| match s {
                EntersWithSpec::TappedUnlessPayLife { life } => Some(EntryDecision::PayLife(*life)),
                EntersWithSpec::TappedUnlessReveal { filter } => {
                    Some(EntryDecision::Reveal(Box::new(filter.clone())))
                }
                EntersWithSpec::ChooseColor => Some(EntryDecision::Color),
                _ => None,
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PendingEntry {
    request: BattlefieldEntry,
    decisions: std::collections::VecDeque<EntryDecision>,
    remaining: std::collections::VecDeque<BattlefieldEntry>,
    ready: Vec<BattlefieldEntry>,
}

#[derive(Clone, Debug)]
pub(crate) enum EntryContinuation {
    Enter(BattlefieldEntry),
    EnterBatch(Vec<BattlefieldEntry>),
    Effect(Box<Effect>),
    Move {
        id: ObjectId,
        destination: Zone,
        cause: MoveCause,
    },
    DigRest {
        player: PlayerId,
        ids: Vec<ObjectId>,
        rest: DigRest,
    },
    LibraryOrder {
        player: PlayerId,
        cards: Vec<ObjectId>,
        placements: Vec<(ObjectId, crate::actions::CardDestination)>,
    },
}

/// The "enters with" clauses of a card that enters without its front face's
/// printed abilities: a manifested card has none, and one that enters
/// transformed has its back face's.
fn clauses_without_the_front(request: &BattlefieldEntry, obj: &crate::objects::GameObject) -> Vec<EntersWithSpec> {
    match &obj.back_face_characteristics {
        Some(back) if request.transformed && !request.face_down => back_face_entry_clauses(back),
        _ => Vec::new(),
    }
}

/// The "enters with" clauses of a transforming card's back face. A card
/// definition's own are its front face's, so what is left is what the rules
/// give the face: a Saga enters with a lore counter on it (CR 715.3a). A Saga
/// is told by its chapter abilities here, as it is for the counter each turn.
pub(crate) fn back_face_entry_clauses(back: &Characteristics) -> Vec<EntersWithSpec> {
    match back.saga_final_chapter {
        Some(_) => vec![EntersWithSpec::Counters { kind: CounterKind::Lore, count: 1 }],
        None => Vec::new(),
    }
}

impl GameState {
    /// The zone mover has no registry argument. Cache the declarations of
    /// cards present in this game at the engine boundary. Every route onto
    /// the battlefield reads them: a card that "enters with" counters or
    /// "enters tapped" does so however it enters, returned from a graveyard
    /// or put there by an effect as much as cast (CR 614.1c, 614.12;
    /// A1.5il). Played lands and permanent spells supply their lists
    /// directly, with the X and the delve count of the cast; without a cast
    /// both are 0.
    ///
    /// Only the objects that arrived since the last step are read: a card
    /// comes with an object, and an object keeps its card
    /// ([`crate::objects::GameObject::card_id`]). Debug builds check that a
    /// walk of every object would have cached the same cards.
    pub(crate) fn cache_entry_specs(&mut self, registry: &CardRegistry) {
        #[cfg(debug_assertions)]
        let by_full_walk: std::collections::BTreeSet<CardId> = self.entry_specs.keys().copied()
            .chain(self.objects.iter().map(|o| o.card_id)).collect();
        for id in self.objects.take_arrivals() {
            let Some(card) = self.objects.get(id).map(|o| o.card_id) else { continue };
            self.entry_specs.entry(card).or_insert_with(|| {
                registry
                    .get(card)
                    .map(|d| d.enters_with.clone())
                    .unwrap_or_default()
            });
        }
        // An entry is its card's and is never overwritten, so the same cards
        // are the same map.
        #[cfg(debug_assertions)]
        assert_eq!(
            self.entry_specs.keys().copied().collect::<std::collections::BTreeSet<_>>(), by_full_walk,
            "cache_entry_specs: the arrivals miss a card that an object has");
    }

    /// A selected face-up card is known to its incoming controller even
    /// while it waits in a hidden zone. Otherwise sampled worlds can give
    /// this same id a different identity before its entry choice is answered.
    fn remember_entering_card(&mut self, request: &BattlefieldEntry) {
        if !request.face_down
            && self
                .objects
                .get(request.object_id)
                .is_some_and(|o| o.zone.is_hidden())
        {
            if let Some(player) = self.players.get_mut(request.controller as usize) {
                player.known_cards.insert(request.object_id);
            }
        }
    }

    /// Returns the new id for an immediate entry; None if entry is parked
    /// or the object is absent. All post-entry modifications must be carried
    /// by the request, rather than depending on an immediate return value.
    pub(crate) fn enter_battlefield(&mut self, mut request: BattlefieldEntry) -> Option<ObjectId> {
        self.remember_entering_card(&request);
        if self.pending_choice.is_some() {
            self.entry_continuations
                .push_back(EntryContinuation::Enter(request));
            return None;
        }
        let obj = self.objects.get(request.object_id)?;
        if obj.zone == Zone::Battlefield {
            return None;
        }
        // CR 303.4g: an Aura that would enter from anywhere but the stack,
        // with no object or player it could enchant, stays where it is.
        if obj.characteristics.is_aura
            && obj.zone != Zone::Stack
            && request.attached_to.is_none()
            && !request.face_down
            && !request.transformed
            && !crate::sba::has_something_to_enchant(self, obj, request.controller)
        {
            return None;
        }
        if request.clauses.is_none() {
            request.clauses = Some(
                self.entry_specs
                    .get(&obj.card_id)
                    .cloned()
                    .unwrap_or_default(),
            );
        }
        if request.face_down || request.transformed {
            request.clauses = Some(clauses_without_the_front(&request, obj));
        }
        let decisions = EntryDecision::asked_by(request.clauses.as_ref().unwrap());
        if decisions.is_empty() {
            return self.finish_battlefield_entry(request, true);
        }
        self.pending_entry = Some(PendingEntry {
            request,
            decisions,
            remaining: Default::default(),
            ready: Vec::new(),
        });
        self.prompt_entry_decision();
        None
    }

    /// All replacement choices for a batch precede every entry in that
    /// batch. Payments are charged in order, so later choices cannot spend
    /// life already committed to an earlier entry (CR 614.12b).
    pub(crate) fn enter_battlefield_batch(&mut self, requests: Vec<BattlefieldEntry>) {
        // Preserve the whole selection, including ready cards and later
        // payments, before the first choice can expose it to sampling.
        for request in &requests {
            self.remember_entering_card(request);
        }
        if self.pending_choice.is_some() {
            self.entry_continuations
                .push_back(EntryContinuation::EnterBatch(requests));
        } else {
            self.stage_entry_batch(requests.into(), Vec::new());
        }
    }

    fn stage_entry_batch(
        &mut self,
        mut remaining: std::collections::VecDeque<BattlefieldEntry>,
        mut ready: Vec<BattlefieldEntry>,
    ) {
        while let Some(mut request) = remaining.pop_front() {
            let Some(obj) = self.objects.get(request.object_id) else {
                continue;
            };
            if obj.zone == Zone::Battlefield {
                continue;
            }
            if request.clauses.is_none() {
                request.clauses = Some(
                    self.entry_specs
                        .get(&obj.card_id)
                        .cloned()
                        .unwrap_or_default(),
                );
            }
            if request.face_down || request.transformed {
                request.clauses = Some(clauses_without_the_front(&request, obj));
            }
            let decisions = EntryDecision::asked_by(request.clauses.as_ref().unwrap());
            if !decisions.is_empty() {
                self.pending_entry = Some(PendingEntry {
                    request,
                    decisions,
                    remaining,
                    ready,
                });
                self.prompt_entry_decision();
                return;
            }
            ready.push(request);
        }
        // CR 613.7m: permanents that enter together get their timestamps
        // in APNAP order, the active player's first and then each other
        // player's in turn order, in the batch's own order within a player
        // (A1.5br). Only the timestamps follow that order; the entries are
        // still finished in the order the instruction listed them.
        if ready.len() > 1 {
            let active = self.active_player() as usize;
            let players = self.num_players() as usize;
            let seat = |r: &BattlefieldEntry|
                (r.controller as usize + players - active) % players;
            let mut order: Vec<usize> = (0..ready.len()).collect();
            order.sort_by_key(|&i| seat(&ready[i]));
            for i in order {
                ready[i].timestamp = Some(self.next_timestamp());
            }
        }
        // CR 614.12: permanents entering simultaneously do not apply their own
        // printed replacement effects to one another's entry, regardless of
        // batch order. Defer installation until every entrant has landed.
        let mut entered = Vec::with_capacity(ready.len());
        for request in ready {
            if let Some(new_id) = self.finish_battlefield_entry(request, false) {
                entered.push(new_id);
            }
        }
        for new_id in entered {
            self.install_printed_replacements(new_id);
        }
    }

    /// Ask the entering permanent's controller the decision at the front
    /// of its queue.
    fn prompt_entry_decision(&mut self) {
        let entry = self.pending_entry.as_ref().expect("entry continuation");
        let player = entry.request.controller;
        let object_id = entry.request.object_id;
        let kind = match entry.decisions.front().expect("unanswered entry decision") {
            EntryDecision::PayLife(life) => ChoiceKind::OptionalCost {
                cost: OptionalPaymentKind::Life(*life),
            },
            // Up to one of the cards that can be revealed; picking none
            // declines. With no such card the choice holds only the decline.
            EntryDecision::Reveal(filter) => ChoiceKind::PickCards {
                candidates: self.entry_reveal_candidates(player, object_id, filter),
                min: 0,
                max: 1,
            },
            EntryDecision::Color => ChoiceKind::ChooseColor,
        };
        self.push_pending_choice(
            player,
            ChoiceContext::EnteringBattlefield { object_id },
            kind,
        );
    }

    /// The cards `player` may reveal for an entering permanent's reveal
    /// clause: the cards in hand that match `filter` by their
    /// characteristics there, never the entering card itself. One option
    /// per distinct card, since revealing either of two Plains is the same
    /// act, taking the lowest object id of each; in object-id order.
    fn entry_reveal_candidates(
        &self,
        player: PlayerId,
        entering: ObjectId,
        filter: &crate::targets::ObjectFilter,
    ) -> Vec<ObjectId> {
        let mut matching: Vec<(ObjectId, CardId)> = self
            .objects
            .objects_in_zone(Zone::Hand(player))
            .filter(|o| o.id != entering && filter.matches(o, self, player))
            .map(|o| (o.id, o.card_id))
            .collect();
        matching.sort_unstable();
        let mut seen: Vec<CardId> = Vec::new();
        matching
            .into_iter()
            .filter(|(_, card)| {
                let fresh = !seen.contains(card);
                if fresh {
                    seen.push(*card);
                }
                fresh
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// The reveal clause the pending entry is waiting on, for the view's
    /// prompt. `None` when no entry waits on a reveal.
    pub(crate) fn pending_entry_reveal_filter(&self) -> Option<&crate::targets::ObjectFilter> {
        match self.pending_entry.as_ref()?.decisions.front()? {
            EntryDecision::Reveal(filter) => Some(filter.as_ref()),
            EntryDecision::PayLife(_) | EntryDecision::Color => None,
        }
    }

    fn take_pending_entry(&mut self, object_id: ObjectId) -> PendingEntry {
        let entry = self
            .pending_entry
            .take()
            .expect("entry decision without entry");
        assert_eq!(
            entry.request.object_id, object_id,
            "entry decision for another object"
        );
        entry
    }

    /// The decision at the front of the queue is answered: ask the next
    /// one, or let the batch go on once this entry has none left.
    fn continue_pending_entry(&mut self, mut entry: PendingEntry) {
        if entry.decisions.is_empty() {
            entry.ready.push(entry.request);
            self.stage_entry_batch(entry.remaining, entry.ready);
        } else {
            self.pending_entry = Some(entry);
            self.prompt_entry_decision();
        }
    }

    pub(crate) fn answer_entry_payment(&mut self, object_id: ObjectId, pay: bool) {
        let mut entry = self.take_pending_entry(object_id);
        let Some(EntryDecision::PayLife(amount)) = entry.decisions.pop_front() else {
            panic!("entry payment answered, but the entry asked for something else");
        };
        if pay {
            let life = self.player(entry.request.controller).life;
            assert!(
                amount == 0 || (life >= 0 && life as u32 >= amount),
                "unaffordable entry payment"
            );
            crate::effects::lose_life(self, entry.request.controller, amount);
        } else {
            // Paying another clause must never undo this, or another
            // independent tapped requirement.
            entry.request.tapped = true;
        }
        self.continue_pending_entry(entry);
    }

    /// Answer an entry's reveal clause with the card picked, or with none.
    /// A revealed card becomes known to every player and stays in hand;
    /// declining taps the entering permanent, which no other clause's
    /// answer undoes.
    pub(crate) fn answer_entry_reveal(&mut self, object_id: ObjectId, picked: &[ObjectId]) {
        let mut entry = self.take_pending_entry(object_id);
        let Some(EntryDecision::Reveal(_)) = entry.decisions.pop_front() else {
            panic!("entry reveal answered, but the entry asked for something else");
        };
        // The pick is one of the candidates the prompt listed; the
        // dispatcher has checked that. The card is not matched against the
        // filter again: in a world another player sampled while this prompt
        // waited, the listed id can hold a different card, and the prompt's
        // list is what the choice was made from.
        match picked {
            [] => entry.request.tapped = true,
            [card] => {
                for p in 0..self.num_players() {
                    self.player_mut(p).known_cards.insert(*card);
                }
            }
            _ => panic!("entry reveal of more than one card"),
        }
        self.continue_pending_entry(entry);
    }

    /// Answer an entry's "choose a color" clause.
    pub(crate) fn answer_entry_color(&mut self, object_id: ObjectId, color: Color) {
        let mut entry = self.take_pending_entry(object_id);
        let Some(EntryDecision::Color) = entry.decisions.pop_front() else {
            panic!("entry color answered, but the entry asked for something else");
        };
        entry.request.chosen_color = Some(color);
        self.continue_pending_entry(entry);
    }

    fn finish_battlefield_entry(
        &mut self,
        request: BattlefieldEntry,
        install_replacements: bool,
    ) -> Option<ObjectId> {
        let id = request.object_id;
        let from = self.objects.get(id)?.zone;
        if from == Zone::Battlefield {
            return None;
        }
        // A non-resolution effect can move a spell directly off the stack.
        if from == Zone::Stack {
            if let Some(pos) = self.stack.iter().position(|e| e.id == id && e.is_spell()) {
                let entry = self.stack.remove(pos);
                if let Some(obj) = self.objects.get_mut(id) {
                    if let Some(chars) = entry.pre_adventure_characteristics {
                        obj.characteristics = chars;
                    }
                    if let Some(chars) = entry.pre_split_characteristics {
                        obj.characteristics = chars;
                        obj.visible_face = 0;
                    }
                }
            }
        }
        let (new_id, from) = self.swap_to_zone_reid(id, Zone::Battlefield)?;
        let obj = self.objects.get_mut(new_id).unwrap();
        obj.controller = request.controller;
        if let Some(colors) = request.colors_spent {
            obj.colors_paid = colors;
        }
        obj.kicked = request.kicked;
        obj.chosen_color = request.chosen_color;
        if request.face_down {
            obj.status.face_down = true;
            obj.characteristics = Characteristics {
                power: Some(crate::types::PtValue::Fixed(2)),
                toughness: Some(crate::types::PtValue::Fixed(2)),
                types: crate::types::TypeLine::new().with(crate::types::TypeLine::CREATURE),
                ..Default::default()
            };
        }
        if request.transformed {
            obj.show_back_face();
        }
        self.emit(GameEvent::ZoneChange {
            object_id: id,
            from,
            to: Zone::Battlefield,
            new_id,
            cause: request.cause,
        });
        crate::stack::apply_enters_with_clauses(
            self,
            new_id,
            request.clauses.as_deref().unwrap_or(&[]),
            request.x_value,
            request.delve_count,
        );
        for (kind, count) in request.counters {
            self.place_counters(
                crate::replacement::CounterTarget::Object(new_id),
                kind,
                count,
            );
        }
        self.after_enter_battlefield_with_options(new_id, request.timestamp, install_replacements);
        for effect in &request.becomes {
            effect.for_entered(new_id).execute(self);
        }
        if request.tapped {
            self.objects.get_mut(new_id).unwrap().tap();
        }
        if request.attacking {
            crate::effects::enter_tapped_attacking(self, new_id, request.controller);
        }
        if let Some(target) = request.attached_to {
            Effect::Attach {
                equipment_or_aura: new_id,
                target,
            }
            .execute(self);
        }
        self.emit(GameEvent::EntersBattlefield {
            object_id: new_id,
            from_zone: from,
            was_cast: request.was_cast,
        });
        if request.reveal {
            for p in 0..self.num_players() {
                self.player_mut(p).known_cards.insert(new_id);
            }
        }
        if let Some(object_id) = request.resolved_spell {
            self.emit(GameEvent::SpellResolved { object_id });
        }
        Some(new_id)
    }

    pub(crate) fn drain_entry_continuations(&mut self) {
        let previous_resolving = self.currently_resolving;
        let previous_resolving_controller = self.currently_resolving_controller;
        let previous_resolving_source = self.currently_resolving_source;
        if let Some(parked) = &self.pending_resolution {
            self.currently_resolving = Some(parked.entry.id);
            self.currently_resolving_controller = Some(parked.entry.controller);
            self.currently_resolving_source = Some(parked.entry.source);
        }
        while self.pending_choice.is_none() && !self.entry_continuations.is_empty() {
            // New work generated by the current instruction precedes the
            // outer tail. This matters for nested Sequence/ForEach bodies.
            let mut tail = std::mem::take(&mut self.entry_continuations);
            match tail.pop_front().unwrap() {
                EntryContinuation::Enter(request) => {
                    self.enter_battlefield(request);
                }
                EntryContinuation::EnterBatch(requests) => self.enter_battlefield_batch(requests),
                EntryContinuation::Effect(effect) => effect.execute(self),
                EntryContinuation::Move {
                    id,
                    destination,
                    cause,
                } => {
                    self.move_object_to_zone(id, destination, cause);
                }
                EntryContinuation::DigRest { player, ids, rest } => {
                    crate::effects::apply_dig_rest(self, player, &ids, rest)
                }
                EntryContinuation::LibraryOrder {
                    player,
                    cards,
                    placements,
                } => crate::engine::finish_library_order(self, player, &cards, &placements),
            }
            self.entry_continuations.extend(tail);
        }
        self.currently_resolving = previous_resolving;
        self.currently_resolving_controller = previous_resolving_controller;
        self.currently_resolving_source = previous_resolving_source;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::GameObject;
    use crate::registry::{CardDefinition, EntersWithSpec};
    use crate::types::TypeLine;

    /// A registry of `n` creatures, card ids 1 to `n`; the even ones enter
    /// tapped.
    fn registry(n: u32) -> CardRegistry {
        let mut reg = CardRegistry::new();
        for k in 1..=n {
            let name = reg.interner_mut().intern(&format!("Test Card {k}"));
            let def = CardDefinition::new(name, bear(name));
            let def = if k % 2 == 0 { def.with_enters_with(EntersWithSpec::Tapped) } else { def };
            assert_eq!(reg.register(def), k as CardId);
        }
        reg
    }

    fn bear(name: crate::types::SmallString) -> Characteristics {
        Characteristics {
            name,
            types: TypeLine::CREATURE.into(),
            power: Some(crate::types::PtValue::Fixed(2)),
            toughness: Some(crate::types::PtValue::Fixed(2)),
            ..Default::default()
        }
    }

    fn put(s: &mut GameState, reg: &CardRegistry, card: CardId, zone: Zone) -> ObjectId {
        let id = s.allocate_object_id();
        s.objects.insert(GameObject::new(id, 0, zone, card, reg.get(card).unwrap().base_characteristics.clone()));
        id
    }

    /// The cards cached so far, with how many clauses each has.
    fn cached(s: &GameState) -> Vec<(CardId, usize)> {
        let mut v: Vec<_> = s.entry_specs.iter().map(|(c, e)| (*c, e.len())).collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn a_card_is_cached_when_its_object_arrives() {
        let reg = registry(6);
        let mut s = GameState::new(2, 0);
        put(&mut s, &reg, 1, Zone::Hand(0));
        let held = put(&mut s, &reg, 2, Zone::Hand(0));
        s.cache_entry_specs(&reg);
        assert_eq!(cached(&s), [(1, 0), (2, 1)]);
        // A move gives the object a new id and leaves its card alone.
        s.move_object_to_zone(held, Zone::Graveyard(0), MoveCause::SpellResolution);
        s.cache_entry_specs(&reg);
        assert_eq!(cached(&s), [(1, 0), (2, 1)]);
        // One that is gone again before the next step was never walked.
        let gone = put(&mut s, &reg, 3, Zone::Battlefield);
        s.objects.remove(gone);
        // A sampled world deals another card under the id it replaces.
        let slot = put(&mut s, &reg, 5, Zone::Library(1));
        s.cache_entry_specs(&reg);
        let mut other = s.objects.remove(slot).unwrap();
        other.card_id = 6;
        s.objects.insert(other);
        // A clone taken in between still owes the card.
        let mut copy = s.clone();
        for s in [&mut s, &mut copy] {
            s.cache_entry_specs(&reg);
            assert_eq!(cached(s), [(1, 0), (2, 1), (5, 0), (6, 1)]);
        }
        // An arena read back from a file owes all of its cards.
        let mut back = GameState::new(2, 0);
        back.objects = serde_json::from_str(&serde_json::to_string(&s.objects).unwrap()).unwrap();
        back.cache_entry_specs(&reg);
        assert_eq!(cached(&back), [(1, 0), (2, 1), (6, 1)]);
    }

    /// The ways a permanent looks like another card while it stays in play:
    /// none gives it another card id, and the copy is a new object.
    #[test]
    fn a_new_face_keeps_the_card_and_a_copy_arrives() {
        let reg = registry(4);
        let mut s = GameState::new(2, 0);
        let permanent = put(&mut s, &reg, 2, Zone::Battlefield);
        let back = bear(reg.get(3).unwrap().name);
        s.objects.get_mut(permanent).unwrap().back_face_characteristics = Some(back.clone());
        let top = put(&mut s, &reg, 4, Zone::Library(0));
        s.player_mut(0).library_top_to_bottom.push(top);
        s.cache_entry_specs(&reg);

        Effect::Transform { target: permanent }.execute(&mut s);
        let o = s.objects.get(permanent).unwrap();
        assert_eq!((o.card_id, o.visible_face, o.characteristics.name), (2, 1, back.name), "transformed");
        s.cache_entry_specs(&reg);

        Effect::Manifest { player: 0 }.execute(&mut s);
        let down = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.status.face_down).expect("a manifest");
        assert_eq!(down.card_id, 4, "face down");
        s.cache_entry_specs(&reg);

        Effect::CopyPermanent { target: permanent }.execute(&mut s);
        let copies: Vec<_> = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).collect();
        assert_eq!(copies.iter().map(|o| o.card_id).collect::<Vec<_>>(), [2], "copied");
        assert_ne!(copies[0].id, permanent);
        s.cache_entry_specs(&reg);
        assert_eq!(cached(&s), [(2, 1), (4, 1)]);
    }

    /// The check is what holds the rule on [`GameObject::card_id`]: a card
    /// written into an object in play is not an arrival.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "the arrivals miss a card")]
    fn a_card_written_in_place_is_caught() {
        let reg = registry(2);
        let mut s = GameState::new(2, 0);
        let id = put(&mut s, &reg, 1, Zone::Battlefield);
        s.cache_entry_specs(&reg);
        s.objects.get_mut(id).unwrap().card_id = 2;
        s.cache_entry_specs(&reg);
    }
}
