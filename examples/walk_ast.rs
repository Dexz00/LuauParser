//! Example: parse a Luau program and walk its AST.
//!
//! Run with:
//!
//! ```sh
//! cargo run --example walk_ast
//! ```
//!
//! It parses an embedded program, reports any diagnostics, then recursively
//! walks the tree to collect a few statistics and list the top-level
//! declarations. Use it as a starting point for your own AST traversals
//! (linters, analyzers, transformers).

use luau_parser::ast::*;
use luau_parser::parse;

const SOURCE: &str = r#"
--!strict
local Players = game:GetService("Players")

type Vector2 = { x: number, y: number }

local function add(a: Vector2, b: Vector2): Vector2
    return { x = a.x + b.x, y = a.y + b.y }
end

local total = 0
for i = 1, 10 do
    if i % 2 == 0 then continue end
    total += i
    print(`partial sum = {total}`)
end

return add
"#;

fn main() {
    let result = parse(SOURCE);

    // 1. Diagnostics (empty for this valid program).
    println!("diagnostics: {}", result.diagnostics.len());
    for d in &result.diagnostics {
        println!("  {d}");
    }

    // 2. Walk the whole tree to count a few things.
    let block = &result.chunk.block;
    let mut stats = Stats::default();
    walk_block(block, &mut stats);

    println!("top-level statements: {}", block.stmts.len());
    println!("functions declared:   {}", stats.functions);
    println!("locals declared:      {}", stats.locals);
    println!("call expressions:     {}", stats.calls);
    println!("total expressions:    {}", stats.exprs);

    // 3. List the names introduced by top-level declarations.
    println!("top-level declarations:");
    for stmt in &block.stmts {
        match &stmt.kind {
            StatKind::Local(l) => {
                for binding in &l.bindings {
                    println!("  local {}", binding.name.text);
                }
            }
            StatKind::LocalFunction(f) => println!("  local function {}", f.name.text),
            StatKind::Function(f) => println!("  function {}", f.name.base.text),
            StatKind::TypeAlias(t) => println!("  type {}", t.name.text),
            _ => {}
        }
    }
}

#[derive(Default)]
struct Stats {
    functions: usize,
    locals: usize,
    calls: usize,
    exprs: usize,
}

fn walk_block(block: &Block, s: &mut Stats) {
    for stmt in &block.stmts {
        walk_stmt(stmt, s);
    }
}

fn walk_stmt(stmt: &Stat, s: &mut Stats) {
    match &stmt.kind {
        StatKind::Local(l) => {
            s.locals += 1;
            for value in &l.values {
                walk_expr(value, s);
            }
        }
        StatKind::Function(f) => {
            s.functions += 1;
            walk_block(&f.body.body, s);
        }
        StatKind::LocalFunction(f) => {
            s.functions += 1;
            walk_block(&f.body.body, s);
        }
        StatKind::Call(e) => walk_expr(e, s),
        StatKind::Assign(a) => {
            for e in a.targets.iter().chain(&a.values) {
                walk_expr(e, s);
            }
        }
        StatKind::CompoundAssign(a) => {
            walk_expr(&a.target, s);
            walk_expr(&a.value, s);
        }
        StatKind::Do(b) => walk_block(b, s),
        StatKind::While(w) => {
            walk_expr(&w.cond, s);
            walk_block(&w.body, s);
        }
        StatKind::Repeat(r) => {
            walk_block(&r.body, s);
            walk_expr(&r.cond, s);
        }
        StatKind::If(i) => {
            walk_expr(&i.cond, s);
            walk_block(&i.then_branch, s);
            for ei in &i.else_ifs {
                walk_expr(&ei.cond, s);
                walk_block(&ei.body, s);
            }
            if let Some(b) = &i.else_branch {
                walk_block(b, s);
            }
        }
        StatKind::NumericFor(f) => {
            walk_expr(&f.start, s);
            walk_expr(&f.end, s);
            if let Some(step) = &f.step {
                walk_expr(step, s);
            }
            walk_block(&f.body, s);
        }
        StatKind::GenericFor(f) => {
            for e in &f.exprs {
                walk_expr(e, s);
            }
            walk_block(&f.body, s);
        }
        StatKind::Return(r) => {
            for e in &r.exprs {
                walk_expr(e, s);
            }
        }
        // Break / Continue / TypeAlias / TypeFunction / Error: no sub-expressions to walk.
        _ => {}
    }
}

fn walk_expr(expr: &Expr, s: &mut Stats) {
    s.exprs += 1;
    match &*expr.kind {
        ExprKind::Binary(b) => {
            walk_expr(&b.lhs, s);
            walk_expr(&b.rhs, s);
        }
        ExprKind::Unary(u) => walk_expr(&u.expr, s),
        ExprKind::Paren(e) => walk_expr(e, s),
        ExprKind::Field(f) => walk_expr(&f.object, s),
        ExprKind::Index(i) => {
            walk_expr(&i.object, s);
            walk_expr(&i.index, s);
        }
        ExprKind::Call(c) => {
            s.calls += 1;
            walk_expr(&c.func, s);
            walk_args(&c.args, s);
        }
        ExprKind::MethodCall(c) => {
            s.calls += 1;
            walk_expr(&c.object, s);
            walk_args(&c.args, s);
        }
        ExprKind::Table(t) => walk_table_fields(&t.fields, s),
        ExprKind::Function(f) => walk_block(&f.body.body, s),
        ExprKind::TypeAssertion(t) => walk_expr(&t.expr, s),
        ExprKind::IfElse(i) => {
            walk_expr(&i.cond, s);
            walk_expr(&i.then_expr, s);
            for ei in &i.else_ifs {
                walk_expr(&ei.cond, s);
                walk_expr(&ei.result, s);
            }
            walk_expr(&i.else_expr, s);
        }
        ExprKind::InterpString(interp) => {
            for part in &interp.parts {
                if let InterpPart::Expr(e) = part {
                    walk_expr(e, s);
                }
            }
        }
        // Literals, names, varargs and error nodes have no children.
        _ => {}
    }
}

fn walk_args(args: &CallArgs, s: &mut Stats) {
    match args {
        CallArgs::Paren { args, .. } => {
            for e in args {
                walk_expr(e, s);
            }
        }
        CallArgs::Table(t) => walk_table_fields(&t.fields, s),
        CallArgs::Str { .. } => {}
    }
}

fn walk_table_fields(fields: &[TableField], s: &mut Stats) {
    for field in fields {
        match &field.kind {
            TableFieldKind::Indexed { key, value } => {
                walk_expr(key, s);
                walk_expr(value, s);
            }
            TableFieldKind::Named { value, .. } => walk_expr(value, s),
            TableFieldKind::Positional(e) => walk_expr(e, s),
        }
    }
}
