//! `luau-parse` — a small command-line front end for the `luau-parser` crate.
//!
//! Usage:
//!   luau-parse [FILE]          parse FILE (or stdin if omitted), print the AST
//!   luau-parse --tokens FILE   print the token stream instead of the AST
//!   luau-parse --check FILE    print only diagnostics; exit non-zero on error
//!   luau-parse --quiet FILE    suppress the AST dump, still report diagnostics
//!
//! Exit code is 0 when there are no error diagnostics, 1 otherwise.

use std::io::Read;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut path: Option<String> = None;
    let mut mode = Mode::Ast;
    let mut quiet = false;

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--tokens" => mode = Mode::Tokens,
            "--check" => mode = Mode::Check,
            "--quiet" | "-q" => quiet = true,
            "-h" | "--help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') && other != "-" => {
                eprintln!("luau-parse: unknown option `{other}`");
                print_help();
                return ExitCode::from(2);
            }
            other => path = Some(other.to_string()),
        }
    }

    let source = match read_source(path.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("luau-parse: {e}");
            return ExitCode::from(2);
        }
    };

    match mode {
        Mode::Tokens => {
            let lexed = luau_parser::tokenize(&source);
            for tok in &lexed.tokens {
                println!("{:>12}  {:?}", format!("{}", tok.span), tok.kind);
            }
            report(&lexed.diagnostics, &source);
            exit_code(lexed.diagnostics.iter().any(|d| d.is_error()))
        }
        Mode::Ast | Mode::Check => {
            let result = luau_parser::parse(&source);
            if matches!(mode, Mode::Ast) && !quiet {
                println!("{:#?}", result.chunk);
            }
            report(&result.diagnostics, &source);
            exit_code(result.has_errors())
        }
    }
}

enum Mode {
    Ast,
    Tokens,
    Check,
}

fn read_source(path: Option<&str>) -> std::io::Result<String> {
    match path {
        Some(p) if p != "-" => std::fs::read_to_string(p),
        _ => {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf)?;
            Ok(buf)
        }
    }
}

/// Maximum number of diagnostics to print in full. Pathological input can
/// produce tens of thousands of recovery diagnostics; printing them all (each
/// with its source line) would dwarf any useful signal.
const MAX_DIAGNOSTICS_SHOWN: usize = 50;

/// Maximum width of a printed source line / caret run, so a single very long
/// line can't flood the terminal.
const MAX_LINE_WIDTH: usize = 200;

/// Print diagnostics with a caret pointing at the offending source line.
fn report(diagnostics: &[luau_parser::Diagnostic], source: &str) {
    let lines: Vec<&str> = source.lines().collect();
    for d in diagnostics.iter().take(MAX_DIAGNOSTICS_SHOWN) {
        eprintln!("{d}");
        let line_idx = d.span.start.line.saturating_sub(1) as usize;
        if let Some(line) = lines.get(line_idx) {
            let col = d.span.start.column.saturating_sub(1) as usize;
            let width = d.span.len().max(1);
            if line.chars().count() <= MAX_LINE_WIDTH {
                eprintln!("  {line}");
                eprintln!(
                    "  {}{}",
                    " ".repeat(col),
                    "^".repeat(width.min(MAX_LINE_WIDTH))
                );
            } else {
                // Show a window around the caret for very long lines.
                let from = col.saturating_sub(MAX_LINE_WIDTH / 2);
                let snippet: String = line.chars().skip(from).take(MAX_LINE_WIDTH).collect();
                let caret_col = col - from;
                eprintln!("  …{snippet}…");
                eprintln!(
                    "   {}{}",
                    " ".repeat(caret_col),
                    "^".repeat(width.min(MAX_LINE_WIDTH - caret_col))
                );
            }
        }
    }
    let extra = diagnostics.len().saturating_sub(MAX_DIAGNOSTICS_SHOWN);
    if extra > 0 {
        eprintln!("… and {extra} more diagnostic(s)");
    }
}

fn exit_code(has_error: bool) -> ExitCode {
    if has_error {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn print_help() {
    eprintln!(
        "luau-parse — parse Luau source into an AST\n\n\
         USAGE:\n    luau-parse [OPTIONS] [FILE]\n\n\
         OPTIONS:\n    \
         --tokens     print the token stream instead of the AST\n    \
         --check      print only diagnostics (no AST dump)\n    \
         -q, --quiet  suppress the AST dump\n    \
         -h, --help   show this help\n\n\
         With no FILE (or FILE = -), reads from stdin."
    );
}
