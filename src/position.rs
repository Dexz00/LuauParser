//! Source positions and spans.
//!
//! Every token and AST node carries a [`Span`] describing the half-open range of
//! source text `[start, end)` it covers. Positions track a byte `offset` (into the
//! original UTF-8 source) plus a human friendly 1-based `line` and `column`
//! (column counts Unicode scalar values, not bytes).

use std::fmt;

/// A single location in a source file.
///
/// `offset` is a 0-based byte index into the source string. `line` and `column`
/// are 1-based and intended for display; `column` counts characters (Unicode
/// scalar values) from the start of the line.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Position {
    /// 0-based byte offset into the source.
    pub offset: usize,
    /// 1-based line number.
    pub line: u32,
    /// 1-based column (counted in characters).
    pub column: u32,
}

impl Position {
    /// The very start of a source file.
    pub const START: Position = Position {
        offset: 0,
        line: 1,
        column: 1,
    };

    /// Construct a position from its components.
    #[inline]
    pub const fn new(offset: usize, line: u32, column: u32) -> Position {
        Position {
            offset,
            line,
            column,
        }
    }
}

impl Default for Position {
    /// The start of a file (`Position::START`), so the 1-based `line`/`column`
    /// stay valid for synthesized / default-constructed nodes.
    #[inline]
    fn default() -> Position {
        Position::START
    }
}

impl fmt::Debug for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

/// A half-open range of source text `[start, end)`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: Position,
    pub end: Position,
}

impl Span {
    /// A zero-width span at the start of the file. Useful as a placeholder for
    /// synthesized / error nodes.
    pub const DUMMY: Span = Span {
        start: Position::START,
        end: Position::START,
    };

    /// Construct a span from two endpoints.
    #[inline]
    pub const fn new(start: Position, end: Position) -> Span {
        Span { start, end }
    }

    /// A zero-width span at `pos`.
    #[inline]
    pub const fn at(pos: Position) -> Span {
        Span {
            start: pos,
            end: pos,
        }
    }

    /// The smallest span that covers both `self` and `other`.
    #[inline]
    pub fn to(self, other: Span) -> Span {
        let start = if self.start.offset <= other.start.offset {
            self.start
        } else {
            other.start
        };
        let end = if self.end.offset >= other.end.offset {
            self.end
        } else {
            other.end
        };
        Span { start, end }
    }

    /// Length of the span in bytes.
    #[inline]
    pub fn len(&self) -> usize {
        self.end.offset.saturating_sub(self.start.offset)
    }

    /// Whether the span covers no characters.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.end.offset <= self.start.offset
    }

    /// Slice the original `source` to the text covered by this span.
    ///
    /// Returns `""` if the span is out of bounds (e.g. for synthesized nodes).
    pub fn slice<'a>(&self, source: &'a str) -> &'a str {
        source.get(self.start.offset..self.end.offset).unwrap_or("")
    }
}

impl Default for Span {
    /// A zero-width span at the start of the file (`Span::DUMMY`); the natural
    /// placeholder for synthesized / default-constructed nodes (e.g. the
    /// `Default` derive on [`crate::ast::Block`]).
    #[inline]
    fn default() -> Span {
        Span::DUMMY
    }
}

impl fmt::Debug for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.start, self.end)
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.start.line == self.end.line {
            write!(
                f,
                "{}:{}-{}",
                self.start.line, self.start.column, self.end.column
            )
        } else {
            write!(f, "{}-{}", self.start, self.end)
        }
    }
}
