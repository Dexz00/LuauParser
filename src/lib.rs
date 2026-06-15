//! # luau-parser
//!
//! A complete, dependency-free parser for the [Luau](https://luau.org)
//! programming language — Roblox's gradually-typed dialect of Lua 5.1.
//!
//! The crate is a classic two-stage front end:
//!
//! 1. [`lexer`] turns source text into a flat stream of [`Token`]s (and
//!    collects comments on the side).
//! 2. [`parser`] runs a hand-written recursive-descent parser over the tokens,
//!    producing a typed [`ast::Chunk`]. It performs **error recovery**, so a
//!    file with mistakes still yields a (partial) tree plus a list of
//!    [`Diagnostic`]s.
//!
//! Every token and AST node carries a [`Span`] with byte offsets and 1-based
//! line/column positions.
//!
//! ## Quick start
//!
//! ```
//! let result = luau_parser::parse("local x: number = 1 + 2");
//! assert!(!result.has_errors());
//! let chunk = &result.chunk;
//! assert_eq!(chunk.block.stmts.len(), 1);
//! ```
//!
//! Supported Luau syntax includes: type annotations & aliases, generics with
//! defaults, type packs, union/intersection/optional types, `typeof`, table
//! types with `read`/`write` access modifiers, string interpolation, compound
//! assignment, floor division, `continue`, if/else expressions, type
//! assertions (`::`), and function attributes (`@native`, `@[...]`).
//!
//! ## Robustness & limits
//!
//! [`parse`] never panics and never overflows the stack: it runs on a worker
//! thread with a large stack, and a recursion/chain-length guard caps nesting
//! at 1000 levels (matching reference Luau's recursion limit), reporting a
//! diagnostic instead of crashing. Pathological input therefore yields bounded
//! diagnostics, not a crash.
//!
//! ## Known limitations
//!
//! - Decoded string values are stored as Rust [`String`] (UTF-8). A `\u{...}`
//!   escape that names a surrogate code point (`U+D800..=U+DFFF`) is reported
//!   as an error, whereas reference Luau would encode it into its byte string.
//!   All non-surrogate code points up to `U+10FFFF` work.
//! - Per the official Luau number grammar, only hexadecimal/binary *integers*
//!   and decimal floats are accepted; C-style hexadecimal floats (`0x1p4`) are
//!   reported as malformed, matching reference Luau.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod ast;
pub mod error;
pub mod lexer;
pub mod parser;
pub mod position;
pub mod token;

pub use ast::Chunk;
pub use error::{Diagnostic, Severity};
pub use lexer::{tokenize, LexResult};
pub use parser::Parser;
pub use position::{Position, Span};
pub use token::{Comment, StringStyle, StringValue, Token, TokenKind};

/// The outcome of [`parse`]: the parsed [`Chunk`], every [`Diagnostic`]
/// produced by the lexer and parser, and any comments captured by the lexer.
#[derive(Clone, Debug)]
pub struct ParseResult {
    /// The parsed tree. On error this is a *best-effort partial* tree that may
    /// contain `Error` nodes ([`ast::StatKind::Error`], [`ast::ExprKind::Error`],
    /// [`ast::TypeKind::Error`]).
    pub chunk: Chunk,
    /// All diagnostics, sorted by source position.
    pub diagnostics: Vec<Diagnostic>,
    /// Comments captured by the lexer, in source order.
    pub comments: Vec<Comment>,
}

impl ParseResult {
    /// `true` if any diagnostic is an error (as opposed to a warning).
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }

    /// Iterator over just the error-severity diagnostics.
    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter().filter(|d| d.is_error())
    }
}

/// Stack size for the worker thread `parse` runs on. Recursive-descent parsing
/// uses one native stack frame per nesting level, and the default main-thread
/// stack (often 1 MiB on Windows) overflows on deeply nested input *before* the
/// [`parser`] depth guard can report it gracefully. Running on a thread with a
/// generous stack lets the guard fire as a clean diagnostic instead of crashing.
const PARSE_STACK_SIZE: usize = 256 * 1024 * 1024;

/// Parse Luau `source` into a [`ParseResult`].
///
/// This never panics and never fails outright: malformed input yields a partial
/// tree plus diagnostics describing what went wrong. Even pathologically nested
/// input is handled — the parser's depth guard turns it into a diagnostic
/// rather than a stack overflow (see [`PARSE_STACK_SIZE`]).
pub fn parse(source: &str) -> ParseResult {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("luau-parser".to_string())
            .stack_size(PARSE_STACK_SIZE)
            .spawn_scoped(scope, || parse_on_current_stack(source))
            .expect("failed to spawn parser worker thread")
            .join()
            .expect("parser worker thread panicked")
    })
}

/// The actual parse, with no stack management. Exposed for callers that already
/// run on a thread with a large stack (or that want to manage it themselves)
/// and wish to avoid spawning a worker thread per call.
pub fn parse_on_current_stack(source: &str) -> ParseResult {
    let lexed = lexer::tokenize(source);
    let mut diagnostics = lexed.diagnostics;

    let parser = Parser::new(lexed.tokens);
    let (chunk, parse_diagnostics) = parser.parse_chunk();
    diagnostics.extend(parse_diagnostics);

    diagnostics.sort_by(|a, b| {
        a.span
            .start
            .offset
            .cmp(&b.span.start.offset)
            .then(a.span.end.offset.cmp(&b.span.end.offset))
    });

    ParseResult {
        chunk,
        diagnostics,
        comments: lexed.comments,
    }
}
