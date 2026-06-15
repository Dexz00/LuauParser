//! Integration tests for Luau **function attributes**.
//!
//! Grammar (per <https://luau.org/grammar>):
//! ```text
//! attributes ::= {attribute}
//! attribute  ::= '@' NAME | '@[' parattr {',' parattr} ']'
//! parattr    ::= NAME [pars]
//! pars       ::= '(' [litlist] ')' | littable | STRING
//! literal    ::= 'nil' | 'false' | 'true' | NUMBER | STRING | littable
//! ```
//!
//! Attributes may decorate:
//!   * global function declarations:        `@native function f() end`
//!   * local function declarations:         `@native local function h() end`
//!   * anonymous function expressions:      `local g = @native function() end`
//!
//! These tests assert on the parsed AST *structure* — attribute kind
//! (`Simple` vs `List`), parattr names, parattr argument shape (`Paren` /
//! `Table` / `Str`), decoded literal values, counts, and spans — not merely
//! that parsing succeeded.

use luau_parser::ast::*;
use luau_parser::token::{StringStyle, StringValue};
use luau_parser::{parse, Severity};

// ===========================================================================
// Helpers
// ===========================================================================

/// Parse `src`, assert there are no error diagnostics, and return the chunk.
fn parse_ok(src: &str) -> Chunk {
    let result = parse(src);
    assert!(
        !result.has_errors(),
        "expected no parse errors for {src:?}, got: {:#?}",
        result.errors().collect::<Vec<_>>()
    );
    result.chunk
}

/// Return the single top-level statement, asserting there is exactly one.
fn only_stmt(src: &str) -> Stat {
    let chunk = parse_ok(src);
    assert_eq!(
        chunk.block.stmts.len(),
        1,
        "expected exactly one top-level statement for {src:?}, got {}",
        chunk.block.stmts.len()
    );
    chunk.block.stmts.into_iter().next().unwrap()
}

/// Extract the attribute list + name of a global `function` statement.
fn as_function_stat(stat: &Stat) -> &FunctionStat {
    match &stat.kind {
        StatKind::Function(f) => f,
        other => panic!("expected StatKind::Function, got {other:?}"),
    }
}

/// Extract a local function statement.
fn as_local_function_stat(stat: &Stat) -> &LocalFunctionStat {
    match &stat.kind {
        StatKind::LocalFunction(f) => f,
        other => panic!("expected StatKind::LocalFunction, got {other:?}"),
    }
}

/// Get the single attribute, asserting there is exactly one.
fn single_attr(attrs: &[Attribute]) -> &Attribute {
    assert_eq!(
        attrs.len(),
        1,
        "expected exactly one attribute, got {}",
        attrs.len()
    );
    &attrs[0]
}

/// Assert an attribute is `Simple` with the given name, returning its `Name`.
fn expect_simple<'a>(attr: &'a Attribute, name: &str) -> &'a Name {
    match &attr.kind {
        AttributeKind::Simple(n) => {
            assert_eq!(n.text, name, "simple attribute name mismatch");
            n
        }
        other => panic!("expected AttributeKind::Simple({name:?}), got {other:?}"),
    }
}

/// Assert an attribute is a `List`, returning its parattrs.
fn expect_list(attr: &Attribute) -> &[ParAttr] {
    match &attr.kind {
        AttributeKind::List(list) => list,
        other => panic!("expected AttributeKind::List, got {other:?}"),
    }
}

// ===========================================================================
// Simple attributes on global function declarations
// ===========================================================================

#[test]
fn native_on_global_function() {
    let stat = only_stmt("@native function f() end");
    let f = as_function_stat(&stat);

    // Exactly one Simple attribute named `native`.
    let attr = single_attr(&f.attributes);
    expect_simple(attr, "native");

    // The attribute attaches to *this* FunctionStat, and the name is `f`.
    assert_eq!(f.name.base.text, "f");
    assert!(f.name.path.is_empty(), "expected no dotted path");
    assert!(f.name.method.is_none(), "expected no method segment");
    assert!(!f.is_const, "function should not be const");

    // Body is empty.
    assert!(f.body.params.is_empty(), "expected no params");
    assert!(f.body.body.stmts.is_empty(), "expected empty body");
}

#[test]
fn checked_on_global_function() {
    let stat = only_stmt("@checked function math_abs(x) return x end");
    let f = as_function_stat(&stat);

    let attr = single_attr(&f.attributes);
    expect_simple(attr, "checked");

    assert_eq!(f.name.base.text, "math_abs");
    assert_eq!(f.body.params.len(), 1);
    assert_eq!(f.body.params[0].name.text, "x");
    // Body contains a single `return x` statement.
    assert_eq!(f.body.body.stmts.len(), 1);
    match &f.body.body.stmts[0].kind {
        StatKind::Return(r) => {
            assert_eq!(r.exprs.len(), 1);
            match &*r.exprs[0].kind {
                ExprKind::Name(n) => assert_eq!(n.text, "x"),
                other => panic!("expected return of name `x`, got {other:?}"),
            }
        }
        other => panic!("expected return statement, got {other:?}"),
    }
}

#[test]
fn multiple_simple_attributes_stack() {
    // Two separate `@`-prefixed simple attributes before one function.
    let stat = only_stmt("@native @checked function f() end");
    let f = as_function_stat(&stat);

    assert_eq!(f.attributes.len(), 2, "expected two stacked attributes");
    expect_simple(&f.attributes[0], "native");
    expect_simple(&f.attributes[1], "checked");
    assert_eq!(f.name.base.text, "f");
}

#[test]
fn attribute_on_dotted_method_function_name() {
    let stat = only_stmt("@native function a.b.c() end");
    let f = as_function_stat(&stat);

    expect_simple(single_attr(&f.attributes), "native");
    // funcname ::= NAME {'.' NAME} [':' NAME]
    assert_eq!(f.name.base.text, "a");
    assert_eq!(f.name.path.len(), 2);
    assert_eq!(f.name.path[0].text, "b");
    assert_eq!(f.name.path[1].text, "c");
    assert!(f.name.method.is_none());
}

#[test]
fn attribute_on_colon_method_function_name() {
    let stat = only_stmt("@native function obj:method() end");
    let f = as_function_stat(&stat);

    expect_simple(single_attr(&f.attributes), "native");
    assert_eq!(f.name.base.text, "obj");
    assert!(f.name.path.is_empty());
    let method = f
        .name
        .method
        .as_ref()
        .expect("expected a `:method` segment");
    assert_eq!(method.text, "method");
}

// ===========================================================================
// Simple attributes on local function declarations
// ===========================================================================

#[test]
fn native_on_local_function() {
    let stat = only_stmt("@native local function h() end");
    let f = as_local_function_stat(&stat);

    let attr = single_attr(&f.attributes);
    expect_simple(attr, "native");

    assert_eq!(f.name.text, "h");
    assert!(!f.is_const, "local function should not be const");
    assert!(f.body.body.stmts.is_empty());
}

#[test]
fn multiple_simple_attributes_on_local_function() {
    let stat = only_stmt("@native @inline local function h(a, b) return a end");
    let f = as_local_function_stat(&stat);

    assert_eq!(f.attributes.len(), 2);
    expect_simple(&f.attributes[0], "native");
    expect_simple(&f.attributes[1], "inline");
    assert_eq!(f.name.text, "h");
    assert_eq!(f.body.params.len(), 2);
    assert_eq!(f.body.params[0].name.text, "a");
    assert_eq!(f.body.params[1].name.text, "b");
}

// ===========================================================================
// List attributes: `@[ parattr {',' parattr} ]`
// ===========================================================================

#[test]
fn list_attribute_with_string_arg_and_bare_parattr() {
    // From the prompt: `@[deprecated("m"), inline] function g() end`
    let stat = only_stmt(r#"@[deprecated("m"), inline] function g() end"#);
    let f = as_function_stat(&stat);
    assert_eq!(f.name.base.text, "g");

    let attr = single_attr(&f.attributes);
    let list = expect_list(attr);
    assert_eq!(list.len(), 2, "expected two parattrs in the list");

    // First parattr: deprecated("m") uses the PARENTHESIZED args production
    // `'(' [litlist] ')'`, so it is `Paren([Str("m")])` — NOT the bare-STRING
    // `pars ::= STRING` form (which would be `deprecated "m"`, no parens).
    assert_eq!(list[0].name.text, "deprecated");
    let lits = match list[0].args.as_ref().expect("deprecated should have args") {
        AttrArgs::Paren(lits) => lits,
        other => panic!("expected AttrArgs::Paren for deprecated(\"m\"), got {other:?}"),
    };
    assert_eq!(lits.len(), 1);
    match &lits[0] {
        Literal::Str(sv) => {
            assert_eq!(sv.value, "m");
            assert_eq!(sv.style, StringStyle::Double);
        }
        other => panic!("expected a string literal inside parens, got {other:?}"),
    }

    // Second parattr: inline  -> no args (bare).
    assert_eq!(list[1].name.text, "inline");
    assert!(list[1].args.is_none(), "inline should have no args");
}

#[test]
fn list_attribute_single_bare_parattr() {
    // `@[native]` — list form with a single, bare parattr.
    let stat = only_stmt("@[native] function f() end");
    let f = as_function_stat(&stat);

    let attr = single_attr(&f.attributes);
    let list = expect_list(attr);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name.text, "native");
    assert!(list[0].args.is_none());
}

#[test]
fn list_attribute_paren_args_with_mixed_literals() {
    // `pars ::= '(' [litlist] ')'` with nil / bool / number / string literals.
    let stat = only_stmt(r#"@[cfg(nil, true, false, 42, "hi")] function f() end"#);
    let f = as_function_stat(&stat);

    let list = expect_list(single_attr(&f.attributes));
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name.text, "cfg");

    let lits = match list[0].args.as_ref().expect("cfg should have args") {
        AttrArgs::Paren(lits) => lits,
        other => panic!("expected AttrArgs::Paren, got {other:?}"),
    };
    assert_eq!(lits.len(), 5, "expected five literal arguments");

    assert_eq!(lits[0], Literal::Nil);
    assert_eq!(lits[1], Literal::Bool(true));
    assert_eq!(lits[2], Literal::Bool(false));
    match &lits[3] {
        Literal::Number { raw, value } => {
            assert_eq!(raw, "42");
            assert_eq!(*value, 42.0);
        }
        other => panic!("expected Number literal, got {other:?}"),
    }
    match &lits[4] {
        Literal::Str(sv) => {
            assert_eq!(sv.value, "hi");
            assert_eq!(sv.style, StringStyle::Double);
        }
        other => panic!("expected Str literal, got {other:?}"),
    }
}

#[test]
fn list_attribute_empty_paren_args() {
    // `@[foo()]` — a parattr whose `pars` is an empty `()` arg list.
    // This is distinct from a bare `@[foo]`: here args is Some(Paren([])).
    let stat = only_stmt("@[foo()] function f() end");
    let f = as_function_stat(&stat);

    let list = expect_list(single_attr(&f.attributes));
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name.text, "foo");
    match list[0]
        .args
        .as_ref()
        .expect("foo() should have Some(args) for empty parens")
    {
        AttrArgs::Paren(lits) => assert!(lits.is_empty(), "expected empty paren arg list"),
        other => panic!("expected AttrArgs::Paren([]), got {other:?}"),
    }
}

#[test]
fn list_attribute_table_args() {
    // `pars ::= littable`. `littable ::= '{' [litfield {fieldsep litfield}] '}'`
    // and `litfield ::= [NAME '='] literal`.
    let stat = only_stmt(r#"@[config{ level = 3, "x", enabled = true }] function f() end"#);
    let f = as_function_stat(&stat);

    let list = expect_list(single_attr(&f.attributes));
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name.text, "config");

    let table = match list[0].args.as_ref().expect("config should have args") {
        AttrArgs::Table(t) => t,
        other => panic!("expected AttrArgs::Table, got {other:?}"),
    };
    assert_eq!(table.fields.len(), 3, "expected three litfields");

    // level = 3
    assert_eq!(
        table.fields[0].name.as_ref().map(|n| n.text.as_str()),
        Some("level")
    );
    match &table.fields[0].value {
        Literal::Number { value, .. } => assert_eq!(*value, 3.0),
        other => panic!("expected Number, got {other:?}"),
    }

    // positional "x"
    assert!(
        table.fields[1].name.is_none(),
        "second field should be positional"
    );
    match &table.fields[1].value {
        Literal::Str(sv) => assert_eq!(sv.value, "x"),
        other => panic!("expected Str, got {other:?}"),
    }

    // enabled = true
    assert_eq!(
        table.fields[2].name.as_ref().map(|n| n.text.as_str()),
        Some("enabled")
    );
    assert_eq!(table.fields[2].value, Literal::Bool(true));
}

#[test]
fn list_attribute_nested_table_literal() {
    // A table literal nested inside a paren arg list: `meta({ a = 1 })`.
    let stat = only_stmt("@[meta({ a = 1 })] function f() end");
    let f = as_function_stat(&stat);

    let list = expect_list(single_attr(&f.attributes));
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name.text, "meta");

    let lits = match list[0].args.as_ref().expect("meta should have args") {
        AttrArgs::Paren(lits) => lits,
        other => panic!("expected AttrArgs::Paren, got {other:?}"),
    };
    assert_eq!(lits.len(), 1);
    match &lits[0] {
        Literal::Table(t) => {
            assert_eq!(t.fields.len(), 1);
            assert_eq!(
                t.fields[0].name.as_ref().map(|n| n.text.as_str()),
                Some("a")
            );
            match &t.fields[0].value {
                Literal::Number { value, .. } => assert_eq!(*value, 1.0),
                other => panic!("expected Number, got {other:?}"),
            }
        }
        other => panic!("expected nested Table literal, got {other:?}"),
    }
}

#[test]
fn list_attribute_string_pars_form() {
    // `pars ::= STRING` — bare string directly after the parattr name.
    let stat = only_stmt(r#"@[doc "hello world"] function f() end"#);
    let f = as_function_stat(&stat);

    let list = expect_list(single_attr(&f.attributes));
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name.text, "doc");
    match list[0].args.as_ref().expect("doc should have a string arg") {
        AttrArgs::Str(sv) => assert_eq!(sv.value, "hello world"),
        other => panic!("expected AttrArgs::Str, got {other:?}"),
    }
}

// ===========================================================================
// List attributes on local functions
// ===========================================================================

#[test]
fn list_attribute_on_local_function() {
    let stat = only_stmt(r#"@[deprecated("use bar"), inline] local function foo() end"#);
    let f = as_local_function_stat(&stat);
    assert_eq!(f.name.text, "foo");

    let list = expect_list(single_attr(&f.attributes));
    assert_eq!(list.len(), 2);

    // deprecated("use bar") -> parenthesized litlist with one string literal.
    assert_eq!(list[0].name.text, "deprecated");
    let lits = match list[0].args.as_ref().expect("deprecated should have args") {
        AttrArgs::Paren(lits) => lits,
        other => panic!("expected AttrArgs::Paren, got {other:?}"),
    };
    assert_eq!(lits.len(), 1);
    match &lits[0] {
        Literal::Str(sv) => assert_eq!(sv.value, "use bar"),
        other => panic!("expected string literal, got {other:?}"),
    }

    assert_eq!(list[1].name.text, "inline");
    assert!(list[1].args.is_none());
}

// ===========================================================================
// Attributes on anonymous function expressions
// ===========================================================================

/// Pull the FunctionExpr out of `local NAME = <attrs> function() ... end`.
fn local_anon_function(src: &str) -> (LocalStat, FunctionExpr) {
    let stat = only_stmt(src);
    let local = match stat.kind {
        StatKind::Local(l) => l,
        other => panic!("expected StatKind::Local, got {other:?}"),
    };
    assert_eq!(local.values.len(), 1, "expected one initializer value");
    let func = match &*local.values[0].kind {
        ExprKind::Function(f) => f.clone(),
        other => panic!("expected ExprKind::Function initializer, got {other:?}"),
    };
    (local.clone(), func)
}

#[test]
fn simple_attribute_on_anonymous_function_expr() {
    let (local, func) = local_anon_function("local g = @native function() end");
    assert_eq!(local.bindings.len(), 1);
    assert_eq!(local.bindings[0].name.text, "g");

    let attr = single_attr(&func.attributes);
    expect_simple(attr, "native");
    assert!(func.body.body.stmts.is_empty());
}

#[test]
fn list_attribute_on_anonymous_function_expr() {
    let (_, func) =
        local_anon_function(r#"local g = @[deprecated("x"), inline] function(a) return a end"#);

    let list = expect_list(single_attr(&func.attributes));
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name.text, "deprecated");
    let lits = match list[0].args.as_ref().expect("deprecated should have args") {
        AttrArgs::Paren(lits) => lits,
        other => panic!("expected AttrArgs::Paren, got {other:?}"),
    };
    assert_eq!(lits.len(), 1);
    match &lits[0] {
        Literal::Str(sv) => assert_eq!(sv.value, "x"),
        other => panic!("expected string literal, got {other:?}"),
    }
    assert_eq!(list[1].name.text, "inline");
    assert!(list[1].args.is_none());

    assert_eq!(func.body.params.len(), 1);
    assert_eq!(func.body.params[0].name.text, "a");
}

#[test]
fn attribute_on_anonymous_function_as_call_argument() {
    // `f(@native function() end)` — attribute on an anon function passed as an arg.
    let stat = only_stmt("f(@native function() end)");
    let call = match &stat.kind {
        StatKind::Call(expr) => match &*expr.kind {
            ExprKind::Call(c) => c.clone(),
            other => panic!("expected a Call expr, got {other:?}"),
        },
        other => panic!("expected StatKind::Call, got {other:?}"),
    };
    let args = match &call.args {
        CallArgs::Paren { args, .. } => args.clone(),
        other => panic!("expected paren call args, got {other:?}"),
    };
    assert_eq!(args.len(), 1);
    let func = match &*args[0].kind {
        ExprKind::Function(f) => f.clone(),
        other => panic!("expected ExprKind::Function argument, got {other:?}"),
    };
    expect_simple(single_attr(&func.attributes), "native");
}

// ===========================================================================
// Plain functions (no attributes) — the attributes vec must be empty
// ===========================================================================

#[test]
fn plain_function_has_no_attributes() {
    let stat = only_stmt("function f() end");
    let f = as_function_stat(&stat);
    assert!(
        f.attributes.is_empty(),
        "plain function should have no attributes"
    );
}

#[test]
fn plain_local_function_has_no_attributes() {
    let stat = only_stmt("local function f() end");
    let f = as_local_function_stat(&stat);
    assert!(
        f.attributes.is_empty(),
        "plain local function should have no attributes"
    );
}

#[test]
fn plain_anonymous_function_has_no_attributes() {
    let (_, func) = local_anon_function("local g = function() end");
    assert!(
        func.attributes.is_empty(),
        "plain anon function should have no attributes"
    );
}

// ===========================================================================
// Spans
// ===========================================================================

#[test]
fn simple_attribute_span_covers_at_and_name() {
    let src = "@native function f() end";
    let stat = only_stmt(src);
    let f = as_function_stat(&stat);
    let attr = single_attr(&f.attributes);

    // The attribute span should start at the `@` (offset 0) and cover `@native`.
    assert_eq!(
        attr.span.start.offset, 0,
        "attribute span should start at `@`"
    );
    assert_eq!(
        attr.span.slice(src),
        "@native",
        "attribute span text mismatch"
    );

    // The inner Name span covers just `native`.
    let name = expect_simple(attr, "native");
    assert_eq!(name.span.slice(src), "native");
}

#[test]
fn list_attribute_span_covers_brackets() {
    let src = r#"@[deprecated("m"), inline] function g() end"#;
    let stat = only_stmt(src);
    let f = as_function_stat(&stat);
    let attr = single_attr(&f.attributes);

    assert_eq!(
        attr.span.start.offset, 0,
        "list attribute should start at `@`"
    );
    assert_eq!(attr.span.slice(src), r#"@[deprecated("m"), inline]"#);

    let list = expect_list(attr);
    // First parattr span covers `deprecated("m")`.
    assert_eq!(list[0].span.slice(src), r#"deprecated("m")"#);
    // Second parattr span covers `inline`.
    assert_eq!(list[1].span.slice(src), "inline");
}

#[test]
fn parattr_name_span_is_precise() {
    let src = r#"@[deprecated("m")] function g() end"#;
    let stat = only_stmt(src);
    let f = as_function_stat(&stat);
    let list = expect_list(single_attr(&f.attributes));
    assert_eq!(list[0].name.span.slice(src), "deprecated");
}

// ===========================================================================
// Negative case: attributes must be followed by a function declaration.
// ===========================================================================

#[test]
fn attribute_without_function_is_an_error() {
    // `@native local x = 1` is NOT valid: attributes only decorate functions.
    // The parser must report an error (it expects `function`/`local function`).
    let result = parse("@native local x = 1");
    assert!(
        result.has_errors(),
        "expected an error when `@native` is not followed by a function declaration"
    );
    assert!(
        result.errors().any(|d| d.severity == Severity::Error),
        "expected an Error-severity diagnostic"
    );
}

// ===========================================================================
// Numeric literal decoding inside attribute args
// ===========================================================================

#[test]
fn attribute_numeric_literal_decoding() {
    // Hex and underscore-separated numbers should be decoded to their f64 value
    // while preserving the raw lexeme.
    let stat = only_stmt("@[budget(0xFF, 1_000)] function f() end");
    let f = as_function_stat(&stat);
    let list = expect_list(single_attr(&f.attributes));
    let lits = match list[0].args.as_ref().expect("budget should have args") {
        AttrArgs::Paren(lits) => lits,
        other => panic!("expected AttrArgs::Paren, got {other:?}"),
    };
    assert_eq!(lits.len(), 2);
    match &lits[0] {
        Literal::Number { raw, value } => {
            assert_eq!(raw, "0xFF");
            assert_eq!(*value, 255.0);
        }
        other => panic!("expected hex Number literal, got {other:?}"),
    }
    match &lits[1] {
        Literal::Number { raw, value } => {
            assert_eq!(raw, "1_000");
            assert_eq!(*value, 1000.0);
        }
        other => panic!("expected separator Number literal, got {other:?}"),
    }
}

// ===========================================================================
// Mixing a simple attribute and a list attribute on the same declaration
// ===========================================================================

#[test]
fn mixed_simple_and_list_attributes() {
    let src = r#"@native @[deprecated("old")] function f() end"#;
    let stat = only_stmt(src);
    let f = as_function_stat(&stat);
    assert_eq!(f.attributes.len(), 2);

    expect_simple(&f.attributes[0], "native");

    let list = expect_list(&f.attributes[1]);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name.text, "deprecated");
    let lits = match list[0].args.as_ref().expect("deprecated should have args") {
        AttrArgs::Paren(lits) => lits,
        other => panic!("expected AttrArgs::Paren, got {other:?}"),
    };
    assert_eq!(lits.len(), 1);
    match &lits[0] {
        Literal::Str(sv) => {
            assert_eq!(sv.value, "old");
            assert_eq!(
                *sv,
                StringValue {
                    value: "old".to_string(),
                    style: StringStyle::Double
                }
            );
        }
        other => panic!("expected string literal, got {other:?}"),
    }
}
