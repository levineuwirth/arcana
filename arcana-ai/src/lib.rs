// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! AI-facing utilities: legal action enumeration, observation encoding,
//! reward computation, information-set projection, self-play harness.

pub mod observation;
pub mod reward;
pub mod information_set;
pub mod action_flattening;
pub mod selfplay;
pub mod search;
pub mod plays;
pub mod learn;
pub mod mlp;
pub mod corpus_export;
pub mod step2_eval;
pub mod session;
pub mod deckeval;
pub mod deckeval_runner;
pub mod deck_corpus;
pub mod deckbuild;
pub mod calibrate;
pub mod review;
pub mod drawluck;
pub mod portable;
pub mod benchmark;
pub mod settings;
