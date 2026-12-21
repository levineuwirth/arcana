// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! `cargo run -p arcana-gen --bin bakeoff` — bake-off CLI.
//!
//! Minimal argument parser (no `clap` dep; the flag set is small and
//! stable). Run with:
//!
//! ```text
//! cargo run -p arcana-gen --bin bakeoff --release -- \
//!     --model qwen3:235b-instruct-q4_K_M \
//!     --model glm-4.5:latest \
//!     --sample-size-per-tier 30 \
//!     --max-attempts 3 \
//!     --seed 0
//! ```
//!
//! Ollama models via `--model`. Anthropic models via
//! `--anthropic-model`; the API key is read from the
//! `ANTHROPIC_API_KEY` env var, and pricing is derived from the
//! model id (flagship Claude 4.x table built in) or overridden with
//! `--anthropic-pricing IN/OUT` (USD per million tokens).
//!
//! OpenAI-compatible endpoints via `--openai-model` +
//! `--openai-endpoint` (required pairing). The API key env var name
//! defaults to `OPENAI_API_KEY` and is configurable with
//! `--openai-api-key-env`; if the named var is unset, requests go
//! without an `Authorization` header, which is what local servers
//! (vLLM, llama.cpp, LMStudio, …) want. Pricing is optional via
//! `--openai-pricing IN/OUT` — leave it unset for local inference
//! so `cost_usd` stays `None` in the JSONL.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{anyhow, Context, Result};
use arcana_gen::bakeoff::{self, format_report, BakeoffConfig};
use arcana_gen::classifier::Tier;
use arcana_gen::llm::{
    AnthropicClient, AnthropicPricing, LlmClient, OllamaClient, OpenAiCompatibleClient,
    OpenAiPricing,
};
use arcana_gen::scryfall::ScryfallPool;

fn main() -> ExitCode {
    match real_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bakeoff: error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn real_main() -> Result<()> {
    let args = parse_args(std::env::args().skip(1).collect())?;

    let mut config = BakeoffConfig {
        sample_size_per_tier: args.sample_size_per_tier,
        tiers: args.tiers.clone(),
        max_attempts: args.max_attempts,
        card_seed: args.card_seed,
        model_seed: args.model_seed,
        output_path: args.output.clone().unwrap_or_else(default_output_path),
        t4_control_sample: args.t4_control,
        restrict_standard: !args.all_sets,
        preflight_card_names: vec![
            "Grizzly Bears".to_string(),
            "Lightning Bolt".to_string(),
            "Shock".to_string(),
        ],
    };
    if args.no_preflight {
        config.preflight_card_names.clear();
    }

    // Subagent backend: render the sample's prompts to disk and
    // exit. No model clients, no network. The generation step
    // happens out-of-process; `verify_dir` ingests the candidates.
    if let Some(dir) = &args.dump_prompts {
        let pool = ScryfallPool::load_default()
            .context("loading Scryfall oracle-cards pool (cache or download)")?;
        eprintln!("bakeoff: loaded {} cards from pool", pool.len());
        let shapes = args.shapes.as_ref();
        if let Some(s) = shapes {
            eprintln!(
                "bakeoff: shape filter — only {}",
                s.iter().cloned().collect::<Vec<_>>().join(", ")
            );
        }
        let (sup, unsup) = if let Some(cards_file) = &args.cards_file {
            let contents = std::fs::read_to_string(cards_file)
                .with_context(|| format!("reading --cards-file {}", cards_file.display()))?;
            let names = bakeoff::parse_card_name_list(&contents);
            if names.is_empty() {
                return Err(anyhow!(
                    "--cards-file {} contained no card names",
                    cards_file.display()
                ));
            }
            bakeoff::dump_prompts_by_names(&pool, &names, dir, shapes)?
        } else {
            bakeoff::dump_prompts(&pool, &config, dir, shapes)?
        };
        println!(
            "dumped {sup} prompt(s), {unsup} skipped/unsupported → {}",
            dir.display()
        );
        return Ok(());
    }

    // Print header: seeds + sample size + model list. Anyone reading
    // output two months from now needs this to reproduce or compare.
    eprintln!("===============================");
    eprintln!("bakeoff run");
    eprintln!("  card_seed:          {}", config.card_seed);
    eprintln!("  model_seed:         {}", config.model_seed);
    eprintln!("  sample size/tier:   {}", config.sample_size_per_tier);
    eprintln!("  max attempts:       {}", config.max_attempts);
    eprintln!(
        "  tiers:              {}",
        config
            .tiers
            .iter()
            .map(|t| format!("T{}", t.as_number()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    eprintln!("  T4 control sample:  {}", config.t4_control_sample);
    eprintln!(
        "  ollama models:      {}",
        if args.models.is_empty() {
            "(none)".to_string()
        } else {
            args.models.join(", ")
        }
    );
    eprintln!(
        "  anthropic models:   {}",
        if args.anthropic_models.is_empty() {
            "(none)".to_string()
        } else {
            args.anthropic_models.join(", ")
        }
    );
    eprintln!(
        "  openai models:      {}",
        if args.openai_models.is_empty() {
            "(none)".to_string()
        } else {
            format!(
                "{} @ {}",
                args.openai_models.join(", "),
                args.openai_endpoint.as_deref().unwrap_or("<missing>")
            )
        }
    );
    eprintln!("  output:             {}", config.output_path.display());
    eprintln!("===============================");

    // Build clients. Model RNG is seeded from `model_seed` so cluster
    // shards can hold `card_seed` constant and vary `model_seed` to
    // get independent trials of the same card set.
    let mut clients: Vec<Box<dyn LlmClient>> = Vec::new();
    for m in &args.models {
        clients.push(Box::new(
            OllamaClient::new(m, &args.ollama_endpoint).with_seed(config.model_seed),
        ));
    }
    if !args.anthropic_models.is_empty() {
        let api_key = std::env::var("ANTHROPIC_API_KEY").context(
            "ANTHROPIC_API_KEY env var is required when --anthropic-model is set",
        )?;
        for m in &args.anthropic_models {
            let pricing = args
                .anthropic_pricing_override
                .unwrap_or_else(|| default_anthropic_pricing(m));
            eprintln!(
                "  anthropic pricing:  {} — ${}/MTok in, ${}/MTok out",
                m, pricing.input_per_mtok, pricing.output_per_mtok,
            );
            clients.push(Box::new(AnthropicClient::new(m, &api_key, pricing)));
        }
    }
    if !args.openai_models.is_empty() {
        let endpoint = args.openai_endpoint.as_ref().ok_or_else(|| {
            anyhow!("--openai-endpoint is required when --openai-model is set")
        })?;
        let openai_key = std::env::var(&args.openai_api_key_env).ok();
        if openai_key.is_none() {
            eprintln!(
                "  openai auth:        ${} unset — sending requests without Authorization header",
                args.openai_api_key_env,
            );
        } else {
            eprintln!(
                "  openai auth:        Bearer token from ${}",
                args.openai_api_key_env,
            );
        }
        if let Some(eb) = &args.openai_extra_body {
            eprintln!(
                "  openai extra_body:  {}",
                serde_json::Value::Object(eb.clone()),
            );
        }
        for m in &args.openai_models {
            let mut client = OpenAiCompatibleClient::new(m, endpoint)
                .with_seed(config.model_seed);
            if let Some(k) = &openai_key {
                client = client.with_api_key(k);
            }
            if let Some(p) = args.openai_pricing_override {
                eprintln!(
                    "  openai pricing:     {} — ${}/MTok in, ${}/MTok out",
                    m, p.input_per_mtok, p.output_per_mtok,
                );
                client = client.with_pricing(p);
            }
            if let Some(eb) = &args.openai_extra_body {
                client = client.with_extra_body(eb.clone());
            }
            clients.push(Box::new(client));
        }
    }
    if clients.is_empty() {
        return Err(anyhow!(
            "at least one --model, --anthropic-model, or --openai-model is required"
        ));
    }
    let client_refs: Vec<&dyn LlmClient> =
        clients.iter().map(|c| c.as_ref()).collect();

    // Load pool.
    let pool = ScryfallPool::load_default()
        .context("loading Scryfall oracle-cards pool (cache or download)")?;
    eprintln!("bakeoff: loaded {} cards from pool", pool.len());

    // Run.
    let report = bakeoff::run(&pool, &client_refs, &config)?;

    // Print compact table.
    println!("{}", format_report(&report));
    Ok(())
}

#[derive(Debug)]
struct Args {
    models: Vec<String>,
    anthropic_models: Vec<String>,
    anthropic_pricing_override: Option<AnthropicPricing>,
    openai_models: Vec<String>,
    openai_endpoint: Option<String>,
    openai_api_key_env: String,
    openai_pricing_override: Option<OpenAiPricing>,
    openai_extra_body: Option<serde_json::Map<String, serde_json::Value>>,
    sample_size_per_tier: usize,
    max_attempts: usize,
    card_seed: u64,
    model_seed: u64,
    tiers: Vec<Tier>,
    t4_control: usize,
    no_preflight: bool,
    ollama_endpoint: String,
    output: Option<PathBuf>,
    /// When set, render the sample's prompts to this dir and exit
    /// without constructing any model clients (subagent backend).
    dump_prompts: Option<PathBuf>,
    /// Explicit newline-delimited list of Scryfall card names to dump
    /// instead of seeded tier sampling. Requires `--dump-prompts`.
    cards_file: Option<PathBuf>,
    /// Sample the whole oracle pool instead of Standard-legal only.
    all_sets: bool,
    /// Restrict dumped prompts to these `PromptShape` names. `None`
    /// = all shapes. Used to run only the safe declarative class
    /// (vanilla + french-vanilla), excluding stub-prone spells.
    shapes: Option<std::collections::HashSet<String>>,
}

fn parse_args(raw: Vec<String>) -> Result<Args> {
    let mut models = Vec::new();
    let mut anthropic_models: Vec<String> = Vec::new();
    let mut anthropic_pricing_override: Option<AnthropicPricing> = None;
    let mut openai_models: Vec<String> = Vec::new();
    let mut openai_endpoint: Option<String> = None;
    let mut openai_api_key_env: String = "OPENAI_API_KEY".to_string();
    let mut openai_pricing_override: Option<OpenAiPricing> = None;
    let mut openai_extra_body: Option<serde_json::Map<String, serde_json::Value>> = None;
    let mut sample_size_per_tier: usize = 30;
    let mut max_attempts: usize = 3;
    // `--seed` (legacy) sets both card_seed and model_seed unless
    // they're individually overridden. Keep it as a back-compat
    // shorthand for single-shot runs; cluster-shard workflows use
    // --card-seed / --model-seed directly.
    let mut seed: Option<u64> = None;
    let mut card_seed_override: Option<u64> = None;
    let mut model_seed_override: Option<u64> = None;
    let mut tiers: Vec<Tier> =
        vec![Tier::One, Tier::Two, Tier::Three];
    let mut t4_control: usize = 10;
    let mut no_preflight = false;
    let mut ollama_endpoint: String = "http://localhost:11434".to_string();
    let mut output: Option<PathBuf> = None;
    let mut dump_prompts: Option<PathBuf> = None;
    let mut cards_file: Option<PathBuf> = None;
    let mut all_sets = false;
    let mut shapes: Option<std::collections::HashSet<String>> = None;

    let mut it = raw.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--model" => {
                models.push(
                    it.next().ok_or_else(|| anyhow!("--model needs a value"))?,
                );
            }
            "--anthropic-model" => {
                anthropic_models.push(
                    it.next()
                        .ok_or_else(|| anyhow!("--anthropic-model needs a value"))?,
                );
            }
            "--anthropic-pricing" => {
                let spec = it
                    .next()
                    .ok_or_else(|| anyhow!("--anthropic-pricing needs a value"))?;
                let (i, o) = parse_pricing(&spec, "--anthropic-pricing")?;
                anthropic_pricing_override =
                    Some(AnthropicPricing { input_per_mtok: i, output_per_mtok: o });
            }
            "--openai-model" => {
                openai_models.push(
                    it.next()
                        .ok_or_else(|| anyhow!("--openai-model needs a value"))?,
                );
            }
            "--openai-endpoint" => {
                openai_endpoint = Some(
                    it.next()
                        .ok_or_else(|| anyhow!("--openai-endpoint needs a value"))?,
                );
            }
            "--openai-api-key-env" => {
                openai_api_key_env = it
                    .next()
                    .ok_or_else(|| anyhow!("--openai-api-key-env needs a value"))?;
            }
            "--openai-pricing" => {
                let spec = it
                    .next()
                    .ok_or_else(|| anyhow!("--openai-pricing needs a value"))?;
                let (i, o) = parse_pricing(&spec, "--openai-pricing")?;
                openai_pricing_override =
                    Some(OpenAiPricing { input_per_mtok: i, output_per_mtok: o });
            }
            "--openai-extra-body" => {
                let raw = it
                    .next()
                    .ok_or_else(|| anyhow!("--openai-extra-body needs a value"))?;
                let parsed: serde_json::Value = serde_json::from_str(&raw)
                    .context("--openai-extra-body must be valid JSON")?;
                let map = parsed
                    .as_object()
                    .ok_or_else(|| {
                        anyhow!("--openai-extra-body must be a JSON object (got {parsed})")
                    })?
                    .clone();
                openai_extra_body = Some(map);
            }
            "--sample-size-per-tier" => {
                sample_size_per_tier = it
                    .next()
                    .ok_or_else(|| anyhow!("--sample-size-per-tier needs a value"))?
                    .parse()
                    .context("--sample-size-per-tier")?;
            }
            "--max-attempts" => {
                max_attempts = it
                    .next()
                    .ok_or_else(|| anyhow!("--max-attempts needs a value"))?
                    .parse()
                    .context("--max-attempts")?;
            }
            "--seed" => {
                let v: u64 = it
                    .next()
                    .ok_or_else(|| anyhow!("--seed needs a value"))?
                    .parse()
                    .context("--seed")?;
                seed = Some(v);
            }
            "--card-seed" => {
                let v: u64 = it
                    .next()
                    .ok_or_else(|| anyhow!("--card-seed needs a value"))?
                    .parse()
                    .context("--card-seed")?;
                card_seed_override = Some(v);
            }
            "--model-seed" => {
                let v: u64 = it
                    .next()
                    .ok_or_else(|| anyhow!("--model-seed needs a value"))?
                    .parse()
                    .context("--model-seed")?;
                model_seed_override = Some(v);
            }
            "--tiers" => {
                let spec = it.next().ok_or_else(|| anyhow!("--tiers needs a value"))?;
                tiers = parse_tier_list(&spec)?;
            }
            "--t4-control" => {
                t4_control = it
                    .next()
                    .ok_or_else(|| anyhow!("--t4-control needs a value"))?
                    .parse()
                    .context("--t4-control")?;
            }
            "--no-preflight" => {
                no_preflight = true;
            }
            "--ollama-endpoint" => {
                ollama_endpoint = it
                    .next()
                    .ok_or_else(|| anyhow!("--ollama-endpoint needs a value"))?;
            }
            "--output" => {
                output = Some(PathBuf::from(
                    it.next().ok_or_else(|| anyhow!("--output needs a value"))?,
                ));
            }
            "--dump-prompts" => {
                dump_prompts = Some(PathBuf::from(
                    it.next()
                        .ok_or_else(|| anyhow!("--dump-prompts needs a value"))?,
                ));
            }
            "--cards-file" => {
                cards_file = Some(PathBuf::from(
                    it.next()
                        .ok_or_else(|| anyhow!("--cards-file needs a value"))?,
                ));
            }
            "--all-sets" => {
                all_sets = true;
            }
            "--shapes" => {
                let spec = it
                    .next()
                    .ok_or_else(|| anyhow!("--shapes needs a value"))?;
                let mut set = std::collections::HashSet::new();
                for tok in spec.split(',').map(|s| s.trim()).filter(|s| !s.is_empty())
                {
                    // Accept friendly aliases or exact PromptShape names.
                    let name = match tok.to_lowercase().as_str() {
                        "vanilla" | "vanillacreature" => "VanillaCreature",
                        "french-vanilla" | "french_vanilla"
                        | "frenchvanillacreature" => "FrenchVanillaCreature",
                        "spell" | "singleeffectspell" => "SingleEffectSpell",
                        "triggered" | "triggeredabilitycreature" => {
                            "TriggeredAbilityCreature"
                        }
                        "activated" | "activatedabilitycreature" => {
                            "ActivatedAbilityCreature"
                        }
                        "adventure" | "adventurecreature" => "AdventureCreature",
                        "mdfc" | "modal-dfc" | "modaldfccreature" => {
                            "ModalDfcCreature"
                        }
                        "transform" | "transformcreature" => "TransformCreature",
                        "saga" => "Saga",
                        "class" | "classenchantment" => "ClassEnchantment",
                        "battle" => "Battle",
                        "triggered-enchantment" | "triggeredenchantment" => {
                            "TriggeredEnchantment"
                        }
                        "artifact" | "activatedartifact" => "ActivatedArtifact",
                        "land" | "utilityland" => "UtilityLand",
                        "equipment" => "Equipment",
                        "static-enchantment" | "staticenchantment" => {
                            "StaticEnchantment"
                        }
                        "aura" => "Aura",
                        "planeswalker" | "pw" => "Planeswalker",
                        "multi" | "multi-ability" | "multiabilitycreature" => {
                            "MultiAbilityCreature"
                        }
                        "complex-spell" | "complexspell" | "modal-spell" => {
                            "ComplexSpell"
                        }
                        "multi-enchantment" | "multiabilityenchantment"
                        | "activated-enchantment" => "MultiAbilityEnchantment",
                        other => {
                            return Err(anyhow!(
                                "--shapes: unknown shape '{other}' \
                                 (use vanilla, french-vanilla, spell, \
                                 complex-spell, triggered, activated, \
                                 adventure, mdfc, transform, saga, class, \
                                 battle, triggered-enchantment, \
                                 multi-enchantment, artifact, land, \
                                 equipment, static-enchantment, aura, \
                                 planeswalker, multi)"
                            ))
                        }
                    };
                    set.insert(name.to_string());
                }
                if set.is_empty() {
                    return Err(anyhow!("--shapes given but no shapes parsed"));
                }
                shapes = Some(set);
            }
            "-h" | "--help" => {
                print_usage();
                std::process::exit(0);
            }
            other => return Err(anyhow!("unknown argument: {other}")),
        }
    }

    if cards_file.is_some() && dump_prompts.is_none() {
        return Err(anyhow!(
            "--cards-file is only supported together with --dump-prompts"
        ));
    }
    if dump_prompts.is_none()
        && models.is_empty()
        && anthropic_models.is_empty()
        && openai_models.is_empty()
    {
        return Err(anyhow!(
            "at least one --model, --anthropic-model, or --openai-model is required \
             (or pass --dump-prompts to render prompts without a model)"
        ));
    }
    if !openai_models.is_empty() && openai_endpoint.is_none() {
        return Err(anyhow!(
            "--openai-endpoint is required when --openai-model is set"
        ));
    }
    // Resolve seeds. --card-seed / --model-seed individually override
    // --seed; --seed (legacy) sets both; nothing set ⇒ both default 0.
    let card_seed = card_seed_override.or(seed).unwrap_or(0);
    let model_seed = model_seed_override.or(seed).unwrap_or(0);

    Ok(Args {
        models,
        anthropic_models,
        anthropic_pricing_override,
        openai_models,
        openai_endpoint,
        openai_api_key_env,
        openai_pricing_override,
        openai_extra_body,
        sample_size_per_tier,
        max_attempts,
        card_seed,
        model_seed,
        tiers,
        t4_control,
        no_preflight,
        ollama_endpoint,
        output,
        dump_prompts,
        cards_file,
        all_sets,
        shapes,
    })
}

/// Parse an `IN/OUT` pricing spec (USD per million tokens) for any of
/// the `--*-pricing` flags. `flag` is the user-facing flag name for
/// error messages.
fn parse_pricing(spec: &str, flag: &str) -> Result<(f64, f64)> {
    let (lhs, rhs) = spec
        .split_once('/')
        .ok_or_else(|| anyhow!("{flag} must be IN/OUT, got '{spec}'"))?;
    let input_per_mtok: f64 =
        lhs.trim().parse().with_context(|| format!("{flag} input"))?;
    let output_per_mtok: f64 = rhs
        .trim()
        .parse()
        .with_context(|| format!("{flag} output"))?;
    Ok((input_per_mtok, output_per_mtok))
}

/// Conservative default pricing table for flagship Claude 4.x models.
/// Unknown model ids fall back to Opus pricing so cost estimates
/// overshoot rather than understate. Override with
/// `--anthropic-pricing IN/OUT` for precise numbers.
fn default_anthropic_pricing(model_id: &str) -> AnthropicPricing {
    if model_id.contains("opus") {
        AnthropicPricing { input_per_mtok: 15.0, output_per_mtok: 75.0 }
    } else if model_id.contains("sonnet") {
        AnthropicPricing { input_per_mtok: 3.0, output_per_mtok: 15.0 }
    } else if model_id.contains("haiku") {
        AnthropicPricing { input_per_mtok: 1.0, output_per_mtok: 5.0 }
    } else {
        AnthropicPricing { input_per_mtok: 15.0, output_per_mtok: 75.0 }
    }
}

fn parse_tier_list(spec: &str) -> Result<Vec<Tier>> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let n: u8 = part.trim().parse().with_context(|| format!("tier '{part}'"))?;
        let tier = match n {
            1 => Tier::One,
            2 => Tier::Two,
            3 => Tier::Three,
            4 => Tier::Four,
            5 => Tier::Five,
            _ => return Err(anyhow!("tier must be 1..=5, got {n}")),
        };
        out.push(tier);
    }
    Ok(out)
}

fn default_output_path() -> PathBuf {
    let timestamp = chrono::Utc::now().format("%Y-%m-%dT%H%M%SZ");
    // Workspace root from arcana-gen/bin: up two levels.
    let manifest = env!("CARGO_MANIFEST_DIR");
    PathBuf::from(manifest)
        .join("..")
        .join("target")
        .join("bakeoff-runs")
        .join(format!("{timestamp}.jsonl"))
}

fn print_usage() {
    // Use "{}" + raw-string arg so the help text can contain literal
    // `{` / `}` (e.g. JSON examples in --openai-extra-body) without
    // being interpreted as format placeholders.
    eprintln!(
        "{}",
        r#"Usage: bakeoff [--model <tag>] [--anthropic-model <id>] [--openai-model <id>] ... [options]

At least one model must be supplied. All three model flags are
repeatable and may be mixed in one run.

Ollama:
  --model <tag>                  Local Ollama tag (e.g. qwen3:235b-instruct-q4_K_M)
  --ollama-endpoint <url>        Default http://localhost:11434

Anthropic:
  --anthropic-model <id>         Messages API model id (e.g. claude-sonnet-4-6)
                                 Requires ANTHROPIC_API_KEY env var.
  --anthropic-pricing IN/OUT     Override per-MTok pricing (USD). Default is a
                                 flagship-tier table keyed on model id.

OpenAI-compatible (OpenAI, Together, Fireworks, Groq, DeepSeek, vLLM,
llama.cpp server, LMStudio, ...):
  --openai-model <id>            Repeatable; all share --openai-endpoint.
  --openai-endpoint <url>        Required. Base URL through /v1 (e.g.
                                 https://api.openai.com/v1, http://m3:8000/v1).
                                 No default — avoids accidental spending.
  --openai-api-key-env <VAR>     Env var holding the Bearer token. Default
                                 OPENAI_API_KEY. If unset, no Authorization
                                 header is sent (appropriate for local servers).
  --openai-pricing IN/OUT        Per-MTok USD. Leave unset for local inference
                                 so cost_usd stays None in the JSONL.
  --openai-extra-body <json>     JSON object merged into every request body.
                                 Use for provider-specific kwargs the standard
                                 OpenAI schema doesn't carry. Example for Qwen3
                                 thinking-mode toggle:
                                 '{"chat_template_kwargs":{"enable_thinking":false}}'

Sweep:
  --sample-size-per-tier <n>     Default 30
  --max-attempts <n>             Default 3 (set to 1 for one-shot-only)
  --seed <u64>                   Set both --card-seed and --model-seed.
                                 Back-compat shorthand for single-shot runs.
  --card-seed <u64>              Seed for the card sampler. Default 0.
                                 Hold constant across cluster shards so every
                                 shard sees the same card set.
  --model-seed <u64>             Seed forwarded to model RNGs (Ollama,
                                 OpenAI-compatible). Default 0. Vary across
                                 cluster shards for independent trials of the
                                 same card set. Anthropic's API ignores it.
  --tiers <list>                 Comma-separated tier numbers; default 1,2,3
  --t4-control <n>               T4 sanity-anchor sample size; default 10
  --no-preflight                 Skip the 3-card pre-sweep smoke test
  --output <path>                Default target/bakeoff-runs/<timestamp>.jsonl

Subagent backend:
  --dump-prompts <dir>           Render the sampled prompts to <dir>
                                 (manifest.jsonl + prompts/) and exit
                                 without constructing any model client.
                                 No --model is required in this mode.
                                 Use with the verify_dir bin to ingest
                                 candidates generated out-of-process.
  --cards-file <path>            With --dump-prompts, render prompts for
                                 the exact Scryfall card names listed in
                                 <path> (one per line; `#` comments and
                                 blank lines ignored) instead of random
                                 tier sampling. Errors if any name is
                                 absent from the Scryfall pool.
  --all-sets                     Sample the whole oracle pool instead of
                                 Standard-legal only. Needed for large runs
                                 of a structurally-safe class (vanilla /
                                 french-vanilla) where Standard is too thin.
  --shapes <list>                Comma list restricting dumped prompts by
                                 shape: vanilla, french-vanilla, spell,
                                 triggered, activated, adventure, mdfc,
                                 saga, class, battle,
                                 triggered-enchantment, artifact, land,
                                 equipment, static-enchantment. Cards
                                 routed elsewhere are recorded but not
                                 emitted. Use 'vanilla,french-vanilla'
                                 for the safe declarative class (no
                                 resolver bodies).

Outputs a compact summary to stdout and detailed per-(card, model)
JSONL to the output path. JSONL rows are flushed per-line for
crash-robustness.
"#
    );
}
