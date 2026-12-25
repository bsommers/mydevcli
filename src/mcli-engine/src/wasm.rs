//! Wasm rules in a sandbox with no imports, bounded fuel and bounded memory.
//!
//! A module exports `memory` and `evaluate(ptr: i32, len: i32) -> i64`. The host
//! grows the memory and writes `{path, language, content}` into the new pages.
//! The result is `(ptr << 32) | len` of `{"findings": [...]}`, where each
//! finding may have `message` and `line`.

use std::sync::Arc;
use std::time::Instant;

use mcli_contracts::{Engine as RuleEngine, Finding as Report, HealthReport, HookEvalRequest};
use mcli_core::{Decision, Mode};
use mcli_domain::host::{EvalContext, EvalError, Evaluator};
use mcli_domain::policy::{Finding, RulePolicy};
use serde::Deserialize;
use wasmi::{Config, Engine, ExternType, Linker, Module, Store, StoreLimits, StoreLimitsBuilder};

use crate::cache::{hash, Cache, Hash};
use crate::source::{self, Source};
use crate::{treesitter::language_of, Skipped};

pub(crate) const ID: &str = "wasm";

const MAX_MODULE: usize = 4 * 1024 * 1024;
const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_FINDINGS: usize = 1_000;
const MAX_MESSAGE: usize = 500;
const PAGE: usize = 65_536;

/// Bounds on one call.
#[derive(Debug, Clone, Copy)]
pub struct WasmLimits {
    /// Roughly one per instruction.
    pub fuel: u64,
    /// Linear memory, including the input.
    pub memory_bytes: usize,
}

impl Default for WasmLimits {
    fn default() -> Self {
        Self {
            fuel: 20_000_000,
            memory_bytes: 32 * 1024 * 1024,
        }
    }
}

#[derive(Deserialize)]
struct Output {
    findings: Vec<Found>,
}

#[derive(Deserialize)]
struct Found {
    message: Option<String>,
    line: Option<u64>,
}

pub struct WasmEvaluator {
    engine: Engine,
    limits: WasmLimits,
    modules: Cache<Hash, Result<Module, String>>,
    skipped: Skipped,
}

impl Default for WasmEvaluator {
    fn default() -> Self {
        Self::new(WasmLimits::default())
    }
}

impl WasmEvaluator {
    pub fn new(limits: WasmLimits) -> Self {
        let mut config = Config::default();
        config.consume_fuel(true);
        Self {
            engine: Engine::new(&config),
            limits,
            modules: Cache::new(256),
            skipped: Skipped::default(),
        }
    }

    fn module(&self, rule: &RulePolicy) -> Result<Arc<Result<Module, String>>, String> {
        let body = rule.body.as_ref().ok_or("the rule has no body")?;
        if body.engine != RuleEngine::Wasm {
            return Err("the body is not a Wasm module".into());
        }
        let key = hash(&body.source);
        Ok(self
            .modules
            .get(&key)
            .unwrap_or_else(|| self.modules.insert(key, self.compile(&body.source))))
    }

    fn compile(&self, bytes: &[u8]) -> Result<Module, String> {
        if bytes.len() > MAX_MODULE {
            return Err("the module is over the size limit".into());
        }
        let module = Module::new(&self.engine, bytes).map_err(|e| e.to_string())?;
        if module.imports().next().is_some() {
            return Err("the module imports something; no imports are allowed".into());
        }
        if !matches!(module.get_export("memory"), Some(ExternType::Memory(_))) {
            return Err("the module does not export `memory`".into());
        }
        let right = match module.get_export("evaluate") {
            Some(ExternType::Func(f)) => {
                f.params() == [wasmi::ValType::I32; 2] && f.results() == [wasmi::ValType::I64]
            }
            _ => false,
        };
        if !right {
            return Err("the module does not export `evaluate(i32, i32) -> i64`".into());
        }
        Ok(module)
    }

    pub(crate) fn check(&self, rule: &RulePolicy) -> Result<(), String> {
        match &*self.module(rule)? {
            Ok(_) => Ok(()),
            Err(e) => Err(e.clone()),
        }
    }

    /// One sandboxed call. Every failure is an error, never "no findings".
    fn call(&self, rule: &RulePolicy, input: &[u8]) -> Result<Vec<Found>, String> {
        let module = self.module(rule)?;
        let module = module.as_ref().as_ref().map_err(Clone::clone)?;
        let limits: StoreLimits = StoreLimitsBuilder::new()
            .memory_size(self.limits.memory_bytes)
            .table_elements(10_000)
            .instances(1)
            .memories(1)
            .tables(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(&self.engine, limits);
        store.limiter(|limits| limits);
        store
            .set_fuel(self.limits.fuel)
            .map_err(|e| e.to_string())?;
        let instance = Linker::new(&self.engine)
            .instantiate_and_start(&mut store, module)
            .map_err(|e| e.to_string())?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or("no memory export")?;
        let evaluate = instance
            .get_typed_func::<(i32, i32), i64>(&store, "evaluate")
            .map_err(|e| e.to_string())?;

        let pages = input.len().div_ceil(PAGE) as u64;
        let old = memory.grow(&mut store, pages).map_err(|e| e.to_string())?;
        let at = usize::try_from(old).map_err(|_| "memory too large")? * PAGE;
        memory
            .write(&mut store, at, input)
            .map_err(|e| e.to_string())?;
        let packed = evaluate
            .call(&mut store, (at as i32, input.len() as i32))
            .map_err(|e| e.to_string())? as u64;

        let (start, len) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
        if len > MAX_OUTPUT {
            return Err("the output is over the size limit".into());
        }
        let bytes = start
            .checked_add(len)
            .and_then(|end| memory.data(&store).get(start..end))
            .ok_or("the output is outside memory")?;
        let output: Output =
            serde_json::from_slice(bytes).map_err(|_| "the output is not a findings document")?;
        if output.findings.len() > MAX_FINDINGS {
            return Err("too many findings".into());
        }
        Ok(output.findings)
    }

    fn file(
        &self,
        id: &str,
        rule: &RulePolicy,
        source: &Source,
        out: &mut Vec<Finding>,
    ) -> Result<(), String> {
        let input = serde_json::to_vec(&serde_json::json!({
            "path": source.path,
            "language": language_of(&source.path),
            "content": source.content,
        }))
        .map_err(|e| e.to_string())?;
        for found in self.call(rule, &input)? {
            let message = found
                .message
                .unwrap_or_else(|| format!("matched rule {id}"));
            out.push(Finding {
                report: Report {
                    rule_id: id.to_owned(),
                    severity: rule.severity,
                    message: message.chars().take(MAX_MESSAGE).collect(),
                    path: Some(source.path.clone()),
                    line: found.line,
                    concepts: rule.concepts.clone(),
                },
                verdict: Decision::Deny,
                patch: None,
                escalation: None,
            });
        }
        Ok(())
    }
}

/// Whether a rule for `language` (all files when `None`) looks at `path`.
fn applies(rule: &RulePolicy, path: &str) -> bool {
    rule.body
        .as_ref()
        .and_then(|b| b.language.as_deref())
        .is_none_or(|l| l == language_of(path))
}

impl Evaluator for WasmEvaluator {
    fn id(&self) -> &str {
        ID
    }

    fn evaluate(
        &self,
        req: &HookEvalRequest,
        ctx: &EvalContext,
    ) -> Result<Vec<Finding>, EvalError> {
        let mut rules: Vec<(&String, &RulePolicy)> = ctx
            .snapshot
            .rules
            .iter()
            .filter(|(_, r)| r.evaluator == ID && r.mode != Mode::Off && r.runs_on(req.trigger))
            .collect();
        rules.sort_by_key(|(id, r)| (r.mode < Mode::Warn, *id));
        let wanted = |path: &str| rules.iter().any(|(_, r)| applies(r, path));
        let shadow_only = rules.iter().all(|(_, r)| r.mode < Mode::Warn);
        let sources = match source::collect(req, ctx.deadline, wanted) {
            Ok(sources) => sources,
            Err(_) if shadow_only => {
                rules.iter().for_each(|(id, _)| self.skipped.count(id));
                return Ok(Vec::new());
            }
            Err(e) => return Err(e),
        };
        let mut findings = Vec::new();
        for (id, rule) in &rules {
            for source in sources.iter().filter(|s| applies(rule, &s.path)) {
                let result = if Instant::now() >= ctx.deadline {
                    Err("deadline passed".to_owned())
                } else {
                    self.file(id, rule, source, &mut findings)
                };
                match result {
                    Ok(()) => {}
                    Err(_) if rule.mode < Mode::Warn => self.skipped.count(id),
                    Err(e) => return Err(EvalError(e)),
                }
            }
        }
        Ok(findings)
    }

    fn health(&self) -> HealthReport {
        self.skipped.health(ID)
    }
}
