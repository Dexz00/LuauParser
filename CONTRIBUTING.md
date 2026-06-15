# Contributing to luau-parser

Thanks for your interest in improving `luau-parser`! Contributions of all kinds
are welcome — bug reports, failing-test repros, new test cases, and code.

## Getting started

```sh
git clone https://github.com/Dexz00/LuauParser.git
cd LuauParser
cargo build
cargo test
```

The crate has **zero external dependencies** (pure `std`), so a stable Rust
toolchain (1.70+) is all you need.

## Before opening a pull request

The CI gate runs three checks on Linux and Windows. Please run them locally:

```sh
cargo fmt --all -- --check       # formatting
cargo clippy --all-targets -- -D warnings   # lints (must be clean)
cargo test --all-targets         # the full test suite
cargo test --doc                 # doctests
```

`cargo fmt --all` (without `--check`) will auto-format your changes.

## Project layout

| Path | What lives there |
|------|------------------|
| `src/position.rs` | `Position` / `Span` (byte offset + line/column) |
| `src/token.rs` | `TokenKind`, `Token`, decoded string/number payloads |
| `src/lexer.rs` | source text → token stream (+ comments, lex diagnostics) |
| `src/ast.rs` | the entire typed AST (`Stat` / `Expr` / `Type` families) |
| `src/error.rs` | `Diagnostic` / `Severity` |
| `src/parser/mod.rs` | the `Parser` struct, token-stream helpers, recovery |
| `src/parser/stmt.rs` | blocks & statements, function bodies, bindings, attributes |
| `src/parser/expr.rs` | expressions, call args, tables, interpolated strings |
| `src/parser/types.rs` | type annotations, type packs, generic parameter lists |
| `src/bin/luau-parse.rs` | the `luau-parse` CLI |
| `tests/` | integration tests, one file per area |

Private helper methods are prefixed by their module: `ex_` (expr), `st_`
(stmt), `ty_` (types), so they don't collide in the shared `impl Parser`.

## Guiding principles

- **Match reference Luau.** The source of truth is the official grammar
  (<https://luau.org/grammar>) and syntax docs (<https://luau.org/syntax>). When
  fixing a divergence, cite the relevant rule in your PR.
- **Never panic, never overflow.** The parser must always return; malformed or
  pathological input is handled with diagnostics and error nodes, not crashes.
  Recursion is guarded and left-nested chains are length-capped.
- **Assert on structure, not just success.** A good test inspects the AST
  (node kinds, fields, decoded values, spans) — not merely `!has_errors()`.
- **Keep spans accurate.** Every node's span should cover exactly its source.

## Adding or fixing grammar

1. Add the construct to `src/ast.rs` if a new node shape is needed.
2. Implement parsing in the relevant `src/parser/*.rs` file.
3. Add focused tests in the matching `tests/*.rs` file (a spec-correct test that
   would fail before your change and pass after).
4. Run the checks above.

## Reporting bugs

Please include a **minimal Luau snippet** that reproduces the issue, what a
correct parser should produce, and what `luau-parser` actually produces
(`cargo run --bin luau-parse -- yourfile.luau` prints the AST;
`--check` prints diagnostics; `--tokens` prints the token stream).
