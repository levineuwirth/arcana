// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Serializable view of a game for UI frontends — the keystone for the
//! web/server GUI (the live [`GameState`]/`Session` can't serialize because it
//! holds fn-pointer-bearing continuous/replacement/triggered effects, so we send
//! a flattened projection instead) and equally usable by a native egui app
//! reading it in-process.
//!
//! [`view_state`] projects `(GameState, perspective, legal actions)` into a
//! [`ViewState`] of plain serde data: life, zone counts, the perspective
//! player's hand, every battlefield permanent (name + computed P/T + tapped),
//! the stack, and the legal actions with human-readable labels. `name` is enough
//! for a frontend to fetch card art (e.g. from Scryfall). Hidden information is
//! respected — only the perspective player's hand contents are filled in; other
//! hands are counts only. Pass a perspective-projected state if you also want
//! opponents' hidden cards anonymized at the source.

use serde::{Deserialize, Serialize};

use crate::actions::Action;
use crate::objects::ObjectId;
use crate::registry::CardRegistry;
use crate::render::render_action;
use crate::state::{GameResult, GameState};
use crate::types::PlayerId;
use crate::zones::Zone;

/// One battlefield/hand/stack object, flattened for display.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CardView {
    pub id: ObjectId,
    /// Card name — also the key a frontend uses to fetch art (Scryfall, etc.).
    /// Empty for a hidden/anonymized object.
    pub name: String,
    /// Rendered mana cost ("{2}{G}{G}"); `None` for objects with no cost (lands,
    /// tokens) or hidden objects.
    pub mana_cost: Option<String>,
    /// Mana value (converted mana cost) — 0 if no cost.
    pub mana_value: u32,
    /// Printed type line ("Legendary Creature — Elf Warrior", "Basic Land —
    /// Forest", "Instant"). Empty for a hidden object.
    pub type_line: String,
    /// Whether this object is a land — lets a frontend tally untapped mana
    /// sources without re-parsing the type line.
    pub is_land: bool,
    /// For the perspective player's hand, graveyard and exile only: true if
    /// this card could be cast or played this turn assuming the player taps
    /// out (see [`crate::legal_actions::playable_cards`]). Always false for
    /// opponents' objects, the battlefield, and the stack.
    pub playable: bool,
    /// For the perspective player's battlefield, hand and graveyard only: true
    /// if it has an activated ability, other than a mana ability, that they could
    /// activate this turn assuming they tap out for mana (potential,
    /// mana-floated). Lets a card-driven UI offer activation (auto-tapping the
    /// cost) even when the mana isn't floated yet. False elsewhere.
    #[serde(default)]
    pub activatable: bool,
    /// Printed keyword abilities by stable glossary key ("Flying", "Ward", …),
    /// deduped + sorted. A frontend pairs these with
    /// [`crate::glossary::keyword_glossary`] for reminder text.
    pub keywords: Vec<String>,
    /// Computed power/toughness; `None` for non-creatures.
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub tapped: bool,
    /// A card exiled face down (CR 406.3): no player may look at it, so
    /// every other field is blank from every perspective, its owner's
    /// included. A frontend draws a card back.
    #[serde(default)]
    pub face_down: bool,
}

/// One player's public state plus (for the perspective player) their hand.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PlayerView {
    pub id: PlayerId,
    pub life: i32,
    pub hand_count: usize,
    pub library_count: usize,
    pub graveyard_count: usize,
    /// Cards in this player's exile (owner-filtered; Exile is a shared zone).
    pub exile_count: usize,
    /// Floating (unspent) mana in this player's pool — usually 0 between
    /// decisions, non-zero mid-cast.
    pub mana_pool: usize,
    /// This player's energy counters ({E}) — public. Shown in the HUD when > 0.
    pub energy: u32,
    /// This player's poison counters — public. 10 = loss (CR 104.3c). Shown in
    /// the HUD when > 0 (Toxic / Infect).
    pub poison: u32,
    /// Filled only for the perspective player (hidden information).
    pub hand: Vec<CardView>,
    pub battlefield: Vec<CardView>,
    /// This player's graveyard contents (public — both players' are visible), for
    /// the zone viewer. Order is the graveyard's iteration order.
    pub graveyard: Vec<CardView>,
    /// This player's exiled cards (public exile; face-down exile would need its
    /// own treatment, not modeled here). For the zone viewer.
    pub exile: Vec<CardView>,
}

/// A legal action plus its display label and stable index into the `legal`
/// slice the frontend was given (the frontend sends the index back to apply).
///
/// `source` is the game object the action acts FROM when there is one — the land
/// played, the spell cast, or the permanent whose ability is activated — so a
/// card-driven UI can map a click on that card to its legal action(s) instead of
/// rendering a button. `None` for actions with no single source (pass, choices,
/// combat declarations).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ActionView {
    pub index: usize,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ObjectId>,
    /// The action's chosen target(s), if any — so a card-driven UI can offer
    /// board-click targeting (highlight these, click one to apply) and draw a
    /// source→target arrow. Empty for untargeted actions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<TargetRef>,
    /// An activation that only makes mana.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mana: bool,
}

/// A single target of an action, for the targeting UI: an object (permanent /
/// card on the stack) or a player.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TargetRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<PlayerId>,
}

/// The object an action acts FROM, for card-driven UIs (see [`ActionView::source`]).
pub fn action_source(a: &Action) -> Option<ObjectId> {
    match a {
        Action::PlayLand { object_id, .. } => Some(*object_id),
        Action::CastSpell { object_id, .. } => Some(*object_id),
        Action::ActivateAbility { source, .. } => Some(*source),
        _ => None,
    }
}

/// The action's chosen targets, for board-click targeting (see
/// [`ActionView::targets`]): those of a cast or an activation, and the cards or
/// player an answer to a question picks.
pub fn action_targets(a: &Action) -> Vec<TargetRef> {
    use crate::actions::{ChoiceAction, ChoiceResponse};
    // A ChooseObject pick (discard-to-hand-size / sacrifice-from-hand) — expose
    // the picked object so the UI can map a hand card to its choice action and
    // make it click-to-select (like mulligan bottoming) rather than a wall of
    // "Choose <card>" buttons.
    let object = |id: &ObjectId| TargetRef { object: Some(*id), player: None };
    let player = |p: &PlayerId| TargetRef { object: None, player: Some(*p) };
    let sel = match a {
        Action::MakeChoice(ChoiceAction::ChooseObject(id)) => return vec![object(id)],
        Action::MakeChoice(ChoiceAction::ChoosePlayer(p)) => return vec![player(p)],
        Action::SubmitResolutionChoice { response, .. } => match response {
            ChoiceResponse::PickCards { picked } => return picked.iter().map(object).collect(),
            ChoiceResponse::PickPlayer { picked } => return vec![player(picked)],
            ChoiceResponse::ChooseTargets { selection } => Some(selection),
            _ => None,
        },
        Action::CastSpell { targets, .. } => Some(targets),
        Action::ActivateAbility { targets, .. } => Some(targets),
        _ => None,
    };
    sel.map(|s| s.targets.iter().map(|t| TargetRef {
        object: t.object_id(),
        player: t.player_id(),
    }).collect()).unwrap_or_default()
}

/// A complete, serializable snapshot of the game from one player's view.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ViewState {
    pub turn: u32,
    /// "{phase:?}/{step:?}".
    pub phase: String,
    pub active_player: PlayerId,
    pub priority_player: PlayerId,
    /// Whose view this is.
    pub perspective: PlayerId,
    pub players: Vec<PlayerView>,
    pub stack: Vec<CardView>,
    pub legal: Vec<ActionView>,
    /// A pending card-pick the perspective player must make (a library search /
    /// tutor / reanimation), surfaced as a visual picker. `None` otherwise.
    pub choice: Option<ChoiceView>,
    /// A one-line description of the decision the perspective player faces when
    /// it isn't a visual picker (e.g. "Choose a target for Guide of Souls"),
    /// shown as a header above the action buttons so it's clear what they're
    /// answering. `None` when there's no special pending decision.
    pub prompt: Option<String>,
    /// Set once the game is decided ("Win(0)" / "Draw" / …).
    pub game_over: Option<String>,
}

/// One pickable card in a [`ChoiceView`], paired with the `legal` index that
/// selects it (so the frontend submits via the normal action path).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChoiceCardOption {
    pub card: CardView,
    pub action: usize,
}

/// A pending "pick a card from a zone" choice (PickCards) rendered for a visual
/// picker: the prompt, the pickable candidates (the applicable cards), the full
/// searched zone with the candidates FIRST (so you see your whole library with
/// the matches at the front), and the `legal` index of the "pick nothing"
/// option when the choice is optional.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChoiceView {
    pub prompt: String,
    pub min: u32,
    pub max: u32,
    pub options: Vec<ChoiceCardOption>,
    /// Every card in the searched zone (candidates first), for visualization.
    pub pool: Vec<CardView>,
    /// `legal` index of "pick nothing" (present when min == 0).
    pub decline: Option<usize>,
}

/// Build the visual-picker [`ChoiceView`] for a pending PickCards the
/// perspective player owns. `legal` is the same action slice the frontend
/// indexes, so each option carries the index that selects it.
///
/// Pass the *authoritative* (un-anonymized) state: a library lives in a hidden
/// zone, and an information-set projection keeps only the cards a search may
/// find ([`shown_by_pending_choice`]), where the picker also lists the rest of
/// the searched zone. The web layer recomputes this from `Session::state()`
/// for that reason.
///
/// Scoped to SEARCHABLE card zones (library / graveyard / exile). Battlefield
/// and hand picks (sacrifice, discard, enlist, …) stay as on-board / text
/// choices — a full-screen card grid there would hijack their existing UI.
pub fn build_choice_view(
    state: &GameState, registry: &CardRegistry, perspective: PlayerId, legal: &[Action],
) -> Option<ChoiceView> {
    use crate::actions::{ChoiceFollowUp, ChoiceKind, ChoiceResponse};
    use crate::zones::Zone;
    let pc = state.pending_choice.as_ref()?;
    if pc.choosing_player != perspective {
        return None;
    }
    let ChoiceKind::PickCards { candidates, min, max } = &pc.kind else { return None; };
    // The visual card-grid modal maps each card to a single-card pick action;
    // multi-pick choices (e.g. Collected Company, max > 1) fall back to the
    // standard subset action list so 2+-card picks remain selectable.
    if *max > 1 {
        return None;
    }

    // The searched zone is wherever the candidates live; only show the visual
    // picker for zones a player searches/browses through a grid.
    let zone = match candidates.first().and_then(|&id| state.objects.get(id)).map(|o| o.zone) {
        Some(z @ (Zone::Library(_) | Zone::Graveyard(_) | Zone::Exile)) => z,
        _ => return None,
    };

    let pick_index = |id: ObjectId| legal.iter().position(|a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. }
            if picked.len() == 1 && picked[0] == id));
    let decline = legal.iter().position(|a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. }
            if picked.is_empty()));

    let options: Vec<ChoiceCardOption> = candidates.iter()
        .filter_map(|&id| pick_index(id).map(|action| ChoiceCardOption {
            card: card_view(state, registry, id), action,
        }))
        .collect();

    // Pool = the searched zone, matching candidates first. A true search lets
    // you look at the WHOLE zone (CR 701.23a), and one of a library ends by
    // shuffling it. "Look at the top N" shows those cards and shuffles
    // nothing: the rest of the library must not leak, so its pool stays the
    // candidates alone.
    let cand: crate::collections::HashSet<ObjectId> = candidates.iter().copied().collect();
    let mut pool: Vec<CardView> = candidates.iter()
        .map(|&id| card_view(state, registry, id)).collect();
    let look_at_whole_zone = !matches!(zone, Zone::Library(_))
        || library_shuffled_by_pending_choice(state).is_some();
    if look_at_whole_zone {
        for o in state.objects.objects_in_zone(zone) {
            if !cand.contains(&o.id) { pool.push(card_view(state, registry, o.id)); }
        }
    }
    let prompt = match (state.pending_choice_follow_up.as_ref(), zone) {
        (Some(ChoiceFollowUp::SearchPicks { groups, .. }), _) => {
            search_prompt(groups.first().map_or(&[], |(_, to)| to))
        }
        (Some(ChoiceFollowUp::MoveToZone { destination: Zone::Exile, shuffle_library_owner: None, .. }
            | ChoiceFollowUp::DigTopFinish { dest: crate::effects::DigDest::ExileToPlay(_), .. }),
            Zone::Library(_)) => "Choose a card to exile".to_string(),
        (Some(ChoiceFollowUp::MayPlayFromExile { .. }), _) => "Choose the card you may play".to_string(),
        (_, Zone::Library(_)) => "Search your library".to_string(),
        (_, Zone::Graveyard(_)) => "Choose a card from the graveyard".to_string(),
        (_, Zone::Exile) => "Choose an exiled card".to_string(),
        _ => "Choose a card".to_string(),
    };
    Some(ChoiceView { prompt, min: *min, max: *max, options, pool, decline })
}

/// "a" or "an" for a card type named in a prompt ("an Island").
fn indefinite_article(word: &str) -> &'static str {
    match word.chars().next().map(|c| c.to_ascii_lowercase()) {
        Some('a' | 'e' | 'i' | 'o' | 'u') => "an",
        _ => "a",
    }
}

/// What a pick among `candidates` asks for: how many, of what, and to what end
/// where the follow-up says so.
fn pick_prompt(state: &GameState, candidates: &[ObjectId], min: u32, max: u32) -> String {
    use crate::actions::ChoiceFollowUp;
    let zone = candidates.first().and_then(|&id| state.objects.get(id)).map(|o| o.zone);
    let many = |noun: &str| match (min, max) {
        (1, 1) => format!("a {noun}"),
        (a, b) if a == b => format!("{b} {noun}s"),
        (_, 1) => format!("up to one {noun}"),
        (_, b) => format!("up to {b} {noun}s"),
    };
    match (state.pending_choice_follow_up.as_ref(), zone) {
        (Some(ChoiceFollowUp::Sacrifice { .. }), _) => format!("Sacrifice {}", many("permanent")),
        (Some(ChoiceFollowUp::Discard { .. }), _) => format!("Discard {}", many("card")),
        (Some(ChoiceFollowUp::Destroy), _) => format!("Destroy {}", many("permanent")),
        (Some(ChoiceFollowUp::Tap), _) => format!("Tap {}", many("permanent")),
        (Some(ChoiceFollowUp::MayPlayFromExile { .. }), _) => "Choose the card you may play".to_string(),
        (Some(ChoiceFollowUp::SearchPicks { groups, .. }), _) => {
            search_prompt(groups.first().map_or(&[], |(_, to)| to))
        }
        (_, Some(Zone::Hand(_))) => format!("Choose {} from your hand", many("card")),
        (_, Some(Zone::Battlefield)) => format!("Choose {}", many("permanent")),
        _ => format!("Choose {}", many("card")),
    }
}

/// What the next pick of a search is for: where the card goes, and how many
/// the search may still find with it.
fn search_prompt(to: &[crate::effects::SearchTo]) -> String {
    use crate::effects::SearchTo;
    let place = match to.first() {
        Some(SearchTo::Hand { .. }) => " for your hand",
        Some(SearchTo::Battlefield { tapped: true }) => " to enter tapped",
        Some(SearchTo::Battlefield { tapped: false }) => " to enter the battlefield",
        Some(SearchTo::Graveyard) => " for your graveyard",
        Some(SearchTo::Exile) => " to exile",
        None => "",
    };
    match to.len() {
        0 | 1 => format!("Search your library: a card{place}, or none"),
        n => format!("Search your library: a card{place}, or stop (up to {n} left)"),
    }
}

/// The cards the pending choice is showing the player who has to answer it,
/// wherever they are: no player is asked to arrange or pick among cards they
/// may not look at. That is the cards of a scry or a surveil, the candidates
/// of a pick, every card looked at when the pick is from the top of a
/// library, and the card an explore turned up that its player may put into
/// the graveyard. Empty for any other player and for any other kind of
/// choice. Sorted, each id once.
///
/// A projection for the chooser keeps these cards (`arcana-ai`'s
/// `information_set::project`, roadmap A1.5gu): a search that samples
/// worlds scores the answers on them, and an answer names its cards by id.
///
/// A player searching a library sees all of it, and this names only the
/// cards the search may find. The rest are the remainder of a deck whose
/// list is known, in an order the search ends by shuffling
/// ([`library_shuffled_by_pending_choice`]); kept under their ids and in
/// their places they would hand a sampled world the game's own order.
/// [`looked_at`] and [`build_choice_view`] are what the web page draws for
/// a person, from the authoritative state.
pub fn shown_by_pending_choice(state: &GameState, perspective: PlayerId) -> Vec<ObjectId> {
    use crate::actions::{ChoiceFollowUp, ChoiceKind};
    let Some(pc) = state.pending_choice.as_ref().filter(|pc| pc.choosing_player == perspective) else {
        return Vec::new();
    };
    let mut shown: Vec<ObjectId> = match &pc.kind {
        ChoiceKind::OrderCards { cards, .. } => cards.clone(),
        ChoiceKind::PickCards { candidates, .. } => {
            let mut shown = candidates.clone();
            if let Some(ChoiceFollowUp::DigTopFinish { looked_at, .. }) =
                state.pending_choice_follow_up.as_ref()
            {
                shown.extend(looked_at.iter().copied());
            }
            // The rest of the search: what it found already, and what its
            // later picks may find.
            if let Some(ChoiceFollowUp::SearchPicks { groups, picked, .. }) =
                state.pending_choice_follow_up.as_ref()
            {
                shown.extend(groups.iter().flat_map(|(cards, _)| cards.iter().copied()));
                shown.extend(picked.iter().map(|(card, _)| *card));
            }
            shown
        }
        ChoiceKind::YesNo { .. } => match state.pending_choice_follow_up.as_ref() {
            Some(ChoiceFollowUp::ExploreMayMill { card, .. }) => vec![*card],
            _ => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    shown.sort_unstable();
    shown.dedup();
    shown
}

/// The player whose library the answer to the pending choice shuffles,
/// whatever the answer is: the library a search is going through. From here
/// on its order tells nobody anything, the searcher included, so a
/// projection does not keep it (roadmap A1.5gu).
pub fn library_shuffled_by_pending_choice(state: &GameState) -> Option<PlayerId> {
    use crate::actions::ChoiceFollowUp;
    state.pending_choice.as_ref()?;
    match state.pending_choice_follow_up.as_ref()? {
        ChoiceFollowUp::MoveToZone { shuffle_library_owner, .. }
        | ChoiceFollowUp::MoveToBattlefield { shuffle_library_owner, .. } => *shuffle_library_owner,
        ChoiceFollowUp::SearchPicks { player, .. } => Some(*player),
        _ => None,
    }
}

/// The hidden cards a pending question has `perspective` looking at: those of a
/// scry, a surveil, or a pick of several from the top of a library. Their names
/// are in the authoritative state only, as for [`build_choice_view`].
pub fn looked_at(state: &GameState, perspective: PlayerId) -> Vec<ObjectId> {
    use crate::actions::ChoiceKind;
    let Some(pc) = state.pending_choice.as_ref().filter(|pc| pc.choosing_player == perspective) else {
        return Vec::new();
    };
    let cards = match &pc.kind {
        ChoiceKind::OrderCards { cards, .. } => cards,
        ChoiceKind::PickCards { candidates, max, .. } if *max > 1 => candidates,
        _ => return Vec::new(),
    };
    cards.iter().copied()
        .filter(|&id| state.objects.get(id).is_some_and(|o| matches!(o.zone, Zone::Library(_))))
        .collect()
}

/// A one-line description of the pending decision for `perspective`, so the UI
/// can show "what am I answering?" above the action buttons. Returns `None` when
/// there's no special pending decision, or its buttons say it all.
pub fn decision_prompt(
    state: &GameState, registry: &CardRegistry, perspective: PlayerId,
) -> Option<String> {
    use crate::actions::ChoiceKind;
    // Special actions carry no `pending_choice`, so they'd otherwise show bare
    // "Choose <card>" buttons with no context. Name the cleanup discard.
    if state.priority.special_action == Some(crate::priority::SpecialAction::DiscardToHandSize)
        && state.priority.player == perspective
    {
        let max = state.effective_max_hand_size(perspective);
        let over = state.objects.count_in_zone(Zone::Hand(perspective))
            .saturating_sub(max);
        return Some(format!(
            "Discard {over} card{} — you're over the {max}-card limit",
            if over == 1 { "" } else { "s" },
        ));
    }
    let pc = state.pending_choice.as_ref()?;
    if pc.choosing_player != perspective {
        return None;
    }
    let name_of = |id: ObjectId| -> Option<String> {
        let o = state.objects.get(id)?;
        registry.interner().resolve(o.characteristics.name)
            .filter(|s| !s.is_empty()).map(|s| s.to_string())
    };
    if let crate::actions::ChoiceContext::EnteringBattlefield { object_id } = pc.context {
        if let ChoiceKind::OptionalCost { cost: crate::actions::OptionalPaymentKind::Life(life) } = &pc.kind {
            let name = name_of(object_id).unwrap_or_else(|| "This permanent".to_string());
            return Some(format!("Pay {life} life? If you decline, {name} enters tapped."));
        }
        if matches!(pc.kind, ChoiceKind::ChooseColor) {
            let name = name_of(object_id).unwrap_or_else(|| "this permanent".to_string());
            return Some(format!("Choose a color for {name}"));
        }
        // A reveal land: name what may be revealed and what declining costs.
        if let (ChoiceKind::PickCards { .. }, Some(filter)) =
            (&pc.kind, state.pending_entry_reveal_filter())
        {
            let name = name_of(object_id).unwrap_or_else(|| "This permanent".to_string());
            let kinds: Vec<&str> = filter.subtypes_any.iter().flatten()
                .filter_map(|s| registry.interner().resolve(*s))
                .collect();
            let what = match kinds.as_slice() {
                [] => "a card".to_string(),
                [one] => format!("{} {one} card", indefinite_article(one)),
                [first, rest @ ..] => format!(
                    "{} {first} or {} card", indefinite_article(first), rest.join(" or ")),
            };
            return Some(format!(
                "Reveal {what} from your hand? If you don't, {name} enters tapped."));
        }
    }
    match &pc.kind {
        // "Target X" buttons are otherwise context-free — name the source whose
        // ability is asking (the stack entry's source permanent).
        ChoiceKind::ChooseTargets { source } => {
            let who = state.stack.iter().find(|e| e.id == *source)
                .and_then(|e| name_of(e.source));
            Some(match who {
                Some(n) => format!("Choose a target for {n}"),
                None => "Choose a target".to_string(),
            })
        }
        ChoiceKind::PickPlayer { .. } => Some("Choose a player".to_string()),
        ChoiceKind::ChooseTriggerMode { source, .. } => {
            // What is resolving has left the stack.
            let entry = state.find_stack_entry(*source)
                .or(state.pending_resolution.as_ref().map(|p| &p.entry).filter(|e| e.id == *source));
            let who = entry.and_then(|e| name_of(e.source));
            Some(who.map_or_else(|| "Choose one".to_string(), |n| format!("Choose one for {n}")))
        }
        ChoiceKind::NextTrigger { .. } => Some(
            "Choose which ability goes on the stack next. The last one on resolves first.".to_string()),
        ChoiceKind::ChooseColor => Some("Choose a color".to_string()),
        ChoiceKind::Exert { attacker } => Some(format!(
            "Exert {}? It won't untap during your next untap step.",
            name_of(*attacker).unwrap_or_else(|| "this creature".to_string()))),
        // A mana payment asked mid-resolution: its payer may tap for mana
        // first (A1.5cd), and "Pay" appears once the pool covers the cost.
        ChoiceKind::PayOrDecline { cost, .. } if !cost.is_empty() => Some(format!(
            "Pay {cost}? Tap your mana sources first; \"Pay\" appears when the mana is floating.")),
        ChoiceKind::OptionalCost { cost: crate::actions::OptionalPaymentKind::Mana(cost) }
            if !cost.is_empty() => Some(format!(
                "Pay {cost}? Tap your mana sources first; \"Pay\" appears when the mana is floating.")),
        ChoiceKind::CastWithoutPaying { object } => Some(match name_of(*object) {
            Some(n) => format!("Cast {n} without paying its mana cost?"),
            None => "Cast it without paying its mana cost?".to_string(),
        }),
        // A cast at normal costs during a resolution (Chandra): the player
        // may tap for it while the prompt is open (A1.5cd).
        ChoiceKind::CastDuringResolution { object } => Some(match name_of(*object) {
            Some(n) => format!(
                "Cast {n}? Tap your mana sources first; a cast appears when you can pay for it."),
            None => "Cast it? Tap your mana sources first.".to_string(),
        }),
        // Scry / surveil / fateseal — name the effect so the ordering buttons
        // ("Top: … | Bottom: …") read in context.
        ChoiceKind::OrderCards { cards, allowed } => {
            use crate::actions::CardDestination;
            let verb = if allowed.contains(&CardDestination::Graveyard) {
                "Surveil"
            } else if allowed.contains(&CardDestination::BottomOfLibrary) {
                "Scry"
            } else {
                "Order"
            };
            Some(format!("{verb} {} — choose where each card goes", cards.len()))
        }
        ChoiceKind::PickCards { candidates, min, max } => {
            if let Some(crate::actions::ChoiceFollowUp::SacrificeSequential { remaining, .. }) =
                state.pending_choice_follow_up.as_ref()
            {
                return Some(format!(
                    "Choose a permanent to sacrifice ({remaining} remaining)"
                ));
            }
            Some(pick_prompt(state, candidates, *min, *max))
        }
        ChoiceKind::YesNo { .. }
            if matches!(
                state.pending_choice_follow_up,
                Some(crate::actions::ChoiceFollowUp::MayBranch { .. })
            ) =>
        {
            let who = state
                .pending_resolution
                .as_ref()
                .and_then(|pr| state.object_or_lki(pr.entry.source))
                .and_then(|o| registry.interner().resolve(o.characteristics.name))
                .filter(|s| !s.is_empty());
            Some(match who {
                Some(n) => format!("Use optional effect of {n}?"),
                None => "Use optional effect?".to_string(),
            })
        }
        // Other choices have self-explanatory buttons (Yes/No, order, optional cost).
        _ => None,
    }
}

/// One object as it looks now, whoever may see it: the caller decides what to
/// show. A card exiled face down stays blank.
pub fn object_view(state: &GameState, registry: &CardRegistry, id: ObjectId) -> CardView {
    card_view(state, registry, id)
}

fn card_view(state: &GameState, registry: &CardRegistry, id: ObjectId) -> CardView {
    // The source of an ability may have left the battlefield before it resolves
    // (CR 113.7a): it looks as it last did there, unless it was face down.
    let Some(o) = state.objects.get(id).or_else(|| state.lki(id).filter(|o| !o.status.face_down)) else {
        return CardView {
            id, name: String::new(), mana_cost: None, mana_value: 0,
            type_line: String::new(), is_land: false, playable: false, activatable: false,
            keywords: Vec::new(), power: None, toughness: None, tapped: false,
            face_down: false,
        };
    };
    // CR 406.3 — a card exiled face down is hidden from everyone, whatever
    // state this view was built from.
    if o.zone.is_exile() && o.status.face_down {
        return CardView {
            id, name: String::new(), mana_cost: None, mana_value: 0,
            type_line: String::new(), is_land: false, playable: false, activatable: false,
            keywords: Vec::new(), power: None, toughness: None, tapped: false,
            face_down: true,
        };
    }
    // A permanent is shown as what it is now (CR 613): an animated land or a
    // crewed Vehicle is a creature with a power and toughness, and a creature
    // an effect has made something else is not. Anywhere else, and for a
    // source that has left, the card's own characteristics are what there is.
    let now = (o.zone.is_battlefield() && state.objects.get(id).is_some())
        .then(|| state.characteristics_view(id))
        .flatten();
    let c: &crate::objects::Characteristics = match &now {
        Some(view) => view,
        None => &o.characteristics,
    };
    let mut name = registry.interner().resolve(c.name)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let mana_cost = c.mana_cost.as_ref().map(|mc| mc.to_string());
    let mana_value = c.mana_value();
    let mut type_line = crate::catalog::card_type_line(c, registry);
    // A commodity token is minted with its name and type (A1.5es); this
    // covers an object that carries only the mark.
    if let Some(kind) = o.commodity {
        if name.is_empty() { name = kind.display_name().to_string(); }
        if !type_line.contains('—') {
            type_line = format!("{type_line} — {}", kind.display_name());
        }
    }
    let is_land = c.types.is_land();
    let (power, toughness) = if c.types.is_creature() {
        (state.computed_power(id), state.computed_toughness(id))
    } else {
        (None, None)
    };
    let tapped = o.is_tapped();
    let mut keywords: Vec<String> = c.keywords.iter()
        .map(crate::glossary::keyword_key).collect();
    keywords.sort_unstable();
    keywords.dedup();
    CardView {
        id, name, mana_cost, mana_value, type_line, is_land,
        playable: false, activatable: false, keywords, power, toughness, tapped,
        face_down: false,
    }
}

/// Project `state` (from `perspective`'s view) plus its `legal` actions into a
/// [`ViewState`]. See module docs for the hidden-information contract.
pub fn view_state(
    state: &GameState,
    registry: &CardRegistry,
    perspective: PlayerId,
    legal: &[Action],
) -> ViewState {
    let cards_in = |zone: Zone| -> Vec<CardView> {
        let ids: Vec<ObjectId> = state.objects.objects_in_zone(zone).map(|o| o.id).collect();
        ids.into_iter().map(|id| card_view(state, registry, id)).collect()
    };
    // Exile is a single shared zone — a player's exiled cards are those they own.
    let exile_of = |p: PlayerId| -> Vec<CardView> {
        let ids: Vec<ObjectId> = state.objects.objects_in_zone(Zone::Exile)
            .filter(|o| o.owner == p).map(|o| o.id).collect();
        ids.into_iter().map(|id| card_view(state, registry, id)).collect()
    };

    // Which of the perspective player's hand cards are playable this turn (cast
    // or play if they tap out). Computed once; only that player's hand is shown.
    let playable: crate::collections::HashSet<ObjectId> =
        crate::legal_actions::playable_cards(state, perspective, registry)
            .into_iter().collect();

    // Permanents the perspective player could ACTIVATE this turn if they tapped
    // out (potential, mana-floated) — sources of activate actions in the
    // mana-floated enumeration. Lets the UI offer auto-tap activation (Codie).
    let activatable: crate::collections::HashSet<ObjectId> =
        crate::legal_actions::usable_sources(state, perspective, registry);

    let usable = |c: &mut CardView| {
        c.playable = playable.contains(&c.id);
        c.activatable = activatable.contains(&c.id);
    };

    let players = (0..state.num_players()).map(|p| {
        PlayerView {
            id: p,
            life: state.player(p).life,
            hand_count: state.objects.objects_in_zone(Zone::Hand(p)).count(),
            library_count: state.objects.objects_in_zone(Zone::Library(p)).count(),
            graveyard_count: state.objects.objects_in_zone(Zone::Graveyard(p)).count(),
            exile_count: state.objects.objects_in_zone(Zone::Exile)
                .filter(|o| o.owner == p).count(),
            mana_pool: state.player(p).mana_pool.total(),
            energy: state.player(p).energy,
            poison: state.player(p).poison_counters,
            hand: if p == perspective {
                let mut h = cards_in(Zone::Hand(p));
                for c in &mut h { usable(c); }
                h
            } else {
                Vec::new()
            },
            battlefield: {
                let ids: Vec<ObjectId> = state.objects.objects_in_zone(Zone::Battlefield)
                    .filter(|o| o.controller == p).map(|o| o.id).collect();
                ids.into_iter().map(|id| {
                    let mut c = card_view(state, registry, id);
                    if p == perspective { c.activatable = activatable.contains(&id); }
                    c
                }).collect()
            },
            graveyard: {
                let mut g = cards_in(Zone::Graveyard(p));
                if p == perspective { for c in &mut g { usable(c); } }
                g
            },
            exile: {
                let mut ex = exile_of(p);
                // Impulse-exiled cards you "may play" surface as castable, so the
                // UI can highlight + offer them (cast-from-exile). Only your own.
                if p == perspective {
                    for c in &mut ex { c.playable = playable.contains(&c.id); }
                }
                ex
            },
        }
    }).collect();

    let stack = state.stack.iter()
        .filter_map(|e| e.card_id().map(|_| e.id))
        .map(|id| card_view(state, registry, id))
        .collect();

    // Build the visual-picker choice from the raw action slice (its indices
    // match the frontend's) BEFORE projecting `legal` into ActionViews.
    let choice = build_choice_view(state, registry, perspective, legal);
    let prompt = decision_prompt(state, registry, perspective);

    let legal = legal.iter().enumerate()
        .map(|(index, a)| ActionView {
            index,
            label: render_action(a, state, registry),
            source: action_source(a),
            targets: action_targets(a),
            mana: crate::legal_actions::is_mana_activation(state, a, registry),
        })
        .collect();

    let game_over = match state.result {
        Some(GameResult::Win(p)) => Some(format!("Win(P{p})")),
        Some(GameResult::Draw) => Some("Draw".to_string()),
        Some(GameResult::Eliminated(p)) => Some(format!("Eliminated(P{p})")),
        None => None,
    };

    ViewState {
        turn: state.turn.turn_number,
        phase: format!("{:?}/{:?}", state.turn.phase, state.turn.step),
        active_player: state.active_player(),
        priority_player: state.priority_player(),
        perspective,
        players,
        stack,
        legal,
        choice,
        prompt,
        game_over,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{ChoiceContext, ChoiceKind, ChoiceResponse};
    use crate::objects::{Characteristics, GameObject};

    /// A permanent is shown as what it is now. A crewed Vehicle is printed
    /// an artifact and reached the browser with no power or toughness and
    /// no "Creature" in its type line; an animated land is still a land,
    /// and a creature too (roadmap A1.5hi).
    #[test]
    fn a_permanent_is_shown_as_what_it_is_now() {
        use crate::layers::{ContinuousEffect, Duration};
        use crate::types::{PtValue, TypeLine};
        let reg = CardRegistry::new();
        let mut s = GameState::new(2, 0);
        let put = |s: &mut GameState, types: u16| {
            let id = s.allocate_object_id();
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 1, Characteristics {
                types: types.into(),
                power: Some(PtValue::Fixed(4)),
                toughness: Some(PtValue::Fixed(4)),
                ..Default::default()
            });
            o.controller = 0;
            s.objects.insert(o);
            id
        };
        let vehicle = put(&mut s, TypeLine::ARTIFACT);
        let land = put(&mut s, TypeLine::LAND);
        let before = card_view(&s, &reg, vehicle);
        assert_eq!((before.power, before.toughness), (None, None), "nobody has crewed it");
        assert!(!before.type_line.contains("Creature"), "{}", before.type_line);

        for id in [vehicle, land] {
            s.add_continuous_effect(ContinuousEffect::add_type(id, id, TypeLine::CREATURE.into(), Duration::EndOfTurn));
        }
        let crewed = card_view(&s, &reg, vehicle);
        assert_eq!((crewed.power, crewed.toughness), (Some(4), Some(4)));
        assert!(crewed.type_line.contains("Creature"), "{}", crewed.type_line);
        let animated = card_view(&s, &reg, land);
        assert!(animated.is_land, "an animated land is still a land");
        assert_eq!((animated.power, animated.toughness), (Some(4), Some(4)));
    }

    /// What a pending choice shows the player answering it, and nobody
    /// else: a scry's cards, a dig's whole look, the cards a search may
    /// find, an explored card (roadmap A1.5gu).
    #[test]
    fn a_pending_choice_shows_its_cards_to_the_player_answering_it() {
        use crate::actions::{CardDestination, ChoiceFollowUp};
        use crate::objects::NULL_OBJECT_ID;
        let ctx = || ChoiceContext::ResolvingStack(NULL_OBJECT_ID);
        let board = || {
            let mut s = GameState::new(2, 0);
            let lib = seed_library(&mut s, 5);
            let hand = s.allocate_object_id();
            s.objects.insert(GameObject::new(hand, 0, Zone::Hand(0), 1, Characteristics::default()));
            (s, lib, hand)
        };

        let (s, _, _) = board();
        assert!(shown_by_pending_choice(&s, 0).is_empty(), "nothing is asked");

        // A scry of two.
        let (mut s, lib, _) = board();
        s.push_pending_choice(0, ctx(), ChoiceKind::OrderCards {
            cards: vec![lib[1], lib[0]],
            allowed: vec![CardDestination::TopOfLibrary, CardDestination::BottomOfLibrary],
        });
        assert_eq!(shown_by_pending_choice(&s, 0), vec![lib[0], lib[1]]);
        assert!(shown_by_pending_choice(&s, 1).is_empty(), "the other player is shown nothing");

        // A look at the top three, of which one may be taken: all three.
        let (mut s, lib, _) = board();
        s.push_pending_choice(0, ctx(), ChoiceKind::PickCards { candidates: vec![lib[2]], min: 0, max: 1 });
        s.pending_choice_follow_up = Some(ChoiceFollowUp::DigTopFinish {
            player: 0,
            looked_at: vec![lib[0], lib[1], lib[2]],
            dest: crate::effects::DigDest::Hand,
            rest: crate::effects::DigRest::BottomRandom,
        });
        assert_eq!(shown_by_pending_choice(&s, 0), vec![lib[0], lib[1], lib[2]]);

        // A search with one card to find: that card, and the library is
        // one the answer shuffles.
        let (mut s, lib, _) = board();
        assert_eq!(library_shuffled_by_pending_choice(&s), None, "nothing is asked");
        s.push_pending_choice(0, ctx(), ChoiceKind::PickCards { candidates: vec![lib[3]], min: 0, max: 1 });
        assert_eq!(library_shuffled_by_pending_choice(&s), None, "a pick that shuffles nothing");
        s.pending_choice_follow_up = Some(ChoiceFollowUp::MoveToZone {
            destination: Zone::Hand(0), reveal: false, shuffle_library_owner: Some(0),
        });
        assert_eq!(shown_by_pending_choice(&s, 0), vec![lib[3]]);
        assert_eq!(library_shuffled_by_pending_choice(&s), Some(0));

        // An explore that turned up a card its player may put into the
        // graveyard: that card.
        let (mut s, lib, _) = board();
        s.push_pending_choice(0, ctx(), ChoiceKind::YesNo { prompt: 0 });
        assert!(shown_by_pending_choice(&s, 0).is_empty(), "a yes or no about no card");
        s.pending_choice_follow_up = Some(ChoiceFollowUp::ExploreMayMill { card: lib[0], player: 0 });
        assert_eq!(shown_by_pending_choice(&s, 0), vec![lib[0]]);
        assert!(shown_by_pending_choice(&s, 1).is_empty());

        // A pick from a hand shows its candidates and no library.
        let (mut s, _, hand) = board();
        s.push_pending_choice(1, ctx(), ChoiceKind::PickCards { candidates: vec![hand], min: 1, max: 1 });
        assert_eq!(shown_by_pending_choice(&s, 1), vec![hand], "the player choosing from a revealed hand");
        assert!(shown_by_pending_choice(&s, 0).is_empty());
    }

    /// A pending `PickCards` over a subset of the library projects into
    /// `ViewState.choice` as a visual search: the matching candidates become
    /// clickable options (each carrying a real legal action index), and the
    /// pool exposes the whole searched zone with candidates listed first.
    fn seed_library(s: &mut GameState, count: usize) -> Vec<ObjectId> {
        let mut ids = Vec::new();
        for _ in 0..count {
            let id = s.allocate_object_id();
            s.objects.insert(GameObject::new(
                id, 0, Zone::Library(0), 1, Characteristics::default()));
            ids.push(id);
        }
        s.player_mut(0).library_top_to_bottom = ids.clone();
        ids
    }

    /// A1.5cd: a mana payment asked mid-resolution names its cost and says
    /// the payer may tap for it; a life payment keeps its bare buttons.
    #[test]
    fn a_mana_payment_prompt_names_the_cost_and_the_taps() {
        use crate::actions::{DeclineConsequence, OptionalPaymentKind};
        let registry = CardRegistry::new();
        let cost = crate::mana::ManaCost::parse("{2}").unwrap();
        for kind in [
            ChoiceKind::PayOrDecline {
                cost: cost.clone(), on_decline: DeclineConsequence::SkipEffect },
            ChoiceKind::OptionalCost { cost: OptionalPaymentKind::Mana(cost.clone()) },
        ] {
            let mut s = GameState::new(2, 0);
            s.push_pending_choice(
                1, ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID), kind);
            let legal = crate::legal_actions::legal_actions(&s, &registry);
            let prompt = view_state(&s, &registry, 1, &legal).prompt.expect("a prompt");
            assert!(prompt.starts_with("Pay {2}?") && prompt.contains("Tap your mana sources"),
                "{prompt}");
            assert_eq!(view_state(&s, &registry, 0, &[]).prompt, None, "not the other seat's");
        }
        let mut s = GameState::new(2, 0);
        s.push_pending_choice(
            1, ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID),
            ChoiceKind::OptionalCost { cost: OptionalPaymentKind::Life(2) });
        let legal = crate::legal_actions::legal_actions(&s, &registry);
        assert_eq!(view_state(&s, &registry, 1, &legal).prompt, None);
    }

    /// A cast offered during a resolution names its card and the taps.
    #[test]
    fn a_resolution_cast_prompt_names_the_card() {
        let mut registry = CardRegistry::new();
        let name = registry.interner_mut().intern("Test Bolt");
        let mut s = GameState::new(2, 0);
        let id = s.allocate_object_id();
        s.objects.insert(GameObject::new(id, 1, Zone::Exile, 1,
            Characteristics { name, ..Default::default() }));
        s.pending_choice_follow_up = Some(crate::actions::ChoiceFollowUp::IfNotCast {
            otherwise: crate::effects::Effect::Sequence(Vec::new()) });
        s.push_pending_choice(
            1, ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID),
            ChoiceKind::CastDuringResolution { object: id });
        let legal = crate::legal_actions::legal_actions(&s, &registry);
        let view = view_state(&s, &registry, 1, &legal);
        let prompt = view.prompt.expect("a prompt");
        assert!(prompt.starts_with("Cast Test Bolt?") && prompt.contains("Tap your mana sources"),
            "{prompt}");
        assert_eq!(view.legal[0].label, "Don't cast it");
    }

    #[test]
    fn pick_cards_surfaces_as_visual_search_choice() {
        let mut s = GameState::new(2, 0);
        let lib = seed_library(&mut s, 5);
        // Search finds the first two of the five library cards.
        let candidates = vec![lib[0], lib[1]];
        s.pending_choice_follow_up = Some(crate::actions::ChoiceFollowUp::MoveToZone {
            destination: Zone::Hand(0), reveal: false, shuffle_library_owner: Some(0),
        });
        s.push_pending_choice(
            0, ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID),
            ChoiceKind::PickCards { candidates: candidates.clone(), min: 0, max: 1 });

        let registry = CardRegistry::new();
        let legal = crate::legal_actions::legal_actions(&s, &registry);
        let view = view_state(&s, &registry, 0, &legal);

        let ch = view.choice.expect("pending PickCards should surface as a choice");
        // One option per candidate, each pointing at a real legal action that
        // picks exactly that id.
        assert_eq!(ch.options.len(), candidates.len());
        for opt in &ch.options {
            assert!(candidates.contains(&opt.card.id));
            match &legal[opt.action] {
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked }, ..
                } => assert_eq!(picked, &vec![opt.card.id]),
                other => panic!("option action is not a single-card pick: {other:?}"),
            }
        }
        // min == 0 → "pick nothing" is offered and is itself a legal action.
        let decline = ch.decline.expect("min 0 should offer a decline");
        assert!(matches!(&legal[decline],
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::PickCards { picked }, .. } if picked.is_empty()));
        // Pool = the whole library, candidates first.
        assert_eq!(ch.pool.len(), lib.len());
        assert_eq!(ch.pool[0].id, lib[0]);
        assert_eq!(ch.pool[1].id, lib[1]);
    }

    #[test]
    fn battlefield_picks_do_not_open_the_search_modal() {
        // Sacrifice / destroy / enlist etc. are PickCards too, but they're
        // chosen on the board — a full-screen card grid would hijack that UI.
        let mut s = GameState::new(2, 0);
        let id = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            id, 0, Zone::Battlefield, 1, Characteristics::default()));
        s.push_pending_choice(
            0, ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID),
            ChoiceKind::PickCards { candidates: vec![id], min: 1, max: 1 });
        let registry = CardRegistry::new();
        let legal = crate::legal_actions::legal_actions(&s, &registry);
        assert!(view_state(&s, &registry, 0, &legal).choice.is_none());
    }

    #[test]
    fn dig_top_n_reveals_only_the_cards_looked_at() {
        // "Look at the top N" lets you see only those N — the picker must NOT
        // expand its pool to the rest of the library (information leak).
        use crate::actions::ChoiceFollowUp;
        use crate::effects::DigRest;
        let mut s = GameState::new(2, 0);
        let lib = seed_library(&mut s, 6);
        let looked = vec![lib[0], lib[1]];
        s.pending_choice_follow_up = Some(ChoiceFollowUp::DigTopFinish {
            player: 0,
            looked_at: looked.clone(),
            dest: crate::effects::DigDest::Hand,
            rest: DigRest::BottomRandom,
        });
        s.push_pending_choice(
            0, ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID),
            ChoiceKind::PickCards { candidates: looked.clone(), min: 0, max: 1 });
        let registry = CardRegistry::new();
        let legal = crate::legal_actions::legal_actions(&s, &registry);
        let ch = view_state(&s, &registry, 0, &legal).choice.expect("dig picker");
        assert_eq!(ch.pool.len(), looked.len(), "dig pool must not leak the library");
    }

    /// "Look at the top two cards of target opponent's library, then exile one
    /// of them" shows those two, from the top, and no other card of that library.
    #[test]
    fn a_look_at_the_top_of_a_library_shows_only_those_cards() {
        use crate::effects::{Effect, PickAction};
        use crate::targets::ObjectFilter;
        let mut s = GameState::new(2, 0);
        let mut lib = seed_library(&mut s, 6);
        lib.reverse();
        s.player_mut(0).library_top_to_bottom = lib.clone();
        s.currently_resolving = Some(crate::objects::NULL_OBJECT_ID);
        Effect::ChooseNFromZone {
            chooser: 1, zone: Zone::Library(0),
            filter: ObjectFilter {
                custom: Some(|o, s| s.player(o.owner).library_top_to_bottom.iter().take(2).any(|id| *id == o.id)),
                ..ObjectFilter::default()
            },
            min: 1, max: 1, action: PickAction::Exile,
        }.execute(&mut s);
        let registry = CardRegistry::new();
        let legal = crate::legal_actions::legal_actions(&s, &registry);
        assert!(view_state(&s, &registry, 0, &legal).choice.is_none(), "the library's owner isn't shown them");
        let ch = view_state(&s, &registry, 1, &legal).choice.expect("a picker");
        assert_eq!(ch.pool.iter().map(|c| c.id).collect::<Vec<_>>(), lib[..2]);
        assert_eq!((ch.prompt.as_str(), ch.decline), ("Choose a card to exile", None));
        assert_eq!(shown_by_pending_choice(&s, 1).len(), 2);
    }

    #[test]
    fn exiled_cards_show_under_their_owner() {
        // Exile is one shared zone; each player's view shows the cards THEY own
        // (so impulse-exiled cards you may play surface on your side).
        let mut s = GameState::new(2, 0);
        let mine = s.allocate_object_id();
        let theirs = s.allocate_object_id();
        s.objects.insert(GameObject::new(mine, 0, Zone::Exile, 1, Characteristics::default()));
        s.objects.insert(GameObject::new(theirs, 1, Zone::Exile, 1, Characteristics::default()));
        let reg = CardRegistry::new();
        let legal = crate::legal_actions::legal_actions(&s, &reg);
        let view = view_state(&s, &reg, 0, &legal);
        let p0: Vec<_> = view.players[0].exile.iter().map(|c| c.id).collect();
        let p1: Vec<_> = view.players[1].exile.iter().map(|c| c.id).collect();
        assert!(p0.contains(&mine) && !p0.contains(&theirs), "you see your own exile");
        assert!(p1.contains(&theirs) && !p1.contains(&mine), "owner-filtered");
        assert_eq!(view.players[0].exile_count, 1);
    }

    #[test]
    fn pending_choices_surface_a_decision_prompt() {
        // A non-picker pending decision surfaces a one-line prompt above the
        // action buttons (so e.g. "Target X" buttons aren't context-free).
        use crate::actions::{ChoiceContext, ChoiceKind};
        let reg = CardRegistry::new();

        let mut s = GameState::new(2, 0);
        s.push_pending_choice(0, ChoiceContext::Sba, ChoiceKind::ChooseColor);
        let legal = crate::legal_actions::legal_actions(&s, &reg);
        assert_eq!(view_state(&s, &reg, 0, &legal).prompt.as_deref(), Some("Choose a color"));

        let mut s = GameState::new(2, 0);
        s.push_pending_choice(0, ChoiceContext::Sba,
            ChoiceKind::PickPlayer { candidates: vec![0, 1] });
        let legal = crate::legal_actions::legal_actions(&s, &reg);
        assert_eq!(view_state(&s, &reg, 0, &legal).prompt.as_deref(), Some("Choose a player"));

        // The other seat sees no prompt (not their decision).
        assert_eq!(view_state(&s, &reg, 1, &legal).prompt, None);
    }

    #[test]
    fn cleanup_discard_surfaces_a_discard_prompt() {
        // The cleanup discard is a special action (no pending_choice); it still
        // needs a prompt so the "Choose <card>" buttons read as a discard.
        use crate::objects::{GameObject, Characteristics};
        use crate::priority::SpecialAction;
        let reg = CardRegistry::new();
        let mut s = GameState::new(2, 0);
        let max = s.effective_max_hand_size(0) as usize;
        for _ in 0..max + 2 {
            let id = s.allocate_object_id();
            s.objects.insert(GameObject::new(
                id, 0, Zone::Hand(0), 0, Characteristics::default()));
        }
        s.priority.begin_special_action(SpecialAction::DiscardToHandSize, 0);
        let legal = crate::legal_actions::legal_actions(&s, &reg);
        let view = view_state(&s, &reg, 0, &legal);
        assert_eq!(view.prompt.as_deref(),
            Some("Discard 2 cards — you're over the 7-card limit"));
        // Every discard action exposes the picked hand card as a target, so the
        // UI can map a hand card to its choice (click-to-discard) rather than a
        // "Choose <card>" button. Each has exactly one object target, no source.
        let hand: crate::collections::HashSet<_> =
            s.objects.ids_in_zone_sorted(Zone::Hand(0)).into_iter().collect();
        assert!(!view.legal.is_empty());
        for a in &view.legal {
            assert!(a.source.is_none(), "a discard pick has no source");
            assert_eq!(a.targets.len(), 1, "one picked object per discard action");
            assert!(hand.contains(&a.targets[0].object.unwrap()),
                "the picked object is a hand card");
        }
        // The non-discarding seat sees no prompt.
        assert_eq!(view_state(&s, &reg, 1, &legal).prompt, None);
    }

    /// An ability whose source was sacrificed to it still says what it is of.
    #[test]
    fn a_departed_source_looks_as_it_last_did() {
        let mut reg = CardRegistry::new();
        let mut s = GameState::new(2, 0);
        let chars = Characteristics { name: reg.interner_mut().intern("Evolving Wilds"), ..Default::default() };
        let mut gone = GameObject::new(s.allocate_object_id(), 0, Zone::Battlefield, 0, chars);
        let id = gone.id;
        s.store_lki(gone.clone());
        assert_eq!(object_view(&s, &reg, id).name, "Evolving Wilds");
        // Face down, nobody was told what it was.
        gone.status.face_down = true;
        s.store_lki(gone);
        assert_eq!(object_view(&s, &reg, id).name, "");
    }

    #[test]
    fn commodity_token_renders_its_kind_name() {
        // An object with only the mark still shows "Treasure" /
        // "Artifact — Treasure", not blank; so does a minted token, which
        // has the name and the type itself (A1.5es).
        let mut s = GameState::new(2, 0);
        crate::effects::Effect::CreateCommodityToken {
            controller: 0, kind: crate::effects::CommodityToken::Clue, count: 1,
        }.execute(&mut s);
        let id = s.allocate_object_id();
        let mut chars = Characteristics::default();
        chars.types = crate::types::TypeLine::ARTIFACT.into();
        let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, chars);
        o.is_token = true;
        o.commodity = Some(crate::effects::CommodityToken::Treasure);
        s.objects.insert(o);
        let reg = CardRegistry::new();
        let legal = crate::legal_actions::legal_actions(&s, &reg);
        let view = view_state(&s, &reg, 0, &legal);
        let cv = view.players[0].battlefield.iter().find(|c| c.id == id)
            .expect("token on the battlefield");
        assert_eq!(cv.name, "Treasure");
        assert!(cv.type_line.contains("Treasure"), "type line: {}", cv.type_line);
        let clue = view.players[0].battlefield.iter().find(|c| c.id != id)
            .expect("the minted token");
        assert_eq!(clue.name, "Clue");
        assert_eq!(clue.type_line.matches("Clue").count(), 1, "type line: {}", clue.type_line);
    }

    #[test]
    fn choice_is_hidden_from_the_other_seat() {
        let mut s = GameState::new(2, 0);
        let lib = seed_library(&mut s, 3);
        s.push_pending_choice(
            0, ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID),
            ChoiceKind::PickCards { candidates: vec![lib[0]], min: 1, max: 1 });
        let registry = CardRegistry::new();
        let legal = crate::legal_actions::legal_actions(&s, &registry);
        // Opponent's perspective: not their decision, so no picker.
        assert!(view_state(&s, &registry, 1, &legal).choice.is_none());
    }
}
