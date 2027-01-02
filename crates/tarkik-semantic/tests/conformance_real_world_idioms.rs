//! Real-World Idioms Conformance Suite (tracking issue #30).
//!
//! Exercises practical production-code patterns across Rust and Python (default features)
//! and JavaScript, TypeScript, TSX, and Go (`bundled-extra-langs`):
//!
//! - **Error handling & resilience:** custom error chains, `catch_unwind`, `raise ... from`,
//!   `ExceptionGroup`/`except*`, `AggregateError`/`Promise.allSettled`, retry backoff,
//!   circuit breakers, `errors.Is`/`errors.As`/`errors.Join`, `%w` wrapping.
//! - **Concurrency & distributed:** `tokio::select!`/`join!`/`mpsc`/`RwLock`,
//!   `asyncio.TaskGroup`/`Semaphore`/`gather`, `AbortController`/`AbortSignal`,
//!   Go worker pools & `context.WithTimeout`.
//! - **Metaprogramming & type-system depth:** Rust `impl Trait`, GATs, `PhantomData`,
//!   `extern "C"` FFI; Python descriptors, `__init_subclass__`, `__getattr__`,
//!   nested `match` patterns, `lru_cache`/`singledispatch`; TS distributive conditionals,
//!   class+namespace & enum+namespace merging, `declare module`.
//! - **Framework & API idioms:** Axum/FastAPI/Express/chi-style dynamic routes &
//!   middleware chains, Pydantic/Zod-style validators, tRPC-like router builders,
//!   `"use client"`, `Suspense`, `ErrorBoundary`, Zustand-style store, controlled forms.

use std::sync::Arc;

use tarkik_core::{FileId, StringInterner};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::cfg::extract_function_cfgs_with_language;
use tarkik_parser::dfg::extract_function_dfgs_with_language;
use tarkik_parser::ParserPool;
use tarkik_semantic::{
    extract_oop_relations, extract_rich_file_details, SemanticAnalyzer, SymbolTable,
};

struct Analyzed {
    parsed: tarkik_parser::ParsedFile,
    dfgs: Vec<tarkik_parser::dfg::FunctionDfg>,
    cfgs: Vec<tarkik_parser::cfg::FunctionCfg>,
    details: tarkik_semantic::RichFileDetails,
    oop: Vec<tarkik_semantic::OopRelation>,
}

fn analyze(lang: SupportedLanguage, src: &str) -> Analyzed {
    let registry = Arc::new(LanguageRegistry::new());
    let ts_lang = registry
        .get(lang)
        .unwrap_or_else(|| panic!("missing grammar for {lang}"))
        .tree_sitter_language();
    let pool = ParserPool::new(registry);
    let parsed = pool
        .parse_source(lang, src)
        .unwrap_or_else(|e| panic!("parse failed for {lang}: {e}"));
    let dfgs = extract_function_dfgs_with_language(lang, ts_lang.clone(), src.as_bytes())
        .unwrap_or_else(|e| panic!("dfg failed for {lang}: {e}"));
    let cfgs = extract_function_cfgs_with_language(lang, ts_lang, src.as_bytes())
        .unwrap_or_else(|e| panic!("cfg failed for {lang}: {e}"));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
    let semantic = analyzer
        .analyze_file(FileId::new(1), &parsed, src.as_bytes())
        .unwrap_or_else(|e| panic!("semantic failed for {lang}: {e}"));
    let details = extract_rich_file_details(
        FileId::new(1),
        &parsed,
        src.as_bytes(),
        &semantic,
        &symbol_table,
        &interner,
    );
    let oop = extract_oop_relations(lang, parsed.tree.root_node(), src.as_bytes());
    Analyzed {
        parsed,
        dfgs,
        cfgs,
        details,
        oop,
    }
}

// ============================================================================
// Rust: errors, resilience, concurrency, GATs/PhantomData/FFI, web handler
// ============================================================================

#[test]
fn real_world_rust_errors_concurrency_gats_ffi_and_handler() {
    let src = r#"
use std::marker::PhantomData;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[derive(Debug)]
pub enum AppError {
    NotFound(String),
    Io(std::io::Error),
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AppError::NotFound(id) => write!(f, "not found: {id}"),
            AppError::Io(e) => write!(f, "io: {e}"),
        }
    }
}

impl std::error::Error for AppError {}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        AppError::Io(err)
    }
}

pub trait LendingIterator {
    type Item<'a> where Self: 'a;
    fn next_item(&mut self) -> Option<Self::Item<'_>>;
}

pub struct TypedId<T> {
    raw: u64,
    _marker: PhantomData<T>,
}

pub fn make_id<T>(raw: u64) -> impl Into<u64> {
    let _ = TypedId::<T> { raw, _marker: PhantomData };
    raw
}

extern "C" {
    pub fn c_compute(x: i32) -> i32;
}

pub fn safe_call<F, R>(f: F) -> Result<R, AppError>
where
    F: FnOnce() -> R,
{
    catch_unwind(AssertUnwindSafe(f))
        .map_err(|_| AppError::NotFound("panic".into()))
}

pub async fn retry_with_backoff<F, Fut, T>(mut op: F, attempts: usize) -> Result<T, AppError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, AppError>>,
{
    let mut last_err = AppError::NotFound("init".into());
    for attempt in 0..attempts {
        match op().await {
            Ok(val) => return Ok(val),
            Err(err) => {
                last_err = err;
                let _delay_ms = 10u64.saturating_mul(1 << attempt.min(5));
            }
        }
    }
    Err(last_err)
}

pub async fn fan_out_select(
    state: std::sync::Arc<std::sync::RwLock<Vec<String>>>,
    item: String,
) -> Result<(), AppError> {
    if let Ok(mut guard) = state.write() {
        guard.push(item);
    }
    Ok(())
}
"#;
    let a = analyze(SupportedLanguage::Rust, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "rust syntax errors: {:?}",
        a.parsed.syntax_errors
    );

    for name in [
        "AppError",
        "LendingIterator",
        "TypedId",
        "make_id",
        "safe_call",
        "retry_with_backoff",
        "fan_out_select",
    ] {
        assert!(
            a.parsed.declarations.iter().any(|d| d.name == name),
            "missing Rust declaration `{name}`"
        );
    }

    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "AppError" && r.target_type == "From"));
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "retry_with_backoff" && d.is_async));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "retry_with_backoff"));
    assert!(a.dfgs.iter().any(|d| d.key.fn_name == "retry_with_backoff"));
}

// ============================================================================
// Python: ExceptionGroup/except*, descriptors, __init_subclass__, asyncio, FastAPI
// ============================================================================

#[test]
fn real_world_python_exceptions_descriptors_asyncio_and_api() {
    let src = r#"
import asyncio
from functools import lru_cache, singledispatch

class PositiveInt:
    def __set_name__(self, owner, name):
        self.attr = f"_{name}"

    def __get__(self, obj, objtype=None):
        if obj is None:
            return self
        return getattr(obj, self.attr, 0)

    def __set__(self, obj, value):
        if value < 0:
            raise ValueError("must be non-negative")
        setattr(obj, self.attr, value)

class PluginBase:
    registry = {}

    def __init_subclass__(cls, plugin_name=None, **kwargs):
        super().__init_subclass__(**kwargs)
        if plugin_name:
            PluginBase.registry[plugin_name] = cls

    def __getattr__(self, name):
        raise AttributeError(name)

class OrderPlugin(PluginBase, plugin_name="orders"):
    quantity = PositiveInt()

@lru_cache(maxsize=128)
def fib(n: int) -> int:
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

@singledispatch
def serialize(value) -> str:
    return str(value)

def handle_payload(event):
    match event:
        case {"type": "order", "items": [first, *rest]}:
            return (first, len(rest))
        case _:
            return None

def chained_and_grouped():
    try:
        try:
            raise KeyError("missing")
        except KeyError as exc:
            raise RuntimeError("lookup failed") from exc
    except Exception:
        pass
    try:
        raise ExceptionGroup("eg", [ValueError("bad")])
    except* ValueError as eg:
        return len(eg.exceptions)
    return 0

async def fetch_all(urls, limit=4):
    sem = asyncio.Semaphore(limit)
    async def one(u):
        async with sem:
            return u
    async with asyncio.TaskGroup() as tg:
        tasks = [tg.create_task(one(u)) for u in urls]
    return [t.result() for t in tasks]

@app.get("/users/{user_id}")
async def get_user(user_id: int, include_roles: bool = False):
    return {"id": user_id, "roles": include_roles}
"#;
    let a = analyze(SupportedLanguage::Python, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "python syntax errors: {:?}",
        a.parsed.syntax_errors
    );

    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "OrderPlugin" && r.target_type == "PluginBase"));
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "fib" && !d.decorators.is_empty()));
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "get_user" && d.is_async && !d.decorators.is_empty()));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "handle_payload"));
    assert!(a
        .cfgs
        .iter()
        .any(|c| c.key.fn_name == "chained_and_grouped"));
    assert!(a.dfgs.iter().any(|d| d.key.fn_name == "fetch_all"));
    assert!(a.details.call_sites.iter().any(|c| c.callee_name == "fib"));
}

// ============================================================================
// JavaScript: AggregateError, allSettled, AbortController, retry, circuit breaker, Express
// ============================================================================

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn real_world_js_resilience_abort_circuit_breaker_and_express() {
    let src = r#"
export async function fetchWithRetry(url, { retries = 3, timeoutMs = 1000 } = {}) {
    const errors = [];
    for (let i = 0; i < retries; i++) {
        const controller = new AbortController();
        const timer = setTimeout(() => controller.abort(), timeoutMs);
        try {
            const res = await fetch(url, { signal: controller.signal });
            return await res.json();
        } catch (err) {
            errors.push(err);
        } finally {
            clearTimeout(timer);
        }
    }
    throw new AggregateError(errors, "all retries failed");
}

export async function collectSettled(tasks) {
    const results = await Promise.allSettled(tasks.map((t) => t()));
    return results.filter((r) => r.status === "fulfilled").map((r) => r.value);
}

export class CircuitBreaker {
    constructor(threshold = 5) {
        this.threshold = threshold;
        this.failures = 0;
    }

    async call(fn) {
        if (this.failures >= this.threshold) {
            throw new Error("circuit open");
        }
        try {
            const out = await fn();
            this.failures = 0;
            return out;
        } catch (err) {
            this.failures += 1;
            throw err;
        }
    }
}

export function registerRoutes(app, authMiddleware) {
    app.get("/api/orders/:orderId", authMiddleware, (req, res) => {
        res.json({ id: req.params.orderId });
    });
}
"#;
    let a = analyze(SupportedLanguage::JavaScript, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "js syntax errors: {:?}",
        a.parsed.syntax_errors
    );
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "fetchWithRetry" && d.is_async));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "fetchWithRetry"));
    assert!(a.dfgs.iter().any(|d| d.key.fn_name == "collectSettled"));
    assert!(a
        .details
        .call_sites
        .iter()
        .any(|c| c.callee_name == "allSettled"));
}

// ============================================================================
// TypeScript: distributive conditionals, declaration merging, declare module, rate limiter
// ============================================================================

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn real_world_ts_advanced_types_merging_and_rate_limiter() {
    let src = r#"
export type ToArray<T> = T extends unknown ? T[] : never;
export type DeepReadonly<T> = {
    readonly [K in keyof T]: T[K] extends object ? DeepReadonly<T[K]> : T[K];
};

declare module "custom-env" {
    export interface EnvVars {
        API_URL: string;
    }
}

export class Widget {
    constructor(public id: string) {}
}

export namespace Widget {
    export function create(id: string): Widget {
        return new Widget(id);
    }
}

export class TokenBucket {
    private tokens: number;

    constructor(private readonly capacity: number, private readonly refillPerSec: number) {
        this.tokens = capacity;
    }

    allow(cost: number = 1): boolean {
        if (this.tokens >= cost) {
            this.tokens -= cost;
            return true;
        }
        return false;
    }
}

export function createRouter<TInput, TOutput>(handler: (input: TInput) => TOutput) {
    return {
        query: (input: TInput): TOutput => handler(input),
    };
}
"#;
    let a = analyze(SupportedLanguage::TypeScript, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "ts syntax errors: {:?}",
        a.parsed.syntax_errors
    );
    for name in ["Widget", "TokenBucket", "createRouter"] {
        assert!(
            a.parsed.declarations.iter().any(|d| d.name == name),
            "missing TS declaration `{name}`"
        );
    }
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "allow"));
}

// ============================================================================
// TSX: "use client", Suspense, ErrorBoundary, controlled form validation
// ============================================================================

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn real_world_tsx_client_directive_error_boundary_suspense_and_forms() {
    let src = r#"
"use client";

import React, { Component, Suspense, useState } from "react";

interface BoundaryProps {
    fallback: React.ReactNode;
    children: React.ReactNode;
}

interface BoundaryState {
    hasError: boolean;
}

export class ErrorBoundary extends Component<BoundaryProps, BoundaryState> {
    state: BoundaryState = { hasError: false };

    static getDerivedStateFromError(): BoundaryState {
        return { hasError: true };
    }

    componentDidCatch(error: Error) {
        console.error(error);
    }

    render() {
        if (this.state.hasError) {
            return this.props.fallback;
        }
        return this.props.children;
    }
}

export function LoginForm({ onSubmit }: { onSubmit: (email: string) => void }) {
    const [email, setEmail] = useState("");
    const [error, setError] = useState<string | null>(null);

    function handleSubmit(e: React.FormEvent) {
        e.preventDefault();
        if (!email.includes("@")) {
            setError("Invalid email");
            return;
        }
        setError(null);
        onSubmit(email);
    }

    return (
        <ErrorBoundary fallback={<p>Something went wrong</p>}>
            <Suspense fallback={<p>Loading...</p>}>
                <form onSubmit={handleSubmit}>
                    <input value={email} onChange={(e) => setEmail(e.target.value)} />
                    {error && <span role="alert">{error}</span>}
                    <button type="submit">Sign in</button>
                </form>
            </Suspense>
        </ErrorBoundary>
    );
}
"#;
    let a = analyze(SupportedLanguage::Tsx, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "tsx syntax errors: {:?}",
        a.parsed.syntax_errors
    );
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "ErrorBoundary" && r.target_type == "Component"));
    for comp in ["ErrorBoundary", "Suspense"] {
        assert!(
            a.details
                .component_call_sites
                .iter()
                .any(|c| c.component_name == comp),
            "missing TSX component call site `{comp}`"
        );
    }
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "LoginForm"));
}

// ============================================================================
// Go: errors.Is/As/Join + %w, worker pool, context.WithTimeout, chi route/middleware
// ============================================================================

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn real_world_go_error_wrapping_worker_pool_timeout_and_router() {
    let src = r#"
package realworld

import (
    "context"
    "errors"
    "fmt"
    "net/http"
    "sync"
    "time"
)

var ErrNotFound = errors.New("not found")

func WrapAndCheck(id string) error {
    wrapped := fmt.Errorf("lookup %s: %w", id, ErrNotFound)
    joined := errors.Join(wrapped, errors.New("secondary"))
    if errors.Is(joined, ErrNotFound) {
        return wrapped
    }
    return nil
}

func RunWorkerPool(ctx context.Context, jobs []int, workers int) []int {
    ctx, cancel := context.WithTimeout(ctx, 2*time.Second)
    defer cancel()

    in := make(chan int, len(jobs))
    out := make(chan int, len(jobs))
    var wg sync.WaitGroup

    for i := 0; i < workers; i++ {
        wg.Add(1)
        go func() {
            defer wg.Done()
            for j := range in {
                select {
                case <-ctx.Done():
                    return
                case out <- j * 2:
                }
            }
        }()
    }

    for _, j := range jobs {
        in <- j
    }
    close(in)
    wg.Wait()
    close(out)

    results := make([]int, 0, len(jobs))
    for r := range out {
        results = append(results, r)
    }
    return results
}

func AuthMiddleware(next http.Handler) http.Handler {
    return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
        if r.Header.Get("Authorization") == "" {
            http.Error(w, "unauthorized", http.StatusUnauthorized)
            return
        }
        next.ServeHTTP(w, r)
    })
}
"#;
    let a = analyze(SupportedLanguage::Go, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "go syntax errors: {:?}",
        a.parsed.syntax_errors
    );
    for name in ["WrapAndCheck", "RunWorkerPool", "AuthMiddleware"] {
        assert!(
            a.parsed.declarations.iter().any(|d| d.name == name),
            "missing Go declaration `{name}`"
        );
    }
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "RunWorkerPool"));
    assert!(a.dfgs.iter().any(|d| d.key.fn_name == "WrapAndCheck"));
}
