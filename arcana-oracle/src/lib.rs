// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Runs the [PREME Oracle](https://github.com/PASDSALT/preme-oracle) rules
//! scenarios against Arcana.
//!
//! Each scenario is a board, a list of moves (some of which must be refused)
//! and the state expected along the way. They were written from the
//! Comprehensive Rules and card rulings, apart from any engine, which is
//! what makes them worth running here: Arcana's own tests were written
//! beside its engine.
//!
//! - [`scenario`] finds and parses the files.
//! - [`game`] sets a scenario up and plays it through the legal-action list,
//!   as any other host does.
//! - [`answers`] holds a step's `choices` until the engine asks for them.
//! - [`printed`] says on which line of a card each of its abilities is.
//! - [`tokens`] finds the token a card makes, for a setup that has one.
//! - [`expected`] compares a run with the committed `expected.tsv`.
//! - [`suite`] runs everything, one scenario to a thread.
//!
//! The crate is tests only, and nothing in the engine or the catalog may
//! change to suit it. See the README for how to run it and how to read a
//! failure.

pub mod answers;
pub mod expected;
pub mod game;
pub mod printed;
pub mod scenario;
pub mod tokens;
pub mod suite;
