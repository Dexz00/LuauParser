//! Integration tests for the parser's ERROR RECOVERY behavior.
//!
//! These tests feed malformed Luau into [`luau_parser::parse`] and assert that:
//!  * parsing never panics (the function returns at all),
//!  * `has_errors()` is `true` and the diagnostics list is non-empty,
//!  * the diagnostics carry sensible (well-ordered, in-bounds) spans,
//!  * a *partial* AST is still produced, and error NODES
//!    ([`StatKind::Error`] / [`ExprKind::Error`] / [`TypeKind::Error`])
//!    appear where the grammar leaves the parser with nothing valid to build.
//!
//! Tests encode SPEC-CORRECT Luau behavior. A failure is a signal of a real
//! parser bug, not an invitation to weaken the assertion.

use luau_parser::ast::*;
use luau_parser::{parse, ParseResult, Severity};

// ===========================================================================
// Helpers
// ===========================================================================

/// Parse `src` and assert it produced at least one *error* diagnostic and a
/// non-empty diagnostics list. Returns the full result for further inspection.
fn parse_bad(src: &str) -> ParseResult {
    let result = parse(src);
    assert!(
        !result.diagnostics.is_empty(),
        "expected diagnostics for malformed input {src:?}, got none"
    );
    assert!(
        result.has_errors(),
        "expected has_errors() == true for malformed input {src:?}; diagnostics: {:?}",
        result.diagnostics
    );
    assert!(
        result.errors().next().is_some(),
        "expected at least one error-severity diagnostic for {src:?}"
    );
    result
}

/// Assert every diagnostic span is well-formed: start <= end, and the byte
/// offsets land inside (or exactly at the end of) the source. A zero-width span
/// at EOF is legal (recovery placeholders use it).
fn assert_spans_sane(result: &ParseResult, src: &str) {
    let len = src.len();
    for d in &result.diagnostics {
        assert!(
            d.span.start.offset <= d.span.end.offset,
            "diagnostic span start after end: {:?} for {src:?}",
            d
        );
        assert!(
            d.span.end.offset <= len,
            "diagnostic span end {} past source len {} for {src:?}: {:?}",
            d.span.end.offset,
            len,
            d
        );
        assert!(d.span.start.line >= 1, "1-based line expected: {:?}", d);
        assert!(d.span.start.column >= 1, "1-based column expected: {:?}", d);
    }
}

/// Recursively determine whether an expression subtree contains an
/// `ExprKind::Error` node.
fn expr_has_error(expr: &Expr) -> bool {
    match &*expr.kind {
        ExprKind::Error => true,
        ExprKind::Paren(inner) => expr_has_error(inner),
        ExprKind::Field(f) => expr_has_error(&f.object),
        ExprKind::Index(i) => expr_has_error(&i.object) || expr_has_error(&i.index),
        ExprKind::Call(c) => expr_has_error(&c.func) || call_args_has_error(&c.args),
        ExprKind::MethodCall(m) => expr_has_error(&m.object) || call_args_has_error(&m.args),
        ExprKind::Binary(b) => expr_has_error(&b.lhs) || expr_has_error(&b.rhs),
        ExprKind::Unary(u) => expr_has_error(&u.expr),
        ExprKind::TypeAssertion(t) => expr_has_error(&t.expr) || type_has_error(&t.ty),
        ExprKind::IfElse(ie) => {
            expr_has_error(&ie.cond)
                || expr_has_error(&ie.then_expr)
                || expr_has_error(&ie.else_expr)
                || ie
                    .else_ifs
                    .iter()
                    .any(|a| expr_has_error(&a.cond) || expr_has_error(&a.result))
        }
        ExprKind::Table(t) => t.fields.iter().any(|f| match &f.kind {
            TableFieldKind::Indexed { key, value } => expr_has_error(key) || expr_has_error(value),
            TableFieldKind::Named { value, .. } => expr_has_error(value),
            TableFieldKind::Positional(e) => expr_has_error(e),
        }),
        ExprKind::InterpString(s) => s.parts.iter().any(|p| match p {
            InterpPart::Expr(e) => expr_has_error(e),
            InterpPart::String(_) => false,
        }),
        _ => false,
    }
}

fn call_args_has_error(args: &CallArgs) -> bool {
    match args {
        CallArgs::Paren { args, .. } => args.iter().any(expr_has_error),
        CallArgs::Table(t) => t.fields.iter().any(|f| match &f.kind {
            TableFieldKind::Indexed { key, value } => expr_has_error(key) || expr_has_error(value),
            TableFieldKind::Named { value, .. } => expr_has_error(value),
            TableFieldKind::Positional(e) => expr_has_error(e),
        }),
        CallArgs::Str { .. } => false,
    }
}

/// Recursively determine whether a type subtree contains a `TypeKind::Error`.
fn type_has_error(ty: &Type) -> bool {
    match &*ty.kind {
        TypeKind::Error => true,
        TypeKind::Reference(r) => r.args.iter().any(type_has_error),
        TypeKind::Optional(t) | TypeKind::Paren(t) | TypeKind::Variadic(t) => type_has_error(t),
        TypeKind::Union(ts) | TypeKind::Intersection(ts) => ts.iter().any(type_has_error),
        TypeKind::Pack(p) => {
            p.types.iter().any(type_has_error) || p.tail.as_ref().is_some_and(type_has_error)
        }
        TypeKind::Function(f) => {
            f.params.iter().any(|p| type_has_error(&p.ty))
                || f.vararg.as_ref().is_some_and(type_has_error)
                || type_has_error(&f.return_type)
        }
        TypeKind::Table(t) => {
            t.props.iter().any(|p| type_has_error(&p.ty))
                || t.array.as_ref().is_some_and(type_has_error)
                || t.indexer
                    .as_ref()
                    .is_some_and(|i| type_has_error(&i.key) || type_has_error(&i.value))
        }
        _ => false,
    }
}

/// The first statement of the top-level block.
fn first_stmt(result: &ParseResult) -> &Stat {
    result
        .chunk
        .block
        .stmts
        .first()
        .expect("expected at least one top-level statement")
}

// ===========================================================================
// Unclosed parentheses
// ===========================================================================

#[test]
fn unclosed_paren_in_call() {
    // `print(1, 2` — the call's `(` is never closed.
    let src = "print(1, 2";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    // We still recover a single call statement.
    let stmt = first_stmt(&result);
    let call = match &stmt.kind {
        StatKind::Call(e) => e,
        other => panic!("expected a call statement, got {other:?}"),
    };
    let call_expr = match &*call.kind {
        ExprKind::Call(c) => c,
        other => panic!("expected ExprKind::Call, got {other:?}"),
    };
    // The two parsed arguments survived.
    match &call_expr.args {
        CallArgs::Paren { args, .. } => {
            assert_eq!(args.len(), 2, "both arguments should be recovered");
            assert!(matches!(&*args[0].kind, ExprKind::Number { value, .. } if *value == 1.0));
            assert!(matches!(&*args[1].kind, ExprKind::Number { value, .. } if *value == 2.0));
        }
        other => panic!("expected paren call args, got {other:?}"),
    }

    // A diagnostic should mention the missing `)`.
    assert!(
        result.diagnostics.iter().any(|d| d.message.contains(')')),
        "expected a diagnostic about the missing `)`; got {:?}",
        result.diagnostics
    );
}

#[test]
fn unclosed_paren_grouping() {
    // `local x = (1 + 2` — unterminated parenthesized expression.
    let src = "local x = (1 + 2";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let local = match &stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected local statement, got {other:?}"),
    };
    assert_eq!(
        local.values.len(),
        1,
        "the single initializer should be recovered"
    );
    // The recovered value is a parenthesized binary expression.
    let val = &local.values[0];
    let inner = match &*val.kind {
        ExprKind::Paren(inner) => inner,
        other => panic!("expected a Paren expr, got {other:?}"),
    };
    match &*inner.kind {
        ExprKind::Binary(b) => assert_eq!(b.op, BinOp::Add),
        other => panic!("expected `1 + 2` binary expr inside parens, got {other:?}"),
    }
}

// ===========================================================================
// Unterminated strings
// ===========================================================================

#[test]
fn unterminated_quoted_string() {
    // `local s = "hello` — the closing quote is missing.
    let src = "local s = \"hello";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unterminated") || d.message.contains("unfinished")),
        "expected an 'unterminated string' diagnostic; got {:?}",
        result.diagnostics
    );

    // The lexer still emits a (best-effort) string token, so the AST keeps a
    // local with the partially-read value.
    let stmt = first_stmt(&result);
    let local = match &stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected local statement, got {other:?}"),
    };
    assert_eq!(local.values.len(), 1);
    match &*local.values[0].kind {
        ExprKind::Str(sv) => assert_eq!(sv.value, "hello"),
        other => panic!("expected a string literal value, got {other:?}"),
    }
}

#[test]
fn unterminated_string_with_newline() {
    // A raw newline inside a quoted string ends it with an error.
    let src = "local s = \"abc\nlocal y = 1";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unfinished")
                || d.message.contains("unterminated")
                || d.message.contains("newline")),
        "expected an unfinished-string diagnostic; got {:?}",
        result.diagnostics
    );
    // Recovery should let the following statement parse on the next line.
    assert!(
        result.chunk.block.stmts.len() >= 2,
        "expected the parser to recover and parse the second line; stmts: {:?}",
        result.chunk.block.stmts
    );
}

#[test]
fn unterminated_long_string() {
    // `local s = [[ unclosed` — long bracket never closed.
    let src = "local s = [[ unclosed";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("long bracket") || d.message.contains("unterminated")),
        "expected an unterminated long-bracket diagnostic; got {:?}",
        result.diagnostics
    );
}

// ===========================================================================
// Missing `end`
// ===========================================================================

#[test]
fn missing_end_on_do_block() {
    // `do local x = 1` — the `do` block has no `end`.
    let src = "do local x = 1";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let body = match &stmt.kind {
        StatKind::Do(b) => b,
        other => panic!("expected a do statement, got {other:?}"),
    };
    // The inner statement is still recovered.
    assert_eq!(
        body.stmts.len(),
        1,
        "the inner `local x = 1` should survive"
    );
    assert!(matches!(body.stmts[0].kind, StatKind::Local(_)));

    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("end") || d.message.contains("`end`")),
        "expected a diagnostic about the missing `end`; got {:?}",
        result.diagnostics
    );
}

#[test]
fn missing_end_on_function() {
    // `local function f() return 1` — no `end`.
    let src = "local function f() return 1";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let lf = match &stmt.kind {
        StatKind::LocalFunction(lf) => lf,
        other => panic!("expected a local function statement, got {other:?}"),
    };
    assert_eq!(lf.name.text, "f");
    // The body's `return 1` is still recovered.
    assert_eq!(lf.body.body.stmts.len(), 1);
    match &lf.body.body.stmts[0].kind {
        StatKind::Return(r) => {
            assert_eq!(r.exprs.len(), 1);
            assert!(matches!(&*r.exprs[0].kind, ExprKind::Number { value, .. } if *value == 1.0));
        }
        other => panic!("expected a return inside the function, got {other:?}"),
    }
}

#[test]
fn missing_end_on_if() {
    // `if x then y = 1` — no `end`.
    let src = "if x then y = 1";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let if_stat = match &stmt.kind {
        StatKind::If(i) => i,
        other => panic!("expected an if statement, got {other:?}"),
    };
    assert!(matches!(&*if_stat.cond.kind, ExprKind::Name(n) if n.text == "x"));
    assert_eq!(
        if_stat.then_branch.stmts.len(),
        1,
        "the then-branch body should survive"
    );
    assert!(matches!(
        if_stat.then_branch.stmts[0].kind,
        StatKind::Assign(_)
    ));
}

// ===========================================================================
// Assignment to a non-lvalue (`1 = 2`)
// ===========================================================================

#[test]
fn assign_to_number_literal() {
    // `1 = 2` is not assignable: `1` is not a var.
    let src = "1 = 2";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    // Per the parser, this still becomes an Assign statement (recovery keeps
    // the shape) but emits "cannot assign to this expression".
    let stmt = first_stmt(&result);
    let assign = match &stmt.kind {
        StatKind::Assign(a) => a,
        other => panic!("expected an assign statement (recovered), got {other:?}"),
    };
    assert_eq!(assign.targets.len(), 1);
    assert_eq!(assign.values.len(), 1);
    assert!(matches!(&*assign.targets[0].kind, ExprKind::Number { value, .. } if *value == 1.0));
    assert!(matches!(&*assign.values[0].kind, ExprKind::Number { value, .. } if *value == 2.0));
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("cannot assign")),
        "expected a 'cannot assign' diagnostic; got {:?}",
        result.diagnostics
    );
    // The diagnostic should point at the offending target (offset 0).
    let diag = result
        .diagnostics
        .iter()
        .find(|d| d.message.contains("cannot assign"))
        .expect("cannot-assign diagnostic");
    assert_eq!(
        diag.span.start.offset, 0,
        "diagnostic should point at the `1` target"
    );
}

#[test]
fn assign_to_call_result() {
    // `f() = 3` — a call result is not assignable.
    let src = "f() = 3";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let assign = match &stmt.kind {
        StatKind::Assign(a) => a,
        other => panic!("expected an assign statement, got {other:?}"),
    };
    assert!(matches!(&*assign.targets[0].kind, ExprKind::Call(_)));
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("cannot assign")),
        "expected a 'cannot assign' diagnostic; got {:?}",
        result.diagnostics
    );
}

#[test]
fn compound_assign_to_non_lvalue() {
    // `2 += 1` — compound assignment to a non-lvalue.
    let src = "2 += 1";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let comp = match &stmt.kind {
        StatKind::CompoundAssign(c) => c,
        other => panic!("expected a compound-assign statement, got {other:?}"),
    };
    assert_eq!(comp.op, CompoundOp::Add);
    assert!(matches!(&*comp.target.kind, ExprKind::Number { value, .. } if *value == 2.0));
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("cannot assign")),
        "expected a 'cannot assign' diagnostic; got {:?}",
        result.diagnostics
    );
}

// ===========================================================================
// Unclosed table
// ===========================================================================

#[test]
fn unclosed_table_constructor() {
    // `local t = { a = 1, b = 2` — the `}` is missing.
    let src = "local t = { a = 1, b = 2";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let local = match &stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected local statement, got {other:?}"),
    };
    assert_eq!(local.values.len(), 1);
    let table = match &*local.values[0].kind {
        ExprKind::Table(t) => t,
        other => panic!("expected a table constructor, got {other:?}"),
    };
    // Both named fields should be recovered.
    assert_eq!(table.fields.len(), 2, "both fields should survive recovery");
    match &table.fields[0].kind {
        TableFieldKind::Named { name, value } => {
            assert_eq!(name.text, "a");
            assert!(matches!(&*value.kind, ExprKind::Number { value, .. } if *value == 1.0));
        }
        other => panic!("expected named field `a`, got {other:?}"),
    }
    assert!(
        result.diagnostics.iter().any(|d| d.message.contains('}')),
        "expected a diagnostic about the missing `}}`; got {:?}",
        result.diagnostics
    );
}

// ===========================================================================
// Stray `end`
// ===========================================================================

#[test]
fn stray_end_token() {
    // A bare `end` at the top level has no opener. The chunk-level recovery
    // reports "unexpected `end`".
    let src = "end";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    // No statements parsed before the stray `end`.
    assert!(
        result.chunk.block.stmts.is_empty(),
        "no statements should precede a leading stray `end`; got {:?}",
        result.chunk.block.stmts
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unexpected") && d.message.contains("end")),
        "expected an 'unexpected `end`' diagnostic; got {:?}",
        result.diagnostics
    );
}

#[test]
fn stray_end_after_statement() {
    // `local x = 1 end` — a valid statement followed by a stray `end`.
    let src = "local x = 1 end";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    // The good statement is still parsed.
    assert_eq!(result.chunk.block.stmts.len(), 1);
    assert!(matches!(
        result.chunk.block.stmts[0].kind,
        StatKind::Local(_)
    ));
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unexpected")),
        "expected an 'unexpected' diagnostic for the stray `end`; got {:?}",
        result.diagnostics
    );
}

// ===========================================================================
// Bad / empty type `<>`, incomplete generic `T<`
// ===========================================================================

#[test]
fn empty_angle_type_args() {
    // `local x: Foo<>` — empty generic argument list. Per the parser this is
    // tolerated as zero args (an empty `<>` is recoverable), so this should NOT
    // necessarily error; but `local x: <>` (a type that *starts* with `<`) is
    // not a function type and must error.
    //
    // Test the clearly-illegal form: a type position holding only `<`.
    let src = "local x: <number>";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let local = match &stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected local statement, got {other:?}"),
    };
    let binding = &local.bindings[0];
    let ty = binding
        .ty
        .as_ref()
        .expect("binding should have a type annotation");
    // A `<...>` with no `(` is generics on a non-function type: the parser
    // reports "generic parameters require a function type". An error type or a
    // diagnostic must appear.
    assert!(
        type_has_error(ty)
            || result
                .diagnostics
                .iter()
                .any(|d| d.message.contains("function type") || d.message.contains("type")),
        "expected a type error/diagnostic for `<...>` in type position; got ty {:?}, diags {:?}",
        ty,
        result.diagnostics
    );
}

#[test]
fn incomplete_generic_type() {
    // `local x: Array<` — generic args opened but never closed, and no
    // argument supplied.
    let src = "local x: Array<";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let local = match &stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected local statement, got {other:?}"),
    };
    let ty = local.bindings[0]
        .ty
        .as_ref()
        .expect("type annotation expected");
    // The reference name was still parsed.
    match &*ty.kind {
        TypeKind::Reference(r) => {
            assert_eq!(r.name.text, "Array");
            // The single argument is an error type (no valid type followed `<`).
            assert!(
                r.args.iter().any(type_has_error) || r.args.is_empty(),
                "expected an error/empty type arg after the dangling `<`; got {:?}",
                r.args
            );
        }
        // Acceptable fallback: the whole type collapsed to an error node.
        TypeKind::Error => {}
        other => panic!("expected a reference (or error) type, got {other:?}"),
    }
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains('>') || d.message.contains("type")),
        "expected a diagnostic about the unclosed generic; got {:?}",
        result.diagnostics
    );
}

#[test]
fn incomplete_generic_with_arg_unclosed() {
    // `local x: Map<number` — one arg parsed, the closing `>` missing.
    let src = "local x: Map<number";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let local = match &stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected local statement, got {other:?}"),
    };
    let ty = local.bindings[0]
        .ty
        .as_ref()
        .expect("type annotation expected");
    if let TypeKind::Reference(r) = &*ty.kind {
        assert_eq!(r.name.text, "Map");
        assert_eq!(
            r.args.len(),
            1,
            "the single `number` arg should be recovered"
        );
        assert!(
            matches!(&*r.args[0].kind, TypeKind::Reference(inner) if inner.name.text == "number")
        );
    } else {
        panic!("expected a reference type, got {:?}", ty.kind);
    }
    assert!(
        result.diagnostics.iter().any(|d| d.message.contains('>')),
        "expected a diagnostic about the missing `>`; got {:?}",
        result.diagnostics
    );
}

#[test]
fn missing_type_after_colon() {
    // `local x: = 5` — a type annotation introduced but no type given.
    let src = "local x: = 5";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let local = match &stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected local statement, got {other:?}"),
    };
    let ty = local.bindings[0]
        .ty
        .as_ref()
        .expect("type annotation slot expected");
    assert!(
        type_has_error(ty),
        "expected a TypeKind::Error for the missing type after `:`; got {:?}",
        ty
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("type")),
        "expected an 'expected a type' diagnostic; got {:?}",
        result.diagnostics
    );
}

// ===========================================================================
// Garbage / stray tokens
// ===========================================================================

#[test]
fn garbage_lone_tilde() {
    // A lone `~` is not a valid Luau operator; the lexer reports it.
    let src = "local x = ~5";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains('~') || d.message.contains("unexpected")),
        "expected a diagnostic about the stray `~`; got {:?}",
        result.diagnostics
    );
}

#[test]
fn garbage_unexpected_character() {
    // `$` is not a valid Luau character at all.
    let src = "local x = $";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unexpected character")
                || d.message.contains('$')
                || d.message.contains("expected an expression")),
        "expected a diagnostic about the stray `$`; got {:?}",
        result.diagnostics
    );
    // The initializer expression should have collapsed to an error node.
    let stmt = first_stmt(&result);
    if let StatKind::Local(l) = &stmt.kind {
        assert!(
            l.values.iter().any(expr_has_error) || l.values.is_empty(),
            "expected an error initializer for `$`; got {:?}",
            l.values
        );
    }
}

#[test]
fn garbage_operator_only() {
    // `local x = +` — an operator where an expression is expected.
    let src = "local x = +";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let local = match &stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected local statement, got {other:?}"),
    };
    // `+` is a binary operator with no left operand here: parsing the RHS of
    // `=` sees `+`, which is not a valid expression start, so an error expr
    // appears.
    assert!(
        local.values.iter().any(expr_has_error),
        "expected an error expression for the lone `+`; got {:?}",
        local.values
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("expected an expression")),
        "expected an 'expected an expression' diagnostic; got {:?}",
        result.diagnostics
    );
}

#[test]
fn binary_operator_missing_rhs() {
    // `local x = 1 +` — the binary operator has no right operand.
    let src = "local x = 1 +";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    let local = match &stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected local statement, got {other:?}"),
    };
    let val = &local.values[0];
    // Structure: Binary(Add, 1, <error>).
    match &*val.kind {
        ExprKind::Binary(b) => {
            assert_eq!(b.op, BinOp::Add);
            assert!(matches!(&*b.lhs.kind, ExprKind::Number { value, .. } if *value == 1.0));
            assert!(
                matches!(&*b.rhs.kind, ExprKind::Error),
                "expected an error RHS, got {:?}",
                b.rhs.kind
            );
        }
        other => panic!("expected a binary expr with an error RHS, got {other:?}"),
    }
}

// ===========================================================================
// Multiple independent errors / cascading recovery
// ===========================================================================

#[test]
fn multiple_errors_recovered_independently() {
    // Two independent mistakes on separate lines; both should be diagnosed and
    // the good middle statement should still parse cleanly.
    let src = "local a = (1\nlocal b = 2\nlocal c = {";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    // Three local statements recovered.
    assert!(
        result.chunk.block.stmts.len() >= 3,
        "expected three recovered locals; got {:?}",
        result.chunk.block.stmts
    );
    // The middle one is intact: `local b = 2`.
    let mid = &result.chunk.block.stmts[1];
    match &mid.kind {
        StatKind::Local(l) => {
            assert_eq!(l.bindings[0].name.text, "b");
            assert!(matches!(&*l.values[0].kind, ExprKind::Number { value, .. } if *value == 2.0));
        }
        other => panic!("expected the middle statement to be `local b = 2`, got {other:?}"),
    }
    // At least two distinct error diagnostics.
    let error_count = result.errors().count();
    assert!(
        error_count >= 2,
        "expected >= 2 errors, got {error_count}: {:?}",
        result.diagnostics
    );
}

#[test]
fn attributes_without_function() {
    // `@native local x = 1` — attributes must precede `function` or
    // `local function`, not a plain `local`.
    let src = "@native local x = 1";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);

    let stmt = first_stmt(&result);
    // The parser produces a StatKind::Error after the misused attribute.
    assert!(
        matches!(stmt.kind, StatKind::Error),
        "expected a StatKind::Error for attributes on a non-function, got {:?}",
        stmt.kind
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.message.contains("function")),
        "expected a diagnostic mentioning `function`; got {:?}",
        result.diagnostics
    );
}

// ===========================================================================
// Never panics on adversarial input
// ===========================================================================

#[test]
fn never_panics_on_assorted_garbage() {
    // Each of these is malformed in some way. The contract is only that
    // `parse` returns (does not panic) and yields diagnostics.
    let cases = [
        "",                     // empty (NOT an error — handled separately below)
        "(((((",                // unbalanced parens
        ")))))",                // stray closers
        "}}}}}",                // stray closing braces
        "::::",                 // run of `::`
        "....",                 // dots
        "local local local",    // keyword soup
        "function",             // bare keyword
        "if if if then then",   // nested broken ifs
        "1 2 3 4 5",            // bare literals
        "for in do end",        // broken for
        "= = =",                // bare equals
        "{[}]",                 // mismatched brackets in table
        "local x: <<<>>>",      // angle-bracket soup in type
        "`unterminated interp", // unterminated interp string
        "repeat until",         // repeat with no condition
        "\u{1F600}",            // an emoji (unexpected character)
    ];
    for src in cases {
        // Must not panic. We deliberately do not assert has_errors() here
        // because the empty string is valid; only assert that it returns.
        let result = parse(src);
        // Spans must still be sane regardless.
        let len = src.len();
        for d in &result.diagnostics {
            assert!(
                d.span.start.offset <= d.span.end.offset && d.span.end.offset <= len,
                "insane span for {src:?}: {:?}",
                d
            );
        }
    }
}

#[test]
fn empty_input_is_clean() {
    // The empty string is valid Luau: no statements, no errors. This anchors
    // the "garbage" suite by confirming the parser does not over-report.
    let result = parse("");
    assert!(
        !result.has_errors(),
        "empty input must not error: {:?}",
        result.diagnostics
    );
    assert!(result.chunk.block.stmts.is_empty());
}

#[test]
fn diagnostics_are_sorted_by_position() {
    // The crate documents diagnostics as "sorted by source position". Verify
    // that ordering holds for an input with several spread-out errors.
    let src = "local a = (1\nlocal b = \"unterminated\nlocal c = {";
    let result = parse_bad(src);
    assert_spans_sane(&result, src);
    let offsets: Vec<usize> = result
        .diagnostics
        .iter()
        .map(|d| d.span.start.offset)
        .collect();
    let mut sorted = offsets.clone();
    sorted.sort_unstable();
    assert_eq!(
        offsets, sorted,
        "diagnostics should be sorted by start offset"
    );
}

#[test]
fn all_error_diagnostics_have_error_severity() {
    // Sanity: errors() must only return Severity::Error diagnostics.
    let src = "if then end";
    let result = parse_bad(src);
    for d in result.errors() {
        assert_eq!(d.severity, Severity::Error);
    }
}
