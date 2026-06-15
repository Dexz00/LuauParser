//! Expression parsing.
//!
//! This module implements the expression grammar — the [`Parser::parse_expr`]
//! entry point and everything reachable from it: precedence-climbing for binary
//! and unary operators, type assertions (`::`), the `prefixexp` suffix chain
//! (field/index/call/method-call), table constructors, `if`/`else`
//! expressions, anonymous functions, and backtick interpolated strings.
//!
//! All private helpers are prefixed `ex_` to stay clear of the `st_` / `ty_`
//! helpers in the sibling statement and type modules (they share one method
//! namespace on [`Parser`]). The three contract methods — [`Parser::parse_expr`],
//! [`Parser::parse_expr_list`] and [`Parser::parse_table`] — keep their
//! canonical, unprefixed names.

use super::Parser;
use crate::ast::*;
use crate::position::Span;
use crate::token::TokenKind;

impl Parser {
    // -- contract entry points ---------------------------------------------

    /// Parse a single expression (`exp`).
    ///
    /// This is the public expression entry point used across the parser. It
    /// runs the precedence climber from the lowest binding power, so the result
    /// is a complete expression including any trailing binary operators.
    pub(crate) fn parse_expr(&mut self) -> Expr {
        self.ex_expr_bp(0)
    }

    /// Parse a comma-separated `explist` (one or more expressions).
    ///
    /// `explist ::= {exp ','} exp`. There is always at least one element; a
    /// trailing comma is *not* accepted (the caller stops as soon as the
    /// element after a `,` is missing — but here every `,` is followed by an
    /// expression, with recovery handled inside [`Parser::parse_expr`]).
    pub(crate) fn parse_expr_list(&mut self) -> Vec<Expr> {
        let mut exprs = vec![self.parse_expr()];
        while self.eat(&TokenKind::Comma) {
            exprs.push(self.parse_expr());
        }
        exprs
    }

    /// Parse a table constructor, returning an [`ExprKind::Table`].
    ///
    /// `tableconstructor ::= '{' [fieldlist] '}'`, where each field is one of
    /// `'[' exp ']' '=' exp` (indexed), `NAME '=' exp` (named), or a bare `exp`
    /// (positional). Fields are separated by `,` or `;`, and a trailing
    /// separator is permitted. The current token must be `{`.
    pub(crate) fn parse_table(&mut self) -> Expr {
        let start = self.cur_span();
        let open = self.expect(&TokenKind::LBrace);
        let mut fields = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at_eof() {
            let field = self.ex_table_field();
            fields.push(field);
            // `fieldsep ::= ',' | ';'`. Stop at the first non-separator.
            if !self.eat(&TokenKind::Comma) && !self.eat(&TokenKind::Semicolon) {
                break;
            }
        }
        self.expect_close(&TokenKind::RBrace, open);
        let span = self.finish(start);
        Expr::new(ExprKind::Table(TableExpr { fields, span }), span)
    }

    // -- precedence climbing -----------------------------------------------

    /// Precedence-climbing core. Parses an expression whose operators all bind
    /// *tighter* than `limit`; lower-or-equal-precedence operators are left for
    /// the caller. `limit == 0` parses a full expression.
    ///
    /// The unary case recurses at [`UNARY_BINDING_POWER`] so that, e.g., `-2^2`
    /// parses as `-(2^2)` (since `^` binds tighter than unary minus) while
    /// `-a..b` parses as `(-a)..b`.
    fn ex_expr_bp(&mut self, limit: u8) -> Expr {
        if !self.enter() {
            // `enter` already reports the nesting-limit diagnostic exactly once;
            // don't emit a duplicate per recovered level.
            return Expr::new(ExprKind::Error, Span::at(self.cur_span().start));
        }

        let mut lhs = if let Some(op) = ex_unop(self.peek_kind()) {
            let op_span = self.cur_span();
            self.bump();
            let expr = self.ex_expr_bp(UNARY_BINDING_POWER);
            let span = op_span.to(expr.span);
            Expr::new(ExprKind::Unary(UnaryExpr { op, expr, op_span }), span)
        } else {
            self.ex_assertion()
        };

        let mut chain = 0usize;
        while let Some(op) = ex_binop(self.peek_kind()) {
            let (left_bp, right_bp) = op.binding_power();
            if left_bp <= limit {
                break;
            }
            // Left-associative chains (`a + b + c ...`) nest one node deep per
            // iteration; cap the chain so the tree stays safe to drop.
            chain += 1;
            if !self.chain_within_limit(chain) {
                break;
            }
            let op_span = self.cur_span();
            self.bump();
            let rhs = self.ex_expr_bp(right_bp);
            let span = lhs.span.to(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary(BinaryExpr {
                    op,
                    lhs,
                    rhs,
                    op_span,
                }),
                span,
            );
        }

        self.leave();
        lhs
    }

    /// Parse `asexp ::= simpleexp ['::' Type]` — a simple expression optionally
    /// followed by a type assertion.
    fn ex_assertion(&mut self) -> Expr {
        let expr = self.ex_simple();
        if self.eat(&TokenKind::ColonColon) {
            let ty = self.parse_type();
            let span = expr.span.to(ty.span);
            return Expr::new(
                ExprKind::TypeAssertion(TypeAssertionExpr { expr, ty }),
                span,
            );
        }
        expr
    }

    /// Parse a `simpleexp`: a literal, table, anonymous function, `if`/`else`
    /// expression, interpolated string, or a `prefixexp` (name / parenthesized
    /// expression possibly followed by a suffix chain).
    fn ex_simple(&mut self) -> Expr {
        let start = self.cur_span();
        match self.peek_kind() {
            TokenKind::Nil => {
                self.bump();
                Expr::new(ExprKind::Nil, start)
            }
            TokenKind::True => {
                self.bump();
                Expr::new(ExprKind::True, start)
            }
            TokenKind::False => {
                self.bump();
                Expr::new(ExprKind::False, start)
            }
            TokenKind::Number { .. } => {
                let tok = self.bump();
                let TokenKind::Number { raw, value } = tok.kind else {
                    unreachable!()
                };
                Expr::new(ExprKind::Number { raw, value }, tok.span)
            }
            TokenKind::Str(_) => {
                let tok = self.bump();
                let TokenKind::Str(value) = tok.kind else {
                    unreachable!()
                };
                Expr::new(ExprKind::Str(value), tok.span)
            }
            TokenKind::Ellipsis => {
                self.bump();
                Expr::new(ExprKind::Vararg, start)
            }
            TokenKind::LBrace => self.parse_table(),
            TokenKind::If => self.ex_if_else(),
            TokenKind::InterpSimple(_) | TokenKind::InterpBegin(_) => self.ex_interp(),
            // `[attributes] function funcbody` — an anonymous function. The `@`
            // begins an attribute list (e.g. `@native function ...`).
            TokenKind::At | TokenKind::Function => {
                let attributes = self.parse_attributes();
                self.expect(&TokenKind::Function);
                let body = self.parse_func_body();
                let span = self.finish(start);
                Expr::new(ExprKind::Function(FunctionExpr { attributes, body }), span)
            }
            // `prefixexp` starts with a name or `(`.
            TokenKind::Name(_) | TokenKind::LParen => self.ex_prefix(),
            other => {
                self.error_at(
                    format!("expected an expression, found {}", other.describe()),
                    start,
                );
                Expr::new(ExprKind::Error, Span::at(start.start))
            }
        }
    }

    // -- prefix expressions & suffix chain ---------------------------------

    /// Parse a `prefixexp`: a primary (name or parenthesized expression)
    /// followed by zero or more suffixes (`.name`, `[index]`, call args,
    /// `:method args`). Field, index, call and method-call expressions are all
    /// produced here.
    fn ex_prefix(&mut self) -> Expr {
        let start = self.cur_span();
        let mut expr = match self.peek_kind() {
            TokenKind::Name(_) => {
                let name = self.expect_name();
                let span = name.span;
                Expr::new(ExprKind::Name(name), span)
            }
            TokenKind::LParen => {
                let open = self.expect(&TokenKind::LParen);
                let inner = self.parse_expr();
                self.expect_close(&TokenKind::RParen, open);
                let span = self.finish(start);
                Expr::new(ExprKind::Paren(inner), span)
            }
            other => {
                self.error_at(
                    format!("expected an expression, found {}", other.describe()),
                    start,
                );
                return Expr::new(ExprKind::Error, Span::at(start.start));
            }
        };

        // Apply suffixes, each extending the span from `start` through the last
        // consumed token. Each suffix nests one node deep, so cap the chain
        // length to keep the tree safe to drop.
        let mut chain = 0usize;
        loop {
            chain += 1;
            if !self.chain_within_limit(chain) {
                break;
            }
            match self.peek_kind() {
                TokenKind::Dot => {
                    self.bump();
                    let name = self.expect_name();
                    let span = self.finish(start);
                    expr = Expr::new(ExprKind::Field(FieldExpr { object: expr, name }), span);
                }
                TokenKind::LBracket => {
                    let open = self.expect(&TokenKind::LBracket);
                    let index = self.parse_expr();
                    self.expect_close(&TokenKind::RBracket, open);
                    let span = self.finish(start);
                    expr = Expr::new(
                        ExprKind::Index(IndexExpr {
                            object: expr,
                            index,
                        }),
                        span,
                    );
                }
                TokenKind::Colon => {
                    self.bump();
                    let method = self.expect_name();
                    let args = self.ex_call_args();
                    let span = self.finish(start);
                    expr = Expr::new(
                        ExprKind::MethodCall(MethodCallExpr {
                            object: expr,
                            method,
                            args,
                        }),
                        span,
                    );
                }
                // A `(`, table, string, or backtick string directly after a
                // prefixexp is a call.
                TokenKind::LParen
                | TokenKind::LBrace
                | TokenKind::Str(_)
                | TokenKind::InterpSimple(_)
                | TokenKind::InterpBegin(_) => {
                    let args = self.ex_call_args();
                    let span = self.finish(start);
                    expr = Expr::new(ExprKind::Call(CallExpr { func: expr, args }), span);
                }
                _ => break,
            }
        }
        expr
    }

    /// Parse `funcargs`: the arguments of a call or method call.
    ///
    /// `funcargs ::= '(' [explist] ')' | tableconstructor | STRING`. Luau also
    /// allows a backtick interpolated string in the same position as a plain
    /// string; it is parsed as an interpolated-string expression and wrapped as
    /// a single parenthesized argument.
    fn ex_call_args(&mut self) -> CallArgs {
        match self.peek_kind() {
            TokenKind::LParen => {
                let start = self.cur_span();
                let open = self.expect(&TokenKind::LParen);
                let args = if self.at(&TokenKind::RParen) {
                    Vec::new()
                } else {
                    self.parse_expr_list()
                };
                self.expect_close(&TokenKind::RParen, open);
                let span = self.finish(start);
                CallArgs::Paren { args, span }
            }
            TokenKind::LBrace => {
                let table = self.parse_table();
                // `parse_table` always returns an `ExprKind::Table`.
                match *table.kind {
                    ExprKind::Table(t) => CallArgs::Table(t),
                    _ => unreachable!("parse_table returns a table expression"),
                }
            }
            TokenKind::Str(_) => {
                let tok = self.bump();
                let TokenKind::Str(value) = tok.kind else {
                    unreachable!()
                };
                CallArgs::Str {
                    value,
                    span: tok.span,
                }
            }
            // A backtick interpolated string used as a call argument: parse it
            // and wrap it in a single parenthesized slot.
            TokenKind::InterpSimple(_) | TokenKind::InterpBegin(_) => {
                let expr = self.ex_interp();
                let span = expr.span;
                CallArgs::Paren {
                    args: vec![expr],
                    span,
                }
            }
            other => {
                let span = self.cur_span();
                self.error_at(
                    format!("expected call arguments, found {}", other.describe()),
                    span,
                );
                CallArgs::Paren {
                    args: Vec::new(),
                    span: Span::at(span.start),
                }
            }
        }
    }

    // -- table fields ------------------------------------------------------

    /// Parse a single table-constructor field (without its trailing separator).
    fn ex_table_field(&mut self) -> TableField {
        let start = self.cur_span();
        let kind = match self.peek_kind() {
            // `'[' exp ']' '=' exp`.
            TokenKind::LBracket => {
                let open = self.expect(&TokenKind::LBracket);
                let key = self.parse_expr();
                self.expect_close(&TokenKind::RBracket, open);
                self.expect(&TokenKind::Assign);
                let value = self.parse_expr();
                TableFieldKind::Indexed { key, value }
            }
            // `NAME '=' exp` — only when the name is directly followed by `=`
            // (otherwise the name begins a positional `prefixexp`).
            TokenKind::Name(_) if matches!(self.nth_kind(1), TokenKind::Assign) => {
                let name = self.expect_name();
                self.expect(&TokenKind::Assign);
                let value = self.parse_expr();
                TableFieldKind::Named { name, value }
            }
            // `exp` — a positional (array-style) entry.
            _ => TableFieldKind::Positional(self.parse_expr()),
        };
        let span = self.finish(start);
        TableField { kind, span }
    }

    // -- if/else expressions -----------------------------------------------

    /// Parse an `if`/`else` *expression*:
    /// `if exp then exp {elseif exp then exp} else exp`.
    ///
    /// Unlike the `if` *statement*, the `else` branch is mandatory and each arm
    /// yields a single expression rather than a block.
    fn ex_if_else(&mut self) -> Expr {
        let start = self.cur_span();
        self.expect(&TokenKind::If);
        let cond = self.parse_expr();
        self.expect(&TokenKind::Then);
        let then_expr = self.parse_expr();

        let mut else_ifs = Vec::new();
        while self.at(&TokenKind::Elseif) {
            let arm_start = self.cur_span();
            self.bump();
            let cond = self.parse_expr();
            self.expect(&TokenKind::Then);
            let result = self.parse_expr();
            let span = self.finish(arm_start);
            else_ifs.push(ElseIfExpr { cond, result, span });
        }

        self.expect(&TokenKind::Else);
        let else_expr = self.parse_expr();
        let span = self.finish(start);
        Expr::new(
            ExprKind::IfElse(IfElseExpr {
                cond,
                then_expr,
                else_ifs,
                else_expr,
            }),
            span,
        )
    }

    // -- interpolated strings ----------------------------------------------

    /// Parse a backtick interpolated string into an [`ExprKind::InterpString`].
    ///
    /// A string with no interpolation arrives as a single `InterpSimple`. An
    /// interpolating string arrives as `InterpBegin <expr> {InterpMid <expr>}
    /// InterpEnd`; the fragments become [`InterpPart::String`] and the embedded
    /// expressions become [`InterpPart::Expr`].
    fn ex_interp(&mut self) -> Expr {
        let start = self.cur_span();

        // The no-interpolation case: one literal fragment, no embedded exprs.
        if matches!(self.peek_kind(), TokenKind::InterpSimple(_)) {
            let tok = self.bump();
            let TokenKind::InterpSimple(text) = tok.kind else {
                unreachable!()
            };
            let span = tok.span;
            return Expr::new(
                ExprKind::InterpString(InterpString {
                    parts: vec![InterpPart::String(text)],
                    span,
                }),
                span,
            );
        }

        // The interpolating case: starts with `InterpBegin`.
        let mut parts = Vec::new();
        let begin = self.bump();
        let TokenKind::InterpBegin(text) = begin.kind else {
            unreachable!()
        };
        parts.push(InterpPart::String(text));

        loop {
            let expr = self.parse_expr();
            parts.push(InterpPart::Expr(expr));
            match self.peek_kind() {
                TokenKind::InterpMid(_) => {
                    let tok = self.bump();
                    let TokenKind::InterpMid(s) = tok.kind else {
                        unreachable!()
                    };
                    parts.push(InterpPart::String(s));
                }
                TokenKind::InterpEnd(_) => {
                    let tok = self.bump();
                    let TokenKind::InterpEnd(s) = tok.kind else {
                        unreachable!()
                    };
                    parts.push(InterpPart::String(s));
                    break;
                }
                other => {
                    let span = self.cur_span();
                    self.error_at(
                        format!(
                            "unterminated interpolated string, found {}",
                            other.describe()
                        ),
                        span,
                    );
                    break;
                }
            }
        }

        let span = self.finish(start);
        Expr::new(ExprKind::InterpString(InterpString { parts, span }), span)
    }
}

// ===========================================================================
// Operator token -> AST operator mappings
// ===========================================================================

/// Map a token kind to the unary operator it denotes, if any (`-`, `not`, `#`).
fn ex_unop(kind: &TokenKind) -> Option<UnOp> {
    Some(match kind {
        TokenKind::Minus => UnOp::Neg,
        TokenKind::Not => UnOp::Not,
        TokenKind::Hash => UnOp::Len,
        _ => return None,
    })
}

/// Map a token kind to the binary operator it denotes, if any.
fn ex_binop(kind: &TokenKind) -> Option<BinOp> {
    Some(match kind {
        TokenKind::Plus => BinOp::Add,
        TokenKind::Minus => BinOp::Sub,
        TokenKind::Star => BinOp::Mul,
        TokenKind::Slash => BinOp::Div,
        TokenKind::SlashSlash => BinOp::FloorDiv,
        TokenKind::Percent => BinOp::Mod,
        TokenKind::Caret => BinOp::Pow,
        TokenKind::DotDot => BinOp::Concat,
        TokenKind::EqEq => BinOp::Eq,
        TokenKind::TildeEq => BinOp::Ne,
        TokenKind::Lt => BinOp::Lt,
        TokenKind::Le => BinOp::Le,
        TokenKind::Gt => BinOp::Gt,
        TokenKind::Ge => BinOp::Ge,
        TokenKind::And => BinOp::And,
        TokenKind::Or => BinOp::Or,
        _ => return None,
    })
}
