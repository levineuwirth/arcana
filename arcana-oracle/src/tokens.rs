// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The token a scenario means by the card that makes it
//! (`token_of: Dragon Fodder`).
//!
//! A token has no card, and what one is like is in the effect that creates
//! it. So the maker's abilities are asked for their effects, in a game made
//! up for the purpose, and those that create a token are carried out there.
//! The scenario gets the token the card file makes, with the file's mistakes.

use std::collections::BTreeMap;

use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::{ActivationContext, CardRegistry};
use arcana_core::stack::{ModeChoice, StackEntry};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetSelection};
use arcana_core::triggers::PendingTrigger;
use arcana_core::types::CardId;
use arcana_core::zones::Zone;

/// The one token `maker` creates, or the one called `name` if it creates
/// several. It belongs to no game: [`put_as`] puts it into one.
pub fn token_of(registry: &CardRegistry, maker: &str, name: Option<&str>) -> Result<GameObject, String> {
    let card = registry.card_id_by_name(maker).ok_or_else(|| format!("card {maker}"))?;
    // "That many", "for each": the number is not asked for, and a token whose
    // own size hangs on it is not one that can be named by its maker.
    let (some, more) = (made_with(registry, card, 2), made_with(registry, card, 3));
    if !some.keys().eq(more.keys()) { return Err(format!("{maker}'s token depends on the game")); }
    let bare = |n: &str| n.strip_suffix(" Token").unwrap_or(n).to_string();
    let mut fits: Vec<GameObject> = some.into_values().filter(|o| name.is_none_or(|n|
        registry.interner().resolve(o.characteristics.name).map(bare) == Some(bare(n)))).collect();
    match (fits.len(), name) {
        (1, _) => Ok(fits.remove(0)),
        (0, None) => Err(format!("{maker} makes none")),
        (0, Some(n)) => Err(format!("{maker} makes no {n}")),
        (n, _) => Err(format!("{maker} makes {n} kinds")),
    }
}

/// The token as an object of `state`: on the battlefield, and `player`'s.
pub fn put_as(token: &GameObject, state: &mut GameState, player: usize) -> ObjectId {
    let id = state.allocate_object_id();
    let mut o = GameObject::new(id, player as _, Zone::Battlefield, 0, token.characteristics.clone());
    o.is_token = true;
    o.commodity = token.commodity;
    o.intrinsic_activated_abilities = token.intrinsic_activated_abilities.clone();
    o.granted_triggered_abilities = token.granted_triggered_abilities.clone();
    state.objects.insert(o);
    id
}

/// Every kind of token the card's own abilities create, in a game with `n`
/// of whatever they count.
fn made_with(registry: &CardRegistry, card: CardId, n: u32) -> BTreeMap<String, GameObject> {
    let mut state = GameState::new(2, 0);
    let mut put = |card: CardId, player, zone| {
        let id = state.allocate_object_id();
        state.objects.insert(engine::instantiate_card_object(registry, id, player, zone, card));
        id
    };
    let source = (0..n).map(|_| put(card, 0, Zone::Battlefield)).last().expect("one at least");
    // Something of the opponent's to aim at: a creature, and a spell.
    let other = registry.card_id_by_name("Bear Cub").unwrap_or(card);
    let (creature, spell) = (put(other, 1, Zone::Battlefield), put(other, 1, Zone::Stack));
    let characteristics = state.objects.get(spell).expect("just put").characteristics.clone();
    state.push_stack_entry(StackEntry::new_spell(
        spell, 1, other, characteristics, TargetSelection::new(), Vec::new(), None));

    let def = registry.get(card).expect("a registered card");
    let mut effects = Vec::new();
    for aim in [TargetChoice::Object(creature), TargetChoice::Object(spell), TargetChoice::Player(1)] {
        let mut targets = TargetSelection::new();
        targets.targets = vec![aim; 3];
        if let Some(ability) = &def.spell_ability {
            let modes = ability.modal.as_ref().map_or(0, |m| m.clauses.len());
            let choices = if modes == 0 { vec![Vec::new()] }
                else { (0..modes).map(|m| vec![ModeChoice::new(vec![m])]).collect() };
            for modes in choices {
                let spell = StackEntry::new_spell(source, 0, card, def.base_characteristics.clone(),
                    targets.clone(), modes, Some(n));
                effects.extend((ability.effect)(&state, &spell, registry));
            }
        }
        for (ability_index, ability) in def.activated_abilities.iter().enumerate() {
            effects.extend((ability.effect)(&state, &ActivationContext {
                source, controller: 0, ability_index, targets: targets.clone(), x_value: Some(n),
                card_id: card, sacrificed: Vec::new(), exiled: Vec::new(),
            }, registry));
        }
        let modes = |id| def.trigger_modes.iter().filter(move |(of, _)| *of == id)
            .flat_map(|(_, modes)| modes.iter().map(|m| m.effect));
        for (id, effect) in def.triggered_abilities.iter()
            .flat_map(|t| std::iter::once(t.effect).chain(modes(t.id)).map(|e| (t.id, e)))
        {
            for trigger_event in [
                GameEvent::EntersBattlefield { object_id: source, from_zone: Zone::Hand(0), was_cast: false },
                GameEvent::DamageDealt { source, target: DamageTarget::Player(1), amount: n, is_combat: true },
            ] {
                effects.extend(effect(&state, &PendingTrigger {
                    source, trigger_id: id, controller: 0, trigger_event, targets: targets.clone(),
                    effect_override: None, intervening_if: None, affected: None,
                }, registry));
            }
        }
    }

    let mut out = BTreeMap::new();
    for effect in &effects {
        creations(effect, &mut |effect| {
            let mut after = state.clone();
            effect.execute(&mut after);
            for o in after.objects.iter().filter(|o| o.is_token) {
                let kind = format!("{:?} {:?} {:?}", o.characteristics, o.commodity,
                    o.granted_triggered_abilities.iter().map(|g| &g.def.trigger_condition).collect::<Vec<_>>());
                out.entry(kind).or_insert_with(|| o.clone());
            }
        });
    }
    out
}

/// Every effect in `effect` that creates a token of its own description. A
/// copy of something is not one.
fn creations(effect: &Effect, found: &mut dyn FnMut(&Effect)) {
    match effect {
        Effect::Sequence(all) => all.iter().for_each(|e| creations(e, found)),
        Effect::ForEach { effect, .. } => creations(effect, found),
        Effect::Conditional { then, otherwise, .. } | Effect::May { then, otherwise, .. }
        | Effect::OptionalPayment { then, else_effect: otherwise, .. } => {
            creations(then, found);
            if let Some(e) = otherwise { creations(e, found); }
        }
        Effect::CreateCommodityToken { .. } => found(effect),
        _ if effect.token_definition().is_some() => found(effect),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_the_one_its_maker_makes() {
        let registry = arcana_cards::build_catalog();
        let name = |o: &GameObject| registry.interner().resolve(o.characteristics.name).unwrap().to_string();
        // A spell, an activated ability, a trigger, "that many", and a token
        // with an ability of its own.
        for (maker, wanted, own) in [("Dragon Fodder", "Goblin", 0), ("Liliana, Dreadhorde General", "Zombie", 0),
            ("Searslicer Goblin", "Goblin", 0), ("Lathril, Blade of the Elves", "Elf Warrior", 0),
            ("Midnight Snack", "Food", 1), ("Corsair Captain", "Treasure", 1)]
        {
            let token = token_of(&registry, maker, None).unwrap_or_else(|why| panic!("{maker}: {why}"));
            assert_eq!((name(&token).trim_end_matches(" Token"), token.intrinsic_activated_abilities.len()),
                (wanted, own), "{maker}");
            assert!(token.is_token);
        }
        // Two kinds are told apart by name and not otherwise.
        assert_eq!(token_of(&registry, "Cat Collector", None).err().as_deref(), Some("Cat Collector makes 2 kinds"));
        assert_eq!(name(&token_of(&registry, "Cat Collector", Some("Food")).unwrap()), "Food");
        assert!(token_of(&registry, "Cat Collector", Some("Dog")).is_err());
        assert_eq!(token_of(&registry, "Bear Cub", None).err().as_deref(), Some("Bear Cub makes none"));
    }
}
