//! The recursive-descent Luau parser.
//!
//! This module owns the [`Parser`] struct and all *token-stream mechanics*
//! (peeking, consuming, error reporting, recovery). The actual grammar
//! productions live in three sibling sub-modules:
//!
//! | file        | owns (implements `impl Parser { ... }`)                         |
//! |-------------|-----------------------------------------------------------------|
//! | `stmt.rs`   | blocks & statements, function bodies, bindings, attributes      |
//! | `expr.rs`   | expressions, call args, tables, interpolated strings            |
//! | `types.rs`  | type annotations, type packs, generic parameter lists           |
//!
//! All three operate on `&mut Parser` and call freely into each other plus the
//! helpers below. The exact method surface each sub-module must provide /
//! may rely on is documented in the **Contract** section.
//!
//! ## Contract (method surface across files)
//!
//! Implemented in `stmt.rs`:
//! - `pub(crate) fn parse_block(&mut self) -> Block`
//! - `fn parse_statement(&mut self) -> Option<Stat>` (None at a block terminator)
//! - `pub(crate) fn parse_func_body(&mut self) -> FuncBody`
//! - `pub(crate) fn parse_attributes(&mut self) -> Vec<Attribute>`
//! - `pub(crate) fn parse_binding(&mut self) -> Binding`
//!
//! Implemented in `expr.rs`:
//! - `pub(crate) fn parse_expr(&mut self) -> Expr`
//! - `pub(crate) fn parse_expr_list(&mut self) -> Vec<Expr>`
//! - `pub(crate) fn parse_table(&mut self) -> Expr`
//!
//! Implemented in `types.rs`:
//! - `pub(crate) fn parse_type(&mut self) -> Type`
//! - `pub(crate) fn parse_return_type(&mut self) -> Type`
//! - `pub(crate) fn parse_generic_params(&mut self, with_defaults: bool) -> Vec<GenericParam>`
//!
//! Recursion guard: the recursive entry points (`parse_statement`,
//! `parse_expr` core, `parse_type` core) must call [`Parser::enter`] and bail
//! to an `Error` node when it returns `false`, then [`Parser::leave`] on the
//! way out.

mod expr;
mod stmt;
mod types;

use crate::ast::*;
use crate::error::Diagnostic;
use crate::position::{Position, Span};
use crate::token::{Token, TokenKind};

/// Maximum nesting depth before the parser gives up (prevents stack overflow
/// on pathological input like `((((((...))))))`).
const MAX_DEPTH: usize = 1000;

/// The Luau parser. Construct with [`Parser::new`] and drive with
/// [`Parser::parse_chunk`].
///
#[derive(Debug)]
pub struct Parser {
    tokens: Vec<Token>,
    /// Index of the current (not-yet-consumed) token. Always `< tokens.len()`;
    /// the final token is always [`TokenKind::Eof`].
    pos: usize,
    /// Span of the most recently consumed token (for computing node end spans).
    prev_span: Span,
    diagnostics: Vec<Diagnostic>,
    depth: usize,
    /// Set once the depth guard fires, so we only report the overflow once.
    reported_overflow: bool,
}

impl Parser {
    /// Build a parser over an already-lexed token stream. The stream must end
    /// with an [`TokenKind::Eof`] token; if it does not, one is appended.
    pub fn new(mut tokens: Vec<Token>) -> Parser {
        if tokens.last().map(|t| !t.kind.is_eof()).unwrap_or(true) {
            let span = tokens
                .last()
                .map(|t| Span::at(t.span.end))
                .unwrap_or(Span::DUMMY);
            tokens.push(Token::new(TokenKind::Eof, span));
        }
        let prev_span = Span::at(
            tokens
                .first()
                .map(|t| t.span.start)
                .unwrap_or(Position::START),
        );
        Parser {
            tokens,
            pos: 0,
            prev_span,
            diagnostics: Vec::new(),
            depth: 0,
            reported_overflow: false,
        }
    }

    /// Parse the whole token stream as a chunk, returning the tree and any
    /// diagnostics collected along the way.
    pub fn parse_chunk(mut self) -> (Chunk, Vec<Diagnostic>) {
        let start = self.cur_span();
        let block = self.parse_block();
        // Anything left over (e.g. a stray `end`) is an error; report it.
        if !self.at_eof() {
            let span = self.cur_span();
            self.error_at(format!("unexpected {}", self.peek_kind().describe()), span);
            // Drain the rest so callers see a single, bounded diagnostic set.
            while !self.at_eof() {
                self.bump();
            }
        }
        let span = start.to(self.prev_span);
        let chunk = Chunk { block, span };
        (chunk, self.diagnostics)
    }

    // -- token access -------------------------------------------------------

    /// The current token (clamped to the trailing `Eof`).
    #[inline]
    pub(crate) fn peek(&self) -> &Token {
        // `pos` is always in range; the last element is `Eof`.
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    /// The current token's kind.
    #[inline]
    pub(crate) fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    /// Look ahead `n` tokens (`n == 0` is the current token). Past the end this
    /// returns the `Eof` token.
    #[inline]
    pub(crate) fn nth(&self, n: usize) -> &Token {
        let idx = (self.pos + n).min(self.tokens.len() - 1);
        &self.tokens[idx]
    }

    /// Kind of the token `n` ahead.
    #[inline]
    pub(crate) fn nth_kind(&self, n: usize) -> &TokenKind {
        &self.nth(n).kind
    }

    /// Span of the current token.
    #[inline]
    pub(crate) fn cur_span(&self) -> Span {
        self.peek().span
    }

    /// Span of the most recently consumed token.
    #[inline]
    pub(crate) fn prev_span(&self) -> Span {
        self.prev_span
    }

    /// Build a node span from a start span through the last consumed token.
    #[inline]
    pub(crate) fn finish(&self, start: Span) -> Span {
        start.to(self.prev_span)
    }

    /// Are we at end of input?
    #[inline]
    pub(crate) fn at_eof(&self) -> bool {
        self.peek_kind().is_eof()
    }

    /// Does the current token have the same kind (by discriminant) as `kind`?
    ///
    /// For data-carrying variants pass any payload (e.g.
    /// `self.at(&TokenKind::Name(String::new()))`); only the discriminant is
    /// compared. For such variants `matches!(self.peek_kind(), ...)` is often
    /// clearer.
    #[inline]
    pub(crate) fn at(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(self.peek_kind()) == std::mem::discriminant(kind)
    }

    /// Is the current token the contextual keyword `kw` (a `Name` with that
    /// exact text)? Used for `type`, `export`, `continue`, `typeof`, `read`,
    /// `write`, `const`.
    #[inline]
    pub(crate) fn at_contextual(&self, kw: &str) -> bool {
        matches!(self.peek_kind(), TokenKind::Name(n) if n == kw)
    }

    /// Like [`Parser::at_contextual`] but for the token `n` ahead.
    #[inline]
    pub(crate) fn nth_contextual(&self, n: usize, kw: &str) -> bool {
        matches!(self.nth_kind(n), TokenKind::Name(name) if name == kw)
    }

    // -- token consumption --------------------------------------------------

    /// Consume and return the current token, advancing the cursor. Cheap: the
    /// consumed slot is replaced with a placeholder rather than cloned.
    #[inline]
    pub(crate) fn bump(&mut self) -> Token {
        let idx = self.pos.min(self.tokens.len() - 1);
        let span = self.tokens[idx].span;
        let tok = std::mem::replace(&mut self.tokens[idx], Token::new(TokenKind::Eof, span));
        self.prev_span = span;
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    /// If the current token matches `kind` (by discriminant), consume it and
    /// return `true`.
    #[inline]
    pub(crate) fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    /// If the current token matches `kind`, consume and return it.
    #[inline]
    #[allow(dead_code)] // part of the helper surface; not every grammar revision calls it
    pub(crate) fn eat_tok(&mut self, kind: &TokenKind) -> Option<Token> {
        if self.at(kind) {
            Some(self.bump())
        } else {
            None
        }
    }

    /// Consume the contextual keyword `kw` if present.
    #[allow(dead_code)] // part of the helper surface
    pub(crate) fn eat_contextual(&mut self, kw: &str) -> bool {
        if self.at_contextual(kw) {
            self.bump();
            true
        } else {
            false
        }
    }

    /// Expect a specific token. On match, consume it and return its span. On
    /// mismatch, record an error and return a zero-width span at the current
    /// position *without consuming* (so callers can recover).
    pub(crate) fn expect(&mut self, kind: &TokenKind) -> Span {
        if self.at(kind) {
            self.bump().span
        } else {
            let span = self.cur_span();
            self.error_at(
                format!(
                    "expected {}, found {}",
                    kind.describe(),
                    self.peek_kind().describe()
                ),
                span,
            );
            Span::at(span.start)
        }
    }

    /// Expect a closing delimiter that matches an opener at `open`. Like
    /// [`Parser::expect`] but the error message references the opener for a
    /// friendlier "unclosed `(`" style diagnostic.
    pub(crate) fn expect_close(&mut self, kind: &TokenKind, open: Span) -> Span {
        if self.at(kind) {
            self.bump().span
        } else {
            let span = self.cur_span();
            self.error_at(
                format!(
                    "expected {} to close {} opened at {}",
                    kind.describe(),
                    open.slice_desc(),
                    open.start
                ),
                span,
            );
            Span::at(span.start)
        }
    }

    /// Expect and consume an identifier, returning it as a [`Name`]. On failure
    /// records an error and returns an empty placeholder name at the current
    /// position (recovery).
    pub(crate) fn expect_name(&mut self) -> Name {
        if matches!(self.peek_kind(), TokenKind::Name(_)) {
            let tok = self.bump();
            if let TokenKind::Name(text) = tok.kind {
                return Name::new(text, tok.span);
            }
            unreachable!()
        }
        let span = self.cur_span();
        self.error_at(
            format!("expected identifier, found {}", self.peek_kind().describe()),
            span,
        );
        Name::new(String::new(), Span::at(span.start))
    }

    /// Consume an identifier if present, returning it as a [`Name`].
    #[allow(dead_code)] // part of the helper surface
    pub(crate) fn eat_name(&mut self) -> Option<Name> {
        if matches!(self.peek_kind(), TokenKind::Name(_)) {
            let tok = self.bump();
            if let TokenKind::Name(text) = tok.kind {
                return Some(Name::new(text, tok.span));
            }
        }
        None
    }

    // -- diagnostics & recovery --------------------------------------------

    /// Record an error at the current token's span.
    pub(crate) fn error(&mut self, message: impl Into<String>) {
        let span = self.cur_span();
        self.error_at(message, span);
    }

    /// Record an error at an explicit span.
    pub(crate) fn error_at(&mut self, message: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::error(message, span));
    }

    /// Record a warning at an explicit span.
    pub(crate) fn warn_at(&mut self, message: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::warning(message, span));
    }

    /// Enter a recursive production. Returns `false` if the maximum nesting
    /// depth has been exceeded (in which case the caller should produce an
    /// `Error` node and not recurse). Always pair a `true` result with a later
    /// [`Parser::leave`].
    pub(crate) fn enter(&mut self) -> bool {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            if !self.reported_overflow {
                self.reported_overflow = true;
                let span = self.cur_span();
                self.error_at("expression nests too deeply", span);
            }
            self.depth -= 1; // don't keep climbing
            false
        } else {
            true
        }
    }

    /// Leave a recursive production previously entered with [`Parser::enter`].
    pub(crate) fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// Guard for left-nested *iterative* chains — binary operators
    /// (`a + b + c ...`), call/index/field suffixes (`a.b.c ...`, `f()()...`),
    /// and optional `?` (`T????`). These grow AST *depth* one node per loop
    /// iteration without recursing, so they bypass [`enter`]/[`leave`]. Capping
    /// their length at [`MAX_DEPTH`] keeps the resulting tree shallow enough to
    /// drop without overflowing the stack (a recursively-defined AST is freed
    /// recursively). Returns `false` — and reports once — at the limit, which
    /// matches Luau's own 1000-deep recursion limit.
    pub(crate) fn chain_within_limit(&mut self, len: usize) -> bool {
        if len >= MAX_DEPTH {
            if !self.reported_overflow {
                self.reported_overflow = true;
                let span = self.cur_span();
                self.error_at(
                    "expression is too long or too deeply nested (exceeds the nesting limit)",
                    span,
                );
            }
            false
        } else {
            true
        }
    }

    /// Skip tokens until the next plausible statement boundary, so parsing can
    /// resume after a syntax error without cascading. Stops *before* keywords
    /// that begin a statement or close a block, and *after* a `;`.
    #[allow(dead_code)] // recovery helper; part of the parser's internal surface
    pub(crate) fn synchronize(&mut self) {
        while !self.at_eof() {
            match self.peek_kind() {
                TokenKind::Semicolon => {
                    self.bump();
                    return;
                }
                TokenKind::End
                | TokenKind::Else
                | TokenKind::Elseif
                | TokenKind::Until
                | TokenKind::Do
                | TokenKind::While
                | TokenKind::For
                | TokenKind::If
                | TokenKind::Repeat
                | TokenKind::Function
                | TokenKind::Local
                | TokenKind::Return
                | TokenKind::Break => return,
                _ => {
                    self.bump();
                }
            }
        }
    }
}

/// Small helper used only for nicer "unclosed delimiter" messages.
trait SpanDesc {
    fn slice_desc(&self) -> &'static str;
}

impl SpanDesc for Span {
    fn slice_desc(&self) -> &'static str {
        // We don't have the source text here; a generic word keeps the message
        // useful without it.
        "the opening delimiter"
    }
}
