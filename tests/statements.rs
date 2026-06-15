//! Integration tests for Luau STATEMENT parsing.
//!
//! These tests assert on AST structure (statement/expr kinds, field values,
//! operator kinds, names, decoded values, spans) per the official Luau grammar
//! (<https://luau.org/grammar>). They are intentionally strict: a failure
//! likely indicates a real parser bug rather than a test that needs weakening.

use luau_parser::ast::*;
use luau_parser::parse;

// ===========================================================================
// Helpers
// ===========================================================================

/// Parse `src`, assert there are no error diagnostics, and return the chunk.
fn parse_ok(src: &str) -> Chunk {
    let result = parse(src);
    if result.has_errors() {
        let msgs: Vec<String> = result
            .errors()
            .map(|d| {
                format!(
                    "  [{:?}] {} @ {}:{}",
                    d.severity, d.message, d.span.start.line, d.span.start.column
                )
            })
            .collect();
        panic!(
            "expected no parse errors for source:\n{src}\nbut got:\n{}",
            msgs.join("\n")
        );
    }
    result.chunk
}

/// Parse `src` and return the (possibly partial) chunk plus whether it errored.
fn parse_any(src: &str) -> (Chunk, bool) {
    let result = parse(src);
    (result.chunk.clone(), result.has_errors())
}

/// Return the statements of a chunk parsed with `parse_ok`.
fn stmts(src: &str) -> Vec<Stat> {
    parse_ok(src).block.stmts
}

/// Parse `src`, assert exactly one statement, and return it.
fn only_stmt(src: &str) -> Stat {
    let s = stmts(src);
    assert_eq!(
        s.len(),
        1,
        "expected exactly 1 statement in `{src}`, got {}",
        s.len()
    );
    s.into_iter().next().unwrap()
}

/// Assert a binding has the given name and no type annotation.
fn assert_plain_binding(b: &Binding, name: &str) {
    assert_eq!(b.name.text, name, "binding name mismatch");
    assert!(
        b.ty.is_none(),
        "expected binding `{name}` to have no type annotation"
    );
}

/// Extract a `Name` expr's text or panic.
fn expect_name(e: &Expr) -> &str {
    match &*e.kind {
        ExprKind::Name(n) => &n.text,
        other => panic!("expected Name expr, got {other:?}"),
    }
}

/// Extract a number literal's decoded value or panic.
fn expect_number(e: &Expr) -> f64 {
    match &*e.kind {
        ExprKind::Number { value, .. } => *value,
        other => panic!("expected Number expr, got {other:?}"),
    }
}

// ===========================================================================
// local: single / multi, with / without initializers
// ===========================================================================

#[test]
fn local_single_no_init() {
    let st = only_stmt("local x");
    match &st.kind {
        StatKind::Local(l) => {
            assert!(!l.is_const, "plain `local` should not be const");
            assert_eq!(l.bindings.len(), 1);
            assert_plain_binding(&l.bindings[0], "x");
            assert!(l.values.is_empty(), "no initializer => empty values");
        }
        other => panic!("expected Local, got {other:?}"),
    }
}

#[test]
fn local_single_with_init() {
    let st = only_stmt("local x = 42");
    match &st.kind {
        StatKind::Local(l) => {
            assert_eq!(l.bindings.len(), 1);
            assert_plain_binding(&l.bindings[0], "x");
            assert_eq!(l.values.len(), 1);
            assert_eq!(expect_number(&l.values[0]), 42.0);
        }
        other => panic!("expected Local, got {other:?}"),
    }
}

#[test]
fn local_multi_no_init() {
    let st = only_stmt("local a, b, c");
    match &st.kind {
        StatKind::Local(l) => {
            assert_eq!(l.bindings.len(), 3);
            assert_plain_binding(&l.bindings[0], "a");
            assert_plain_binding(&l.bindings[1], "b");
            assert_plain_binding(&l.bindings[2], "c");
            assert!(l.values.is_empty());
        }
        other => panic!("expected Local, got {other:?}"),
    }
}

#[test]
fn local_multi_with_init_unbalanced() {
    // Lua allows the value count to differ from the binding count.
    let st = only_stmt("local a, b, c = 1, 2");
    match &st.kind {
        StatKind::Local(l) => {
            assert_eq!(l.bindings.len(), 3);
            assert_eq!(l.values.len(), 2);
            assert_eq!(expect_number(&l.values[0]), 1.0);
            assert_eq!(expect_number(&l.values[1]), 2.0);
        }
        other => panic!("expected Local, got {other:?}"),
    }
}

#[test]
fn local_with_type_annotations() {
    let st = only_stmt("local x: number, y: string = 1, \"hi\"");
    match &st.kind {
        StatKind::Local(l) => {
            assert_eq!(l.bindings.len(), 2);
            assert_eq!(l.bindings[0].name.text, "x");
            match l.bindings[0].ty.as_ref().map(|t| &*t.kind) {
                Some(TypeKind::Reference(r)) => assert_eq!(r.name.text, "number"),
                other => panic!("expected `number` reference type, got {other:?}"),
            }
            assert_eq!(l.bindings[1].name.text, "y");
            match l.bindings[1].ty.as_ref().map(|t| &*t.kind) {
                Some(TypeKind::Reference(r)) => assert_eq!(r.name.text, "string"),
                other => panic!("expected `string` reference type, got {other:?}"),
            }
            assert_eq!(l.values.len(), 2);
        }
        other => panic!("expected Local, got {other:?}"),
    }
}

// ===========================================================================
// Assignment: single + multi-target
// ===========================================================================

#[test]
fn assign_single_target() {
    let st = only_stmt("x = 1");
    match &st.kind {
        StatKind::Assign(a) => {
            assert_eq!(a.targets.len(), 1);
            assert_eq!(expect_name(&a.targets[0]), "x");
            assert_eq!(a.values.len(), 1);
            assert_eq!(expect_number(&a.values[0]), 1.0);
        }
        other => panic!("expected Assign, got {other:?}"),
    }
}

#[test]
fn assign_multi_target_name_field_index() {
    // a, b.c, d[e] = 1, 2, 3
    let st = only_stmt("a, b.c, d[e] = 1, 2, 3");
    match &st.kind {
        StatKind::Assign(a) => {
            assert_eq!(a.targets.len(), 3, "three assignment targets");
            assert_eq!(a.values.len(), 3, "three assigned values");

            // target 0: plain name `a`
            assert_eq!(expect_name(&a.targets[0]), "a");

            // target 1: field access b.c
            match &*a.targets[1].kind {
                ExprKind::Field(f) => {
                    assert_eq!(expect_name(&f.object), "b");
                    assert_eq!(f.name.text, "c");
                }
                other => panic!("expected Field for target 1, got {other:?}"),
            }

            // target 2: index access d[e]
            match &*a.targets[2].kind {
                ExprKind::Index(ix) => {
                    assert_eq!(expect_name(&ix.object), "d");
                    assert_eq!(expect_name(&ix.index), "e");
                }
                other => panic!("expected Index for target 2, got {other:?}"),
            }

            // all targets must be assignable
            for (i, t) in a.targets.iter().enumerate() {
                assert!(t.is_assignable(), "target {i} should be assignable");
            }

            assert_eq!(expect_number(&a.values[0]), 1.0);
            assert_eq!(expect_number(&a.values[1]), 2.0);
            assert_eq!(expect_number(&a.values[2]), 3.0);
        }
        other => panic!("expected Assign, got {other:?}"),
    }
}

#[test]
fn assign_chained_index_field() {
    // a.b.c[d] = 5  -> nested Index(Field(Field(Name)))
    let st = only_stmt("a.b.c[d] = 5");
    match &st.kind {
        StatKind::Assign(a) => {
            assert_eq!(a.targets.len(), 1);
            match &*a.targets[0].kind {
                ExprKind::Index(ix) => {
                    assert_eq!(expect_name(&ix.index), "d");
                    match &*ix.object.kind {
                        ExprKind::Field(f1) => {
                            assert_eq!(f1.name.text, "c");
                            match &*f1.object.kind {
                                ExprKind::Field(f2) => {
                                    assert_eq!(f2.name.text, "b");
                                    assert_eq!(expect_name(&f2.object), "a");
                                }
                                other => panic!("expected Field(b), got {other:?}"),
                            }
                        }
                        other => panic!("expected Field(c), got {other:?}"),
                    }
                }
                other => panic!("expected Index, got {other:?}"),
            }
        }
        other => panic!("expected Assign, got {other:?}"),
    }
}

// ===========================================================================
// Compound assignments: += -= *= /= //= %= ^= ..=
// ===========================================================================

fn compound_op_of(src: &str) -> (CompoundOp, String, f64) {
    let st = only_stmt(src);
    match st.kind {
        StatKind::CompoundAssign(c) => {
            let target = expect_name(&c.target).to_string();
            let value = expect_number(&c.value);
            (c.op, target, value)
        }
        other => panic!("expected CompoundAssign for `{src}`, got {other:?}"),
    }
}

#[test]
fn compound_add() {
    let (op, t, v) = compound_op_of("x += 1");
    assert_eq!(op, CompoundOp::Add);
    assert_eq!(op.to_bin_op(), BinOp::Add);
    assert_eq!(t, "x");
    assert_eq!(v, 1.0);
}

#[test]
fn compound_sub() {
    let (op, t, _) = compound_op_of("x -= 2");
    assert_eq!(op, CompoundOp::Sub);
    assert_eq!(op.to_bin_op(), BinOp::Sub);
    assert_eq!(t, "x");
}

#[test]
fn compound_mul() {
    let (op, _, _) = compound_op_of("x *= 3");
    assert_eq!(op, CompoundOp::Mul);
    assert_eq!(op.to_bin_op(), BinOp::Mul);
}

#[test]
fn compound_div() {
    let (op, _, _) = compound_op_of("x /= 4");
    assert_eq!(op, CompoundOp::Div);
    assert_eq!(op.to_bin_op(), BinOp::Div);
}

#[test]
fn compound_floordiv() {
    let (op, _, _) = compound_op_of("x //= 5");
    assert_eq!(op, CompoundOp::FloorDiv);
    assert_eq!(op.to_bin_op(), BinOp::FloorDiv);
    assert_eq!(op.symbol(), "//=");
}

#[test]
fn compound_mod() {
    let (op, _, _) = compound_op_of("x %= 6");
    assert_eq!(op, CompoundOp::Mod);
    assert_eq!(op.to_bin_op(), BinOp::Mod);
}

#[test]
fn compound_pow() {
    let (op, _, _) = compound_op_of("x ^= 7");
    assert_eq!(op, CompoundOp::Pow);
    assert_eq!(op.to_bin_op(), BinOp::Pow);
}

#[test]
fn compound_concat() {
    // ..= with a string value
    let st = only_stmt("x ..= \"y\"");
    match &st.kind {
        StatKind::CompoundAssign(c) => {
            assert_eq!(c.op, CompoundOp::Concat);
            assert_eq!(c.op.to_bin_op(), BinOp::Concat);
            assert_eq!(c.op.symbol(), "..=");
            assert_eq!(expect_name(&c.target), "x");
            match &*c.value.kind {
                ExprKind::Str(s) => assert_eq!(s.value, "y"),
                other => panic!("expected string value, got {other:?}"),
            }
        }
        other => panic!("expected CompoundAssign, got {other:?}"),
    }
}

#[test]
fn compound_target_can_be_field() {
    // compound assignment target may be a var (field/index), not just a name
    let st = only_stmt("t.count += 1");
    match &st.kind {
        StatKind::CompoundAssign(c) => {
            assert_eq!(c.op, CompoundOp::Add);
            match &*c.target.kind {
                ExprKind::Field(f) => {
                    assert_eq!(expect_name(&f.object), "t");
                    assert_eq!(f.name.text, "count");
                }
                other => panic!("expected Field target, got {other:?}"),
            }
        }
        other => panic!("expected CompoundAssign, got {other:?}"),
    }
}

// ===========================================================================
// do / while / repeat-until
// ===========================================================================

#[test]
fn do_block() {
    let st = only_stmt("do local x = 1 end");
    match &st.kind {
        StatKind::Do(block) => {
            assert_eq!(block.stmts.len(), 1);
            assert!(matches!(block.stmts[0].kind, StatKind::Local(_)));
        }
        other => panic!("expected Do, got {other:?}"),
    }
}

#[test]
fn do_block_empty() {
    let st = only_stmt("do end");
    match &st.kind {
        StatKind::Do(block) => assert!(block.stmts.is_empty(), "empty do block"),
        other => panic!("expected Do, got {other:?}"),
    }
}

#[test]
fn while_loop() {
    let st = only_stmt("while true do x = x + 1 end");
    match &st.kind {
        StatKind::While(w) => {
            assert!(
                matches!(&*w.cond.kind, ExprKind::True),
                "cond should be `true`"
            );
            assert_eq!(w.body.stmts.len(), 1);
            assert!(matches!(w.body.stmts[0].kind, StatKind::Assign(_)));
        }
        other => panic!("expected While, got {other:?}"),
    }
}

#[test]
fn while_loop_with_break() {
    let st = only_stmt("while x do break end");
    match &st.kind {
        StatKind::While(w) => {
            assert_eq!(expect_name(&w.cond), "x");
            assert_eq!(w.body.stmts.len(), 1);
            assert!(matches!(w.body.stmts[0].kind, StatKind::Break));
        }
        other => panic!("expected While, got {other:?}"),
    }
}

#[test]
fn repeat_until() {
    let st = only_stmt("repeat x = x - 1 until x == 0");
    match &st.kind {
        StatKind::Repeat(r) => {
            assert_eq!(r.body.stmts.len(), 1);
            assert!(matches!(r.body.stmts[0].kind, StatKind::Assign(_)));
            // cond is `x == 0`
            match &*r.cond.kind {
                ExprKind::Binary(b) => {
                    assert_eq!(b.op, BinOp::Eq);
                    assert_eq!(expect_name(&b.lhs), "x");
                    assert_eq!(expect_number(&b.rhs), 0.0);
                }
                other => panic!("expected Binary Eq cond, got {other:?}"),
            }
        }
        other => panic!("expected Repeat, got {other:?}"),
    }
}

#[test]
fn repeat_until_cond_sees_body_locals() {
    // In Lua the until condition can reference locals declared in the body;
    // structurally the parser just needs body + cond.
    let st = only_stmt("repeat local done = true until done");
    match &st.kind {
        StatKind::Repeat(r) => {
            assert_eq!(r.body.stmts.len(), 1);
            assert_eq!(expect_name(&r.cond), "done");
        }
        other => panic!("expected Repeat, got {other:?}"),
    }
}

// ===========================================================================
// Numeric for (with and without step)
// ===========================================================================

#[test]
fn numeric_for_no_step() {
    let st = only_stmt("for i = 1, 10 do print(i) end");
    match &st.kind {
        StatKind::NumericFor(f) => {
            assert_plain_binding(&f.var, "i");
            assert_eq!(expect_number(&f.start), 1.0);
            assert_eq!(expect_number(&f.end), 10.0);
            assert!(f.step.is_none(), "no step provided");
            assert_eq!(f.body.stmts.len(), 1);
            assert!(matches!(f.body.stmts[0].kind, StatKind::Call(_)));
        }
        other => panic!("expected NumericFor, got {other:?}"),
    }
}

#[test]
fn numeric_for_with_step() {
    let st = only_stmt("for i = 10, 1, -1 do end");
    match &st.kind {
        StatKind::NumericFor(f) => {
            assert_plain_binding(&f.var, "i");
            assert_eq!(expect_number(&f.start), 10.0);
            assert_eq!(expect_number(&f.end), 1.0);
            match f.step.as_ref().map(|s| &*s.kind) {
                Some(ExprKind::Unary(u)) => {
                    assert_eq!(u.op, UnOp::Neg);
                    assert_eq!(expect_number(&u.expr), 1.0);
                }
                other => panic!("expected unary-neg step, got {other:?}"),
            }
            assert!(f.body.stmts.is_empty());
        }
        other => panic!("expected NumericFor, got {other:?}"),
    }
}

#[test]
fn numeric_for_typed_var() {
    let st = only_stmt("for i: number = 1, 3 do end");
    match &st.kind {
        StatKind::NumericFor(f) => {
            assert_eq!(f.var.name.text, "i");
            match f.var.ty.as_ref().map(|t| &*t.kind) {
                Some(TypeKind::Reference(r)) => assert_eq!(r.name.text, "number"),
                other => panic!("expected number type on for var, got {other:?}"),
            }
        }
        other => panic!("expected NumericFor, got {other:?}"),
    }
}

// ===========================================================================
// Generic for (multiple vars)
// ===========================================================================

#[test]
fn generic_for_single_var() {
    let st = only_stmt("for v in t do end");
    match &st.kind {
        StatKind::GenericFor(f) => {
            assert_eq!(f.vars.len(), 1);
            assert_plain_binding(&f.vars[0], "v");
            assert_eq!(f.exprs.len(), 1);
            assert_eq!(expect_name(&f.exprs[0]), "t");
        }
        other => panic!("expected GenericFor, got {other:?}"),
    }
}

#[test]
fn generic_for_multiple_vars() {
    let st = only_stmt("for k, v in pairs(t) do print(k, v) end");
    match &st.kind {
        StatKind::GenericFor(f) => {
            assert_eq!(f.vars.len(), 2, "two loop variables");
            assert_plain_binding(&f.vars[0], "k");
            assert_plain_binding(&f.vars[1], "v");
            // single iterator expression: pairs(t)
            assert_eq!(f.exprs.len(), 1);
            match &*f.exprs[0].kind {
                ExprKind::Call(c) => {
                    assert_eq!(expect_name(&c.func), "pairs");
                    match &c.args {
                        CallArgs::Paren { args, .. } => {
                            assert_eq!(args.len(), 1);
                            assert_eq!(expect_name(&args[0]), "t");
                        }
                        other => panic!("expected paren args, got {other:?}"),
                    }
                }
                other => panic!("expected Call iterator, got {other:?}"),
            }
            assert_eq!(f.body.stmts.len(), 1);
        }
        other => panic!("expected GenericFor, got {other:?}"),
    }
}

#[test]
fn generic_for_multiple_exprs() {
    // `for a, b in next, t, nil do end` — three iterator expressions
    let st = only_stmt("for a, b in next, t, nil do end");
    match &st.kind {
        StatKind::GenericFor(f) => {
            assert_eq!(f.vars.len(), 2);
            assert_eq!(f.exprs.len(), 3, "three iterator exprs");
            assert_eq!(expect_name(&f.exprs[0]), "next");
            assert_eq!(expect_name(&f.exprs[1]), "t");
            assert!(matches!(&*f.exprs[2].kind, ExprKind::Nil));
        }
        other => panic!("expected GenericFor, got {other:?}"),
    }
}

#[test]
fn generic_for_typed_vars() {
    let st = only_stmt("for k: string, v: number in t do end");
    match &st.kind {
        StatKind::GenericFor(f) => {
            assert_eq!(f.vars.len(), 2);
            match f.vars[0].ty.as_ref().map(|t| &*t.kind) {
                Some(TypeKind::Reference(r)) => assert_eq!(r.name.text, "string"),
                other => panic!("expected string type, got {other:?}"),
            }
            match f.vars[1].ty.as_ref().map(|t| &*t.kind) {
                Some(TypeKind::Reference(r)) => assert_eq!(r.name.text, "number"),
                other => panic!("expected number type, got {other:?}"),
            }
        }
        other => panic!("expected GenericFor, got {other:?}"),
    }
}

// ===========================================================================
// if / elseif / else statement
// ===========================================================================

#[test]
fn if_only() {
    let st = only_stmt("if x then y = 1 end");
    match &st.kind {
        StatKind::If(i) => {
            assert_eq!(expect_name(&i.cond), "x");
            assert_eq!(i.then_branch.stmts.len(), 1);
            assert!(i.else_ifs.is_empty(), "no elseif branches");
            assert!(i.else_branch.is_none(), "no else branch");
        }
        other => panic!("expected If, got {other:?}"),
    }
}

#[test]
fn if_else() {
    let st = only_stmt("if x then a = 1 else a = 2 end");
    match &st.kind {
        StatKind::If(i) => {
            assert_eq!(expect_name(&i.cond), "x");
            assert_eq!(i.then_branch.stmts.len(), 1);
            assert!(i.else_ifs.is_empty());
            let eb = i.else_branch.as_ref().expect("else branch present");
            assert_eq!(eb.stmts.len(), 1);
        }
        other => panic!("expected If, got {other:?}"),
    }
}

#[test]
fn if_elseif_else() {
    let st = only_stmt("if a then x = 1 elseif b then x = 2 elseif c then x = 3 else x = 4 end");
    match &st.kind {
        StatKind::If(i) => {
            assert_eq!(expect_name(&i.cond), "a");
            assert_eq!(i.then_branch.stmts.len(), 1);
            assert_eq!(i.else_ifs.len(), 2, "two elseif branches");
            assert_eq!(expect_name(&i.else_ifs[0].cond), "b");
            assert_eq!(i.else_ifs[0].body.stmts.len(), 1);
            assert_eq!(expect_name(&i.else_ifs[1].cond), "c");
            assert_eq!(i.else_ifs[1].body.stmts.len(), 1);
            assert!(i.else_branch.is_some(), "else present");
        }
        other => panic!("expected If, got {other:?}"),
    }
}

#[test]
fn if_elseif_no_else() {
    let st = only_stmt("if a then x = 1 elseif b then x = 2 end");
    match &st.kind {
        StatKind::If(i) => {
            assert_eq!(i.else_ifs.len(), 1);
            assert_eq!(expect_name(&i.else_ifs[0].cond), "b");
            assert!(i.else_branch.is_none(), "no else branch");
        }
        other => panic!("expected If, got {other:?}"),
    }
}

// ===========================================================================
// function decl: dotted and method funcname
// ===========================================================================

#[test]
fn function_simple_name() {
    let st = only_stmt("function f() end");
    match &st.kind {
        StatKind::Function(f) => {
            assert!(!f.is_const);
            assert!(f.attributes.is_empty());
            assert_eq!(f.name.base.text, "f");
            assert!(f.name.path.is_empty(), "no dotted path");
            assert!(f.name.method.is_none(), "no method");
            assert!(f.body.params.is_empty());
            assert!(f.body.body.stmts.is_empty());
        }
        other => panic!("expected Function, got {other:?}"),
    }
}

#[test]
fn function_dotted_name() {
    // function a.b.c() end
    let st = only_stmt("function a.b.c() end");
    match &st.kind {
        StatKind::Function(f) => {
            assert_eq!(f.name.base.text, "a");
            assert_eq!(f.name.path.len(), 2, "two dotted segments b, c");
            assert_eq!(f.name.path[0].text, "b");
            assert_eq!(f.name.path[1].text, "c");
            assert!(f.name.method.is_none(), "no method segment");
        }
        other => panic!("expected Function, got {other:?}"),
    }
}

#[test]
fn function_method_name() {
    // function a.b.c:d() end -- dotted path + method
    let st = only_stmt("function a.b.c:d() end");
    match &st.kind {
        StatKind::Function(f) => {
            assert_eq!(f.name.base.text, "a");
            assert_eq!(f.name.path.len(), 2);
            assert_eq!(f.name.path[0].text, "b");
            assert_eq!(f.name.path[1].text, "c");
            match &f.name.method {
                Some(m) => assert_eq!(m.text, "d"),
                None => panic!("expected method segment `d`"),
            }
        }
        other => panic!("expected Function, got {other:?}"),
    }
}

#[test]
fn function_method_only() {
    // function obj:m() end
    let st = only_stmt("function obj:m() end");
    match &st.kind {
        StatKind::Function(f) => {
            assert_eq!(f.name.base.text, "obj");
            assert!(f.name.path.is_empty());
            assert_eq!(f.name.method.as_ref().map(|m| m.text.as_str()), Some("m"));
        }
        other => panic!("expected Function, got {other:?}"),
    }
}

#[test]
fn function_with_params_and_body() {
    let st = only_stmt("function add(a, b) return a + b end");
    match &st.kind {
        StatKind::Function(f) => {
            assert_eq!(f.name.base.text, "add");
            assert_eq!(f.body.params.len(), 2);
            assert_plain_binding(&f.body.params[0], "a");
            assert_plain_binding(&f.body.params[1], "b");
            assert!(f.body.vararg.is_none());
            assert_eq!(f.body.body.stmts.len(), 1);
            assert!(matches!(f.body.body.stmts[0].kind, StatKind::Return(_)));
        }
        other => panic!("expected Function, got {other:?}"),
    }
}

#[test]
fn function_with_vararg() {
    let st = only_stmt("function variadic(...) end");
    match &st.kind {
        StatKind::Function(f) => {
            assert!(f.body.params.is_empty());
            assert!(f.body.vararg.is_some(), "vararg present");
            assert!(
                f.body.vararg.as_ref().unwrap().ty.is_none(),
                "untyped vararg"
            );
        }
        other => panic!("expected Function, got {other:?}"),
    }
}

// ===========================================================================
// local function
// ===========================================================================

#[test]
fn local_function_decl() {
    let st = only_stmt("local function f(x) return x end");
    match &st.kind {
        StatKind::LocalFunction(lf) => {
            assert!(!lf.is_const);
            assert!(lf.attributes.is_empty());
            assert_eq!(lf.name.text, "f");
            assert_eq!(lf.body.params.len(), 1);
            assert_plain_binding(&lf.body.params[0], "x");
            assert_eq!(lf.body.body.stmts.len(), 1);
            assert!(matches!(lf.body.body.stmts[0].kind, StatKind::Return(_)));
        }
        other => panic!("expected LocalFunction, got {other:?}"),
    }
}

#[test]
fn local_function_no_params() {
    let st = only_stmt("local function noop() end");
    match &st.kind {
        StatKind::LocalFunction(lf) => {
            assert_eq!(lf.name.text, "noop");
            assert!(lf.body.params.is_empty());
            assert!(lf.body.body.stmts.is_empty());
        }
        other => panic!("expected LocalFunction, got {other:?}"),
    }
}

// ===========================================================================
// return with / without exprs
// ===========================================================================

#[test]
fn return_no_exprs() {
    let st = only_stmt("return");
    match &st.kind {
        StatKind::Return(r) => assert!(r.exprs.is_empty(), "bare return has no exprs"),
        other => panic!("expected Return, got {other:?}"),
    }
}

#[test]
fn return_single_expr() {
    let st = only_stmt("return 42");
    match &st.kind {
        StatKind::Return(r) => {
            assert_eq!(r.exprs.len(), 1);
            assert_eq!(expect_number(&r.exprs[0]), 42.0);
        }
        other => panic!("expected Return, got {other:?}"),
    }
}

#[test]
fn return_multiple_exprs() {
    let st = only_stmt("return 1, 2, 3");
    match &st.kind {
        StatKind::Return(r) => {
            assert_eq!(r.exprs.len(), 3);
            assert_eq!(expect_number(&r.exprs[0]), 1.0);
            assert_eq!(expect_number(&r.exprs[1]), 2.0);
            assert_eq!(expect_number(&r.exprs[2]), 3.0);
        }
        other => panic!("expected Return, got {other:?}"),
    }
}

#[test]
fn return_with_semicolon() {
    // `return;` is legal: an empty return followed by an explicit terminator.
    let chunk = parse_ok("return;");
    assert_eq!(chunk.block.stmts.len(), 1);
    match &chunk.block.stmts[0].kind {
        StatKind::Return(r) => assert!(r.exprs.is_empty()),
        other => panic!("expected Return, got {other:?}"),
    }
}

// ===========================================================================
// break / continue
// ===========================================================================

#[test]
fn break_stmt() {
    let st = only_stmt("while true do break end");
    match &st.kind {
        StatKind::While(w) => {
            assert_eq!(w.body.stmts.len(), 1);
            assert!(matches!(w.body.stmts[0].kind, StatKind::Break));
        }
        other => panic!("expected While, got {other:?}"),
    }
}

#[test]
fn continue_stmt() {
    // `continue` is a contextual keyword recognized as a statement.
    let st = only_stmt("while true do continue end");
    match &st.kind {
        StatKind::While(w) => {
            assert_eq!(w.body.stmts.len(), 1);
            assert!(
                matches!(w.body.stmts[0].kind, StatKind::Continue),
                "expected Continue, got {:?}",
                w.body.stmts[0].kind
            );
        }
        other => panic!("expected While, got {other:?}"),
    }
}

#[test]
fn continue_as_identifier_still_usable() {
    // `continue` is contextual: `local continue = 1` must remain valid Luau.
    let st = only_stmt("local continue = 1");
    match &st.kind {
        StatKind::Local(l) => {
            assert_eq!(l.bindings.len(), 1);
            assert_eq!(l.bindings[0].name.text, "continue");
            assert_eq!(expect_number(&l.values[0]), 1.0);
        }
        other => panic!("expected Local with name `continue`, got {other:?}"),
    }
}

#[test]
fn continue_followed_by_call_statement_in_while() {
    // `continue` is a contextual keyword and, like `break`/`return`, may be
    // followed by further statements. `while x do continue f() end` parses with
    // NO errors: `continue` is the statement, `f()` is a separate call.
    let st = only_stmt("while x do continue f() end");
    match &st.kind {
        StatKind::While(w) => {
            assert_eq!(w.body.stmts.len(), 2, "continue + call are two statements");
            assert!(
                matches!(w.body.stmts[0].kind, StatKind::Continue),
                "first statement should be Continue, got {:?}",
                w.body.stmts[0].kind
            );
            assert!(
                matches!(w.body.stmts[1].kind, StatKind::Call(_)),
                "second statement should be a Call, got {:?}",
                w.body.stmts[1].kind
            );
        }
        other => panic!("expected While, got {other:?}"),
    }
}

#[test]
fn continue_followed_by_local_in_for() {
    // `for i=1,2 do continue local y=1 end` — `continue` then a `local`.
    let st = only_stmt("for i = 1, 2 do continue local y = 1 end");
    match &st.kind {
        StatKind::NumericFor(f) => {
            assert_eq!(f.body.stmts.len(), 2, "continue + local are two statements");
            assert!(
                matches!(f.body.stmts[0].kind, StatKind::Continue),
                "first statement should be Continue, got {:?}",
                f.body.stmts[0].kind
            );
            assert!(
                matches!(f.body.stmts[1].kind, StatKind::Local(_)),
                "second statement should be a Local, got {:?}",
                f.body.stmts[1].kind
            );
        }
        other => panic!("expected NumericFor, got {other:?}"),
    }
}

#[test]
fn continue_call_treated_as_identifier() {
    // `continue()` is a call on an identifier named `continue`, not a statement.
    let st = only_stmt("continue()");
    match &st.kind {
        StatKind::Call(e) => match &*e.kind {
            ExprKind::Call(c) => {
                assert_eq!(expect_name(&c.func), "continue");
                match &c.args {
                    CallArgs::Paren { args, .. } => assert!(args.is_empty()),
                    other => panic!("expected paren args, got {other:?}"),
                }
            }
            other => panic!("expected Call expr, got {other:?}"),
        },
        other => panic!("expected Call statement for `continue()`, got {other:?}"),
    }
}

#[test]
fn continue_assignment_treated_as_identifier() {
    // `continue = 1` is an assignment to an identifier named `continue`.
    let st = only_stmt("continue = 1");
    match &st.kind {
        StatKind::Assign(a) => {
            assert_eq!(a.targets.len(), 1);
            assert_eq!(expect_name(&a.targets[0]), "continue");
            assert_eq!(a.values.len(), 1);
            assert_eq!(expect_number(&a.values[0]), 1.0);
        }
        other => panic!("expected Assign for `continue = 1`, got {other:?}"),
    }
}

// ===========================================================================
// empty statements (;;) and bare call statements
// ===========================================================================

#[test]
fn empty_semicolons_produce_no_statements() {
    // Bare `;` is an empty statement; the parser should not create real stmts
    // for them. A program of only `;;;` should yield zero statements.
    let chunk = parse_ok(";;;");
    assert_eq!(
        chunk.block.stmts.len(),
        0,
        "expected no statements for `;;;`, got {:?}",
        chunk.block.stmts
    );
}

#[test]
fn semicolons_between_statements() {
    // `local x = 1;; local y = 2;` -> exactly two Local statements.
    let s = stmts("local x = 1;; local y = 2;");
    assert_eq!(s.len(), 2, "expected 2 statements, got {}", s.len());
    assert!(matches!(s[0].kind, StatKind::Local(_)));
    assert!(matches!(s[1].kind, StatKind::Local(_)));
}

#[test]
fn bare_call_statement() {
    let st = only_stmt("print(\"hello\")");
    match &st.kind {
        StatKind::Call(e) => {
            assert!(e.is_call(), "should be a call expression");
            match &*e.kind {
                ExprKind::Call(c) => {
                    assert_eq!(expect_name(&c.func), "print");
                    match &c.args {
                        CallArgs::Paren { args, .. } => {
                            assert_eq!(args.len(), 1);
                            match &*args[0].kind {
                                ExprKind::Str(s) => assert_eq!(s.value, "hello"),
                                other => panic!("expected string arg, got {other:?}"),
                            }
                        }
                        other => panic!("expected paren args, got {other:?}"),
                    }
                }
                other => panic!("expected Call expr, got {other:?}"),
            }
        }
        other => panic!("expected Call statement, got {other:?}"),
    }
}

#[test]
fn bare_method_call_statement() {
    let st = only_stmt("obj:method(1, 2)");
    match &st.kind {
        StatKind::Call(e) => {
            assert!(e.is_call());
            match &*e.kind {
                ExprKind::MethodCall(m) => {
                    assert_eq!(expect_name(&m.object), "obj");
                    assert_eq!(m.method.text, "method");
                    match &m.args {
                        CallArgs::Paren { args, .. } => assert_eq!(args.len(), 2),
                        other => panic!("expected paren args, got {other:?}"),
                    }
                }
                other => panic!("expected MethodCall expr, got {other:?}"),
            }
        }
        other => panic!("expected Call statement, got {other:?}"),
    }
}

#[test]
fn bare_call_string_arg() {
    // `require "module"` style: a single string argument, no parens.
    let st = only_stmt("require \"module\"");
    match &st.kind {
        StatKind::Call(e) => match &*e.kind {
            ExprKind::Call(c) => {
                assert_eq!(expect_name(&c.func), "require");
                match &c.args {
                    CallArgs::Str { value, .. } => assert_eq!(value.value, "module"),
                    other => panic!("expected string-call args, got {other:?}"),
                }
            }
            other => panic!("expected Call expr, got {other:?}"),
        },
        other => panic!("expected Call statement, got {other:?}"),
    }
}

#[test]
fn bare_call_table_arg() {
    // `f{1, 2}` — a single table-constructor argument.
    let st = only_stmt("f{1, 2}");
    match &st.kind {
        StatKind::Call(e) => match &*e.kind {
            ExprKind::Call(c) => {
                assert_eq!(expect_name(&c.func), "f");
                match &c.args {
                    CallArgs::Table(t) => assert_eq!(t.fields.len(), 2),
                    other => panic!("expected table-call args, got {other:?}"),
                }
            }
            other => panic!("expected Call expr, got {other:?}"),
        },
        other => panic!("expected Call statement, got {other:?}"),
    }
}

// ===========================================================================
// Combined / ordering / span sanity
// ===========================================================================

#[test]
fn multiple_statements_in_order() {
    let s = stmts("local x = 1\nx += 2\nprint(x)\nreturn x");
    assert_eq!(s.len(), 4);
    assert!(matches!(s[0].kind, StatKind::Local(_)));
    assert!(matches!(s[1].kind, StatKind::CompoundAssign(_)));
    assert!(matches!(s[2].kind, StatKind::Call(_)));
    assert!(matches!(s[3].kind, StatKind::Return(_)));
}

#[test]
fn statement_spans_are_sane() {
    // The single statement should span from offset 0 to the end of the source.
    let src = "local x = 123";
    let st = only_stmt(src);
    assert_eq!(
        st.span.start.offset, 0,
        "statement should start at offset 0"
    );
    assert_eq!(st.span.start.line, 1);
    assert_eq!(st.span.start.column, 1);
    assert!(
        st.span.end.offset >= src.len() - 1,
        "statement end offset {} should reach end of `{src}` (len {})",
        st.span.end.offset,
        src.len()
    );
    assert!(
        st.span.end.offset >= st.span.start.offset,
        "end offset must be >= start offset"
    );
}

#[test]
fn nested_blocks_statement_counts() {
    let src = r#"
        for i = 1, 3 do
            if i == 2 then
                continue
            end
            print(i)
        end
    "#;
    let st = only_stmt(src);
    match &st.kind {
        StatKind::NumericFor(f) => {
            assert_eq!(f.body.stmts.len(), 2, "for body has if + print");
            match &f.body.stmts[0].kind {
                StatKind::If(i) => {
                    assert_eq!(i.then_branch.stmts.len(), 1);
                    assert!(matches!(i.then_branch.stmts[0].kind, StatKind::Continue));
                }
                other => panic!("expected If, got {other:?}"),
            }
            assert!(matches!(f.body.stmts[1].kind, StatKind::Call(_)));
        }
        other => panic!("expected NumericFor, got {other:?}"),
    }
}

#[test]
fn assignment_is_not_confused_with_local() {
    // A leading non-`local` var means an assignment, not a declaration.
    let (chunk, errored) = parse_any("g = 5");
    assert!(!errored, "global assignment should parse cleanly");
    assert_eq!(chunk.block.stmts.len(), 1);
    assert!(matches!(chunk.block.stmts[0].kind, StatKind::Assign(_)));
}
