# luau-parser

[![CI](https://github.com/Dexz00/LuauParser/actions/workflows/ci.yml/badge.svg)](https://github.com/Dexz00/LuauParser/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust](https://img.shields.io/badge/rust-1.70%2B-orange.svg)](https://www.rust-lang.org)

A complete, dependency-free parser for the [Luau](https://luau.org) programming
language — Roblox's gradually-typed dialect of Lua 5.1 — written in safe Rust.

It is a hand-written, two-stage front end: a **lexer** turns source text into a
flat token stream, and a **recursive-descent parser** builds a fully typed
[AST](#ast-overview). The parser does **error recovery**, so even malformed
input yields a best-effort tree plus a list of diagnostics — it never panics and
never overflows the stack.

- **Zero dependencies** — pure `std`, `#![forbid(unsafe_code)]`.
- **Full Luau grammar** — implemented against the [official EBNF](https://luau.org/grammar).
- **Spans everywhere** — every token and node carries byte offsets + 1-based line/column.
- **Error recovery** — partial AST + sorted diagnostics for broken input.
- **Crash-proof** — bounded diagnostics and no stack overflow on adversarial input.
- **~5,400 lines of source**, **485 tests** (484 integration/unit + 1 doctest), clippy-clean.

## Supported syntax

Everything in Lua 5.1 plus the Luau extensions:

| Area | Covered |
|------|---------|
| Numbers | decimal, float, exponent, hex (`0xFF`), binary (`0b1010`), `_` separators |
| Strings | single/double, all escapes (`\n \xHH \u{…} \ddd \z` + line continuation), long strings `[==[…]==]` |
| String interpolation | `` `value = {x}` ``, nested braces, `\{` escape, as call argument |
| Operators | full precedence/associativity, floor division `//`, compound assignment (`+= -= *= /= //= %= ^= ..=`) |
| Statements | `local`/`const`, multi-assignment, `do`/`while`/`repeat`, numeric & generic `for`, `if`/`elseif`/`else`, `function` (dotted/method names), `break`, `continue`, `return` |
| Expressions | tables, calls (`f()`, `f{}`, `f"s"`), method calls, suffix chains, `if`/`else` expression, type assertion `::`, varargs |
| Types | references & generics, unions/intersections/optionals, function types, type packs, variadic & generic packs, table types with `read`/`write`, `typeof`, singleton string/bool types |
| Type aliases | `type`/`export type`, generics with defaults, `type function` |
| Attributes | `@native`, `@[deprecated("…"), inline]` on functions and local functions |
| Contextual keywords | `type`, `export`, `continue`, `typeof`, `read`, `write`, `const` remain usable as identifiers |

## Install

This is a standard Cargo crate. Add it as a path/git dependency:

```toml
[dependencies]
luau-parser = { path = "." }
```

Requires Rust 1.70+.

## Library usage

```rust
use luau_parser::{parse, ast::StatKind};

let result = parse(r#"
    --!strict
    local function greet(name: string): string
        return `hello, {name}!`
    end
"#);

assert!(!result.has_errors());
for diag in &result.diagnostics {
    eprintln!("{diag}"); // "error at 3:5-3:10: ..."
}

// Walk the tree — every node has `.kind` and `.span`.
for stmt in &result.chunk.block.stmts {
    if let StatKind::LocalFunction(f) = &stmt.kind {
        println!("local function `{}` at {}", f.name.text, stmt.span);
    }
}
```

`parse` returns a [`ParseResult`]:

```rust
pub struct ParseResult {
    pub chunk: Chunk,               // the (possibly partial) AST
    pub diagnostics: Vec<Diagnostic>, // sorted by source position
    pub comments: Vec<Comment>,     // captured separately from the token stream
}
```

Need just the tokens? Use `tokenize`:

```rust
let lexed = luau_parser::tokenize("local x = 0xFF");
for tok in &lexed.tokens {
    println!("{:?} @ {}", tok.kind, tok.span);
}
```

### Walking the AST

There is no built-in visitor; traversal is a plain recursive `match` on the
node kinds. A complete, runnable AST walker (counting declarations, calls and
expressions) lives in [`examples/walk_ast.rs`](examples/walk_ast.rs):

```sh
cargo run --example walk_ast
```

## Command-line tool

The crate ships a small CLI, `luau-parse`:

```sh
# Pretty-print the AST of a file (or stdin)
cargo run --bin luau-parse -- script.luau

# Print the token stream
cargo run --bin luau-parse -- --tokens script.luau

# Only report diagnostics; exit code is non-zero on error
cargo run --bin luau-parse -- --check script.luau
echo $?

# Read from stdin
echo 'local x = 1 + 2' | cargo run --bin luau-parse -- -
```

Diagnostics are printed with a caret pointing at the offending span; very long
lines and huge diagnostic counts are truncated so pathological input stays
readable.

## AST overview

The tree lives in [`luau_parser::ast`]. Three node families dominate, each a
thin `{ kind, span }` wrapper so every node exposes a uniform `.span`:

- [`Stat`] / `StatKind` — statements (`Local`, `Assign`, `If`, `NumericFor`, `Function`, `TypeAlias`, …)
- [`Expr`] / `ExprKind` — expressions (`Binary`, `Call`, `Table`, `IfElse`, `InterpString`, `TypeAssertion`, …)
- [`Type`] / `TypeKind` — type annotations (`Reference`, `Union`, `Function`, `Table`, `Pack`, `Optional`, …)

`Expr.kind` and `Type.kind` are boxed, so match through them with `&*expr.kind`:

```rust
use luau_parser::ast::{ExprKind, BinOp};

if let ExprKind::Binary(b) = &*expr.kind {
    assert_eq!(b.op, BinOp::Add);
}
```

Operator precedence and associativity follow reference Luau exactly — e.g.
`-2^2` parses as `-(2^2)` and `a .. b .. c` is right-associative.

## Error recovery & robustness

- **Recovery.** On a syntax error the parser records a [`Diagnostic`],
  synthesizes an `Error` node (`StatKind::Error` / `ExprKind::Error` /
  `TypeKind::Error`), resynchronizes, and keeps going — so you always get a
  tree and the *full* set of problems, not just the first.
- **No panics, no stack overflow.** `parse` runs on a worker thread with a
  large stack, and a recursion/chain guard caps nesting at **1000 levels**
  (matching reference Luau's recursion limit). Beyond that it emits a single
  *"too deeply nested"* diagnostic instead of crashing. Inputs like 100,000
  nested parentheses, tables, or left-associative `1+1+…` chains are handled
  gracefully.

### Known limitations

- Decoded strings are stored as UTF-8 `String`, so a `\u{…}` escape naming a
  surrogate code point (`U+D800..=U+DFFF`) is reported as an error rather than
  encoded into a byte string. All non-surrogate code points up to `U+10FFFF`
  work.
- Per the official number grammar, only hex/binary **integers** and decimal
  floats are accepted; C-style hex floats (`0x1p4`) are reported as malformed,
  matching reference Luau.

## Project layout

```
src/
  lib.rs            public API: parse(), tokenize(), ParseResult
  position.rs       Position / Span (byte offset + line/column)
  token.rs          TokenKind, Token, StringValue, Comment
  error.rs          Diagnostic / Severity
  ast.rs            the entire typed AST
  lexer.rs          source text -> tokens (+ comments, diagnostics)
  parser/
    mod.rs          Parser struct, token-stream mechanics, recovery, depth guard
    expr.rs         expressions (precedence climbing, suffix chains, tables, interp)
    stmt.rs         blocks, statements, function bodies, bindings, attributes
    types.rs        type annotations, type packs, generic parameter lists
  bin/luau-parse.rs the CLI
tests/              11 integration suites (lexer, expressions, statements, types,
                    generics/packs, string interp, attributes, spans, error
                    recovery, robustness, real-world)
```

## Development

```sh
cargo test                 # run all 485 tests
cargo clippy --all-targets # lint (clean)
cargo fmt                  # format
cargo build --release      # optimized build (LTO)
```

## License

Dual-licensed under MIT or Apache-2.0.
