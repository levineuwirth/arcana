// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Agentic card generation pipeline:
//!   - parses Scryfall bulk data
//!   - generates Rust source for each card
//!   - runs compilation and smoke tests
//!   - flags cards needing manual intervention

pub mod scryfall;
pub mod classifier;
pub mod prompt;
pub mod verify;
pub mod llm;
pub mod bakeoff;
pub mod structural;
pub mod semantic;
pub mod analyze;
