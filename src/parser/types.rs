//! Type-annotation parsing.
//!
//! This sub-module owns every grammar production under Luau's `Type`
//! non-terminal: simple types, references, table types, function types, type
//! packs, union / intersection / optional types, and the generic parameter
//! lists shared with type aliases and function bodies.
//!
//! The public contract (called from `stmt.rs`, `expr.rs` and the parser core):
//!
//! - [`Parser::parse_type`] — a full `Type` (union / intersection / optional).
//! - [`Parser::parse_return_type`] — `: ReturnType` position; may yield a pack,
//!   a variadic, or a generic-pack [`TypeKind`].
//! - [`Parser::parse_generic_params`] — a `< ... >` list, optionally with
//!   defaults.
//!
//! All private helpers are prefixed `ty_` so they never collide with the
//! `ex_`/`st_` helpers the sibling modules add to the same `impl Parser`.

use crate::ast::*;
use crate::parser::Parser;
use crate::position::Span;
use crate::token::TokenKind;

impl Parser {
    // =======================================================================
    // Contract entry points
    // =======================================================================

    /// Parse a full type: `Type ::= Union | Intersection`.
    ///
    /// First parses one member (a simple type with trailing `?` sugar). If the
    /// next token is `|` the result is a union, if it is `&` an intersection;
    /// otherwise the lone member is returned as-is. A leading `|` or `&` before
    /// the first member is tolerated, matching the official grammar (`'|' A
    /// '|' B`).
    ///
    /// Recursion is guarded by [`Parser::enter`]; on overflow an
    /// [`TypeKind::Error`] node is returned without recursing.
    pub(crate) fn parse_type(&mut self) -> Type {
        // Ordinary `Type` positions (annotations, alias bodies, assertions) do
        // NOT permit a bare type pack `(A, B)` / `()` / `(...T)`.
        self.ty_or_pack(false)
    }

    /// The shared implementation behind [`Parser::parse_type`].
    ///
    /// `pack_allowed` is `true` only in positions where a bare type pack is a
    /// legal `Type` (a generic type ARGUMENT, or a `-> ReturnType`). When it is
    /// `false`, a parenthesized multi-element / empty / variadic pack is
    /// rejected with a diagnostic by [`Parser::ty_function_or_paren`].
    fn ty_or_pack(&mut self, pack_allowed: bool) -> Type {
        let start = self.cur_span();
        if !self.enter() {
            return Type::new(TypeKind::Error, Span::at(start.start));
        }

        // The grammar permits a leading `|`/`&` before the first member.
        let leading_pipe = self.eat(&TokenKind::Pipe);
        let leading_amp = !leading_pipe && self.eat(&TokenKind::Amp);

        // Luau forbids mixing `|` and `&` at one level without parentheses,
        // *including* via the `?` optional sugar (which is itself a union). We
        // therefore track both an "intersection seen" and "union seen" flag —
        // the latter set by a `|` separator OR by a member-level `?` — and emit
        // the mixing diagnostic once if both appear.
        let mut saw_union = leading_pipe;
        let mut saw_intersection = leading_amp;
        let mut reported_mix = false;

        // A bare pack is only ever the *whole* type; once it participates in a
        // union/intersection it is no longer a legal pack. So the pack is only
        // allowed for the first member, and only if it is not preceded by a
        // leading `|`/`&`.
        let first_pack_allowed = pack_allowed && !leading_pipe && !leading_amp;
        let (first, first_had_opt) = self.ty_member(first_pack_allowed);
        if first_had_opt {
            saw_union = true;
        }

        // Gather every member at this level along with the separator kind that
        // *introduced* it, so the resulting node reflects the dominant operator
        // even on a (recovered) mixed input.
        let mut members = vec![first];
        loop {
            if self.eat(&TokenKind::Amp) {
                saw_intersection = true;
            } else if self.eat(&TokenKind::Pipe) {
                saw_union = true;
            } else {
                break;
            }
            if saw_union && saw_intersection && !reported_mix {
                reported_mix = true;
                self.error_at(
                    "mixing union and intersection types is not allowed; wrap in parentheses",
                    self.finish(start),
                );
            }
            // Subsequent members are union/intersection operands, never packs.
            let (member, had_opt) = self.ty_member(false);
            if had_opt {
                saw_union = true;
                if saw_intersection && !reported_mix {
                    reported_mix = true;
                    self.error_at(
                        "mixing union and intersection types is not allowed; wrap in parentheses",
                        self.finish(start),
                    );
                }
            }
            members.push(member);
        }

        let result = if members.len() == 1 {
            // A lone member (no `|`/`&` separators at this level): return it
            // as-is. Any member-level `?` is already baked into the member.
            members.into_iter().next().unwrap()
        } else if saw_intersection && !saw_union {
            Type::new(TypeKind::Intersection(members), self.finish(start))
        } else if saw_union && !saw_intersection {
            Type::new(TypeKind::Union(members), self.finish(start))
        } else {
            // Mixed (already reported). Pick the operator of the *first*
            // separator for the recovery node: a leading `&`, otherwise treat
            // it as a union (the `?`/`|` case).
            if leading_amp {
                Type::new(TypeKind::Intersection(members), self.finish(start))
            } else {
                Type::new(TypeKind::Union(members), self.finish(start))
            }
        };

        self.leave();
        result
    }

    /// Parse a `: ReturnType` annotation.
    ///
    /// `ReturnType ::= Type | TypePack | GenericTypePack | VariadicTypePack`.
    /// The leading-`...` and `NAME...` pack forms are handled here directly;
    /// the `(A, B)` pack and `() -> T` function forms are handled by
    /// [`Parser::parse_type`] (via the paren dispatch).
    pub(crate) fn parse_return_type(&mut self) -> Type {
        let start = self.cur_span();
        if self.at(&TokenKind::Ellipsis) {
            // `...T` — a variadic type pack.
            self.bump();
            let inner = self.parse_type();
            return Type::new(TypeKind::Variadic(inner), self.finish(start));
        }
        if matches!(self.peek_kind(), TokenKind::Name(_))
            && matches!(self.nth_kind(1), TokenKind::Ellipsis)
        {
            // `T...` — a generic type pack reference.
            let name = self.expect_name();
            self.expect(&TokenKind::Ellipsis);
            return Type::new(TypeKind::GenericPack(name), self.finish(start));
        }
        // A `-> ReturnType` permits a bare type pack, e.g. `-> (number, string)`.
        self.ty_or_pack(true)
    }

    /// Parse a generic parameter list `< ... >`.
    ///
    /// The current token must be `<`. Each entry is `NAME` (a type parameter)
    /// or `NAME '...'` (a generic type-pack parameter). When `with_defaults` is
    /// set, an `= Default` clause is accepted after each entry
    /// (`GenericTypeListWithDefaults`).
    pub(crate) fn parse_generic_params(&mut self, with_defaults: bool) -> Vec<GenericParam> {
        let mut params = Vec::new();
        let open = self.expect(&TokenKind::Lt);
        if self.at(&TokenKind::Gt) {
            self.expect_close(&TokenKind::Gt, open);
            return params;
        }
        // Track ordering constraints across the list:
        //  - generic TYPE params must precede generic TYPE-PACK params;
        //  - once a param carries a default, every later param must too.
        let mut seen_pack = false;
        let mut seen_default = false;
        loop {
            let start = self.cur_span();
            let name = self.expect_name();
            let is_pack = self.eat(&TokenKind::Ellipsis);
            let default = if with_defaults && self.eat(&TokenKind::Assign) {
                if is_pack {
                    Some(GenericDefault::Pack(self.ty_default_pack()))
                } else {
                    Some(GenericDefault::Type(self.parse_type()))
                }
            } else {
                None
            };
            let span = self.finish(start);

            // #1: a plain type parameter after a generic type-pack parameter is
            // illegal ("Generic types come before generic type packs").
            if seen_pack && !is_pack {
                self.error_at("generic types come before generic type packs", span);
            }
            // #2: once a default has appeared, every subsequent parameter must
            // also have one (only enforced in `*WithDefaults` positions).
            if with_defaults && seen_default && default.is_none() {
                self.error_at(
                    "generic parameter with a default must not be followed by one without a default",
                    span,
                );
            }
            if is_pack {
                seen_pack = true;
            }
            if default.is_some() {
                seen_default = true;
            }

            params.push(GenericParam {
                name,
                is_pack,
                default,
                span,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect_close(&TokenKind::Gt, open);
        params
    }

    // =======================================================================
    // Union / intersection members
    // =======================================================================

    /// Parse a single union/intersection member: a simple type followed by zero
    /// or more `?` optional markers (`T??` is `((T?)?)`).
    ///
    /// Returns the parsed member plus a flag indicating whether at least one
    /// `?` was consumed. The flag lets [`Parser::ty_or_pack`] treat a
    /// member-level `?` as a union indicator for the mixing check (`A? & B`).
    ///
    /// `pack_allowed` is forwarded to [`Parser::ty_simple`] so a bare pack is
    /// only accepted where the grammar permits one.
    fn ty_member(&mut self, pack_allowed: bool) -> (Type, bool) {
        let start = self.cur_span();
        let mut ty = self.ty_simple(pack_allowed);
        let mut chain = 0usize;
        while self.eat(&TokenKind::Question) {
            chain += 1;
            if !self.chain_within_limit(chain) {
                break;
            }
            ty = Type::new(TypeKind::Optional(ty), self.finish(start));
        }
        (ty, chain > 0)
    }

    // =======================================================================
    // Simple types
    // =======================================================================

    /// Parse a `SimpleType`: the atom of the type grammar (before any `?`, `|`
    /// or `&`).
    ///
    /// `pack_allowed` is forwarded to [`Parser::ty_function_or_paren`]: a bare
    /// `( ... )` type pack is only legal when the caller is in a pack position.
    fn ty_simple(&mut self, pack_allowed: bool) -> Type {
        let start = self.cur_span();
        match self.peek_kind() {
            TokenKind::Nil => {
                self.bump();
                Type::new(TypeKind::Nil, self.finish(start))
            }
            TokenKind::True => {
                self.bump();
                Type::new(TypeKind::Bool(true), self.finish(start))
            }
            TokenKind::False => {
                self.bump();
                Type::new(TypeKind::Bool(false), self.finish(start))
            }
            TokenKind::Str(_) => {
                // Singleton string type, e.g. `"literal"`.
                let tok = self.bump();
                let value = match tok.kind {
                    TokenKind::Str(v) => v,
                    _ => unreachable!(),
                };
                Type::new(TypeKind::String(value), self.finish(start))
            }
            TokenKind::LBrace => self.ty_table(),
            TokenKind::LParen | TokenKind::Lt => self.ty_function_or_paren(pack_allowed),
            TokenKind::Ellipsis => {
                // A variadic type pack element in pack / return position.
                self.bump();
                let inner = self.parse_type();
                Type::new(TypeKind::Variadic(inner), self.finish(start))
            }
            TokenKind::Name(_) => {
                if self.at_contextual("typeof") && matches!(self.nth_kind(1), TokenKind::LParen) {
                    // `typeof '(' exp ')'`.
                    self.bump(); // `typeof`
                    let open = self.expect(&TokenKind::LParen);
                    let expr = self.parse_expr();
                    self.expect_close(&TokenKind::RParen, open);
                    Type::new(TypeKind::Typeof(expr), self.finish(start))
                } else {
                    self.ty_reference()
                }
            }
            _ => {
                let span = self.cur_span();
                self.error_at(
                    format!("expected a type, found {}", self.peek_kind().describe()),
                    span,
                );
                Type::new(TypeKind::Error, Span::at(span.start))
            }
        }
    }

    /// Parse a named/reference type:
    /// `NAME ['.' NAME] ['<' TypeParams '>']`.
    fn ty_reference(&mut self) -> Type {
        let start = self.cur_span();
        let mut name = self.expect_name();
        let mut prefix = None;
        if self.eat(&TokenKind::Dot) {
            // Module-qualified: the first name was the module prefix.
            prefix = Some(name);
            name = self.expect_name();
        }
        let args = if self.at(&TokenKind::Lt) {
            self.ty_args()
        } else {
            Vec::new()
        };
        Type::new(
            TypeKind::Reference(TypeReference { prefix, name, args }),
            self.finish(start),
        )
    }

    /// Parse a generic type-argument list `< ... >` for a reference type.
    ///
    /// Each argument is a [`Parser::ty_pack_element`], so packs, variadics and
    /// generic packs are all valid type arguments. Nested generics naturally
    /// produce two separate `>` tokens (`Gt Gt`), which is fine: each list
    /// closes with its own `>`.
    fn ty_args(&mut self) -> Vec<Type> {
        let mut args = Vec::new();
        let open = self.expect(&TokenKind::Lt);
        if self.at(&TokenKind::Gt) {
            self.expect_close(&TokenKind::Gt, open);
            return args;
        }
        loop {
            args.push(self.ty_pack_element());
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect_close(&TokenKind::Gt, open);
        args
    }

    /// Parse a single element in a type-argument list. This allows the pack
    /// forms (`...T`, `T...`) in addition to ordinary types; a parenthesized
    /// `(A, B)` argument is parsed by [`Parser::ty_or_pack`] with packs allowed,
    /// which yields a [`TypeKind::Pack`] / [`TypeKind::Paren`] as appropriate.
    fn ty_pack_element(&mut self) -> Type {
        let start = self.cur_span();
        if self.at(&TokenKind::Ellipsis) {
            // `...T` — a variadic type pack.
            self.bump();
            let inner = self.parse_type();
            return Type::new(TypeKind::Variadic(inner), self.finish(start));
        }
        if matches!(self.peek_kind(), TokenKind::Name(_))
            && matches!(self.nth_kind(1), TokenKind::Ellipsis)
        {
            // `T...` — a generic type pack reference.
            let name = self.expect_name();
            self.expect(&TokenKind::Ellipsis);
            return Type::new(TypeKind::GenericPack(name), self.finish(start));
        }
        // A generic ARGUMENT may itself be a bare type pack `(A, B)`.
        self.ty_or_pack(true)
    }

    // =======================================================================
    // Table types
    // =======================================================================

    /// Parse a table type:
    /// `TableType ::= '{' Type '}' | '{' [PropList] '}'`.
    ///
    /// Distinguishes the array shorthand `{ T }` from a property/indexer list by
    /// the shape of the first member.
    fn ty_table(&mut self) -> Type {
        let start = self.cur_span();
        let open = self.expect(&TokenKind::LBrace);

        // Empty table type `{}`.
        if self.at(&TokenKind::RBrace) {
            self.expect_close(&TokenKind::RBrace, open);
            let span = self.finish(start);
            return Type::new(
                TypeKind::Table(TableType {
                    props: Vec::new(),
                    indexer: None,
                    array: None,
                    span,
                }),
                span,
            );
        }

        // Detect a leading `read`/`write` access modifier. It only counts as a
        // modifier when followed by an indexer `[` or a property `NAME :` — a
        // bare `read :` / `write :` means the property is *named* `read`/`write`.
        let access = self.ty_access_modifier();

        // Array shorthand `{ T }`: only when there is no access modifier and the
        // first member is neither an indexer nor a `NAME :` property.
        let is_indexer = self.at(&TokenKind::LBracket);
        let is_prop = matches!(self.peek_kind(), TokenKind::Name(_))
            && matches!(self.nth_kind(1), TokenKind::Colon);

        if access.is_none() && !is_indexer && !is_prop {
            let elem = self.parse_type();
            let close = self.expect_close(&TokenKind::RBrace, open);
            let span = start.to(close);
            return Type::new(
                TypeKind::Table(TableType {
                    props: Vec::new(),
                    indexer: None,
                    array: Some(elem),
                    span,
                }),
                span,
            );
        }

        // Property-list form. Parse members until the closing brace, separated
        // by `,` / `;` (with an optional trailing separator).
        let mut props: Vec<TableTypeProp> = Vec::new();
        let mut indexer: Option<TableIndexer> = None;
        let mut access = access;

        loop {
            let member_start = self.cur_span();
            if self.at(&TokenKind::LBracket) {
                // `['read'|'write'] '[' Type ']' ':' Type` — an indexer.
                self.bump(); // `[`
                let key = self.parse_type();
                self.expect(&TokenKind::RBracket);
                self.expect(&TokenKind::Colon);
                let value = self.parse_type();
                let span = self.finish(member_start);
                let new_indexer = TableIndexer {
                    access,
                    key,
                    value,
                    span,
                };
                if indexer.is_some() {
                    self.warn_at("table type already has an indexer; ignoring this one", span);
                } else {
                    indexer = Some(new_indexer);
                }
            } else if matches!(self.peek_kind(), TokenKind::Name(_)) {
                // `['read'|'write'] NAME ':' Type` — a named property.
                let name = self.expect_name();
                self.expect(&TokenKind::Colon);
                let ty = self.parse_type();
                let span = self.finish(member_start);
                props.push(TableTypeProp {
                    access,
                    name,
                    ty,
                    span,
                });
            } else {
                // Unexpected token inside the prop list; report and stop so we
                // do not loop forever.
                self.error(format!(
                    "expected a table property or indexer, found {}",
                    self.peek_kind().describe()
                ));
                break;
            }

            // Field separator (`,` or `;`). A missing separator ends the list.
            let had_sep = self.eat(&TokenKind::Comma) || self.eat(&TokenKind::Semicolon);
            if self.at(&TokenKind::RBrace) || self.at_eof() {
                break;
            }
            if !had_sep {
                // No separator and not at the end: report and stop.
                self.error(format!(
                    "expected `,` or `;` between table type members, found {}",
                    self.peek_kind().describe()
                ));
                break;
            }
            // Re-read an access modifier for the next member.
            access = self.ty_access_modifier();
        }

        let close = self.expect_close(&TokenKind::RBrace, open);
        let span = start.to(close);
        Type::new(
            TypeKind::Table(TableType {
                props,
                indexer,
                array: None,
                span,
            }),
            span,
        )
    }

    /// Consume and return a `read`/`write` access modifier *iff* it is followed
    /// by something that makes it an actual modifier (an indexer `[`, or a
    /// `NAME :` property). A `read`/`write` directly followed by `:` is a
    /// property *name*, not a modifier, and is left in place.
    fn ty_access_modifier(&mut self) -> Option<Access> {
        let is_read = self.at_contextual("read");
        let is_write = !is_read && self.at_contextual("write");
        if !is_read && !is_write {
            return None;
        }
        // Followed by an indexer, or by `NAME :`?
        let followed_by_indexer = matches!(self.nth_kind(1), TokenKind::LBracket);
        let followed_by_prop = matches!(self.nth_kind(1), TokenKind::Name(_))
            && matches!(self.nth_kind(2), TokenKind::Colon);
        if !followed_by_indexer && !followed_by_prop {
            return None;
        }
        self.bump(); // consume `read` / `write`
        Some(if is_read { Access::Read } else { Access::Write })
    }

    // =======================================================================
    // Function types, parenthesized types and type packs
    // =======================================================================

    /// Parse a construct that starts with `<` or `(`: a function type, a
    /// parenthesized type, or a type pack.
    ///
    /// A leading `<` always implies a function type (generics belong only to
    /// function types). After the `( ... )` list, an `->` makes it a function
    /// type; otherwise it is a parenthesized type (single, unnamed element) or a
    /// type pack (multiple elements, or a trailing variadic / named element).
    ///
    /// `pack_allowed` controls whether a *bare* type pack (the multi-element,
    /// empty `()`, or variadic `( ...T )` forms with no following `->`) is legal
    /// here: it is rejected with a diagnostic in ordinary `Type` positions.
    fn ty_function_or_paren(&mut self, pack_allowed: bool) -> Type {
        let start = self.cur_span();
        let generics = if self.at(&TokenKind::Lt) {
            self.parse_generic_params(false)
        } else {
            Vec::new()
        };

        let open = self.expect(&TokenKind::LParen);

        // Gather a list of `[NAME ':'] Type` entries plus an optional trailing
        // variadic / generic-pack tail.
        let mut params: Vec<(Option<Name>, Type)> = Vec::new();
        let mut vararg: Option<Type> = None;

        if !self.at(&TokenKind::RParen) {
            loop {
                let elem_start = self.cur_span();
                if self.at(&TokenKind::Ellipsis) {
                    // `...T` — a variadic tail; nothing may follow it.
                    self.bump();
                    let inner = self.parse_type();
                    vararg = Some(Type::new(
                        TypeKind::Variadic(inner),
                        self.finish(elem_start),
                    ));
                    break;
                }
                if matches!(self.peek_kind(), TokenKind::Name(_))
                    && matches!(self.nth_kind(1), TokenKind::Ellipsis)
                {
                    // `T...` — a generic-pack tail; nothing may follow it.
                    let name = self.expect_name();
                    self.expect(&TokenKind::Ellipsis);
                    vararg = Some(Type::new(
                        TypeKind::GenericPack(name),
                        self.finish(elem_start),
                    ));
                    break;
                }
                // Optionally-named parameter: `NAME ':' Type`.
                let name = if matches!(self.peek_kind(), TokenKind::Name(_))
                    && matches!(self.nth_kind(1), TokenKind::Colon)
                {
                    let n = self.expect_name();
                    self.expect(&TokenKind::Colon);
                    Some(n)
                } else {
                    None
                };
                let ty = self.parse_type();
                params.push((name, ty));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }

        self.expect_close(&TokenKind::RParen, open);

        if self.eat(&TokenKind::Arrow) {
            // Function type: `[generics] ( params ) -> ReturnType`.
            let return_type = self.parse_return_type();
            let fn_params: Vec<FunctionTypeParam> = params
                .into_iter()
                .map(|(name, ty)| {
                    let span = match &name {
                        Some(n) => n.span.to(ty.span),
                        None => ty.span,
                    };
                    FunctionTypeParam { name, ty, span }
                })
                .collect();
            let span = self.finish(start);
            return Type::new(
                TypeKind::Function(FunctionType {
                    generics,
                    params: fn_params,
                    vararg,
                    return_type,
                    span,
                }),
                span,
            );
        }

        // No `->`: this was a parenthesized type or a type pack.
        let span = self.finish(start);
        if !generics.is_empty() {
            // Generics are only valid on function types.
            self.error_at(
                "generic parameters require a function type (`-> ...`)",
                span,
            );
        }

        if params.len() == 1 && vararg.is_none() && params[0].0.is_none() {
            // A single unnamed element: a parenthesized type `( T )`.
            let inner = params.into_iter().next().unwrap().1;
            return Type::new(TypeKind::Paren(inner), span);
        }

        // Otherwise it is a type pack `( A, B, ... )`. Named elements are not
        // valid here.
        //
        // #5: a bare type pack is only a legal `Type` in a pack-allowed position
        // (a generic ARGUMENT or a `-> ReturnType`). The empty `()`,
        // multi-element `(A, B)` and variadic `(...T)` forms are illegal as an
        // ordinary annotation / alias body; report it but still build the pack
        // node for recovery.
        if !pack_allowed {
            self.error_at(
                "a type pack is not allowed here; use `(T)` for a single type, \
                 or `-> ...` to form a function type",
                span,
            );
        }
        let mut types = Vec::with_capacity(params.len());
        for (name, ty) in params {
            if let Some(n) = name {
                self.error_at("named elements are not allowed in a type pack", n.span);
            }
            types.push(ty);
        }
        Type::new(
            TypeKind::Pack(TypePack {
                types,
                tail: vararg,
                span,
            }),
            span,
        )
    }

    // =======================================================================
    // Generic-default packs
    // =======================================================================

    /// Parse a default value for a generic *type-pack* parameter
    /// (`T... = Default`). The default may be a parenthesized `( TypeList )`, a
    /// bare variadic `...T`, a generic pack `T...`, or a single type (wrapped in
    /// a one-element pack for uniformity).
    fn ty_default_pack(&mut self) -> TypePack {
        let start = self.cur_span();
        if self.at(&TokenKind::LParen) {
            // `( TypeList )`.
            let open = self.bump().span;
            let mut types = Vec::new();
            let mut tail: Option<Type> = None;
            if !self.at(&TokenKind::RParen) {
                loop {
                    let elem_start = self.cur_span();
                    if self.at(&TokenKind::Ellipsis) {
                        self.bump();
                        let inner = self.parse_type();
                        tail = Some(Type::new(
                            TypeKind::Variadic(inner),
                            self.finish(elem_start),
                        ));
                        break;
                    }
                    if matches!(self.peek_kind(), TokenKind::Name(_))
                        && matches!(self.nth_kind(1), TokenKind::Ellipsis)
                    {
                        let name = self.expect_name();
                        self.expect(&TokenKind::Ellipsis);
                        tail = Some(Type::new(
                            TypeKind::GenericPack(name),
                            self.finish(elem_start),
                        ));
                        break;
                    }
                    types.push(self.parse_type());
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect_close(&TokenKind::RParen, open);
            return TypePack {
                types,
                tail,
                span: self.finish(start),
            };
        }
        if self.at(&TokenKind::Ellipsis) {
            // `...T` — a variadic-only pack.
            self.bump();
            let inner = self.parse_type();
            let tail = Type::new(TypeKind::Variadic(inner), self.finish(start));
            return TypePack {
                types: Vec::new(),
                tail: Some(tail),
                span: self.finish(start),
            };
        }
        if matches!(self.peek_kind(), TokenKind::Name(_))
            && matches!(self.nth_kind(1), TokenKind::Ellipsis)
        {
            // `T...` — a generic-pack-only pack.
            let name = self.expect_name();
            self.expect(&TokenKind::Ellipsis);
            let tail = Type::new(TypeKind::GenericPack(name), self.finish(start));
            return TypePack {
                types: Vec::new(),
                tail: Some(tail),
                span: self.finish(start),
            };
        }
        // #3: a generic type-pack parameter default must be a TYPE PACK, not a
        // bare plain type. Only the `( ... )`, `...T` and `T...` forms above are
        // valid; reaching here means a bare type was written. Emit the
        // diagnostic but still build a one-element recovery pack so the rest of
        // the list keeps parsing.
        let ty = self.parse_type();
        self.error_at(
            "expected a type pack after `=` for a generic type pack parameter",
            ty.span,
        );
        TypePack {
            types: vec![ty],
            tail: None,
            span: self.finish(start),
        }
    }
}
