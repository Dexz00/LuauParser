//! Integration tests for Luau **type annotations** and the type grammar.
//!
//! Covers: type annotations on locals / params / returns; primitive & reference
//! types; module-qualified references (`React.Element`); generic instantiation
//! (`Map<string, number>`); nested generics (`Foo<Bar<T>>`, two `>` tokens);
//! unions, intersections, optionals (`T?`, `T??`); function types (varargs,
//! return packs, generics); table types (props, arrays, indexers, read/write
//! access); `typeof(expr)`; and singleton string / boolean types.
//!
//! These tests assert on AST *structure*, not merely the absence of errors. A
//! failing test indicates a likely real parser bug — the assertions encode
//! spec-correct Luau behavior.

use luau_parser::ast::*;
use luau_parser::{parse, Severity, StringStyle};

// ===========================================================================
// Helpers
// ===========================================================================

/// Parse `src`, assert there are no error diagnostics, and return the chunk.
fn parse_ok(src: &str) -> Chunk {
    let result = parse(src);
    if result.has_errors() {
        let msgs: Vec<String> = result
            .errors()
            .map(|d| format!("  [{:?}] {} @ {}", d.severity, d.message, d.span))
            .collect();
        panic!(
            "expected no parse errors for source:\n{src}\nbut got:\n{}",
            msgs.join("\n")
        );
    }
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

/// Extract the `LocalStat` from a chunk whose only statement is a `local`.
fn local_of(chunk: &Chunk) -> &LocalStat {
    match &only_stmt(chunk).kind {
        StatKind::Local(l) => l,
        other => panic!("expected a local statement, got {other:?}"),
    }
}

/// Extract the type alias from a chunk whose only statement is `type NAME = ...`.
fn alias_of(chunk: &Chunk) -> &TypeAliasStat {
    match &only_stmt(chunk).kind {
        StatKind::TypeAlias(a) => a,
        other => panic!("expected a type alias statement, got {other:?}"),
    }
}

/// Parse `type X = <ty>` and return the right-hand-side type. The most direct
/// way to exercise an arbitrary type production in isolation.
fn parse_type_rhs(ty_src: &str) -> Type {
    let src = format!("type X = {ty_src}");
    let chunk = parse_ok(&src);
    alias_of(&chunk).ty.clone()
}

/// Assert a type is a simple reference `name` (no prefix, no args) and return it.
fn expect_simple_ref(ty: &Type) -> &TypeReference {
    match &*ty.kind {
        TypeKind::Reference(r) => {
            assert!(r.prefix.is_none(), "expected no module prefix on {ty:?}");
            assert!(r.args.is_empty(), "expected no generic args on {ty:?}");
            r
        }
        other => panic!("expected a reference type, got {other:?}"),
    }
}

/// Name of a plain reference type (no prefix/args).
fn ref_name(ty: &Type) -> &str {
    &expect_simple_ref(ty).name.text
}

// ===========================================================================
// Type annotations on locals
// ===========================================================================

#[test]
fn local_with_primitive_annotation() {
    let chunk = parse_ok("local x: number = 1");
    let local = local_of(&chunk);
    assert!(!local.is_const);
    assert_eq!(local.bindings.len(), 1);
    let binding = &local.bindings[0];
    assert_eq!(binding.name.text, "x");
    let ty = binding
        .ty
        .as_ref()
        .expect("binding should carry a type annotation");
    assert_eq!(ref_name(ty), "number");
    // The value is the number literal 1.
    assert_eq!(local.values.len(), 1);
    match &*local.values[0].kind {
        ExprKind::Number { value, .. } => assert_eq!(*value, 1.0),
        other => panic!("expected number value, got {other:?}"),
    }
}

#[test]
fn multiple_locals_mixed_annotations() {
    // Only some bindings annotated.
    let chunk = parse_ok("local a: string, b, c: boolean = \"hi\", 2, true");
    let local = local_of(&chunk);
    assert_eq!(local.bindings.len(), 3);
    assert_eq!(local.bindings[0].name.text, "a");
    assert_eq!(
        ref_name(local.bindings[0].ty.as_ref().expect("a: type")),
        "string"
    );
    assert_eq!(local.bindings[1].name.text, "b");
    assert!(
        local.bindings[1].ty.is_none(),
        "b should have no annotation"
    );
    assert_eq!(local.bindings[2].name.text, "c");
    assert_eq!(
        ref_name(local.bindings[2].ty.as_ref().expect("c: type")),
        "boolean"
    );
    assert_eq!(local.values.len(), 3);
}

#[test]
fn reference_type_to_user_name() {
    let ty = parse_type_rhs("MyClass");
    let r = expect_simple_ref(&ty);
    assert_eq!(r.name.text, "MyClass");
}

// ===========================================================================
// Module-qualified reference: React.Element
// ===========================================================================

#[test]
fn module_qualified_reference() {
    let ty = parse_type_rhs("React.Element");
    match &*ty.kind {
        TypeKind::Reference(r) => {
            let prefix = r
                .prefix
                .as_ref()
                .expect("React.Element should have a module prefix");
            assert_eq!(prefix.text, "React");
            assert_eq!(r.name.text, "Element");
            assert!(r.args.is_empty());
        }
        other => panic!("expected reference, got {other:?}"),
    }
}

#[test]
fn module_qualified_generic_reference() {
    // React.Component<Props> — prefix + generic args together.
    let ty = parse_type_rhs("React.Component<Props>");
    match &*ty.kind {
        TypeKind::Reference(r) => {
            assert_eq!(r.prefix.as_ref().expect("prefix").text, "React");
            assert_eq!(r.name.text, "Component");
            assert_eq!(r.args.len(), 1);
            assert_eq!(ref_name(&r.args[0]), "Props");
        }
        other => panic!("expected reference, got {other:?}"),
    }
}

// ===========================================================================
// Generic instantiation: Map<string, number>
// ===========================================================================

#[test]
fn generic_instantiation_two_args() {
    let ty = parse_type_rhs("Map<string, number>");
    match &*ty.kind {
        TypeKind::Reference(r) => {
            assert!(r.prefix.is_none());
            assert_eq!(r.name.text, "Map");
            assert_eq!(r.args.len(), 2, "Map<string, number> should have two args");
            assert_eq!(ref_name(&r.args[0]), "string");
            assert_eq!(ref_name(&r.args[1]), "number");
        }
        other => panic!("expected reference, got {other:?}"),
    }
}

#[test]
fn generic_instantiation_single_arg() {
    let ty = parse_type_rhs("Array<number>");
    match &*ty.kind {
        TypeKind::Reference(r) => {
            assert_eq!(r.name.text, "Array");
            assert_eq!(r.args.len(), 1);
            assert_eq!(ref_name(&r.args[0]), "number");
        }
        other => panic!("expected reference, got {other:?}"),
    }
}

// ===========================================================================
// Nested generics: Foo<Bar<T>>  (the two `>>` tokens)
// ===========================================================================

#[test]
fn nested_generics_double_close() {
    // Two consecutive `>` chars must each close one generic list; the lexer
    // would produce `Ge`/`Gt` ambiguity if naive, so this is a key test.
    let ty = parse_type_rhs("Foo<Bar<T>>");
    match &*ty.kind {
        TypeKind::Reference(foo) => {
            assert_eq!(foo.name.text, "Foo");
            assert_eq!(foo.args.len(), 1);
            match &*foo.args[0].kind {
                TypeKind::Reference(bar) => {
                    assert_eq!(bar.name.text, "Bar");
                    assert_eq!(bar.args.len(), 1);
                    assert_eq!(ref_name(&bar.args[0]), "T");
                }
                other => panic!("expected inner Bar<T>, got {other:?}"),
            }
        }
        other => panic!("expected outer Foo, got {other:?}"),
    }
}

#[test]
fn triple_nested_generics() {
    // Three closing `>` in a row: A<B<C<D>>>.
    let ty = parse_type_rhs("A<B<C<D>>>");
    let a = match &*ty.kind {
        TypeKind::Reference(r) => r,
        other => panic!("expected A, got {other:?}"),
    };
    assert_eq!(a.name.text, "A");
    assert_eq!(a.args.len(), 1);
    let b = match &*a.args[0].kind {
        TypeKind::Reference(r) => r,
        other => panic!("expected B, got {other:?}"),
    };
    assert_eq!(b.name.text, "B");
    assert_eq!(b.args.len(), 1);
    let c = match &*b.args[0].kind {
        TypeKind::Reference(r) => r,
        other => panic!("expected C, got {other:?}"),
    };
    assert_eq!(c.name.text, "C");
    assert_eq!(c.args.len(), 1);
    assert_eq!(ref_name(&c.args[0]), "D");
}

#[test]
fn nested_generic_with_two_args_each() {
    // Map<string, Array<number>>  — inner generic as the second arg.
    let ty = parse_type_rhs("Map<string, Array<number>>");
    let m = match &*ty.kind {
        TypeKind::Reference(r) => r,
        other => panic!("expected Map, got {other:?}"),
    };
    assert_eq!(m.name.text, "Map");
    assert_eq!(m.args.len(), 2);
    assert_eq!(ref_name(&m.args[0]), "string");
    let inner = match &*m.args[1].kind {
        TypeKind::Reference(r) => r,
        other => panic!("expected inner Array, got {other:?}"),
    };
    assert_eq!(inner.name.text, "Array");
    assert_eq!(inner.args.len(), 1);
    assert_eq!(ref_name(&inner.args[0]), "number");
}

// ===========================================================================
// Union: A | B | C
// ===========================================================================

#[test]
fn union_three_members_flattened() {
    let ty = parse_type_rhs("A | B | C");
    match &*ty.kind {
        TypeKind::Union(members) => {
            assert_eq!(members.len(), 3, "A | B | C should flatten to 3 members");
            assert_eq!(ref_name(&members[0]), "A");
            assert_eq!(ref_name(&members[1]), "B");
            assert_eq!(ref_name(&members[2]), "C");
        }
        other => panic!("expected a union, got {other:?}"),
    }
}

#[test]
fn union_of_primitive_and_nil() {
    let ty = parse_type_rhs("string | nil");
    match &*ty.kind {
        TypeKind::Union(members) => {
            assert_eq!(members.len(), 2);
            assert_eq!(ref_name(&members[0]), "string");
            assert!(
                matches!(&*members[1].kind, TypeKind::Nil),
                "second member should be nil"
            );
        }
        other => panic!("expected a union, got {other:?}"),
    }
}

#[test]
fn union_leading_pipe() {
    // The grammar permits a leading `|`: `| A | B`.
    let ty = parse_type_rhs("| A | B");
    match &*ty.kind {
        TypeKind::Union(members) => {
            assert_eq!(members.len(), 2);
            assert_eq!(ref_name(&members[0]), "A");
            assert_eq!(ref_name(&members[1]), "B");
        }
        other => panic!("expected a union, got {other:?}"),
    }
}

// ===========================================================================
// Intersection: A & B
// ===========================================================================

#[test]
fn intersection_two_members() {
    let ty = parse_type_rhs("A & B");
    match &*ty.kind {
        TypeKind::Intersection(members) => {
            assert_eq!(members.len(), 2);
            assert_eq!(ref_name(&members[0]), "A");
            assert_eq!(ref_name(&members[1]), "B");
        }
        other => panic!("expected an intersection, got {other:?}"),
    }
}

#[test]
fn intersection_three_members_flattened() {
    let ty = parse_type_rhs("A & B & C");
    match &*ty.kind {
        TypeKind::Intersection(members) => {
            assert_eq!(members.len(), 3);
            assert_eq!(ref_name(&members[0]), "A");
            assert_eq!(ref_name(&members[1]), "B");
            assert_eq!(ref_name(&members[2]), "C");
        }
        other => panic!("expected an intersection, got {other:?}"),
    }
}

// ===========================================================================
// Optional: T?  and  T??
// ===========================================================================

#[test]
fn optional_single() {
    let ty = parse_type_rhs("number?");
    match &*ty.kind {
        TypeKind::Optional(inner) => assert_eq!(ref_name(inner), "number"),
        other => panic!("expected optional, got {other:?}"),
    }
}

#[test]
fn optional_double() {
    // T?? nests as ((T?)?).
    let ty = parse_type_rhs("number??");
    match &*ty.kind {
        TypeKind::Optional(inner1) => match &*inner1.kind {
            TypeKind::Optional(inner2) => assert_eq!(ref_name(inner2), "number"),
            other => panic!("expected inner optional, got {other:?}"),
        },
        other => panic!("expected outer optional, got {other:?}"),
    }
}

#[test]
fn optional_member_in_union() {
    // `A? | B` — the `?` binds to A only, not to the whole union.
    let ty = parse_type_rhs("A? | B");
    match &*ty.kind {
        TypeKind::Union(members) => {
            assert_eq!(members.len(), 2);
            match &*members[0].kind {
                TypeKind::Optional(inner) => assert_eq!(ref_name(inner), "A"),
                other => panic!("expected A? optional, got {other:?}"),
            }
            assert_eq!(ref_name(&members[1]), "B");
        }
        other => panic!("expected union, got {other:?}"),
    }
}

// ===========================================================================
// Function types
// ===========================================================================

#[test]
fn function_type_simple() {
    // (number) -> string
    let ty = parse_type_rhs("(number) -> string");
    match &*ty.kind {
        TypeKind::Function(f) => {
            assert!(f.generics.is_empty());
            assert_eq!(f.params.len(), 1);
            assert!(f.params[0].name.is_none(), "param should be unnamed");
            assert_eq!(ref_name(&f.params[0].ty), "number");
            assert!(f.vararg.is_none());
            assert_eq!(ref_name(&f.return_type), "string");
        }
        other => panic!("expected function type, got {other:?}"),
    }
}

#[test]
fn function_type_named_param() {
    // (a: number) -> string
    let ty = parse_type_rhs("(a: number) -> string");
    match &*ty.kind {
        TypeKind::Function(f) => {
            assert_eq!(f.params.len(), 1);
            let name = f.params[0].name.as_ref().expect("param should be named");
            assert_eq!(name.text, "a");
            assert_eq!(ref_name(&f.params[0].ty), "number");
            assert_eq!(ref_name(&f.return_type), "string");
        }
        other => panic!("expected function type, got {other:?}"),
    }
}

#[test]
fn function_type_no_params() {
    // () -> () : empty params, empty return pack.
    let ty = parse_type_rhs("() -> ()");
    match &*ty.kind {
        TypeKind::Function(f) => {
            assert!(f.params.is_empty(), "() should have no params");
            assert!(f.vararg.is_none());
            match &*f.return_type.kind {
                TypeKind::Pack(p) => {
                    assert!(p.types.is_empty(), "() return pack should be empty");
                    assert!(p.tail.is_none());
                }
                other => panic!("expected empty return pack, got {other:?}"),
            }
        }
        other => panic!("expected function type, got {other:?}"),
    }
}

#[test]
fn function_type_generic() {
    // <T>(T) -> T
    let ty = parse_type_rhs("<T>(T) -> T");
    match &*ty.kind {
        TypeKind::Function(f) => {
            assert_eq!(f.generics.len(), 1, "should have one generic parameter");
            assert_eq!(f.generics[0].name.text, "T");
            assert!(!f.generics[0].is_pack);
            assert!(f.generics[0].default.is_none());
            assert_eq!(f.params.len(), 1);
            assert_eq!(ref_name(&f.params[0].ty), "T");
            assert_eq!(ref_name(&f.return_type), "T");
        }
        other => panic!("expected function type, got {other:?}"),
    }
}

#[test]
fn function_type_varargs() {
    // (...number) -> () : variadic params.
    let ty = parse_type_rhs("(...number) -> ()");
    match &*ty.kind {
        TypeKind::Function(f) => {
            assert!(f.params.is_empty(), "all params are in the vararg");
            let vararg = f.vararg.as_ref().expect("should have a vararg");
            match &*vararg.kind {
                TypeKind::Variadic(inner) => assert_eq!(ref_name(inner), "number"),
                other => panic!("expected variadic vararg, got {other:?}"),
            }
        }
        other => panic!("expected function type, got {other:?}"),
    }
}

#[test]
fn function_type_param_plus_varargs() {
    // (string, ...number) -> boolean
    let ty = parse_type_rhs("(string, ...number) -> boolean");
    match &*ty.kind {
        TypeKind::Function(f) => {
            assert_eq!(f.params.len(), 1);
            assert_eq!(ref_name(&f.params[0].ty), "string");
            let vararg = f.vararg.as_ref().expect("trailing vararg");
            match &*vararg.kind {
                TypeKind::Variadic(inner) => assert_eq!(ref_name(inner), "number"),
                other => panic!("expected variadic, got {other:?}"),
            }
            assert_eq!(ref_name(&f.return_type), "boolean");
        }
        other => panic!("expected function type, got {other:?}"),
    }
}

#[test]
fn function_type_return_pack() {
    // () -> (number, string) : multi-value return pack.
    let ty = parse_type_rhs("() -> (number, string)");
    match &*ty.kind {
        TypeKind::Function(f) => {
            assert!(f.params.is_empty());
            match &*f.return_type.kind {
                TypeKind::Pack(p) => {
                    assert_eq!(p.types.len(), 2, "return pack should have two types");
                    assert_eq!(ref_name(&p.types[0]), "number");
                    assert_eq!(ref_name(&p.types[1]), "string");
                    assert!(p.tail.is_none());
                }
                other => panic!("expected return pack, got {other:?}"),
            }
        }
        other => panic!("expected function type, got {other:?}"),
    }
}

#[test]
fn function_type_curried_return() {
    // (number) -> (string) -> boolean : right-associative arrow.
    let ty = parse_type_rhs("(number) -> (string) -> boolean");
    match &*ty.kind {
        TypeKind::Function(outer) => {
            assert_eq!(ref_name(&outer.params[0].ty), "number");
            // The return type is itself a function type.
            match &*outer.return_type.kind {
                TypeKind::Function(inner) => {
                    assert_eq!(inner.params.len(), 1);
                    assert_eq!(ref_name(&inner.params[0].ty), "string");
                    assert_eq!(ref_name(&inner.return_type), "boolean");
                }
                other => panic!("expected inner function type as return, got {other:?}"),
            }
        }
        other => panic!("expected outer function type, got {other:?}"),
    }
}

// ===========================================================================
// Table types
// ===========================================================================

#[test]
fn table_type_with_props() {
    // { x: number, y: number }
    let ty = parse_type_rhs("{ x: number, y: number }");
    match &*ty.kind {
        TypeKind::Table(t) => {
            assert!(t.array.is_none());
            assert!(t.indexer.is_none());
            assert_eq!(t.props.len(), 2);
            assert_eq!(t.props[0].name.text, "x");
            assert!(t.props[0].access.is_none());
            assert_eq!(ref_name(&t.props[0].ty), "number");
            assert_eq!(t.props[1].name.text, "y");
            assert_eq!(ref_name(&t.props[1].ty), "number");
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn table_type_array_shorthand() {
    // { number } : array shorthand.
    let ty = parse_type_rhs("{ number }");
    match &*ty.kind {
        TypeKind::Table(t) => {
            assert!(t.props.is_empty(), "array shorthand has no named props");
            assert!(t.indexer.is_none());
            let elem = t.array.as_ref().expect("array element type");
            assert_eq!(ref_name(elem), "number");
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn table_type_indexer() {
    // { [string]: any }
    let ty = parse_type_rhs("{ [string]: any }");
    match &*ty.kind {
        TypeKind::Table(t) => {
            assert!(t.props.is_empty());
            assert!(t.array.is_none());
            let idx = t.indexer.as_ref().expect("indexer");
            assert!(idx.access.is_none());
            assert_eq!(ref_name(&idx.key), "string");
            assert_eq!(ref_name(&idx.value), "any");
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn table_type_read_write_modifiers() {
    // { read x: T, write y: U }
    let ty = parse_type_rhs("{ read x: T, write y: U }");
    match &*ty.kind {
        TypeKind::Table(t) => {
            assert_eq!(t.props.len(), 2);
            assert_eq!(t.props[0].name.text, "x");
            assert_eq!(
                t.props[0].access,
                Some(Access::Read),
                "x should be read-only"
            );
            assert_eq!(ref_name(&t.props[0].ty), "T");
            assert_eq!(t.props[1].name.text, "y");
            assert_eq!(
                t.props[1].access,
                Some(Access::Write),
                "y should be write-only"
            );
            assert_eq!(ref_name(&t.props[1].ty), "U");
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn table_type_read_indexer() {
    // { read [string]: number } : read modifier on an indexer.
    let ty = parse_type_rhs("{ read [string]: number }");
    match &*ty.kind {
        TypeKind::Table(t) => {
            let idx = t.indexer.as_ref().expect("indexer");
            assert_eq!(
                idx.access,
                Some(Access::Read),
                "indexer should be read-only"
            );
            assert_eq!(ref_name(&idx.key), "string");
            assert_eq!(ref_name(&idx.value), "number");
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn table_type_prop_named_read_is_property() {
    // `read` used as a plain property name (followed directly by `:`).
    // Per the parser contract this is the property *named* "read", not a modifier.
    let ty = parse_type_rhs("{ read: number }");
    match &*ty.kind {
        TypeKind::Table(t) => {
            assert_eq!(t.props.len(), 1);
            assert_eq!(t.props[0].name.text, "read");
            assert!(
                t.props[0].access.is_none(),
                "bare `read:` is a property name, not an access modifier"
            );
            assert_eq!(ref_name(&t.props[0].ty), "number");
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn table_type_mixed_props_and_indexer() {
    // { name: string, [number]: boolean }
    let ty = parse_type_rhs("{ name: string, [number]: boolean }");
    match &*ty.kind {
        TypeKind::Table(t) => {
            assert_eq!(t.props.len(), 1);
            assert_eq!(t.props[0].name.text, "name");
            assert_eq!(ref_name(&t.props[0].ty), "string");
            let idx = t.indexer.as_ref().expect("indexer");
            assert_eq!(ref_name(&idx.key), "number");
            assert_eq!(ref_name(&idx.value), "boolean");
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn table_type_empty() {
    let ty = parse_type_rhs("{}");
    match &*ty.kind {
        TypeKind::Table(t) => {
            assert!(t.props.is_empty());
            assert!(t.indexer.is_none());
            assert!(t.array.is_none());
        }
        other => panic!("expected empty table type, got {other:?}"),
    }
}

// ===========================================================================
// typeof(expr)
// ===========================================================================

#[test]
fn typeof_simple_expr() {
    let ty = parse_type_rhs("typeof(x)");
    match &*ty.kind {
        TypeKind::Typeof(expr) => match &*expr.kind {
            ExprKind::Name(n) => assert_eq!(n.text, "x"),
            other => panic!("expected name expr inside typeof, got {other:?}"),
        },
        other => panic!("expected typeof type, got {other:?}"),
    }
}

#[test]
fn typeof_complex_expr() {
    // typeof(a.b.c) : the inner expression is a field-access chain.
    let ty = parse_type_rhs("typeof(a.b.c)");
    match &*ty.kind {
        TypeKind::Typeof(expr) => match &*expr.kind {
            ExprKind::Field(outer) => {
                assert_eq!(outer.name.text, "c");
                match &*outer.object.kind {
                    ExprKind::Field(mid) => {
                        assert_eq!(mid.name.text, "b");
                        match &*mid.object.kind {
                            ExprKind::Name(n) => assert_eq!(n.text, "a"),
                            other => panic!("expected base name a, got {other:?}"),
                        }
                    }
                    other => panic!("expected mid field b, got {other:?}"),
                }
            }
            other => panic!("expected field chain inside typeof, got {other:?}"),
        },
        other => panic!("expected typeof type, got {other:?}"),
    }
}

// ===========================================================================
// Singleton types: string literal & booleans
// ===========================================================================

#[test]
fn singleton_string_double_quoted() {
    let ty = parse_type_rhs("\"literal\"");
    match &*ty.kind {
        TypeKind::String(s) => {
            assert_eq!(s.value, "literal");
            assert_eq!(s.style, StringStyle::Double);
        }
        other => panic!("expected singleton string type, got {other:?}"),
    }
}

#[test]
fn singleton_string_single_quoted() {
    let ty = parse_type_rhs("'on'");
    match &*ty.kind {
        TypeKind::String(s) => {
            assert_eq!(s.value, "on");
            assert_eq!(s.style, StringStyle::Single);
        }
        other => panic!("expected singleton string type, got {other:?}"),
    }
}

#[test]
fn singleton_string_union() {
    // A common Luau idiom: a closed set of string singletons.
    let ty = parse_type_rhs("\"red\" | \"green\" | \"blue\"");
    match &*ty.kind {
        TypeKind::Union(members) => {
            assert_eq!(members.len(), 3);
            let expected = ["red", "green", "blue"];
            for (m, exp) in members.iter().zip(expected) {
                match &*m.kind {
                    TypeKind::String(s) => assert_eq!(s.value, exp),
                    other => panic!("expected singleton string, got {other:?}"),
                }
            }
        }
        other => panic!("expected union of string singletons, got {other:?}"),
    }
}

#[test]
fn singleton_bool_true() {
    let ty = parse_type_rhs("true");
    match &*ty.kind {
        TypeKind::Bool(b) => assert!(*b, "should be the singleton `true` type"),
        other => panic!("expected bool singleton, got {other:?}"),
    }
}

#[test]
fn singleton_bool_false() {
    let ty = parse_type_rhs("false");
    match &*ty.kind {
        TypeKind::Bool(b) => assert!(!*b, "should be the singleton `false` type"),
        other => panic!("expected bool singleton, got {other:?}"),
    }
}

#[test]
fn nil_type() {
    let ty = parse_type_rhs("nil");
    assert!(
        matches!(&*ty.kind, TypeKind::Nil),
        "expected nil type, got {ty:?}"
    );
}

// ===========================================================================
// Type annotations on params / returns of real functions
// ===========================================================================

#[test]
fn function_decl_param_and_return_annotations() {
    let chunk = parse_ok("local function f(a: number, b: string): boolean return true end");
    let lf = match &only_stmt(&chunk).kind {
        StatKind::LocalFunction(lf) => lf,
        other => panic!("expected local function, got {other:?}"),
    };
    assert_eq!(lf.name.text, "f");
    let body = &lf.body;
    assert_eq!(body.params.len(), 2);
    assert_eq!(body.params[0].name.text, "a");
    assert_eq!(
        ref_name(body.params[0].ty.as_ref().expect("a: type")),
        "number"
    );
    assert_eq!(body.params[1].name.text, "b");
    assert_eq!(
        ref_name(body.params[1].ty.as_ref().expect("b: type")),
        "string"
    );
    let ret = body.return_type.as_ref().expect("return type");
    assert_eq!(ref_name(ret), "boolean");
}

#[test]
fn function_return_pack_annotation() {
    let chunk = parse_ok("local function f(): (number, string) return 1, \"a\" end");
    let lf = match &only_stmt(&chunk).kind {
        StatKind::LocalFunction(lf) => lf,
        other => panic!("expected local function, got {other:?}"),
    };
    let ret = lf.body.return_type.as_ref().expect("return type");
    match &*ret.kind {
        TypeKind::Pack(p) => {
            assert_eq!(p.types.len(), 2);
            assert_eq!(ref_name(&p.types[0]), "number");
            assert_eq!(ref_name(&p.types[1]), "string");
        }
        other => panic!("expected return pack, got {other:?}"),
    }
}

#[test]
fn function_vararg_typed_annotation() {
    // local function f(...: number) — typed vararg parameter.
    let chunk = parse_ok("local function f(...: number) end");
    let lf = match &only_stmt(&chunk).kind {
        StatKind::LocalFunction(lf) => lf,
        other => panic!("expected local function, got {other:?}"),
    };
    assert!(lf.body.params.is_empty());
    let vararg = lf.body.vararg.as_ref().expect("vararg");
    let ty = vararg.ty.as_ref().expect("vararg type annotation");
    assert_eq!(ref_name(ty), "number");
}

// ===========================================================================
// Type alias structure (generics, exports)
// ===========================================================================

#[test]
fn type_alias_with_generics() {
    let chunk = parse_ok("type Pair<A, B> = { first: A, second: B }");
    let alias = alias_of(&chunk);
    assert!(!alias.export);
    assert_eq!(alias.name.text, "Pair");
    assert_eq!(alias.generics.len(), 2);
    assert_eq!(alias.generics[0].name.text, "A");
    assert!(!alias.generics[0].is_pack);
    assert_eq!(alias.generics[1].name.text, "B");
    match &*alias.ty.kind {
        TypeKind::Table(t) => {
            assert_eq!(t.props.len(), 2);
            assert_eq!(t.props[0].name.text, "first");
            assert_eq!(ref_name(&t.props[0].ty), "A");
            assert_eq!(t.props[1].name.text, "second");
            assert_eq!(ref_name(&t.props[1].ty), "B");
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn exported_type_alias() {
    let chunk = parse_ok("export type ID = number");
    let alias = alias_of(&chunk);
    assert!(alias.export, "alias should be marked exported");
    assert_eq!(alias.name.text, "ID");
    assert_eq!(ref_name(&alias.ty), "number");
}

#[test]
fn type_alias_generic_pack_param() {
    // type F<T...> = (T...) -> () — a generic type-pack parameter.
    let chunk = parse_ok("type F<T...> = (T...) -> ()");
    let alias = alias_of(&chunk);
    assert_eq!(alias.generics.len(), 1);
    assert_eq!(alias.generics[0].name.text, "T");
    assert!(alias.generics[0].is_pack, "T... should be a pack parameter");
    match &*alias.ty.kind {
        TypeKind::Function(f) => {
            assert!(f.params.is_empty());
            let vararg = f.vararg.as_ref().expect("generic-pack vararg tail");
            match &*vararg.kind {
                TypeKind::GenericPack(n) => assert_eq!(n.text, "T"),
                other => panic!("expected generic pack T..., got {other:?}"),
            }
        }
        other => panic!("expected function type, got {other:?}"),
    }
}

// ===========================================================================
// Parenthesized type & combined precedence
// ===========================================================================

#[test]
fn parenthesized_type() {
    // (number) — a single unnamed parenthesized type (NOT a function/pack).
    let ty = parse_type_rhs("(number)");
    match &*ty.kind {
        TypeKind::Paren(inner) => assert_eq!(ref_name(inner), "number"),
        other => panic!("expected parenthesized type, got {other:?}"),
    }
}

#[test]
fn union_with_parenthesized_function() {
    // ((number) -> string) | nil
    // The `?`/`|` must not be swallowed by the function type's return.
    let ty = parse_type_rhs("((number) -> string) | nil");
    match &*ty.kind {
        TypeKind::Union(members) => {
            assert_eq!(members.len(), 2);
            match &*members[0].kind {
                TypeKind::Paren(inner) => {
                    assert!(
                        matches!(&*inner.kind, TypeKind::Function(_)),
                        "first member should be a parenthesized function type, got {inner:?}"
                    );
                }
                other => panic!("expected parenthesized function, got {other:?}"),
            }
            assert!(matches!(&*members[1].kind, TypeKind::Nil));
        }
        other => panic!("expected union, got {other:?}"),
    }
}

#[test]
fn optional_table_type() {
    // { x: number }? — optional table.
    let ty = parse_type_rhs("{ x: number }?");
    match &*ty.kind {
        TypeKind::Optional(inner) => match &*inner.kind {
            TypeKind::Table(t) => {
                assert_eq!(t.props.len(), 1);
                assert_eq!(t.props[0].name.text, "x");
            }
            other => panic!("expected table inside optional, got {other:?}"),
        },
        other => panic!("expected optional, got {other:?}"),
    }
}

// ===========================================================================
// Span sanity
// ===========================================================================

#[test]
fn annotation_span_points_at_type_text() {
    // Verify the type annotation's span slices to the exact type text.
    let src = "local x: number = 1";
    let result = parse(src);
    assert!(
        !result.has_errors(),
        "unexpected errors: {:?}",
        result.diagnostics
    );
    let local = match &result.chunk.block.stmts[0].kind {
        StatKind::Local(l) => l,
        other => panic!("expected local, got {other:?}"),
    };
    let ty = local.bindings[0].ty.as_ref().expect("type");
    assert_eq!(
        ty.span.slice(src),
        "number",
        "type span should cover exactly `number`"
    );
    // Line/column are 1-based; `number` starts at column 10 (after "local x: ").
    assert_eq!(ty.span.start.line, 1);
    assert_eq!(ty.span.start.column, 10);
}

#[test]
fn singleton_string_type_no_diagnostics_and_decoded() {
    // A singleton string with an escape must be decoded by the lexer.
    let src = r#"type S = "a\tb""#;
    let result = parse(src);
    assert!(
        !result
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error),
        "unexpected errors: {:?}",
        result.diagnostics
    );
    let alias = match &result.chunk.block.stmts[0].kind {
        StatKind::TypeAlias(a) => a,
        other => panic!("expected type alias, got {other:?}"),
    };
    match &*alias.ty.kind {
        TypeKind::String(s) => assert_eq!(s.value, "a\tb", "escape should be decoded"),
        other => panic!("expected singleton string, got {other:?}"),
    }
}

// ===========================================================================
// Regression: mixing union `|` and intersection `&` is forbidden (#4)
// ===========================================================================

/// Assert that `ty_src` (used as `type X = <ty_src>`) yields the mixing
/// diagnostic.
fn assert_mixes(ty_src: &str) {
    let src = format!("type X = {ty_src}");
    let res = parse(&src);
    assert!(
        res.has_errors(),
        "expected mixing union/intersection to error for `{ty_src}`"
    );
    assert!(
        res.errors().any(|d| d.severity == Severity::Error
            && d.message
                .contains("mixing union and intersection types is not allowed")),
        "expected a 'mixing union and intersection' diagnostic for `{ty_src}`, got: {:?}",
        res.diagnostics
    );
}

#[test]
fn mixing_pipe_then_amp_is_error() {
    // `A | B & C` mixes `|` and `&` at the same level.
    assert_mixes("A | B & C");
}

#[test]
fn mixing_amp_then_pipe_is_error() {
    // `A & B | C` mixes `&` and `|` at the same level.
    assert_mixes("A & B | C");
}

#[test]
fn mixing_optional_sugar_then_amp_is_error() {
    // The `?` optional sugar is itself a union, so `A? & B` is a mix.
    assert_mixes("A? & B");
}

#[test]
fn mixing_amp_then_optional_sugar_is_error() {
    // A member-level `?` on the right-hand side of an `&` is also a mix.
    assert_mixes("A & B?");
}

#[test]
fn pure_union_with_optional_members_is_ok() {
    // `A? | B` is a pure union (the `?` is a union indicator, no `&`): no error.
    let ty = parse_type_rhs("A? | B");
    match &*ty.kind {
        TypeKind::Union(members) => {
            assert_eq!(members.len(), 2);
            assert!(
                matches!(&*members[0].kind, TypeKind::Optional(_)),
                "first member is A?"
            );
            assert_eq!(ref_name(&members[1]), "B");
        }
        other => panic!("expected a union, got {other:?}"),
    }
}

#[test]
fn parenthesized_disambiguation_of_mix_is_ok() {
    // Wrapping in parentheses resolves the ambiguity: `(A | B) & C` is a clean
    // intersection of a parenthesized union and `C`.
    let ty = parse_type_rhs("(A | B) & C");
    match &*ty.kind {
        TypeKind::Intersection(members) => {
            assert_eq!(members.len(), 2);
            match &*members[0].kind {
                TypeKind::Paren(inner) => {
                    assert!(
                        matches!(&*inner.kind, TypeKind::Union(_)),
                        "first member is (A | B)"
                    );
                }
                other => panic!("expected a parenthesized union, got {other:?}"),
            }
            assert_eq!(ref_name(&members[1]), "C");
        }
        other => panic!("expected an intersection, got {other:?}"),
    }
}

#[test]
fn parenthesized_optional_intersection_is_ok() {
    // `(A & B)?` is the optional of a parenthesized intersection — no mix.
    let ty = parse_type_rhs("(A & B)?");
    match &*ty.kind {
        TypeKind::Optional(inner) => match &*inner.kind {
            TypeKind::Paren(p) => {
                assert!(
                    matches!(&*p.kind, TypeKind::Intersection(_)),
                    "inner is (A & B)"
                );
            }
            other => panic!("expected a parenthesized intersection, got {other:?}"),
        },
        other => panic!("expected an optional, got {other:?}"),
    }
}

// ===========================================================================
// Regression: a bare type pack is illegal in an ordinary Type position (#5)
// ===========================================================================

/// Assert that `ty_src` (used as `type X = <ty_src>`) yields the bare-pack
/// diagnostic.
fn assert_bare_pack_rejected(ty_src: &str) {
    let src = format!("type X = {ty_src}");
    let res = parse(&src);
    assert!(
        res.has_errors(),
        "expected a bare type pack to error for `{ty_src}`"
    );
    assert!(
        res.errors().any(|d| d.severity == Severity::Error
            && d.message.contains("a type pack is not allowed here")),
        "expected a 'type pack is not allowed here' diagnostic for `{ty_src}`, got: {:?}",
        res.diagnostics
    );
}

#[test]
fn bare_multi_element_pack_in_type_position_is_error() {
    // `type T = (number, string)` — a multi-element pack with no `->` is illegal
    // as an alias body.
    assert_bare_pack_rejected("(number, string)");
}

#[test]
fn bare_empty_pack_in_type_position_is_error() {
    // `type T = ()` — the empty pack is illegal outside a pack position.
    assert_bare_pack_rejected("()");
}

#[test]
fn bare_variadic_pack_in_type_position_is_error() {
    // `type T = (...number)` — a parenthesized variadic pack is illegal here.
    assert_bare_pack_rejected("(...number)");
}

#[test]
fn paren_single_type_is_still_ok() {
    // `(T)` (a single, unnamed parenthesized type) is NOT a pack and stays valid.
    let ty = parse_type_rhs("(number)");
    match &*ty.kind {
        TypeKind::Paren(inner) => assert_eq!(ref_name(inner), "number"),
        other => panic!("expected a parenthesized type, got {other:?}"),
    }
}

#[test]
fn pack_in_type_argument_position_still_ok() {
    // A bare pack is allowed as a generic ARGUMENT: `Foo<(A, B)>`.
    let ty = parse_type_rhs("Foo<(A, B)>");
    match &*ty.kind {
        TypeKind::Reference(r) => {
            assert_eq!(r.name.text, "Foo");
            assert_eq!(r.args.len(), 1);
            match &*r.args[0].kind {
                TypeKind::Pack(p) => {
                    assert_eq!(p.types.len(), 2);
                    assert_eq!(ref_name(&p.types[0]), "A");
                    assert_eq!(ref_name(&p.types[1]), "B");
                }
                other => panic!("expected a type pack argument, got {other:?}"),
            }
        }
        other => panic!("expected a reference type, got {other:?}"),
    }
}

#[test]
fn pack_in_return_position_still_ok() {
    // A bare pack is allowed as a `-> ReturnType`: `() -> (number, string)`.
    let ty = parse_type_rhs("() -> (number, string)");
    match &*ty.kind {
        TypeKind::Function(f) => match &*f.return_type.kind {
            TypeKind::Pack(p) => {
                assert_eq!(p.types.len(), 2);
                assert_eq!(ref_name(&p.types[0]), "number");
                assert_eq!(ref_name(&p.types[1]), "string");
            }
            other => panic!("expected a return pack, got {other:?}"),
        },
        other => panic!("expected a function type, got {other:?}"),
    }
}

#[test]
fn empty_pack_in_return_position_still_ok() {
    // The empty pack `()` is valid as a return type: `() -> ()`.
    let ty = parse_type_rhs("() -> ()");
    match &*ty.kind {
        TypeKind::Function(f) => match &*f.return_type.kind {
            TypeKind::Pack(p) => {
                assert!(p.types.is_empty());
                assert!(p.tail.is_none());
            }
            other => panic!("expected an empty return pack, got {other:?}"),
        },
        other => panic!("expected a function type, got {other:?}"),
    }
}
