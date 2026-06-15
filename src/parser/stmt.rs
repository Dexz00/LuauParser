//! Block and statement productions.
//!
//! This module implements the statement half of the grammar: [`parse_block`]
//! and its workhorse `st_statement`, plus the supporting productions for
//! function bodies, bindings, attributes and type aliases. Everything here
//! operates on `&mut Parser` and freely calls the expression
//! ([`Parser::parse_expr`], [`Parser::parse_expr_list`]) and type
//! ([`Parser::parse_type`], [`Parser::parse_return_type`],
//! [`Parser::parse_generic_params`]) productions defined in the sibling
//! sub-modules.
//!
//! Private helpers added here are prefixed `st_` to avoid colliding with the
//! other sub-modules in the shared `impl Parser` method namespace.

use super::Parser;
use crate::ast::*;
use crate::position::Span;
use crate::token::{StringValue, TokenKind};

impl Parser {
    // =======================================================================
    // Blocks
    // =======================================================================

    /// Parse a `block ::= {stat [';']} [laststat [';']]`.
    ///
    /// Stops at end of input or any block terminator (`end`, `else`,
    /// `elseif`, `until`). Empty statements (`;`) are silently skipped. The
    /// loop guarantees forward progress: if a statement iteration somehow
    /// consumes no tokens, an error is emitted and one token is bumped so the
    /// parser cannot spin forever.
    pub(crate) fn parse_block(&mut self) -> Block {
        let start = self.cur_span();
        let mut stmts: Vec<Stat> = Vec::new();
        loop {
            if self.at_eof() || self.st_at_block_end() {
                break;
            }
            // Empty statement: a bare `;` contributes nothing.
            if self.at(&TokenKind::Semicolon) {
                self.bump();
                continue;
            }
            let before = self.cur_span().start.offset;
            match self.st_statement() {
                Some(stat) => stmts.push(stat),
                None => break,
            }
            // Consume an optional trailing `;` after a statement.
            self.eat(&TokenKind::Semicolon);
            // Forward-progress safety net: if nothing was consumed, force it.
            if self.cur_span().start.offset == before && !self.at_eof() {
                let span = self.cur_span();
                self.error_at(format!("unexpected {}", self.peek_kind().describe()), span);
                self.bump();
            }
        }
        Block {
            stmts,
            span: start.to(self.prev_span()),
        }
    }

    /// Is the current token a block terminator?
    #[inline]
    fn st_at_block_end(&self) -> bool {
        matches!(
            self.peek_kind(),
            TokenKind::End | TokenKind::Else | TokenKind::Elseif | TokenKind::Until
        )
    }

    // =======================================================================
    // Statement dispatch
    // =======================================================================

    /// Parse a single statement. Returns `None` only at a block terminator or
    /// end of input (so [`parse_block`] knows to stop).
    fn st_statement(&mut self) -> Option<Stat> {
        if self.at_eof() || self.st_at_block_end() {
            return None;
        }

        // Recursion guard at the main statement entry point.
        if !self.enter() {
            let span = self.cur_span();
            // Drain one token so the block loop makes progress.
            self.bump();
            return Some(Stat {
                kind: StatKind::Error,
                span,
            });
        }
        let stat = self.st_statement_inner();
        self.leave();
        Some(stat)
    }

    /// The actual dispatch, factored out so the recursion guard always pairs
    /// `enter`/`leave`.
    fn st_statement_inner(&mut self) -> Stat {
        let start = self.cur_span();
        match self.peek_kind() {
            TokenKind::If => self.st_if(),
            TokenKind::While => self.st_while(),
            TokenKind::Do => self.st_do(),
            TokenKind::For => self.st_for(),
            TokenKind::Repeat => self.st_repeat(),
            TokenKind::Return => self.st_return(),
            TokenKind::Break => {
                self.bump();
                Stat {
                    kind: StatKind::Break,
                    span: self.finish(start),
                }
            }
            TokenKind::Function => {
                // `function funcname funcbody`.
                self.bump(); // consume `function`
                let name = self.st_funcname();
                let body = self.parse_func_body();
                Stat {
                    kind: StatKind::Function(FunctionStat {
                        attributes: Vec::new(),
                        name,
                        body,
                        is_const: false,
                    }),
                    span: self.finish(start),
                }
            }
            TokenKind::Local => self.st_local(),
            TokenKind::At => self.st_attributed(),
            _ => {
                // Contextual-keyword statements, then the expression-statement
                // fallback.
                if self.st_is_continue() {
                    self.bump();
                    return Stat {
                        kind: StatKind::Continue,
                        span: self.finish(start),
                    };
                }
                if self.st_is_type_alias() {
                    return self.st_type_alias(false, start);
                }
                if self.at_contextual("export") && self.nth_contextual(1, "type") {
                    self.bump(); // consume `export`
                    return self.st_type_alias(true, start);
                }
                if let Some(stat) = self.st_try_const() {
                    return stat;
                }
                self.st_expr_statement()
            }
        }
    }

    // =======================================================================
    // Contextual-keyword recognizers
    // =======================================================================

    /// `continue` is a contextual keyword: it is a `continue` statement unless
    /// the following token shows it is actually the head of an expression
    /// statement on an identifier named `continue` (e.g. `continue()` is a
    /// call, `continue.x = 1` an assignment). Like `break`/`return`, a bare
    /// `continue` followed by another statement (`continue f()`) is the
    /// `continue` statement, not an error.
    fn st_is_continue(&self) -> bool {
        if !self.at_contextual("continue") {
            return false;
        }
        // Only fall through to the expression-statement path (treat `continue`
        // as a plain identifier) when the next token begins a call/index/field/
        // method/assignment on it. In every other case it is a statement.
        !matches!(
            self.nth_kind(1),
            TokenKind::LParen
                | TokenKind::LBrace
                | TokenKind::LBracket
                | TokenKind::Dot
                | TokenKind::Colon
                | TokenKind::Str(_)
                | TokenKind::InterpSimple(_)
                | TokenKind::InterpBegin(_)
                | TokenKind::Assign
                | TokenKind::Comma
                | TokenKind::PlusEq
                | TokenKind::MinusEq
                | TokenKind::StarEq
                | TokenKind::SlashEq
                | TokenKind::SlashSlashEq
                | TokenKind::PercentEq
                | TokenKind::CaretEq
                | TokenKind::DotDotEq
        )
    }

    /// Recognize the `type` alias / `type function` forms while leaving `type`
    /// usable as a normal identifier (`local type = 5`, `type.foo = 1`).
    fn st_is_type_alias(&self) -> bool {
        if !self.at_contextual("type") {
            return false;
        }
        let next_is_name = matches!(self.nth_kind(1), TokenKind::Name(_));
        // `type NAME <`  or  `type NAME =`
        let alias = next_is_name && matches!(self.nth_kind(2), TokenKind::Lt | TokenKind::Assign);
        // `type function NAME`
        let type_function = matches!(self.nth_kind(1), TokenKind::Function)
            && matches!(self.nth_kind(2), TokenKind::Name(_));
        alias || type_function
    }

    /// Try the contextual `const` statements (`const function NAME ...` and
    /// `const NAME[, ...] = ...`). Returns `None` if `const` is being used as
    /// a plain identifier here.
    fn st_try_const(&mut self) -> Option<Stat> {
        if !self.at_contextual("const") {
            return None;
        }
        let start = self.cur_span();
        if matches!(self.nth_kind(1), TokenKind::Function) {
            self.bump(); // consume `const`
            self.bump(); // consume `function`
            let name = self.expect_name();
            let body = self.parse_func_body();
            return Some(Stat {
                kind: StatKind::LocalFunction(LocalFunctionStat {
                    attributes: Vec::new(),
                    name,
                    body,
                    is_const: true,
                }),
                span: self.finish(start),
            });
        }
        if matches!(self.nth_kind(1), TokenKind::Name(_)) {
            self.bump(); // consume `const`
            let bindings = self.st_binding_list();
            self.expect(&TokenKind::Assign);
            let values = self.parse_expr_list();
            return Some(Stat {
                kind: StatKind::Local(LocalStat {
                    bindings,
                    values,
                    is_const: true,
                }),
                span: self.finish(start),
            });
        }
        None
    }

    // =======================================================================
    // Control-flow statements
    // =======================================================================

    /// `if exp then block {elseif exp then block} [else block] end`.
    fn st_if(&mut self) -> Stat {
        let start = self.cur_span();
        self.bump(); // `if`
        let cond = self.parse_expr();
        self.expect(&TokenKind::Then);
        let then_branch = self.parse_block();

        let mut else_ifs: Vec<ElseIf> = Vec::new();
        let mut else_branch: Option<Block> = None;
        loop {
            if self.at(&TokenKind::Elseif) {
                let ei_start = self.cur_span();
                self.bump(); // `elseif`
                let ei_cond = self.parse_expr();
                self.expect(&TokenKind::Then);
                let ei_body = self.parse_block();
                else_ifs.push(ElseIf {
                    cond: ei_cond,
                    body: ei_body,
                    span: self.finish(ei_start),
                });
            } else if self.at(&TokenKind::Else) {
                self.bump(); // `else`
                else_branch = Some(self.parse_block());
                break;
            } else {
                break;
            }
        }
        self.expect_close(&TokenKind::End, start);
        Stat {
            kind: StatKind::If(IfStat {
                cond,
                then_branch,
                else_ifs,
                else_branch,
            }),
            span: self.finish(start),
        }
    }

    /// `while exp do block end`.
    fn st_while(&mut self) -> Stat {
        let start = self.cur_span();
        self.bump(); // `while`
        let cond = self.parse_expr();
        self.expect(&TokenKind::Do);
        let body = self.parse_block();
        self.expect_close(&TokenKind::End, start);
        Stat {
            kind: StatKind::While(WhileStat { cond, body }),
            span: self.finish(start),
        }
    }

    /// `do block end`.
    fn st_do(&mut self) -> Stat {
        let start = self.cur_span();
        self.bump(); // `do`
        let body = self.parse_block();
        self.expect_close(&TokenKind::End, start);
        Stat {
            kind: StatKind::Do(body),
            span: self.finish(start),
        }
    }

    /// `repeat block until exp`.
    fn st_repeat(&mut self) -> Stat {
        let start = self.cur_span();
        self.bump(); // `repeat`
        let body = self.parse_block();
        self.expect_close(&TokenKind::Until, start);
        let cond = self.parse_expr();
        Stat {
            kind: StatKind::Repeat(RepeatStat { body, cond }),
            span: self.finish(start),
        }
    }

    /// Numeric and generic `for` loops:
    /// - `for binding '=' exp ',' exp [',' exp] do block end`
    /// - `for bindinglist 'in' explist do block end`
    fn st_for(&mut self) -> Stat {
        let start = self.cur_span();
        self.bump(); // `for`
        let first = self.parse_binding();

        if self.at(&TokenKind::Assign) {
            // Numeric for.
            self.bump(); // `=`
            let from = self.parse_expr();
            self.expect(&TokenKind::Comma);
            let to = self.parse_expr();
            let step = if self.eat(&TokenKind::Comma) {
                Some(self.parse_expr())
            } else {
                None
            };
            self.expect(&TokenKind::Do);
            let body = self.parse_block();
            self.expect_close(&TokenKind::End, start);
            Stat {
                kind: StatKind::NumericFor(NumericForStat {
                    var: first,
                    start: from,
                    end: to,
                    step,
                    body,
                }),
                span: self.finish(start),
            }
        } else {
            // Generic for.
            let mut vars = vec![first];
            while self.eat(&TokenKind::Comma) {
                vars.push(self.parse_binding());
            }
            self.expect(&TokenKind::In);
            let exprs = self.parse_expr_list();
            self.expect(&TokenKind::Do);
            let body = self.parse_block();
            self.expect_close(&TokenKind::End, start);
            Stat {
                kind: StatKind::GenericFor(GenericForStat { vars, exprs, body }),
                span: self.finish(start),
            }
        }
    }

    /// `return [explist]`.
    fn st_return(&mut self) -> Stat {
        let start = self.cur_span();
        self.bump(); // `return`
        let exprs = if self.at_eof() || self.at(&TokenKind::Semicolon) || self.st_at_block_end() {
            Vec::new()
        } else {
            self.parse_expr_list()
        };
        Stat {
            kind: StatKind::Return(ReturnStat { exprs }),
            span: self.finish(start),
        }
    }

    // =======================================================================
    // `local`
    // =======================================================================

    /// `local function NAME funcbody` or `local bindinglist ['=' explist]`.
    fn st_local(&mut self) -> Stat {
        let start = self.cur_span();
        self.bump(); // `local`
        if self.at(&TokenKind::Function) {
            self.bump(); // `function`
            let name = self.expect_name();
            let body = self.parse_func_body();
            Stat {
                kind: StatKind::LocalFunction(LocalFunctionStat {
                    attributes: Vec::new(),
                    name,
                    body,
                    is_const: false,
                }),
                span: self.finish(start),
            }
        } else {
            let bindings = self.st_binding_list();
            let values = if self.eat(&TokenKind::Assign) {
                self.parse_expr_list()
            } else {
                Vec::new()
            };
            Stat {
                kind: StatKind::Local(LocalStat {
                    bindings,
                    values,
                    is_const: false,
                }),
                span: self.finish(start),
            }
        }
    }

    // =======================================================================
    // Attributed declarations (`@attr ... function ...`)
    // =======================================================================

    /// `attributes 'function' funcname funcbody` or
    /// `attributes 'local' 'function' NAME funcbody`.
    fn st_attributed(&mut self) -> Stat {
        let start = self.cur_span();
        let attributes = self.parse_attributes();
        if self.at(&TokenKind::Function) {
            self.bump(); // `function`
            let name = self.st_funcname();
            let body = self.parse_func_body();
            Stat {
                kind: StatKind::Function(FunctionStat {
                    attributes,
                    name,
                    body,
                    is_const: false,
                }),
                span: self.finish(start),
            }
        } else if self.at(&TokenKind::Local) && matches!(self.nth_kind(1), TokenKind::Function) {
            self.bump(); // `local`
            self.bump(); // `function`
            let name = self.expect_name();
            let body = self.parse_func_body();
            Stat {
                kind: StatKind::LocalFunction(LocalFunctionStat {
                    attributes,
                    name,
                    body,
                    is_const: false,
                }),
                span: self.finish(start),
            }
        } else {
            // Attributes can only precede a `function` or `local function`
            // declaration. Anything else (e.g. `@native local x = 1`) is an
            // error. Recover by skipping the offending token so the block loop
            // makes progress without fabricating a declaration.
            let span = self.cur_span();
            self.error_at(
                "attributes can only precede a function or local function declaration",
                span,
            );
            if !self.at_eof() && !self.st_at_block_end() {
                self.bump();
            }
            Stat {
                kind: StatKind::Error,
                span: self.finish(start),
            }
        }
    }

    // =======================================================================
    // Expression statements: call / assignment / compound assignment
    // =======================================================================

    /// `varlist '=' explist | var compoundop exp | functioncall`.
    fn st_expr_statement(&mut self) -> Stat {
        let start = self.cur_span();
        let first = self.parse_expr();

        // Assignment (single or multiple targets).
        if self.at(&TokenKind::Assign) || self.at(&TokenKind::Comma) {
            let mut targets = vec![first];
            while self.eat(&TokenKind::Comma) {
                targets.push(self.parse_expr());
            }
            self.expect(&TokenKind::Assign);
            let values = self.parse_expr_list();
            for target in &targets {
                if !target.is_assignable() {
                    self.error_at("cannot assign to this expression", target.span);
                }
            }
            return Stat {
                kind: StatKind::Assign(AssignStat { targets, values }),
                span: self.finish(start),
            };
        }

        // Compound assignment.
        if let Some(op) = self.st_compound_op() {
            self.bump(); // consume the compound-assign operator
            let value = self.parse_expr();
            if !first.is_assignable() {
                self.error_at("cannot assign to this expression", first.span);
            }
            return Stat {
                kind: StatKind::CompoundAssign(CompoundAssignStat {
                    target: first,
                    op,
                    value,
                }),
                span: self.finish(start),
            };
        }

        // Bare call statement.
        if first.is_call() {
            let span = first.span;
            return Stat {
                kind: StatKind::Call(first),
                span,
            };
        }

        // Anything else standing alone is not a statement.
        self.error_at("unexpected expression; expected a statement", first.span);
        Stat {
            kind: StatKind::Error,
            span: self.finish(start),
        }
    }

    /// Map the current token, if it is a compound-assignment operator, to its
    /// [`CompoundOp`]. Does not consume.
    fn st_compound_op(&self) -> Option<CompoundOp> {
        Some(match self.peek_kind() {
            TokenKind::PlusEq => CompoundOp::Add,
            TokenKind::MinusEq => CompoundOp::Sub,
            TokenKind::StarEq => CompoundOp::Mul,
            TokenKind::SlashEq => CompoundOp::Div,
            TokenKind::SlashSlashEq => CompoundOp::FloorDiv,
            TokenKind::PercentEq => CompoundOp::Mod,
            TokenKind::CaretEq => CompoundOp::Pow,
            TokenKind::DotDotEq => CompoundOp::Concat,
            _ => return None,
        })
    }

    // =======================================================================
    // Function names and bodies
    // =======================================================================

    /// `funcname ::= NAME {'.' NAME} [':' NAME]`.
    ///
    /// The caller has already consumed the leading `function` keyword.
    fn st_funcname(&mut self) -> FuncName {
        let start = self.cur_span();
        let base = self.expect_name();
        let mut path: Vec<Name> = Vec::new();
        while self.eat(&TokenKind::Dot) {
            path.push(self.expect_name());
        }
        let method = if self.eat(&TokenKind::Colon) {
            Some(self.expect_name())
        } else {
            None
        };
        FuncName {
            base,
            path,
            method,
            span: self.finish(start),
        }
    }

    /// `funcbody ::= ['<' generics '>'] '(' [parlist] ')' [':' ReturnType] block 'end'`.
    ///
    /// Begins at the generics `<` or the parameter `(`; the `function`
    /// keyword, function name and any attributes have already been consumed by
    /// the caller.
    pub(crate) fn parse_func_body(&mut self) -> FuncBody {
        let start = self.cur_span();
        let generics = if self.at(&TokenKind::Lt) {
            self.parse_generic_params(false)
        } else {
            Vec::new()
        };

        let lparen = self.expect(&TokenKind::LParen);

        let mut params: Vec<Binding> = Vec::new();
        let mut vararg: Option<Vararg> = None;
        if !self.at(&TokenKind::RParen) {
            loop {
                if self.at(&TokenKind::Ellipsis) {
                    vararg = Some(self.st_vararg());
                    break;
                }
                params.push(self.parse_binding());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect_close(&TokenKind::RParen, lparen);

        let return_type = if self.eat(&TokenKind::Colon) {
            Some(self.parse_return_type())
        } else {
            None
        };

        let body = self.parse_block();
        self.expect_close(&TokenKind::End, start);

        FuncBody {
            generics,
            params,
            vararg,
            return_type,
            body,
            span: self.finish(start),
        }
    }

    /// `'...' [':' (GenericTypePack | Type)]`. The current token is `...`.
    fn st_vararg(&mut self) -> Vararg {
        let start = self.cur_span();
        self.bump(); // `...`
        let ty = if self.eat(&TokenKind::Colon) {
            // `T...` -> a generic type pack; otherwise a plain (variadic) type.
            if matches!(self.peek_kind(), TokenKind::Name(_))
                && matches!(self.nth_kind(1), TokenKind::Ellipsis)
            {
                let name = self.expect_name();
                self.bump(); // `...`
                let span = name.span.to(self.prev_span());
                Some(Type::new(TypeKind::GenericPack(name), span))
            } else {
                Some(self.parse_type())
            }
        } else {
            None
        };
        Vararg {
            ty,
            span: self.finish(start),
        }
    }

    // =======================================================================
    // Bindings
    // =======================================================================

    /// `bindinglist ::= binding {',' binding}`.
    fn st_binding_list(&mut self) -> Vec<Binding> {
        let mut bindings = vec![self.parse_binding()];
        while self.eat(&TokenKind::Comma) {
            bindings.push(self.parse_binding());
        }
        bindings
    }

    /// `binding ::= NAME [':' Type]`.
    pub(crate) fn parse_binding(&mut self) -> Binding {
        let start = self.cur_span();
        let name = self.expect_name();
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type())
        } else {
            None
        };
        Binding {
            name,
            ty,
            span: self.finish(start),
        }
    }

    // =======================================================================
    // Type aliases / type functions
    // =======================================================================

    /// `['export'] type NAME ['<' generics '>'] '=' Type` or
    /// `['export'] type function NAME funcbody`.
    ///
    /// The caller has handled `export` (passed via `export`); this consumes the
    /// `type` keyword itself.
    fn st_type_alias(&mut self, export: bool, start: Span) -> Stat {
        self.bump(); // `type`

        if self.at(&TokenKind::Function) {
            self.bump(); // `function`
            let name = self.expect_name();
            let body = self.parse_func_body();
            return Stat {
                kind: StatKind::TypeFunction(TypeFunctionStat { export, name, body }),
                span: self.finish(start),
            };
        }

        let name = self.expect_name();
        let generics = if self.at(&TokenKind::Lt) {
            self.parse_generic_params(true)
        } else {
            Vec::new()
        };
        self.expect(&TokenKind::Assign);
        let ty = self.parse_type();
        Stat {
            kind: StatKind::TypeAlias(TypeAliasStat {
                export,
                name,
                generics,
                ty,
            }),
            span: self.finish(start),
        }
    }

    // =======================================================================
    // Attributes (`@native`, `@[deprecated("..."), inline]`)
    // =======================================================================

    /// `attributes ::= {attribute}` where
    /// `attribute ::= '@' NAME | '@[' parattr {',' parattr} ']'`.
    pub(crate) fn parse_attributes(&mut self) -> Vec<Attribute> {
        let mut attrs: Vec<Attribute> = Vec::new();
        while self.at(&TokenKind::At) {
            let start = self.cur_span();
            self.bump(); // `@`
            if self.at(&TokenKind::LBracket) {
                let lbracket = self.cur_span();
                self.bump(); // `[`
                let mut parattrs: Vec<ParAttr> = Vec::new();
                if !self.at(&TokenKind::RBracket) {
                    loop {
                        parattrs.push(self.st_parattr());
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        // Tolerate a trailing comma before `]`.
                        if self.at(&TokenKind::RBracket) {
                            break;
                        }
                    }
                }
                self.expect_close(&TokenKind::RBracket, lbracket);
                attrs.push(Attribute {
                    kind: AttributeKind::List(parattrs),
                    span: self.finish(start),
                });
            } else {
                let name = self.expect_name();
                attrs.push(Attribute {
                    kind: AttributeKind::Simple(name),
                    span: self.finish(start),
                });
            }
        }
        attrs
    }

    /// `parattr ::= NAME [pars]` where
    /// `pars ::= '(' [litlist] ')' | littable | STRING`.
    fn st_parattr(&mut self) -> ParAttr {
        let start = self.cur_span();
        let name = self.expect_name();
        let args = if self.at(&TokenKind::LParen) {
            let lparen = self.cur_span();
            self.bump(); // `(`
            let mut lits: Vec<Literal> = Vec::new();
            if !self.at(&TokenKind::RParen) {
                loop {
                    lits.push(self.st_literal());
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    if self.at(&TokenKind::RParen) {
                        break;
                    }
                }
            }
            self.expect_close(&TokenKind::RParen, lparen);
            Some(AttrArgs::Paren(lits))
        } else if self.at(&TokenKind::LBrace) {
            Some(AttrArgs::Table(self.st_lit_table()))
        } else if let TokenKind::Str(_) = self.peek_kind() {
            Some(AttrArgs::Str(self.st_string_value()))
        } else {
            None
        };
        ParAttr {
            name,
            args,
            span: self.finish(start),
        }
    }

    /// `literal ::= 'nil' | 'false' | 'true' | NUMBER | STRING | littable`.
    fn st_literal(&mut self) -> Literal {
        match self.peek_kind() {
            TokenKind::Nil => {
                self.bump();
                Literal::Nil
            }
            TokenKind::True => {
                self.bump();
                Literal::Bool(true)
            }
            TokenKind::False => {
                self.bump();
                Literal::Bool(false)
            }
            TokenKind::Number { .. } => {
                let tok = self.bump();
                if let TokenKind::Number { raw, value } = tok.kind {
                    Literal::Number { raw, value }
                } else {
                    unreachable!()
                }
            }
            TokenKind::Str(_) => Literal::Str(self.st_string_value()),
            TokenKind::LBrace => Literal::Table(self.st_lit_table()),
            _ => {
                let span = self.cur_span();
                self.error_at(
                    format!("expected a literal, found {}", self.peek_kind().describe()),
                    span,
                );
                Literal::Nil
            }
        }
    }

    /// `littable ::= '{' [litfield {fieldsep litfield} [fieldsep]] '}'` where
    /// `litfield ::= [NAME '='] literal` and `fieldsep ::= ',' | ';'`.
    fn st_lit_table(&mut self) -> LitTable {
        let start = self.cur_span();
        let lbrace = self.expect(&TokenKind::LBrace);
        let mut fields: Vec<LitField> = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at_eof() {
            let f_start = self.cur_span();
            // `NAME '='` named field vs. a positional literal.
            let name = if matches!(self.peek_kind(), TokenKind::Name(_))
                && matches!(self.nth_kind(1), TokenKind::Assign)
            {
                let n = self.expect_name();
                self.bump(); // `=`
                Some(n)
            } else {
                None
            };
            let value = self.st_literal();
            fields.push(LitField {
                name,
                value,
                span: self.finish(f_start),
            });
            if !self.eat(&TokenKind::Comma) && !self.eat(&TokenKind::Semicolon) {
                break;
            }
        }
        self.expect_close(&TokenKind::RBrace, lbrace);
        LitTable {
            fields,
            span: start.to(self.prev_span()),
        }
    }

    /// Consume a string token, returning its decoded [`StringValue`]. Assumes
    /// the current token is a [`TokenKind::Str`].
    fn st_string_value(&mut self) -> StringValue {
        let tok = self.bump();
        if let TokenKind::Str(value) = tok.kind {
            value
        } else {
            // Caller guards on `Str`; reaching here would be a logic error, but
            // we recover with a synthetic empty string rather than panicking.
            StringValue {
                value: String::new(),
                style: crate::token::StringStyle::Double,
            }
        }
    }
}
