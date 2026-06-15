//! Integration tests for Luau generics and type packs:
//!   * type aliases (`type X = ...`), `export type`
//!   * generics with defaults (`type Result<T, E = string> = ...`)
//!   * generic type-pack params (`type Packed<T...> = (T...) -> ...number`)
//!   * variadic type packs (`...number`) and generic pack references (`T...`)
//!   * function generics and user-defined type functions (`type function NAME ... end`)
//!
//! Tests assert on AST STRUCTURE (kinds, names, counts, GenericParam.is_pack /
//! default presence, pack tails), per the official Luau grammar. A test that
//! only checked `!has_errors()` would be weak; these inspect the tree.

use luau_parser::ast::*;
use luau_parser::{parse, Severity};

// ===========================================================================
// Helpers
// ===========================================================================

/// Parse `src`, assert there are NO error diagnostics, and return the chunk.
fn parse_ok(src: &str) -> Chunk {
    let res = parse(src);
    if res.has_errors() {
        let msgs: Vec<String> = res
            .errors()
            .map(|d| format!("  [{:?}] {} @ {}", d.severity, d.message, d.span))
            .collect();
        panic!(
            "expected no errors for source:\n{src}\nbut got:\n{}",
            msgs.join("\n")
        );
    }
    res.chunk
}

/// The single statement in `src` (asserts exactly one top-level statement).
fn only_stmt(src: &str) -> Stat {
    let chunk = parse_ok(src);
    assert_eq!(
        chunk.block.stmts.len(),
        1,
        "expected exactly one top-level statement in:\n{src}\ngot {} statements",
        chunk.block.stmts.len()
    );
    chunk.block.stmts.into_iter().next().unwrap()
}

/// Extract a `TypeAliasStat` from the single statement.
fn only_alias(src: &str) -> TypeAliasStat {
    match only_stmt(src).kind {
        StatKind::TypeAlias(a) => a,
        other => panic!("expected a TypeAlias statement, got {other:?}"),
    }
}

/// Extract a `TypeFunctionStat` from the single statement.
fn only_type_function(src: &str) -> TypeFunctionStat {
    match only_stmt(src).kind {
        StatKind::TypeFunction(f) => f,
        other => panic!("expected a TypeFunction statement, got {other:?}"),
    }
}

/// Borrow a Reference type, panicking otherwise.
fn as_reference(ty: &Type) -> &TypeReference {
    match &*ty.kind {
        TypeKind::Reference(r) => r,
        other => panic!("expected a Reference type, got {other:?}"),
    }
}

/// Borrow a Function type, panicking otherwise.
fn as_function_type(ty: &Type) -> &FunctionType {
    match &*ty.kind {
        TypeKind::Function(f) => f,
        other => panic!("expected a Function type, got {other:?}"),
    }
}

/// Borrow a type Pack, panicking otherwise.
fn as_pack(ty: &Type) -> &TypePack {
    match &*ty.kind {
        TypeKind::Pack(p) => p,
        other => panic!("expected a Pack type, got {other:?}"),
    }
}

/// The simple name of a Reference type (no prefix, no args).
fn ref_name(ty: &Type) -> &str {
    let r = as_reference(ty);
    assert!(
        r.prefix.is_none(),
        "expected unqualified reference, got prefix {:?}",
        r.prefix
    );
    assert!(
        r.args.is_empty(),
        "expected reference with no args, got {} args",
        r.args.len()
    );
    &r.name.text
}

// ===========================================================================
// Basic type aliases
// ===========================================================================

#[test]
fn simple_type_alias() {
    let alias = only_alias("type Id = number");
    assert!(!alias.export, "plain `type` should not be exported");
    assert_eq!(alias.name.text, "Id");
    assert!(alias.generics.is_empty(), "no generics expected");
    assert_eq!(ref_name(&alias.ty), "number");
}

#[test]
fn export_type_alias() {
    let alias = only_alias("export type Name = string");
    assert!(alias.export, "`export type` should set export=true");
    assert_eq!(alias.name.text, "Name");
    assert!(alias.generics.is_empty());
    assert_eq!(ref_name(&alias.ty), "string");
}

#[test]
fn type_is_usable_as_identifier() {
    // `type` is a contextual keyword: `local type = 5` is legal Luau and must
    // NOT be parsed as a type alias.
    let stmt = only_stmt("local type = 5");
    match stmt.kind {
        StatKind::Local(local) => {
            assert!(!local.is_const);
            assert_eq!(local.bindings.len(), 1);
            assert_eq!(local.bindings[0].name.text, "type");
            assert_eq!(local.values.len(), 1);
            match &*local.values[0].kind {
                ExprKind::Number { value, .. } => assert_eq!(*value, 5.0),
                other => panic!("expected number 5, got {other:?}"),
            }
        }
        other => panic!("expected a Local statement (not a type alias), got {other:?}"),
    }
}

// ===========================================================================
// Generics (no defaults)
// ===========================================================================

#[test]
fn generic_type_alias_single_param() {
    let alias = only_alias("type Box<T> = { value: T }");
    assert_eq!(alias.name.text, "Box");
    assert_eq!(alias.generics.len(), 1);
    let g = &alias.generics[0];
    assert_eq!(g.name.text, "T");
    assert!(!g.is_pack, "T is a plain type param, not a pack");
    assert!(g.default.is_none(), "no default expected");

    // The body is a table type with a single prop `value: T`.
    match &*alias.ty.kind {
        TypeKind::Table(t) => {
            assert_eq!(t.props.len(), 1);
            assert_eq!(t.props[0].name.text, "value");
            assert_eq!(ref_name(&t.props[0].ty), "T");
            assert!(t.indexer.is_none());
            assert!(t.array.is_none());
        }
        other => panic!("expected a table type, got {other:?}"),
    }
}

#[test]
fn generic_type_alias_two_params() {
    let alias = only_alias("type Map<K, V> = { [K]: V }");
    assert_eq!(alias.generics.len(), 2);
    assert_eq!(alias.generics[0].name.text, "K");
    assert_eq!(alias.generics[1].name.text, "V");
    assert!(alias.generics.iter().all(|g| !g.is_pack));
    assert!(alias.generics.iter().all(|g| g.default.is_none()));

    match &*alias.ty.kind {
        TypeKind::Table(t) => {
            let idx = t.indexer.as_ref().expect("expected an indexer");
            assert_eq!(ref_name(&idx.key), "K");
            assert_eq!(ref_name(&idx.value), "V");
            assert!(t.props.is_empty());
        }
        other => panic!("expected a table type, got {other:?}"),
    }
}

// ===========================================================================
// Generics WITH defaults
// ===========================================================================

#[test]
fn generic_default_on_type_param() {
    // The canonical example from the prompt.
    let alias = only_alias("type Result<T, E = string> = { ok: T, err: E }");
    assert_eq!(alias.generics.len(), 2);

    let t = &alias.generics[0];
    assert_eq!(t.name.text, "T");
    assert!(!t.is_pack);
    assert!(t.default.is_none(), "T has no default");

    let e = &alias.generics[1];
    assert_eq!(e.name.text, "E");
    assert!(!e.is_pack);
    match &e.default {
        Some(GenericDefault::Type(def)) => {
            assert_eq!(ref_name(def), "string", "E defaults to string");
        }
        other => panic!("expected E to default to a Type(string), got {other:?}"),
    }
}

#[test]
fn generic_default_referring_to_earlier_param() {
    // Defaults may reference earlier params: `type Pair<A, B = A> = ...`.
    // Body is a union `A | B`, which is valid and exercises both params.
    let alias = only_alias("type Pair<A, B = A> = A | B");
    assert_eq!(alias.generics.len(), 2);
    assert!(alias.generics[0].default.is_none());
    match &alias.generics[1].default {
        Some(GenericDefault::Type(def)) => assert_eq!(ref_name(def), "A"),
        other => panic!("expected B to default to A, got {other:?}"),
    }
    // Sanity-check the union body.
    match &*alias.ty.kind {
        TypeKind::Union(members) => {
            assert_eq!(members.len(), 2);
            assert_eq!(ref_name(&members[0]), "A");
            assert_eq!(ref_name(&members[1]), "B");
        }
        other => panic!("expected a union body `A | B`, got {other:?}"),
    }
}

#[test]
fn generic_default_complex_type() {
    // A default that is itself a generic instantiation / optional type.
    let alias = only_alias("type T<X = {number}?> = X");
    assert_eq!(alias.generics.len(), 1);
    match &alias.generics[0].default {
        Some(GenericDefault::Type(def)) => match &*def.kind {
            TypeKind::Optional(inner) => match &*inner.kind {
                TypeKind::Table(tbl) => {
                    assert_eq!(
                        ref_name(tbl.array.as_ref().expect("array shorthand")),
                        "number"
                    );
                }
                other => panic!("expected {{number}} inside optional, got {other:?}"),
            },
            other => panic!("expected an Optional default, got {other:?}"),
        },
        other => panic!("expected a Type default, got {other:?}"),
    }
}

// ===========================================================================
// Generic type-PACK params  (T...)
// ===========================================================================

#[test]
fn generic_pack_param_basic() {
    // `type Packed<T...> = (T...) -> number` — from the prompt.
    let alias = only_alias("type Packed<T...> = (T...) -> number");
    assert_eq!(alias.generics.len(), 1);
    let g = &alias.generics[0];
    assert_eq!(g.name.text, "T");
    assert!(
        g.is_pack,
        "T... must be a pack generic param (is_pack=true)"
    );
    assert!(g.default.is_none());

    // Body: a function type whose only param is the generic pack `T...`.
    let f = as_function_type(&alias.ty);
    assert!(
        f.generics.is_empty(),
        "no generics on the function type itself"
    );
    // `T...` in arg position is the vararg tail (GenericPack), not a fixed param.
    assert!(
        f.params.is_empty(),
        "T... should be the vararg tail, not a fixed param"
    );
    match f.vararg.as_ref().map(|t| &*t.kind) {
        Some(TypeKind::GenericPack(n)) => assert_eq!(n.text, "T"),
        other => panic!("expected vararg to be GenericPack(T), got {other:?}"),
    }
    assert_eq!(ref_name(&f.return_type), "number");
}

#[test]
fn generic_pack_and_type_param_together() {
    // A normal param followed by a pack param.
    let alias = only_alias("type F<A, B...> = (A, B...) -> ()");
    assert_eq!(alias.generics.len(), 2);

    assert_eq!(alias.generics[0].name.text, "A");
    assert!(!alias.generics[0].is_pack, "A is a plain type param");

    assert_eq!(alias.generics[1].name.text, "B");
    assert!(alias.generics[1].is_pack, "B... is a pack param");

    let f = as_function_type(&alias.ty);
    // One fixed param `A`, then the generic pack tail `B...`.
    assert_eq!(f.params.len(), 1, "A is the single fixed param");
    assert_eq!(ref_name(&f.params[0].ty), "A");
    match f.vararg.as_ref().map(|t| &*t.kind) {
        Some(TypeKind::GenericPack(n)) => assert_eq!(n.text, "B"),
        other => panic!("expected vararg GenericPack(B), got {other:?}"),
    }
    // Return is the empty pack `()`.
    let ret = as_pack(&f.return_type);
    assert!(ret.types.is_empty(), "() return pack has no fixed types");
    assert!(ret.tail.is_none(), "() return pack has no tail");
}

#[test]
fn generic_pack_param_with_default_paren_list() {
    // `T... = (string, number)` — pack default written as a parenthesized list.
    let alias = only_alias("type X<T... = (string, number)> = (T...) -> ()");
    assert_eq!(alias.generics.len(), 1);
    let g = &alias.generics[0];
    assert_eq!(g.name.text, "T");
    assert!(g.is_pack, "T... is a pack param");
    match &g.default {
        Some(GenericDefault::Pack(pack)) => {
            assert_eq!(pack.types.len(), 2, "default pack has two fixed types");
            assert_eq!(ref_name(&pack.types[0]), "string");
            assert_eq!(ref_name(&pack.types[1]), "number");
            assert!(pack.tail.is_none(), "no trailing variadic in this default");
        }
        other => panic!("expected a Pack default for T..., got {other:?}"),
    }
}

#[test]
fn generic_pack_param_with_default_variadic() {
    // `T... = ...number` — pack default written as a bare variadic.
    let alias = only_alias("type X<T... = ...number> = (T...) -> ()");
    let g = &alias.generics[0];
    assert!(g.is_pack);
    match &g.default {
        Some(GenericDefault::Pack(pack)) => {
            assert!(
                pack.types.is_empty(),
                "variadic-only default has no fixed types"
            );
            match pack.tail.as_ref().map(|t| &*t.kind) {
                Some(TypeKind::Variadic(inner)) => assert_eq!(ref_name(inner), "number"),
                other => panic!("expected a Variadic(number) tail, got {other:?}"),
            }
        }
        other => panic!("expected a Pack default, got {other:?}"),
    }
}

#[test]
fn generic_pack_param_with_default_generic_pack() {
    // `T... = U...` — a pack defaulting to another generic pack.
    let alias = only_alias("type X<U..., T... = U...> = (T...) -> ()");
    assert_eq!(alias.generics.len(), 2);
    assert!(alias.generics[0].is_pack);
    assert!(alias.generics[0].default.is_none());

    let t = &alias.generics[1];
    assert!(t.is_pack);
    match &t.default {
        Some(GenericDefault::Pack(pack)) => {
            assert!(pack.types.is_empty());
            match pack.tail.as_ref().map(|ty| &*ty.kind) {
                Some(TypeKind::GenericPack(n)) => assert_eq!(n.text, "U"),
                other => panic!("expected GenericPack(U) tail, got {other:?}"),
            }
        }
        other => panic!("expected a Pack default, got {other:?}"),
    }
}

// ===========================================================================
// Variadic type packs and generic pack references in function types
// ===========================================================================

#[test]
fn function_type_variadic_param() {
    // `(...number) -> number` — a variadic of `number`.
    let alias = only_alias("type Sum = (...number) -> number");
    let f = as_function_type(&alias.ty);
    assert!(
        f.params.is_empty(),
        "...number is the vararg, not a fixed param"
    );
    match f.vararg.as_ref().map(|t| &*t.kind) {
        Some(TypeKind::Variadic(inner)) => assert_eq!(ref_name(inner), "number"),
        other => panic!("expected Variadic(number) vararg, got {other:?}"),
    }
    assert_eq!(ref_name(&f.return_type), "number");
}

#[test]
fn function_type_fixed_then_variadic() {
    // `(string, ...number) -> ()`.
    let alias = only_alias("type F = (string, ...number) -> ()");
    let f = as_function_type(&alias.ty);
    assert_eq!(f.params.len(), 1, "one fixed param `string`");
    assert_eq!(ref_name(&f.params[0].ty), "string");
    match f.vararg.as_ref().map(|t| &*t.kind) {
        Some(TypeKind::Variadic(inner)) => assert_eq!(ref_name(inner), "number"),
        other => panic!("expected Variadic(number) vararg, got {other:?}"),
    }
}

#[test]
fn return_type_variadic_pack() {
    // `() -> ...number` — a variadic return type pack.
    let alias = only_alias("type F = () -> ...number");
    let f = as_function_type(&alias.ty);
    assert!(f.params.is_empty());
    assert!(f.vararg.is_none());
    match &*f.return_type.kind {
        TypeKind::Variadic(inner) => assert_eq!(ref_name(inner), "number"),
        other => panic!("expected Variadic(number) return, got {other:?}"),
    }
}

#[test]
fn return_type_generic_pack_reference() {
    // `<T...>(T...) -> T...` — generic pack ref in both arg and return.
    let alias = only_alias("type Echo = <T...>(T...) -> T...");
    let f = as_function_type(&alias.ty);
    assert_eq!(
        f.generics.len(),
        1,
        "the function type carries the <T...> generic"
    );
    assert_eq!(f.generics[0].name.text, "T");
    assert!(
        f.generics[0].is_pack,
        "T... is a pack generic on the function type"
    );
    // arg `T...`
    match f.vararg.as_ref().map(|t| &*t.kind) {
        Some(TypeKind::GenericPack(n)) => assert_eq!(n.text, "T"),
        other => panic!("expected GenericPack(T) vararg, got {other:?}"),
    }
    // return `T...`
    match &*f.return_type.kind {
        TypeKind::GenericPack(n) => assert_eq!(n.text, "T"),
        other => panic!("expected GenericPack(T) return, got {other:?}"),
    }
}

#[test]
fn type_alias_with_pack_in_reference_args() {
    // `type X = Coroutine<(number, string)>` — a type-pack as a generic ARG.
    let alias = only_alias("type X = Coroutine<(number, string)>");
    let r = as_reference(&alias.ty);
    assert_eq!(r.name.text, "Coroutine");
    assert_eq!(r.args.len(), 1, "one type-pack argument");
    let pack = as_pack(&r.args[0]);
    assert_eq!(pack.types.len(), 2);
    assert_eq!(ref_name(&pack.types[0]), "number");
    assert_eq!(ref_name(&pack.types[1]), "string");
    assert!(pack.tail.is_none());
}

#[test]
fn reference_args_variadic_and_generic_pack() {
    // Generic args may themselves be `...T` and `T...` pack forms.
    let alias = only_alias("type X = Wrapper<number, ...string>");
    let r = as_reference(&alias.ty);
    assert_eq!(r.args.len(), 2);
    assert_eq!(ref_name(&r.args[0]), "number");
    match &*r.args[1].kind {
        TypeKind::Variadic(inner) => assert_eq!(ref_name(inner), "string"),
        other => panic!("expected Variadic(string) arg, got {other:?}"),
    }

    let alias2 = only_alias("type Y = Wrapper<T...>");
    let r2 = as_reference(&alias2.ty);
    assert_eq!(r2.args.len(), 1);
    match &*r2.args[0].kind {
        TypeKind::GenericPack(n) => assert_eq!(n.text, "T"),
        other => panic!("expected GenericPack(T) arg, got {other:?}"),
    }
}

#[test]
fn pack_with_fixed_and_variadic_tail() {
    // A type pack with both fixed elements and a trailing variadic, used as the
    // single generic argument: `Foo<(number, string, ...boolean)>`.
    let alias = only_alias("type X = Foo<(number, string, ...boolean)>");
    let r = as_reference(&alias.ty);
    assert_eq!(r.args.len(), 1);
    let pack = as_pack(&r.args[0]);
    assert_eq!(pack.types.len(), 2, "two fixed types before the tail");
    assert_eq!(ref_name(&pack.types[0]), "number");
    assert_eq!(ref_name(&pack.types[1]), "string");
    match pack.tail.as_ref().map(|t| &*t.kind) {
        Some(TypeKind::Variadic(inner)) => assert_eq!(ref_name(inner), "boolean"),
        other => panic!("expected Variadic(boolean) tail, got {other:?}"),
    }
}

// ===========================================================================
// Function generics (on funcbody, not just function types)
// ===========================================================================

#[test]
fn local_function_with_generics() {
    let stmt = only_stmt("local function id<T>(x: T): T return x end");
    let lf = match stmt.kind {
        StatKind::LocalFunction(lf) => lf,
        other => panic!("expected LocalFunction, got {other:?}"),
    };
    assert_eq!(lf.name.text, "id");
    assert_eq!(lf.body.generics.len(), 1);
    assert_eq!(lf.body.generics[0].name.text, "T");
    assert!(!lf.body.generics[0].is_pack);
    assert!(
        lf.body.generics[0].default.is_none(),
        "funcbody generics have no defaults"
    );

    assert_eq!(lf.body.params.len(), 1);
    assert_eq!(lf.body.params[0].name.text, "x");
    assert_eq!(
        ref_name(lf.body.params[0].ty.as_ref().expect("param type")),
        "T"
    );
    assert_eq!(
        ref_name(lf.body.return_type.as_ref().expect("return type")),
        "T"
    );
}

#[test]
fn function_with_generic_pack_param() {
    // A function declared with a generic pack param and a `...: T...` vararg.
    let stmt = only_stmt("local function apply<T...>(...: T...) end");
    let lf = match stmt.kind {
        StatKind::LocalFunction(lf) => lf,
        other => panic!("expected LocalFunction, got {other:?}"),
    };
    assert_eq!(lf.body.generics.len(), 1);
    assert_eq!(lf.body.generics[0].name.text, "T");
    assert!(lf.body.generics[0].is_pack, "T... is a pack generic");

    let vararg = lf.body.vararg.as_ref().expect("expected a `...` vararg");
    match vararg.ty.as_ref().map(|t| &*t.kind) {
        Some(TypeKind::GenericPack(n)) => assert_eq!(n.text, "T"),
        other => panic!("expected vararg annotated `T...` (GenericPack), got {other:?}"),
    }
}

#[test]
fn function_expr_with_generics_and_two_packs() {
    // Anonymous function with two pack generics.
    let stmt = only_stmt("local f = function<A..., B...>(...) end");
    let local = match stmt.kind {
        StatKind::Local(l) => l,
        other => panic!("expected Local, got {other:?}"),
    };
    assert_eq!(local.values.len(), 1);
    let body = match &*local.values[0].kind {
        ExprKind::Function(fexpr) => &fexpr.body,
        other => panic!("expected a function expression, got {other:?}"),
    };
    assert_eq!(body.generics.len(), 2);
    assert_eq!(body.generics[0].name.text, "A");
    assert_eq!(body.generics[1].name.text, "B");
    assert!(
        body.generics.iter().all(|g| g.is_pack),
        "both A... and B... are packs"
    );
    // The bare `...` vararg with no annotation.
    let v = body.vararg.as_ref().expect("expected `...` vararg");
    assert!(v.ty.is_none(), "unannotated vararg has no type");
}

#[test]
fn function_stat_with_vararg_typed_variadic() {
    // `function f(...: number)` — vararg annotated as a plain (variadic) type.
    let stmt = only_stmt("function f(...: number) end");
    let fs = match stmt.kind {
        StatKind::Function(fs) => fs,
        other => panic!("expected Function, got {other:?}"),
    };
    assert_eq!(fs.name.base.text, "f");
    let v = fs.body.vararg.as_ref().expect("expected `...` vararg");
    match v.ty.as_ref().map(|t| &*t.kind) {
        Some(TypeKind::Reference(r)) => assert_eq!(r.name.text, "number"),
        other => panic!("expected `...: number` (Reference), got {other:?}"),
    }
}

// ===========================================================================
// User-defined type functions  (type function NAME ... end)
// ===========================================================================

#[test]
fn type_function_basic() {
    let tf = only_type_function("type function identity(t) return t end");
    assert!(!tf.export, "plain `type function` is not exported");
    assert_eq!(tf.name.text, "identity");
    assert_eq!(tf.body.params.len(), 1);
    assert_eq!(tf.body.params[0].name.text, "t");
    // The body is a runtime function body: it should contain a `return t`.
    assert_eq!(tf.body.body.stmts.len(), 1);
    match &tf.body.body.stmts[0].kind {
        StatKind::Return(ret) => {
            assert_eq!(ret.exprs.len(), 1);
            match &*ret.exprs[0].kind {
                ExprKind::Name(n) => assert_eq!(n.text, "t"),
                other => panic!("expected `return t`, got {other:?}"),
            }
        }
        other => panic!("expected a Return inside the type function, got {other:?}"),
    }
}

#[test]
fn export_type_function() {
    let tf = only_type_function("export type function MakePair(a, b) return a end");
    assert!(tf.export, "`export type function` should set export=true");
    assert_eq!(tf.name.text, "MakePair");
    assert_eq!(tf.body.params.len(), 2);
    assert_eq!(tf.body.params[0].name.text, "a");
    assert_eq!(tf.body.params[1].name.text, "b");
}

#[test]
fn type_function_empty_body() {
    let tf = only_type_function("type function Noop() end");
    assert_eq!(tf.name.text, "Noop");
    assert!(tf.body.params.is_empty());
    assert!(tf.body.vararg.is_none());
    assert!(
        tf.body.body.stmts.is_empty(),
        "empty body has no statements"
    );
}

#[test]
fn type_function_distinct_from_type_alias() {
    // `type function` must not be confused with a `type` alias named `function`
    // (the latter is impossible since `function` is reserved), and the parser
    // must pick TypeFunction here.
    let stmt = only_stmt("type function f() end");
    assert!(
        matches!(stmt.kind, StatKind::TypeFunction(_)),
        "expected a TypeFunction statement, got {:?}",
        stmt.kind
    );
}

// ===========================================================================
// Spans
// ===========================================================================

#[test]
fn type_alias_spans_are_accurate() {
    let src = "type Id = number";
    let alias = only_alias(src);
    // `Id` name span.
    assert_eq!(alias.name.span.slice(src), "Id");
    assert_eq!(
        alias.name.span.start.column, 6,
        "`Id` starts at column 6 (1-based)"
    );
    // body `number`.
    assert_eq!(alias.ty.span.slice(src), "number");
}

#[test]
fn generic_param_pack_span() {
    let src = "type X<T...> = (T...) -> ()";
    let alias = only_alias(src);
    let g = &alias.generics[0];
    assert!(g.is_pack);
    // The GenericParam span should cover `T...`.
    assert_eq!(
        g.span.slice(src),
        "T...",
        "GenericParam span should cover `T...`"
    );
}

#[test]
fn whole_alias_statement_span() {
    let src = "export type Vec3 = { x: number, y: number, z: number }";
    let stmt = only_stmt(src);
    assert!(matches!(stmt.kind, StatKind::TypeAlias(_)));
    // The statement span should cover from `export` through the closing brace.
    assert_eq!(stmt.span.start.offset, 0, "span starts at `export`");
    assert_eq!(
        stmt.span.slice(src),
        src,
        "statement span covers the entire alias"
    );
}

// ===========================================================================
// Negative / spec-correctness cases
// ===========================================================================

#[test]
fn generics_require_function_type() {
    // Generics are only valid on FUNCTION types. `<T>(T)` with no `-> ...` is an
    // error per the parser's grammar enforcement.
    let res = parse("type Bad = <T>(T)");
    assert!(
        res.has_errors(),
        "generic parameters without a `-> ReturnType` should be an error"
    );
    assert!(
        res.errors().any(|d| d.severity == Severity::Error
            && d.message
                .contains("generic parameters require a function type")),
        "expected a 'generic parameters require a function type' diagnostic, got: {:?}",
        res.diagnostics
    );
}

#[test]
fn named_elements_not_allowed_in_type_pack() {
    // A type pack `(a: number, b: string)` (no `->`) is a pack, and named
    // elements are not allowed there.
    let res = parse("type Bad = (a: number, b: string)");
    assert!(
        res.has_errors(),
        "named elements in a bare type pack should be an error"
    );
    assert!(
        res.errors().any(|d| d
            .message
            .contains("named elements are not allowed in a type pack")),
        "expected a 'named elements are not allowed in a type pack' diagnostic, got: {:?}",
        res.diagnostics
    );
}

#[test]
fn empty_generic_list_is_well_formed() {
    // An empty `<>` generic list parses cleanly (no params), even if unusual.
    let alias = only_alias("type X<> = number");
    assert!(alias.generics.is_empty(), "`<>` yields zero generic params");
    assert_eq!(ref_name(&alias.ty), "number");
}

#[test]
fn nested_generic_instantiation_double_gt() {
    // `Array<Map<string, number>>` — nested generics produce two `>` tokens.
    let alias = only_alias("type X = Array<Map<string, number>>");
    let outer = as_reference(&alias.ty);
    assert_eq!(outer.name.text, "Array");
    assert_eq!(outer.args.len(), 1);
    let inner = as_reference(&outer.args[0]);
    assert_eq!(inner.name.text, "Map");
    assert_eq!(inner.args.len(), 2);
    assert_eq!(ref_name(&inner.args[0]), "string");
    assert_eq!(ref_name(&inner.args[1]), "number");
}

// ===========================================================================
// Regression: generic parameter ORDERING (#1) — packs come last
// ===========================================================================

#[test]
fn generic_type_param_after_pack_param_is_error() {
    // Once a generic TYPE PACK parameter (`A...`) has appeared, a later PLAIN
    // type parameter (`B`) is illegal: "Generic types come before generic type
    // packs".
    let res = parse("type T<A..., B> = (A...) -> B");
    assert!(
        res.has_errors(),
        "a plain type param after a pack param must be an error"
    );
    assert!(
        res.errors().any(|d| d.severity == Severity::Error
            && d.message
                .contains("generic types come before generic type packs")),
        "expected an ordering diagnostic, got: {:?}",
        res.diagnostics
    );
}

#[test]
fn generic_type_param_before_pack_param_is_ok() {
    // The VALID form: plain params first, then pack params.
    let alias = only_alias("type T<A, B...> = (A, B...) -> ()");
    assert_eq!(alias.generics.len(), 2);
    assert!(!alias.generics[0].is_pack, "A is a plain type param");
    assert!(alias.generics[1].is_pack, "B... is a pack param");
}

#[test]
fn two_pack_params_in_a_row_is_ok() {
    // Multiple consecutive pack params are fine (no plain param follows a pack).
    let alias = only_alias("type T<A..., B...> = (A...) -> (B...)");
    assert_eq!(alias.generics.len(), 2);
    assert!(
        alias.generics.iter().all(|g| g.is_pack),
        "both A... and B... are packs"
    );
}

// ===========================================================================
// Regression: default ORDERING (#2) — no missing default after a default
// ===========================================================================

#[test]
fn generic_param_without_default_after_default_is_error() {
    // Once a parameter WITH a default has appeared, a later parameter WITHOUT a
    // default is illegal.
    let res = parse("type T<A = number, B> = A | B");
    assert!(
        res.has_errors(),
        "a param lacking a default after one with a default must error"
    );
    assert!(
        res.errors().any(|d| d.severity == Severity::Error
            && d.message
                .contains("must not be followed by one without a default")),
        "expected a default-ordering diagnostic, got: {:?}",
        res.diagnostics
    );
}

#[test]
fn generic_param_defaults_trailing_is_ok() {
    // The VALID form: a defaulted param followed by another defaulted param.
    let alias = only_alias("type T<A, B = number> = A | B");
    assert_eq!(alias.generics.len(), 2);
    assert!(alias.generics[0].default.is_none(), "A has no default");
    match &alias.generics[1].default {
        Some(GenericDefault::Type(def)) => assert_eq!(ref_name(def), "number"),
        other => panic!("expected B to default to number, got {other:?}"),
    }
}

#[test]
fn generic_default_ordering_only_enforced_with_defaults() {
    // In a funcbody generic list (no defaults permitted), a plain list of params
    // is fine and must NOT trip the default-ordering check.
    let stmt = only_stmt("local function f<A, B>(x: A, y: B) end");
    let lf = match stmt.kind {
        StatKind::LocalFunction(lf) => lf,
        other => panic!("expected LocalFunction, got {other:?}"),
    };
    assert_eq!(lf.body.generics.len(), 2);
    assert!(lf.body.generics.iter().all(|g| g.default.is_none()));
}

// ===========================================================================
// Regression: pack-default TYPE mismatch (#3) — default must be a type PACK
// ===========================================================================

#[test]
fn generic_pack_default_bare_type_is_error() {
    // A generic type-pack parameter default must be a TYPE PACK, not a plain
    // type: `T... = number` is illegal.
    let res = parse("type T<A... = number> = (A...) -> ()");
    assert!(
        res.has_errors(),
        "a bare-type default for a pack param must be an error"
    );
    assert!(
        res.errors().any(|d| d.severity == Severity::Error
            && d.message
                .contains("expected a type pack after `=` for a generic type pack parameter")),
        "expected a pack-default diagnostic, got: {:?}",
        res.diagnostics
    );
}

#[test]
fn generic_pack_default_paren_list_is_ok() {
    // The VALID form: a parenthesized type list default for a pack param.
    let alias = only_alias("type T<A... = (number, string)> = (A...) -> ()");
    assert_eq!(alias.generics.len(), 1);
    let g = &alias.generics[0];
    assert!(g.is_pack);
    match &g.default {
        Some(GenericDefault::Pack(pack)) => {
            assert_eq!(pack.types.len(), 2);
            assert_eq!(ref_name(&pack.types[0]), "number");
            assert_eq!(ref_name(&pack.types[1]), "string");
            assert!(pack.tail.is_none());
        }
        other => panic!("expected a Pack default, got {other:?}"),
    }
}

#[test]
fn generic_pack_default_variadic_and_generic_pack_are_ok() {
    // `...T` and `U...` default forms are real packs and must parse cleanly.
    let a = only_alias("type T<A... = ...number> = (A...) -> ()");
    match &a.generics[0].default {
        Some(GenericDefault::Pack(_)) => {}
        other => panic!("expected a Pack default for `...number`, got {other:?}"),
    }
    let b = only_alias("type T<U..., A... = U...> = (A...) -> ()");
    match &b.generics[1].default {
        Some(GenericDefault::Pack(pack)) => match pack.tail.as_ref().map(|t| &*t.kind) {
            Some(TypeKind::GenericPack(n)) => assert_eq!(n.text, "U"),
            other => panic!("expected GenericPack(U) tail, got {other:?}"),
        },
        other => panic!("expected a Pack default for `U...`, got {other:?}"),
    }
}
