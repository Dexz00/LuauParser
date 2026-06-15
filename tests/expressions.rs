//! Integration tests for Luau EXPRESSION parsing.
//!
//! Focus: literals, operator precedence & associativity, table constructors,
//! call/method-call/suffix chains, parenthesized expressions, type assertions,
//! and the if/else expression. Tests assert on AST STRUCTURE, not merely that
//! parsing succeeded.

use luau_parser::ast::*;
use luau_parser::{parse, Chunk};

// ===========================================================================
// Helpers
// ===========================================================================

/// Parse `src`, assert there are NO error diagnostics, and return the chunk.
fn parse_ok(src: &str) -> Chunk {
    let result = parse(src);
    assert!(
        !result.has_errors(),
        "expected no errors parsing {src:?}, got: {:?}",
        result.errors().collect::<Vec<_>>()
    );
    result.chunk
}

/// Return the single statement of a chunk (asserts there is exactly one).
fn only_stmt(chunk: &Chunk) -> &Stat {
    assert_eq!(
        chunk.block.stmts.len(),
        1,
        "expected exactly one statement, got {}",
        chunk.block.stmts.len()
    );
    &chunk.block.stmts[0]
}

/// Parse `src` (which must be a single `return <expr>` or `local x = <expr>`)
/// shape via a wrapper, returning the expression. We use `return <expr>`.
fn parse_expr(src: &str) -> Expr {
    let wrapped = format!("return {src}");
    let chunk = parse_ok(&wrapped);
    let stmt = only_stmt(&chunk);
    match &stmt.kind {
        StatKind::Return(r) => {
            assert_eq!(r.exprs.len(), 1, "expected one returned expr for {src:?}");
            r.exprs[0].clone()
        }
        other => panic!("expected return statement, got {other:?}"),
    }
}

/// Parse `src` as a bare statement-expression (a call), returning the call expr.
fn parse_call_stmt(src: &str) -> Expr {
    let chunk = parse_ok(src);
    let stmt = only_stmt(&chunk);
    match &stmt.kind {
        StatKind::Call(e) => e.clone(),
        other => panic!("expected call statement for {src:?}, got {other:?}"),
    }
}

fn as_binary(e: &Expr) -> &BinaryExpr {
    match &*e.kind {
        ExprKind::Binary(b) => b,
        other => panic!("expected Binary, got {other:?}"),
    }
}

fn as_unary(e: &Expr) -> &UnaryExpr {
    match &*e.kind {
        ExprKind::Unary(u) => u,
        other => panic!("expected Unary, got {other:?}"),
    }
}

fn number_value(e: &Expr) -> f64 {
    match &*e.kind {
        ExprKind::Number { value, .. } => *value,
        other => panic!("expected Number, got {other:?}"),
    }
}

fn name_text(e: &Expr) -> &str {
    match &*e.kind {
        ExprKind::Name(n) => n.text.as_str(),
        other => panic!("expected Name, got {other:?}"),
    }
}

// ===========================================================================
// Literals
// ===========================================================================

#[test]
fn literal_nil_true_false() {
    assert!(matches!(&*parse_expr("nil").kind, ExprKind::Nil));
    assert!(matches!(&*parse_expr("true").kind, ExprKind::True));
    assert!(matches!(&*parse_expr("false").kind, ExprKind::False));
}

#[test]
fn literal_vararg() {
    assert!(matches!(&*parse_expr("...").kind, ExprKind::Vararg));
}

#[test]
fn literal_integer_number() {
    let e = parse_expr("42");
    match &*e.kind {
        ExprKind::Number { raw, value } => {
            assert_eq!(raw, "42");
            assert_eq!(*value, 42.0);
        }
        other => panic!("expected Number, got {other:?}"),
    }
}

#[test]
fn literal_float_number() {
    let e = parse_expr("3.5");
    assert_eq!(number_value(&e), 3.5);
}

#[test]
fn literal_hex_number() {
    let e = parse_expr("0xFF");
    match &*e.kind {
        ExprKind::Number { raw, value } => {
            assert_eq!(raw, "0xFF");
            assert_eq!(*value, 255.0);
        }
        other => panic!("expected Number, got {other:?}"),
    }
}

#[test]
fn literal_binary_number() {
    let e = parse_expr("0b1010");
    assert_eq!(number_value(&e), 10.0);
}

#[test]
fn literal_number_with_underscores() {
    let e = parse_expr("1_000_000");
    assert_eq!(number_value(&e), 1_000_000.0);
}

#[test]
fn literal_number_exponent() {
    let e = parse_expr("1.5e3");
    assert_eq!(number_value(&e), 1500.0);
}

#[test]
fn literal_double_string_decoded() {
    let e = parse_expr(r#""hello\nworld""#);
    match &*e.kind {
        ExprKind::Str(s) => {
            assert_eq!(s.value, "hello\nworld");
            assert_eq!(s.style, luau_parser::StringStyle::Double);
        }
        other => panic!("expected Str, got {other:?}"),
    }
}

#[test]
fn literal_single_string_decoded() {
    let e = parse_expr(r#"'a\tb'"#);
    match &*e.kind {
        ExprKind::Str(s) => {
            assert_eq!(s.value, "a\tb");
            assert_eq!(s.style, luau_parser::StringStyle::Single);
        }
        other => panic!("expected Str, got {other:?}"),
    }
}

#[test]
fn literal_long_string_no_escape_processing() {
    // Long strings do not process escapes; backslash-n is literal.
    let e = parse_expr(r"[[a\nb]]");
    match &*e.kind {
        ExprKind::Str(s) => {
            assert_eq!(s.value, r"a\nb");
            assert_eq!(s.style, luau_parser::StringStyle::Long(0));
        }
        other => panic!("expected Str, got {other:?}"),
    }
}

#[test]
fn literal_long_string_with_level() {
    let e = parse_expr("[==[x]==]");
    match &*e.kind {
        ExprKind::Str(s) => {
            assert_eq!(s.value, "x");
            assert_eq!(s.style, luau_parser::StringStyle::Long(2));
        }
        other => panic!("expected Str, got {other:?}"),
    }
}

#[test]
fn literal_string_hex_escape() {
    let e = parse_expr(r#""\x41""#);
    match &*e.kind {
        ExprKind::Str(s) => assert_eq!(s.value, "A"),
        other => panic!("expected Str, got {other:?}"),
    }
}

// ===========================================================================
// Operator precedence
// ===========================================================================

#[test]
fn precedence_add_then_mul() {
    // 1 + 2 * 3  ->  Add(1, Mul(2, 3))
    let e = parse_expr("1 + 2 * 3");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Add);
    assert_eq!(number_value(&top.lhs), 1.0);

    let rhs = as_binary(&top.rhs);
    assert_eq!(rhs.op, BinOp::Mul);
    assert_eq!(number_value(&rhs.lhs), 2.0);
    assert_eq!(number_value(&rhs.rhs), 3.0);
}

#[test]
fn precedence_mul_then_add() {
    // 2 * 3 + 1  ->  Add(Mul(2, 3), 1)
    let e = parse_expr("2 * 3 + 1");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Add);
    assert_eq!(number_value(&top.rhs), 1.0);

    let lhs = as_binary(&top.lhs);
    assert_eq!(lhs.op, BinOp::Mul);
}

#[test]
fn precedence_unary_neg_binds_looser_than_pow() {
    // -2^2  ->  Neg(Pow(2, 2))   (i.e. -(2^2) = -4, not (-2)^2 = 4)
    let e = parse_expr("-2^2");
    let u = as_unary(&e);
    assert_eq!(u.op, UnOp::Neg);

    let pow = as_binary(&u.expr);
    assert_eq!(pow.op, BinOp::Pow);
    assert_eq!(number_value(&pow.lhs), 2.0);
    assert_eq!(number_value(&pow.rhs), 2.0);
}

#[test]
fn precedence_pow_binds_tighter_than_mul() {
    // 2 * 3 ^ 2  ->  Mul(2, Pow(3, 2))
    let e = parse_expr("2 * 3 ^ 2");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Mul);
    let rhs = as_binary(&top.rhs);
    assert_eq!(rhs.op, BinOp::Pow);
}

#[test]
fn precedence_not_binds_tighter_than_eq() {
    // not a == b  ->  Eq(Not(a), b)   (unary binds tighter than comparison)
    let e = parse_expr("not a == b");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Eq);

    let lhs = as_unary(&top.lhs);
    assert_eq!(lhs.op, UnOp::Not);
    assert_eq!(name_text(&lhs.expr), "a");
    assert_eq!(name_text(&top.rhs), "b");
}

#[test]
fn precedence_and_binds_tighter_than_or() {
    // a or b and c  ->  Or(a, And(b, c))
    let e = parse_expr("a or b and c");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Or);
    assert_eq!(name_text(&top.lhs), "a");
    let rhs = as_binary(&top.rhs);
    assert_eq!(rhs.op, BinOp::And);
}

#[test]
fn precedence_comparison_tighter_than_and() {
    // a < b and c < d  ->  And(Lt(a, b), Lt(c, d))
    let e = parse_expr("a < b and c < d");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::And);
    assert_eq!(as_binary(&top.lhs).op, BinOp::Lt);
    assert_eq!(as_binary(&top.rhs).op, BinOp::Lt);
}

#[test]
fn precedence_concat_tighter_than_comparison() {
    // a .. b == c .. d  ->  Eq(Concat(a, b), Concat(c, d))
    let e = parse_expr("a .. b == c .. d");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Eq);
    assert_eq!(as_binary(&top.lhs).op, BinOp::Concat);
    assert_eq!(as_binary(&top.rhs).op, BinOp::Concat);
}

#[test]
fn precedence_add_tighter_than_concat() {
    // a .. b + c  ->  Concat(a, Add(b, c))
    let e = parse_expr("a .. b + c");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Concat);
    assert_eq!(name_text(&top.lhs), "a");
    let rhs = as_binary(&top.rhs);
    assert_eq!(rhs.op, BinOp::Add);
}

// ===========================================================================
// Associativity
// ===========================================================================

#[test]
fn assoc_pow_right() {
    // 2 ^ 2 ^ 3  ->  Pow(2, Pow(2, 3))  (right associative)
    let e = parse_expr("2 ^ 2 ^ 3");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Pow);
    assert_eq!(number_value(&top.lhs), 2.0);
    let rhs = as_binary(&top.rhs);
    assert_eq!(rhs.op, BinOp::Pow);
    assert_eq!(number_value(&rhs.lhs), 2.0);
    assert_eq!(number_value(&rhs.rhs), 3.0);
}

#[test]
fn assoc_concat_right() {
    // a .. b .. c  ->  Concat(a, Concat(b, c))  (right associative)
    let e = parse_expr("a .. b .. c");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Concat);
    assert_eq!(name_text(&top.lhs), "a");
    let rhs = as_binary(&top.rhs);
    assert_eq!(rhs.op, BinOp::Concat);
    assert_eq!(name_text(&rhs.lhs), "b");
    assert_eq!(name_text(&rhs.rhs), "c");
}

#[test]
fn assoc_add_left() {
    // a + b + c  ->  Add(Add(a, b), c)  (left associative)
    let e = parse_expr("a + b + c");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Add);
    assert_eq!(name_text(&top.rhs), "c");
    let lhs = as_binary(&top.lhs);
    assert_eq!(lhs.op, BinOp::Add);
    assert_eq!(name_text(&lhs.lhs), "a");
    assert_eq!(name_text(&lhs.rhs), "b");
}

#[test]
fn assoc_sub_left() {
    // a - b - c  ->  Sub(Sub(a, b), c)  (left associative)
    let e = parse_expr("a - b - c");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Sub);
    assert_eq!(name_text(&top.rhs), "c");
    let lhs = as_binary(&top.lhs);
    assert_eq!(lhs.op, BinOp::Sub);
}

#[test]
fn assoc_div_left() {
    // a / b / c  ->  Div(Div(a, b), c)
    let e = parse_expr("a / b / c");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Div);
    assert_eq!(as_binary(&top.lhs).op, BinOp::Div);
    assert_eq!(name_text(&top.rhs), "c");
}

// ===========================================================================
// Unary operators
// ===========================================================================

#[test]
fn unary_len() {
    let e = parse_expr("#t");
    let u = as_unary(&e);
    assert_eq!(u.op, UnOp::Len);
    assert_eq!(name_text(&u.expr), "t");
}

#[test]
fn unary_double_not() {
    // not not a  ->  Not(Not(a))
    let e = parse_expr("not not a");
    let outer = as_unary(&e);
    assert_eq!(outer.op, UnOp::Not);
    let inner = as_unary(&outer.expr);
    assert_eq!(inner.op, UnOp::Not);
    assert_eq!(name_text(&inner.expr), "a");
}

#[test]
fn unary_neg_then_mul() {
    // -a * b  ->  Mul(Neg(a), b)  (unary binds tighter than *)
    let e = parse_expr("-a * b");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Mul);
    let lhs = as_unary(&top.lhs);
    assert_eq!(lhs.op, UnOp::Neg);
    assert_eq!(name_text(&top.rhs), "b");
}

// ===========================================================================
// Parenthesized expressions
// ===========================================================================

#[test]
fn paren_changes_grouping() {
    // (1 + 2) * 3  ->  Mul(Paren(Add(1, 2)), 3)
    let e = parse_expr("(1 + 2) * 3");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Mul);
    assert_eq!(number_value(&top.rhs), 3.0);
    match &*top.lhs.kind {
        ExprKind::Paren(inner) => {
            let add = as_binary(inner);
            assert_eq!(add.op, BinOp::Add);
        }
        other => panic!("expected Paren, got {other:?}"),
    }
}

#[test]
fn paren_simple() {
    let e = parse_expr("(x)");
    match &*e.kind {
        ExprKind::Paren(inner) => assert_eq!(name_text(inner), "x"),
        other => panic!("expected Paren, got {other:?}"),
    }
}

// ===========================================================================
// Table constructors
// ===========================================================================

#[test]
fn table_empty() {
    let e = parse_expr("{}");
    match &*e.kind {
        ExprKind::Table(t) => assert_eq!(t.fields.len(), 0),
        other => panic!("expected Table, got {other:?}"),
    }
}

#[test]
fn table_positional() {
    let e = parse_expr("{1, 2, 3}");
    match &*e.kind {
        ExprKind::Table(t) => {
            assert_eq!(t.fields.len(), 3);
            for (i, f) in t.fields.iter().enumerate() {
                match &f.kind {
                    TableFieldKind::Positional(v) => {
                        assert_eq!(number_value(v), (i + 1) as f64);
                    }
                    other => panic!("expected Positional, got {other:?}"),
                }
            }
        }
        other => panic!("expected Table, got {other:?}"),
    }
}

#[test]
fn table_named_fields() {
    let e = parse_expr("{x = 1, y = 2}");
    match &*e.kind {
        ExprKind::Table(t) => {
            assert_eq!(t.fields.len(), 2);
            match &t.fields[0].kind {
                TableFieldKind::Named { name, value } => {
                    assert_eq!(name.text, "x");
                    assert_eq!(number_value(value), 1.0);
                }
                other => panic!("expected Named, got {other:?}"),
            }
            match &t.fields[1].kind {
                TableFieldKind::Named { name, value } => {
                    assert_eq!(name.text, "y");
                    assert_eq!(number_value(value), 2.0);
                }
                other => panic!("expected Named, got {other:?}"),
            }
        }
        other => panic!("expected Table, got {other:?}"),
    }
}

#[test]
fn table_indexed_fields() {
    let e = parse_expr(r#"{["a"] = 1, [2] = 3}"#);
    match &*e.kind {
        ExprKind::Table(t) => {
            assert_eq!(t.fields.len(), 2);
            match &t.fields[0].kind {
                TableFieldKind::Indexed { key, value } => {
                    match &*key.kind {
                        ExprKind::Str(s) => assert_eq!(s.value, "a"),
                        other => panic!("expected Str key, got {other:?}"),
                    }
                    assert_eq!(number_value(value), 1.0);
                }
                other => panic!("expected Indexed, got {other:?}"),
            }
            match &t.fields[1].kind {
                TableFieldKind::Indexed { key, value } => {
                    assert_eq!(number_value(key), 2.0);
                    assert_eq!(number_value(value), 3.0);
                }
                other => panic!("expected Indexed, got {other:?}"),
            }
        }
        other => panic!("expected Table, got {other:?}"),
    }
}

#[test]
fn table_mixed_fields() {
    // positional, named, indexed all in one
    let e = parse_expr(r#"{1, x = 2, ["k"] = 3, 4}"#);
    match &*e.kind {
        ExprKind::Table(t) => {
            assert_eq!(t.fields.len(), 4);
            assert!(matches!(t.fields[0].kind, TableFieldKind::Positional(_)));
            assert!(matches!(t.fields[1].kind, TableFieldKind::Named { .. }));
            assert!(matches!(t.fields[2].kind, TableFieldKind::Indexed { .. }));
            assert!(matches!(t.fields[3].kind, TableFieldKind::Positional(_)));
        }
        other => panic!("expected Table, got {other:?}"),
    }
}

#[test]
fn table_trailing_comma() {
    let e = parse_expr("{1, 2,}");
    match &*e.kind {
        ExprKind::Table(t) => assert_eq!(t.fields.len(), 2),
        other => panic!("expected Table, got {other:?}"),
    }
}

#[test]
fn table_semicolon_separator() {
    // Luau allows `;` as a field separator, including a trailing one.
    let e = parse_expr("{1; 2; 3;}");
    match &*e.kind {
        ExprKind::Table(t) => assert_eq!(t.fields.len(), 3),
        other => panic!("expected Table, got {other:?}"),
    }
}

#[test]
fn table_mixed_separators() {
    // Mixing `,` and `;` separators is legal.
    let e = parse_expr("{1, 2; 3}");
    match &*e.kind {
        ExprKind::Table(t) => assert_eq!(t.fields.len(), 3),
        other => panic!("expected Table, got {other:?}"),
    }
}

// ===========================================================================
// Call argument forms
// ===========================================================================

#[test]
fn call_paren_args() {
    // f(a, b)
    let e = parse_call_stmt("f(a, b)");
    match &*e.kind {
        ExprKind::Call(c) => {
            assert_eq!(name_text(&c.func), "f");
            match &c.args {
                CallArgs::Paren { args, .. } => {
                    assert_eq!(args.len(), 2);
                    assert_eq!(name_text(&args[0]), "a");
                    assert_eq!(name_text(&args[1]), "b");
                }
                other => panic!("expected Paren args, got {other:?}"),
            }
        }
        other => panic!("expected Call, got {other:?}"),
    }
}

#[test]
fn call_no_args() {
    let e = parse_call_stmt("f()");
    match &*e.kind {
        ExprKind::Call(c) => match &c.args {
            CallArgs::Paren { args, .. } => assert_eq!(args.len(), 0),
            other => panic!("expected Paren args, got {other:?}"),
        },
        other => panic!("expected Call, got {other:?}"),
    }
}

#[test]
fn call_table_arg() {
    // f{ ... }  is sugar for f({ ... })
    let e = parse_call_stmt("f{1, 2}");
    match &*e.kind {
        ExprKind::Call(c) => {
            assert_eq!(name_text(&c.func), "f");
            match &c.args {
                CallArgs::Table(t) => assert_eq!(t.fields.len(), 2),
                other => panic!("expected Table args, got {other:?}"),
            }
        }
        other => panic!("expected Call, got {other:?}"),
    }
}

#[test]
fn call_string_arg() {
    // f"hello"  is sugar for f("hello")
    let e = parse_call_stmt(r#"f"hello""#);
    match &*e.kind {
        ExprKind::Call(c) => {
            assert_eq!(name_text(&c.func), "f");
            match &c.args {
                CallArgs::Str { value, .. } => assert_eq!(value.value, "hello"),
                other => panic!("expected Str args, got {other:?}"),
            }
        }
        other => panic!("expected Call, got {other:?}"),
    }
}

#[test]
fn call_long_string_arg() {
    let e = parse_call_stmt("f[[raw]]");
    match &*e.kind {
        ExprKind::Call(c) => match &c.args {
            CallArgs::Str { value, .. } => {
                assert_eq!(value.value, "raw");
                assert_eq!(value.style, luau_parser::StringStyle::Long(0));
            }
            other => panic!("expected Str args, got {other:?}"),
        },
        other => panic!("expected Call, got {other:?}"),
    }
}

// ===========================================================================
// Method calls
// ===========================================================================

#[test]
fn method_call_simple() {
    // o:m()
    let e = parse_call_stmt("o:m()");
    match &*e.kind {
        ExprKind::MethodCall(m) => {
            assert_eq!(name_text(&m.object), "o");
            assert_eq!(m.method.text, "m");
            match &m.args {
                CallArgs::Paren { args, .. } => assert_eq!(args.len(), 0),
                other => panic!("expected Paren args, got {other:?}"),
            }
        }
        other => panic!("expected MethodCall, got {other:?}"),
    }
}

#[test]
fn method_call_with_args() {
    // o:m(1, 2)
    let e = parse_call_stmt("o:m(1, 2)");
    match &*e.kind {
        ExprKind::MethodCall(m) => {
            assert_eq!(m.method.text, "m");
            match &m.args {
                CallArgs::Paren { args, .. } => {
                    assert_eq!(args.len(), 2);
                    assert_eq!(number_value(&args[0]), 1.0);
                    assert_eq!(number_value(&args[1]), 2.0);
                }
                other => panic!("expected Paren args, got {other:?}"),
            }
        }
        other => panic!("expected MethodCall, got {other:?}"),
    }
}

#[test]
fn method_call_string_arg() {
    // o:m"s"
    let e = parse_call_stmt(r#"o:m"s""#);
    match &*e.kind {
        ExprKind::MethodCall(m) => {
            assert_eq!(m.method.text, "m");
            match &m.args {
                CallArgs::Str { value, .. } => assert_eq!(value.value, "s"),
                other => panic!("expected Str args, got {other:?}"),
            }
        }
        other => panic!("expected MethodCall, got {other:?}"),
    }
}

// ===========================================================================
// Suffix chains
// ===========================================================================

#[test]
fn suffix_field_access() {
    // a.b  ->  Field { object: Name(a), name: b }
    let e = parse_expr("a.b");
    match &*e.kind {
        ExprKind::Field(f) => {
            assert_eq!(name_text(&f.object), "a");
            assert_eq!(f.name.text, "b");
        }
        other => panic!("expected Field, got {other:?}"),
    }
}

#[test]
fn suffix_index_access() {
    // a[b]  ->  Index { object: Name(a), index: Name(b) }
    let e = parse_expr("a[b]");
    match &*e.kind {
        ExprKind::Index(ix) => {
            assert_eq!(name_text(&ix.object), "a");
            assert_eq!(name_text(&ix.index), "b");
        }
        other => panic!("expected Index, got {other:?}"),
    }
}

#[test]
fn suffix_dotted_chain_left_assoc() {
    // a.b.c  ->  Field(Field(a, b), c)
    let e = parse_expr("a.b.c");
    match &*e.kind {
        ExprKind::Field(outer) => {
            assert_eq!(outer.name.text, "c");
            match &*outer.object.kind {
                ExprKind::Field(inner) => {
                    assert_eq!(inner.name.text, "b");
                    assert_eq!(name_text(&inner.object), "a");
                }
                other => panic!("expected inner Field, got {other:?}"),
            }
        }
        other => panic!("expected Field, got {other:?}"),
    }
}

#[test]
fn suffix_full_chain_expr() {
    // a.b[c]:d().e  (parsed as expression)
    // `:d()` is a single MethodCall node whose args ARE the `()`, so the tree is:
    //   Field( MethodCall( Index( Field(a, b), c ), method=d, args=() ), e )
    let e = parse_expr("a.b[c]:d().e");
    // outermost: Field .e
    let field_e = match &*e.kind {
        ExprKind::Field(f) => {
            assert_eq!(f.name.text, "e");
            f
        }
        other => panic!("expected outermost Field, got {other:?}"),
    };
    // next: MethodCall :d()  (the () are this node's args)
    let mcall = match &*field_e.object.kind {
        ExprKind::MethodCall(m) => {
            assert_eq!(m.method.text, "d");
            match &m.args {
                CallArgs::Paren { args, .. } => assert_eq!(args.len(), 0),
                other => panic!("expected empty paren args, got {other:?}"),
            }
            m
        }
        other => panic!("expected MethodCall :d under .e, got {other:?}"),
    };
    // next: Index [c]
    let index = match &*mcall.object.kind {
        ExprKind::Index(ix) => {
            assert_eq!(name_text(&ix.index), "c");
            ix
        }
        other => panic!("expected Index [c], got {other:?}"),
    };
    // base: Field a.b
    match &*index.object.kind {
        ExprKind::Field(f) => {
            assert_eq!(f.name.text, "b");
            assert_eq!(name_text(&f.object), "a");
        }
        other => panic!("expected Field a.b, got {other:?}"),
    }
}

#[test]
fn suffix_chained_calls() {
    // f()()  ->  Call(Call(f))
    let e = parse_call_stmt("f()()");
    match &*e.kind {
        ExprKind::Call(outer) => match &*outer.func.kind {
            ExprKind::Call(inner) => assert_eq!(name_text(&inner.func), "f"),
            other => panic!("expected inner Call, got {other:?}"),
        },
        other => panic!("expected outer Call, got {other:?}"),
    }
}

// ===========================================================================
// Type assertions  ( x :: T )
// ===========================================================================

#[test]
fn type_assertion_simple() {
    // x :: number
    let e = parse_expr("x :: number");
    match &*e.kind {
        ExprKind::TypeAssertion(ta) => {
            assert_eq!(name_text(&ta.expr), "x");
            match &*ta.ty.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "number"),
                other => panic!("expected Reference type, got {other:?}"),
            }
        }
        other => panic!("expected TypeAssertion, got {other:?}"),
    }
}

#[test]
fn type_assertion_binds_tighter_than_binary() {
    // a + b :: T  ->  Add(a, TypeAssertion(b, T))
    // The `::` binds tighter than `+`, so b::T groups first.
    let e = parse_expr("a + b :: T");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Add);
    assert_eq!(name_text(&top.lhs), "a");
    match &*top.rhs.kind {
        ExprKind::TypeAssertion(ta) => {
            assert_eq!(name_text(&ta.expr), "b");
            match &*ta.ty.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "T"),
                other => panic!("expected Reference type, got {other:?}"),
            }
        }
        other => panic!("expected TypeAssertion on rhs, got {other:?}"),
    }
}

#[test]
fn type_assertion_left_operand() {
    // a :: T + b  ->  Add(TypeAssertion(a, T), b)
    let e = parse_expr("a :: T + b");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Add);
    assert_eq!(name_text(&top.rhs), "b");
    assert!(
        matches!(&*top.lhs.kind, ExprKind::TypeAssertion(_)),
        "expected TypeAssertion on lhs, got {:?}",
        top.lhs.kind
    );
}

#[test]
fn type_assertion_not_chainable() {
    // Per the official Luau grammar, `asexp ::= simpleexp ['::' Type]` permits
    // at most ONE type assertion, so `x :: A :: B` is INVALID and must produce
    // a diagnostic. (The first `::` consumes `A` as a Type; the second `::`
    // is then unexpected.)
    let result = parse("return x :: A :: B");
    assert!(
        result.has_errors(),
        "expected `x :: A :: B` to be rejected as invalid Luau, but it parsed cleanly"
    );
}

// ===========================================================================
// if / else EXPRESSION
// ===========================================================================

#[test]
fn if_else_expr_simple() {
    // if c then a else b
    let e = parse_expr("if c then a else b");
    match &*e.kind {
        ExprKind::IfElse(ie) => {
            assert_eq!(name_text(&ie.cond), "c");
            assert_eq!(name_text(&ie.then_expr), "a");
            assert_eq!(name_text(&ie.else_expr), "b");
            assert_eq!(ie.else_ifs.len(), 0);
        }
        other => panic!("expected IfElse, got {other:?}"),
    }
}

#[test]
fn if_else_expr_with_elseif() {
    // if c1 then a elseif c2 then b else d
    let e = parse_expr("if c1 then a elseif c2 then b else d");
    match &*e.kind {
        ExprKind::IfElse(ie) => {
            assert_eq!(name_text(&ie.cond), "c1");
            assert_eq!(name_text(&ie.then_expr), "a");
            assert_eq!(ie.else_ifs.len(), 1);
            assert_eq!(name_text(&ie.else_ifs[0].cond), "c2");
            assert_eq!(name_text(&ie.else_ifs[0].result), "b");
            assert_eq!(name_text(&ie.else_expr), "d");
        }
        other => panic!("expected IfElse, got {other:?}"),
    }
}

#[test]
fn if_else_expr_multiple_elseif() {
    let e = parse_expr("if a then 1 elseif b then 2 elseif c then 3 else 4");
    match &*e.kind {
        ExprKind::IfElse(ie) => {
            assert_eq!(ie.else_ifs.len(), 2);
            assert_eq!(number_value(&ie.then_expr), 1.0);
            assert_eq!(number_value(&ie.else_ifs[0].result), 2.0);
            assert_eq!(number_value(&ie.else_ifs[1].result), 3.0);
            assert_eq!(number_value(&ie.else_expr), 4.0);
        }
        other => panic!("expected IfElse, got {other:?}"),
    }
}

#[test]
fn if_else_expr_as_operand() {
    // x = 1 + (if c then 2 else 3)
    // The if-else expr as a value, parenthesized within an arithmetic expr.
    let e = parse_expr("1 + (if c then 2 else 3)");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Add);
    assert_eq!(number_value(&top.lhs), 1.0);
    match &*top.rhs.kind {
        ExprKind::Paren(inner) => {
            assert!(matches!(&*inner.kind, ExprKind::IfElse(_)));
        }
        other => panic!("expected Paren(IfElse), got {other:?}"),
    }
}

// ===========================================================================
// Interpolated strings
// ===========================================================================

#[test]
fn interp_string_simple_no_holes() {
    let e = parse_expr("`hello`");
    match &*e.kind {
        ExprKind::InterpString(s) => {
            assert_eq!(s.parts.len(), 1);
            match &s.parts[0] {
                InterpPart::String(text) => assert_eq!(text, "hello"),
                other => panic!("expected String part, got {other:?}"),
            }
        }
        other => panic!("expected InterpString, got {other:?}"),
    }
}

#[test]
fn interp_string_with_hole() {
    // `a {x} b`  ->  [String("a "), Expr(x), String(" b")]
    let e = parse_expr("`a {x} b`");
    match &*e.kind {
        ExprKind::InterpString(s) => {
            assert_eq!(s.parts.len(), 3);
            match &s.parts[0] {
                InterpPart::String(t) => assert_eq!(t, "a "),
                other => panic!("expected String, got {other:?}"),
            }
            match &s.parts[1] {
                InterpPart::Expr(e) => assert_eq!(name_text(e), "x"),
                other => panic!("expected Expr, got {other:?}"),
            }
            match &s.parts[2] {
                InterpPart::String(t) => assert_eq!(t, " b"),
                other => panic!("expected String, got {other:?}"),
            }
        }
        other => panic!("expected InterpString, got {other:?}"),
    }
}

#[test]
fn interp_string_expr_hole_is_binary() {
    // `{1 + 2}` -> single Expr part that is Add(1, 2)
    let e = parse_expr("`{1 + 2}`");
    match &*e.kind {
        ExprKind::InterpString(s) => {
            let expr_part = s
                .parts
                .iter()
                .find_map(|p| match p {
                    InterpPart::Expr(e) => Some(e),
                    _ => None,
                })
                .expect("expected an Expr part");
            let b = as_binary(expr_part);
            assert_eq!(b.op, BinOp::Add);
        }
        other => panic!("expected InterpString, got {other:?}"),
    }
}

// ===========================================================================
// Spans
// ===========================================================================

#[test]
fn span_of_binary_covers_operands() {
    // For "1 + 2", the binary expr span should start at offset 0 (the '1')
    // and end at offset 5 (just past the '2').  source = "return 1 + 2"
    let e = parse_expr("1 + 2");
    // The expr came from "return 1 + 2"; offsets are relative to that source.
    // "return " is 7 chars; "1 + 2" occupies offsets 7..12.
    assert_eq!(e.span.start.offset, 7, "binary start offset");
    assert_eq!(e.span.end.offset, 12, "binary end offset");
}

#[test]
fn span_line_column_1_based() {
    let e = parse_expr("x");
    // line/column are 1-based; "return x" -> x at column 8 line 1.
    assert_eq!(e.span.start.line, 1);
    assert_eq!(e.span.start.column, 8);
}

// ===========================================================================
// Combined / regression
// ===========================================================================

#[test]
fn combined_full_precedence_expression() {
    // not a and b == c .. d + e * f ^ g
    // Expected grouping (loosest to tightest):
    //   and  >  ==  >  ..  >  +  >  *  >  ^  >  unary(not)
    //   And( Not(a), Eq(b, Concat(c, Add(d, Mul(e, Pow(f, g))))) )
    let e = parse_expr("not a and b == c .. d + e * f ^ g");
    let and = as_binary(&e);
    assert_eq!(and.op, BinOp::And);

    let not_a = as_unary(&and.lhs);
    assert_eq!(not_a.op, UnOp::Not);
    assert_eq!(name_text(&not_a.expr), "a");

    let eq = as_binary(&and.rhs);
    assert_eq!(eq.op, BinOp::Eq);
    assert_eq!(name_text(&eq.lhs), "b");

    let concat = as_binary(&eq.rhs);
    assert_eq!(concat.op, BinOp::Concat);
    assert_eq!(name_text(&concat.lhs), "c");

    let add = as_binary(&concat.rhs);
    assert_eq!(add.op, BinOp::Add);
    assert_eq!(name_text(&add.lhs), "d");

    let mul = as_binary(&add.rhs);
    assert_eq!(mul.op, BinOp::Mul);
    assert_eq!(name_text(&mul.lhs), "e");

    let pow = as_binary(&mul.rhs);
    assert_eq!(pow.op, BinOp::Pow);
    assert_eq!(name_text(&pow.lhs), "f");
    assert_eq!(name_text(&pow.rhs), "g");
}

#[test]
fn combined_call_in_arithmetic() {
    // f(x) + g(y)  ->  Add(Call(f, x), Call(g, y))
    let e = parse_expr("f(x) + g(y)");
    let top = as_binary(&e);
    assert_eq!(top.op, BinOp::Add);
    assert!(matches!(&*top.lhs.kind, ExprKind::Call(_)));
    assert!(matches!(&*top.rhs.kind, ExprKind::Call(_)));
}

#[test]
fn combined_index_with_expr_key() {
    // t[i + 1]  ->  Index(t, Add(i, 1))
    let e = parse_expr("t[i + 1]");
    match &*e.kind {
        ExprKind::Index(ix) => {
            assert_eq!(name_text(&ix.object), "t");
            let add = as_binary(&ix.index);
            assert_eq!(add.op, BinOp::Add);
        }
        other => panic!("expected Index, got {other:?}"),
    }
}
