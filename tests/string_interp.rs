//! Integration tests for backtick interpolated strings (`InterpString`).
//!
//! These assert on AST structure: the `parts` vector of an
//! `ExprKind::InterpString`, the alternation of `String`/`Expr` parts, the
//! decoded literal text inside the `String` parts, and the kinds of the embedded
//! `Expr` holes. Spec source: <https://luau.org/grammar> (interpolated strings)
//! and the documented lexer/parser behavior in this crate.

use luau_parser::ast::{
    BinOp, Chunk, Expr, ExprKind, InterpPart, InterpString, Stat, StatKind, TableFieldKind,
};
use luau_parser::parse;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Parse `src`, assert there were no error diagnostics, and return the chunk.
fn parse_ok(src: &str) -> Chunk {
    let result = parse(src);
    assert!(
        !result.has_errors(),
        "expected no parse errors for {src:?}, got: {:#?}",
        result.errors().collect::<Vec<_>>()
    );
    result.chunk
}

/// The single statement of a chunk that should contain exactly one statement.
fn only_stmt(chunk: &Chunk) -> &Stat {
    assert_eq!(
        chunk.block.stmts.len(),
        1,
        "expected exactly one statement, got {}",
        chunk.block.stmts.len()
    );
    &chunk.block.stmts[0]
}

/// Parse `local _ = <expr>` and return the RHS expression.
fn parse_local_expr(expr_src: &str) -> Expr {
    let src = format!("local _ = {expr_src}");
    let chunk = parse_ok(&src);
    let stmt = only_stmt(&chunk);
    let StatKind::Local(local) = &stmt.kind else {
        panic!("expected a local statement, got {:#?}", stmt.kind);
    };
    assert_eq!(local.values.len(), 1, "expected exactly one RHS value");
    local.values[0].clone()
}

/// Extract the `InterpString` payload from an expression, asserting its kind.
fn as_interp(expr: &Expr) -> &InterpString {
    match &*expr.kind {
        ExprKind::InterpString(i) => i,
        other => panic!("expected ExprKind::InterpString, got {other:#?}"),
    }
}

/// Convenience: parse `local _ = <expr>` and get the `InterpString`.
fn interp_of(expr_src: &str) -> InterpString {
    let expr = parse_local_expr(expr_src);
    as_interp(&expr).clone()
}

/// Assert a part is a `String` with exactly `expected` decoded text.
fn assert_str_part(part: &InterpPart, expected: &str) {
    match part {
        InterpPart::String(s) => assert_eq!(
            s, expected,
            "string part mismatch: got {s:?}, expected {expected:?}"
        ),
        InterpPart::Expr(e) => panic!("expected String part {expected:?}, got Expr {:#?}", e.kind),
    }
}

/// Assert a part is an `Expr` and return a reference to it.
fn expect_expr_part(part: &InterpPart) -> &Expr {
    match part {
        InterpPart::Expr(e) => e,
        InterpPart::String(s) => panic!("expected Expr part, got String {s:?}"),
    }
}

/// Get the name text of an `ExprKind::Name` expression.
fn name_text(expr: &Expr) -> &str {
    match &*expr.kind {
        ExprKind::Name(n) => &n.text,
        other => panic!("expected ExprKind::Name, got {other:#?}"),
    }
}

// ---------------------------------------------------------------------------
// Simple (no-hole) interpolated strings
// ---------------------------------------------------------------------------

#[test]
fn simple_no_holes_single_string_part() {
    let interp = interp_of("`hello`");
    // A backtick string with no `{}` is a single literal text fragment.
    assert_eq!(interp.parts.len(), 1, "no-hole string should have one part");
    assert_str_part(&interp.parts[0], "hello");
}

#[test]
fn simple_empty_backtick_string() {
    // An empty backtick string `` produces exactly one (empty) String part.
    let interp = interp_of("``");
    assert_eq!(interp.parts.len(), 1);
    assert_str_part(&interp.parts[0], "");
}

#[test]
fn simple_with_spaces_and_punctuation() {
    let interp = interp_of("`hello, world!`");
    assert_eq!(interp.parts.len(), 1);
    assert_str_part(&interp.parts[0], "hello, world!");
}

// ---------------------------------------------------------------------------
// One hole, surrounding literal text
// ---------------------------------------------------------------------------

#[test]
fn one_hole_with_surrounding_text() {
    // `a {x} b` -> [String("a "), Expr(x), String(" b")]
    let interp = interp_of("`a {x} b`");
    assert_eq!(interp.parts.len(), 3, "expected [String, Expr, String]");
    assert_str_part(&interp.parts[0], "a ");
    let hole = expect_expr_part(&interp.parts[1]);
    assert_eq!(name_text(hole), "x", "hole should reference variable `x`");
    assert_str_part(&interp.parts[2], " b");
}

#[test]
fn one_hole_at_start() {
    // `{x} tail` -> [String(""), Expr(x), String(" tail")]
    let interp = interp_of("`{x} tail`");
    assert_eq!(interp.parts.len(), 3);
    // The leading fragment before the first `{` is empty but still present.
    assert_str_part(&interp.parts[0], "");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "x");
    assert_str_part(&interp.parts[2], " tail");
}

#[test]
fn one_hole_at_end() {
    // `head {x}` -> [String("head "), Expr(x), String("")]
    let interp = interp_of("`head {x}`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "head ");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "x");
    // The trailing fragment after the last `}` is empty but still present.
    assert_str_part(&interp.parts[2], "");
}

#[test]
fn one_hole_whole_string() {
    // `{x}` -> [String(""), Expr(x), String("")]
    let interp = interp_of("`{x}`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "x");
    assert_str_part(&interp.parts[2], "");
}

#[test]
fn hole_containing_binary_expression() {
    // The hole is an arbitrary expression: `1 + 2`.
    let interp = interp_of("`sum={1 + 2}!`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "sum=");
    let hole = expect_expr_part(&interp.parts[1]);
    match &*hole.kind {
        ExprKind::Binary(b) => {
            assert_eq!(b.op, BinOp::Add, "hole operator should be `+`");
            assert!(matches!(&*b.lhs.kind, ExprKind::Number { value, .. } if *value == 1.0));
            assert!(matches!(&*b.rhs.kind, ExprKind::Number { value, .. } if *value == 2.0));
        }
        other => panic!("expected Binary hole, got {other:#?}"),
    }
    assert_str_part(&interp.parts[2], "!");
}

#[test]
fn hole_containing_call_expression() {
    // The hole can itself contain a call.
    let interp = interp_of("`val={f(1)}`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "val=");
    let hole = expect_expr_part(&interp.parts[1]);
    match &*hole.kind {
        ExprKind::Call(c) => {
            assert_eq!(name_text(&c.func), "f");
        }
        other => panic!("expected Call hole, got {other:#?}"),
    }
    assert_str_part(&interp.parts[2], "");
}

// ---------------------------------------------------------------------------
// Multiple holes
// ---------------------------------------------------------------------------

#[test]
fn two_adjacent_holes() {
    // `{a}{b}` -> [String(""), Expr(a), String(""), Expr(b), String("")]
    let interp = interp_of("`{a}{b}`");
    assert_eq!(
        interp.parts.len(),
        5,
        "two adjacent holes produce 5 parts (3 empty strings + 2 exprs)"
    );
    assert_str_part(&interp.parts[0], "");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "a");
    assert_str_part(&interp.parts[2], "");
    assert_eq!(name_text(expect_expr_part(&interp.parts[3])), "b");
    assert_str_part(&interp.parts[4], "");
}

#[test]
fn two_holes_with_text_between() {
    // `x={a} y={b}` -> [String("x="), Expr(a), String(" y="), Expr(b), String("")]
    let interp = interp_of("`x={a} y={b}`");
    assert_eq!(interp.parts.len(), 5);
    assert_str_part(&interp.parts[0], "x=");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "a");
    assert_str_part(&interp.parts[2], " y=");
    assert_eq!(name_text(expect_expr_part(&interp.parts[3])), "b");
    assert_str_part(&interp.parts[4], "");
}

#[test]
fn three_holes_alternation_structure() {
    // `{a}-{b}-{c}` -> String, Expr, String("-"), Expr, String("-"), Expr, String
    let interp = interp_of("`{a}-{b}-{c}`");
    assert_eq!(interp.parts.len(), 7);
    // Verify strict alternation: even indices are String parts, odd are Expr.
    for (i, part) in interp.parts.iter().enumerate() {
        if i % 2 == 0 {
            assert!(
                matches!(part, InterpPart::String(_)),
                "part {i} should be a String"
            );
        } else {
            assert!(
                matches!(part, InterpPart::Expr(_)),
                "part {i} should be an Expr"
            );
        }
    }
    assert_str_part(&interp.parts[0], "");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "a");
    assert_str_part(&interp.parts[2], "-");
    assert_eq!(name_text(expect_expr_part(&interp.parts[3])), "b");
    assert_str_part(&interp.parts[4], "-");
    assert_eq!(name_text(expect_expr_part(&interp.parts[5])), "c");
    assert_str_part(&interp.parts[6], "");
}

// ---------------------------------------------------------------------------
// Nested braces: a table constructor inside a hole (brace balancing)
// ---------------------------------------------------------------------------

#[test]
fn nested_table_inside_hole() {
    // `a{ {k=1} }b` — the outer `{ ... }` is the interpolation hole; inside it is
    // a table constructor `{k=1}`. The lexer's brace stack must balance these so
    // the hole is the table expression, NOT terminated by the inner `}`.
    let interp = interp_of("`a{ {k=1} }b`");
    assert_eq!(
        interp.parts.len(),
        3,
        "one hole -> [String, Expr, String]; got {:#?}",
        interp.parts
    );
    assert_str_part(&interp.parts[0], "a");
    let hole = expect_expr_part(&interp.parts[1]);
    match &*hole.kind {
        ExprKind::Table(t) => {
            assert_eq!(t.fields.len(), 1, "inner table should have one field");
            match &t.fields[0].kind {
                TableFieldKind::Named { name, value } => {
                    assert_eq!(name.text, "k");
                    assert!(
                        matches!(&*value.kind, ExprKind::Number { value, .. } if *value == 1.0),
                        "field value should be number 1"
                    );
                }
                other => panic!("expected Named field, got {other:#?}"),
            }
        }
        other => panic!("expected Table hole, got {other:#?}"),
    }
    assert_str_part(&interp.parts[2], "b");
}

#[test]
fn nested_table_with_string_field_inside_hole() {
    // A table with a quoted string field inside a hole. The quoted string's own
    // contents (with a `}`) must not be mistaken for the hole terminator.
    let interp = interp_of("`pre{ {name = \"a}b\"} }post`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "pre");
    let hole = expect_expr_part(&interp.parts[1]);
    match &*hole.kind {
        ExprKind::Table(t) => {
            assert_eq!(t.fields.len(), 1);
            match &t.fields[0].kind {
                TableFieldKind::Named { name, value } => {
                    assert_eq!(name.text, "name");
                    match &*value.kind {
                        ExprKind::Str(sv) => assert_eq!(sv.value, "a}b"),
                        other => panic!("expected Str field value, got {other:#?}"),
                    }
                }
                other => panic!("expected Named field, got {other:#?}"),
            }
        }
        other => panic!("expected Table hole, got {other:#?}"),
    }
    assert_str_part(&interp.parts[2], "post");
}

#[test]
fn nested_index_braces_inside_hole() {
    // `{ t[{1}] }` — a table-key index inside the hole exercises nested braces
    // that are NOT the hole boundary.
    let interp = interp_of("`{ t[{1}][1] }`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "");
    let hole = expect_expr_part(&interp.parts[1]);
    // Outermost is an index expression.
    assert!(
        matches!(&*hole.kind, ExprKind::Index(_)),
        "hole should be an Index expression, got {:#?}",
        hole.kind
    );
    assert_str_part(&interp.parts[2], "");
}

// ---------------------------------------------------------------------------
// Escapes inside interpolated strings
// ---------------------------------------------------------------------------

#[test]
fn escaped_brace_is_literal_brace() {
    // `\{` decodes to a literal `{` and does NOT open a hole.
    let interp = interp_of(r"`a \{ b`");
    assert_eq!(
        interp.parts.len(),
        1,
        "escaped brace must not create a hole; got {:#?}",
        interp.parts
    );
    assert_str_part(&interp.parts[0], "a { b");
}

#[test]
fn escaped_brace_then_real_hole() {
    // `\{` is literal, a later `{x}` is a real hole.
    let interp = interp_of(r"`lit\{ then {x}`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "lit{ then ");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "x");
    assert_str_part(&interp.parts[2], "");
}

#[test]
fn escaped_backtick_inside_interp() {
    // `\`` decodes to a literal backtick within the string.
    let interp = interp_of(r"`tick: \` end`");
    assert_eq!(interp.parts.len(), 1);
    assert_str_part(&interp.parts[0], "tick: ` end");
}

#[test]
fn common_escapes_inside_interp() {
    // \n \t \\ all decode normally inside a backtick string.
    let interp = interp_of(r"`line1\nline2\ttab\\bs`");
    assert_eq!(interp.parts.len(), 1);
    assert_str_part(&interp.parts[0], "line1\nline2\ttab\\bs");
}

#[test]
fn unicode_escape_inside_interp() {
    // `\u{41}` decodes to 'A'.
    let interp = interp_of(r"`u=\u{41}`");
    assert_eq!(interp.parts.len(), 1);
    assert_str_part(&interp.parts[0], "u=A");
}

#[test]
fn escapes_in_fragments_around_hole() {
    // Escapes decode independently in the begin and end fragments around a hole.
    let interp = interp_of(r"`\t{x}\n`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "\t");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "x");
    assert_str_part(&interp.parts[2], "\n");
}

// ---------------------------------------------------------------------------
// Interpolated string as a call argument
// ---------------------------------------------------------------------------

#[test]
fn interp_as_call_argument_simple() {
    // `print`x={v}`` — a backtick string in call-argument position.
    let chunk = parse_ok("print`x={v}`");
    let stmt = only_stmt(&chunk);
    let StatKind::Call(call_expr) = &stmt.kind else {
        panic!("expected a call statement, got {:#?}", stmt.kind);
    };
    let ExprKind::Call(call) = &*call_expr.kind else {
        panic!("expected ExprKind::Call, got {:#?}", call_expr.kind);
    };
    assert_eq!(name_text(&call.func), "print");

    // The backtick string is wrapped as a single parenthesized argument.
    use luau_parser::ast::CallArgs;
    let CallArgs::Paren { args, .. } = &call.args else {
        panic!(
            "expected Paren call args wrapping the interp string, got {:#?}",
            call.args
        );
    };
    assert_eq!(args.len(), 1, "exactly one argument");
    let interp = as_interp(&args[0]);
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "x=");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "v");
    assert_str_part(&interp.parts[2], "");
}

#[test]
fn interp_as_call_argument_no_holes() {
    // `print`hello`` — no-hole backtick string as a call argument.
    let chunk = parse_ok("print`hello`");
    let stmt = only_stmt(&chunk);
    let StatKind::Call(call_expr) = &stmt.kind else {
        panic!("expected a call statement, got {:#?}", stmt.kind);
    };
    let ExprKind::Call(call) = &*call_expr.kind else {
        panic!("expected ExprKind::Call, got {:#?}", call_expr.kind);
    };
    assert_eq!(name_text(&call.func), "print");
    use luau_parser::ast::CallArgs;
    let CallArgs::Paren { args, .. } = &call.args else {
        panic!("expected Paren call args, got {:#?}", call.args);
    };
    assert_eq!(args.len(), 1);
    let interp = as_interp(&args[0]);
    assert_eq!(interp.parts.len(), 1);
    assert_str_part(&interp.parts[0], "hello");
}

#[test]
fn interp_as_method_call_argument() {
    // `obj:fmt`v={x}`` — interpolated string as a method-call argument.
    let chunk = parse_ok("obj:fmt`v={x}`");
    let stmt = only_stmt(&chunk);
    let StatKind::Call(call_expr) = &stmt.kind else {
        panic!("expected a call statement, got {:#?}", stmt.kind);
    };
    let ExprKind::MethodCall(mc) = &*call_expr.kind else {
        panic!("expected ExprKind::MethodCall, got {:#?}", call_expr.kind);
    };
    assert_eq!(name_text(&mc.object), "obj");
    assert_eq!(mc.method.text, "fmt");
    use luau_parser::ast::CallArgs;
    let CallArgs::Paren { args, .. } = &mc.args else {
        panic!("expected Paren call args, got {:#?}", mc.args);
    };
    assert_eq!(args.len(), 1);
    let interp = as_interp(&args[0]);
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "v=");
    assert_eq!(name_text(expect_expr_part(&interp.parts[1])), "x");
    assert_str_part(&interp.parts[2], "");
}

// ---------------------------------------------------------------------------
// Holes containing other interpolated strings / strings (deeper nesting)
// ---------------------------------------------------------------------------

#[test]
fn hole_containing_nested_interp_string() {
    // An interpolated string can appear inside a hole of another one.
    // `outer {`inner {y}`}` : the hole is itself an InterpString.
    let interp = interp_of("`outer {`inner {y}`}`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "outer ");
    let hole = expect_expr_part(&interp.parts[1]);
    let inner = as_interp(hole);
    assert_eq!(inner.parts.len(), 3);
    assert_str_part(&inner.parts[0], "inner ");
    assert_eq!(name_text(expect_expr_part(&inner.parts[1])), "y");
    assert_str_part(&inner.parts[2], "");
    assert_str_part(&interp.parts[2], "");
}

#[test]
fn hole_containing_quoted_string_with_braces() {
    // A quoted string inside a hole whose contents contain braces must not
    // confuse the hole brace-balancing.
    let interp = interp_of("`{ \"a{b}c\" }`");
    assert_eq!(interp.parts.len(), 3);
    assert_str_part(&interp.parts[0], "");
    let hole = expect_expr_part(&interp.parts[1]);
    match &*hole.kind {
        ExprKind::Str(sv) => assert_eq!(sv.value, "a{b}c"),
        other => panic!("expected Str hole, got {other:#?}"),
    }
    assert_str_part(&interp.parts[2], "");
}

// ---------------------------------------------------------------------------
// Span sanity
// ---------------------------------------------------------------------------

#[test]
fn interp_span_covers_backticks() {
    // The InterpString span should cover the whole literal including backticks.
    let expr = parse_local_expr("`a {x} b`");
    let interp = as_interp(&expr);
    // `local _ = ` is 10 bytes; the backtick string is `a {x} b` -> 9 bytes.
    let src_full = "local _ = `a {x} b`";
    let start = src_full.find('`').expect("opening backtick present");
    assert_eq!(
        interp.span.start.offset, start,
        "span should start at the opening backtick"
    );
    assert_eq!(
        interp.span.end.offset,
        src_full.len(),
        "span should end at the closing backtick"
    );
    // Line/column are 1-based and on a single line.
    assert_eq!(interp.span.start.line, 1);
    assert_eq!(interp.span.end.line, 1);
}
