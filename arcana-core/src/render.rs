// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Human-readable [`GameState`] rendering — a compact text view of the board,
//! for self-play debugging, the CLI replay tool, and (later) human play /
//! multiplayer UIs. Read-only; reads card names from the registry's interner
//! and P/T from the layer-computed characteristics.

use std::fmt::Write as _;

use crate::actions::{Action, ChoiceAction, ChoiceResponse};
use crate::objects::ObjectId;
use crate::registry::CardRegistry;
use crate::state::GameState;
use crate::targets::{ObjectOrPlayer, TargetChoice, TargetSelection};
use crate::types::PlayerId;
use crate::zones::Zone;

fn card_name(state: &GameState, registry: &CardRegistry, id: crate::objects::ObjectId) -> String {
    let Some(obj) = state.objects.get(id) else { return "?".into() };
    registry.interner().resolve(obj.characteristics.name)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "<hidden>".into())
}

/// A human-readable counter label ("+1/+1", "-1/-1", "loyalty", "verse", …).
fn counter_label(kind: &crate::types::CounterKind, registry: &CardRegistry) -> String {
    use crate::types::CounterKind::*;
    match kind {
        PlusOnePlusOne => "+1/+1".into(),
        MinusOneMinusOne => "-1/-1".into(),
        Named(sym) => registry.interner().resolve(*sym).unwrap_or("").to_string(),
        other => format!("{other:?}").to_lowercase(),
    }
}

/// A one-line, player-perspective description of a notable resolved game event,
/// for the play log ("You gain 3 life", "Bolt deals 3 to Grizzly Bears",
/// "Grizzly Bears dies"). `None` for structural/noisy events (phases, taps,
/// spell-cast — casts are already logged as actions). `perspective` decides
/// "You" vs "Opponent".
pub fn describe_event(
    event: &crate::events::GameEvent,
    state: &GameState,
    registry: &CardRegistry,
    perspective: PlayerId,
) -> Option<String> {
    use crate::events::{DamageTarget, GameEvent::*};
    let who = |p: PlayerId| if p == perspective { "You" } else { "Opponent" };
    // subject + correctly-conjugated verb ("You gain" / "Opponent gains")
    let act = |p: PlayerId, base: &str| {
        if p == perspective { format!("You {base}") } else { format!("Opponent {base}s") }
    };
    // LTB events (discard / mill / dies) carry the PRE-move id, which is re-ided
    // on the zone change (CR 400.7) — so fall back to a generic noun rather than
    // the "?" / "<hidden>" placeholders.
    // A card exiled face down is named to nobody (CR 406.3).
    let name = |id: ObjectId| {
        let face_down_in_exile = state.objects.get(id)
            .is_some_and(|o| o.zone.is_exile() && o.status.face_down);
        let n = card_name(state, registry, id);
        if face_down_in_exile || n == "?" || n == "<hidden>" { "a card".to_string() } else { n }
    };
    Some(match event {
        LifeGained { player, amount } => format!("{} {amount} life", act(*player, "gain")),
        LifeLost { player, amount } => format!("{} {amount} life", act(*player, "lose")),
        DamageDealt { source, target, amount, .. } => {
            let tgt = match target {
                DamageTarget::Object(id) => name(*id),
                DamageTarget::Player(p) => who(*p).to_string(),
            };
            format!("{} deals {amount} to {tgt}", name(*source))
        }
        DrawCard { player, .. } => act(*player, "draw") + " a card",
        Exerted { object_id, player } => format!("{} {}", act(*player, "exert"), name(*object_id)),
        Discarded { player, object_id } => format!("{} {}", act(*player, "discard"), name(*object_id)),
        Milled { player, object_id } => format!("{} {}", act(*player, "mill"), name(*object_id)),
        // The name everyone could see as it triggered, not the one the
        // source has now.
        TriggerRemoved { source_name, .. } => {
            let source = source_name.and_then(|n| registry.interner().resolve(n)).filter(|n| !n.is_empty());
            source.map_or("An ability".to_string(), |n| format!("{n}'s ability")) + " has no legal target"
        }
        Dies { object_id } => format!("{} dies", name(*object_id)),
        Sacrifice { player, object_id } => format!("{} {}", act(*player, "sacrifice"), name(*object_id)),
        Exiled { object_id, .. } => format!("{} is exiled", name(*object_id)),
        CounterAdded { object_id, kind, count, .. } => format!(
            "{} gets {count} {} counter{}",
            name(*object_id), counter_label(kind, registry), if *count == 1 { "" } else { "s" }),
        TokenCreated { object_id, controller } => format!("{} {}", act(*controller, "create"), name(*object_id)),
        DieRolled { player, sides, result } => format!("{} a d{sides} → {result}", act(*player, "roll")),
        _ => return None,
    })
}

/// What to call each of the waiting triggered abilities a player may put on
/// the stack next. The engine has no text for a triggered ability, so it is
/// its source's name, which of its abilities it is when two of them wait
/// ("prowess", "ward {2}", or "ability 2" in printed order), and what set it
/// off. No two labels are the same.
fn waiting_trigger_labels(
    state: &GameState, registry: &CardRegistry, options: &[crate::actions::WaitingTrigger],
) -> Vec<String> {
    let who = state.pending_choice.as_ref().map_or(0, |pc| pc.choosing_player);
    let named = |id: ObjectId| state.object_or_lki(id).filter(|o| !o.status.face_down)
        .and_then(|o| registry.interner().resolve(o.characteristics.name)).filter(|n| !n.is_empty());
    let mut labels: Vec<String> = options.iter().map(|o| {
        let mut s = named(o.source).unwrap_or("An ability").to_string();
        if options.iter().any(|p| p.source == o.source && p.trigger_id != o.trigger_id) {
            let printed = state.object_or_lki(o.source).and_then(|x| registry.get(x.card_id))
                .and_then(|def| def.triggered_abilities.iter().position(|a| a.id == o.trigger_id));
            if let Some(n) = printed {
                let _ = write!(s, ", ability {}", n + 1);
            } else if o.trigger_id == crate::engine::PROWESS_TRIGGER_ID {
                s += ", prowess";
            } else if let Some(cost) = crate::engine::ward_cost(state, o.source, o.trigger_id) {
                let _ = write!(s, ", ward {cost}");
            }
        }
        if let Some(why) = state.pending_trigger_queue.get(o.at[0]).and_then(|t| what_happened(&t.trigger_event, &named, who)) {
            let _ = write!(s, ": {why}");
        }
        if o.at.len() > 1 { let _ = write!(s, " ({} waiting)", o.at.len()); }
        s
    }).collect();
    // Two permanents that share a name and saw the same thing: say how they
    // differ, and number them if that does not tell them apart either.
    let shared = |labels: &[String]| labels.iter().map(|l| labels.iter().filter(|m| *m == l).count() > 1).collect::<Vec<_>>();
    for (i, twice) in shared(&labels).into_iter().enumerate() {
        let Some(o) = state.objects.get(options[i].source).filter(|o| twice && o.zone == Zone::Battlefield) else { continue };
        let mut now = render_object_brief(state, registry, o.id);
        if o.is_tapped() { now += ", tapped"; }
        if o.status.summoning_sick && state.is_creature_now(o.id) { now += ", summoning sick"; }
        labels[i] = labels[i].replacen(named(o.id).unwrap_or(""), &now, 1);
    }
    let twice = shared(&labels);
    let before = labels.clone();
    for i in (0..labels.len()).filter(|&i| twice[i]) {
        let nth = before[..i].iter().filter(|l| **l == before[i]).count() + 1;
        let _ = write!(labels[i], ", #{nth}");
    }
    labels
}

/// The event that set off a waiting ability, in a few words. `None` for one
/// that says nothing a player would look for. Cards are called what they were
/// called when it happened.
fn what_happened<'a>(
    event: &crate::events::GameEvent, named: &dyn Fn(ObjectId) -> Option<&'a str>, who: PlayerId,
) -> Option<String> {
    use crate::events::{DamageTarget, GameEvent::*};
    let card = |id: &ObjectId| named(*id).unwrap_or("a card");
    let player = |p: &PlayerId| if *p == who { "you" } else { "the opponent" };
    Some(match event {
        ZoneChange { object_id, from: Zone::Battlefield, to: Zone::Graveyard(_), .. } | Dies { object_id } =>
            format!("{} died", card(object_id)),
        ZoneChange { object_id, from: Zone::Battlefield, .. } | LeavesBattlefield { object_id, .. } =>
            format!("{} left", card(object_id)),
        ZoneChange { new_id, to: Zone::Battlefield, .. } => format!("{} entered", card(new_id)),
        EntersBattlefield { object_id, .. } | TokenCreated { object_id, .. } => format!("{} entered", card(object_id)),
        SpellCast { object_id, .. } => format!("{} was cast", card(object_id)),
        BecomesTarget { target, .. } => format!("{} became a target", card(target)),
        DamageDealt { source, target, amount, .. } => format!("{} dealt {amount} to {}", card(source), match target {
            DamageTarget::Object(id) => card(id),
            DamageTarget::Player(p) => player(p),
        }),
        LifeGained { player: p, amount } => format!("{} gained {amount} life", player(p)),
        LifeLost { player: p, amount } => format!("{} lost {amount} life", player(p)),
        DrawCard { player: p, .. } => format!("{} drew a card", player(p)),
        Discarded { player: p, .. } => format!("{} discarded a card", player(p)),
        Cycled { player: p, .. } => format!("{} cycled a card", player(p)),
        Milled { player: p, .. } => format!("{} milled a card", player(p)),
        Sacrifice { player: p, object_id } => format!("{} sacrificed {}", player(p), card(object_id)),
        CreatureAttacks { attacker, .. } => format!("{} attacked", card(attacker)),
        CreatureBlocks { blocker, attacker } => format!("{} blocked {}", card(blocker), card(attacker)),
        CreatureBlocked { attacker, .. } => format!("{} was blocked", card(attacker)),
        CreatureNotBlocked { attacker } => format!("{} wasn't blocked", card(attacker)),
        Tapped { object_id } => format!("{} was tapped", card(object_id)),
        Untapped { object_id } => format!("{} was untapped", card(object_id)),
        CounterAdded { object_id, .. } => format!("{} got a counter", card(object_id)),
        Scry { player: p, .. } => format!("{} scried", player(p)),
        _ => return None,
    })
}

/// The printed text of `source`'s activated ability `index`, trimmed to a
/// readable length (so an action label is self-describing rather than
/// "[ability N]"). `None` if the source/def/ability isn't found.
fn ability_text(state: &GameState, registry: &CardRegistry,
                source: crate::objects::ObjectId, index: usize) -> Option<String> {
    let obj = state.objects.get(source)?;
    // The same flat index the action carries: printed, intrinsic, granted.
    let text = crate::legal_actions::lookup_activated_ability(obj, registry, state, index)?
        .text.trim();
    if text.is_empty() { return None; }
    const MAX: usize = 64;
    Some(if text.chars().count() > MAX {
        format!("{}…", text.chars().take(MAX - 1).collect::<String>().trim_end())
    } else {
        text.to_string()
    })
}

/// The printed text of an ability on the stack, in full: an activated
/// ability's, from its source (or its card's definition, if the source has
/// left). The engine pushes abilities with no text of their own, and a
/// triggered ability's definition has none, so a trigger gives `None` unless
/// its entry carries one.
pub fn stack_ability_text(state: &GameState, registry: &CardRegistry,
                          entry: &crate::stack::StackEntry) -> Option<String> {
    use crate::stack::StackEntryKind;
    let text = match &entry.kind {
        StackEntryKind::ActivatedAbility { text, .. } | StackEntryKind::TriggeredAbility { text, .. }
            if !text.trim().is_empty() => text.clone(),
        StackEntryKind::ActivatedAbility { card_id, ability_id, .. } => {
            let index = *ability_id as usize;
            match state.objects.get(entry.source) {
                Some(obj) => crate::legal_actions::lookup_activated_ability(obj, registry, state, index)?.text.clone(),
                None => registry.get(*card_id)?.activated_abilities.get(index)?.text.clone(),
            }
        }
        _ => return None,
    };
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}

/// One battlefield permanent: "Name P/T (tapped)" — P/T only for creatures.
fn render_permanent(state: &GameState, registry: &CardRegistry,
                    id: crate::objects::ObjectId) -> String {
    let mut s = card_name(state, registry, id);
    if let Some(obj) = state.objects.get(id) {
        if state.is_creature_now(id) {
            let p = state.computed_power(id).unwrap_or(0);
            let t = state.computed_toughness(id).unwrap_or(0);
            let _ = write!(s, " {p}/{t}");
        }
        if obj.is_tapped() { s.push_str(" (T)"); }
    }
    s
}

/// A compact, multi-line snapshot of `state` from the table's perspective.
pub fn render(state: &GameState, registry: &CardRegistry) -> String {
    let mut out = String::new();
    let active = state.active_player();
    let prio = state.priority_player();
    let _ = writeln!(out,
        "── Turn {} — {:?}/{:?} — active P{active}, priority P{prio} ──",
        state.turn.turn_number, state.turn.phase, state.turn.step);

    for p in 0..state.num_players() {
        let ps = state.player(p);
        let hand = state.objects.objects_in_zone(Zone::Hand(p)).count();
        let lib = state.objects.objects_in_zone(Zone::Library(p)).count();
        let gy = state.objects.objects_in_zone(Zone::Graveyard(p)).count();
        let marker = if p == active { "*" } else { " " };
        let poison = if ps.poison_counters > 0 {
            format!(" poison {}", ps.poison_counters) } else { String::new() };
        let _ = writeln!(out,
            "{marker}P{p}: {} life | hand {hand} | lib {lib} | gy {gy}{poison}",
            ps.life);
    }

    // Battlefield grouped by controller.
    for p in 0..state.num_players() {
        let perms: Vec<String> = state.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.controller == p)
            .map(|o| o.id)
            .collect::<Vec<_>>()
            .into_iter()
            .map(|id| render_permanent(state, registry, id))
            .collect();
        if perms.is_empty() {
            let _ = writeln!(out, "  P{p} board: (empty)");
        } else {
            let _ = writeln!(out, "  P{p} board: {}", perms.join(", "));
        }
    }

    let stack = state.objects.objects_in_zone(Zone::Stack).count()
        + state.stack.len();
    if stack > 0 {
        let names: Vec<String> = state.stack.iter()
            .filter_map(|e| e.card_id().map(|_| e.id))
            .map(|id| card_name(state, registry, id))
            .collect();
        if names.is_empty() {
            let _ = writeln!(out, "  Stack: {stack} entr{}",
                if stack == 1 { "y" } else { "ies" });
        } else {
            let _ = writeln!(out, "  Stack: {}", names.join(", "));
        }
    }
    out
}

/// Like [`render`] but also lists `perspective`'s HAND contents (card names) —
/// what a human player needs to see to choose. Plain [`render`] shows only hand
/// counts (right for a spectator/log, not for the player to move). Hidden info
/// is respected upstream: callers pass a perspective-projected state, so other
/// players' hidden cards are already anonymized.
pub fn render_for(state: &GameState, registry: &CardRegistry, perspective: PlayerId) -> String {
    let mut out = render(state, registry);
    let hand: Vec<String> = state.objects.objects_in_zone(Zone::Hand(perspective))
        .map(|o| o.id)
        .collect::<Vec<_>>()
        .into_iter()
        .map(|id| card_name(state, registry, id))
        .collect();
    let _ = writeln!(out, "  P{perspective} hand: {}",
        if hand.is_empty() { "(empty)".to_string() } else { hand.join(", ") });
    out
}

/// A brief label for one object: "Name P/T" (P/T only for creatures). For
/// interactive combat menus (listing attackers/blockers). Public wrapper over
/// the internal permanent renderer minus the tapped marker.
pub fn render_object_brief(state: &GameState, registry: &CardRegistry,
                           id: crate::objects::ObjectId) -> String {
    let mut s = card_name(state, registry, id);
    if state.is_creature_now(id) {
        let p = state.computed_power(id).unwrap_or(0);
        let t = state.computed_toughness(id).unwrap_or(0);
        let _ = write!(s, " {p}/{t}");
    }
    s
}

/// As [`render_object_brief`], but a commodity token is called by its kind
/// ("Clue token").
pub fn object_label(state: &GameState, registry: &CardRegistry,
                    id: crate::objects::ObjectId) -> String {
    match state.objects.get(id).and_then(|o| o.commodity) {
        Some(kind) => format!("{kind:?} token"),
        None => render_object_brief(state, registry, id),
    }
}

/// An action in words, for a reader who cannot see the menu it came from (the
/// game viewers). As [`render_action`], which the play clients match on, except
/// that combat damage and bottomed cards are spelled out, a nameless token's
/// ability is put under the token's kind, and the modes of a cast are named by
/// number.
pub fn describe_action(action: &Action, state: &GameState, registry: &CardRegistry) -> String {
    let mut s = match action {
        Action::AssignCombatDamage { distributions } => distributions.iter().map(|d| {
            let to: Vec<String> = d.distribution.iter().filter(|(_, n)| *n > 0)
                .map(|(t, n)| format!("{n} to {}", object_label(state, registry, *t))).collect();
            format!("{} deals {}", object_label(state, registry, d.attacker),
                if to.is_empty() { "all to the player".into() } else { to.join(", ") })
        }).collect::<Vec<_>>().join("; "),
        Action::BottomCards(ids) if !ids.is_empty() => format!("Put {} on the bottom",
            ids.iter().map(|id| card_name(state, registry, *id)).collect::<Vec<_>>().join(", ")),
        _ => render_action(action, state, registry),
    };
    if let Action::ActivateAbility { source, .. } = action {
        if let Some(rest) = s.strip_prefix("<hidden>") {
            s = object_label(state, registry, *source) + rest;
        }
    }
    if let Action::CastSpell { modes, .. } = action {
        let picked: Vec<String> = modes.iter()
            .flat_map(|m| m.mode_indices.iter().map(|i| (i + 1).to_string())).collect();
        if !picked.is_empty() { let _ = write!(s, " (mode {})", picked.join(", ")); }
    }
    s
}

fn render_target(t: &TargetChoice, state: &GameState, registry: &CardRegistry) -> String {
    match t {
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) =>
            card_name(state, registry, *id),
        TargetChoice::Player(p) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) =>
            format!("P{p}"),
    }
}

/// " → t1, t2" for a non-empty target list, else "".
fn render_targets(sel: &TargetSelection, state: &GameState, registry: &CardRegistry) -> String {
    if sel.targets.is_empty() { return String::new(); }
    let names: Vec<String> = sel.targets.iter().map(|t| render_target(t, state, registry)).collect();
    format!(" → {}", names.join(", "))
}

fn render_distribution(d: &[(ObjectId, u32)], state: &GameState, registry: &CardRegistry) -> String {
    d.iter()
        .map(|(id, n)| format!("{n}×{}", card_name(state, registry, *id)))
        .collect::<Vec<_>>().join(", ")
}

/// A resolution choice ([`Action::MakeChoice`]) — common variants get friendly
/// text; rarer ones fall back to debug.
fn render_choice_action(c: &ChoiceAction, state: &GameState, registry: &CardRegistry) -> String {
    match c {
        ChoiceAction::ChooseObject(id) => format!("Choose {}", card_name(state, registry, *id)),
        ChoiceAction::ChoosePlayer(p) => format!("Choose P{p}"),
        ChoiceAction::ChooseColor(col) => format!("Choose {col:?}"),
        ChoiceAction::ChooseManaColor(col) => format!("Choose {col:?}"),
        ChoiceAction::ChooseNumber(n) => format!("Choose {n}"),
        ChoiceAction::ChooseYesNo(b) => if *b { "Yes".into() } else { "No".into() },
        ChoiceAction::Distribute(d) => format!("Distribute {}", render_distribution(d, state, registry)),
        other => format!("{other:?}"),
    }
}

/// A reply to a pending resolution choice ([`Action::SubmitResolutionChoice`]).
fn render_choice_response(r: &ChoiceResponse, state: &GameState, registry: &CardRegistry) -> String {
    match r {
        ChoiceResponse::YesNo { answer } => if *answer { "Yes".into() } else { "No".into() },
        ChoiceResponse::PayOrDecline { pay } | ChoiceResponse::OptionalCost { pay } =>
            if *pay { "Pay".into() } else { "Decline".into() },
        // An entering permanent's reveal clause: say what the pick does.
        ChoiceResponse::PickCards { picked } if state.pending_entry_reveal_filter().is_some() =>
            match picked.first() {
                Some(id) => format!("Reveal {}", card_name(state, registry, *id)),
                None => "Don't reveal".into(),
            },
        ChoiceResponse::PickCards { picked } if picked.is_empty() => "Pick nothing".into(),
        ChoiceResponse::PickCards { picked } => format!("Pick {}",
            picked.iter().map(|id| card_name(state, registry, *id)).collect::<Vec<_>>().join(", ")),
        ChoiceResponse::DistributeDamage { distribution }
        | ChoiceResponse::DistributeCounters { distribution } =>
            format!("Distribute {}", render_distribution(distribution, state, registry)),
        ChoiceResponse::ChooseTargets { selection } if selection.targets.is_empty() =>
            "Choose no targets".to_string(),
        ChoiceResponse::ChooseTargets { selection } => {
            let names: Vec<String> = selection.targets.iter()
                .map(|t| render_target(t, state, registry)).collect();
            format!("Target {}", names.join(", "))
        }
        ChoiceResponse::PickPlayer { picked } => format!("Choose P{picked}"),
        ChoiceResponse::ChooseTriggerMode { mode } => state.pending_choice.as_ref()
            .and_then(|pc| match &pc.kind {
                crate::actions::ChoiceKind::ChooseTriggerMode { modes, .. } =>
                    modes.iter().find(|(i, _)| i == mode).map(|(_, text)| text.clone()),
                _ => None,
            }).unwrap_or_else(|| format!("Choose mode {}", mode + 1)),
        ChoiceResponse::NextTrigger { pick } => match state.pending_choice.as_ref().map(|pc| &pc.kind) {
            Some(crate::actions::ChoiceKind::NextTrigger { options }) if *pick < options.len() =>
                waiting_trigger_labels(state, registry, options).swap_remove(*pick),
            _ => format!("Ability {}", pick + 1),
        },
        ChoiceResponse::ChooseColor { color } => format!("Choose {color:?}"),
        ChoiceResponse::Exert { exert } => {
            let name = state.pending_choice.as_ref().and_then(|pc| match &pc.kind {
                crate::actions::ChoiceKind::Exert { attacker } =>
                    Some(card_name(state, registry, *attacker)),
                _ => None,
            }).unwrap_or_else(|| "it".to_string());
            if *exert { format!("Exert {name}") } else { format!("Don't exert {name}") }
        }
        ChoiceResponse::CastWithoutPaying { cast: None } => "Don't cast it".to_string(),
        // The cast's own label says its mode, its kicker and that it is
        // free (`cast_head`).
        ChoiceResponse::CastWithoutPaying { cast: Some(cast) } => {
            let mut s = render_action(cast, state, registry);
            let says_free = matches!(cast.as_ref(), Action::CastSpell {
                cast_modifier: crate::actions::CastModifier::WithoutPayingManaCost { .. }, ..
            });
            if !says_free { s.push_str(" without paying its mana cost"); }
            s
        }
        ChoiceResponse::CastDuringResolution { cast: None } => "Don't cast it".to_string(),
        ChoiceResponse::CastDuringResolution { cast: Some(cast) } =>
            render_action(cast, state, registry),
        ChoiceResponse::OrderCards { placements } if placements.is_empty() =>
            "Order (no cards)".to_string(),
        ChoiceResponse::OrderCards { placements } => {
            use crate::actions::CardDestination;
            let dest_label = |d: &CardDestination| match d {
                CardDestination::TopOfLibrary => "Top",
                CardDestination::BottomOfLibrary => "Bottom",
                CardDestination::Graveyard => "Graveyard",
                CardDestination::Hand => "Hand",
                CardDestination::Exile => "Exile",
                CardDestination::Battlefield => "Battlefield",
            };
            // Group by destination, preserving submitted (top-first) order.
            let mut groups: Vec<(CardDestination, Vec<String>)> = Vec::new();
            for (id, dest) in placements {
                let nm = card_name(state, registry, *id);
                match groups.iter_mut().find(|(d, _)| d == dest) {
                    Some(g) => g.1.push(nm),
                    None => groups.push((*dest, vec![nm])),
                }
            }
            groups.iter()
                .map(|(d, names)| format!("{}: {}", dest_label(d), names.join(", ")))
                .collect::<Vec<_>>()
                .join("  |  ")
        }
    }
}

/// What a cast's label says before its targets: the face being cast, X, a
/// kicker, a cast without paying, and the modes chosen. Two casts of one
/// card that differ in any of these are different choices for the player.
/// A client that shows actions by label merges equal labels, and the web
/// client splits a card's casts on this part of the label before it asks
/// for a target, so each such choice has to read differently here. Ways
/// to pay the same cast are left out on purpose: they are one choice.
fn cast_head(
    state: &GameState,
    registry: &CardRegistry,
    object: ObjectId,
    modes: &[crate::stack::ModeChoice],
    x_value: Option<u32>,
    additional_costs: &[crate::actions::AdditionalCostPayment],
    cast_modifier: crate::actions::CastModifier,
) -> String {
    use crate::actions::{AdditionalCostPayment, CastFace, CastModifier as M};
    let card = card_name(state, registry, object);
    let def = state.objects.get(object).and_then(|o| registry.get(o.card_id));
    // A name the viewer may not read stays unread: nothing below is taken
    // from the card's definition then.
    let def = def.filter(|_| state.objects.get(object)
        .and_then(|o| registry.interner().resolve(o.characteristics.name))
        .is_some_and(|n| !n.is_empty()));
    let alt = def.and_then(|d| d.alternate_face.as_ref());
    let face = match cast_modifier.face() {
        CastFace::Main => None,
        CastFace::SplitRight => alt.and_then(|a| a.as_split()),
        CastFace::Adventure => alt.and_then(|a| a.as_adventure()),
        CastFace::MdfcBack => alt.and_then(|a| a.as_mdfc()),
    };
    let name = face
        .and_then(|f| registry.interner().resolve(f.characteristics.name))
        .filter(|n| !n.is_empty())
        .map_or(card, |n| n.to_string());
    let mut s = format!("Cast {name}");
    if let Some(x) = x_value { let _ = write!(s, " (X={x})"); }
    if additional_costs.iter().any(|c| matches!(c, AdditionalCostPayment::Kicker)) {
        s.push_str(" (kicked)");
    }
    // The one route that the same card in the same zone can be offered
    // beside its ordinary cast. A new route has to say here whether it is
    // another.
    match cast_modifier {
        M::WithoutPayingManaCost { .. } => s.push_str(" (without paying its mana cost)"),
        M::None | M::Flashback | M::Madness | M::Adventure | M::AdventureCreature
        | M::ImpulsePlay | M::MdfcBack | M::SplitRight | M::TopOfLibrary
        | M::DuringResolution { .. } => {}
    }
    // CR 700.2 — the modes are those of the card's main spell ability,
    // the only one the engine reads modes for.
    let modal = def.and_then(|d| d.spell_ability.as_ref()).and_then(|sa| sa.modal.as_ref());
    let picked: Vec<String> = modes.iter().flat_map(|m| m.mode_indices.iter()).map(|&i| {
        modal.and_then(|m| m.clauses.get(i))
            .map(|c| c.text.trim())
            .filter(|t| !t.is_empty())
            .map_or_else(|| format!("mode {}", i + 1), |t| t.to_string())
    }).collect();
    if !picked.is_empty() { let _ = write!(s, ": {}", picked.join(" / ")); }
    s
}

/// A short, human-readable label for `action` — the menu text in human play.
/// Resolves object ids to card names; common actions get friendly phrasing, the
/// rest fall back to a compact debug form (improved incrementally). Shared by
/// the CLI and any future GUI frontend.
pub fn render_action(action: &Action, state: &GameState, registry: &CardRegistry) -> String {
    match action {
        Action::PassPriority => "Pass".to_string(),
        Action::Concede => "Concede".to_string(),
        Action::MulliganKeep => "Keep this hand".to_string(),
        Action::MulliganAgain => "Mulligan (draw a new hand)".to_string(),
        Action::PlayLand { object_id, mdfc_back } => {
            let name = card_name(state, registry, *object_id);
            if *mdfc_back { format!("Play {name} (back face)") } else { format!("Play {name}") }
        }
        Action::CastSpell { object_id, targets, modes, x_value, additional_costs, cast_modifier, .. } => {
            let mut s = cast_head(state, registry, *object_id, modes, *x_value,
                additional_costs, *cast_modifier);
            s.push_str(&render_targets(targets, state, registry));
            let cost_parts: Vec<String> = additional_costs.iter().filter_map(|c| {
                use crate::actions::AdditionalCostPayment as A;
                match c {
                    A::Discard(id) => Some(format!("discard {}", card_name(state, registry, *id))),
                    A::Sacrifice(id) => Some(format!("sacrifice {}", card_name(state, registry, *id))),
                    A::PayLife(n) => Some(format!("pay {n} life")),
                    A::ExileFromGraveyard(ids) if !ids.is_empty() => {
                        let names: Vec<String> = ids.iter()
                            .map(|id| card_name(state, registry, *id)).collect();
                        Some(format!("exile {}", names.join(", ")))
                    }
                    _ => None,
                }
            }).collect();
            if !cost_parts.is_empty() {
                let _ = write!(s, " ({})", cost_parts.join(", "));
            }
            s
        }
        Action::ActivateAbility { source, ability_index, targets, additional_costs, .. } => {
            // Prefer the ability's own text ("{2}: Regenerate this creature.")
            // over the opaque "[ability N]" so the player knows what they're
            // activating / choosing a target for.
            let name = card_name(state, registry, *source);
            let mut s = match ability_text(state, registry, *source, *ability_index) {
                Some(t) => format!("{name} — {t}"),
                None => format!("Activate {name} [ability {ability_index}]"),
            };
            // The X chosen for an `{X}` in the cost, as a cast shows its own:
            // without it every X reads the same.
            if let Some(x) = additional_costs.iter().find_map(|c| match c {
                crate::actions::AdditionalCostPayment::ActivationX(x) => Some(*x),
                _ => None,
            }) { let _ = write!(s, " (X={x})"); }
            s.push_str(&render_targets(targets, state, registry));
            s
        }
        Action::MakeChoice(c) => render_choice_action(c, state, registry),
        Action::SubmitResolutionChoice { response, .. } =>
            render_choice_response(response, state, registry),
        Action::DeclareAttackers { attackers } if attackers.is_empty() =>
            "Attack with nothing".to_string(),
        Action::DeclareAttackers { attackers } => {
            let names: Vec<String> = attackers.iter()
                .map(|a| card_name(state, registry, a.attacker)).collect();
            format!("Attack with {}", names.join(", "))
        }
        Action::DeclareBlockers { blockers } if blockers.is_empty() =>
            "Block with nothing".to_string(),
        Action::DeclareBlockers { blockers } => {
            let pairs: Vec<String> = blockers.iter()
                .map(|b| format!("{} blocks {}",
                    card_name(state, registry, b.blocker),
                    card_name(state, registry, b.blocking)))
                .collect();
            format!("Block: {}", pairs.join("; "))
        }
        Action::BottomCards(ids) => format!("Bottom {} card(s)", ids.len()),
        // AssignCombatDamage / MakeChoice / SubmitResolutionChoice
        // get a debug fallback for now; friendlier phrasing is a polish pass.
        other => format!("{other:?}"),
    }
}

/// One-line summary (turn + each player's life) — for terse per-step logs.
pub fn render_oneline(state: &GameState) -> String {
    let lives: Vec<String> = (0..state.num_players())
        .map(|p| format!("P{p} {}", state.player(p).life))
        .collect();
    format!("T{} {:?}/{:?} [{}]",
        state.turn.turn_number, state.turn.phase, state.turn.step, lives.join(" "))
}

// Most render tests live in arcana-ai (catalog access; see record.rs note on
// the dev-dep type-unification gotcha). `describe_event` needs no catalog, so it
// is tested here directly.
#[cfg(test)]
mod tests {
    use super::describe_event;
    use crate::events::GameEvent;
    use crate::registry::CardRegistry;
    use crate::state::GameState;

    /// The text renderers show a power and toughness for what is a
    /// creature now (roadmap A1.5hi).
    #[test]
    fn a_crewed_vehicle_is_rendered_with_its_power_and_toughness() {
        use crate::layers::{ContinuousEffect, Duration};
        use crate::objects::{Characteristics, GameObject};
        use crate::types::{PtValue, TypeLine};
        let reg = CardRegistry::new();
        let mut s = GameState::new(2, 0);
        let id = s.allocate_object_id();
        let mut o = GameObject::new(id, 0, crate::zones::Zone::Battlefield, 1, Characteristics {
            types: TypeLine::ARTIFACT.into(),
            power: Some(PtValue::Fixed(4)),
            toughness: Some(PtValue::Fixed(4)),
            ..Default::default()
        });
        o.controller = 0;
        s.objects.insert(o);
        assert!(!super::render_object_brief(&s, &reg, id).ends_with("4/4"), "nobody has crewed it");
        s.add_continuous_effect(ContinuousEffect::add_type(id, id, TypeLine::CREATURE.into(), Duration::EndOfTurn));
        assert!(super::render_object_brief(&s, &reg, id).ends_with(" 4/4"));
        assert!(super::render_permanent(&s, &reg, id).contains(" 4/4"));
    }

    #[test]
    fn describe_event_renders_outcomes_from_perspective() {
        let s = GameState::new(2, 0);
        let reg = CardRegistry::new();
        let d = |e: &GameEvent, p| describe_event(e, &s, &reg, p);
        assert_eq!(d(&GameEvent::LifeGained { player: 0, amount: 3 }, 0).as_deref(),
            Some("You gain 3 life"));
        assert_eq!(d(&GameEvent::LifeLost { player: 1, amount: 2 }, 0).as_deref(),
            Some("Opponent loses 2 life"));
        assert_eq!(d(&GameEvent::DrawCard { player: 0, object_id: 1 }, 0).as_deref(),
            Some("You draw a card"));
        // Perspective flips for the other seat.
        assert_eq!(d(&GameEvent::LifeGained { player: 0, amount: 3 }, 1).as_deref(),
            Some("Opponent gains 3 life"));
        // Structural / noisy events aren't logged.
        assert_eq!(d(&GameEvent::Tapped { object_id: 1 }, 0), None);
    }
}
