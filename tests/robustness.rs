//! Robustness integration tests for `luau-parser`.
//!
//! Category: degenerate / boundary inputs.
//!   * empty / whitespace-only / comment-only sources -> no errors, empty block,
//!     comments still collected;
//!   * pathologically deep input (thousands of nested parens / tables / do-end /
//!     left-associative `1+1+...`) is handled WITHOUT a panic or stack overflow:
//!     `parse()` returns and reports a "too deeply nested" / "too long" error
//!     diagnostic rather than crashing;
//!   * moderately deep but valid input (depth ~100) parses with NO errors and a
//!     correctly shaped tree;
//!   * Luau identifiers are ASCII-only (a non-ASCII identifier is a lex/parse
//!     error), but Unicode inside string/comment payloads is perfectly fine.
//!
//! Assertions inspect the AST *structure* (statement / expression kinds, nesting
//! counts, decoded payloads, operator kinds, spans) — not merely `!has_errors()`.

use luau_parser::ast::*;
use luau_parser::{parse, tokenize, Severity};

// ===========================================================================
// Helpers
// ===========================================================================

/// Parse `src`, assert it produced no error-severity diagnostics, return the chunk.
fn parse_ok(src: &str) -> Chunk {
    let result = parse(src);
    assert!(
        !result.has_errors(),
        "expected no errors for {src:?}, got: {:?}",
        result.errors().collect::<Vec<_>>()
    );
    result.chunk
}

/// Parse `src` expecting at least one error diagnostic; return the diagnostics.
fn parse_err(src: &str) -> Vec<luau_parser::Diagnostic> {
    let result = parse(src);
    assert!(
        result.has_errors(),
        "expected at least one error diagnostic for input (len {}), got none",
        src.len()
    );
    result.diagnostics
}

/// Borrow the single statement of a one-statement chunk.
fn only_stmt(chunk: &Chunk) -> &Stat {
    assert_eq!(
        chunk.block.stmts.len(),
        1,
        "expected exactly one top-level statement"
    );
    &chunk.block.stmts[0]
}

/// Whether any diagnostic's message contains `needle` (case-sensitive substring).
fn has_diag_containing(diags: &[luau_parser::Diagnostic], needle: &str) -> bool {
    diags.iter().any(|d| d.message.contains(needle))
}

/// Count how deeply `ExprKind::Paren` is nested starting at `expr`.
fn paren_depth(mut expr: &Expr) -> usize {
    let mut depth = 0;
    while let ExprKind::Paren(inner) = &*expr.kind {
        depth += 1;
        expr = inner;
    }
    depth
}

/// Count how deeply `StatKind::Do` blocks are nested starting at `block`.
/// Each level must contain exactly one statement (a nested `do ... end`) until
/// the innermost.
fn do_depth(mut block: &Block) -> usize {
    let mut depth = 0;
    loop {
        if block.stmts.len() != 1 {
            break;
        }
        match &block.stmts[0].kind {
            StatKind::Do(inner) => {
                depth += 1;
                block = inner;
            }
            _ => break,
        }
    }
    depth
}

// ===========================================================================
// Empty / whitespace / comment-only inputs
// ===========================================================================

#[test]
fn empty_input_no_errors_empty_block() {
    let result = parse("");
    assert!(
        !result.has_errors(),
        "empty input should not error: {:?}",
        result.diagnostics
    );
    assert!(
        result.chunk.block.stmts.is_empty(),
        "empty input -> empty block"
    );
    assert!(result.comments.is_empty(), "empty input -> no comments");
    // The chunk span over empty input is degenerate (start == end at offset 0).
    assert_eq!(result.chunk.span.start.offset, 0);
    assert_eq!(result.chunk.span.start.line, 1);
    assert_eq!(result.chunk.span.start.column, 1);
}

#[test]
fn whitespace_only_no_errors_empty_block() {
    let result = parse("   \t\n\r\n  \n\t  ");
    assert!(
        !result.has_errors(),
        "whitespace-only input should not error: {:?}",
        result.diagnostics
    );
    assert!(
        result.chunk.block.stmts.is_empty(),
        "whitespace-only -> empty block"
    );
    assert!(result.comments.is_empty(), "whitespace-only -> no comments");
}

#[test]
fn line_comment_only_no_errors_empty_block() {
    let src = "-- just a comment\n-- and another";
    let result = parse(src);
    assert!(
        !result.has_errors(),
        "comment-only input should not error: {:?}",
        result.diagnostics
    );
    assert!(
        result.chunk.block.stmts.is_empty(),
        "comment-only -> empty block"
    );
    assert_eq!(result.comments.len(), 2, "two line comments expected");
    assert!(
        !result.comments[0].is_block,
        "line comment should not be a block comment"
    );
    assert_eq!(result.comments[0].text, " just a comment");
    assert_eq!(result.comments[1].text, " and another");
}

#[test]
fn block_comment_only_no_errors_empty_block() {
    let src = "--[[ a\nmultiline\nblock comment ]]";
    let result = parse(src);
    assert!(
        !result.has_errors(),
        "block-comment-only input should not error: {:?}",
        result.diagnostics
    );
    assert!(
        result.chunk.block.stmts.is_empty(),
        "block-comment-only -> empty block"
    );
    assert_eq!(result.comments.len(), 1, "one block comment expected");
    assert!(
        result.comments[0].is_block,
        "should be flagged as a block comment"
    );
    assert!(
        result.comments[0].text.contains("multiline"),
        "block comment text should be preserved: {:?}",
        result.comments[0].text
    );
}

#[test]
fn comment_and_whitespace_mix_no_errors() {
    let src = "\n\n   -- leading\n\t\n--[[ block ]]   \n   ";
    let result = parse(src);
    assert!(
        !result.has_errors(),
        "mixed comments/ws should not error: {:?}",
        result.diagnostics
    );
    assert!(result.chunk.block.stmts.is_empty());
    assert_eq!(result.comments.len(), 2);
    assert!(!result.comments[0].is_block);
    assert!(result.comments[1].is_block);
}

#[test]
fn tokenize_empty_yields_only_eof() {
    let lexed = tokenize("");
    assert!(
        lexed.diagnostics.is_empty(),
        "no lex diagnostics for empty input"
    );
    assert!(lexed.comments.is_empty());
    assert_eq!(
        lexed.tokens.len(),
        1,
        "empty input still produces a single EOF token"
    );
    assert!(lexed.tokens[0].kind.is_eof(), "the only token must be EOF");
}

#[test]
fn semicolons_only_parse_as_empty_block() {
    // Bare `;` separators with no statements between them are valid and contribute
    // no statements to the block.
    let chunk = parse_ok(";;;");
    assert!(
        chunk.block.stmts.is_empty(),
        "lone semicolons should yield no statements, got {:?}",
        chunk.block.stmts
    );
}

// ===========================================================================
// Moderately deep but VALID input (depth ~100) -> no errors, correct shape
// ===========================================================================

#[test]
fn moderate_nested_parens_depth_100_no_errors() {
    let depth = 100;
    let src = format!("local x = {}1{}", "(".repeat(depth), ")".repeat(depth));
    let chunk = parse_ok(&src);

    let stmt = only_stmt(&chunk);
    let StatKind::Local(local) = &stmt.kind else {
        panic!("expected a local statement, got {:?}", stmt.kind);
    };
    assert_eq!(local.values.len(), 1, "one initializer expression");
    let init = &local.values[0];
    assert_eq!(
        paren_depth(init),
        depth,
        "should be exactly {depth} nested parens"
    );

    // Drill to the innermost value: it must be the number 1.
    let mut inner = init;
    while let ExprKind::Paren(next) = &*inner.kind {
        inner = next;
    }
    match &*inner.kind {
        ExprKind::Number { value, .. } => assert_eq!(*value, 1.0),
        other => panic!("innermost expr should be the number 1, got {other:?}"),
    }
}

#[test]
fn moderate_nested_do_end_depth_100_no_errors() {
    let depth = 100;
    let src = format!("{}{}", "do ".repeat(depth), "end ".repeat(depth));
    let chunk = parse_ok(&src);
    assert_eq!(
        do_depth(&chunk.block),
        depth,
        "should nest exactly {depth} do-end blocks"
    );

    // Innermost do-block is empty.
    let mut block = &chunk.block;
    for _ in 0..depth {
        let StatKind::Do(inner) = &block.stmts[0].kind else {
            panic!("expected nested do");
        };
        block = inner;
    }
    assert!(block.stmts.is_empty(), "innermost do-block should be empty");
}

#[test]
fn moderate_nested_tables_depth_100_no_errors() {
    let depth = 100;
    let src = format!("local t = {}1{}", "{".repeat(depth), "}".repeat(depth));
    let chunk = parse_ok(&src);

    let stmt = only_stmt(&chunk);
    let StatKind::Local(local) = &stmt.kind else {
        panic!("expected local stat");
    };
    let mut expr = &local.values[0];
    for level in 0..depth {
        let ExprKind::Table(table) = &*expr.kind else {
            panic!(
                "level {level}: expected a table constructor, got {:?}",
                expr.kind
            );
        };
        assert_eq!(
            table.fields.len(),
            1,
            "each table has exactly one positional field"
        );
        let TableFieldKind::Positional(value) = &table.fields[0].kind else {
            panic!("level {level}: expected a positional field");
        };
        expr = value;
    }
    match &*expr.kind {
        ExprKind::Number { value, .. } => assert_eq!(*value, 1.0),
        other => panic!("innermost table value should be 1, got {other:?}"),
    }
}

#[test]
fn moderate_left_assoc_addition_depth_100_no_errors() {
    // `1 + 1 + 1 + ... ` with 100 `+` operators -> 101 operands, all `Add`,
    // left-associative (the right child of each Binary is always a number).
    let plus = 100;
    let src = format!("return {}", "1 + ".repeat(plus) + "1");
    let chunk = parse_ok(&src);

    let stmt = only_stmt(&chunk);
    let StatKind::Return(ret) = &stmt.kind else {
        panic!("expected return stat");
    };
    assert_eq!(ret.exprs.len(), 1);

    // Walk down the left spine counting Add nodes; each rhs must be the number 1.
    let mut expr = &ret.exprs[0];
    let mut count = 0;
    while let ExprKind::Binary(bin) = &*expr.kind {
        assert_eq!(bin.op, BinOp::Add, "every operator must be Add");
        match &*bin.rhs.kind {
            ExprKind::Number { value, .. } => assert_eq!(*value, 1.0),
            other => panic!("rhs of Add #{count} should be number 1, got {other:?}"),
        }
        count += 1;
        expr = &bin.lhs;
    }
    assert_eq!(
        count, plus,
        "left-associative chain should have {plus} Add nodes"
    );
    // Bottom of the left spine is the first operand: number 1.
    match &*expr.kind {
        ExprKind::Number { value, .. } => assert_eq!(*value, 1.0),
        other => panic!("leftmost operand should be 1, got {other:?}"),
    }
}

// ===========================================================================
// Pathologically deep input -> diagnostic, NOT a crash/panic.
// MAX_DEPTH in the parser is 1000; 5000 levels must trip the guard.
// `parse()` runs on a large-stack worker thread, so it must RETURN.
// ===========================================================================

#[test]
fn deeply_nested_parens_reports_diagnostic_without_panic() {
    let depth = 5000;
    let src = format!("local x = {}1{}", "(".repeat(depth), ")".repeat(depth));
    // The whole point: this returns instead of overflowing the stack.
    let diags = parse_err(&src);
    assert!(
        has_diag_containing(&diags, "nest")
            || has_diag_containing(&diags, "deeply")
            || has_diag_containing(&diags, "too long"),
        "expected a 'nests too deeply' / 'too long or too deeply nested' diagnostic, got: {:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
    assert!(
        diags.iter().any(|d| d.severity == Severity::Error),
        "the nesting-limit diagnostic must be an error"
    );
}

#[test]
fn deeply_nested_tables_reports_diagnostic_without_panic() {
    let depth = 5000;
    let src = format!("local t = {}1{}", "{".repeat(depth), "}".repeat(depth));
    let diags = parse_err(&src);
    assert!(
        has_diag_containing(&diags, "nest")
            || has_diag_containing(&diags, "deeply")
            || has_diag_containing(&diags, "too long"),
        "expected a nesting-limit diagnostic, got: {:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

#[test]
fn deeply_nested_do_end_reports_diagnostic_without_panic() {
    let depth = 5000;
    let src = format!("{}{}", "do ".repeat(depth), "end ".repeat(depth));
    let diags = parse_err(&src);
    assert!(
        has_diag_containing(&diags, "nest")
            || has_diag_containing(&diags, "deeply")
            || has_diag_containing(&diags, "too long"),
        "expected a nesting-limit diagnostic for deep do-end, got: {:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

#[test]
fn very_long_left_assoc_chain_reports_diagnostic_without_panic() {
    // A long left-associative `1+1+...` chain is grown iteratively by the parser
    // (one node per loop), guarded by `chain_within_limit`. At ~5000 operators it
    // must report "too long or too deeply nested" rather than crash on drop.
    let plus = 5000;
    let src = format!("return {}", "1 + ".repeat(plus) + "1");
    let diags = parse_err(&src);
    assert!(
        has_diag_containing(&diags, "too long")
            || has_diag_containing(&diags, "deeply nested")
            || has_diag_containing(&diags, "nest"),
        "expected a 'too long or too deeply nested' diagnostic, got: {:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

#[test]
fn deeply_nested_unary_reports_diagnostic_without_panic() {
    // `not not not ... x` recurses through `ex_expr_bp`, so it trips the same
    // depth guard as nested parens.
    let depth = 5000;
    let src = format!("local b = {}x", "not ".repeat(depth));
    let diags = parse_err(&src);
    assert!(
        has_diag_containing(&diags, "nest") || has_diag_containing(&diags, "deeply"),
        "expected a 'nests too deeply' diagnostic for deep unary chain, got: {:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

#[test]
fn deeply_nested_does_not_emit_unbounded_diagnostics() {
    // The guard reports the overflow exactly once (the parser sets a
    // `reported_overflow` flag), so we should not get thousands of duplicate
    // "nests too deeply" diagnostics.
    let depth = 5000;
    let src = format!("local x = {}1{}", "(".repeat(depth), ")".repeat(depth));
    let result = parse(&src);
    let nesting_diags = result
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("nest") || d.message.contains("deeply"))
        .count();
    assert!(
        (1..=5).contains(&nesting_diags),
        "nesting-limit diagnostic should be reported a small bounded number of times, got {nesting_diags}"
    );
}

// ===========================================================================
// Identifiers are ASCII; Unicode is fine in strings and comments.
// ===========================================================================

#[test]
fn unicode_inside_string_is_preserved_no_errors() {
    // Unicode scalar values inside a string literal are valid and must be kept
    // verbatim in the decoded value.
    let chunk = parse_ok("local s = \"héllo wörld — 日本語 😀\"");
    let stmt = only_stmt(&chunk);
    let StatKind::Local(local) = &stmt.kind else {
        panic!("expected local stat");
    };
    let ExprKind::Str(sv) = &*local.values[0].kind else {
        panic!("expected a string literal, got {:?}", local.values[0].kind);
    };
    assert_eq!(
        sv.value, "héllo wörld — 日本語 😀",
        "decoded unicode must be preserved"
    );
}

#[test]
fn unicode_inside_comment_is_fine() {
    let result = parse("-- 日本語コメント 😀\nlocal x = 1");
    assert!(
        !result.has_errors(),
        "unicode in a comment must not error: {:?}",
        result.diagnostics
    );
    assert_eq!(result.comments.len(), 1);
    assert!(result.comments[0].text.contains("日本語"));
    // The statement after the comment still parses.
    assert_eq!(result.chunk.block.stmts.len(), 1);
    let StatKind::Local(local) = &result.chunk.block.stmts[0].kind else {
        panic!("expected a local stat after the comment");
    };
    assert_eq!(local.bindings.len(), 1);
    assert_eq!(local.bindings[0].name.text, "x");
}

#[test]
fn unicode_identifier_is_rejected() {
    // Luau identifiers are ASCII-only; a non-ASCII letter cannot begin an
    // identifier, so this is a syntax error rather than a valid `local`.
    let diags = parse_err("local café = 1");
    assert!(
        diags.iter().any(|d| d.severity == Severity::Error),
        "a non-ASCII identifier should produce an error diagnostic, got: {:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

#[test]
fn unicode_only_source_is_rejected() {
    // A bare non-ASCII glyph is neither a valid identifier nor any other token.
    let diags = parse_err("日本語");
    assert!(
        diags.iter().any(|d| d.severity == Severity::Error),
        "a stray non-ASCII glyph as a statement should error, got: {:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

// ===========================================================================
// Spans / positions stay sane on multi-line input (offsets monotone, 1-based).
// ===========================================================================

#[test]
fn multiline_spans_are_monotone_and_one_based() {
    let src = "local a = 1\nlocal b = 2\nlocal c = 3";
    let chunk = parse_ok(src);
    assert_eq!(chunk.block.stmts.len(), 3);

    let mut prev_end = 0usize;
    for (i, stmt) in chunk.block.stmts.iter().enumerate() {
        // Statement spans advance through the file.
        assert!(
            stmt.span.start.offset >= prev_end,
            "statement {i} should start at or after the previous one's end"
        );
        assert!(
            stmt.span.end.offset > stmt.span.start.offset,
            "statement {i} span non-empty"
        );
        // Lines/columns are 1-based.
        assert!(stmt.span.start.line >= 1 && stmt.span.start.column >= 1);
        // Each statement lives on its own line: line numbers increase.
        assert_eq!(
            stmt.span.start.line,
            (i as u32) + 1,
            "statement {i} on line {}",
            i + 1
        );
        prev_end = stmt.span.end.offset;
    }
}
