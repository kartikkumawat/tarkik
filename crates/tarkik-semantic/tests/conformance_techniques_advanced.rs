//! Advanced Programming Techniques Conformance Suite (tracking issue #30).
//!
//! Exercises a broad catalog of real-world coding techniques across Rust and Python
//! (default features) and JavaScript, TypeScript, TSX, and Go (`bundled-extra-langs`):
//!
//! - **Rust**: macros, lifetimes/HRTB, associated types, `dyn Trait`, supertraits,
//!   `const fn`, `unsafe fn`, `pub(crate)`, tuple/unit structs, rich enums, `if let`,
//!   `while let`, `let ... else`, labeled loop breaks, iterator folds/flat_map,
//!   `Arc<Mutex<T>>`, `From`/`Into`/`Default`, nested `#[cfg(test)]` modules.
//! - **Python**: generators (`yield`/`yield from`), async generators, context managers
//!   (`with`/`async with`), decorator factories, `@staticmethod`/`@classmethod`/`@abstractmethod`,
//!   `*args`/`**kwargs`/keyword-only/positional-only, walrus (`:=`), nested comprehensions,
//!   starred unpacking, `nonlocal`/`global`, diamond multiple inheritance + `super()`,
//!   `Protocol`/`TypeVar`/`Generic`/`Callable`.
//! - **JavaScript**: `function*`/`yield*`, `async function*`/`for await...of`,
//!   private fields/methods (`#secret`), static blocks, IIFE, currying, rest/spread,
//!   nested destructuring with defaults & rename, labeled breaks, `??=`/`&&=`/`||=`,
//!   tagged template literals, dynamic `import()`, optional catch binding, BigInt.
//! - **TypeScript**: discriminated unions, type guards (`is`/`asserts`), `satisfies`,
//!   `as const`, conditional/mapped/template-literal types, `infer`, `keyof`, `typeof`,
//!   enums/`const enum`, namespaces, interface declaration merging, parameter properties,
//!   overloads, generic defaults, decorators.
//! - **TSX**: default component parameters (`decl.parameters_defaults`), `React.memo`,
//!   `React.forwardRef`, compound components, generic JSX components, fragments,
//!   event handlers, nested ternary + keyed `.map()`, `children` composition, context.
//! - **Go**: struct embedding, interface composition, value vs pointer receiver method sets,
//!   named returns + naked `return`, `defer`/`recover`, variadics, `range` over channel/map,
//!   `sync.WaitGroup` + goroutines, `context.Context`, `init()`, type assertions, `iota`,
//!   struct tags, closure factories, recursive anonymous functions.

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
    #[cfg_attr(not(feature = "bundled-extra-langs"), allow(dead_code))]
    symbol_table: Arc<SymbolTable>,
    #[cfg_attr(not(feature = "bundled-extra-langs"), allow(dead_code))]
    interner: Arc<StringInterner>,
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
        symbol_table,
        interner,
    }
}

// ============================================================================
// Rust
// ============================================================================

#[test]
fn adv_rust_macros_lifetimes_hrtb_traits_enums_and_control_flow() {
    let src = r#"
use std::sync::{Arc, Mutex};

macro_rules! make_getter {
    ($name:ident, $ty:ty) => {
        pub fn $name(&self) -> &$ty {
            &self.$name
        }
    };
}

pub trait Base {
    type Output;
    fn compute(&self) -> Self::Output;
}

pub trait Extended: Base {
    fn describe(&self) -> &'static str;
}

pub struct Marker;
pub struct Wrapper(pub i32);

pub enum Event {
    Quit,
    Move { x: i32, y: i32 },
    Write(String),
}

pub struct Service {
    name: String,
    state: Arc<Mutex<Vec<i32>>>,
}

impl Service {
    make_getter!(name, String);

    pub const fn max_retries() -> u32 {
        3
    }

    pub(crate) unsafe fn raw_ptr_len(ptr: *const u8, len: usize) -> usize {
        if ptr.is_null() { 0 } else { len }
    }

    pub fn push(&self, v: i32) {
        if let Ok(mut guard) = self.state.lock() {
            guard.push(v);
        }
    }
}

impl Base for Service {
    type Output = usize;
    fn compute(&self) -> Self::Output {
        self.name.len()
    }
}

impl Extended for Service {
    fn describe(&self) -> &'static str {
        "service"
    }
}

pub fn apply_hrtb<F>(f: F, s: &str) -> usize
where
    F: for<'a> Fn(&'a str) -> usize,
{
    f(s)
}

pub fn use_dyn(item: &dyn Base<Output = usize>) -> usize {
    item.compute()
}

pub fn let_else_and_while_let(opt: Option<i32>, mut stack: Vec<i32>) -> i32 {
    let Some(base) = opt else {
        return -1;
    };
    let mut sum = base;
    while let Some(top) = stack.pop() {
        sum += top;
    }
    sum
}

pub fn labeled_nested_loop(matrix: &[Vec<i32>], target: i32) -> Option<(usize, usize)> {
    let mut found = None;
    'outer: for (r, row) in matrix.iter().enumerate() {
        for (c, &val) in row.iter().enumerate() {
            if val == target {
                found = Some((r, c));
                break 'outer;
            }
            if val < 0 {
                continue 'outer;
            }
        }
    }
    found
}

pub fn iterator_combinators(pairs: Vec<(i32, i32)>, offset: i32) -> i32 {
    pairs
        .into_iter()
        .flat_map(|(a, b)| [a, b])
        .zip(0..)
        .fold(offset, |acc, (v, idx)| acc + v + idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inner_unit_test() {
        assert_eq!(Service::max_retries(), 3);
    }
}
"#;
    let a = analyze(SupportedLanguage::Rust, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "rust syntax errors: {:?}",
        a.parsed.syntax_errors
    );

    // Core declarations discovered
    for name in [
        "Base",
        "Extended",
        "Marker",
        "Wrapper",
        "Event",
        "Service",
        "apply_hrtb",
        "use_dyn",
        "let_else_and_while_let",
        "labeled_nested_loop",
        "iterator_combinators",
        "inner_unit_test",
    ] {
        assert!(
            a.parsed.declarations.iter().any(|d| d.name == name),
            "missing Rust declaration `{name}`"
        );
    }

    // Trait supertrait & impl relations
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "Service" && r.target_type == "Base"));
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "Service" && r.target_type == "Extended"));

    // CFG extracted for labeled loop and let-else/while-let
    let nested_cfg = a
        .cfgs
        .iter()
        .find(|c| c.key.fn_name == "labeled_nested_loop")
        .expect("labeled_nested_loop cfg");
    assert!(nested_cfg.edges.len() >= 4);

    assert!(a
        .cfgs
        .iter()
        .any(|c| c.key.fn_name == "let_else_and_while_let"));

    // DFG captures `offset` inside fold closure
    let iter_dfg = a
        .dfgs
        .iter()
        .find(|d| d.key.fn_name == "iterator_combinators")
        .expect("iterator_combinators dfg");
    assert!(iter_dfg.bindings.iter().any(|b| b.name == "offset"));
}

#[test]
fn adv_rust_from_into_default_and_builder_chaining() {
    let src = r#"
#[derive(Default)]
pub struct Config {
    host: String,
    port: u16,
}

impl Config {
    pub fn host(mut self, h: impl Into<String>) -> Self {
        self.host = h.into();
        self
    }

    pub fn port(mut self, p: u16) -> Self {
        self.port = p;
        self
    }
}

impl From<&str> for Config {
    fn from(s: &str) -> Self {
        Config::default().host(s).port(8080)
    }
}

pub fn build_cfg() -> Config {
    Config::from("localhost")
}
"#;
    let a = analyze(SupportedLanguage::Rust, src);
    assert!(a.parsed.syntax_errors.is_empty());
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "Config" && r.target_type == "From"));
    assert!(a.details.call_sites.iter().any(|c| c.callee_name == "from"));
}

// ============================================================================
// Python
// ============================================================================

#[test]
fn adv_python_generators_context_managers_decorators_and_scoping() {
    let src = r#"
from contextlib import asynccontextmanager
from typing import Callable, Generic, Protocol, TypeVar

T = TypeVar("T")
GLOBAL_COUNTER = 0

def tag(label: str) -> Callable:
    def decorator(fn: Callable) -> Callable:
        def wrapper(*args, **kwargs):
            return (label, fn(*args, **kwargs))
        return wrapper
    return decorator

class Readable(Protocol):
    def read(self) -> str: ...

class BaseA:
    def who(self) -> str:
        return "A"

class BaseB:
    def who(self) -> str:
        return "B"

class Diamond(BaseA, BaseB, Generic[T]):
    @staticmethod
    def kind() -> str:
        return "diamond"

    @classmethod
    def create(cls):
        return cls()

    @tag("trace")
    def greet(self, pos: str, /, name: str, *args, flag: bool = True, **kwargs) -> str:
        return f"{pos}:{name}:{super().who()}:{flag}"

def stream_items(items):
    yield from items
    yield "end"

async def async_stream(source):
    async with source as reader:
        while (chunk := await reader.next()):
            yield chunk

def outer_counter(start: int):
    count = start
    def inc():
        nonlocal count
        global GLOBAL_COUNTER
        count += 1
        GLOBAL_COUNTER += 1
        return count
    return inc

def unpack_and_comprehend(rows):
    head, *middle, tail = rows
    matrix = {r: {c for c in r if c > 0} for r in middle}
    gen = (x * 2 for x in head)
    return matrix, tail, gen
"#;
    let a = analyze(SupportedLanguage::Python, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "python syntax errors: {:?}",
        a.parsed.syntax_errors
    );

    // Inheritance (diamond multiple inheritance)
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "Diamond" && r.target_type == "BaseA"));
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "Diamond" && r.target_type == "BaseB"));

    // Decorated methods & static/classmethod flags
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "kind" && !d.decorators.is_empty()));
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "create" && !d.decorators.is_empty()));
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "greet" && !d.decorators.is_empty()));

    // Generators & async generators parsed into CFG/DFG
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "stream_items"));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "async_stream"));
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "async_stream" && d.is_async));

    // Closure captures `count` in `outer_counter`
    let outer = a
        .dfgs
        .iter()
        .find(|d| d.key.fn_name == "outer_counter")
        .expect("outer_counter dfg");
    assert!(outer.bindings.iter().any(|b| b.name == "count"));

    // Unpacking & comprehensions present in DFG
    let unpack = a
        .dfgs
        .iter()
        .find(|d| d.key.fn_name == "unpack_and_comprehend")
        .expect("unpack_and_comprehend dfg");
    for name in ["head", "middle", "tail", "matrix", "gen"] {
        assert!(
            unpack.bindings.iter().any(|b| b.name == name),
            "missing python binding `{name}` in unpack_and_comprehend"
        );
    }
}

// ============================================================================
// JavaScript
// ============================================================================

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn adv_js_generators_private_fields_iife_currying_and_modern_ops() {
    let src = r#"
class Vault {
    #secret = 42n;
    static initialized = false;
    static {
        Vault.initialized = true;
    }

    #reveal() {
        return this.#secret;
    }

    getSecret() {
        return this.#reveal();
    }
}

function* innerGen() {
    yield 1;
    yield 2;
}

export function* outerGen() {
    yield* innerGen();
    yield 3;
}

export async function* asyncGen(stream) {
    for await (const chunk of stream) {
        yield chunk;
    }
}

export const curryAdd = (a) => (b) => (c) => a + b + c;

export const bootstrap = (() => {
    const mode = "prod";
    return { mode };
})();

export function destructureAndAssign({ a: alpha = 10, nested: { b = 20 } = {}, ...rest }) {
    let x = null;
    x ??= alpha;
    x ||= b;
    let y = true;
    y &&= false;
    return { x, y, rest };
}

export function labeledSearch(grid, target) {
    outer: for (let r = 0; r < grid.length; r++) {
        for (let c = 0; c < grid[r].length; c++) {
            if (grid[r][c] === target) {
                return [r, c];
            }
            if (grid[r][c] < 0) {
                continue outer;
            }
            if (grid[r][c] === 999) {
                break outer;
            }
        }
    }
    return null;
}

export function taggedAndCatch(strings, ...values) {
    try {
        return `${strings[0]}${values.join(",")}`;
    } catch {
        return "";
    }
}

export async function loadMod(path) {
    const mod = await import(path);
    return mod.default;
}
"#;
    let a = analyze(SupportedLanguage::JavaScript, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "js syntax errors: {:?}",
        a.parsed.syntax_errors
    );

    for name in [
        "Vault",
        "innerGen",
        "outerGen",
        "asyncGen",
        "curryAdd",
        "destructureAndAssign",
        "labeledSearch",
        "taggedAndCatch",
        "loadMod",
    ] {
        assert!(
            a.parsed.declarations.iter().any(|d| d.name == name),
            "missing JS declaration `{name}`"
        );
    }

    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "asyncGen" && d.is_async));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "labeledSearch"));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "outerGen"));
    assert!(a
        .dfgs
        .iter()
        .any(|d| d.key.fn_name == "destructureAndAssign"));
}

// ============================================================================
// TypeScript
// ============================================================================

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn adv_ts_type_level_guards_enums_namespaces_merging_and_overloads() {
    let src = r##"
export enum Status {
    Idle = "idle",
    Running = "running",
    Done = "done",
}

export const enum BitMask {
    Read = 1,
    Write = 2,
}

export interface MergeMe {
    a: string;
}

export interface MergeMe {
    b: number;
}

export namespace Geometry {
    export interface Point {
        x: number;
        y: number;
    }
    export function origin(): Point {
        return { x: 0, y: 0 };
    }
}

export type Shape =
    | { kind: "circle"; radius: number }
    | { kind: "square"; side: number };

export function isCircle(s: Shape): s is { kind: "circle"; radius: number } {
    return s.kind === "circle";
}

export function assertNonNull<T>(v: T | null): asserts v is T {
    if (v === null) {
        throw new Error("unexpected null");
    }
}

export type Unwrap<T> = T extends Promise<infer U> ? U : T;
export type ReadonlyMap<T> = { readonly [K in keyof T]: T[K] };
export type EventName<T extends string> = `on${Capitalize<T>}`;

export function format(v: number): string;
export function format(v: string): string;
export function format(v: number | string): string {
    return String(v);
}

export class Box<T = string> {
    constructor(public readonly value: T) {}
}

export const PALETTE = {
    primary: "#123456",
    accent: "#abcdef",
} as const satisfies Record<string, `#${string}`>;
"##;
    let a = analyze(SupportedLanguage::TypeScript, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "ts syntax errors: {:?}",
        a.parsed.syntax_errors
    );

    for name in [
        "Status",
        "BitMask",
        "MergeMe",
        "Geometry",
        "Point",
        "origin",
        "isCircle",
        "assertNonNull",
        "format",
        "Box",
    ] {
        assert!(
            a.parsed.declarations.iter().any(|d| d.name == name),
            "missing TS declaration `{name}`"
        );
    }
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.qualified_name == "Geometry.Point"));
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.qualified_name == "Geometry.origin"));

    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "assertNonNull"));
    assert!(a.dfgs.iter().any(|d| d.key.fn_name == "isCircle"));
}

// ============================================================================
// TSX (including decl.parameters_defaults verification!)
// ============================================================================

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn adv_tsx_default_parameters_compound_generic_and_react_patterns() {
    let src = r#"
import React, { createContext, forwardRef, memo, useCallback, useContext, useMemo } from "react";

interface ThemeCtx {
    mode: "light" | "dark";
}

const ThemeContext = createContext<ThemeCtx>({ mode: "light" });

export function Greeting({ name = "Guest", count = 1 }: { name?: string; count?: number }) {
    const theme = useContext(ThemeContext);
    const label = useMemo(() => `${name} (${count}) [${theme.mode}]`, [name, count, theme.mode]);
    const onClick = useCallback(() => {
        console.log(label);
    }, [label]);
    return (
        <>
            <button onClick={onClick}>{label}</button>
        </>
    );
}

export function List<T extends { id: string }>({
    items = [],
    renderItem,
    emptyText = "No items",
}: {
    items?: T[];
    renderItem: (item: T) => React.ReactNode;
    emptyText?: string;
}) {
    return items.length === 0 ? (
        <EmptyBanner text={emptyText} />
    ) : (
        <ul>
            {items.map((item) => (
                <ListItem key={item.id}>{renderItem(item)}</ListItem>
            ))}
        </ul>
    );
}

export const MemoBadge = memo(function MemoBadge({ label = "new" }: { label?: string }) {
    return <span>{label}</span>;
});

export const FocusInput = forwardRef<HTMLInputElement, { placeholder?: string }>(
    function FocusInput({ placeholder = "Type..." }, ref) {
        return <input ref={ref} placeholder={placeholder} />;
    }
);

export function Banner(title: string = "Hello", size: number = 12) {
    return <h1 data-size={size}>{title}</h1>;
}

export function Page() {
    return (
        <Card>
            <Card.Header title="Overview" />
            <Greeting />
            <MemoBadge />
            <FocusInput />
        </Card>
    );
}
"#;
    let a = analyze(SupportedLanguage::Tsx, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "tsx syntax errors: {:?}",
        a.parsed.syntax_errors
    );

    // Default parameters tracked in RichFileDetails for TSX functions (positional + destructured)
    let greeting_detail = a
        .details
        .symbol_details
        .iter()
        .find(|s| {
            a.symbol_table
                .get(s.symbol_id)
                .map(|sym| a.interner.resolve(sym.name).as_deref() == Some("Greeting"))
                .unwrap_or(false)
        })
        .expect("Greeting in rich details");
    assert!(
        !greeting_detail.parameters.is_empty(),
        "expected TSX Greeting params to be extracted"
    );

    let banner_detail = a
        .details
        .symbol_details
        .iter()
        .find(|s| {
            a.symbol_table
                .get(s.symbol_id)
                .map(|sym| a.interner.resolve(sym.name).as_deref() == Some("Banner"))
                .unwrap_or(false)
        })
        .expect("Banner in rich details");
    assert!(
        banner_detail
            .parameters
            .iter()
            .any(|p| p.name == "title" && p.default_value.is_some()),
        "expected default value for `title` in TSX Banner, got {:?}",
        banner_detail.parameters
    );
    assert!(
        banner_detail
            .parameters
            .iter()
            .any(|p| p.name == "size" && p.default_value.is_some()),
        "expected default value for `size` in TSX Banner, got {:?}",
        banner_detail.parameters
    );

    // Distinct JSX component call-sites recorded
    for comp in [
        "EmptyBanner",
        "ListItem",
        "Card",
        "Greeting",
        "MemoBadge",
        "FocusInput",
    ] {
        assert!(
            a.details
                .component_call_sites
                .iter()
                .any(|c| c.component_name == comp),
            "missing TSX component call site `{comp}`"
        );
    }

    // Memo/forwardRef wrapped components discovered
    assert!(a.parsed.declarations.iter().any(|d| d.name == "MemoBadge"));
    assert!(a.parsed.declarations.iter().any(|d| d.name == "FocusInput"));
}

// ============================================================================
// Go
// ============================================================================

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn adv_go_embedding_receivers_defer_recover_concurrency_and_closures() {
    let src = r#"
package adv

import (
    "context"
    "sync"
)

type Reader interface {
    Read() string
}

type Closer interface {
    Close() error
}

type ReadCloser interface {
    Reader
    Closer
}

type Base struct {
    Tag string `json:"tag"`
}

func (b Base) Read() string {
    return b.Tag
}

type Worker struct {
    Base
    closed bool
}

func (w *Worker) Close() error {
    w.closed = true
    return nil
}

const (
    LevelInfo = iota
    LevelWarn
    LevelError
)

func init() {}

func SafeExec(ctx context.Context, fn func() int, vals ...int) (result int, err error) {
    defer func() {
        _ = recover()
    }()
    for _, v := range vals {
        result += v
    }
    var wg sync.WaitGroup
    ch := make(chan int, 1)
    wg.Add(1)
    go func(id int) {
        defer wg.Done()
        select {
        case <-ctx.Done():
        case ch <- id + fn():
        }
    }(result)
    wg.Wait()
    return
}

func MakeAdder(base int) func(int) int {
    return func(delta int) int {
        return base + delta
    }
}

func TypeAssert(v any) string {
    s, ok := v.(string)
    if !ok {
        return ""
    }
    return s
}

func RecAnon(n int) int {
    var fib func(int) int
    fib = func(k int) int {
        if k <= 1 {
            return k
        }
        return fib(k-1) + fib(k-2)
    }
    return fib(n)
}
"#;
    let a = analyze(SupportedLanguage::Go, src);
    assert!(
        a.parsed.syntax_errors.is_empty(),
        "go syntax errors: {:?}",
        a.parsed.syntax_errors
    );

    // Declarations extracted
    for name in [
        "Reader",
        "Closer",
        "ReadCloser",
        "Base",
        "Worker",
        "SafeExec",
        "MakeAdder",
        "TypeAssert",
        "RecAnon",
    ] {
        assert!(
            a.parsed.declarations.iter().any(|d| d.name == name),
            "missing Go declaration `{name}`"
        );
    }

    // Struct embedding + strict pointer-receiver implicit interface check
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "Worker" && r.target_type == "Base"));
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "Base" && r.target_type == "Reader"));
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "Worker" && r.target_type == "Closer" && r.receiver_is_pointer));

    // Closure capture in MakeAdder
    let adder = a
        .dfgs
        .iter()
        .find(|d| d.key.fn_name == "MakeAdder")
        .expect("MakeAdder dfg");
    assert!(adder.bindings.iter().any(|b| b.name == "base"));

    // CFG extracted for SafeExec & RecAnon
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "SafeExec"));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "RecAnon"));
}
