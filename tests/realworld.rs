//! Integration tests: parse several realistic, multi-construct Luau programs
//! with NO errors and spot-check AST structure (not merely "it parsed").
//!
//! These encode spec-correct Luau behavior per the official grammar
//! (<https://luau.org/grammar>). A failure here likely points at a real parser
//! bug, not at the test.

use luau_parser::ast::*;
use luau_parser::{parse, Severity};

// ===========================================================================
// Helpers (private to this test file)
// ===========================================================================

/// Parse `src`, assert there are NO error diagnostics, and return the chunk.
/// On error, print every diagnostic so failures are diagnosable.
fn parse_ok(src: &str) -> Chunk {
    let result = parse(src);
    if result.has_errors() {
        let mut msg = String::from("expected no errors, but parser reported:\n");
        for d in result
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
        {
            msg.push_str(&format!(
                "  [{}:{}] {}\n",
                d.span.start.line, d.span.start.column, d.message
            ));
        }
        panic!("{msg}");
    }
    result.chunk
}

/// The top-level statements of a chunk.
fn stmts(chunk: &Chunk) -> &[Stat] {
    &chunk.block.stmts
}

/// The `i`th top-level statement kind.
fn stmt_kind(chunk: &Chunk, i: usize) -> &StatKind {
    &chunk.block.stmts[i].kind
}

fn as_local(kind: &StatKind) -> &LocalStat {
    match kind {
        StatKind::Local(l) => l,
        other => panic!("expected Local, got {other:?}"),
    }
}

fn as_function(kind: &StatKind) -> &FunctionStat {
    match kind {
        StatKind::Function(f) => f,
        other => panic!("expected Function, got {other:?}"),
    }
}

fn as_type_alias(kind: &StatKind) -> &TypeAliasStat {
    match kind {
        StatKind::TypeAlias(t) => t,
        other => panic!("expected TypeAlias, got {other:?}"),
    }
}

fn as_call_stmt(kind: &StatKind) -> &Expr {
    match kind {
        StatKind::Call(e) => e,
        other => panic!("expected Call statement, got {other:?}"),
    }
}

fn as_return(kind: &StatKind) -> &ReturnStat {
    match kind {
        StatKind::Return(r) => r,
        other => panic!("expected Return, got {other:?}"),
    }
}

/// Name text of a `Name` expression.
fn name_text(expr: &Expr) -> &str {
    match &*expr.kind {
        ExprKind::Name(n) => &n.text,
        other => panic!("expected Name expr, got {other:?}"),
    }
}

// ===========================================================================
// (1) Typed OOP module using metatables, setmetatable, self, methods, and a
//     type alias for the class.
// ===========================================================================

const OOP_MODULE: &str = r#"
local Animal = {}
Animal.__index = Animal

export type Animal = {
    name: string,
    legs: number,
    speak: (self: Animal) -> string,
}

function Animal.new(name: string, legs: number): Animal
    local self = setmetatable({}, Animal)
    self.name = name
    self.legs = legs
    return self
end

function Animal:describe(): string
    return self.name .. " has " .. tostring(self.legs) .. " legs"
end

return Animal
"#;

#[test]
fn oop_module_top_level_shape() {
    let chunk = parse_ok(OOP_MODULE);
    // local Animal = {}        (1)
    // Animal.__index = Animal  (2)  assignment
    // export type Animal = ... (3)
    // function Animal.new ...  (4)
    // function Animal:describe (5)
    // return Animal            (6)
    assert_eq!(stmts(&chunk).len(), 6, "expected 6 top-level statements");

    // stmt 0: local Animal = {}
    let local = as_local(stmt_kind(&chunk, 0));
    assert!(!local.is_const);
    assert_eq!(local.bindings.len(), 1);
    assert_eq!(local.bindings[0].name.text, "Animal");
    assert!(
        local.bindings[0].ty.is_none(),
        "no annotation on `local Animal`"
    );
    assert_eq!(local.values.len(), 1);
    match &*local.values[0].kind {
        ExprKind::Table(t) => assert!(t.fields.is_empty(), "empty table constructor"),
        other => panic!("expected empty table, got {other:?}"),
    }
}

#[test]
fn oop_index_assignment_is_field_target() {
    let chunk = parse_ok(OOP_MODULE);
    // stmt 1: Animal.__index = Animal
    match stmt_kind(&chunk, 1) {
        StatKind::Assign(a) => {
            assert_eq!(a.targets.len(), 1);
            assert_eq!(a.values.len(), 1);
            match &*a.targets[0].kind {
                ExprKind::Field(f) => {
                    assert_eq!(f.name.text, "__index");
                    assert_eq!(name_text(&f.object), "Animal");
                }
                other => panic!("expected Field target, got {other:?}"),
            }
            assert_eq!(name_text(&a.values[0]), "Animal");
        }
        other => panic!("expected Assign, got {other:?}"),
    }
}

#[test]
fn oop_exported_class_type_alias() {
    let chunk = parse_ok(OOP_MODULE);
    // stmt 2: export type Animal = { ... }
    let alias = as_type_alias(stmt_kind(&chunk, 2));
    assert!(alias.export, "type Animal is exported");
    assert_eq!(alias.name.text, "Animal");
    assert!(alias.generics.is_empty());
    match &*alias.ty.kind {
        TypeKind::Table(t) => {
            assert!(t.array.is_none());
            assert!(t.indexer.is_none());
            assert_eq!(t.props.len(), 3, "name, legs, speak");
            assert_eq!(t.props[0].name.text, "name");
            assert_eq!(t.props[1].name.text, "legs");
            assert_eq!(t.props[2].name.text, "speak");
            // name: string
            match &*t.props[0].ty.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "string"),
                other => panic!("expected `string`, got {other:?}"),
            }
            // speak: (self: Animal) -> string
            match &*t.props[2].ty.kind {
                TypeKind::Function(ft) => {
                    assert_eq!(ft.params.len(), 1);
                    assert_eq!(
                        ft.params[0].name.as_ref().map(|n| n.text.as_str()),
                        Some("self")
                    );
                    match &*ft.params[0].ty.kind {
                        TypeKind::Reference(r) => assert_eq!(r.name.text, "Animal"),
                        other => panic!("expected param type Animal, got {other:?}"),
                    }
                    match &*ft.return_type.kind {
                        TypeKind::Reference(r) => assert_eq!(r.name.text, "string"),
                        other => panic!("expected return type string, got {other:?}"),
                    }
                }
                other => panic!("expected function type for `speak`, got {other:?}"),
            }
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn oop_constructor_uses_setmetatable_and_returns_self() {
    let chunk = parse_ok(OOP_MODULE);
    // stmt 3: function Animal.new(name: string, legs: number): Animal
    let f = as_function(stmt_kind(&chunk, 3));
    assert!(!f.is_const);
    assert_eq!(f.name.base.text, "Animal");
    assert_eq!(f.name.path.len(), 1);
    assert_eq!(f.name.path[0].text, "new");
    assert!(f.name.method.is_none(), "`.new` is not a method (no `:`)");

    assert_eq!(f.body.params.len(), 2);
    assert_eq!(f.body.params[0].name.text, "name");
    assert_eq!(f.body.params[1].name.text, "legs");
    // typed params
    match &*f.body.params[0].ty.as_ref().expect("name: string").kind {
        TypeKind::Reference(r) => assert_eq!(r.name.text, "string"),
        other => panic!("expected string, got {other:?}"),
    }
    match &*f.body.params[1].ty.as_ref().expect("legs: number").kind {
        TypeKind::Reference(r) => assert_eq!(r.name.text, "number"),
        other => panic!("expected number, got {other:?}"),
    }
    // return type : Animal
    match &*f.body.return_type.as_ref().expect("return type").kind {
        TypeKind::Reference(r) => assert_eq!(r.name.text, "Animal"),
        other => panic!("expected Animal return type, got {other:?}"),
    }

    // Body: local self = setmetatable({}, Animal); self.name=...; self.legs=...; return self
    let body = &f.body.body.stmts;
    assert_eq!(
        body.len(),
        4,
        "local self / self.name / self.legs / return self"
    );

    // local self = setmetatable({}, Animal)
    let local_self = as_local(&body[0].kind);
    assert_eq!(local_self.bindings[0].name.text, "self");
    match &*local_self.values[0].kind {
        ExprKind::Call(c) => {
            assert_eq!(name_text(&c.func), "setmetatable");
            match &c.args {
                CallArgs::Paren { args, .. } => {
                    assert_eq!(args.len(), 2, "setmetatable with empty table and Animal");
                    match &*args[0].kind {
                        ExprKind::Table(t) => assert!(t.fields.is_empty()),
                        other => panic!("expected empty table arg, got {other:?}"),
                    }
                    assert_eq!(name_text(&args[1]), "Animal");
                }
                other => panic!("expected paren args, got {other:?}"),
            }
        }
        other => panic!("expected setmetatable call, got {other:?}"),
    }

    // return self
    let ret = as_return(&body[3].kind);
    assert_eq!(ret.exprs.len(), 1);
    assert_eq!(name_text(&ret.exprs[0]), "self");
}

#[test]
fn oop_method_uses_colon_and_concat_chain() {
    let chunk = parse_ok(OOP_MODULE);
    // stmt 4: function Animal:describe(): string
    let f = as_function(stmt_kind(&chunk, 4));
    assert_eq!(f.name.base.text, "Animal");
    assert!(f.name.path.is_empty());
    assert_eq!(
        f.name.method.as_ref().map(|n| n.text.as_str()),
        Some("describe"),
        "`:describe` is a method"
    );
    // No explicit params (the implicit `self` is not in the param list).
    assert!(f.body.params.is_empty(), "method has no explicit params");

    // return self.name .. " has " .. tostring(self.legs) .. " legs"
    let ret = as_return(&f.body.body.stmts[0].kind);
    assert_eq!(ret.exprs.len(), 1);
    // `..` is right-associative, so the structure is
    //   A .. (B .. (C .. D))
    // i.e. each Concat's lhs is a non-Concat operand and the right spine carries
    // the rest. Count the number of `..` operator nodes.
    fn count_concat_ops(e: &Expr) -> usize {
        match &*e.kind {
            ExprKind::Binary(b) if b.op == BinOp::Concat => {
                // right associativity: the lhs is a leaf operand, the rhs is the
                // remaining (possibly nested) concat chain.
                assert!(
                    !matches!(&*b.lhs.kind, ExprKind::Binary(inner) if inner.op == BinOp::Concat),
                    "`..` is right-associative: lhs of a concat must not itself be a concat"
                );
                1 + count_concat_ops(&b.rhs)
            }
            _ => 0,
        }
    }
    match &*ret.exprs[0].kind {
        ExprKind::Binary(b) => {
            assert_eq!(b.op, BinOp::Concat, "top-level operator is `..`");
            // 4 operands => 3 concat operators
            assert_eq!(
                count_concat_ops(&ret.exprs[0]),
                3,
                "three `..` operators for four operands"
            );
        }
        other => panic!("expected concat binary expr, got {other:?}"),
    }
}

// ===========================================================================
// (2) Roblox-style script: services, RemoteEvent usage,
//     :Connect(function(...) ... end)
// ===========================================================================

const ROBLOX_SCRIPT: &str = r#"
local Players = game:GetService("Players")
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local remote = ReplicatedStorage:WaitForChild("PointsRemote")

remote.OnServerEvent:Connect(function(player, amount)
    local stats = player:FindFirstChild("leaderstats")
    if stats then
        stats.Points.Value += amount
    end
end)

Players.PlayerAdded:Connect(function(player)
    print("joined:", player.Name)
end)
"#;

#[test]
fn roblox_top_level_shape() {
    let chunk = parse_ok(ROBLOX_SCRIPT);
    // local Players = ...           (0)
    // local ReplicatedStorage = ... (1)
    // local remote = ...            (2)
    // remote.OnServerEvent:Connect  (3)
    // Players.PlayerAdded:Connect   (4)
    assert_eq!(stmts(&chunk).len(), 5);
}

#[test]
fn roblox_get_service_method_call() {
    let chunk = parse_ok(ROBLOX_SCRIPT);
    let local = as_local(stmt_kind(&chunk, 0));
    assert_eq!(local.bindings[0].name.text, "Players");
    // game:GetService("Players")
    match &*local.values[0].kind {
        ExprKind::MethodCall(m) => {
            assert_eq!(name_text(&m.object), "game");
            assert_eq!(m.method.text, "GetService");
            match &m.args {
                CallArgs::Paren { args, .. } => {
                    assert_eq!(args.len(), 1);
                    match &*args[0].kind {
                        ExprKind::Str(s) => assert_eq!(s.value, "Players"),
                        other => panic!("expected string arg, got {other:?}"),
                    }
                }
                other => panic!("expected paren args, got {other:?}"),
            }
        }
        other => panic!("expected method call, got {other:?}"),
    }
}

#[test]
fn roblox_connect_with_anonymous_function_and_compound_assign() {
    let chunk = parse_ok(ROBLOX_SCRIPT);
    // stmt 3: remote.OnServerEvent:Connect(function(player, amount) ... end)
    let call = as_call_stmt(stmt_kind(&chunk, 3));
    match &*call.kind {
        ExprKind::MethodCall(m) => {
            assert_eq!(m.method.text, "Connect");
            // object is `remote.OnServerEvent`
            match &*m.object.kind {
                ExprKind::Field(f) => {
                    assert_eq!(f.name.text, "OnServerEvent");
                    assert_eq!(name_text(&f.object), "remote");
                }
                other => panic!("expected field object, got {other:?}"),
            }
            // single argument: an anonymous function
            let args = match &m.args {
                CallArgs::Paren { args, .. } => args,
                other => panic!("expected paren args, got {other:?}"),
            };
            assert_eq!(args.len(), 1);
            let func = match &*args[0].kind {
                ExprKind::Function(f) => f,
                other => panic!("expected anonymous function, got {other:?}"),
            };
            assert!(func.attributes.is_empty());
            assert_eq!(func.body.params.len(), 2, "player, amount");
            assert_eq!(func.body.params[0].name.text, "player");
            assert_eq!(func.body.params[1].name.text, "amount");
            assert!(func.body.vararg.is_none());

            // Inner body:
            //   local stats = player:FindFirstChild("leaderstats")
            //   if stats then stats.Points.Value += amount end
            let inner = &func.body.body.stmts;
            assert_eq!(inner.len(), 2);
            let local_stats = as_local(&inner[0].kind);
            assert_eq!(local_stats.bindings[0].name.text, "stats");

            // the `if` with the compound assign inside
            match &inner[1].kind {
                StatKind::If(ifs) => {
                    assert_eq!(name_text(&ifs.cond), "stats");
                    assert!(ifs.else_ifs.is_empty());
                    assert!(ifs.else_branch.is_none());
                    assert_eq!(ifs.then_branch.stmts.len(), 1);
                    match &ifs.then_branch.stmts[0].kind {
                        StatKind::CompoundAssign(ca) => {
                            assert_eq!(ca.op, CompoundOp::Add, "`+=`");
                            assert_eq!(name_text(&ca.value), "amount");
                            // target: stats.Points.Value (nested field access)
                            match &*ca.target.kind {
                                ExprKind::Field(outer) => {
                                    assert_eq!(outer.name.text, "Value");
                                    match &*outer.object.kind {
                                        ExprKind::Field(inner_f) => {
                                            assert_eq!(inner_f.name.text, "Points");
                                            assert_eq!(name_text(&inner_f.object), "stats");
                                        }
                                        other => {
                                            panic!("expected stats.Points, got {other:?}")
                                        }
                                    }
                                }
                                other => panic!("expected field target, got {other:?}"),
                            }
                        }
                        other => panic!("expected compound assign, got {other:?}"),
                    }
                }
                other => panic!("expected if statement, got {other:?}"),
            }
        }
        other => panic!("expected method call statement, got {other:?}"),
    }
}

#[test]
fn roblox_second_connect_prints() {
    let chunk = parse_ok(ROBLOX_SCRIPT);
    // stmt 4: Players.PlayerAdded:Connect(function(player) print("joined:", player.Name) end)
    let call = as_call_stmt(stmt_kind(&chunk, 4));
    match &*call.kind {
        ExprKind::MethodCall(m) => {
            assert_eq!(m.method.text, "Connect");
            let args = match &m.args {
                CallArgs::Paren { args, .. } => args,
                other => panic!("expected paren args, got {other:?}"),
            };
            let func = match &*args[0].kind {
                ExprKind::Function(f) => f,
                other => panic!("expected function, got {other:?}"),
            };
            assert_eq!(func.body.params.len(), 1);
            // print("joined:", player.Name)
            let print_call = as_call_stmt(&func.body.body.stmts[0].kind);
            match &*print_call.kind {
                ExprKind::Call(c) => {
                    assert_eq!(name_text(&c.func), "print");
                    match &c.args {
                        CallArgs::Paren { args, .. } => {
                            assert_eq!(args.len(), 2);
                            match &*args[0].kind {
                                ExprKind::Str(s) => assert_eq!(s.value, "joined:"),
                                other => panic!("expected string, got {other:?}"),
                            }
                            match &*args[1].kind {
                                ExprKind::Field(f) => assert_eq!(f.name.text, "Name"),
                                other => panic!("expected player.Name, got {other:?}"),
                            }
                        }
                        other => panic!("expected paren args, got {other:?}"),
                    }
                }
                other => panic!("expected print call, got {other:?}"),
            }
        }
        other => panic!("expected method call statement, got {other:?}"),
    }
}

// ===========================================================================
// (3) Generic functional utilities module (map/filter/reduce) with <T, U>
//     generics and function types.
// ===========================================================================

const FUNCTIONAL_MODULE: &str = r#"
local Functional = {}

function Functional.map<T, U>(list: {T}, f: (T) -> U): {U}
    local result = {}
    for i, v in ipairs(list) do
        result[i] = f(v)
    end
    return result
end

function Functional.filter<T>(list: {T}, predicate: (T) -> boolean): {T}
    local result = {}
    for _, v in ipairs(list) do
        if predicate(v) then
            table.insert(result, v)
        end
    end
    return result
end

function Functional.reduce<T, U>(list: {T}, f: (U, T) -> U, init: U): U
    local acc = init
    for _, v in ipairs(list) do
        acc = f(acc, v)
    end
    return acc
end

return Functional
"#;

#[test]
fn functional_top_level_shape() {
    let chunk = parse_ok(FUNCTIONAL_MODULE);
    // local Functional = {}   (0)
    // function map            (1)
    // function filter         (2)
    // function reduce         (3)
    // return Functional       (4)
    assert_eq!(stmts(&chunk).len(), 5);
    let local = as_local(stmt_kind(&chunk, 0));
    assert_eq!(local.bindings[0].name.text, "Functional");
}

#[test]
fn functional_map_generics_and_function_type_param() {
    let chunk = parse_ok(FUNCTIONAL_MODULE);
    // function Functional.map<T, U>(list: {T}, f: (T) -> U): {U}
    let f = as_function(stmt_kind(&chunk, 1));
    assert_eq!(f.name.base.text, "Functional");
    assert_eq!(f.name.path[0].text, "map");

    // generics <T, U>
    assert_eq!(f.body.generics.len(), 2, "<T, U>");
    assert_eq!(f.body.generics[0].name.text, "T");
    assert!(!f.body.generics[0].is_pack);
    assert!(f.body.generics[0].default.is_none());
    assert_eq!(f.body.generics[1].name.text, "U");
    assert!(!f.body.generics[1].is_pack);

    // params: list: {T}, f: (T) -> U
    assert_eq!(f.body.params.len(), 2);
    assert_eq!(f.body.params[0].name.text, "list");
    // {T} array type
    match &*f.body.params[0].ty.as_ref().expect("list type").kind {
        TypeKind::Table(t) => {
            let arr = t.array.as_ref().expect("array element type {T}");
            match &*arr.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "T"),
                other => panic!("expected element T, got {other:?}"),
            }
            assert!(t.props.is_empty());
            assert!(t.indexer.is_none());
        }
        other => panic!("expected array table type, got {other:?}"),
    }
    // f: (T) -> U
    assert_eq!(f.body.params[1].name.text, "f");
    match &*f.body.params[1].ty.as_ref().expect("f type").kind {
        TypeKind::Function(ft) => {
            assert_eq!(ft.params.len(), 1);
            match &*ft.params[0].ty.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "T"),
                other => panic!("expected (T), got {other:?}"),
            }
            match &*ft.return_type.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "U"),
                other => panic!("expected -> U, got {other:?}"),
            }
        }
        other => panic!("expected function type for f, got {other:?}"),
    }
    // return type: {U}
    match &*f.body.return_type.as_ref().expect("return {U}").kind {
        TypeKind::Table(t) => {
            let arr = t.array.as_ref().expect("array {U}");
            match &*arr.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "U"),
                other => panic!("expected element U, got {other:?}"),
            }
        }
        other => panic!("expected {{U}} return type, got {other:?}"),
    }
}

#[test]
fn functional_map_generic_for_loop_body() {
    let chunk = parse_ok(FUNCTIONAL_MODULE);
    let f = as_function(stmt_kind(&chunk, 1));
    // body: local result = {} ; for i,v in ipairs(list) do ... end ; return result
    let body = &f.body.body.stmts;
    assert_eq!(body.len(), 3);
    // generic for
    match &body[1].kind {
        StatKind::GenericFor(gf) => {
            assert_eq!(gf.vars.len(), 2, "i, v");
            assert_eq!(gf.vars[0].name.text, "i");
            assert_eq!(gf.vars[1].name.text, "v");
            assert_eq!(gf.exprs.len(), 1, "single call expr: ipairs(list)");
            match &*gf.exprs[0].kind {
                ExprKind::Call(c) => assert_eq!(name_text(&c.func), "ipairs"),
                other => panic!("expected ipairs call, got {other:?}"),
            }
            // body: result[i] = f(v)
            assert_eq!(gf.body.stmts.len(), 1);
            match &gf.body.stmts[0].kind {
                StatKind::Assign(a) => {
                    assert_eq!(a.targets.len(), 1);
                    match &*a.targets[0].kind {
                        ExprKind::Index(ix) => {
                            assert_eq!(name_text(&ix.object), "result");
                            assert_eq!(name_text(&ix.index), "i");
                        }
                        other => panic!("expected index target result[i], got {other:?}"),
                    }
                    match &*a.values[0].kind {
                        ExprKind::Call(c) => {
                            assert_eq!(name_text(&c.func), "f");
                            match &c.args {
                                CallArgs::Paren { args, .. } => {
                                    assert_eq!(args.len(), 1);
                                    assert_eq!(name_text(&args[0]), "v");
                                }
                                other => panic!("expected paren args, got {other:?}"),
                            }
                        }
                        other => panic!("expected f(v) call, got {other:?}"),
                    }
                }
                other => panic!("expected assignment, got {other:?}"),
            }
        }
        other => panic!("expected generic for, got {other:?}"),
    }
}

#[test]
fn functional_reduce_multi_param_function_type() {
    let chunk = parse_ok(FUNCTIONAL_MODULE);
    // function Functional.reduce<T, U>(list: {T}, f: (U, T) -> U, init: U): U
    let f = as_function(stmt_kind(&chunk, 3));
    assert_eq!(f.name.path[0].text, "reduce");
    assert_eq!(f.body.generics.len(), 2);
    assert_eq!(f.body.params.len(), 3, "list, f, init");
    // f: (U, T) -> U  — two-param function type
    match &*f.body.params[1].ty.as_ref().expect("f type").kind {
        TypeKind::Function(ft) => {
            assert_eq!(ft.params.len(), 2, "(U, T)");
            match &*ft.params[0].ty.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "U"),
                other => panic!("expected U, got {other:?}"),
            }
            match &*ft.params[1].ty.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "T"),
                other => panic!("expected T, got {other:?}"),
            }
            match &*ft.return_type.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "U"),
                other => panic!("expected -> U, got {other:?}"),
            }
        }
        other => panic!("expected function type, got {other:?}"),
    }
    // init: U
    match &*f.body.params[2].ty.as_ref().expect("init type").kind {
        TypeKind::Reference(r) => assert_eq!(r.name.text, "U"),
        other => panic!("expected init: U, got {other:?}"),
    }
    // return type : U
    match &*f.body.return_type.as_ref().expect("return U").kind {
        TypeKind::Reference(r) => assert_eq!(r.name.text, "U"),
        other => panic!("expected return U, got {other:?}"),
    }
}

// ===========================================================================
// (4) Strict module: --!strict, exported types, string interpolation in logs,
//     compound assignment, `continue` in loops, if-else *expressions*.
// ===========================================================================

const STRICT_MODULE: &str = r#"
--!strict
export type Status = "ok" | "error" | "pending"

export type Result = {
    status: Status,
    code: number,
}

local function classify(code: number): Status
    local label = if code == 0 then "ok" elseif code < 0 then "pending" else "error"
    return label
end

local function process(codes: {number}): number
    local total = 0
    for _, code in ipairs(codes) do
        if code < 0 then
            continue
        end
        total += code
        print(`processed code {code}, running total = {total}`)
    end
    return total
end

return {
    classify = classify,
    process = process,
}
"#;

#[test]
fn strict_top_level_shape_and_directive_comment() {
    let result = parse(STRICT_MODULE);
    assert!(!result.has_errors(), "strict module should parse cleanly");
    let chunk = &result.chunk;
    // export type Status   (0)
    // export type Result   (1)
    // local function classify (2)
    // local function process  (3)
    // return { ... }       (4)
    assert_eq!(stmts(chunk).len(), 5);

    // The `--!strict` directive is captured as a comment, not a statement.
    assert!(
        result.comments.iter().any(|c| c.text.contains("!strict")),
        "the --!strict directive should be captured as a comment; got {:?}",
        result.comments
    );
}

#[test]
fn strict_status_union_of_string_singletons() {
    let chunk = parse_ok(STRICT_MODULE);
    // export type Status = "ok" | "error" | "pending"
    let alias = as_type_alias(stmt_kind(&chunk, 0));
    assert!(alias.export);
    assert_eq!(alias.name.text, "Status");
    match &*alias.ty.kind {
        TypeKind::Union(members) => {
            assert_eq!(members.len(), 3, "three string singletons");
            let expected = ["ok", "error", "pending"];
            for (m, exp) in members.iter().zip(expected) {
                match &*m.kind {
                    TypeKind::String(s) => assert_eq!(s.value, exp),
                    other => panic!("expected string singleton {exp}, got {other:?}"),
                }
            }
        }
        other => panic!("expected union type, got {other:?}"),
    }
}

#[test]
fn strict_result_record_type() {
    let chunk = parse_ok(STRICT_MODULE);
    // export type Result = { status: Status, code: number }
    let alias = as_type_alias(stmt_kind(&chunk, 1));
    assert_eq!(alias.name.text, "Result");
    match &*alias.ty.kind {
        TypeKind::Table(t) => {
            assert_eq!(t.props.len(), 2);
            assert_eq!(t.props[0].name.text, "status");
            match &*t.props[0].ty.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "Status"),
                other => panic!("expected Status, got {other:?}"),
            }
            assert_eq!(t.props[1].name.text, "code");
            match &*t.props[1].ty.kind {
                TypeKind::Reference(r) => assert_eq!(r.name.text, "number"),
                other => panic!("expected number, got {other:?}"),
            }
        }
        other => panic!("expected table type, got {other:?}"),
    }
}

#[test]
fn strict_if_else_expression() {
    let chunk = parse_ok(STRICT_MODULE);
    // local function classify ... : local label = if .. then .. elseif .. else ..
    let lf = match stmt_kind(&chunk, 2) {
        StatKind::LocalFunction(lf) => lf,
        other => panic!("expected local function, got {other:?}"),
    };
    assert_eq!(lf.name.text, "classify");
    assert_eq!(lf.body.params.len(), 1);
    // first body stmt: local label = if-else expression
    let local_label = as_local(&lf.body.body.stmts[0].kind);
    assert_eq!(local_label.bindings[0].name.text, "label");
    match &*local_label.values[0].kind {
        ExprKind::IfElse(ie) => {
            // cond: code == 0
            match &*ie.cond.kind {
                ExprKind::Binary(b) => assert_eq!(b.op, BinOp::Eq),
                other => panic!("expected `==` cond, got {other:?}"),
            }
            // then "ok"
            match &*ie.then_expr.kind {
                ExprKind::Str(s) => assert_eq!(s.value, "ok"),
                other => panic!("expected then \"ok\", got {other:?}"),
            }
            // one elseif: code < 0 then "pending"
            assert_eq!(ie.else_ifs.len(), 1, "one elseif branch");
            match &*ie.else_ifs[0].cond.kind {
                ExprKind::Binary(b) => assert_eq!(b.op, BinOp::Lt),
                other => panic!("expected `<` in elseif, got {other:?}"),
            }
            match &*ie.else_ifs[0].result.kind {
                ExprKind::Str(s) => assert_eq!(s.value, "pending"),
                other => panic!("expected \"pending\", got {other:?}"),
            }
            // else "error"
            match &*ie.else_expr.kind {
                ExprKind::Str(s) => assert_eq!(s.value, "error"),
                other => panic!("expected else \"error\", got {other:?}"),
            }
        }
        other => panic!("expected if/else expression, got {other:?}"),
    }
}

#[test]
fn strict_continue_compound_and_interpolation() {
    let chunk = parse_ok(STRICT_MODULE);
    // local function process(codes: {number}): number
    let lf = match stmt_kind(&chunk, 3) {
        StatKind::LocalFunction(lf) => lf,
        other => panic!("expected local function, got {other:?}"),
    };
    assert_eq!(lf.name.text, "process");
    // body: local total = 0 ; for ... do ... end ; return total
    let body = &lf.body.body.stmts;
    assert_eq!(body.len(), 3);

    let for_loop = match &body[1].kind {
        StatKind::GenericFor(gf) => gf,
        other => panic!("expected generic for, got {other:?}"),
    };
    // for _, code in ipairs(codes) do
    assert_eq!(for_loop.vars.len(), 2);
    assert_eq!(for_loop.vars[0].name.text, "_");
    assert_eq!(for_loop.vars[1].name.text, "code");

    // Loop body:
    //   if code < 0 then continue end
    //   total += code
    //   print(`...{code}...{total}`)
    let loop_body = &for_loop.body.stmts;
    assert_eq!(loop_body.len(), 3);

    // if code < 0 then continue end
    match &loop_body[0].kind {
        StatKind::If(ifs) => {
            assert_eq!(ifs.then_branch.stmts.len(), 1);
            assert!(
                matches!(ifs.then_branch.stmts[0].kind, StatKind::Continue),
                "expected `continue`, got {:?}",
                ifs.then_branch.stmts[0].kind
            );
        }
        other => panic!("expected if, got {other:?}"),
    }

    // total += code
    match &loop_body[1].kind {
        StatKind::CompoundAssign(ca) => {
            assert_eq!(ca.op, CompoundOp::Add);
            assert_eq!(name_text(&ca.target), "total");
            assert_eq!(name_text(&ca.value), "code");
        }
        other => panic!("expected compound assign, got {other:?}"),
    }

    // print(`processed code {code}, running total = {total}`)
    let print_call = as_call_stmt(&loop_body[2].kind);
    match &*print_call.kind {
        ExprKind::Call(c) => {
            assert_eq!(name_text(&c.func), "print");
            let args = match &c.args {
                CallArgs::Paren { args, .. } => args,
                other => panic!("expected paren args, got {other:?}"),
            };
            assert_eq!(args.len(), 1);
            match &*args[0].kind {
                ExprKind::InterpString(interp) => {
                    // parts: String("processed code "), Expr(code),
                    //        String(", running total = "), Expr(total)
                    // Count the embedded expressions and check their names.
                    let exprs: Vec<&Expr> = interp
                        .parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Expr(e) => Some(e),
                            InterpPart::String(_) => None,
                        })
                        .collect();
                    assert_eq!(exprs.len(), 2, "two interpolated expressions");
                    assert_eq!(name_text(exprs[0]), "code");
                    assert_eq!(name_text(exprs[1]), "total");

                    // Literal text parts present and decoded.
                    let strings: Vec<&str> = interp
                        .parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::String(s) => Some(s.as_str()),
                            InterpPart::Expr(_) => None,
                        })
                        .collect();
                    assert!(
                        strings.iter().any(|s| s.contains("processed code")),
                        "literal text should be preserved; got {strings:?}"
                    );
                    assert!(
                        strings.iter().any(|s| s.contains("running total")),
                        "literal text should be preserved; got {strings:?}"
                    );
                }
                other => panic!("expected interpolated string, got {other:?}"),
            }
        }
        other => panic!("expected print call, got {other:?}"),
    }

    // return total
    let ret = as_return(&body[2].kind);
    assert_eq!(name_text(&ret.exprs[0]), "total");
}

#[test]
fn strict_return_table_of_functions() {
    let chunk = parse_ok(STRICT_MODULE);
    // return { classify = classify, process = process }
    let ret = as_return(stmt_kind(&chunk, 4));
    assert_eq!(ret.exprs.len(), 1);
    match &*ret.exprs[0].kind {
        ExprKind::Table(t) => {
            assert_eq!(t.fields.len(), 2);
            let names: Vec<&str> = t
                .fields
                .iter()
                .map(|f| match &f.kind {
                    TableFieldKind::Named { name, .. } => name.text.as_str(),
                    other => panic!("expected named field, got {other:?}"),
                })
                .collect();
            assert_eq!(names, vec!["classify", "process"]);
        }
        other => panic!("expected table constructor, got {other:?}"),
    }
}
