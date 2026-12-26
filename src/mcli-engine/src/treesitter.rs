//! Tree-sitter query rules.

use std::ops::{ControlFlow, Range};
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use mcli_contracts::{Engine, Finding as Report, HealthReport, HookEvalRequest, Patch};
use mcli_core::{Decision, Mode};
use mcli_domain::host::{EvalContext, EvalError, Evaluator};
use mcli_domain::policy::{Finding, RulePolicy};
use tree_sitter::{
    Node, ParseOptions, Parser, Query, QueryCursor, QueryCursorOptions, StreamingIterator, Tree,
};

use crate::cache::{hash, Cache, Hash};
use crate::remediate::{self, Edit, Fix};
use crate::source::{self, Source};
use crate::Skipped;

pub(crate) const ID: &str = "treesitter";

/// Matches in progress per query before it is given up as incomplete.
const MATCH_LIMIT: u32 = 10_000;
/// Findings per rule and file.
const MAX_FINDINGS: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Grammar {
    TypeScript,
    Tsx,
    Python,
    Go,
}

impl Grammar {
    fn of_path(path: &str) -> Option<Self> {
        let (_, extension) = path.rsplit_once('.')?;
        match extension {
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "py" | "pyi" => Some(Self::Python),
            "go" => Some(Self::Go),
            _ => None,
        }
    }

    /// The grammars a rule written for `language` runs on.
    fn of_language(language: &str) -> &'static [Self] {
        match language {
            "typescript" => &[Self::TypeScript, Self::Tsx],
            "python" => &[Self::Python],
            "go" => &[Self::Go],
            _ => &[],
        }
    }

    fn language(self) -> tree_sitter::Language {
        match self {
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
        }
    }
}

/// A rule's language name for a path, as the Wasm ABI passes it.
pub(crate) fn language_of(path: &str) -> &'static str {
    match Grammar::of_path(path) {
        Some(Grammar::TypeScript | Grammar::Tsx) => "typescript",
        Some(Grammar::Python) => "python",
        Some(Grammar::Go) => "go",
        None => "",
    }
}

struct Compiled {
    query: Query,
    violation: u32,
    message: Option<String>,
    fix: Option<Fix>,
}

type CompiledKey = (Grammar, Hash, Option<Hash>);

static QUERIES: LazyLock<Cache<CompiledKey, Result<Compiled, String>>> =
    LazyLock::new(|| Cache::new(4096));
static TREES: LazyLock<Cache<(Grammar, Hash), Tree>> = LazyLock::new(|| Cache::new(16));

fn compiled(rule: &RulePolicy, grammar: Grammar) -> Result<Arc<Result<Compiled, String>>, String> {
    let body = rule.body.as_ref().ok_or("the rule has no body")?;
    if body.engine != Engine::Treesitter {
        return Err("the body is not a tree-sitter query".into());
    }
    let key = (
        grammar,
        hash(&body.source),
        body.remediation.as_ref().map(|r| hash(r.as_bytes())),
    );
    Ok(QUERIES.get(&key).unwrap_or_else(|| {
        QUERIES.insert(
            key,
            compile(&body.source, body.remediation.as_deref(), grammar),
        )
    }))
}

fn compile(source: &[u8], fix: Option<&str>, grammar: Grammar) -> Result<Compiled, String> {
    let source = std::str::from_utf8(source).map_err(|_| "the query is not UTF-8")?;
    let query = Query::new(&grammar.language(), source).map_err(|e| e.to_string())?;
    let violation =
        violation_capture(&query, source).ok_or("the query has no `@violation` capture")?;
    let mut message = None;
    for pattern in 0..query.pattern_count() {
        // An unknown predicate would be ignored, which widens the rule.
        if !query.general_predicates(pattern).is_empty()
            || !query.property_predicates(pattern).is_empty()
        {
            return Err("the query uses a predicate that is not supported".into());
        }
        message = message.or_else(|| {
            query
                .property_settings(pattern)
                .iter()
                .find(|p| &*p.key == "message")
                .and_then(|p| p.value.as_deref().map(str::to_owned))
        });
    }
    // Without `#set! message`, the query's first comment says what it finds.
    let message = message.or_else(|| {
        let first = source.lines().map(str::trim).find(|l| !l.is_empty())?;
        let text = first.strip_prefix(';')?.trim_start_matches(';').trim();
        (!text.is_empty()).then(|| text.to_owned())
    });
    let fix = fix
        .map(|text| Fix::parse(text, query.capture_names()))
        .transpose()?;
    Ok(Compiled {
        query,
        violation,
        message,
        fix,
    })
}

/// `@violation`, or else the only capture that no predicate reads, as in the
/// golden pack.
fn violation_capture(query: &Query, source: &str) -> Option<u32> {
    if let Some(index) = query.capture_index_for_name("violation") {
        return Some(index);
    }
    let predicates: Vec<&str> = source
        .match_indices("(#")
        .map(|(at, _)| source[at..].split(')').next().unwrap_or_default())
        .collect();
    let mut free = query.capture_names().iter().filter(|name| {
        !predicates.iter().any(|p| {
            p.split_whitespace()
                .any(|word| word.strip_prefix('@') == Some(**name))
        })
    });
    match (free.next(), free.next()) {
        (Some(name), None) => query.capture_index_for_name(name),
        _ => None,
    }
}

/// Whether the rule compiles for every grammar it runs on.
pub(crate) fn check(rule: &RulePolicy) -> Result<(), String> {
    let language = rule
        .body
        .as_ref()
        .and_then(|b| b.language.as_deref())
        .ok_or("the rule names no language")?;
    let grammars = Grammar::of_language(language);
    if grammars.is_empty() {
        return Err(format!("language `{language}` is not supported"));
    }
    for grammar in grammars {
        if let Err(e) = &*compiled(rule, *grammar)? {
            return Err(e.clone());
        }
    }
    Ok(())
}

fn expired() -> EvalError {
    EvalError("deadline passed".into())
}

fn parse(grammar: Grammar, text: &str, deadline: Instant) -> Result<Arc<Tree>, EvalError> {
    let key = (grammar, hash(text.as_bytes()));
    if let Some(tree) = TREES.get(&key) {
        return Ok(tree);
    }
    let mut parser = Parser::new();
    parser
        .set_language(&grammar.language())
        .map_err(|_| EvalError("grammar version mismatch".into()))?;
    let bytes = text.as_bytes();
    let mut late = |_: &tree_sitter::ParseState| {
        if Instant::now() >= deadline {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let tree = parser
        .parse_with_options(
            &mut |at, _| bytes.get(at..).unwrap_or_default(),
            None,
            Some(ParseOptions::new().progress_callback(&mut late)),
        )
        .ok_or_else(expired)?;
    Ok(TREES.insert(key, tree))
}

/// One match of a rule.
struct Hit {
    range: Range<usize>,
    line: u64,
    edit: Option<Edit>,
}

/// The rule's matches in source order; `with_edits` also works out their fixes.
fn run(
    compiled: &Compiled,
    tree: &Tree,
    text: &str,
    deadline: Instant,
    with_edits: bool,
) -> Result<Vec<Hit>, EvalError> {
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(MATCH_LIMIT);
    let mut stopped = false;
    let mut late = |_: &tree_sitter::QueryCursorState| {
        if Instant::now() >= deadline {
            stopped = true;
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let mut hits: Vec<Hit> = Vec::new();
    {
        let mut matches = cursor.matches_with_options(
            &compiled.query,
            tree.root_node(),
            text.as_bytes(),
            QueryCursorOptions::new().progress_callback(&mut late),
        );
        while let Some(found) = matches.next() {
            let captured = |name: &str| -> Option<Node> {
                let index = compiled.query.capture_index_for_name(name)?;
                found.nodes_for_capture_index(index).next()
            };
            for node in found.nodes_for_capture_index(compiled.violation) {
                let edit = compiled
                    .fix
                    .as_ref()
                    .filter(|_| with_edits)
                    .and_then(|fix| fix.edit(node, &captured, text));
                hits.push(Hit {
                    range: node.byte_range(),
                    line: node.start_position().row as u64 + 1,
                    edit,
                });
            }
            if hits.len() >= MAX_FINDINGS || Instant::now() >= deadline {
                break;
            }
        }
    }
    if stopped || Instant::now() >= deadline {
        return Err(expired());
    }
    if cursor.did_exceed_match_limit() {
        return Err(EvalError("the query has too many partial matches".into()));
    }
    hits.sort_by_key(|h| (h.range.start, h.range.end));
    hits.dedup_by(|a, b| a.range == b.range);
    Ok(hits)
}

struct Active<'a> {
    id: &'a str,
    rule: &'a RulePolicy,
    language: &'a str,
}

#[derive(Default)]
pub struct TreeSitterEvaluator {
    skipped: Skipped,
}

impl TreeSitterEvaluator {
    /// Runs every rule on one file, then builds one patch from the enforced
    /// rules that have a fix, in priority order.
    fn file(
        &self,
        source: &Source,
        grammar: Grammar,
        rules: &[Active],
        deadline: Instant,
        out: &mut Vec<Finding>,
    ) -> Result<(), EvalError> {
        const BOM: char = '\u{feff}';
        let (bom, text) = match source.content.strip_prefix(BOM) {
            Some(rest) => (BOM.len_utf8(), rest),
            None => (0, source.content.as_str()),
        };
        let language = language_of(&source.path);
        let mut tree = None;
        let mut found = Vec::new();
        for active in rules.iter().filter(|a| a.language == language) {
            let shadow = active.rule.mode < Mode::Warn;
            // Shadow rules come last and may run out of time harmlessly.
            let result = (|| {
                if Instant::now() >= deadline {
                    return Err(expired());
                }
                let compiled = compiled(active.rule, grammar).map_err(EvalError)?;
                let ready = match &*compiled {
                    Ok(ready) => ready,
                    Err(e) => return Err(EvalError(e.clone())),
                };
                if tree.is_none() {
                    tree = Some(parse(grammar, text, deadline)?);
                }
                let tree = tree.as_ref().ok_or_else(expired)?;
                let patching = active.rule.mode == Mode::Enforce && source.exact;
                let hits = run(ready, tree, text, deadline, patching)?;
                Ok((Arc::clone(&compiled), hits))
            })();
            match result {
                Ok((_, hits)) if hits.is_empty() => {}
                Ok((compiled, hits)) => found.push((active, compiled, hits)),
                Err(_) if shadow => self.skipped.count(active.id),
                Err(e) => return Err(e),
            }
        }
        let Some(tree) = tree else { return Ok(()) };

        // `found` is already in (priority, id) order.
        let mut accepted: Vec<Edit> = Vec::new();
        let mut imports: Vec<&str> = Vec::new();
        let mut fixed: Vec<usize> = Vec::new();
        let mut patched = None;
        for (index, (_, compiled, hits)) in found.iter().enumerate() {
            let Ok(ready) = &**compiled else { continue };
            let Some(fix) = &ready.fix else { continue };
            // A rule is fixed completely or not at all.
            let Some(edits) = hits
                .iter()
                .map(|h| h.edit.clone())
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let Some(candidate) = remediate::merge(&accepted, edits) else {
                continue;
            };
            let mut wanted = imports.clone();
            wanted.extend(fix.imports().iter().map(String::as_str));
            let Some(next) =
                remediate::rewrite(text, &candidate, &wanted, grammar, &tree, deadline)
            else {
                continue;
            };
            let Ok(next_tree) = parse(grammar, &next, deadline) else {
                continue;
            };
            if remediate::errors(&next_tree) > remediate::errors(&tree) {
                continue;
            }
            let clean = fixed.iter().copied().chain([index]).all(|i| {
                let Ok(ready) = &*found[i].1 else {
                    return false;
                };
                run(ready, &next_tree, &next, deadline, false).is_ok_and(|h| h.is_empty())
            });
            if !clean {
                continue;
            }
            accepted = candidate;
            imports = wanted;
            fixed.push(index);
            patched = Some(next);
        }
        let patch: Option<Patch> = patched.and_then(|next| {
            let new = format!("{}{next}", &source.content[..bom]);
            crate::patch::make(source.relative.as_deref()?, &source.content, &new)
        });

        for (index, (active, compiled, hits)) in found.iter().enumerate() {
            let Ok(ready) = &**compiled else { continue };
            let message = ready
                .message
                .clone()
                .unwrap_or_else(|| format!("matched rule {}", active.id));
            for hit in hits {
                out.push(Finding {
                    report: Report {
                        rule_id: active.id.to_owned(),
                        severity: active.rule.severity,
                        message: message.clone(),
                        path: Some(source.path.clone()),
                        line: Some(hit.line),
                        concepts: active.rule.concepts.clone(),
                    },
                    verdict: if ready.fix.is_some() {
                        Decision::Patch
                    } else {
                        Decision::Deny
                    },
                    patch: patch.clone().filter(|_| fixed.contains(&index)),
                    escalation: None,
                });
            }
        }
        Ok(())
    }
}

impl Evaluator for TreeSitterEvaluator {
    fn id(&self) -> &str {
        ID
    }

    fn evaluate(
        &self,
        req: &HookEvalRequest,
        ctx: &EvalContext,
    ) -> Result<Vec<Finding>, EvalError> {
        let mut rules: Vec<Active> = ctx
            .snapshot
            .rules
            .iter()
            .filter(|(_, r)| r.evaluator == ID && r.mode != Mode::Off && r.runs_on(req.trigger))
            .map(|(id, rule)| Active {
                id,
                rule,
                language: rule
                    .body
                    .as_ref()
                    .and_then(|b| b.language.as_deref())
                    .unwrap_or_default(),
            })
            .collect();
        rules.sort_by_key(|a| (a.rule.mode < Mode::Warn, a.rule.priority, a.id));
        // A rule with no usable language can never match a file: say so.
        for broken in rules
            .iter()
            .filter(|a| Grammar::of_language(a.language).is_empty())
        {
            if broken.rule.mode >= Mode::Warn {
                return Err(EvalError("a rule names no supported language".into()));
            }
            self.skipped.count(broken.id);
        }

        let wanted = |path: &str| {
            let language = language_of(path);
            rules.iter().any(|a| a.language == language)
        };
        let shadow_only = rules.iter().all(|a| a.rule.mode < Mode::Warn);
        let sources = match source::collect(req, ctx.deadline, wanted) {
            Ok(sources) => sources,
            Err(_) if shadow_only => {
                rules.iter().for_each(|a| self.skipped.count(a.id));
                return Ok(Vec::new());
            }
            Err(e) => return Err(e),
        };
        let mut findings = Vec::new();
        for source in &sources {
            if let Some(grammar) = Grammar::of_path(&source.path) {
                self.file(source, grammar, &rules, ctx.deadline, &mut findings)?;
            }
        }
        Ok(findings)
    }

    fn health(&self) -> HealthReport {
        self.skipped.health(ID)
    }
}
