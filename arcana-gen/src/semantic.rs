// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Layer-3 semantic gate: stub detection.
//!
//! Layers 1 (compiles) and 2 (structural fingerprint matches
//! Scryfall) both pass a card whose `resolve`/`effect` body is a
//! stub — `return Vec::new()` with the rules text unimplemented.
//! The pilot showed this is the *dominant* silent failure for T2:
//! the model correctly obeys "don't invent APIs", so when the
//! few-shot `Effect` surface doesn't cover a card it emits a
//! well-formed shell that does nothing. Layers 1/2 cannot catch
//! that — by design, they check bones, not behaviour.
//!
//! This layer is a cheap, high-signal source heuristic, not a
//! semantic proof: a card whose *shape implies it must do
//! something* (an instant/sorcery, or a creature with a triggered
//! ability) must construct at least one `Effect::` value. If the
//! source never constructs one, the rules text is not implemented
//! and the card must not count as passed or be landed.
//!
//! Honest limits: it does NOT verify the *right* effects, only that
//! *some* effect is built. A card that builds the wrong `Effect`
//! still passes layer 3 (human review remains the backstop for
//! that). Vanilla / french-vanilla shapes are exempt — they
//! legitimately construct no effects.

use crate::prompt::PromptShape;

/// Whether a row's shape holds its card to building an `Effect`. The
/// rule itself is [`PromptShape::requires_effect`]; this reads the name
/// a row carries. A row with no shape was never rendered and is not
/// held. A name that is not one of ours is held: a shape this build
/// cannot read is no reason to pass a card that builds nothing.
fn shape_requires_effect(shape: Option<&str>) -> bool {
    match shape {
        None => false,
        Some(name) => {
            PromptShape::from_name(name).is_none_or(PromptShape::requires_effect)
        }
    }
}

/// Pre-wired (Pass 2) `KeywordAbility` variants that compile and
/// certify structurally but whose rules behavior is NOT implemented.
/// A card carrying one is honest catalog *data* but a non-functional
/// *card*, so it must be quarantined as an L3 stub (never landed)
/// until a future pass implements real semantics. Names match the
/// enum variant idents exactly as they appear in source. Keywords
/// made real in earlier passes are deliberately absent — they pass
/// honestly: the Pass-2 evasion set (Fear, Intimidate, Shadow,
/// Horsemanship, Skulk), the Pass-3.1 damage-as-counters set
/// (Wither, Infect, Toxic), the Pass-3.2 death-triggered set
/// (Undying, Persist, Afterlife) and the Pass-3.3 attack /
/// combat-damage set (Exalted, BattleCry, Mentor, Dethrone, Renown,
/// Enlist) and the Pass-3.4 block-time combat statics (Flanking,
/// Rampage, Bushido, Provoke), the Pass-3.5 ETB-scaling set and the
/// Pass-3.6 long tail (Evolve/Fading/Vanishing real; Soulshift/
/// Scavenge/Changeling recognized with a documented Phase-1 policy).
/// The lone remaining deferral is Warp (a cast-time
/// alternative-cost mechanic — a recognized no-op would
/// misrepresent the card); its cards stay honestly quarantined
/// until a dedicated pass.
const DEFERRED_KEYWORDS: &[&str] = &[
    "Warp",
];

/// Does `src` reference `KeywordAbility::<variant>` (the next char
/// after the ident is not an identifier char, so `Band` can't match
/// `Banding`)?
fn mentions_variant(src: &str, variant: &str) -> bool {
    let needle = format!("KeywordAbility::{variant}");
    let bytes = src.as_bytes();
    let mut from = 0;
    while let Some(rel) = src[from..].find(&needle) {
        let end = from + rel + needle.len();
        let boundary = bytes
            .get(end)
            .is_none_or(|&c| !(c as char).is_alphanumeric() && c != b'_');
        if boundary {
            return true;
        }
        from = end;
    }
    false
}

/// `Some(reason)` if `source` is a stub; `None` if the card is fine
/// or exempt. Equivalent to [`stub_reason_with_oracle`] with an empty
/// oracle string (so oracle-gated exemptions like enters-with-only fail
/// closed).
pub fn stub_reason(shape: Option<&str>, source: &str) -> Option<String> {
    stub_reason_with_oracle(shape, "", source)
}

/// True when `clean` constructs at least one `ReplacementEffect { ... }`
/// struct literal (ignoring import lines such as
/// `use arcana_core::replacement::ReplacementEffect;`).
fn has_replacement_effect_construction(clean: &str) -> bool {
    const NEEDLE: &str = "ReplacementEffect";
    let bytes = clean.as_bytes();
    let mut from = 0;
    while let Some(rel) = clean[from..].find(NEEDLE) {
        let start = from + rel;
        let before_ok = start == 0
            || !(bytes[start - 1] as char).is_alphanumeric() && bytes[start - 1] != b'_';
        let after = start + NEEDLE.len();
        if before_ok && clean[after..].trim_start().starts_with('{') {
            return true;
        }
        from = after;
    }
    false
}

/// Oracle-aware stub check used by `verify_dir`. In addition to
/// [`stub_reason`], exempts `.with_enters_with(...)` when the card's
/// stripped oracle text has no rules beyond evergreen keywords and its
/// enters-with replacement (e.g. Diregraf Ghoul), while still catching
/// stubs on cards that enter with counters and GAP a second ability.
pub fn stub_reason_with_oracle(
    shape: Option<&str>,
    oracle: &str,
    source: &str,
) -> Option<String> {
    let clean = strip_comments(source);

    // Pass 2 honesty guard: a pre-wired deferred-keyword marker means
    // the card's rules are unimplemented regardless of shape. Without
    // this, an inert marker on a vanilla/french-vanilla card would
    // silently certify as `passed` and be landed as if functional.
    if let Some(kw) = DEFERRED_KEYWORDS.iter().find(|kw| mentions_variant(&clean, kw)) {
        return Some(format!(
            "layer-3 stub: KeywordAbility::{kw} is a pre-wired marker \
             — the keyword's rules are not implemented yet (Pass 2 \
             deferral); card data is correct but the card does not \
             function"
        ));
    }

    if !shape_requires_effect(shape) {
        return None;
    }
    if clean.contains("Effect::") {
        return None;
    }
    // Printed static replacement effects (`.with_replacement(...)` /
    // `.with_replacements(vec![ReplacementEffect { ... }])`, A1.5ec) install
    // synchronously without constructing an `Effect::` variant. Require an
    // actual `ReplacementEffect {` construction (not merely an import line) so
    // an empty `.with_replacements(vec![])` still quarantines as a stub.
    if (clean.contains(".with_replacement(") || clean.contains(".with_replacements("))
        && has_replacement_effect_construction(&clean)
    {
        return None;
    }
    // Equipment whose only printed text is the equip line (or whose
    // static is an honest GAP) is still a functional card through
    // `with_equip` alone — the builder synthesizes the whole CR 702.6
    // Equip activation, so no `Effect::` construction is required.
    if shape == Some("Equipment") && clean.contains(".with_equip(") {
        return None;
    }
    // Permanents whose ONLY printed non-keyword rules text is covered by
    // non-`Effect::` CardDefinition builders — enters-with replacements (e.g.
    // Diregraf Ghoul), self spell-cost reduction (e.g. Dreaded Bat-Cloud, The
    // Lord of the Eagles), or uncounterability (e.g. Gigantic Big Bear) — are
    // functional without constructing an `Effect::`. Each non-keyword clause
    // in the stripped oracle text must be matched by its corresponding
    // builder/field in `clean`, so cards with any additional unimplemented
    // ability stay quarantined as stubs.
    if oracle_is_non_effect_only(oracle, &clean) {
        return None;
    }
    Some(format!(
        "layer-3 stub: shape {} requires rules text but the source \
         constructs no `Effect::` — resolver is a stub (rules not \
         implemented)",
        shape.unwrap_or("?"),
    ))
}

/// True when `oracle` (after stripping reminder text) consists exclusively of
/// single-sentence non-`Effect::` clauses that are each implemented in `clean`
/// (`enters tapped` / `enters with` → `.with_enters_with(`,
/// `this spell costs … less to cast` → `.with_spell_cost_reduction(`,
/// `this spell can't be countered.` → `cant_be_countered: true`), plus
/// optional evergreen keyword lines (no `:`, no trigger words, no other
/// sentences). Returns `false` for empty oracle text so callers without oracle
/// text fail closed.
fn oracle_is_non_effect_only(oracle: &str, clean: &str) -> bool {
    const KEYWORD_WORDS: &[&str] = &[
        "deathtouch", "defender", "double", "first", "flash", "flying",
        "haste", "hexproof", "indestructible", "lifelink", "menace",
        "prowess", "reach", "shroud", "strike", "trample", "vigilance",
        "and", "or",
    ];
    let stripped = crate::classifier::strip_reminder_text(oracle);
    let lines: Vec<String> = stripped
        .lines()
        .map(|l| l.trim().to_lowercase())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return false;
    }
    let mut saw_clause = false;
    for line in &lines {
        if line.contains(':') {
            return false;
        }
        let is_single_sentence = |s: &str| -> bool {
            !s.starts_with("when ")
                && !s.starts_with("whenever ")
                && !s.trim_end_matches('.').contains('.')
        };
        let is_enters = line.contains("enters tapped")
            || line.contains("enters the battlefield tapped")
            || line.contains("enters with ")
            || line.contains("enters the battlefield with ");
        if is_enters {
            if !is_single_sentence(line) || !clean.contains(".with_enters_with(") {
                return false;
            }
            saw_clause = true;
            continue;
        }
        let is_cost_reduction =
            line.starts_with("this spell costs ") && line.contains(" less to cast");
        if is_cost_reduction {
            if !is_single_sentence(line) || !clean.contains(".with_spell_cost_reduction(") {
                return false;
            }
            saw_clause = true;
            continue;
        }
        if line == "this spell can't be countered." {
            if !clean.contains("cant_be_countered: true") {
                return false;
            }
            saw_clause = true;
            continue;
        }
        // Otherwise the line must be pure evergreen keywords (e.g. "Flying").
        if line.contains('.') {
            return false;
        }
        let words: Vec<&str> = line
            .split(|ch: char| !ch.is_alphabetic())
            .filter(|w| !w.is_empty())
            .collect();
        if words.is_empty() || !words.iter().all(|w| KEYWORD_WORDS.contains(w)) {
            return false;
        }
    }
    saw_clause
}

/// Oracle phrases that denote a *resolution-time computed magnitude*
/// (an amount/count that scales with game state), as opposed to a
/// filter or a fixed number. Deliberately tight to keep false
/// positives low — bare "equal to" / bare "X" are excluded because
/// they also appear in target filters ("creature with power equal
/// to …") and reminder text.
const DYNAMIC_CUES: &[&str] = &[
    "for each",
    "for every",
    "equal to the number of",
    "equal to its power",
    "equal to its toughness",
    "equal to that creature's power",
    "equal to that creature's toughness",
    "equal to the number",
    "x is the number of",
    "where x is",
    "converge",       // # of colors of mana spent
    "domain",         // # of basic land types you control
    "number of cards in",
];

/// `Some(reason)` if the card's oracle text calls for a
/// resolution-time computed amount but the resolver builds only
/// literal amounts — i.e. it hardcoded a placeholder (`amount: 0`,
/// `count: 1`) or `// GAP`-commented the scaling while still emitting
/// a fixed-size effect. The C2 audit found this is the dominant
/// *materially-wrong* (not merely partial) failure: the card looks
/// functional and passes the stub gate, but does the wrong thing.
///
/// Heuristic, like [`stub_reason`]: a resolver that legitimately
/// computes the amount uses the `script::` prelude or the cast's
/// `x_value`; presence of either clears the card. The check only
/// runs for effect-requiring shapes and assumes [`stub_reason`]
/// already passed (so the source does build an `Effect`).
pub fn dynamic_literal_reason(
    shape: Option<&str>,
    oracle: &str,
    source: &str,
) -> Option<String> {
    if !shape_requires_effect(shape) {
        return None;
    }
    // Strip parenthetical reminder text before cue scanning so reminder
    // blocks like fight's "(Each deals damage equal to its power to the
    // other.)" don't false-positive on "equal to its power".
    let stripped_oracle = crate::classifier::strip_reminder_text(oracle);
    let ol = stripped_oracle.to_lowercase();
    let cue = DYNAMIC_CUES.iter().find(|c| ol.contains(**c))?;
    let clean = strip_comments(source);
    // The resolver computed the magnitude the sanctioned way.
    if clean.contains("script::")
        || clean.contains("x_value")
        || clean.contains(".mana_spent()")
    {
        return None;
    }
    // The attackers that set the ability off ("draw that many cards").
    if clean.contains(".declared_attackers(") {
        return None;
    }
    // No `script::` helper counts what is on the stack (Glen Elendra's
    // Answer) or what happened this turn (Obsessive Pursuit's sacrifices):
    // the resolver reads the stack or the event log itself.
    let unspaced: String = clean.split_whitespace().collect();
    if unspaced.contains("state.stack.iter()") || unspaced.contains("state.event_log[") {
        return None;
    }
    // Builders whose "for each" scaling is INTRINSIC and engine-side, so a
    // literal amount is the SANCTIONED representation (not a hardcoded
    // placeholder), exactly like `script::`/`x_value`:
    //  - attack_tax(src, N, dur): the engine charges {N} once PER attacking
    //    creature (GameState::attack_tax_total → "Paid per attacking creature";
    //    combat.rs charges `tax` in the per-declaration loop) — Ghostly Prison.
    //  - *_per_match(src, .., count_filter, per_p, per_t, dur): the engine
    //    multiplies the literal per-match P/T by count_matching(count_filter) at
    //    apply time (attached_pt_per_match / filtered_pump_per_match) — the
    //    "for each [count_filter]" lives in the builder, not a script amount
    //    (Blanchwood Armor, Hold the Gates).
    //  - self_pt_from_match(src, count_filter, dur) and
    //    self_pt_from_match_asym(src, count_filter, fixed_t, dur): Layer 7a
    //    CDAs whose value is the engine-side count of count_filter (Veteran
    //    Warleader, Tempest Djinn).
    //  - self_pt_cda(src, compute, dur): a `*/*` CDA whose value is a free
    //    compute fn; the "equal to …" lives in that fn (which may read scalars
    //    inline without `script::`), so the install IS the sanctioned form.
    //  - self_pt_from_sum(src, base, terms, dur): a `*` that is a number plus
    //    engine-side counts and counters (Katilda, Dauntless Dourbark); the
    //    number is the card's own, not a placeholder (A1.5gb).
    if clean.contains("attack_tax(")
        || clean.contains("_per_match(")
        || clean.contains("self_pt_from_match(")
        || clean.contains("self_pt_from_match_asym(")
        || clean.contains("self_pt_cda(")
        || clean.contains("self_pt_from_sum(")
    {
        return None;
    }
    Some(format!(
        "layer-3 dynamic-literal: oracle says \"{cue}\" (a computed \
         amount) but the resolver uses no `script::` / `x_value` — it \
         hardcoded a literal or GAP'd the scaling, which materially \
         misrepresents the card (C2-audit WRONG class)"
    ))
}

/// The creature types of each token the oracle text creates with two or
/// more of them and no name of its own, as printed: `"Human Soldier"` for
/// "create a 1/1 white Human Soldier creature token". A token "named
/// Festering Goblin" is left out.
fn printed_token_types(oracle: &str) -> Vec<String> {
    let text = crate::classifier::strip_reminder_text(oracle);
    let words: Vec<&str> = text.split_whitespace().collect();
    let bare = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string();
    let mut out = Vec::new();
    for i in 1..words.len() {
        let token = bare(words[i]);
        if !(token == "token" || token == "tokens") || bare(words[i - 1]) != "creature" {
            continue;
        }
        if words.get(i + 1).is_some_and(|w| bare(w) == "named") {
            continue;
        }
        let mut at = i - 1;
        while at > 0 && ["artifact", "enchantment", "legendary", "snow"].contains(&words[at - 1]) {
            at -= 1;
        }
        let mut types = Vec::new();
        while at > 0 {
            let w = words[at - 1];
            let is_type = w.chars().next().is_some_and(char::is_uppercase)
                && w.chars().all(|c| c.is_alphabetic() || c == '-' || c == '\'');
            if !is_type {
                break;
            }
            types.push(w);
            at -= 1;
        }
        // "create Tuktuk the Returned, a legendary 5/5 colorless Goblin
        // Golem artifact creature token": the token has a name.
        let article = (at.saturating_sub(6)..at).rev().find(|j| ["a", "an"].contains(&words[*j]));
        let named = article.is_some_and(|j| j > 0 && words[j - 1].ends_with(','));
        if types.len() >= 2 && !named {
            types.reverse();
            out.push(types.join(" "));
        }
    }
    out
}

/// `Some(reason)` if the oracle text creates a creature token with two or
/// more creature types and the source never spells that full name. A
/// token is named for all its subtypes in the order printed (CR 111.4);
/// the prompt once taught "its primary subtype", and some two hundred
/// landed cards made a "Soldier" where the card prints a Human Soldier
/// (A1.5ei). Heuristic, like [`stub_reason`]: the string literal
/// `"Human Soldier"` anywhere in the code clears the card, and a card
/// that only mentions such tokens without building one is not asked.
pub fn token_name_reason(oracle: &str, source: &str) -> Option<String> {
    let clean = strip_comments(source);
    if !clean.contains("TokenDefinition") {
        return None;
    }
    let missing = printed_token_types(oracle)
        .into_iter()
        .find(|name| !clean.contains(&format!("\"{name}\"")))?;
    Some(format!(
        "layer-3 token-name: oracle creates a \"{missing}\" creature token \
         but the source never interns \"{missing}\" — a token is named for \
         all its subtypes as printed (CR 111.4), not for one of them"
    ))
}

/// The subject of each "whenever … deals … damage" clause of `oracle`,
/// lowercased: of the card's own text, or with `quoted` of the text inside
/// quotation marks (an ability the card grants or puts on a token).
fn damage_dealers(oracle: &str, quoted: bool) -> Vec<String> {
    let mut found = Vec::new();
    for line in oracle.to_lowercase().lines() {
        // Odd pieces of a split on `"` are inside quotation marks.
        // Each quoted piece is an ability of its own.
        let text: String = line.split('"').skip(usize::from(quoted)).step_by(2)
            .collect::<Vec<_>>().join(if quoted { " . " } else { " " });
        for sentence in text.split('.') {
            let start = match (sentence.find("whenever "), sentence.find("when ")) {
                (Some(i), _) => i + "whenever ".len(),
                (None, Some(i)) => i + "when ".len(),
                (None, None) => continue,
            };
            let rest = &sentence[start..];
            let Some(verb) = rest.find(" deals ").or_else(|| rest.find(" deal ")) else { continue };
            if rest[verb..].contains("damage") {
                found.push(rest[..verb].trim().to_string());
            }
        }
    }
    found
}

/// What the card's text calls the card: "this creature", and its name in
/// the forms a card uses of itself ("Ragavan" for "Ragavan, Nimble
/// Pilferer", "Krydle" for "Krydle of Baldur's Gate").
fn is_the_card_itself(subject: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    let short = |cut: &str| name.split(cut).next().unwrap_or("").to_string();
    let named = [name.clone(), short(","), short(" the "), short(" of "), short(" ")];
    let this = subject.strip_prefix("this ")
        .is_some_and(|kind| !kind.is_empty() && kind.chars().all(|c| c.is_ascii_lowercase()));
    this || named.iter().any(|n| !n.is_empty() && subject == n)
}

/// Layer-3 damage-source check: the oracle says the card itself, or the
/// creature it is attached to, deals the damage, and the source builds a
/// `DamageDealt` trigger that does not say so. The trigger's source
/// filter is matched against whatever dealt the damage, so an empty
/// filter, or "a creature you control", fires for other creatures too;
/// 440 landed triggers read that way (A1.5is). Heuristic, like
/// [`stub_reason`]: `ObjectFilter::this_object()` anywhere in the code
/// clears a card that names itself, and `AttachedCreatureDoes` as well
/// clears one that names its host.
pub fn damage_source_reason(name: &str, oracle: &str, source: &str) -> Option<String> {
    let clean = strip_comments(source);
    if !clean.contains("TriggerCondition::DamageDealt") {
        return None;
    }
    // In a "this creature can't block" static it says nothing of a trigger.
    let says_this = clean.chars().filter(|c| !c.is_whitespace()).collect::<String>()
        .replace("filtered_cant_block(NULL_OBJECT_ID,ObjectFilter::this_object()", "")
        .contains("ObjectFilter::this_object()");
    // An ability the card grants or puts on a token ("gains 'whenever this
    // creature deals combat damage to a player, …'") is kept on the object
    // that has it, which is what `this_object()` means there. So is "that
    // creature", of a creature the card has just picked out. Eleven landed
    // files left such a trigger open to any creature (A1.5iv (8)).
    let granted = damage_dealers(oracle, true).into_iter()
        .filter(|subject| is_the_card_itself(subject, name))
        .chain(damage_dealers(oracle, false).into_iter().filter(|subject| subject == "that creature"))
        .next();
    if let (Some(dealer), false) = (granted, says_this) {
        return Some(format!(
            "layer-3 damage-source: oracle grants \"{dealer} deals … damage\" but the \
             DamageDealt trigger's source_filter is not ObjectFilter::this_object() — on a \
             granted or token ability that is the object that has it; anything else fires \
             for other creatures' damage"
        ));
    }
    for dealer in damage_dealers(oracle, false) {
        // "this creature enters or deals combat damage" is still its own.
        let subject = ["enters or", "attacks or", "dies or"].iter()
            .find_map(|also| dealer.strip_suffix(also))
            .map_or(dealer.as_str(), str::trim);
        let host = ["enchanted ", "equipped ", "fortified "].iter().any(|p| subject.starts_with(p))
            && !subject.contains(" or ");
        if host && !(says_this && clean.contains("AttachedCreatureDoes")) {
            return Some(format!(
                "layer-3 damage-source: oracle says \"{dealer} deals … damage\" but the \
                 DamageDealt trigger is not wrapped in AttachedCreatureDoes with \
                 source_filter ObjectFilter::this_object() — it would fire for \
                 creatures the card is not attached to"
            ));
        }
        if is_the_card_itself(subject, name) && !says_this {
            return Some(format!(
                "layer-3 damage-source: oracle says \"{dealer} deals … damage\" but the \
                 DamageDealt trigger's source_filter is not ObjectFilter::this_object() — \
                 it would fire for other sources' damage"
            ));
        }
    }
    None
}

/// A trigger sentence up to the comma that ends its condition. A comma
/// inside a list ("Scouts, Pirates, and/or Rogues you control") does not
/// end it: what follows such a comma is one word and another comma, or a
/// conjunction.
fn trigger_condition(sentence: &str) -> &str {
    for (i, _) in sentence.match_indices(',') {
        let after = sentence[i + 1..].trim_start();
        let in_list = ["or ", "and ", "and/or "].iter().any(|c| after.starts_with(c))
            || after.split(' ').next().is_some_and(|word| word.ends_with(','));
        if !in_list {
            return &sentence[..i];
        }
    }
    sentence
}

/// Who each "whenever … damage …" clause of `oracle` says is dealt the
/// damage, where it says more than "a player": `Opponent` or `You`. Only
/// the condition is read, so "…, it deals 2 damage to each opponent" in
/// the effect says nothing here. Quoted text is read too: an emblem's or a
/// token's trigger is built in the same file (Lolth, Spider Queen's emblem
/// was the one landed trigger of that kind that named a player).
fn damage_recipients(oracle: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    for line in oracle.to_lowercase().lines() {
        for sentence in line.replace('"', " ").split('.') {
            let Some(start) = sentence.find("whenever ").or_else(|| sentence.find("when ")) else { continue };
            let condition = trigger_condition(&sentence[start..]);
            if !condition.contains("damage") {
                continue;
            }
            let to = |who: &str| ["damage to ", "damage is dealt to "].iter()
                .any(|lead| condition.contains(&format!("{lead}{who}")));
            if to("an opponent") || to("one of your opponents") || to("your opponents")
                || to("one or more of your opponents")
                || condition.contains("an opponent is dealt")
                || condition.contains("your opponents are dealt")
            {
                found.push("Opponent");
            }
            // "to you", and not "to your opponents".
            let you = ["damage to you", "damage is dealt to you"].iter().any(|lead| {
                condition.match_indices(lead).any(|(i, m)| {
                    !condition[i + m.len()..].starts_with(|c: char| c.is_ascii_alphabetic())
                })
            });
            if you || condition.contains("you're dealt") || condition.contains("you are dealt") {
                found.push("You");
            }
        }
    }
    found
}

/// Layer-3 damage-recipient check: the oracle says the damage is dealt
/// "to an opponent" or "to you", and the source's `DamageDealt` trigger
/// watches `TargetFilter::Player`, any player. The trigger then goes on
/// the stack when the wrong player is damaged; 73 landed triggers read
/// that way (A1.5iv). Heuristic, like [`damage_source_reason`]:
/// `TargetFilter::PlayerIs(ControllerConstraint::Opponent)` (or `You`)
/// anywhere in the code clears the clause that asks for it.
pub fn damage_recipient_reason(oracle: &str, source: &str) -> Option<String> {
    let clean: String = strip_comments(source).split_whitespace().collect();
    if !clean.contains("TriggerCondition::DamageDealt") {
        return None;
    }
    // Spelled with the full path, or broken over lines with a trailing comma.
    let clean = clean.replace("arcana_core::targets::", "").replace(",)", ")");
    for who in damage_recipients(oracle) {
        if !clean.contains(&format!("TargetFilter::PlayerIs(ControllerConstraint::{who})")) {
            let words = if who == "You" { "to you" } else { "to an opponent" };
            return Some(format!(
                "layer-3 damage-recipient: oracle says the damage is dealt {words} but no \
                 DamageDealt trigger has target_filter \
                 TargetFilter::PlayerIs(ControllerConstraint::{who}) — TargetFilter::Player \
                 fires when any player is dealt the damage"
            ));
        }
    }
    None
}

/// The card types an `ObjectFilter` is told to require all of, for each
/// `with_types(…)` call and `types: Some(…)` field of `clean` that names
/// more than one.
fn all_of_type_masks(clean: &str) -> Vec<Vec<String>> {
    // However the call is broken over lines.
    let clean: String = clean.split_whitespace().collect();
    let clean = clean.as_str();
    let mut masks = Vec::new();
    for opener in ["with_types(", "types:Some("] {
        for (at, _) in clean.match_indices(opener) {
            // `types_any: Some(`, `not_types: Some(` and the like are other fields.
            let before = clean[..at].chars().next_back();
            if opener.starts_with("types") && before.is_some_and(|c| c == '_' || c.is_ascii_alphanumeric()) {
                continue;
            }
            let args = &clean[at + opener.len()..];
            let mut depth = 1usize;
            let end = args.char_indices().find_map(|(i, c)| {
                match c { '(' => depth += 1, ')' => depth -= 1, _ => {} }
                (depth == 0).then_some(i)
            }).unwrap_or(args.len());
            let mut names: Vec<String> = args[..end].split("TypeLine::").skip(1)
                .map(|rest| rest.chars().take_while(|c| c.is_ascii_uppercase() || *c == '_').collect::<String>())
                .filter(|n| !n.is_empty())
                .collect();
            names.sort();
            names.dedup();
            if names.len() > 1 {
                masks.push(names);
            }
        }
    }
    masks
}

/// Layer-3 type-mask check: `ObjectFilter::with_types(A | B)` (and the
/// `types` field) requires every type in the mask, which is right for
/// "artifact creature" and wrong for "artifact or creature". An instant
/// and sorcery mask matches no card at all. Flagged when the oracle lists
/// the mask's types with "or" and never writes two of them side by side;
/// eight landed files read that way (A1.5iv).
pub fn type_mask_reason(oracle: &str, source: &str) -> Option<String> {
    let clean = strip_comments(source);
    let text = oracle.to_lowercase().replace('\n', " ");
    for mask in all_of_type_masks(&clean) {
        let shown = mask.join(" | ");
        if mask.iter().any(|t| t == "INSTANT") && mask.iter().any(|t| t == "SORCERY") {
            return Some(format!(
                "layer-3 type-mask: with_types({shown}) requires every type and no card is \
                 both an instant and a sorcery, so the filter matches nothing — \
                 \"instant or sorcery\" is with_types_any"
            ));
        }
        let words: Vec<String> = mask.iter().map(|t| t.to_lowercase()).collect();
        let pairs = || words.iter().flat_map(|a| words.iter().filter(move |b| *b != a).map(move |b| (a, b)));
        let together = pairs().any(|(a, b)| text.contains(&format!("{a} {b}")));
        let listed = pairs().any(|(a, b)| {
            [" or ", " or a ", " or an ", " and/or ", ", "].iter()
                .flat_map(|join| [format!("{a}{join}{b}"), format!("{a}s{join}{b}")])
                .any(|listed| text.contains(&listed))
        });
        if listed && !together {
            return Some(format!(
                "layer-3 type-mask: with_types({shown}) requires every type, but the oracle \
                 lists them as alternatives — \"one or the other\" is with_types_any"
            ));
        }
    }
    None
}

/// Strip `//`/`///`/`//!` line comments and `/* … */` block
/// comments so a `// GAP: needs Effect::Foo` note (which the spell
/// prompt explicitly asks for) doesn't read as a real effect.
/// String/char literals are not stripped: card files don't put
/// `Effect::` inside text strings, and keeping the scanner trivial
/// is worth more than that theoretical edge.
/// "Permanent card" or "permanent spell" in the text, where the card picks a
/// card outside the battlefield or a spell with a filter that would take an
/// instant or a sorcery (CR 110.4a, 110.4b; A1.5jh).
pub fn permanent_card_reason(oracle: &str, source: &str) -> Option<String> {
    // Not the reminder "(A copy of a permanent spell becomes a token.)", and
    // not "if it was a permanent card", asked afterwards of any card picked.
    let text: String = oracle.to_lowercase().split('(').enumerate()
        .map(|(i, s)| if i == 0 { s } else { s.split_once(')').map_or("", |(_, rest)| rest) })
        .collect();
    let text = text.replace("it was a permanent card", "").replace("it's a permanent card", "");
    if !text.contains("permanent card") && !text.contains("permanent spell") { return None; }
    let clean = strip_comments(source);
    let picks = ["TargetFilter::Card", "TargetFilter::SingleGraveyard", "TargetFilter::Spell", "Effect::Tutor",
        "Effect::PutFromHandOntoBattlefield", "Effect::RevealUntil", "Effect::DigTop"];
    let says = ["ObjectFilter::permanent()", "ObjectFilter::creature()", ".permanent_card()", ".is_permanent()",
        "TypeLine::INSTANT", "TypeLine::ENCHANTMENT", "TypeLine::PLANESWALKER"];
    let pick = picks.iter().find(|p| clean.contains(**p))?;
    if says.iter().any(|s| clean.contains(s)) { return None; }
    Some(format!(
        "layer-3 permanent-card: the oracle says \"permanent card\" or \"permanent spell\" but \
         no filter beside {pick} does — use ObjectFilter::permanent(), or chain \
         .permanent_card() onto script::subtype_filter(..)"
    ))
}

/// "You control enchanted creature" that is not a static ability (CR 604.1;
/// A1.5jm): left out, or done by triggers that use the stack.
pub fn control_aura_reason(oracle: &str, source: &str) -> Option<String> {
    if !oracle.contains("You control enchanted ") { return None; }
    let clean = strip_comments(source);
    let by_trigger = clean.contains("Effect::ChangeControl {");
    if clean.contains("::attached_control(") && !by_trigger { return None; }
    Some(format!(
        "layer-3 control-aura: \"You control enchanted …\" is a static ability but the card {} — \
         use .with_static(vec![ContinuousEffect::attached_control(NULL_OBJECT_ID, \
         Duration::WhileSourceOnBattlefield)]) and no Effect::ChangeControl",
        if by_trigger { "changes control by a trigger" } else { "gives no control" }
    ))
}

/// "Gain control of … until end of turn" that the card does not do (A1.5jr):
/// left out behind a GAP, or done with no end.
pub fn control_for_the_turn_reason(oracle: &str, source: &str) -> Option<String> {
    let text = oracle.to_lowercase();
    // By sentence, and an ability in quotation marks apart from what grants it.
    let says = text.split(['.', '\n', '"', '“', '”']).any(|s| s.contains("until end of turn")
        && (s.contains("gain control of") || s.contains("gains control of")));
    if !says { return None; }
    let clean = strip_comments(source);
    if clean.contains("Effect::ChangeControlEot {") { return None; }
    Some(format!(
        "layer-3 control-for-the-turn: the oracle gives control \"until end of turn\" but the card {} — \
         use Effect::ChangeControlEot {{ target, new_controller }}",
        if clean.contains("Effect::ChangeControl {") { "gives it for good" } else { "gives none" }
    ))
}

/// Prowess or cascade printed as the card's own keyword and left out
/// (A1.5le). The engine has both: `KeywordAbility::Prowess` is the whole of
/// prowess, listed once for each printed instance since each is a trigger
/// of its own (A1.5dv), and cascade is `KeywordAbility::Cascade` with one
/// `keywords::cascade_trigger_def` for each printed instance. A keyword a
/// card grants, or gives a token, is in a sentence and is not counted.
pub fn printed_keyword_reason(oracle: &str, source: &str) -> Option<String> {
    let text = crate::classifier::strip_reminder_text(oracle).to_lowercase();
    let printed = |kw: &str| text.lines()
        .filter(|l| !l.contains('.') && !l.contains(':'))
        .flat_map(|l| l.split([',', ';']))
        .filter(|item| item.trim() == kw)
        .count();
    let clean = strip_comments(source);
    let prowess = printed("prowess");
    if prowess > 0 && !mentions_variant(&clean, "Prowess") {
        return Some("layer-3 printed-keyword: the oracle prints prowess but the card does not list \
            KeywordAbility::Prowess — list it in `keywords`; the engine does the rest, so write \
            no SpellCast trigger for it".to_string());
    }
    let listed = clean.matches("KeywordAbility::Prowess").count();
    if prowess > listed {
        return Some(format!(
            "layer-3 printed-keyword: the oracle prints prowess {prowess} time(s) but the card \
             lists KeywordAbility::Prowess {listed} time(s) — list it once for each instance; \
             each is a trigger of its own, so write no SpellCast trigger for the second"
        ));
    }
    let cascades = printed("cascade");
    let wired = clean.matches("cascade_trigger_def(").count();
    if cascades > wired {
        return Some(format!(
            "layer-3 printed-keyword: the oracle prints cascade {cascades} time(s) but the card \
             chains {wired} cascade trigger(s) — list KeywordAbility::Cascade and chain \
             .with_triggered_ability(arcana_core::keywords::cascade_trigger_def(<id>)) once for \
             each instance"
        ));
    }
    None
}

/// "Can't be blocked this turn" or "can't block this turn" printed and left
/// out, or written with the effect for something else (A1.5ly). The engine
/// has both: `Effect::CantBeBlocked` and `Effect::ForbidBlocking`.
/// `Effect::ForbidAttacking` forbids the attack; "can't attack or block"
/// takes it beside `ForbidBlocking`. Not counted: a sentence that names the
/// other side ("can't be blocked by Walls", "except by", "can't block this
/// creature"), which the engine has no form for, a restriction with no turn
/// in it, which is a static ability, and an ability in quotation marks.
pub fn block_this_turn_reason(oracle: &str, source: &str) -> Option<String> {
    const TURN: [&str; 3] = ["this turn", "this combat", "until end of turn"];
    let whole = oracle.to_lowercase().replace('’', "'");
    let mut quoted = false;
    let text: String = crate::classifier::strip_reminder_text(&whole).chars()
        .filter(|c| {
            if matches!(c, '"' | '“' | '”') { quoted = !quoted; }
            !quoted
        })
        .collect();
    // The turn follows the phrase, or the phrase ends a sentence that has
    // named the turn ("Until end of turn, target creature can't block").
    let says = |phrase: &str| text.split(['.', '\n']).any(|s| !s.contains("except by")
        && s.match_indices(phrase).any(|(at, found)| {
            let rest = s[at + found.len()..].trim_start();
            TURN.iter().any(|t| rest.starts_with(t))
                || (rest.is_empty() && TURN.iter().any(|t| s.contains(t)))
        }));
    let clean = strip_comments(source);
    let has = |any: &[&str]| any.iter().any(|x| clean.contains(x));
    let blocked = has(&["CantBeBlocked", "cant_be_blocked("]);
    let block = has(&["Effect::ForbidBlocking", "cant_block(", "cant_attack_or_block("]);
    let attack = has(&["Effect::ForbidAttacking", "cant_attack(", "cant_attack_or_block("]);
    let wrong = if says("can't be blocked") && !blocked {
        "the oracle says \"can't be blocked this turn\" and the card has no Effect::CantBeBlocked — \
         use Effect::CantBeBlocked { target, duration: Duration::EndOfTurn }, on the target or on \
         the source for \"this creature\""
    } else if says("can't attack or block") && !(attack && block) {
        "the oracle says \"can't attack or block this turn\" and the card does not forbid both — \
         emit Effect::ForbidAttacking and Effect::ForbidBlocking on the same object"
    } else if says("can't block") && !block {
        "the oracle says \"can't block this turn\" and the card has no Effect::ForbidBlocking — use \
         Effect::ForbidBlocking { target, duration: Duration::EndOfTurn }; Effect::ForbidAttacking \
         forbids the attack, not the block"
    } else if clean.contains("Effect::ForbidAttacking") && !whole.contains("can't attack") {
        "the card has Effect::ForbidAttacking and the oracle never says \"can't attack\" — \
         \"can't block\" is Effect::ForbidBlocking"
    } else if clean.contains("Effect::CantBeBlocked") && !whole.contains("can't be blocked") {
        "the card has Effect::CantBeBlocked and the oracle never says \"can't be blocked\" — \
         \"can't block\" is Effect::ForbidBlocking"
    } else {
        return None;
    };
    Some(format!("layer-3 block-this-turn: {wrong}"))
}

/// "This creature can't block", "can't be blocked", "can't attack" or "can't
/// attack or block" printed as a static ability, on the card, on what it is attached
/// to, on a group or on a token it makes, and left out or built outside the
/// printed static (A1.5mq; "can't attack" alone, A1.5nk). A printed static is on from every way in, can't
/// be countered, and goes when the permanent loses its abilities; an enters
/// trigger that installs the restriction is none of those. Read: a sentence
/// that is the subject and the restriction and nothing more, or with one of
/// four things the check passes over: an ability word in front ("Wraith
/// Form — "), ", and its activated abilities can't be activated" behind (with
/// or without "unless they're mana abilities"), " and has" a keyword or a
/// quoted ability behind, and a third thing the creature can't do ("can't
/// attack, block, or crew Vehicles", "or transform"). Not read: a turn, a
/// condition, a target, the other side named ("can't block it", "by Walls"),
/// a level, a quoted ability nothing is created with, and a subject that is
/// "it" (Planeswalkerificate's "It can't block and has …").
pub fn static_block_reason(name: &str, oracle: &str, source: &str) -> Option<String> {
    const NOT_PLAIN: [&str; 17] = ["this turn", "this combat", "until", "as long as", "unless",
        "during", "when", " if ", "except", ":", "•", "—", "target", " may ", "instead", "would",
        "for each"];
    #[derive(PartialEq)]
    enum On { Itself, Attached, Group, Token }
    let whole = oracle.to_lowercase().replace('’', "'");
    let text = crate::classifier::strip_reminder_text(&whole);
    if text.contains("level up") || text.contains("level ") { return None; }
    // (subject, can't be blocked, can't block, can't attack) of a sentence
    // that says only that.
    let read = |sentence: &str| -> Option<(String, bool, bool, bool)> {
        let said = sentence.trim().trim_end_matches(['.', ',']).trim();
        // An ability word names the ability and changes nothing. A chapter
        // number is not one.
        let said = match said.split_once(" — ") {
            Some((word, rest)) if !["i", "ii", "iii", "iv", "v", "vi"].contains(&word)
                && word.split(' ').count() <= 4
                && word.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '\'') => rest,
            _ => said,
        };
        // Printed in the same sentence, and not this check's: the Arrest
        // tail (cut first: one form has an "unless" of its own), a keyword,
        // a quoted ability (the quotation is cut away).
        let said = [", and its activated abilities can't be activated unless they're mana abilities",
            ", and its activated abilities can't be activated"]
            .iter().find_map(|tail| said.strip_suffix(tail)).unwrap_or(said);
        let s = format!(" {said} ");
        if NOT_PLAIN.iter().any(|w| s.contains(w)) { return None; }
        let (subject, rest) = s.trim().split_once("can't ")?;
        let rest = match rest.split_once(" and has") {
            Some((rest, what)) if what.trim().split(' ').count() <= 2 => rest,
            _ => rest,
        };
        let (blocked, block, attack) = match rest {
            "be blocked" => (true, false, false),
            "block" => (false, true, false),
            "block and can't be blocked" => (true, true, false),
            "attack or block" | "attack, block, or crew vehicles" | "attack, block, or transform" => (false, true, true),
            "attack" => (false, false, true),
            _ => return None,
        };
        Some((subject.trim().trim_end_matches(" and").to_string(), blocked, block, attack))
    };
    let whose = |subject: &str| -> Option<On> {
        const NOT_A_GROUP: [&str; 9] = ["it", "they", "that", "those", "the", "then", "you", "each", "its"];
        let first = subject.split(' ').next().unwrap_or("");
        if ["enchanted creature", "equipped creature", "enchanted permanent", "enchanted artifact"].iter().any(|a| subject.starts_with(a)) {
            Some(On::Attached)
        } else if is_the_card_itself(subject, name) {
            Some(On::Itself)
        } else if !NOT_A_GROUP.contains(&first) && (subject.contains("creatures")
            || ["you control", "your opponents control"].iter().any(|c| subject.ends_with(c)))
        {
            Some(On::Group)
        } else {
            None
        }
    };
    // What is printed: the sentences outside quotation marks, and the quoted
    // abilities of tokens the card creates.
    let mut printed: Vec<(String, On, bool, bool, bool)> = Vec::new();
    for line in text.lines() {
        let mut outside = String::new();
        for (i, part) in line.split(['"', '“', '”']).enumerate() {
            if i % 2 == 0 {
                outside.push_str(part);
                continue;
            }
            let before = outside.rsplit('.').next().unwrap_or("");
            if !(before.contains("create") && before.contains("token")) { continue; }
            for sentence in part.split('.') {
                if let Some((subject, blocked, block, false)) = read(sentence) {
                    if subject == "this token" || subject == "this creature" {
                        let said = sentence.trim().trim_end_matches(',').to_string();
                        printed.push((said, On::Token, blocked, block, false));
                    }
                }
            }
        }
        for sentence in outside.split('.') {
            if let Some((subject, blocked, block, attack)) = read(sentence) {
                if let Some(on) = whose(&subject) {
                    printed.push((sentence.trim().to_string(), on, blocked, block, attack));
                }
            }
        }
    }
    let squeezed: String = strip_comments(source).chars().filter(|c| !c.is_whitespace()).collect();
    let has = |any: &[&str]| any.iter().any(|x| squeezed.contains(x));
    let on_token = squeezed.matches("}.with_static(").count();
    let on_card = squeezed.matches(".with_static(").count() > on_token || has(&["push_static_ability("]);
    const LASTS: &str = "Duration::WhileSourceOnBattlefield";
    for (sentence, on, blocked, block, attack) in printed {
        // Each part: the builders that write it, and the one to use.
        let mut parts: Vec<(Vec<&str>, String)> = Vec::new();
        match on {
            On::Token => {
                // A card that never makes the token has left the whole ability out.
                if !squeezed.contains("TokenDefinition") { continue; }
                let cant_block = format!("filtered_cant_block(NULL_OBJECT_ID, ObjectFilter::this_object(), {LASTS})");
                let unblockable = format!(
                    "conditional_self(NULL_OBJECT_ID, SourceCondition::Always, SelfModification::CantBeBlocked, {LASTS})");
                let missing = if block && !has(&["filtered_cant_block("]) {
                    Some(cant_block)
                } else if blocked && !has(&["SelfModification::CantBeBlocked"]) {
                    Some(unblockable)
                } else if on_token == 0 {
                    Some(if block { cant_block } else { unblockable })
                } else {
                    None
                };
                if let Some(form) = missing {
                    return Some(format!(
                        "layer-3 static-block: the oracle creates a token with \"{sentence}\" and the \
                         token is made without it — end the definition with `TokenDefinition {{ … }}\
                         .with_static(vec![ContinuousEffect::{form}])`"
                    ));
                }
                continue;
            }
            On::Attached => {
                if blocked { parts.push((vec!["attached_cant_be_blocked("], format!("attached_cant_be_blocked(NULL_OBJECT_ID, {LASTS})"))); }
                if block { parts.push((vec!["attached_cant_block("], format!("attached_cant_block(NULL_OBJECT_ID, {LASTS})"))); }
                if attack { parts.push((vec!["attached_cant_attack("], format!("attached_cant_attack(NULL_OBJECT_ID, {LASTS})"))); }
            }
            On::Itself => {
                let both = "SelfModification::CantAttackOrBlock";
                if blocked {
                    parts.push((vec!["SelfModification::CantBeBlocked"], format!(
                        "conditional_self(NULL_OBJECT_ID, SourceCondition::Always, SelfModification::CantBeBlocked, {LASTS})")));
                }
                if block {
                    parts.push((if attack { vec!["filtered_cant_block(", both] } else { vec!["filtered_cant_block("] },
                        format!("filtered_cant_block(NULL_OBJECT_ID, ObjectFilter::this_object(), {LASTS})")));
                }
                if attack {
                    parts.push((if block { vec!["filtered_cant_attack(", both] } else { vec!["filtered_cant_attack("] },
                        format!("filtered_cant_attack(NULL_OBJECT_ID, ObjectFilter::this_object(), {LASTS})")));
                }
            }
            On::Group => {
                if blocked {
                    parts.push((vec!["filtered_max_blockers(", "filtered_cant_be_blocked("],
                        format!("filtered_max_blockers(NULL_OBJECT_ID, <ObjectFilter>, 0, {LASTS})")));
                }
                if block { parts.push((vec!["filtered_cant_block("], format!("filtered_cant_block(NULL_OBJECT_ID, <ObjectFilter>, {LASTS})"))); }
                if attack { parts.push((vec!["filtered_cant_attack("], format!("filtered_cant_attack(NULL_OBJECT_ID, <ObjectFilter>, {LASTS})"))); }
            }
        }
        if let Some((_, form)) = parts.iter().find(|(any, _)| !has(any)) {
            return Some(format!(
                "layer-3 static-block: the oracle prints \"{sentence}\" as a static ability and the \
                 card leaves it out — chain `.with_static(vec![ContinuousEffect::{form}])` on the \
                 CardDefinition, every part of the sentence in the one call; it is never a GAP"
            ));
        }
        if !on_card {
            return Some(format!(
                "layer-3 static-block: the oracle prints \"{sentence}\" as a static ability and the \
                 card builds it outside `.with_static` — chain `.with_static(vec![…])` on the \
                 CardDefinition; an enters trigger that installs it can be countered and stays \
                 when the permanent loses its abilities"
            ));
        }
    }
    None
}

/// "When this is put into a graveyard from the battlefield" on a card that is
/// not a creature (A1.5mm). The engine announces a death for creatures and
/// planeswalkers only, so `TriggerCondition::SelfDies` never fires on an
/// artifact, an enchantment or a land, and `SelfLeavesBattlefield` also fires
/// on exile and on a return to hand. The sentence is
/// `TriggerCondition::SelfPutIntoGraveyardFromBattlefield`, about the card
/// itself or, wrapped, about the artifact or land an Aura is on. Fails a card
/// that prints it and writes something else, and a card that is not a creature
/// and has `SelfDies` as its own condition. A token's ability, one granted to
/// a creature and "when enchanted creature dies" are not read.
pub fn graveyard_trigger_reason(name: &str, oracle: &str, source: &str) -> Option<String> {
    const NEW: &str = "TriggerCondition::SelfPutIntoGraveyardFromBattlefield";
    const DIES: &str = "trigger_condition: TriggerCondition::SelfDies";
    let clean = strip_comments(source);
    let name = name.to_lowercase();
    let short = name.split(',').next().unwrap_or(&name).to_string();
    let fail = |what: String| Some(format!("layer-3 graveyard-trigger: {what}"));
    // Whether a `SelfDies` at `at` is the card's own ability: the definition
    // it sits in is handed straight to `.with_triggered_ability(`.
    let own_dies = |at: usize| clean[..at].rfind("TriggeredAbilityDef {")
        .is_some_and(|def| clean[..def].trim_end().ends_with(".with_triggered_ability("));
    let dies_itself = clean.match_indices(DIES).any(|(at, _)| own_dies(at));

    for line in oracle.lines() {
        // What an ability in quotes says is another object's.
        let line: String = line.split('"').step_by(2).collect::<Vec<_>>().join(" ").to_lowercase();
        for sentence in line.split(". ") {
            let Some(at) = sentence.find(" is put into a graveyard") else { continue };
            let subject = sentence[..at].trim_start_matches("whenever ").trim_start_matches("when ");
            let subject = subject.trim_end_matches(" enters or").trim_end_matches(" enters the battlefield or");
            let this_one = subject.strip_prefix("this ").is_some_and(|kind| !kind.contains(' '));
            let host = ["enchanted ", "equipped ", "fortified "].iter()
                .find_map(|p| subject.strip_prefix(p))
                .filter(|kind| !kind.contains(' ') && *kind != "creature");
            let from_battlefield = sentence[at..].starts_with(" is put into a graveyard from the battlefield");
            if (this_one || subject == name || subject == short) && from_battlefield {
                if clean.contains(&format!("trigger_condition: {NEW}")) { continue; }
                let has = if dies_itself {
                    "writes it as `TriggerCondition::SelfDies`, which fires for a creature or planeswalker only"
                } else if clean.contains("trigger_condition: TriggerCondition::SelfLeavesBattlefield") {
                    "writes it as `TriggerCondition::SelfLeavesBattlefield`, which also fires on exile and on a return to hand"
                } else {
                    "has no trigger with that condition"
                };
                return fail(format!("the oracle prints \"{}\" and the card {has} — use \
                    `trigger_condition: {NEW}`, and for \"return it to its owner's hand\" \
                    `Effect::ReturnFromGraveyardToHand {{ target: trig.source }}`", sentence.trim()));
            }
            if let Some(kind) = host {
                if clean.contains(&format!("Box::new({NEW})")) { continue; }
                return fail(format!("the oracle prints \"{}\" and an {kind} does not die — wrap \
                    `TriggerCondition::AttachedCreatureDoes {{ condition: Box::new({NEW}) }}`", sentence.trim()));
            }
        }
    }

    // A card of its own types: the `types:` of a `Characteristics`, not of a
    // token it makes.
    let dies_announced = clean.match_indices("types:").any(|(at, _)| {
        let of_card = clean[..at].rfind("Characteristics {") > clean[..at].rfind("TokenDefinition {");
        let value = clean[at..].split(",\n").next().unwrap_or("");
        of_card && (value.contains("TypeLine::CREATURE") || value.contains("TypeLine::PLANESWALKER"))
    });
    if dies_itself && !dies_announced {
        return fail(format!("the card is not a creature and has `{DIES}` as its own condition, \
            which never fires: the engine announces a death for creatures and planeswalkers only — \
            use `trigger_condition: {NEW}`"));
    }
    None
}

/// "When you cast this spell" (A1.5nl) is the spell's own casting, seen from
/// the stack: `TriggerCondition::Custom(script::is_own_cast)` with
/// `trigger_zones: vec![Zone::Stack]`. `TriggerCondition::SpellCast` also
/// fires for the next spell the player casts while this one is on the stack,
/// and an enters trigger misses a countered spell and fires for a permanent
/// that was not cast. Fails a card that prints the sentence about itself and
/// has no such trigger. Reminder text (cascade, storm) and an ability in
/// quotes are not read.
pub fn cast_trigger_reason(name: &str, oracle: &str, source: &str) -> Option<String> {
    const OWN: &str = "TriggerCondition::Custom(script::is_own_cast)";
    let clean = strip_comments(source);
    let name = name.to_lowercase();
    let short = name.split(',').next().unwrap_or(&name).to_string();
    for line in oracle.lines() {
        // What an ability in quotes says is another object's.
        let line: String = line.split('"').step_by(2).collect::<Vec<_>>().join(" ").to_lowercase();
        // Reminder text is in parentheses.
        let mut depth = 0usize;
        let plain: String = line.chars().filter(|c| {
            match c { '(' => depth += 1, ')' => depth = depth.saturating_sub(1), _ => return depth == 0 }
            false
        }).collect();
        for sentence in plain.split(". ") {
            // An ability word may come first: "The Last Centurion — When you cast …".
            let sentence = sentence.rsplit(" — ").next().unwrap_or(sentence).trim();
            let Some(what) = sentence.strip_prefix("when you cast ") else { continue };
            if !["this spell", name.as_str(), short.as_str()].iter().any(|own| what.starts_with(own)) { continue; }
            if clean.contains(OWN) && clean.contains("Zone::Stack") { continue; }
            let has = if clean.contains("TriggerCondition::SpellCast {") {
                "writes `TriggerCondition::SpellCast`, which also fires for the next spell its controller casts"
            } else {
                "has no trigger for its own cast"
            };
            return Some(format!("layer-3 cast-trigger: the oracle prints \"{sentence}\" and the card {has} — use \
                `trigger_condition: {OWN}` with `trigger_zones: vec![Zone::Stack]`; an enters trigger \
                misses a countered spell and fires for a permanent that was not cast"));
        }
    }
    None
}

/// "At end of combat" (A1.5ns) is the beginning of the end of combat step
/// (CR 511.2). A sentence that does something "at end of combat" after
/// another event ("When this creature attacks or blocks, sacrifice it at end
/// of combat") is a delayed ability with `DelayedWhen::NextEndOfCombat`, or
/// the token effect that carries one; the next end step is a main phase too
/// late, and the trigger's own resolution is before combat damage. "If this
/// creature attacked or blocked this combat" is the engine's record of that
/// combat, not of the turn. Reminder text (myriad, decayed) and an ability
/// in quotes are not read.
pub fn end_of_combat_reason(oracle: &str, source: &str) -> Option<String> {
    const WHEN: &str = "DelayedWhen::NextEndOfCombat";
    const TOKEN: &str = "Effect::CreateTokenTappedAttackingExileEoc";
    const SAC_TOKEN: &str = "Effect::CreateTokenAttackingSacEoc";
    const FOUGHT: &str = "conditions::source_attacked_or_blocked_this_combat";
    let clean = strip_comments(source);
    for line in oracle.lines() {
        // What an ability in quotes says is another object's.
        let line: String = line.split('"').step_by(2).collect::<Vec<_>>().join(" ").to_lowercase();
        // Reminder text is in parentheses.
        let mut depth = 0usize;
        let plain: String = line.chars().filter(|c| {
            match c { '(' => depth += 1, ')' => depth = depth.saturating_sub(1), _ => return depth == 0 }
            false
        }).collect();
        for sentence in plain.split(". ") {
            // An ability word may come first: "Raid — At end of combat on your turn, …".
            let sentence = sentence.rsplit(" — ").next().unwrap_or(sentence).trim();
            if sentence.contains("attacked or blocked this combat") && !clean.contains(FOUGHT) {
                return Some(format!("layer-3 end-of-combat: the oracle prints \"{sentence}\" and the card does not \
                    ask whether it attacked or blocked this combat — set `intervening_if: Some(my_condition)` \
                    with `{FOUGHT}(s, src)`; `source_attacked_this_turn` also counts an earlier combat"));
            }
            // "At end of combat, …" is a trigger of its own, not a delayed ability.
            if !sentence.contains("at end of combat") || sentence.starts_with("at end of combat") { continue; }
            if clean.contains(WHEN) || clean.contains(TOKEN) || clean.contains(SAC_TOKEN) { continue; }
            let has = if clean.contains("DelayedWhen::NextEndStep") {
                "schedules it for the next end step, a main phase too late"
            } else {
                "has no delayed ability for the end of combat"
            };
            return Some(format!("layer-3 end-of-combat: the oracle prints \"{sentence}\" and the card {has} — use \
                `when: {WHEN}` in `Effect::DelayedAction` or `Effect::ScheduleDelayedEffect` (or `{TOKEN}` for a \
                token that is exiled then, `{SAC_TOKEN}` for one that is sacrificed then); doing it as the attack or block trigger resolves is before combat damage"));
        }
    }
    None
}

/// "Do this only once each turn" counts what the player does, and "This
/// ability triggers only once each turn" counts the triggers (CR 603.2h;
/// A1.5ko): one used for the other, or an action the player is not asked about.
pub fn once_each_turn_reason(oracle: &str, source: &str) -> Option<String> {
    let says = oracle.to_lowercase().contains("do this only once each turn");
    let clean = strip_comments(source);
    let wrong = match (says, clean.contains("TriggerFrequency::DoOncePerTurn")) {
        (false, true) => "the card has TriggerFrequency::DoOncePerTurn but the oracle does not say \
            \"Do this only once each turn\" — use OncePerTurn for \"triggers only once each turn\"",
        (true, false) => "the oracle says \"Do this only once each turn\" but the card does not — \
            use TriggerFrequency::DoOncePerTurn, with the action inside Effect::May",
        (true, true) if !["Effect::May {", "Effect::OptionalPayment {"].iter().any(|e| clean.contains(e)) =>
            "TriggerFrequency::DoOncePerTurn is used up when the player says yes, and the card \
            never asks — put the action inside Effect::May",
        _ => return None,
    };
    Some(format!("layer-3 once-each-turn: {wrong}"))
}

/// How many a cost asks for, from its first word: "a", "another" and "two" to "ten".
fn how_many(word: &str) -> Option<u32> {
    ["", "a", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"].iter()
        .position(|n| *n == word).map(|n| n as u32)
        .filter(|n| *n > 0)
        .or_else(|| ["an", "another"].contains(&word).then_some(1))
}

/// The sacrifices printed in activation costs: the words of each one whose
/// permanent is chosen ("another green creature"), and whether any cost
/// sacrifices its own source.
fn printed_sacrifices(oracle: &str) -> (Vec<String>, bool) {
    let (mut chosen, mut own) = (Vec::new(), false);
    let text = crate::classifier::strip_reminder_text(oracle);
    for piece in text.lines().flat_map(|l| l.split('"')) {
        let Some((cost, _)) = piece.split_once(':') else { continue };
        let cost = cost.rsplit("— ").next().unwrap_or(cost);
        let mut parts = cost.split(", ").skip_while(|part| !part.to_lowercase().starts_with("sacrifice "));
        let Some(first) = parts.next() else { continue };
        let mut words = first["sacrifice ".len()..].to_string();
        for part in parts {
            // "a red creature, a green creature, and a white creature", or "an
            // artifact, creature, or land"
            let next = part.trim_start_matches("and ").trim_start_matches("or ").split(' ').next().unwrap_or("");
            if how_many(next).is_none() && !["creature", "artifact", "land", "enchantment"].contains(&next) { break }
            words += &format!(", {part}");
        }
        // "two lands and this artifact"
        if let Some((with, _)) = words.clone().split_once(" and this ") {
            own = true;
            words = with.to_string();
        }
        let start = words.split(' ').next().unwrap_or("").to_lowercase();
        let counts = |word: &str| how_many(word).is_some() || ["x", "any", "up", "all", "one"].contains(&word);
        if counts(&start) {
            chosen.push(words);
        } else {
            own = true;
            // "Sacrifice this creature and another green creature"
            if let Some((_, with)) = words.split_once(" and ") {
                if counts(with.split(' ').next().unwrap_or("")) { chosen.push(with.to_string()) }
            }
        }
    }
    (chosen, own)
}

/// Is `words` a cost no `ActivationCost` can charge: a number chosen as it is
/// paid, a mana value of X, or permanents of two descriptions?
fn unwritable_sacrifice(words: &str) -> bool {
    let lower = words.to_lowercase();
    how_many(lower.split(' ').next().unwrap_or("")).is_none() || lower.contains("mana value x")
        || [" and a ", " and an ", ", a ", ", an "].iter().any(|second| lower.contains(second))
}

/// Does `filter` ask for what `words` say: every card type, color and "token"
/// in them, and no creature where only a creature type is printed?
fn sacrifice_filter_fits(words: &str, filter: &str) -> bool {
    if filter.contains("custom:") { return true }
    let words: Vec<&str> = words.split(' ').skip(1).map(|w| w.trim_end_matches(',')).collect();
    let says = |w: &str| words.iter().any(|x| *x == w || x.strip_suffix('s') == Some(w));
    let types = ["creature", "artifact", "land", "enchantment", "planeswalker"];
    let asks = |ty: &str| filter.contains(&format!("TypeLine::{}", ty.to_uppercase()))
        || (ty == "creature" && filter.contains("::creature()"));
    let quality = words.iter().any(|w| w.starts_with(|c: char| c.is_ascii_uppercase()));
    types.iter().all(|ty| !says(ty) || asks(ty))
        && ["white", "blue", "black", "red", "green"].iter()
            .all(|color| !says(color) || filter.contains(&format!("ColorSet::{color}()")))
        && (!says("token") || filter.contains("tokens_only") || filter.contains("is_token: Some(true)"))
        && (!says("nontoken") || filter.contains("nontoken()") || filter.contains("is_token: Some(false)"))
        && (!says("nonland") || filter.contains("not_types") || filter.contains("without_types"))
        && (!quality || ["subtype", "commodity_kind", "name:"].iter().any(|f| filter.contains(f)))
        && (!quality || types.iter().any(|ty| says(ty)) || !asks("creature"))
}

/// Registered cards that print a sacrifice which can be charged, for an effect
/// that isn't written. Their ability is left out: nobody pays for nothing
/// (A1.5mo). Once such a card has a sacrifice, it is checked like any other's.
const NO_EFFECT: [&str; 10] = [
    "Dark Supplicant", "Excogitator Sphinx", "Koma and Toski, Compleated", "Maraleaf Rider",
    "Oyaminartok, Polar Werebear", "Pygmy Giant", "Quintorius, Loremaster", "Strax, Sontaran Nurse",
    "The Ever-Changing 'Dane", "The Karst, Enchanted",
];

/// "Sacrifice a creature: …" left out, paid with the source alone, or paid
/// with something else than the words say (A1.5md). A chosen sacrifice is
/// `sacrifice_other`; "another" leaves the source out and "a" does not
/// (CR 109.5, 601.2h, 602.2b).
pub fn sacrifice_cost_reason(oracle: &str, source: &str) -> Option<String> {
    let (printed, own) = printed_sacrifices(oracle);
    let clean = strip_comments(source);
    let fail = |said: String| Some(format!("layer-3 sacrifice-cost: {said}"));
    let alone = clean.contains("sacrifice: true") && !own;
    let (open, said): (Vec<_>, Vec<_>) = printed.iter().partition(|w| unwritable_sacrifice(w));
    let filters: Vec<String> = clean.match_indices("sacrifice_other:")
        .filter_map(|(at, field)| Some((at, *arguments(&clean[at + field.len()..]).first()?)))
        .filter(|(_, arg)| *arg != "None")
        .map(|(at, arg)| filter_code(&clean, at, arg).unwrap_or_else(|| arg.to_string()))
        // `Some(saproling_filter(reg))` is what that function builds.
        .map(|code| clean.split("\nfn ").skip(1).filter(|f| f.split_once('(').is_some_and(|(name, _)|
            code.contains(&format!("{name}(")))).fold(code.clone(), |all, body| all + " " + body))
        .collect();
    if !clean.contains("acrifice") && NO_EFFECT.iter().any(|name| clean.contains(&format!("intern(\"{name}\")"))) {
        return None;
    }
    if let Some(words) = said.first().filter(|_| filters.len() < said.len()) {
        return fail(format!(
            "the oracle prints {} cost(s) that sacrifice a chosen permanent (\"Sacrifice {words}\") but \
             the card charges {}{} — write `sacrifice_other: Some(<filter>)`, with \
             `sacrifice_other_count` for more than one; `sacrifice: true` is only this card itself",
            said.len(), filters.len(), if alone { " and sacrifices itself instead" } else { "" }));
    }
    // An ability with such a cost is there, whatever it charges.
    let unbroken: String = clean.split("\\\n").map(str::trim_start).collect();
    if let Some(words) = open.iter().find(|w| alone || unbroken.contains(&format!("acrifice {w}"))
        || unbroken.contains(&format!(" and {w}"))) {
        return fail(format!("no ActivationCost charges \"Sacrifice {words}\" — leave that ability out \
            under a GAP note, never at a cheaper cost"));
    }
    if filters.len() > said.len() { return None }
    if let Some(words) = said.iter().find(|w| !filters.iter().any(|f| sacrifice_filter_fits(w, f))) {
        return fail(format!("no `sacrifice_other` filter asks for \"{words}\" — it must name each card type, \
            color and \"token\" in those words, and no CREATURE for a creature type alone (\"a Goblin\")"));
    }
    let others = said.iter().filter(|w| w.contains("another ") || w.contains(" other ")).count();
    let without = filters.iter().filter(|f| f.contains("excluding_source()") || f.contains("exclude_source: true")).count();
    if others != without {
        return fail(format!("{others} printed cost(s) say \"another\" or \"other\" but {without} filter(s) leave \
            the source out — end the filter with `.excluding_source()` for \"another\", and not for \"a\""));
    }
    let sorted = |mut counts: Vec<u32>| { counts.retain(|n| *n > 1); counts.sort_unstable(); counts };
    let asked = sorted(said.iter().filter_map(|w| how_many(w.split(' ').next()?)).collect());
    let charged = sorted(clean.split("sacrifice_other_count:").skip(1)
        .filter_map(|c| c.trim_start().split(|d: char| !d.is_ascii_digit()).next()?.parse().ok()).collect());
    (asked != charged).then(|| format!("layer-3 sacrifice-cost: the printed costs sacrifice {asked:?} permanents \
        at a time but the card's `sacrifice_other_count`s are {charged:?}"))
}

/// A requirement that targets a card in a graveyard and does not say whose
/// (A1.5cz). `Zone::Graveyard(0)` is the kind of zone, not player 0's, so it
/// reaches every graveyard whatever the text says.
pub fn graveyard_whose_reason(source: &str) -> Option<String> {
    let clean = strip_comments(source);
    clean.match_indices("TargetFilter::Card").find_map(|(at, pick)| {
        let rest = &clean[at + pick.len()..];
        // To the end of the requirement: its `controller` field is the last.
        let rest = &rest[..rest.find("TargetFilter::").unwrap_or(rest.len())];
        let end = rest.find("controller: None")?;
        (rest[..end].contains("Zone::Graveyard") && !rest[..end].contains("ControllerConstraint"))
            .then(|| "layer-3 graveyard-whose: a requirement targets a card in a graveyard and \
                does not say whose — set `controller: Some(ControllerConstraint::You)` for \
                \"your graveyard\", `Opponent` for \"an opponent's\", `Any` for \"a graveyard\""
                .to_string())
    })
}

/// "Target cards from a single graveyard" written as cards of any graveyard:
/// the targets could then come from two (CR 115.1, 601.2c).
pub fn single_graveyard_reason(oracle: &str, source: &str) -> Option<String> {
    let text = oracle.to_lowercase();
    let targeted = text.split(['.', '\n']).any(|sentence|
        sentence.split_once("from a single graveyard").is_some_and(|(before, _)| before.contains("target")));
    let clean = strip_comments(source);
    (targeted && clean.contains("TargetFilter::Card") && !clean.contains("TargetFilter::SingleGraveyard"))
        .then(|| "layer-3 single-graveyard: the oracle targets cards \"from a single graveyard\" but the \
            requirement takes them from any — use `TargetFilter::SingleGraveyard(<filter>)` with the \
            text's `count` and `controller: None`".to_string())
}

/// `Effect::Tap`, `Effect::Transform` or `Effect::ChangeControl` on the id a
/// return in the same function has just used (A1.5oj). An effect after a
/// return acts on the permanent the card is once it is back (CR 400.7j), so
/// it says "then tap it", after the card entered untapped, front face up or
/// under its owner's control and whatever triggers on that has triggered.
/// "Return it tapped", "transformed", "under your control" is how the card
/// enters, which the return says.
pub fn after_return_reason(source: &str) -> Option<String> {
    const RETURNS: [&str; 6] = [
        "Effect::ReturnFromGraveyardToBattlefield", "Effect::ReturnFromGraveyardWithCounters",
        "Effect::ReturnFromGraveyardAs", "Effect::ReturnFromExileToBattlefield",
        "Effect::ReturnFromExileUnderControl", "Effect::ReturnFromExileAs",
    ];
    const AFTER: [&str; 3] = ["Effect::Tap", "Effect::Transform", "Effect::ChangeControl"];
    /// The id in `{ target: <id>` at the start of `rest`, without its `*`.
    /// `None` when another name goes on there (`Effect::TapAll`).
    fn target_of(rest: &str) -> Option<&str> {
        let rest = rest.trim_start().strip_prefix('{')?.trim_start().strip_prefix("target:")?;
        let id = rest[..rest.find([',', '}'])?].trim().trim_start_matches('*').trim();
        (!id.is_empty()).then_some(id)
    }
    let clean = strip_comments(source);
    // One function at a time: the same name in another function is another id.
    clean.split("fn ").find_map(|body| RETURNS.iter().find_map(|name| {
        body.match_indices(name).find_map(|(at, _)| {
            let after = &body[at + name.len()..];
            let id = target_of(after)?;
            AFTER.iter().find_map(|effect| after.match_indices(effect).find_map(|(i, _)| {
                (target_of(&after[i + effect.len()..]) == Some(id)).then(|| format!(
                    "layer-3 after-return: `{effect} {{ target: {id} }}` follows a return of `{id}` — an \
                     effect after a return acts on the permanent once it is back, so this is \"then tap / \
                     transform / take control of it\". \"Return it tapped\", \"transformed\", \"under your \
                     control\" is how the card enters: say it in the return (`Effect::ReturnFromGraveyardAs \
                     {{ .. }}`, `Effect::ReturnFromExileAs {{ .. }}`, `tapped: true`, `transformed: true`, \
                     `controller: Some(you)`) and drop this effect"))
            }))
        })
    }))
}

/// A card returned from a graveyard "tapped", "under your control" or "with a
/// counter on it" whose return leaves that out (A1.5ou). The plain
/// `Effect::ReturnFromGraveyardToBattlefield` puts the card back untapped,
/// under its owner's control, with nothing on it; the return that says how the
/// card enters is `Effect::ReturnFromGraveyardAs` (or
/// `Effect::PutOntoBattlefieldTappedAttacking` for "tapped and attacking").
/// Read only when the source returns a card from a graveyard at all.
pub fn graveyard_rider_reason(oracle: &str, source: &str) -> Option<String> {
    let clean = strip_comments(source);
    const RETURNS: [&str; 3] = [
        "Effect::ReturnFromGraveyardToBattlefield", "Effect::ReturnFromGraveyardWithCounters",
        "Effect::ReturnFromGraveyardAs",
    ];
    if !RETURNS.iter().any(|name| clean.contains(name)) { return None; }
    let compact: String = clean.split_whitespace().collect();
    let attacking = compact.contains("Effect::PutOntoBattlefieldTappedAttacking");
    // `controller: Some(<a player>)` in a return, not a filter's `Some(ControllerConstraint::..)`.
    let controlled = attacking || compact.match_indices("controller:Some(")
        .any(|(at, found)| !compact[at + found.len()..].starts_with("ControllerConstraint"));
    let counted = compact.contains("Effect::ReturnFromGraveyardWithCounters")
        || compact.match_indices("counters:").any(|(at, found)| {
            let rest = &compact[at + found.len()..];
            !rest.starts_with("Vec::new()") && !rest.starts_with("vec![]")
        });
    let tapped = attacking || compact.contains("tapped:true");
    let text = crate::classifier::strip_reminder_text(oracle).to_lowercase();
    text.split(['.', '\n']).find_map(|sentence| {
        if !sentence.contains("graveyard") { return None; }
        let (before, after) = sentence.split_once("to the battlefield")
            .or_else(|| sentence.split_once("onto the battlefield"))?;
        if !(before.contains("return") || before.contains("put")) { return None; }
        let word = |w: &str| after.split(|c: char| !c.is_alphanumeric()).any(|x| x == w);
        let missing = if word("tapped") && !tapped {
            Some(("tapped", "`tapped: true`"))
        } else if after.contains("under your control") && !controlled {
            Some(("under your control", "`controller: Some(<you>)`"))
        } else if after.contains("with ") && ["counter on it", "counters on it", "counter on them", "counters on them"]
            .iter().any(|c| after.contains(c)) && !counted
        {
            Some(("with counters on it", "`counters: vec![(<kind>, <n>)]`"))
        } else {
            None
        };
        missing.map(|(rider, field)| format!(
            "layer-3 graveyard-rider: the oracle returns a card from a graveyard to the battlefield \
             \"{rider}\" and no return in the source says so — the plain \
             `Effect::ReturnFromGraveyardToBattlefield` puts it back untapped, under its owner's control, \
             with nothing on it. Use `Effect::ReturnFromGraveyardAs {{ .. }}` with {field} (\"tapped and \
             attacking\" is `Effect::PutOntoBattlefieldTappedAttacking`)"))
    })
}

/// A card's own "{cost}: Return this card from your graveyard …" registered
/// somewhere else than the graveyard, or with another timing than the one
/// printed (A1.5ov). The ability is the card's while it is in the graveyard
/// (`ActivationZone::Graveyard`); "Activate only as a sorcery" is the one
/// restriction `is_instant_speed: false` says, and any other "Activate only …"
/// is an `activation_condition`. Read only when the source writes the ability:
/// one left out is a GAP, counted elsewhere.
pub fn graveyard_ability_reason(oracle: &str, source: &str) -> Option<String> {
    let text = crate::classifier::strip_reminder_text(oracle).to_lowercase();
    let line = text.lines().find(|line| line.split_once(": ").is_some_and(|(_, effect)| {
        let effect = effect.trim_start();
        effect.starts_with("return this card from your graveyard") || effect.starts_with("put this card from your graveyard")
    }))?;
    let clean = strip_comments(source);
    let block: String = clean.match_indices("ActivatedAbilityDef").find_map(|(at, name)| {
        let rest = &clean[at + name.len()..];
        let open = rest.find(|c: char| !c.is_whitespace()).filter(|i| rest[*i..].starts_with('{'))?;
        let inside: String = bracketed(rest, open).split_whitespace().collect();
        inside.to_lowercase().contains("thiscardfromyourgraveyard").then_some(inside)
    })?;
    let sorcery = line.contains("only as a sorcery");
    // What else it says after "Activate only": "during your upkeep", "if you attacked this turn".
    let conditional = line.split("activate only").skip(1).any(|clause| {
        let clause = clause.split('.').next().unwrap_or("");
        !clause.replace("and only as a sorcery", "").replace("as a sorcery", "").trim().is_empty()
    });
    let problem = if !block.contains("ActivationZone::Graveyard") {
        "is not registered there — write `activation_zone: ActivationZone::Graveyard` (never `Battlefield` or `Hand`)"
    } else if sorcery && !block.contains("is_instant_speed:false") {
        "is printed \"Activate only as a sorcery\" — write `is_instant_speed: false`"
    } else if !sorcery && block.contains("is_instant_speed:false") {
        "prints no sorcery timing — write `is_instant_speed: true`; a restriction such as \"only during your \
         upkeep\" is an `activation_condition`, and sorcery timing forbids the upkeep"
    } else if conditional && !block.contains("activation_condition:Some(") {
        "is printed \"Activate only …\" and has no `activation_condition: Some(fn)` in its cost"
    } else {
        return None;
    };
    Some(format!(
        "layer-3 graveyard-ability: \"Return this card from your graveyard\" is the card's ability while it \
         is in the graveyard. In the source it {problem}"))
}

/// Whose permanents a phrase or a filter is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side { You, Opponent }

/// The code from the bracket at `open` to the one that closes it, without them.
fn bracketed(clean: &str, open: usize) -> &str {
    let (mut depth, mut quoted) = (0usize, false);
    for (i, c) in clean[open..].char_indices() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => {
                depth -= 1;
                if depth == 0 { return &clean[open + 1..open + i] }
            }
            _ => {}
        }
    }
    &clean[open + 1..]
}

/// The arguments of a call, given what is between its brackets.
fn arguments(inside: &str) -> Vec<&str> {
    let (mut depth, mut from, mut quoted, mut found) = (0i32, 0, false, Vec::new());
    for (i, c) in inside.char_indices() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => depth -= 1,
            ',' if depth == 0 => { found.push(inside[from..i].trim()); from = i + 1 }
            _ => {}
        }
    }
    found.push(inside[from..].trim());
    found.retain(|a| !a.is_empty());
    found
}

/// A filter given at `at`, with whatever the variables in it were bound to.
/// `None` when that does not build an `ObjectFilter`.
fn filter_code(clean: &str, at: usize, arg: &str) -> Option<String> {
    let mut code = arg.to_string();
    let mut seen = Vec::new();
    // Twice, for `let f = ObjectFilter::creature().with_subtype_sym(rat);`.
    for _ in 0..2 {
        for word in code.clone().split(|c: char| c != '_' && !c.is_ascii_alphanumeric()) {
            if word.is_empty() || !word.starts_with(|c: char| c.is_ascii_lowercase()) || seen.iter().any(|s| s == word) { continue }
            seen.push(word.to_string());
            let binding = |before: usize| [format!("let {word} "), format!("let {word}:"), format!("let mut {word} ")].iter()
                .filter_map(|b| clean[..before].rfind(b.as_str())).max();
            let Some(mut from) = binding(at) else { continue };
            // `let f = …; let f = ObjectFilter { …, ..f };` is both of them.
            while let Some(earlier) = binding(from).filter(|_| clean[from + 4..].split(';').next()
                .is_some_and(|b| b.split_once('=').is_some_and(|(_, b)| b.contains(word)))) { from = earlier }
            code += &format!(" {}", &clean[from..from + clean[from..].find(';').unwrap_or(0)]);
            // And `f = f.controlled_by(…);` after it.
            for again in clean[from..at].split(';').skip(1).filter(|c| {
                c.trim_start().trim_start_matches("let ").starts_with(&format!("{word} = "))
            }) {
                code += again;
            }
        }
    }
    (code.contains("ObjectFilter") || code.contains("subtype_filter(")).then_some(code)
}

fn side_of(code: &str) -> Option<Side> {
    if code.contains("ControllerConstraint::You") { return Some(Side::You) }
    code.contains("ControllerConstraint::Opponent").then_some(Side::Opponent)
}

/// The side each "target …" of a permanent names, `None` where it names none.
fn target_phrases(text: &str) -> Vec<Option<Side>> {
    text.match_indices("target ").filter_map(|(at, lead)| {
        let rest = &text[at + lead.len()..];
        let rest = &rest[..rest.find(['.', ';', ':', '\n', '"']).unwrap_or(rest.len())];
        // Up to the verb, or to a comma that does not go on with a list of types.
        let mut end = [" get", " gain", " become", " to ", " deal", " can't", " until ", " fight", " unless ", " from ",
            " has ", " have ", " lose", " for ", " into ", " in ", " on ", " where ", " perpetually", " target ", " its ", " and each "].iter()
            .filter_map(|s| rest.find(s)).min().unwrap_or(rest.len());
        for (i, _) in rest[..end].match_indices(", ") {
            let next = rest[i + 2..].split([' ', ',']).next().unwrap_or("");
            if !["artifact", "creature", "enchantment", "land", "planeswalker", "or", "and/or", "and", "nonland",
                "nontoken", "nonbasic", "tapped"].contains(&next.trim_end_matches('s')) { end = i; break }
        }
        let phrase = &rest[..end];
        let not_a_permanent = ["player", "opponent", "spell", "card", "abilit"].iter()
            .any(|w| phrase.find(w).is_some_and(|i| !phrase[i..].contains(" control")));
        // Whose it is may depend on the player targeted beside it.
        let either = phrase.contains("that player") && text[..at].contains("target player");
        if not_a_permanent || either || phrase.starts_with("of ") || text[..at].ends_with("any ") { return None }
        Some(if phrase.contains(" you control") || phrase.contains(" and control") { Some(Side::You) }
            else if phrase.contains("a player controls") { None }
            else if ["controls", "opponents control", "you don't control", "they control"].iter().any(|w| phrase.contains(w)) {
                Some(Side::Opponent)
            } else { None })
    }).collect()
}

/// Whose the noun `code` filters by is, wherever the text speaks of it: as
/// the words after it say, or "if you control a …" before it. `None` when it
/// is said in more ways than one.
fn whose_noun(text: &str, code: &str) -> Option<(String, &'static str)> {
    // `.without_types(…)` is not what it is about.
    let code: String = code.split(".without_types(").enumerate()
        .map(|(i, c)| if i == 0 { c } else { c.split_once("())").or_else(|| c.split_once("))")).map_or("", |(_, rest)| rest) })
        .collect();
    let named = code.split("subtype_filter(").nth(1).or_else(|| code.split("lookup(").nth(1))
        .and_then(|c| c.split('"').nth(1)).map(str::to_lowercase);
    let typed = || ["LAND", "ARTIFACT", "ENCHANTMENT", "PLANESWALKER", "CREATURE"].iter()
        .find(|t| code.contains(&format!("TypeLine::{t}"))).map(|t| t.to_lowercase());
    let noun = named.or_else(typed)
        .or_else(|| ["creature", "permanent"].iter().find(|n| code.contains(&format!("{n}()"))).map(|n| n.to_string()))?;
    let stem = noun.strip_suffix('f').unwrap_or(&noun);
    let mut found: Vec<(String, &'static str)> = Vec::new();
    for (at, _) in text.match_indices(stem) {
        let word = text[at..].split(|c: char| !c.is_alphabetic()).next().unwrap_or("");
        if text[..at].ends_with(|c: char| c.is_alphabetic()) || word.len() > noun.len() + 2 { continue }
        let after = &text[at + word.len()..];
        let after = after.strip_prefix(" creatures").or(after.strip_prefix(" creature")).unwrap_or(after);
        // "each artifact and/or enchantment you control".
        let listed = [" and/or ", " and ", " or "].iter().find_map(|j| after.strip_prefix(j))
            .and_then(|a| a.split_once(' ')).map_or("", |(_, a)| a);
        let clause = text[..at].rsplit(['.', ',', ';', ':', '\n', '—']).next().unwrap_or("");
        let before = clause.trim_end().rsplit(' ').next().unwrap_or("");
        // "if you control two or more Islands", not "if you control the
        // creature with the greatest power".
        let has = |who: &str| clause.rsplit_once(who).is_some_and(|(_, between)| {
            between.split_whitespace().all(|w| ["a", "an", "another", "no", "any", "fewer", "more", "or", "and", "one",
                "two", "three", "four", "five", "six", "seven", "eight", "ten"].contains(&w))
        });
        let one = ["target opponent", "target player", "that player", "defending player"];
        // "The creatures dealt damage this way" were not picked by a filter.
        if after.split(['.', ',', '\n']).next().is_some_and(|c| c.contains(" this way")) { continue }
        let whose = if after.starts_with(" you control") || listed.starts_with("you control")
                || has("you control ") || has("you don't control ") { "you" }
            else if one.iter().any(|p| after.starts_with(&format!(" {p} control")) || has(&format!("{p} controls ")))
                || has("who controls ") || after.starts_with(" that player") { "one player" }
            // "Each opponent and each creature they control" is all of theirs.
            else if after.starts_with(" they control") {
                if text.contains("each opponent and") { continue }
                "one player"
            }
            else if ["all", "each", "every", "other"].contains(&before)
                || [" get ", " have ", " gain ", " on the battlefield"].iter().any(|v| after.starts_with(v)) { "everyone" }
            else { continue };
        if found.iter().all(|(_, w)| *w != whose) { found.push((word.to_string(), whose)) }
    }
    (found.len() == 1).then(|| found.remove(0))
}

/// "Goblins you control", "creatures target player controls", "target
/// creature an opponent controls": the code asks for no side, or for the
/// wrong one (A1.5kq). Three ways it went wrong in 198 landed files: a lookup
/// whose filter names no side (the player it is given only says who `You`
/// is), one that reads `Opponent` where the text means one player, and a
/// target or an Aura left open to everyone's permanents.
pub fn side_reason(oracle: &str, source: &str) -> Option<String> {
    let clean = strip_comments(source).replace("arcana_core::targets::", "");
    // Reminder text says nothing of its own.
    let text: String = oracle.to_lowercase().split('(').enumerate()
        .map(|(i, s)| if i == 0 { s } else { s.split_once(')').map_or("", |(_, rest)| rest) })
        .collect();
    side_of_lookups(&text, &clean).or_else(|| side_of_targets(&text, &clean)).or_else(|| side_of_trigger(&text, &clean))
}

fn side_of_lookups(text: &str, clean: &str) -> Option<String> {
    for call in ["ids_matching(", "count_matching(", "max_power_of(", "max_cmc_of(", "distinct_mana_values(",
        "filtered_pump(", "filtered_keyword("] {
        for (at, _) in clean.match_indices(call) {
            if clean[..at].ends_with("graveyard_") { continue }
            let args = arguments(bracketed(clean, at + call.len() - 1));
            let (filter, who) = match (args[..].len(), call.starts_with("filtered")) {
                (3, false) => (args[1], args[2]),
                (n, true) if n > 2 => (args[1], ""),
                _ => continue,
            };
            let Some(code) = filter_code(clean, at, filter) else { continue };
            // A player named outright, or combat's own sides.
            if code.contains("ControllerConstraint::Player(") || code.contains("attacking") || code.contains("blocking") { continue }
            let name = who.trim_start_matches('*');
            let bound = clean[..at].rfind(&format!("let {name} = "))
                .map_or("", |b| clean[b..].lines().next().unwrap_or(""));
            let own = who.contains("controller") || ["", "you", "me", "caster"].contains(&name) || bound.contains(".controller;");
            let side = side_of(&code);
            if !own {
                if side != Some(Side::You) && !name.contains("active_player") {
                    return Some(format!(
                        "layer-3 side: `{call}…, {who})` looks at another player's board but its filter does not \
                         say `.controlled_by(ControllerConstraint::You)` — the last argument only says who \
                         `You` is, so without it everyone's permanents match"
                    ));
                }
                continue;
            }
            let Some((noun, whose)) = whose_noun(text, &code) else { continue };
            let wrong = match (side, whose) {
                (None, "you") => "names no side, so everyone's match — add `.controlled_by(ControllerConstraint::You)`",
                (Some(Side::Opponent), "one player") => "takes every opponent's — match \
                    `.controlled_by(ControllerConstraint::You)` from that player, as the last argument",
                (Some(Side::You), "everyone") if !text.contains("you control") && !text.contains("your") =>
                    "takes only yours — leave the side out",
                _ => continue,
            };
            return Some(format!("layer-3 side: the oracle's \"{noun}\" are {whose}'s but the filter given to `{call}…)` {wrong}"));
        }
    }
    let open = "Condition::ControlPermanentMatching(";
    for (at, _) in clean.match_indices(open) {
        let inside = bracketed(clean, at + open.len() - 1);
        if filter_code(clean, at, inside).is_some_and(|code| !code.contains("ControllerConstraint::Player(")) {
            return Some("layer-3 side: `Condition::ControlPermanentMatching` is not told whose effect it is in, so \
                `You` there is player 0 — name the player: \
                `.controlled_by(ControllerConstraint::Player(<controller>))`".to_string());
        }
    }
    None
}

/// The targets, and what an Aura enchants.
fn side_of_targets(text: &str, clean: &str) -> Option<String> {
    for line in text.lines().filter(|l| l.starts_with("enchant ")) {
        let want = if line.contains(" you control") { Side::You }
            else if line.contains(" an opponent controls") { Side::Opponent } else { continue };
        if let Some(at) = clean.find("with_enchant(") {
            if side_of(bracketed(clean, at + "with_enchant".len())) != Some(want) {
                return Some(format!(
                    "layer-3 side: the oracle says \"{line}\" but `with_enchant` takes either side's — use \
                     `TargetFilter::Permanent(ObjectFilter::creature().controlled_by(ControllerConstraint::{want:?}))`"
                ));
            }
        }
    }
    // One requirement can stand for a target in each player's turn.
    if text.contains("for each player") || text.contains("for each opponent") { return None }
    let mut asked: Vec<Option<Side>> = vec![None; clean.matches("TargetRequirement::target_creature()").count()];
    for (at, open) in clean.match_indices("TargetRequirement {") {
        let block = bracketed(clean, at + open.len() - 1);
        let filter = if block.contains("TargetFilter::Creature") { String::new() }
            else if let Some(i) = block.find("TargetFilter::Permanent(") {
                let inside = bracketed(block, i + "TargetFilter::Permanent".len());
                // A filter this cannot follow: say nothing about the card.
                filter_code(clean, at, inside)?
            } else { continue };
        let code = format!("{block} {filter}");
        let side = side_of(&code);
        if side.is_none() && (code.contains("controlled_by(") || code.contains("owned_by(")) { return None }
        asked.push(side);
    }
    let said = target_phrases(text);
    let sides = [Some(Side::You), Some(Side::Opponent), None];
    let count = |list: &[Option<Side>], side| list.iter().filter(|s| **s == side).count();
    // "Target attacking creature" is yours when you attack, and "target
    // permanent you own" is a question of its own.
    let plain = ![" control", " opponent", " own", " attacking ", " blocking "].iter()
        .any(|w| text.replace("its controller", "").contains(w));
    for want in sides.into_iter().filter(|w| w.is_some() || plain) {
        if count(&asked, want) < count(&said, want) && sides.iter().any(|&s| count(&asked, s) > count(&said, s)) {
            let (says, use_) = match want {
                Some(Side::You) => ("\"you control\"", "add `.controlled_by(ControllerConstraint::You)`"),
                Some(Side::Opponent) => ("an opponent's (as \"defending player controls\" and \"that player controls\" are)",
                    "add `.controlled_by(ControllerConstraint::Opponent)`"),
                None => ("anyone's", "leave the side out"),
            };
            return Some(format!(
                "layer-3 side: the oracle has {} target(s) that are {says} and the requirements have {} — {use_} \
                 inside `TargetFilter::Permanent(ObjectFilter::…)`",
                count(&said, want), count(&asked, want)
            ));
        }
    }
    None
}

/// "Whenever another creature enters" is anyone's; "whenever an enchantment
/// you control …" yours. Asked only of a card with one such clause and one
/// `ZoneChange` trigger.
fn side_of_trigger(text: &str, clean: &str) -> Option<String> {
    let clauses: Vec<&str> = text.split(['.', '\n']).filter_map(|s| s.split("whenever ").nth(1)).filter_map(|s| {
        // The whole sentence when it goes on "…, if it entered from your graveyard".
        let clause = if s.contains(", if ") { s } else { s.split(',').next()? };
        (["a ", "an ", "another ", "one or more "].iter().any(|a| clause.starts_with(a)) || clause.contains(" or another "))
            .then_some(clause)
    }).filter(|c| [" enters", " enter", " dies", " die", " is put into", " are put into"].iter().any(|w| c.contains(w))).collect();
    let open = "TriggerCondition::ZoneChange {";
    let mut blocks = clean.match_indices(open);
    let (Some((at, _)), None, [clause]) = (blocks.next(), blocks.next(), &clauses[..]) else { return None };
    let filter = arguments(bracketed(clean, at + open.len() - 1)).into_iter().find_map(|f| f.strip_prefix("filter:"))?;
    let code = filter_code(clean, at, filter)?;
    let said = [" you control", " your control", " your ", " opponent", " player", " own"].iter().any(|w| clause.contains(w));
    let wrong = match side_of(&code) {
        Some(Side::You) if !said => "watches only yours — leave the side out",
        None if clause.contains(" you control ") && !clause.contains(" opponent") && !code.contains("controlled_by(") && !code.contains("owned_by(") =>
            "watches everyone's — add `.controlled_by(ControllerConstraint::You)`",
        _ => return None,
    };
    Some(format!("layer-3 side: the oracle says \"whenever {clause}\" but the ZoneChange filter {wrong}"))
}

fn strip_comments(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card that builds no `Effect` is a stub in every shape whose
    /// cards have rules text by construction, and seven shapes were not
    /// on the gate's list though they have it as surely as a
    /// planeswalker does: a creature whose text is an activated ability,
    /// an Adventure, either kind of double-faced creature, a Saga, a
    /// Class, a battle (roadmap A1.5hq).
    #[test]
    fn a_graveyard_target_has_to_say_whose() {
        let req = |filter: &str, whose: &str| format!(
            "TargetRequirement {{ filter: TargetFilter::Card {{ zone: Zone::Graveyard(0), \
             filter: {filter} }}, count: TargetCount::Exactly(1), controller: {whose} }}");
        let creature = "ObjectFilter::creature()";
        assert!(graveyard_whose_reason(&req(creature, "None")).is_some());
        assert!(graveyard_whose_reason(&req(creature, "Some(ControllerConstraint::Any)")).is_none());
        let yours = "ObjectFilter::creature().controlled_by(ControllerConstraint::You)";
        assert!(graveyard_whose_reason(&req(yours, "None")).is_none());
        // The second of two, and one of a permanent, which needs nothing.
        let two = req(yours, "None") + &req(creature, "None");
        assert!(graveyard_whose_reason(&two).is_some());
        let permanent = req(yours, "None")
            + "TargetRequirement { filter: TargetFilter::Permanent(ObjectFilter::new()), controller: None }";
        assert!(graveyard_whose_reason(&permanent).is_none());
    }

    /// "Return this card from your graveyard" is registered in the graveyard, with the printed timing.
    #[test]
    fn a_graveyard_ability_is_registered_in_the_graveyard() {
        let ability = |text: &str, cost: &str, zone: &str, instant: bool| format!(
            "reg.register(CardDefinition::new(name, chars)\n    .with_activated_ability(ActivatedAbilityDef {{\n        \
             text: \"{text}\".into(),\n        cost: ActivationCost {{ {cost} ..ActivationCost::default() }},\n        \
             activation_zone: ActivationZone::{zone},\n        is_instant_speed: {instant},\n        effect: back,\n    }}))\n")
            + "fn back(_s: &GameState, ctx: &ActivationContext, _r: &CardRegistry) -> Vec<Effect> {\n    \
               vec![Effect::ReturnFromGraveyardToHand { target: ctx.source }]\n}\n";
        let plain = "{2}{B}: Return this card from your graveyard to your hand.";
        let upkeep = "{3}{W}{W}: Return this card from your graveyard to your hand. Activate only during your upkeep.";
        let sorcery = "Delirium — {2}{G}{G}: Return this card from your graveyard to the battlefield with a finality counter on it. \
                       Activate only if there are four or more card types among cards in your graveyard and only as a sorcery.";
        let only_sorcery = "{3}{U}{U}: Put this card from your graveyard onto the battlefield transformed. Activate only as a sorcery.";
        let cond = "activation_condition: Some(when),";
        let refused = |oracle: &str, source: &str, word: &str| {
            let reason = graveyard_ability_reason(oracle, source).unwrap_or_else(|| panic!("passed: {oracle}\n{source}"));
            assert!(reason.contains("layer-3 graveyard-ability") && reason.contains(word), "{reason}");
        };
        // The zone.
        for zone in ["Battlefield", "Hand"] {
            refused(plain, &ability(plain, "", zone, true), "ActivationZone::Graveyard");
        }
        assert_eq!(graveyard_ability_reason(plain, &ability(plain, "", "Graveyard", true)), None);
        // A comment that names the zone is not the zone.
        refused(plain, &ability(plain, "// ActivationZone::Graveyard\n", "Battlefield", true), "ActivationZone::Graveyard");
        // No timing printed, and sorcery timing written.
        refused(plain, &ability(plain, "", "Graveyard", false), "is_instant_speed: true");
        // "Only during your upkeep" is a condition, not sorcery timing.
        refused(upkeep, &ability(upkeep, "", "Graveyard", false), "is_instant_speed: true");
        refused(upkeep, &ability(upkeep, "", "Graveyard", true), "activation_condition");
        assert_eq!(graveyard_ability_reason(upkeep, &ability(upkeep, cond, "Graveyard", true)), None);
        // A condition and sorcery timing: both.
        refused(sorcery, &ability(sorcery, cond, "Graveyard", true), "is_instant_speed: false");
        refused(sorcery, &ability(sorcery, "", "Graveyard", false), "activation_condition");
        assert_eq!(graveyard_ability_reason(sorcery, &ability(sorcery, cond, "Graveyard", false)), None);
        // Sorcery timing alone asks for no condition.
        assert_eq!(graveyard_ability_reason(only_sorcery, &ability(only_sorcery, "", "Graveyard", false)), None);
        refused(only_sorcery, &ability(only_sorcery, "", "Graveyard", true), "is_instant_speed: false");
        // Another ability of the card is not read for it, and a card that leaves the ability out is a GAP, not this.
        let other = ability("{T}: Add {G}.", "tap: true,", "Battlefield", true);
        assert_eq!(graveyard_ability_reason(plain, &other), None);
        assert_eq!(graveyard_ability_reason(plain, &(other + &ability(plain, "", "Graveyard", true))), None);
        // A return of another card from the graveyard is not the card's own ability.
        let recursion = "{3}{B}, {T}: Return target creature card from your graveyard to your hand.";
        assert_eq!(graveyard_ability_reason(recursion, &ability(recursion, "tap: true,", "Battlefield", true)), None);
        // Reminder text is not read.
        let unearth = "Unearth {2}{B} ({2}{B}: Return this card from your graveyard to the battlefield. It gains haste. Unearth only as a sorcery.)";
        assert_eq!(graveyard_ability_reason(unearth, &ability(plain, "", "Battlefield", true)), None);
    }

    /// A printed "tapped", "under your control" or "with a counter on it" is in the return.
    #[test]
    fn a_graveyard_return_says_its_printed_rider() {
        let body = |effects: &str| format!("fn resolve(entry: &StackEntry) -> Vec<Effect> {{\n    vec![{effects}]\n}}\n");
        let plain = body("Effect::ReturnFromGraveyardToBattlefield { target: *id }");
        let filtered = "TargetRequirement { controller: Some(ControllerConstraint::Opponent) }\n".to_string() + &plain;
        let as_ = |fields: &str| body(&format!("Effect::ReturnFromGraveyardAs {{ target: *id, {fields}, transformed: false, becomes: Vec::new() }}"));
        let said = as_("controller: Some(entry.controller), tapped: true, counters: vec![(CounterKind::PlusOnePlusOne, 1)]");
        let bare = as_("controller: None, tapped: false, counters: Vec::new()");
        for (oracle, rider) in [
            ("Return target creature card from your graveyard to the battlefield tapped.", "\"tapped\""),
            ("{2}{B}: Return this card from your graveyard to the battlefield tapped.", "\"tapped\""),
            ("Put target creature card from an opponent's graveyard onto the battlefield under your control.", "\"under your control\""),
            ("Return target creature card from your graveyard to the battlefield with a finality counter on it.", "\"with counters on it\""),
            ("Put target creature card from a graveyard onto the battlefield tapped under your control.", "\"tapped\""),
        ] {
            for source in [&plain, &filtered, &bare] {
                let reason = graveyard_rider_reason(oracle, source).expect(oracle);
                assert!(reason.contains("layer-3 graveyard-rider") && reason.contains(rider), "{reason}");
            }
            assert_eq!(graveyard_rider_reason(oracle, &said), None, "{oracle}");
            // A comment that names the field is not the field.
            assert!(graveyard_rider_reason(oracle, &format!("// tapped: true, controller: Some(p), counters: vec![x]\n{plain}")).is_some());
        }
        // Each rider wants its own field.
        let tapped_only = as_("controller: None, tapped: true, counters: Vec::new()");
        assert!(graveyard_rider_reason("Put target creature card from a graveyard onto the battlefield tapped under your control.", &tapped_only)
            .is_some_and(|r| r.contains("\"under your control\"")));
        // "Tapped and attacking" has its own effect, which also names the controller.
        let attacking = plain.clone() + &body("Effect::PutOntoBattlefieldTappedAttacking { target: *id, controller: trig.controller }");
        assert_eq!(graveyard_rider_reason("Return target creature card from your graveyard to the battlefield tapped and attacking.", &attacking), None);
        // The old counters return says its counter.
        let with = body("Effect::ReturnFromGraveyardWithCounters { target: *id, kind: CounterKind::PlusOnePlusOne, count: 1 }");
        assert_eq!(graveyard_rider_reason("Return it to the battlefield from your graveyard with a +1/+1 counter on it.", &with), None);
        // No rider, no complaint; reminder text is not the card's text; a card
        // that returns nothing from a graveyard is not read.
        assert_eq!(graveyard_rider_reason("Return target creature card from your graveyard to the battlefield.", &plain), None);
        assert_eq!(graveyard_rider_reason("Return target creature card from your graveyard to the battlefield. It gains haste. \
            (Lands from a graveyard enter the battlefield tapped.)", &plain), None);
        assert_eq!(graveyard_rider_reason("Search your library and graveyard for a land card and put it onto the battlefield tapped.",
            &body("Effect::Search { player: p }")), None);
        // "Untapped" is not "tapped"; the rider is read after "to the battlefield".
        assert_eq!(graveyard_rider_reason("Tap an untapped creature you control: Return this card from your graveyard to the battlefield.", &plain), None);
    }

    /// How a card enters is said by the return, never by an effect after it.
    #[test]
    fn a_return_is_not_followed_by_how_the_card_enters() {
        let body = |effects: &str| format!("fn resolve(entry: &StackEntry) -> Vec<Effect> {{\n    vec![{effects}]\n}}\n");
        let back = "Effect::ReturnFromGraveyardToBattlefield { target: *id },";
        for after in ["Effect::Tap { target: *id }", "Effect::Transform { target: id }",
            "Effect::ChangeControl { target: *id, new_controller: entry.controller }"]
        {
            let reason = after_return_reason(&body(&format!("{back} {after}"))).expect(after);
            assert!(reason.starts_with("layer-3 after-return: `Effect::T") || reason.contains("`Effect::ChangeControl {"), "{reason}");
        }
        // From exile, and a return that already says how the card enters.
        for back in ["Effect::ExilePermanent { target: *id }, Effect::ReturnFromExileToBattlefield { target: *id },",
            "Effect::ReturnFromExileAs { target: card, controller: None, tapped: true, transformed: false, counters: vec![], becomes: vec![] },"]
        {
            let id = if back.contains("card") { "card" } else { "*id" };
            assert!(after_return_reason(&body(&format!("{back} Effect::Tap {{ target: {id} }}"))).is_some(), "{back}");
        }
        // What happens to the permanent once it is back is written after the return.
        for after in ["Effect::GrantKeyword { target: *id, keyword: KeywordAbility::Haste, duration: Duration::EndOfTurn }",
            "Effect::AddCounters { target: *id, kind: CounterKind::PlusOnePlusOne, count: 1 }",
            "Effect::ChangeControlEot { target: *id, new_controller: entry.controller }",
            "Effect::TapAll { filter: ObjectFilter::creature() }",
            // Another object.
            "Effect::Tap { target: entry.source }",
            "// Effect::Tap { target: *id }"]
        {
            assert_eq!(after_return_reason(&body(&format!("{back} {after}"))), None, "{after}");
        }
        // Before the return, and in another function.
        assert_eq!(after_return_reason(&body(&format!("Effect::Tap {{ target: *id }}, {back}"))), None);
        let two = body(back) + &body("Effect::Tap { target: *id }").replace("fn resolve", "fn other");
        assert_eq!(after_return_reason(&two), None);
    }

    #[test]
    fn a_lookup_names_the_side_the_text_does() {
        let goblins = "Create X 1/1 red Goblin creature tokens, where X is the number of Goblins you control.";
        let look = |filter: &str, who: &str| format!("let x = script::count_matching(state, &{filter}, {who});");
        let of = |side: &str| format!("script::subtype_filter(reg, \"Goblin\").controlled_by(ControllerConstraint::{side})");
        let bare = "script::subtype_filter(reg, \"Goblin\")";
        assert!(side_reason(goblins, &look(bare, "ctx.controller")).is_some());
        assert!(side_reason(goblins, &look(&of("You"), "ctx.controller")).is_none());
        // A comment is not the code, and a filter may be a variable.
        assert!(side_reason(goblins, &format!("// {}\n{}", of("You"), look(bare, "ctx.controller"))).is_some());
        assert!(side_reason(goblins, &format!("let f = {bare};\n{}", look("f", "ctx.controller"))).is_some());
        assert!(side_reason(goblins, &format!("let mut f = {bare};\nf = f.controlled_by(ControllerConstraint::You);\n{}",
            look("f", "ctx.controller"))).is_none());
        // Everyone's, and "if you control a".
        assert!(side_reason("Destroy all Goblins.", &look(bare, "entry.controller")).is_none());
        assert!(side_reason("Other Goblin creatures get +1/+1 until end of turn.", &look(&of("You"), "ctx.controller")).is_some());
        assert!(side_reason("Draw a card. If you control another Goblin, draw two.", &look(bare, "entry.controller")).is_some());
        // Another player's board: `You` read from that player, whatever the text.
        let theirs = "It deals damage to target player equal to the number of Goblins that player controls.";
        assert!(side_reason(theirs, &look(bare, "*p")).is_some());
        assert!(side_reason(theirs, &look(&of("Opponent"), "*p")).is_some());
        assert!(side_reason(theirs, &look(&of("You"), "*p")).is_none());
        assert!(side_reason(theirs, &look(&of("Opponent"), "trig.controller")).is_some());
        // Asked as the effect happens, when nobody says who `You` is.
        let asks = |side: &str| format!("Condition::ControlPermanentMatching({})", of(side));
        assert!(side_reason("If you control a Goblin, draw a card.", &asks("You")).is_some());
        assert!(side_reason("If you control a Goblin, draw a card.", &asks("Player(entry.controller)")).is_none());
    }

    #[test]
    fn a_target_names_the_side_the_text_does() {
        let any = "vec![TargetRequirement::target_creature()]";
        let of = |side: &str| format!("TargetRequirement {{ filter: TargetFilter::Permanent(ObjectFilter::creature()\
            .controlled_by(ControllerConstraint::{side})), count: TargetCount::Exactly(1), controller: None }}");
        for (text, right, wrong) in [
            ("Target creature you control gets +1/+1 until end of turn.", "You", "Opponent"),
            ("Tap target creature an opponent controls.", "Opponent", "You"),
            ("Whenever this creature attacks, tap target creature defending player controls.", "Opponent", "You"),
            ("Whenever this creature deals combat damage to a player, destroy target artifact, creature, or \
              enchantment that player controls.", "Opponent", "You"),
        ] {
            assert!(side_reason(text, any).is_some(), "{text}");
            assert!(side_reason(text, &of(wrong)).is_some(), "{text}");
            assert!(side_reason(text, &of(right)).is_none(), "{text}");
        }
        assert!(side_reason("Put two +1/+1 counters on target creature.", any).is_none());
        assert!(side_reason("Put two +1/+1 counters on target creature.", &of("You")).is_some());
        // One of each, in either order.
        let fight = "Target creature you control fights target creature you don't control.";
        assert!(side_reason(fight, &format!("{}, {}", of("You"), of("Opponent"))).is_none());
        assert!(side_reason(fight, &format!("{}, {any}", of("You"))).is_some());
        // The creature may be anyone's when the player may be.
        assert!(side_reason("It deals 3 damage to target player and 3 damage to up to one target creature that player controls.", any).is_none());
        // What an Aura enchants.
        let enchant = |filter: &str| format!("CardDefinition::new(name, chars).with_enchant({filter})");
        let yours = "TargetFilter::Permanent(ObjectFilter::creature().controlled_by(ControllerConstraint::You))";
        let aura = "Enchant creature you control\nEnchanted creature gets +2/+2.";
        assert!(side_reason(aura, &enchant("TargetFilter::Creature")).is_some());
        assert!(side_reason(aura, &enchant(yours)).is_none());
        assert!(side_reason("Enchant creature\nEnchanted creature gets +2/+2.", &enchant("TargetFilter::Creature")).is_none());
    }

    #[test]
    fn a_trigger_names_the_side_the_text_does() {
        let on = |filter: &str| format!("TriggerCondition::ZoneChange {{ filter: {filter}, from: None, to: Zone::Battlefield }}");
        let (every, yours) = ("ObjectFilter::creature().excluding_source()",
            "ObjectFilter::creature().controlled_by(ControllerConstraint::You).excluding_source()");
        assert!(side_reason("Whenever another creature enters, you gain 1 life.", &on(yours)).is_some());
        assert!(side_reason("Whenever another creature enters, you gain 1 life.", &on(every)).is_none());
        assert!(side_reason("Whenever another creature you control enters, you gain 1 life.", &on(every)).is_some());
        assert!(side_reason("Whenever another creature you control enters, you gain 1 life.", &on(yours)).is_none());
        assert!(side_reason("Whenever another creature enters under your control, you gain 1 life.", &on(yours)).is_none());
    }

    #[test]
    fn a_single_graveyard_has_to_be_asked_for() {
        let dealer = "{2}{B}, {T}: Exile up to three target cards from a single graveyard.";
        let any = "TargetFilter::Card { zone: Zone::Graveyard(0), filter: ObjectFilter::new() }";
        let single = "TargetFilter::SingleGraveyard(ObjectFilter::new())";
        assert!(single_graveyard_reason(dealer, any).is_some());
        assert!(single_graveyard_reason(dealer, single).is_none());
        assert!(single_graveyard_reason(dealer, &format!("// not {single}\n{any}")).is_some());
        // Not targeted there, and one graveyard card without the words.
        assert!(single_graveyard_reason("Destroy target land. Exile two cards from a single graveyard.", any).is_none());
        assert!(single_graveyard_reason("Exile target card from a graveyard.", any).is_none());
        // Whose graveyard it is needs no saying: it is any one.
        assert!(graveyard_whose_reason(&format!("TargetRequirement {{ filter: {single}, controller: None }}")).is_none());
        // A permanent card is still asked for inside it.
        assert!(permanent_card_reason("Exile two target permanent cards from a single graveyard.", single).is_some());
    }

    #[test]
    fn an_aura_controls_by_a_static_ability() {
        let oracle = "Enchant creature\nYou control enchanted creature.";
        let static_one = "CardDefinition::new(name, chars).with_enchant(TargetFilter::Creature)\
            .with_static(vec![ContinuousEffect::attached_control(NULL_OBJECT_ID, WHILE)])";
        let trigger = "vec![Effect::ChangeControl { target: host, new_controller: trig.controller }]";
        assert!(control_aura_reason(oracle, static_one).is_none());
        assert!(control_aura_reason(oracle, trigger).is_some());
        assert!(control_aura_reason(oracle, &format!("{static_one} {trigger}")).is_some());
        assert!(control_aura_reason(oracle, "// GAP: attached_control(").is_some());
        // A card in the catalog, and texts that are not this ability.
        assert!(control_aura_reason(oracle,
            include_str!("../../arcana-cards/src/m12/mind_control.rs")).is_none());
        assert!(control_aura_reason("Gain control of target creature.", trigger).is_none());
        assert!(control_aura_reason("When you control enchanted creature, draw.", trigger).is_none());
    }

    #[test]
    fn a_printed_prowess_or_cascade_has_to_be_wired() {
        let reason = printed_keyword_reason;
        let listed = "keywords: vec![KeywordAbility::Flying, KeywordAbility::Prowess],";
        let prowess = "Flying, prowess (Whenever you cast a noncreature spell, this creature gets +1/+1 until end of turn.)";
        assert!(reason(prowess, listed).is_none());
        assert!(reason(prowess, "keywords: vec![KeywordAbility::Flying], // GAP: KeywordAbility::Prowess")
            .is_some_and(|r| r.contains("KeywordAbility::Prowess")));
        // Written out as a trigger: the keyword is still missing.
        assert!(reason("Prowess", "TriggerCondition::SpellCast { .. } effect: prowess_pump").is_some());
        // "Prowess, prowess" is two instances, each listed.
        let twice = "Flying, vigilance, prowess, prowess (Whenever you cast a noncreature spell, this creature gets +1/+1 until end of turn twice.)";
        assert!(reason(twice, listed).is_some_and(|r| r.contains("2 time(s)") && r.contains("Prowess 1 time(s)")));
        assert!(reason(twice, "keywords: vec![KeywordAbility::Prowess, KeywordAbility::Prowess],").is_none());
        // A token's prowess and a granted prowess are sentences.
        for says in ["Create a 1/1 white Monk creature token with prowess.",
            "Other creatures you control have prowess.",
            "{1}{R}: Target creature gains prowess until end of turn."] {
            assert!(reason(says, "keywords: vec![],").is_none(), "{says}");
        }
        let one = "keywords: vec![KeywordAbility::Cascade], .with_triggered_ability(cascade_trigger_def(1))";
        let two = format!("{one} .with_triggered_ability(cascade_trigger_def(2))");
        let cascade = "Reach, trample\nCascade (When you cast this spell, exile cards from the top of your library.)";
        assert!(reason(cascade, one).is_none());
        assert!(reason(cascade, "keywords: vec![KeywordAbility::Cascade],")
            .is_some_and(|r| r.contains("1 time(s)") && r.contains("0 cascade trigger(s)")));
        assert!(reason(cascade, "// cascade_trigger_def(1)").is_some());
        let twice = "Creatures you control have haste.\nCascade, cascade";
        assert!(reason(twice, &two).is_none());
        assert!(reason(twice, one).is_some_and(|r| r.contains("2 time(s)")));
        assert!(reason("Sliver spells you cast have cascade.", "keywords: vec![],").is_none());
        assert!(reason("Flying", "keywords: vec![KeywordAbility::Flying],").is_none());
    }

    #[test]
    fn a_chosen_sacrifice_has_to_be_charged_as_printed() {
        let reason = sacrifice_cost_reason;
        let cost = |inside: &str| format!("ActivationCost {{ tap: true, {inside} ..ActivationCost::default() }}");
        let other = |filter: &str| cost(&format!("sacrifice_other: Some({filter}),"));
        let creature = "ObjectFilter::creature()";
        let seer = "Sacrifice a creature: Scry 1.";
        assert!(reason(seer, &other(creature)).is_none());
        // Left out, left out under a note, and paid with the source alone.
        assert!(reason(seer, &cost("")).is_some_and(|r| r.contains("sacrifice_other")));
        assert!(reason(seer, &format!("// {}\n{}", other(creature), cost(""))).is_some());
        assert!(reason(seer, &cost("sacrifice: true,")).is_some_and(|r| r.contains("itself instead")));
        // "A" may be the source; "another" and "other" may not.
        let another = "ObjectFilter::creature().excluding_source()";
        assert!(reason(seer, &other(another)).is_some());
        let priest = "{1}{B}, {T}, Sacrifice another creature: You gain 2 life.";
        assert!(reason(priest, &other(another)).is_none());
        assert!(reason(priest, &other("ObjectFilter { exclude_source: true, types: Some(TypeLine::CREATURE.into()), ..ObjectFilter::default() }")).is_none());
        assert!(reason(priest, &other(creature)).is_some_and(|r| r.contains("another")));
        // The filter by a name bound before it.
        assert!(reason(priest, &format!("let f = {another}; {}", other("f"))).is_none());
        assert!(reason("Sacrifice a Saproling: Draw a card.", &format!("{}\nfn saproling_filter(reg: &CardRegistry) \
            -> ObjectFilter {{\n    script::subtype_filter(reg, \"Saproling\")\n}}\n", other("saproling_filter(reg)"))).is_none());
        // Each word: type, subtype, color, token.
        let of = |ty: &str| format!("ObjectFilter::permanent().with_types(TypeLine::{ty}.into())");
        assert!(reason("Sacrifice an artifact: Draw a card.", &other(&of("ARTIFACT"))).is_none());
        assert!(reason("Sacrifice an artifact: Draw a card.", &other(creature)).is_some());
        let goblin = "ObjectFilter::new().with_subtype_sym(goblin)";
        assert!(reason("Sacrifice a Goblin: Draw a card.", &other(goblin)).is_none());
        assert!(reason("Sacrifice a Goblin: Draw a card.", &other("ObjectFilter::creature().with_subtype_sym(goblin)")).is_some());
        assert!(reason("Sacrifice a Goblin: Draw a card.", &other(&of("LAND"))).is_some());
        assert!(reason("Sacrifice a Goblin creature: Draw a card.", &other("ObjectFilter::creature().with_subtype_sym(goblin)")).is_none());
        assert!(reason("Sacrifice a green creature: Draw a card.", &other(creature)).is_some());
        assert!(reason("Sacrifice a green creature: Draw a card.", &other("ObjectFilter::creature().with_colors(ColorSet::green())")).is_none());
        assert!(reason("Sacrifice a token: Draw a card.", &other("ObjectFilter::permanent()")).is_some());
        assert!(reason("Sacrifice a token: Draw a card.", &other("ObjectFilter::permanent().tokens_only()")).is_none());
        let either = "ObjectFilter::permanent().with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::ARTIFACT)).excluding_source()";
        assert!(reason("Boast — Sacrifice another creature or artifact: Draw a card.", &other(either)).is_none());
        let any = "ObjectFilter::permanent().with_types_any(TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE | TypeLine::LAND))";
        assert!(reason("Sacrifice an artifact, creature, or land: Draw a card.", &other(any)).is_none());
        assert!(reason("Sacrifice an artifact, creature, or land: Draw a card.", &other(either)).is_some());
        // The number.
        let lands = "{1}, Sacrifice two lands, Discard a card: Draw three cards.";
        let two = cost(&format!("sacrifice_other: Some({}), sacrifice_other_count: 2,", of("LAND")));
        assert!(reason(lands, &two).is_none());
        assert!(reason(lands, &other(&of("LAND"))).is_some_and(|r| r.contains("[2]")));
        // The source and another: both.
        let magus = "{G}, {T}, Sacrifice this creature and another green creature: Search your library for a green creature card.";
        let green = "ObjectFilter::creature().with_colors(ColorSet::green()).excluding_source()";
        assert!(reason(magus, &cost(&format!("sacrifice: true, sacrifice_other: Some({green}),"))).is_none());
        assert!(reason(magus, &cost("sacrifice: true,")).is_some());
        let both = cost(&format!("sacrifice: true, sacrifice_other: Some({}), sacrifice_other_count: 2,", of("LAND")));
        assert!(reason("{1}, {T}, Sacrifice two lands and this artifact: Destroy all lands.", &both).is_none());
        // Costs that cannot be written are left out, not paid with the source.
        for says in ["{B}, Sacrifice X Squirrels: Target creature gets +X/-X until end of turn.",
            "{2}{U}, {T}, Sacrifice a white creature, a blue creature, and a black creature: Draw a card."] {
            assert!(reason(says, &cost("")).is_none(), "{says}");
            assert!(reason(says, &cost("sacrifice: true,")).is_some_and(|r| r.contains("GAP")), "{says}");
            // Nor charged in part, or not at all.
            let there = format!("text: \"{}\".into(), cost: {}", says.replace("creature, ", "creature, \\\n    "), cost(""));
            assert!(reason(says, &there).is_some_and(|r| r.contains("GAP")), "{there}");
        }
        // A card listed as left out for its effect, until it has the ability.
        let rider = "{2}, Sacrifice a Food: Target creature blocks this creature this turn if able.";
        let bare = "let name = reg.interner_mut().intern(\"Maraleaf Rider\"); reg.register(CardDefinition::new(name, chars))";
        assert!(reason(rider, bare).is_none());
        assert!(reason(rider, &bare.replace("Maraleaf Rider", "Viscera Seer")).is_some());
        // Its other abilities may be there, the sacrifice may not, charged or not.
        assert!(reason(rider, &format!("{bare} ActivatedAbilityDef {{ {} }}", cost(""))).is_none());
        assert!(reason(rider, &format!("{bare} ActivatedAbilityDef {{ {} }}", cost("sacrifice: true,"))).is_some());
        assert!(reason(rider, &format!("{bare} ActivatedAbilityDef {{ text: \"{rider}\".into(), {} }}", cost(""))).is_some());
        // The source's own sacrifice, an effect, a granted cost and a reminder.
        assert!(reason("{T}, Sacrifice this artifact: Draw a card.", &cost("sacrifice: true,")).is_none());
        assert!(reason("When this creature enters, sacrifice a land.", "Effect::Sacrifice { .. }").is_none());
        assert!(reason("Create a Food token. (It's an artifact with \"{2}, {T}, Sacrifice this token: You gain 3 life.\")", "").is_none());
        let granted = "Enchanted creature has \"Sacrifice a creature: This creature gets +2/+1 until end of turn.\"";
        assert!(reason(granted, "attached_pt(").is_some());
        assert!(reason(granted, &other(creature)).is_none());
    }

    #[test]
    fn a_block_restriction_for_the_turn_has_to_be_written() {
        let reason = block_this_turn_reason;
        let unblockable = "vec![Effect::CantBeBlocked { target: *id, duration: Duration::EndOfTurn }]";
        let no_block = "vec![Effect::ForbidBlocking { target: *id, duration: Duration::EndOfTurn }]";
        let no_attack = "vec![Effect::ForbidAttacking { target: *id, duration: Duration::EndOfTurn }]";
        let tunneler = "{T}: Target creature with power 2 or less can't be blocked this turn.";
        assert!(reason(tunneler, unblockable).is_none());
        assert!(reason(tunneler, "// GAP: no Effect::CantBeBlocked\nVec::new()")
            .is_some_and(|r| r.contains("Effect::CantBeBlocked {")));
        assert!(reason(tunneler, no_block).is_some());
        let sower = "{2}{R}: Target creature can’t block this turn.";
        assert!(reason(sower, no_block).is_none());
        assert!(reason(sower, no_attack).is_some_and(|r| r.contains("not the block")));
        assert!(reason(sower, unblockable).is_some());
        // The turn before the phrase, and "this combat".
        assert!(reason("Until end of turn, target creature gains haste and can't block.", "Vec::new()").is_some());
        assert!(reason("Whenever this creature attacks alone, it can't be blocked this combat.", unblockable).is_none());
        // Both, for "can't attack or block".
        let both = "{T}: Target creature can't attack or block this turn.";
        assert!(reason(both, &format!("{no_attack} {no_block}")).is_none());
        assert!(reason(both, no_attack).is_some_and(|r| r.contains("both")));
        assert!(reason(both, no_block).is_some());
        // A mass form written for each creature, or as a filtered effect.
        let wave = "Creatures your opponents control can't block this turn.";
        assert!(reason(wave, no_block).is_none());
        assert!(reason(wave, "ContinuousEffect::filtered_cant_block(source, filter, Duration::EndOfTurn)").is_none());
        // An effect the text never names.
        assert!(reason("Target creature gets +2/+0 until end of turn.", no_attack)
            .is_some_and(|r| r.contains("never says")));
        assert!(reason("Target creature gets +2/+0 until end of turn.", unblockable).is_some());
        assert!(reason("Target creature can't attack this turn.", no_attack).is_none());
        // Not this effect: the other side named, a static ability, a condition,
        // a quoted ability, reminder text.
        for says in ["This creature can't be blocked by Walls this turn.",
            "Target creature can't be blocked this turn except by creatures with flying.",
            "{C}: Target creature can't block this creature this turn.",
            "This creature can't be blocked.",
            "Enchanted creature can't block.",
            "This creature can't be blocked as long as defending player controls an Island.",
            "Creature tokens you control gain \"This creature can't block this turn.\"",
            "Skulk (This creature can't be blocked this turn by creatures with greater power.)"] {
            assert!(reason(says, "Vec::new()").is_none(), "{says}");
        }
        // Cards in the catalog.
        assert!(reason(tunneler, include_str!("../../arcana-cards/src/ddt/goblin_tunneler.rs")).is_none());
        assert!(reason(sower, include_str!("../../arcana-cards/src/fdn/sower_of_chaos.rs")).is_none());
        assert!(reason(wave, include_str!("../../arcana-cards/src/one/hazardous_blast.rs")).is_none());
    }

    #[test]
    fn a_static_block_restriction_has_to_be_printed_on_the_card() {
        const W: &str = "Duration::WhileSourceOnBattlefield";
        let reason = |oracle: &str, source: &str| static_block_reason("Vampire Interloper", oracle, source);
        let card = |parts: &str| format!("reg.register(CardDefinition::new(name, chars).with_static(vec![{parts}]))");
        let cant_block = format!("ContinuousEffect::filtered_cant_block(\n    NULL_OBJECT_ID,\n    ObjectFilter::this_object(), {W})");
        let unblockable = format!("ContinuousEffect::conditional_self(NULL_OBJECT_ID, SourceCondition::Always, SelfModification::CantBeBlocked, {W})");
        // On the card itself.
        let interloper = "Flying\nThis creature can’t block.";
        assert!(reason(interloper, &card(&cant_block)).is_none());
        assert!(reason(interloper, "// GAP: no static filtered_cant_block( .with_static(\nreg.register(CardDefinition::new(name, chars))")
            .is_some_and(|r| r.contains("leaves it out") && r.contains("ObjectFilter::this_object()")));
        assert!(reason(interloper, &card(&unblockable)).is_some());
        assert!(reason("Vampire Interloper can't block.", "CardDefinition::new(name, chars)").is_some());
        let infiltrator = "This creature can't be blocked.";
        assert!(reason(infiltrator, &card(&unblockable)).is_none());
        assert!(reason(infiltrator, &card(&cant_block)).is_some_and(|r| r.contains("SelfModification::CantBeBlocked")));
        let mist = "Hexproof, indestructible\nThis creature can't block and can't be blocked.";
        assert!(reason(mist, &card(&format!("{cant_block}, {unblockable}"))).is_none());
        assert!(reason(mist, &card(&cant_block)).is_some());
        assert!(reason(mist, &card(&unblockable)).is_some());
        // Installed by an enters trigger: built, and not a printed static.
        let installed = format!("effect: |_, trig, _| vec![Effect::InstallContinuousEffect {{ effect: {unblockable} }}]");
        let installed_form = || installed.clone();
        assert!(reason(infiltrator, &installed).is_some_and(|r| r.contains("outside `.with_static`")));
        // On what it is attached to.
        let attached = |b: &str| card(&format!("ContinuousEffect::{b}(NULL_OBJECT_ID, {W})"));
        assert!(reason("Enchant creature\nEnchanted creature can't be blocked.", &attached("attached_cant_be_blocked")).is_none());
        assert!(reason("Enchant creature\nEnchanted creature can't be blocked.", &attached("attached_cant_block")).is_some());
        let carapace = "Equipped creature gets +2/+2 and can't block.\nEquip {3}";
        assert!(reason(carapace, &attached("attached_cant_block")).is_none());
        assert!(reason(carapace, &attached("attached_pt")).is_some_and(|r| r.contains("attached_cant_block(")));
        let pacifism = "Enchant creature\nEnchanted creature can't attack or block.";
        assert!(reason(pacifism, &format!("{} {}", attached("attached_cant_attack"), attached("attached_cant_block"))).is_none());
        assert!(reason(pacifism, &attached("attached_cant_attack")).is_some());
        // With the Arrest tail, a keyword, or an ability word in front: read all the same.
        let pair = format!("{} {}", attached("attached_cant_attack"), attached("attached_cant_block"));
        let arrest = "Enchant creature\nEnchanted creature can't attack or block, and its activated abilities can't be activated.";
        assert!(reason(arrest, &pair).is_none());
        assert!(reason(arrest, "CardDefinition::new(name, chars)").is_some_and(|r| r.contains("attached_cant_block(")));
        assert!(reason(arrest, "effect: |_, trig, _| vec![Effect::InstallContinuousEffect { effect: ContinuousEffect::attached_cant_attack(trig.source, W) }, \
            Effect::InstallContinuousEffect { effect: ContinuousEffect::attached_cant_block(trig.source, W) }]")
            .is_some_and(|r| r.contains("outside `.with_static`")));
        let cocoon = "Enchant artifact\nEnchanted artifact can't attack or block, and its activated abilities can't be activated.";
        assert!(reason(cocoon, &pair).is_none());
        assert!(reason(cocoon, &attached("attached_cant_block")).is_some());
        let shackles = "Enchant creature\nEnchanted creature can't block, and its activated abilities can't be activated.\n{S}: Enchanted creature gains defender until end of turn.";
        assert!(reason(shackles, &attached("attached_cant_block")).is_none());
        assert!(reason(shackles, "CardDefinition::new(name, chars)").is_some());
        let fetters = "Enchant permanent\nWhen this Aura enters, you gain 4 life.\nEnchanted permanent can't attack or block, and its activated abilities can't be activated unless they're mana abilities.";
        assert!(reason(fetters, &pair).is_none());
        assert!(reason(fetters, &attached("attached_cant_attack")).is_some());
        let revoke = "Enchant creature\nEnchanted creature can't attack, block, or crew Vehicles.";
        assert!(reason(revoke, &pair).is_none());
        assert!(reason(revoke, "CardDefinition::new(name, chars)").is_some_and(|r| r.contains("attached_cant_")));
        let moonsilver = "Enchant creature\nEnchanted creature can't attack, block, or transform.";
        assert!(reason(moonsilver, &pair).is_none());
        assert!(reason(moonsilver, &attached("attached_cant_block")).is_some());
        let bubble = "Enchant creature\nEnchanted creature can't be blocked and has shroud.";
        assert!(reason(bubble, &attached("attached_cant_be_blocked")).is_none());
        assert!(reason(bubble, &attached("attached_keyword")).is_some_and(|r| r.contains("attached_cant_be_blocked(")));
        let granted = "Enchant creature\nEnchanted creature can't block and has \"{T}: This creature deals 1 damage to any target.\"";
        assert!(reason(granted, &attached("attached_cant_block")).is_none());
        assert!(reason(granted, "CardDefinition::new(name, chars)").is_some());
        let wraith = "Wraith Form — This creature can't be blocked.\nWhenever this creature deals combat damage to a player, draw a card.";
        assert!(reason(wraith, &card(&unblockable)).is_none());
        assert!(reason(wraith, &installed_form()).is_some_and(|r| r.contains("outside `.with_static`")));
        // "Can't attack" alone, on what it is attached to.
        let worship = "Enchant creature\nEnchanted creature can't attack.\n{2}{W}: Return this Aura to its owner's hand.";
        assert!(reason(worship, &attached("attached_cant_attack")).is_none());
        assert!(reason(worship, &attached("attached_cant_block")).is_some_and(|r| r.contains("attached_cant_attack(")));
        assert!(reason(worship, "effect: |_, trig, _| vec![Effect::InstallContinuousEffect { effect: ContinuousEffect::attached_cant_attack(trig.source, W) }]")
            .is_some_and(|r| r.contains("outside `.with_static`")));
        let cagemail = "Enchant creature\nEnchanted creature gets +2/+2 and can't attack.";
        assert!(reason(cagemail, &attached("attached_cant_attack")).is_none());
        assert!(reason(cagemail, &attached("attached_pt")).is_some());
        // On the card itself: the builder that stops both is not this sentence.
        let cant_attack = format!("ContinuousEffect::filtered_cant_attack(NULL_OBJECT_ID, ObjectFilter::this_object(), {W})");
        assert!(reason("This creature can't attack.", &card(&cant_attack)).is_none());
        assert!(reason("This creature can't attack.", &card(&cant_block)).is_some_and(|r| r.contains("filtered_cant_attack(")));
        assert!(reason("This creature can't attack.",
            &card("ContinuousEffect::conditional_self(NULL_OBJECT_ID, SourceCondition::Always, SelfModification::CantAttackOrBlock, W)")).is_some());
        // On a group.
        let moat = "Creatures without flying can't attack.";
        let group = |b: &str| card(&format!("ContinuousEffect::{b}(NULL_OBJECT_ID, filter, {W})"));
        assert!(reason("Untapped creatures can't block.", &group("filtered_cant_block")).is_none());
        assert!(reason(moat, &group("filtered_cant_attack")).is_none());
        assert!(reason(moat, &group("filtered_cant_block")).is_some_and(|r| r.contains("filtered_cant_attack(")));
        assert!(reason(moat, "effect: |_, trig, _| vec![Effect::InstallContinuousEffect { effect: ContinuousEffect::filtered_cant_attack(trig.source, f, W) }]")
            .is_some_and(|r| r.contains("outside `.with_static`")));
        assert!(reason("Untapped creatures can't block.", "CardDefinition::new(name, chars)").is_some());
        let knight = "Creatures your opponents control with counters on them can't attack or block.";
        assert!(reason(knight, &format!("{} {}", group("filtered_cant_attack"), group("filtered_cant_block"))).is_none());
        assert!(reason(knight, &group("filtered_cant_block")).is_some_and(|r| r.contains("filtered_cant_attack(")));
        assert!(reason("Sculptures you control can't attack or block.", &group("filtered_cant_block")).is_some());
        // On a token: the static is on the definition, and one on the card does not count for it.
        let vermin = "When this creature enters, create a 1/1 black Rat creature token with \"This token can't block.\"";
        let token = format!("Effect::CreateToken {{ controller: p, token: TokenDefinition {{ name, abilities: vec![] }}\n    .with_static(vec![{cant_block}]) }}");
        assert!(reason(vermin, &token).is_none());
        assert!(reason(vermin, "Effect::CreateToken { controller: p, token: TokenDefinition { name, abilities: vec![] } }")
            .is_some_and(|r| r.contains("made without it")));
        assert!(reason(vermin, &format!("TokenDefinition {{ name }} {}", card(&cant_block))).is_some());
        // "Can't be blocked" on a token, and a quotation that ends in a comma.
        let pets = "Create two 1/1 blue Fish creature tokens with \"This token can't be blocked.\" Then for each kind of counter among creatures you control, put a counter of that kind on either of those tokens.";
        let fish = format!("TokenDefinition {{ name, abilities: vec![] }}.with_static(vec![{unblockable}])");
        assert!(reason(pets, &fish).is_none());
        assert!(reason(pets, &token).is_some_and(|r| r.contains("SelfModification::CantBeBlocked")));
        let colony = "When this creature dies, create X 1/1 black Rat creature tokens with \"This token can't block,\" where X is the amount of damage dealt to it this turn.";
        assert!(reason(colony, &token).is_none());
        assert!(reason(colony, "TokenDefinition { name, abilities: vec![] }").is_some_and(|r| r.contains("\"this token can't block\"")));
        // A card that never makes the token has left out more than this.
        assert!(reason(vermin, "// GAP: no way to make the Rat\nCardDefinition::new(name, chars)").is_none());
        // Both, each wanted where it is printed.
        let ozox = format!("This creature can't block.\n{vermin}");
        assert!(reason(&ozox, &format!("{token} {}", card(&cant_block))).is_none());
        assert!(reason(&ozox, &token).is_some_and(|r| r.contains("outside `.with_static`")));
        // Not this: a turn, a condition, the other side, a target, a quoted
        // ability that is granted, reminder text, a level.
        for says in ["This creature can't block this turn.",
            "{T}: Target creature can't be blocked this turn.",
            "This creature can't be blocked as long as defending player controls an Island.",
            "This creature can't block unless you control another creature.",
            "This creature can't be blocked by Walls.",
            "Creatures with power less than this creature's power can't block it.",
            "This creature can't be blocked except by creatures with flying.",
            "Whenever this creature attacks, it gets +1/+0. It can't be blocked.",
            "Creatures you control have \"This creature can't block.\"",
            "Skulk (This creature can't be blocked.)",
            "III — Creatures can't block.",
            "Threshold — This creature can't be blocked as long as seven or more cards are in your graveyard.",
            "Enchanted creature can't block and has first strike and trample as long as it's red.",
            "It can't block and has \"0: Draw a card.\"",
            "This creature can't attack alone.",
            "Creatures with power 2 or less can't attack you.",
            "This creature can't attack unless defending player controls an Island.",
            "Enchanted creature is a Turtle with base power and toughness 0/1. It can't attack and loses all abilities.",
            "Target creature can't attack this turn.",
            "Level up {1}\nLEVEL 3+\nThis creature can't be blocked."] {
            assert!(reason(says, "CardDefinition::new(name, chars)").is_none(), "{says}");
        }
        // Cards in the catalog.
        let catalog = |name: &str, oracle: &str, source: &str| static_block_reason(name, oracle, source);
        assert!(catalog("Vampire Interloper", interloper, include_str!("../../arcana-cards/src/fdn/vampire_interloper.rs")).is_none());
        assert!(catalog("Voracious Vermin", vermin, include_str!("../../arcana-cards/src/woe/voracious_vermin.rs")).is_none());
        assert!(catalog("Copper Carapace", carapace, include_str!("../../arcana-cards/src/mm2/copper_carapace.rs")).is_none());
        assert!(catalog("Kulrath Knight", knight, include_str!("../../arcana-cards/src/ecc/kulrath_knight.rs")).is_none());
        assert!(catalog("Arrest", arrest, include_str!("../../arcana-cards/src/mm2/arrest.rs")).is_none());
        assert!(catalog("Stasis Cocoon", cocoon, include_str!("../../arcana-cards/src/s5dn/stasis_cocoon.rs")).is_none());
        assert!(catalog("Gelid Shackles", shackles, include_str!("../../arcana-cards/src/csp/gelid_shackles.rs")).is_none());
        assert!(catalog("Protective Bubble", bubble, include_str!("../../arcana-cards/src/lrw/protective_bubble.rs")).is_none());
        assert!(catalog("Canoptek Wraith", wraith, include_str!("../../arcana-cards/src/s40k/canoptek_wraith.rs")).is_none());
        assert!(catalog("Faith's Fetters", fetters, include_str!("../../arcana-cards/src/rvr/faith_s_fetters.rs")).is_none());
        assert!(catalog("Revoke Privileges", revoke, include_str!("../../arcana-cards/src/kld/revoke_privileges.rs")).is_none());
        assert!(catalog("Cagemail", cagemail, include_str!("../../arcana-cards/src/jud/cagemail.rs")).is_none());
        assert!(catalog("Moat", moat, include_str!("../../arcana-cards/src/me1/moat.rs")).is_none());
    }

    /// "When you cast this spell" is the spell's own cast, from the stack.
    #[test]
    fn a_cast_trigger_is_the_spells_own_cast_from_the_stack() {
        const OWN: &str = "TriggerCondition::Custom(script::is_own_cast)";
        let card = |condition: &str, zone: &str| format!(
            "reg.register(CardDefinition::new(name, chars)\n            .with_triggered_ability(TriggeredAbilityDef {{\n                \
             id: 1,\n                trigger_condition: {condition},\n                effect: f,\n                \
             trigger_zones: vec![Zone::{zone}],\n            }}))");
        let draws = "When you cast this spell, draw two cards.\nFlying";
        assert!(cast_trigger_reason("Nulldrifter", draws, &card(OWN, "Stack")).is_none());
        assert!(cast_trigger_reason("Nulldrifter", draws, &card("TriggerCondition::SelfEntersBattlefield", "Battlefield"))
            .is_some_and(|r| r.starts_with("layer-3 cast-trigger:") && r.contains("has no trigger for its own cast")));
        assert!(cast_trigger_reason("Nulldrifter", draws, "reg.register(CardDefinition::new(name, chars))").is_some());
        // "Whenever you cast a spell", from the stack, also answers the next spell.
        let watcher = card("TriggerCondition::SpellCast {\n                    filter: None,\n                    caster: ControllerConstraint::You,\n                }", "Stack");
        assert!(cast_trigger_reason("Wretched Gryff", "Emerge {5}{U}\nWhen you cast this spell, draw a card.\nFlying", &watcher)
            .is_some_and(|r| r.contains("TriggerCondition::SpellCast")));
        // The condition in a comment does not count.
        assert!(cast_trigger_reason("Nulldrifter", draws, &format!("// {OWN} from Zone::Stack\n{}",
            card("TriggerCondition::SelfEntersBattlefield", "Battlefield"))).is_some());
        // By name, with a comma in it, after an ability word, and with a rider.
        for (name, oracle) in [
            ("Taught by Surrak", "Enchant creature\nWhen you cast Taught by Surrak, draw a card."),
            ("Emrakul, the Aeons Torn", "When you cast Emrakul, take an extra turn after this one."),
            ("Rory Williams", "The Last Centurion — When you cast this spell from anywhere other than exile, exile it with three time counters on it."),
            ("Titans' Vanguard", "When you cast this spell and whenever this creature attacks, put a +1/+1 counter on each colorless creature you control."),
            ("Scourge of the Skyclaves", "Kicker {4}{B}\nWhen you cast this spell, if it was kicked, each player loses half their life, rounded up."),
        ] {
            assert!(cast_trigger_reason(name, oracle, &card(OWN, "Stack")).is_none(), "{name}");
            assert!(cast_trigger_reason(name, oracle, &card("TriggerCondition::SelfAttacks", "Battlefield")).is_some(), "{name}");
        }
        // Not the card's own sentence: reminder text, an ability it grants, another spell.
        let enters = card("TriggerCondition::SelfEntersBattlefield", "Battlefield");
        for oracle in [
            "Cascade (When you cast this spell, exile cards from the top of your library until you exile a nonland card that costs less.)",
            "Storm (When you cast this spell, copy it for each spell cast before it this turn.)",
            "When this creature enters, target opponent reveals their hand. That card perpetually gains \"When you cast this spell, each opponent draws a card and gains 3 life.\"",
            "Whenever you cast a spell, draw a card.",
            "When you cast your next spell this turn, copy it.",
        ] {
            assert!(cast_trigger_reason("Wingbright Thief", oracle, &enters).is_none(), "{oracle}");
        }
        // The catalog's own files.
        assert!(cast_trigger_reason("Nulldrifter", draws,
            include_str!("../../arcana-cards/src/mh3/nulldrifter.rs")).is_none());
        assert!(cast_trigger_reason("Ruin Processor",
            "When you cast this spell, you may put a card an opponent owns from exile into that player's graveyard. If you do, you gain 5 life.",
            include_str!("../../arcana-cards/src/bfz/ruin_processor.rs")).is_some());
    }


    /// "At end of combat" is a delayed ability for the end of combat step, and
    /// "attacked or blocked this combat" asks about this combat.
    #[test]
    fn at_end_of_combat_is_scheduled_for_the_end_of_combat() {
        let reason = end_of_combat_reason;
        let card = |when: &str| format!(
            "fn f(_s: &GameState, trig: &PendingTrigger, _r: &CardRegistry) -> Vec<Effect> {{\n    \
             vec![Effect::DelayedAction {{\n        source: trig.source,\n        controller: trig.controller,\n        \
             when: DelayedWhen::{when},\n        action: DelayedAction::Sacrifice,\n    }}]\n}}");
        let fog = "Flying\nWhen this creature attacks or blocks, sacrifice it at end of combat.";
        assert!(reason(fog, &card("NextEndOfCombat")).is_none());
        assert!(reason(fog, &card("NextEndStep"))
            .is_some_and(|r| r.starts_with("layer-3 end-of-combat:") && r.contains("next end step")));
        assert!(reason(fog, "vec![Effect::SacrificePermanent { target: trig.source }]")
            .is_some_and(|r| r.contains("has no delayed ability for the end of combat")));
        // The timing named in a comment only is not the card's.
        assert!(reason(fog, &format!("// DelayedWhen::NextEndOfCombat\n{}", card("NextEndStep"))).is_some());
        // The token that is exiled then carries its own delayed ability.
        let geist = "Whenever Geist of Saint Traft attacks, create a 4/4 white Angel creature token with flying \
            that's tapped and attacking. Exile that token at end of combat.";
        assert!(reason(geist, "vec![Effect::CreateTokenTappedAttackingExileEoc { source, controller, token, supertypes }]").is_none());
        assert!(reason(geist, "vec![Effect::CreateTokenTappedAttacking { controller, token }]").is_some());
        // So does the token that is sacrificed then.
        let trebuchet = "Whenever one or more Goblins and/or Orcs you control attack, create a 2/1 colorless \
            Construct artifact creature token with flying named Ballistic Boulder that's tapped and attacking. \
            Sacrifice that token at end of combat.";
        assert!(reason(trebuchet, "vec![Effect::CreateTokenAttackingSacEoc { source, controller, token, tapped: true }]").is_none());
        assert!(reason(trebuchet, "vec![Effect::CreateTokenSacEot { controller, token }]").is_some());
        // An "at end of combat" trigger is not a delayed ability; its "if" is about this combat.
        let beast = "At end of combat, if this creature attacked or blocked this combat, remove a +1/+0 counter from it.";
        let trigger = |iff: &str| format!("trigger_condition: TriggerCondition::StepBegins {{ step: Step::EndCombat, \
            whose: ControllerConstraint::Any }},\n intervening_if: {iff},");
        assert!(reason(beast, &format!("{}\nfn fought(s: &GameState, src: ObjectId, _y: PlayerId, _r: &CardRegistry) -> bool {{ \
            conditions::source_attacked_or_blocked_this_combat(s, src) }}", trigger("Some(fought)"))).is_none());
        assert!(reason(beast, &trigger("None")).is_some_and(|r| r.contains("this combat")));
        assert!(reason(beast, &format!("{}\nfn fought(s: &GameState, src: ObjectId, _y: PlayerId, _r: &CardRegistry) -> bool {{ \
            conditions::source_attacked_this_turn(s, src) }}", trigger("Some(fought)"))).is_some());
        assert!(reason("Raid — At end of combat on your turn, if you attacked this turn, create a Treasure token.",
            &trigger("Some(raided)")).is_none());
        // Reminder text, an ability in quotes, and a duration are not this.
        for says in [
            "Myriad (Whenever this creature attacks, you may create a token copy. Exile the tokens at end of combat.)",
            "Decayed (This creature can't block. When it attacks, sacrifice it at end of combat.)",
            "Enchanted creature has \"Whenever this creature attacks, create a 4/4 white Spirit creature token with \
             flying that's tapped and attacking. Sacrifice that token at end of combat.\"",
            "Target creature gets +3/+3 until end of combat.",
        ] {
            assert!(reason(says, "CardDefinition::new(name, chars)").is_none(), "{says}");
        }
        // The catalog's own files.
        assert!(reason(fog, include_str!("../../arcana-cards/src/s10e/fog_elemental.rs")).is_none());
        assert!(reason(beast, include_str!("../../arcana-cards/src/me1/clockwork_beast.rs")).is_none());
        assert!(reason("When enchanted creature attacks, return it and this Aura to their owners' hands at end of combat.",
            include_str!("../../arcana-cards/src/sth/contempt.rs")).is_none());
        // Not written: nothing records the creatures a creature blocked this turn.
        assert!(reason("When this creature blocks, at end of combat, destroy it and all creatures it blocked this turn.",
            include_str!("../../arcana-cards/src/tsb/defiant_vanguard.rs")).is_some());
    }

    /// "Put into a graveyard from the battlefield" has its own condition, and
    /// `SelfDies` on a card that is not a creature never fires.
    #[test]
    fn a_graveyard_trigger_has_to_use_its_own_condition() {
        const NEW: &str = "TriggerCondition::SelfPutIntoGraveyardFromBattlefield";
        let card = |types: &str, condition: &str| format!(
            "let chars = Characteristics {{\n        name,\n        types: {types},\n        ..Default::default()\n    }};\n\
             reg.register(CardDefinition::new(name, chars)\n            .with_triggered_ability(TriggeredAbilityDef {{\n                \
             id: 1,\n                trigger_condition: {condition},\n                effect: f,\n            }}))");
        let artifact = |condition: &str| card("TypeLine::ARTIFACT.into()", condition);
        let reason = |name: &str, oracle: &str, source: &str| graveyard_trigger_reason(name, oracle, source);

        // The card itself.
        let well = "When this artifact enters or is put into a graveyard from the battlefield, draw a card.";
        assert!(reason("Ichor Wellspring", well, &artifact(NEW)).is_none());
        assert!(reason("Ichor Wellspring", well, &artifact("TriggerCondition::SelfDies"))
            .is_some_and(|r| r.contains("writes it as `TriggerCondition::SelfDies`")));
        assert!(reason("Ichor Wellspring", well, &artifact("TriggerCondition::SelfEntersBattlefield"))
            .is_some_and(|r| r.contains("has no trigger with that condition")));
        let chill = "Enchant creature\nWhen this Aura is put into a graveyard from the battlefield, you may pay {1}. If you do, scry 1, then draw a card.";
        assert!(reason("Bitter Chill", chill, &artifact("TriggerCondition::SelfLeavesBattlefield"))
            .is_some_and(|r| r.contains("also fires on exile")));
        let flagstones = "{T}: Add {W}.\nWhen Flagstones of Trokair is put into a graveyard from the battlefield, you may search your library for a Plains card, put it onto the battlefield tapped, then shuffle.";
        assert!(reason("Flagstones of Trokair", flagstones, &card("TypeLine::LAND.into()", "TriggerCondition::SelfDies")).is_some());
        assert!(reason("Flagstones of Trokair", flagstones, &card("TypeLine::LAND.into()", NEW)).is_none());
        let eye = "{T}: Add {C}.\nWhen Gods' Eye is put into a graveyard from the battlefield, create a 1/1 colorless Spirit creature token.";
        assert!(reason("Gods' Eye, Gate to the Reikai", eye, &card("TypeLine::LAND.into()", "TriggerCondition::SelfDies")).is_some());
        // A comment that names the condition is not the condition.
        assert!(reason("Ichor Wellspring", well, &format!("// trigger_condition: {NEW}\n{}", artifact("TriggerCondition::SelfDies"))).is_some());

        // The artifact or land an Aura is on.
        let harvest = "Enchant artifact\nWhen enchanted artifact is put into a graveyard, you gain 6 life.";
        let hosted = |inner: &str| artifact(&format!("TriggerCondition::AttachedCreatureDoes {{ condition: Box::new({inner}) }}"));
        assert!(reason("Viridian Harvest", harvest, &hosted(NEW)).is_none());
        assert!(reason("Viridian Harvest", harvest, &hosted("TriggerCondition::SelfDies"))
            .is_some_and(|r| r.contains("an artifact does not die")));
        // "When enchanted creature dies" is a death.
        assert!(reason("Dying Wish", "Enchant creature you control\nWhen enchanted creature dies, target player loses X life.",
            &hosted("TriggerCondition::SelfDies")).is_none());

        // `SelfDies` on a card that is not a creature, whatever it prints.
        let warship = "When this Vehicle dies, create a Clue token.\nCrew 2";
        assert!(reason("Fire Nation Warship", warship, &artifact("TriggerCondition::SelfDies"))
            .is_some_and(|r| r.contains("is not a creature")));
        assert!(reason("Fire Nation Warship", warship, &artifact(NEW)).is_none());
        for types in ["TypeLine::CREATURE.into()", "TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE)", "TypeLine::PLANESWALKER.into()"] {
            assert!(reason("Doomed Traveler", "When this creature dies, create a 1/1 white Spirit creature token with flying.",
                &card(types, "TriggerCondition::SelfDies")).is_none(), "{types}");
        }
        // A token's types do not make the card a creature.
        let token = "TokenDefinition {\n        types: TypeLine::CREATURE.into(),\n    };\n";
        assert!(reason("Fire Nation Warship", warship, &format!("{}{token}", artifact("TriggerCondition::SelfDies"))).is_some());

        // Not the card's own ability: a token's, and one granted for the turn.
        let garruk = "let chars = Characteristics {\n        types: TypeLine::PLANESWALKER.into(),\n    };\n\
            TokenDefinition {\n        types: TypeLine::CREATURE.into(),\n        abilities: vec![TriggeredAbilityDef {\n            id: 1,\n            trigger_condition: TriggerCondition::SelfDies,\n        }],\n    }";
        assert!(reason("Garruk, Cursed Huntsman", "0: Create two 2/2 black and green Wolf creature tokens with \"When this token dies, put a loyalty counter on each Garruk you control.\"", garruk).is_none());
        let showstopper = "let chars = Characteristics {\n        types: TypeLine::INSTANT.into(),\n    };\n\
            let ability = TriggeredAbilityDef {\n        id: GRANTED_TRIGGER_ID_BASE + 1,\n        trigger_condition: TriggerCondition::SelfDies,\n    };";
        assert!(reason("Showstopper", "Until end of turn, creatures you control gain \"When this creature dies, it deals 2 damage to target creature an opponent controls.\"", showstopper).is_none());

        // Not read: an ability in quotes, a wider subject, another graveyard.
        let none = artifact("TriggerCondition::SelfEntersBattlefield");
        for oracle in [
            "It gains \"When this permanent is put into a graveyard from the battlefield, exile it and you gain 2 life.\"",
            "Whenever this artifact or another nontoken artifact you control is put into a graveyard from the battlefield, create a tapped Powerstone token.",
            "Whenever an artifact is put into a graveyard from the battlefield, you may draw a card.",
            "When this creature is put into your graveyard from the battlefield, you may return it to your hand.",
            "When this creature leaves the battlefield, sacrifice a land.",
        ] {
            assert!(reason("Test Card", oracle, &none).is_none(), "{oracle}");
        }

        // Cards in the catalog.
        assert!(reason("Ichor Wellspring", well, include_str!("../../arcana-cards/src/c21/ichor_wellspring.rs")).is_none());
        assert!(reason("Flagstones of Trokair", flagstones, include_str!("../../arcana-cards/src/tsr/flagstones_of_trokair.rs")).is_none());
        assert!(reason("Viridian Harvest", harvest, include_str!("../../arcana-cards/src/nph/viridian_harvest.rs")).is_none());
        assert!(reason("Bitter Chill", chill, include_str!("../../arcana-cards/src/woe/bitter_chill.rs")).is_none());
        let rancor = "Enchant creature\nEnchanted creature gets +2/+0 and has trample.\nWhen this Aura is put into a graveyard from the battlefield, return it to its owner's hand.";
        assert!(reason("Rancor", rancor, include_str!("../../arcana-cards/src/s2x2/rancor.rs")).is_none());
    }

    /// `this_object()` in a "can't block" static does not clear a damage
    /// trigger that is open to any source.
    #[test]
    fn a_cant_block_static_does_not_name_the_damage_source() {
        let oracle = "This creature can't block.\nWhenever this creature deals combat damage to a player, draw a card.";
        let open = "TriggerCondition::DamageDealt { source_filter: ObjectFilter::creature(), combat_only: true }";
        let stat = "ContinuousEffect::filtered_cant_block(\n    NULL_OBJECT_ID,\n    ObjectFilter::this_object(), W)";
        assert!(damage_source_reason("Thief", oracle, &format!("{open} {stat}")).is_some());
        let own = "TriggerCondition::DamageDealt { source_filter: ObjectFilter::this_object(), combat_only: true }";
        assert!(damage_source_reason("Thief", oracle, &format!("{own} {stat}")).is_none());
    }

    #[test]
    fn control_until_end_of_turn_has_to_be_given() {
        let reason = control_for_the_turn_reason;
        let eot = "Effect::ChangeControlEot { target: *id, new_controller: entry.controller }";
        let threaten = "Untap target creature and gain control of it until end of turn.";
        assert!(reason(threaten, eot).is_none());
        assert!(reason(threaten, "// GAP: no Effect::ChangeControlEot { }\nEffect::Untap { target: *id }")
            .is_some_and(|r| r.contains("gives none")));
        assert!(reason(threaten, "Effect::ChangeControl { target: *id, new_controller: p }")
            .is_some_and(|r| r.contains("for good")));
        for says in ["Until end of turn, you gain control of target creature and it gains haste.",
            "You may have that player gain control of Slicer until end of turn."] {
            assert!(reason(says, "").is_some(), "{says}");
        }
        // A card in the catalog, and texts that say something else.
        assert!(reason(threaten, include_str!("../../arcana-cards/src/s10e/threaten.rs")).is_none());
        for other in ["Gain control of target creature. It gains haste until end of turn.",
            "Gain control of target creature for as long as you control this creature.",
            "Until end of turn, each Vampire you control gains \"{T}: Gain control of target creature.\""] {
            assert!(reason(other, "").is_none(), "{other}");
        }
    }

    #[test]
    fn once_each_turn_counts_what_the_oracle_counts() {
        let reason = once_each_turn_reason;
        let action = "Whenever you gain life, you may draw a card. Do this only once each turn.";
        let trigger = "Whenever you gain life, draw a card. This ability triggers only once each turn.";
        let done = "frequency: TriggerFrequency::DoOncePerTurn, vec![Effect::May { player }]";
        let fired = "frequency: TriggerFrequency::OncePerTurn, vec![Effect::May { player }]";
        assert!(reason(action, done).is_none());
        assert!(reason(trigger, fired).is_none());
        assert!(reason(action, fired).is_some_and(|r| r.contains("but the card does not")));
        assert!(reason(trigger, done).is_some_and(|r| r.contains("but the oracle does not")));
        let unasked = "// no Effect::May {\nfrequency: TriggerFrequency::DoOncePerTurn, vec![Effect::DrawCards { player }]";
        assert!(reason(action, unasked).is_some_and(|r| r.contains("never asks")));
        // A card in the catalog, and one that says neither.
        assert!(reason(action, include_str!("../../arcana-cards/src/mh2/nykthos_paragon.rs")).is_none());
        assert!(reason("Draw a card.", "TriggerFrequency::EachTime").is_none());
    }

    #[test]
    fn a_permanent_card_has_to_be_asked_for() {
        let spiral = "Return target permanent card from your graveyard to your hand.";
        let card = |filter: &str| format!(
            "TargetFilter::Card {{ zone: Zone::Graveyard(0), filter: {filter} }}");
        assert!(permanent_card_reason(spiral, &card("ObjectFilter::new()")).is_some());
        assert!(permanent_card_reason(spiral, &card("ObjectFilter::permanent()")).is_none());
        let rebel = "Search your library for a Rebel permanent card, put it onto the battlefield.";
        let tutor = |more: &str| format!(
            "Effect::TutorToBattlefield {{ filter: script::subtype_filter(reg, \"Rebel\"){more} }}");
        assert!(permanent_card_reason(rebel, &tutor("")).is_some());
        assert!(permanent_card_reason(rebel, &tutor(".permanent_card()")).is_none());
        // Any card, and a permanent on the battlefield.
        assert!(permanent_card_reason("Return target card from your graveyard to your hand.",
            &card("ObjectFilter::new()")).is_none());
        assert!(permanent_card_reason("Destroy target permanent.", "TargetFilter::Permanent").is_none());
        assert!(permanent_card_reason("Copy target spell. (A copy of a permanent spell becomes a token.)",
            "TargetFilter::Spell(ObjectFilter::new())").is_none());
    }

    #[test]
    fn every_shape_with_rules_text_is_held_to_building_an_effect() {
        use PromptShape as S;
        let effectless = "pub fn register(reg: &mut CardRegistry) -> CardId {\n    \
            reg.register(CardDefinition::new(name, chars))\n}\n";
        let held = |shape: S| stub_reason(Some(shape.name()), effectless).is_some();
        assert!(held(S::Planeswalker), "control: a shape the gate always listed");
        assert!(!held(S::VanillaCreature), "control: a shape with no rules text");
        assert!(!held(S::FrenchVanillaCreature), "control: keywords only");
        let missed: Vec<S> = [
            S::ActivatedAbilityCreature, S::AdventureCreature, S::ModalDfcCreature,
            S::TransformCreature, S::Saga, S::ClassEnchantment, S::Battle,
        ].into_iter().filter(|s| !held(*s)).collect();
        assert!(missed.is_empty(), "an effectless card passes as these shapes: {missed:?}");
        // The one rule serves both checks that ask it.
        for shape in S::ALL {
            assert_eq!(shape_requires_effect(Some(shape.name())), shape.requires_effect());
        }
    }

    /// A row whose shape this build cannot read is held, and a row that
    /// was never given a shape is not.
    #[test]
    fn a_shape_name_this_build_cannot_read_is_held() {
        let effectless = "pub fn register(reg: &mut CardRegistry) -> CardId { todo!() }";
        let reason = stub_reason(Some("ShapeFromAnotherBuild"), effectless)
            .expect("an unreadable shape is held");
        assert!(reason.contains("ShapeFromAnotherBuild"), "{reason}");
        assert!(stub_reason(None, effectless).is_none());
    }

    const STUB_SPELL: &str = r#"
        //! Duress — {B} sorcery.
        fn resolve(_: &GameState, _: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
            // GAP: needs Effect::DiscardChosen — hand manipulation not in API
            Vec::new()
        }
    "#;

    const REAL_SPELL: &str = r#"
        fn resolve(_: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
            vec![Effect::DrawCards { player: e.controller, count: 1 }]
        }
    "#;

    const DYN_LITERAL: &str = r#"
        fn resolve(state: &GameState, e: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
            // GAP: number-of-Gates scaling
            vec![Effect::DealDamage { source: e.source, target: dt, amount: 1 }]
        }
    "#;
    const DYN_SCRIPTED: &str = r#"
        fn resolve(state: &GameState, e: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
            let n = script::count_matching(state, &ObjectFilter::creature(), e.controller);
            vec![Effect::DrawCards { player: e.controller, count: n }]
        }
    "#;

    #[test]
    fn a_two_type_token_named_for_one_type_is_flagged() {
        let oracle = "When this creature enters, create two 1/1 white Human Soldier creature tokens.";
        let one = r#"
            let soldier = reg.interner().lookup("Soldier").unwrap();
            let human = reg.interner().lookup("Human").unwrap();
            // a "Human Soldier" in a comment does not count
            TokenDefinition { name: soldier, .. }
        "#;
        let reason = token_name_reason(oracle, one).expect("flagged");
        assert!(reason.contains("\"Human Soldier\""), "{reason}");
        let whole = r#"
            let _ = reg.interner_mut().intern("Human Soldier");
            TokenDefinition { name: reg.interner().lookup("Human Soldier").unwrap(), .. }
        "#;
        assert_eq!(token_name_reason(oracle, whole), None);
    }

    const OPEN_TRIGGER: &str = r#"
        trigger_condition: TriggerCondition::DamageDealt {
            // ObjectFilter::this_object() in a comment does not count
            source_filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            target_filter: TargetFilter::Player,
            combat_only: true,
        },
    "#;
    const OWN_TRIGGER: &str = r#"
        trigger_condition: TriggerCondition::DamageDealt {
            source_filter: ObjectFilter::this_object(),
            target_filter: TargetFilter::Player,
            combat_only: true,
        },
    "#;
    const HOST_TRIGGER: &str = r#"
        trigger_condition: TriggerCondition::AttachedCreatureDoes {
            condition: Box::new(TriggerCondition::DamageDealt {
                source_filter: ObjectFilter::this_object(),
                target_filter: TargetFilter::Player,
                combat_only: true,
            }),
        },
    "#;

    #[test]
    fn a_card_s_own_damage_trigger_left_open_is_flagged() {
        for (name, oracle) in [
            ("Thieving Magpie", "Flying\nWhenever this creature deals damage to an opponent, draw a card."),
            ("Ragavan, Nimble Pilferer", "Whenever Ragavan deals combat damage to a player, create a Treasure token."),
            ("Krydle of Baldur's Gate", "Whenever Krydle deals combat damage to a player, that player loses 1 life."),
            ("Tomebound Lich", "Whenever this creature enters or deals combat damage to a player, draw a card."),
        ] {
            let reason = damage_source_reason(name, oracle, OPEN_TRIGGER)
                .unwrap_or_else(|| panic!("{name} flagged"));
            assert!(reason.starts_with("layer-3 damage-source"), "{reason}");
            assert_eq!(damage_source_reason(name, oracle, OWN_TRIGGER), None, "{name}");
        }
    }

    #[test]
    fn a_host_s_damage_trigger_needs_the_attachment_wrapper() {
        let oracle = "Whenever equipped creature deals combat damage to a player, you may draw two cards.\nEquip {1}";
        assert!(damage_source_reason("Mask of Memory", oracle, OPEN_TRIGGER).is_some());
        // Its own source is the Equipment, which deals no damage.
        assert!(damage_source_reason("Mask of Memory", oracle, OWN_TRIGGER).is_some());
        assert_eq!(damage_source_reason("Mask of Memory", oracle, HOST_TRIGGER), None);
    }

    #[test]
    fn the_damage_source_gate_asks_only_cards_that_name_themselves() {
        for (name, oracle) in [
            ("Coastal Piracy", "Whenever a creature you control deals combat damage to an opponent, you may draw a card."),
            ("Azor's Elocutors", "Whenever a source deals damage to you, remove a filibuster counter from this creature."),
            ("Tyranid Harridan", "Whenever this creature or another Tyranid you control deals combat damage to a player, draw a card."),
            ("War Elemental", "Whenever an opponent is dealt damage, put that many +1/+1 counters on this creature."),
            ("Fear of Burning Alive", "When this creature enters, it deals 4 damage to each opponent."),
        ] {
            assert_eq!(damage_source_reason(name, oracle, OPEN_TRIGGER), None, "{name}");
        }
        // A card that builds no damage trigger is not asked.
        assert_eq!(
            damage_source_reason("Thieving Magpie", "Whenever this creature deals damage to an opponent, draw a card.", "fn f() {}"),
            None,
        );
    }

    #[test]
    fn the_token_name_gate_reads_only_two_type_unnamed_tokens() {
        let built = r#"TokenDefinition { name: soldier, .. }"#;
        for oracle in [
            "Create a 1/1 white Soldier creature token.",
            "Create a 1/1 colorless Thopter artifact creature token with flying.",
            "Create a 1/1 black Zombie Goblin creature token named Festering Goblin.",
            "When this creature dies, create Tuktuk the Returned, a legendary 5/5 colorless Goblin Golem artifact creature token.",
            "Create a Treasure token.",
            "Draw a card.",
        ] {
            assert_eq!(token_name_reason(oracle, built), None, "{oracle}");
        }
        assert_eq!(
            printed_token_types(
                "Create a 3/3 colorless Phyrexian Golem artifact creature token. \
                 Create X 1/1 green and white Elf Warrior creature tokens, where X is two. \
                 (Create a 0/1 Eldrazi Spawn creature token.)"
            ),
            vec!["Phyrexian Golem".to_string(), "Elf Warrior".to_string()],
        );
        // A card that only speaks of such tokens builds none.
        assert_eq!(
            token_name_reason("Eldrazi Scion creature tokens you control have haste.", "fn f() {}"),
            None,
        );
    }

    #[test]
    fn dynamic_oracle_with_literal_resolver_is_flagged() {
        // "deal X damage to each creature, where X is the number of Gates"
        let r = dynamic_literal_reason(
            Some("SingleEffectSpell"),
            "deals X damage to each creature, where X is the number of Gates you control",
            DYN_LITERAL);
        assert!(r.is_some(), "literal-for-dynamic must be flagged");
    }

    #[test]
    fn dynamic_oracle_with_script_resolver_passes() {
        assert!(dynamic_literal_reason(
            Some("SingleEffectSpell"),
            "Draw a card for each creature you control.",
            DYN_SCRIPTED).is_none());
    }

    #[test]
    fn nondynamic_oracle_never_flagged() {
        // "equal to" here is a filter, not a computed amount.
        assert!(dynamic_literal_reason(
            Some("SingleEffectSpell"),
            "Destroy target creature with power equal to 2.",
            DYN_LITERAL).is_none());
        // Non-effect shapes are exempt.
        assert!(dynamic_literal_reason(
            Some("FrenchVanillaCreature"),
            "Draw a card for each Forest you control.",
            DYN_LITERAL).is_none());
    }

    #[test]
    fn attack_tax_clears_dynamic_for_each_attacker() {
        // Ghostly Prison / Propaganda: "pays {2} for each creature that's
        // attacking you" — the "for each" is the attacker count, charged
        // engine-side per attacker, so a literal generic is correct.
        let src = r#"fn etb_install(_s:&GameState,trig:&PendingTrigger,_r:&CardRegistry)->Vec<Effect>{
            vec![Effect::InstallContinuousEffect{ effect:
                ContinuousEffect::attack_tax(trig.source, 2, Duration::WhileSourceOnBattlefield) }]}"#;
        assert!(dynamic_literal_reason(
            Some("StaticEnchantment"),
            "Creatures can't attack you unless their controller pays {2} for each creature they control that's attacking you.",
            src).is_none());
    }

    #[test]
    fn per_match_builder_clears_dynamic_for_each() {
        // Hold the Gates: "+0/+1 for each Gate you control" — the "for each"
        // is the count_filter, multiplied engine-side, so a literal per-match
        // P/T is correct (no script:: amount needed).
        let src = r#"fn etb(_s:&GameState,trig:&PendingTrigger,_r:&CardRegistry)->Vec<Effect>{
            vec![Effect::InstallContinuousEffect{ effect:
                ContinuousEffect::filtered_pump_per_match(trig.source, you, gates, 0, 1,
                    Duration::WhileSourceOnBattlefield) }]}"#;
        assert!(dynamic_literal_reason(
            Some("StaticEnchantment"),
            "Creatures you control get +0/+1 for each Gate you control.",
            src).is_none());
    }

    #[test]
    fn self_pt_cda_builders_clear_dynamic() {
        // "*/* = number of creatures you control" — the count lives in the
        // self_pt_from_match builder (Layer-7a CDA), so a literal-free install
        // is correct, not a hardcoded placeholder.
        let from_match = r#"fn install(_s:&GameState,t:&PendingTrigger,reg:&CardRegistry)->Vec<Effect>{
            vec![Effect::InstallContinuousEffect{ effect:
                ContinuousEffect::self_pt_from_match(t.source,
                    ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    Duration::WhileSourceOnBattlefield) }]}"#;
        assert!(dynamic_literal_reason(
            Some("MultiAbilityCreature"),
            "Trapsmith's power and toughness are each equal to the number of creatures you control.",
            from_match).is_none());
        // self_pt_cda with an inline (no-script) compute is equally sanctioned.
        let cda = r#"fn install(_s:&GameState,t:&PendingTrigger,_r:&CardRegistry)->Vec<Effect>{
            vec![Effect::InstallContinuousEffect{ effect:
                ContinuousEffect::self_pt_cda(t.source, life_pt,
                    Duration::WhileSourceOnBattlefield) }]}"#;
        assert!(dynamic_literal_reason(
            Some("MultiAbilityCreature"),
            "Avatar's power and toughness are each equal to your life total.",
            cda).is_none());
        // self_pt_from_sum: the counts are in its terms and the number is the
        // card's own (A1.5gb).
        let sum = r#"pub fn register(reg: &mut CardRegistry) -> CardId {
            let star = vec![ContinuousEffect::self_pt_from_sum(NULL_OBJECT_ID, 0,
                vec![StarTerm::Matching(vec![
                    ObjectFilter::permanent().with_subtype_sym(spirit).controlled_by(ControllerConstraint::You),
                    ObjectFilter::permanent().with_types(TypeLine::ENCHANTMENT.into()).controlled_by(ControllerConstraint::You),
                ])],
                Duration::WhileSourceOnBattlefield)];
            reg.register(CardDefinition::new(name, chars).with_static(star)) }"#;
        let katilda = "Katilda's power and toughness are each equal to the number of permanents you control that are Spirits and/or enchantments.";
        assert!(dynamic_literal_reason(Some("MultiAbilityCreature"), katilda, sum).is_none());
        // The same card with a number where the count belongs is still caught.
        let number = r#"pub fn register(reg: &mut CardRegistry) -> CardId {
            reg.register(CardDefinition::new(name, chars)) }"#;
        assert!(dynamic_literal_reason(Some("MultiAbilityCreature"), katilda, number).is_some());
    }

    #[test]
    fn x_value_resolver_clears_dynamic() {
        let src = r#"fn resolve(_:&GameState,e:&StackEntry,_:&CardRegistry)->Vec<Effect>{
            vec![Effect::DealDamage{source:e.source,target:dt,amount:e.x_value.unwrap_or(0)}]}"#;
        assert!(dynamic_literal_reason(
            Some("SingleEffectSpell"),
            "X is the number of cards in your hand.", src).is_none());
    }

    #[test]
    fn stub_spell_is_flagged() {
        assert!(stub_reason(Some("SingleEffectSpell"), STUB_SPELL).is_some());
    }

    #[test]
    fn real_spell_passes() {
        assert!(stub_reason(Some("SingleEffectSpell"), REAL_SPELL).is_none());
    }

    #[test]
    fn comment_mentioning_effect_does_not_rescue_a_stub() {
        let src = "fn resolve() -> Vec<Effect> { /* Effect::Foo */ Vec::new() }";
        assert!(stub_reason(Some("TriggeredAbilityCreature"), src).is_some());
    }

    #[test]
    fn wave1_shapes_require_effects() {
        // A stub resolver on any Wave-1 shape is flagged …
        for shape in ["TriggeredEnchantment", "ActivatedArtifact",
                      "UtilityLand", "StaticEnchantment", "Equipment"] {
            assert!(
                stub_reason(Some(shape), STUB_SPELL).is_some(),
                "{shape} stub must be flagged"
            );
        }
        // … and a mana ability / continuous-effect install passes.
        let mana_rock = r#"fn add_mana(_: &GameState, ctx: &ActivationContext, _: &CardRegistry) -> Vec<Effect> {
            vec![Effect::AddMana { player: ctx.controller, mana: vec![] }]
        }"#;
        assert!(stub_reason(Some("ActivatedArtifact"), mana_rock).is_none());
        assert!(stub_reason(Some("UtilityLand"), mana_rock).is_none());
        let anthem = r#"fn etb(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
            vec![Effect::InstallContinuousEffect { effect: ContinuousEffect::anthem(trig.source, trig.controller, 1, 1, Duration::WhileSourceOnBattlefield) }]
        }"#;
        assert!(stub_reason(Some("StaticEnchantment"), anthem).is_none());
    }

    #[test]
    fn equipment_with_equip_alone_passes() {
        // Pure "Equip {N}" Equipment (or an honest keyword-GAP) is
        // functional via the with_equip builder — no Effect:: needed.
        let src = r#"
            // GAP: 'equipped creature has flying' — attached_pt covers P/T only
            reg.register(CardDefinition::new(name, chars)
                .with_equip(ManaCost::parse("{2}").expect("valid cost")))
        "#;
        assert!(stub_reason(Some("Equipment"), src).is_none());
        // …but an Equipment source with NEITHER an Effect nor
        // with_equip is a stub.
        assert!(stub_reason(Some("Equipment"), "fn register() {}").is_some());
    }

    #[test]
    fn vanilla_and_french_vanilla_are_exempt() {
        assert!(stub_reason(Some("VanillaCreature"), "no effects here").is_none());
        assert!(
            stub_reason(Some("FrenchVanillaCreature"), "keywords only").is_none()
        );
        assert!(stub_reason(None, "").is_none());
    }

    #[test]
    fn deferred_keyword_marker_is_quarantined_on_french_vanilla() {
        // Warp is the lone remaining deferral.
        let src = "keywords: vec![KeywordAbility::Warp],";
        let r = stub_reason(Some("FrenchVanillaCreature"), src);
        assert!(r.is_some());
        assert!(r.unwrap().contains("Warp"));
    }

    #[test]
    fn real_keyword_is_not_quarantined() {
        // Implemented keywords pass the gate on a french-vanilla card:
        // Pass-2 evasion, Pass-3.1 damage-as-counters, Pass-3.2 death.
        let src = "keywords: vec![KeywordAbility::Fear, KeywordAbility::Shadow],";
        assert!(stub_reason(Some("FrenchVanillaCreature"), src).is_none());
        let src = "keywords: vec![KeywordAbility::Wither, KeywordAbility::Infect],";
        assert!(stub_reason(Some("FrenchVanillaCreature"), src).is_none());
        let src = "keywords: vec![KeywordAbility::Undying, KeywordAbility::Persist],";
        assert!(stub_reason(Some("FrenchVanillaCreature"), src).is_none());
        let src = "keywords: vec![KeywordAbility::Afterlife(2)],";
        assert!(stub_reason(Some("FrenchVanillaCreature"), src).is_none());
        // Pass 3.6/3.7: long tail + Ward/Cycling are not quarantined.
        let src = "keywords: vec![KeywordAbility::Evolve, KeywordAbility::Changeling],";
        assert!(stub_reason(Some("FrenchVanillaCreature"), src).is_none());
        let src = "keywords: vec![KeywordAbility::Ward(c), KeywordAbility::Cycling(c)],";
        assert!(stub_reason(Some("FrenchVanillaCreature"), src).is_none());
        // Pass 3.8: Banding recognized (choice-control, Phase-1 inert).
        let src = "keywords: vec![KeywordAbility::Banding],";
        assert!(stub_reason(Some("FrenchVanillaCreature"), src).is_none());
    }

    #[test]
    fn warp_is_the_lone_remaining_quarantine() {
        let src = "keywords: vec![KeywordAbility::Warp],";
        let r = stub_reason(Some("FrenchVanillaCreature"), src);
        assert!(r.is_some());
        assert!(r.unwrap().contains("Warp"));
    }

    #[test]
    fn variant_boundary_no_false_prefix_match() {
        // A hypothetical longer ident must not trip a shorter deferred
        // name (e.g. `Riot` vs `Riotous`).
        let src = "KeywordAbility::Riotous";
        assert!(!mentions_variant(src, "Riot"));
        assert!(mentions_variant("KeywordAbility::Riot,", "Riot"));
    }

    #[test]
    fn wave4_shapes_require_effects() {
        for shape in ["ComplexSpell", "MultiAbilityEnchantment"] {
            assert!(
                stub_reason(Some(shape), STUB_SPELL).is_some(),
                "{shape} stub must be quarantined"
            );
            assert!(
                stub_reason(Some(shape), "vec![Effect::DrawCards { player: p, count: 1 }]")
                    .is_none(),
                "{shape} with real Effect must pass"
            );
        }
    }

    #[test]
    fn printed_static_continuous_effect_passes_stub_gate_while_empty_fails() {
        // Pins existing behavior: `ContinuousEffect::` already satisfies the
        // `Effect::` substring check in `stub_reason`, while an empty
        // `.with_static(vec![])` still quarantines as a stub.
        let printed_static = r#"
            reg.register(CardDefinition::new(name, chars).with_static(vec![
                ContinuousEffect::filtered_pump(
                    NULL_OBJECT_ID,
                    ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    1, 1, Duration::WhileSourceOnBattlefield),
            ]))
        "#;
        assert!(stub_reason(Some("StaticEnchantment"), printed_static).is_none());
        assert!(stub_reason(Some("MultiAbilityEnchantment"), printed_static).is_none());

        let empty_static = r#"
            reg.register(CardDefinition::new(name, chars).with_static(vec![]))
        "#;
        assert!(stub_reason(Some("StaticEnchantment"), empty_static).is_some());
    }

    #[test]
    fn printed_replacement_passes_stub_gate_while_empty_fails() {
        let printed_replacement = r#"
            reg.register(CardDefinition::new(name, chars).with_replacement(
                ReplacementEffect {
                    source: NULL_OBJECT_ID,
                    id: 0,
                    condition: ReplacementCondition::WouldGainLife {
                        player: ControllerConstraint::You,
                    },
                    kind: ReplacementKind::MultiplyLifeGain(2),
                    is_self_replacement: false,
                    duration: ReplacementDuration::WhileSourceOnBattlefield,
                    state_gate: None,
                }
            ))
        "#;
        assert!(stub_reason(Some("StaticEnchantment"), printed_replacement).is_none());
        assert!(stub_reason(Some("MultiAbilityEnchantment"), printed_replacement).is_none());

        let empty_replacements = r#"
            use arcana_core::replacement::ReplacementEffect;
            reg.register(CardDefinition::new(name, chars).with_replacements(vec![]))
        "#;
        assert!(stub_reason(Some("StaticEnchantment"), empty_replacements).is_some());
    }

    #[test]
    fn enters_with_exemption_requires_enters_with_only_oracle() {
        // Diregraf Ghoul: sole printed rule is "enters tapped", expressed via
        // `.with_enters_with(EntersWithSpec::Tapped)` with no `Effect::`.
        let src = r#"
            reg.register(CardDefinition::new(name, chars)
                .with_enters_with(EntersWithSpec::Tapped))
        "#;
        assert!(
            stub_reason_with_oracle(
                Some("MultiAbilityCreature"),
                "This creature enters tapped.",
                src,
            )
            .is_none()
        );
        // Keyword + enters-with also passes.
        assert!(
            stub_reason_with_oracle(
                Some("MultiAbilityCreature"),
                "Flying\nThis creature enters with two +1/+1 counters on it.",
                src,
            )
            .is_none()
        );
        // A card with enters-with PLUS another ability (whose code does
        // nothing) MUST stay quarantined as a stub.
        assert!(
            stub_reason_with_oracle(
                Some("MultiAbilityCreature"),
                "This creature enters with two +1/+1 counters on it.\n\
                 {1}, Remove a +1/+1 counter from this creature: Draw a card.",
                src,
            )
            .is_some()
        );
        assert!(
            stub_reason_with_oracle(
                Some("MultiAbilityCreature"),
                "This creature enters tapped.\nWhen this creature dies, draw a card.",
                src,
            )
            .is_some()
        );
        // Empty oracle fails closed (no exemption without verifying oracle).
        assert!(stub_reason(Some("MultiAbilityCreature"), src).is_some());
    }

    #[test]
    fn cost_reduction_and_uncounterable_only_exemptions_fail_closed() {
        let cost_src = r#"
            reg.register(CardDefinition::new(name, chars)
                .with_spell_cost_reduction(morbid_reduction))
        "#;
        let uncounterable_src = r#"
            let chars = Characteristics { cant_be_countered: true, ..Default::default() };
            reg.register(CardDefinition::new(name, chars))
        "#;
        // Cost-reduction + keywords passes when `.with_spell_cost_reduction(` is present.
        assert!(
            stub_reason_with_oracle(
                Some("MultiAbilityCreature"),
                "This spell costs {3} less to cast if a creature died this turn.\nFlying, deathtouch",
                cost_src,
            )
            .is_none()
        );
        // Same oracle WITHOUT `.with_spell_cost_reduction(` stays quarantined.
        assert!(
            stub_reason_with_oracle(
                Some("MultiAbilityCreature"),
                "This spell costs {3} less to cast if a creature died this turn.\nFlying, deathtouch",
                uncounterable_src,
            )
            .is_some()
        );
        // Uncounterable + keywords passes when `cant_be_countered: true` is present.
        assert!(
            stub_reason_with_oracle(
                Some("MultiAbilityCreature"),
                "This spell can't be countered.\nHexproof, haste",
                uncounterable_src,
            )
            .is_none()
        );
        // Extra trigger stays quarantined even if cost reduction is implemented.
        assert!(
            stub_reason_with_oracle(
                Some("MultiAbilityCreature"),
                "This spell costs {3} less to cast if a creature died this turn.\nWhen this creature enters, draw a card.",
                cost_src,
            )
            .is_some()
        );
        // Cost-reduction + keywords (including Prowess with reminder text) passes.
        assert!(
            stub_reason_with_oracle(
                Some("MultiAbilityCreature"),
                "This spell costs {2} less to cast if you've cast a noncreature spell this turn.\n\
                 Flying, vigilance\n\
                 Prowess (Whenever you cast a noncreature spell, this creature gets +1/+1 until end of turn.)",
                cost_src,
            )
            .is_none()
        );
        // Empty oracle fails closed.
        assert!(stub_reason(Some("MultiAbilityCreature"), cost_src).is_some());
        assert!(stub_reason(Some("MultiAbilityCreature"), uncounterable_src).is_some());
    }

    #[test]
    fn dynamic_literal_ignores_fight_reminder_text_and_allows_asym_cda() {
        // Fight reminder text contains "equal to its power", which is NOT a
        // computed-amount oracle clause.
        let fight_oracle = "Choose one —\n\
            • Search your library for a basic land card, reveal it, put it into your hand, then shuffle.\n\
            • Target creature you control fights target creature you don't control. \
              (Each deals damage equal to its power to the other.)";
        let fight_src = "vec![Effect::Fight { first: a, second: b }]";
        assert!(
            dynamic_literal_reason(Some("ComplexSpell"), fight_oracle, fight_src).is_none()
        );
        // Outside parens, "equal to its power" still triggers the guard.
        let real_dynamic = "Target creature deals damage equal to its power to any target.";
        assert!(
            dynamic_literal_reason(Some("SingleEffectSpell"), real_dynamic, fight_src).is_some()
        );

        // `self_pt_from_match_asym` scales intrinsically engine-side, just
        // like `self_pt_from_match`.
        let djinn_oracle =
            "Flying\nThis creature gets +1/+0 for each basic Island you control.";
        let djinn_src = r#"
            ContinuousEffect::self_pt_from_match_asym(
                NULL_OBJECT_ID, filter, 4, Duration::WhileSourceOnBattlefield)
        "#;
        assert!(
            dynamic_literal_reason(Some("MultiAbilityCreature"), djinn_oracle, djinn_src)
                .is_none()
        );

        // `PendingTrigger::mana_spent()` is a sanctioned runtime-computed
        // amount (e.g. Shantotto, Tactician Magician's "where X is the amount
        // of mana spent to cast that spell").
        let shantotto_oracle =
            "Whenever you cast a noncreature spell, this creature gets +X/+0 until end of turn, \
             where X is the amount of mana spent to cast that spell. If X is 4 or more, draw a card.";
        let shantotto_src = r#"
            let x = trig.mana_spent().unwrap_or(0);
            vec![Effect::Pump { target: trig.source, power: x as i32, toughness: 0, duration: Duration::EndOfTurn, keywords: vec![] }]
        "#;
        assert!(
            dynamic_literal_reason(Some("TriggeredAbilityCreature"), shantotto_oracle, shantotto_src)
                .is_none()
        );

        // Neither does a count read off the stack (Glen Elendra's Answer);
        // the same text with a fixed number of tokens is still refused.
        let glen_oracle = "Counter all spells your opponents control. Create a 1/1 blue and \
            black Faerie creature token with flying for each spell countered this way.";
        let glen_src = r#"
            let n = state
                .stack
                .iter().filter(|e| e.controller != entry.controller).count();
            (0..n).map(|_| Effect::CreateToken { controller: entry.controller, token: token.clone() })
        "#;
        assert!(
            dynamic_literal_reason(Some("ComplexSpell"), glen_oracle, glen_src).is_none()
        );
        let one_faerie =
            "vec![Effect::CreateToken { controller: entry.controller, token }]";
        assert!(
            dynamic_literal_reason(Some("ComplexSpell"), glen_oracle, one_faerie).is_some()
        );

        // Nor a count of this turn's events (Obsessive Pursuit); a fixed
        // number of counters is still refused.
        let pursuit_oracle = "Whenever you attack, put X +1/+1 counters on target attacking \
            creature, where X is the number of permanents you've sacrificed this turn.";
        let pursuit_src = r#"
            let x = state.event_log[start..].iter().filter(|ev| sacrificed(ev, you)).count();
            vec![Effect::AddCounters { target: *id, kind, count: x as u32 }]
        "#;
        assert!(
            dynamic_literal_reason(Some("MultiAbilityEnchantment"), pursuit_oracle, pursuit_src)
                .is_none()
        );
        // Nor the attackers the ability triggered on (Lulu's Soldiers).
        let those = r#"
            let n = trig.declared_attackers(state, &other_flyers()).len() as u32;
            vec![Effect::AddCounters { target: *id, kind, count: n }]
        "#;
        assert!(dynamic_literal_reason(Some("MultiAbilityEnchantment"), pursuit_oracle, those).is_none());
        let one_counter = "vec![Effect::AddCounters { target: *id, kind, count: 1 }]";
        assert!(
            dynamic_literal_reason(Some("MultiAbilityEnchantment"), pursuit_oracle, one_counter)
                .is_some()
        );
    }

    /// A granted or token "whenever this creature deals damage" is the
    /// damage of the creature that has it (roadmap A1.5iv (8)).
    #[test]
    fn a_granted_damage_trigger_names_its_holder() {
        let grant = |filter: &str| format!(
            "Effect::GrantTriggeredAbility {{ target: *id, ability: Box::new(TriggeredAbilityDef {{\n    \
             trigger_condition: TriggerCondition::DamageDealt {{\n        source_filter: {filter},\n        \
             target_filter: TargetFilter::Player,\n        combat_only: true,\n    }},\n}}) }}\n");
        let pride = "{2}{U}{U}: Until end of turn, target creature you control gets +1/+0, gains \
                     \"Whenever this creature deals combat damage to a player, draw cards equal to \
                     its toughness,\" and can attack as though it didn't have defender.";
        for open in ["ObjectFilter::new()", "ObjectFilter::creature()", "ObjectFilter::default()"] {
            assert!(damage_source_reason("The Pride of Hull Clade", pride, &grant(open)).is_some(), "{open}");
        }
        assert!(damage_source_reason("The Pride of Hull Clade", pride,
            &grant("ObjectFilter::this_object()")).is_none());
        // A token's ability, and one that names the card.
        let vraska = "\u{2212}2: Create a 1/1 black Assassin creature token with deathtouch and \
                      \"Whenever this token deals damage to a planeswalker, destroy that planeswalker.\"";
        assert!(damage_source_reason("Vraska, Swarm's Eminence", vraska, &grant("ObjectFilter::default()")).is_some());
        let kellan = "{1}{R}: If Kellan is a Scout, it becomes a Human Faerie Detective and gains \
                      \"Whenever Kellan deals combat damage to a player, exile the top card of your library.\"";
        assert!(damage_source_reason("Kellan, Planar Trailblazer", kellan,
            &grant("arcana_core::targets::ObjectFilter::permanent()")).is_some());
        // "That creature", of one the card picked out.
        let howler = "Whenever you discard one or more cards, target creature gets +2/+0 until end of turn \
                      for each card discarded this way. Whenever that creature deals combat damage to a \
                      player this turn, you draw a card.";
        assert!(damage_source_reason("Captain Howler, Sea Scourge", howler, &grant("ObjectFilter::new()")).is_some());
        assert!(damage_source_reason("Captain Howler, Sea Scourge", howler,
            &grant("ObjectFilter::this_object()")).is_none());
        // "Enchanted creature has '…this creature deals…'": the holder again,
        // however the grant is built.
        let curiosity = "Enchanted creature has \"Whenever this creature deals combat damage to a player, draw a card.\"";
        assert!(damage_source_reason("Catlike Curiosity", curiosity, OPEN_TRIGGER).is_some());
        assert_eq!(damage_source_reason("Catlike Curiosity", curiosity, OWN_TRIGGER), None);
        // A granted ability that names a group is not its holder's alone.
        let visitor = "Commander creatures you own have \"Whenever one or more nontoken creatures you \
                       control deal combat damage to a player, you create a 1/1 blue Faerie Dragon \
                       creature token with flying.\"";
        assert!(damage_source_reason("Feywild Visitor", visitor,
            &grant("ObjectFilter::creature().nontoken().controlled_by(ControllerConstraint::You)")).is_none());
    }

    /// "Deals damage to an opponent" and "to you" are not "to a player":
    /// the trigger says which, or it is on the stack for the wrong player's
    /// damage (roadmap A1.5iv).
    #[test]
    fn a_damage_trigger_says_who_is_dealt_the_damage() {
        let trigger = |filter: &str| format!(
            "trigger_condition: TriggerCondition::DamageDealt {{\n    \
             source_filter: ObjectFilter::this_object(),\n    \
             target_filter: {filter},\n    combat_only: false,\n}},\n");
        let magpie = "Flying\nWhenever this creature deals damage to an opponent, draw a card.";
        assert!(damage_recipient_reason(magpie, &trigger("TargetFilter::Player")).is_some());
        assert!(damage_recipient_reason(magpie,
            &trigger("TargetFilter::PlayerIs(ControllerConstraint::Opponent)")).is_none());
        assert!(damage_recipient_reason(magpie,
            &trigger("TargetFilter::PlayerIs(arcana_core::targets::ControllerConstraint::Opponent)")).is_none());
        assert!(damage_recipient_reason(magpie,
            &trigger("TargetFilter::PlayerIs(\n        ControllerConstraint::Opponent,\n    )")).is_none());
        // The wrong player's filter does not clear it, and a comment does not.
        assert!(damage_recipient_reason(magpie,
            &trigger("TargetFilter::PlayerIs(ControllerConstraint::You)")).is_some());
        assert!(damage_recipient_reason(magpie, &format!(
            "// TargetFilter::PlayerIs(ControllerConstraint::Opponent)\n{}",
            trigger("TargetFilter::Player"))).is_some());

        for said in [
            "Whenever an opponent is dealt noncombat damage, creatures you control get +1/+0 until end of turn.",
            "Whenever a creature deals combat damage to one of your opponents, its controller may draw a card.",
            "Whenever one or more Pirates you control deal damage to your opponents, you create a Treasure token.",
            "Whenever an opponent is dealt 3 or more damage by a single source, that player discards a card.",
        ] {
            assert!(damage_recipient_reason(said, &trigger("TargetFilter::Player")).is_some(), "{said}");
        }
        let elocutors = "Whenever a source deals damage to you, remove a filibuster counter from this creature.";
        assert!(damage_recipient_reason(elocutors, &trigger("TargetFilter::Player")).is_some());
        assert!(damage_recipient_reason(elocutors,
            &trigger("TargetFilter::PlayerIs(ControllerConstraint::You)")).is_none());
        let pharaoh = "Whenever combat damage is dealt to you or a planeswalker you control, \
                       if this card is in your graveyard, destroy target attacking creature.";
        assert!(damage_recipient_reason(pharaoh, &trigger("TargetFilter::Player")).is_some());
        let droplet = "Whenever you're dealt damage, put that many charge counters on this artifact.";
        assert!(damage_recipient_reason(droplet, &trigger("TargetFilter::Player")).is_some());
        assert!(damage_recipient_reason(droplet,
            &trigger("TargetFilter::PlayerIs(ControllerConstraint::You)")).is_none());
        // An emblem's trigger is quoted in the text and built in the file.
        let lolth = "\u{2212}8: You get an emblem with \"Whenever an opponent is dealt combat damage by one or \
                     more creatures you control, if that player lost less than 8 life this turn, they \
                     lose life equal to the difference.\"";
        assert!(damage_recipient_reason(lolth, &trigger("TargetFilter::Player")).is_some());
        assert!(damage_recipient_reason(lolth,
            &trigger("TargetFilter::PlayerIs(ControllerConstraint::Opponent)")).is_none());

        // "A player" asks for nothing more, and neither does an effect that
        // deals damage to each opponent, or a quoted ability.
        for any in [
            "Whenever this creature deals combat damage to a player, draw a card.",
            "When this creature enters, it deals 4 damage to each opponent.",
            "Whenever this creature deals combat damage to a player, it deals that much damage to each opponent.",
            "Whenever this creature attacks, it deals 1 damage to you.",
            "Whenever one or more Scouts, Pirates, and/or Rogues you control deal combat damage to a player, \
             exile the top card of that player's library.",
        ] {
            assert!(damage_recipient_reason(any, &trigger("TargetFilter::Player")).is_none(), "{any}");
        }
        // No damage trigger in the code: another gate's business.
        assert!(damage_recipient_reason(magpie, "Effect::DrawCards { player, count: 1 }").is_none());
    }

    /// `with_types` requires every type it is given: "artifact creature",
    /// and never "artifact or creature" or "instant or sorcery" (A1.5iv).
    #[test]
    fn an_all_of_type_mask_is_not_a_list_of_alternatives() {
        let seeker = "When this creature enters, you may search your library for an instant \
                      or sorcery card with mana value 2 or less.";
        let all = "ObjectFilter::new().with_types(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY))";
        let any = "ObjectFilter::new().with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY))";
        assert!(type_mask_reason(seeker, all).is_some());
        assert!(type_mask_reason(seeker, any).is_none());
        // The field spelling, and the other fields that end in `types`.
        assert!(type_mask_reason(seeker,
            "ObjectFilter { types: Some(TypeLine(TypeLine::SORCERY | TypeLine::INSTANT)), ..Default::default() }").is_some());
        assert!(type_mask_reason(seeker,
            "ObjectFilter { types_any: Some(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY)), ..Default::default() }").is_none());
        assert!(type_mask_reason(seeker,
            "ObjectFilter { not_types: Some(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY)), ..Default::default() }").is_none());
        // Never both, whatever the text says.
        assert!(type_mask_reason("", all).is_some());

        let both = "ObjectFilter::new().with_types(TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE))";
        let scavenger = "When this creature enters, you may put target artifact or creature card \
                         from your graveyard on top of your library.";
        assert!(type_mask_reason(scavenger, both).is_some());
        let jailer = "When this creature enters, exile up to one target artifact, creature, or \
                      enchantment an opponent controls.";
        assert!(type_mask_reason(jailer,
            "ObjectFilter::new().with_types(TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE | TypeLine::ENCHANTMENT))").is_some());
        // "A or an B", and a field broken over lines.
        let priest = "Sacrifice a creature or an enchantment: Draw a card.";
        assert!(type_mask_reason(priest,
            "ObjectFilter::new().with_types(TypeLine(TypeLine::CREATURE | TypeLine::ENCHANTMENT))").is_some());
        assert!(type_mask_reason(priest,
            "ObjectFilter {\n    types:\n        Some(TypeLine(TypeLine::CREATURE | TypeLine::ENCHANTMENT)),\n    ..Default::default()\n}").is_some());
        // "Artifact creature" is both, and so is a text that says both ways.
        assert!(type_mask_reason("Artifact creatures you control get +2/+2.", both).is_none());
        assert!(type_mask_reason(
            "Whenever this creature or another artifact creature dies, you may untap target artifact.", both).is_none());
        // One type is no mask, and a text that never lists the types is left alone.
        assert!(type_mask_reason(scavenger, "ObjectFilter::new().with_types(TypeLine::LAND.into())").is_none());
        assert!(type_mask_reason("When this creature leaves the battlefield, sacrifice a land.", both).is_none());
    }
}
