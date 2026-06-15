//! The Luau abstract syntax tree.
//!
//! The tree mirrors the official Luau grammar (<https://luau.org/grammar>).
//! Three node families dominate — [`Stat`]ements, [`Expr`]essions and
//! [`Type`]s — and each is a thin `{ kind, span }` wrapper so every node exposes
//! a uniform `.span` for tooling and diagnostics.
//!
//! Decoded string/number payloads reuse [`crate::token::StringValue`] /
//! [`crate::token::StringStyle`] so values are resolved exactly once, in the
//! lexer.

use crate::position::Span;
use crate::token::StringValue;

// ===========================================================================
// Names, blocks, chunks
// ===========================================================================

/// An identifier occurrence (declaration or reference), with its source span.
#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

impl Name {
    pub fn new(text: impl Into<String>, span: Span) -> Name {
        Name {
            text: text.into(),
            span,
        }
    }
}

/// A chunk: the top-level unit produced by parsing a whole source file. It is
/// simply the outermost [`Block`].
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub block: Block,
    pub span: Span,
}

/// A sequence of statements. `return`/`break`/`continue` are represented as
/// ordinary [`Stat`]ements (the grammar's `laststat`); the parser does not
/// reject statements that follow them, favoring recovery over strictness.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Block {
    pub stmts: Vec<Stat>,
    pub span: Span,
}

// ===========================================================================
// Statements
// ===========================================================================

/// A statement: a [`StatKind`] plus its span.
#[derive(Clone, Debug, PartialEq)]
pub struct Stat {
    pub kind: StatKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StatKind {
    /// `varlist '=' explist` — e.g. `a, b.c, d[e] = 1, 2, 3`.
    Assign(AssignStat),
    /// `var compoundop exp` — e.g. `x += 1`.
    CompoundAssign(CompoundAssignStat),
    /// A bare function call used as a statement (`f()`, `o:m()`).
    Call(Expr),
    /// `do block end`.
    Do(Block),
    /// `while exp do block end`.
    While(WhileStat),
    /// `repeat block until exp`.
    Repeat(RepeatStat),
    /// `if exp then block {elseif ...} [else block] end`.
    If(IfStat),
    /// `for binding '=' exp ',' exp [',' exp] do block end`.
    NumericFor(NumericForStat),
    /// `for bindinglist 'in' explist do block end`.
    GenericFor(GenericForStat),
    /// `[attributes] function funcname funcbody` (or `const function NAME ...`).
    Function(FunctionStat),
    /// `[attributes] local function NAME funcbody`.
    LocalFunction(LocalFunctionStat),
    /// `local bindinglist ['=' explist]` or `const bindinglist '=' explist`.
    Local(LocalStat),
    /// `return [explist]`.
    Return(ReturnStat),
    /// `break`.
    Break,
    /// `continue` (contextual keyword).
    Continue,
    /// `['export'] type NAME ['<' generics '>'] '=' Type`.
    TypeAlias(TypeAliasStat),
    /// `['export'] type function NAME funcbody` (user-defined type function).
    TypeFunction(TypeFunctionStat),
    /// A recovered error statement; the parser emits a [`crate::Diagnostic`].
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AssignStat {
    /// Assignment targets (each is a `var`: Name / Field / Index expression).
    pub targets: Vec<Expr>,
    pub values: Vec<Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompoundAssignStat {
    pub target: Expr,
    pub op: CompoundOp,
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WhileStat {
    pub cond: Expr,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RepeatStat {
    pub body: Block,
    pub cond: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IfStat {
    pub cond: Expr,
    pub then_branch: Block,
    pub else_ifs: Vec<ElseIf>,
    pub else_branch: Option<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ElseIf {
    pub cond: Expr,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumericForStat {
    pub var: Binding,
    pub start: Expr,
    pub end: Expr,
    pub step: Option<Expr>,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GenericForStat {
    pub vars: Vec<Binding>,
    pub exprs: Vec<Expr>,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionStat {
    pub attributes: Vec<Attribute>,
    pub name: FuncName,
    pub body: FuncBody,
    /// `true` if declared with the contextual `const` keyword.
    pub is_const: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalFunctionStat {
    pub attributes: Vec<Attribute>,
    pub name: Name,
    pub body: FuncBody,
    pub is_const: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalStat {
    pub bindings: Vec<Binding>,
    pub values: Vec<Expr>,
    /// `true` for `const x = ...`, `false` for `local x = ...`.
    pub is_const: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReturnStat {
    pub exprs: Vec<Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeAliasStat {
    pub export: bool,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub ty: Type,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeFunctionStat {
    pub export: bool,
    pub name: Name,
    pub body: FuncBody,
}

/// `funcname ::= NAME {'.' NAME} [':' NAME]`.
#[derive(Clone, Debug, PartialEq)]
pub struct FuncName {
    pub base: Name,
    /// Dotted path segments after `base` (`a.b.c` -> `[b, c]`).
    pub path: Vec<Name>,
    /// The trailing `:method` segment, if any.
    pub method: Option<Name>,
    pub span: Span,
}

// ===========================================================================
// Bindings, function bodies, parameters
// ===========================================================================

/// `binding ::= NAME [':' Type]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub name: Name,
    pub ty: Option<Type>,
    pub span: Span,
}

/// `funcbody ::= ['<' generics '>'] '(' [parlist] ')' [':' ReturnType] block 'end'`.
#[derive(Clone, Debug, PartialEq)]
pub struct FuncBody {
    pub generics: Vec<GenericParam>,
    pub params: Vec<Binding>,
    /// The trailing `...` vararg, with its optional type-pack annotation.
    pub vararg: Option<Vararg>,
    pub return_type: Option<Type>,
    pub body: Block,
    pub span: Span,
}

/// A `...` parameter, optionally annotated (`...: number`, `...: T...`).
#[derive(Clone, Debug, PartialEq)]
pub struct Vararg {
    /// Annotation after `:` — a plain [`Type`] (variadic of that type) or a
    /// generic type pack ([`TypeKind::GenericPack`]).
    pub ty: Option<Type>,
    pub span: Span,
}

// ===========================================================================
// Attributes  (`@native`, `@[deprecated("..."), inline]`)
// ===========================================================================

#[derive(Clone, Debug, PartialEq)]
pub struct Attribute {
    pub kind: AttributeKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AttributeKind {
    /// `@native`, `@checked`, ...
    Simple(Name),
    /// `@[ parattr {',' parattr} ]`.
    List(Vec<ParAttr>),
}

/// `parattr ::= NAME [pars]`.
#[derive(Clone, Debug, PartialEq)]
pub struct ParAttr {
    pub name: Name,
    pub args: Option<AttrArgs>,
    pub span: Span,
}

/// `pars ::= '(' [litlist] ')' | littable | STRING`.
#[derive(Clone, Debug, PartialEq)]
pub enum AttrArgs {
    Paren(Vec<Literal>),
    Table(LitTable),
    Str(StringValue),
}

/// A literal in the attribute sub-language.
#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    Nil,
    Bool(bool),
    Number { raw: String, value: f64 },
    Str(StringValue),
    Table(LitTable),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LitTable {
    pub fields: Vec<LitField>,
    pub span: Span,
}

/// `litfield ::= [NAME '='] literal`.
#[derive(Clone, Debug, PartialEq)]
pub struct LitField {
    pub name: Option<Name>,
    pub value: Literal,
    pub span: Span,
}

// ===========================================================================
// Expressions
// ===========================================================================

/// An expression: an [`ExprKind`] plus its span.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: Box<ExprKind>,
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Expr {
        Expr {
            kind: Box::new(kind),
            span,
        }
    }

    /// Whether this expression is a valid assignment target / `prefixexp`
    /// (`var`): a name, a field access, or an index access.
    pub fn is_assignable(&self) -> bool {
        matches!(
            &*self.kind,
            ExprKind::Name(_) | ExprKind::Field(_) | ExprKind::Index(_)
        )
    }

    /// Whether this expression is a call (the only expression allowed to stand
    /// alone as a statement).
    pub fn is_call(&self) -> bool {
        matches!(&*self.kind, ExprKind::Call(_) | ExprKind::MethodCall(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    /// `nil`.
    Nil,
    /// `true`.
    True,
    /// `false`.
    False,
    /// A numeric literal (`1`, `0xFF`, `1_000.5e3`, `0b1010`).
    Number { raw: String, value: f64 },
    /// A quoted / long string literal.
    Str(StringValue),
    /// `...` (varargs).
    Vararg,
    /// An identifier reference (a local or global variable).
    Name(Name),
    /// `prefixexp '.' NAME`.
    Field(FieldExpr),
    /// `prefixexp '[' exp ']'`.
    Index(IndexExpr),
    /// `prefixexp funcargs`.
    Call(CallExpr),
    /// `prefixexp ':' NAME funcargs`.
    MethodCall(MethodCallExpr),
    /// `[attributes] function funcbody` (anonymous function).
    Function(FunctionExpr),
    /// A table constructor.
    Table(TableExpr),
    /// `exp binop exp`.
    Binary(BinaryExpr),
    /// `unop exp`.
    Unary(UnaryExpr),
    /// `'(' exp ')'` — kept explicit so tooling can preserve parentheses.
    Paren(Expr),
    /// `asexp '::' Type` — a type assertion.
    TypeAssertion(TypeAssertionExpr),
    /// `if exp then exp {elseif exp then exp} else exp` — the if/else *expression*.
    IfElse(IfElseExpr),
    /// A backtick interpolated string.
    InterpString(InterpString),
    /// A recovered error expression.
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldExpr {
    pub object: Expr,
    pub name: Name,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IndexExpr {
    pub object: Expr,
    pub index: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CallExpr {
    pub func: Expr,
    pub args: CallArgs,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MethodCallExpr {
    pub object: Expr,
    pub method: Name,
    pub args: CallArgs,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionExpr {
    pub attributes: Vec<Attribute>,
    pub body: FuncBody,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BinaryExpr {
    pub op: BinOp,
    pub lhs: Expr,
    pub rhs: Expr,
    /// Span of the operator token itself.
    pub op_span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnaryExpr {
    pub op: UnOp,
    pub expr: Expr,
    pub op_span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeAssertionExpr {
    pub expr: Expr,
    pub ty: Type,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IfElseExpr {
    pub cond: Expr,
    pub then_expr: Expr,
    pub else_ifs: Vec<ElseIfExpr>,
    pub else_expr: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ElseIfExpr {
    pub cond: Expr,
    pub result: Expr,
    pub span: Span,
}

/// `funcargs ::= '(' [explist] ')' | tableconstructor | STRING`.
#[derive(Clone, Debug, PartialEq)]
pub enum CallArgs {
    /// `'(' [explist] ')'`.
    Paren { args: Vec<Expr>, span: Span },
    /// A single table-constructor argument: `f{ ... }`.
    Table(TableExpr),
    /// A single string argument: `f"..."`.
    Str { value: StringValue, span: Span },
}

impl CallArgs {
    pub fn span(&self) -> Span {
        match self {
            CallArgs::Paren { span, .. } => *span,
            CallArgs::Table(t) => t.span,
            CallArgs::Str { span, .. } => *span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableExpr {
    pub fields: Vec<TableField>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableField {
    pub kind: TableFieldKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TableFieldKind {
    /// `'[' exp ']' '=' exp`.
    Indexed { key: Expr, value: Expr },
    /// `NAME '=' exp`.
    Named { name: Name, value: Expr },
    /// `exp` (array-style positional entry).
    Positional(Expr),
}

/// A backtick interpolated string: alternating literal text and embedded
/// expressions. `\`a {x} b\`` -> `[String("a "), Expr(x), String(" b")]`.
#[derive(Clone, Debug, PartialEq)]
pub struct InterpString {
    pub parts: Vec<InterpPart>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InterpPart {
    /// Literal text (escapes already decoded).
    String(String),
    /// An embedded `{expr}`.
    Expr(Expr),
}

// ===========================================================================
// Operators
// ===========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinOp {
    Add,      // +
    Sub,      // -
    Mul,      // *
    Div,      // /
    FloorDiv, // //
    Mod,      // %
    Pow,      // ^
    Concat,   // ..
    Eq,       // ==
    Ne,       // ~=
    Lt,       // <
    Le,       // <=
    Gt,       // >
    Ge,       // >=
    And,      // and
    Or,       // or
}

impl BinOp {
    /// The `(left, right)` binding powers used by Luau's precedence climber.
    /// A higher number binds tighter; `right < left` encodes right
    /// associativity (used by `^` and `..`).
    pub fn binding_power(self) -> (u8, u8) {
        match self {
            BinOp::Or => (1, 1),
            BinOp::And => (2, 2),
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne => (3, 3),
            BinOp::Concat => (5, 4), // right associative
            BinOp::Add | BinOp::Sub => (6, 6),
            BinOp::Mul | BinOp::Div | BinOp::FloorDiv | BinOp::Mod => (7, 7),
            BinOp::Pow => (10, 9), // right associative, binds tighter than unary
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::FloorDiv => "//",
            BinOp::Mod => "%",
            BinOp::Pow => "^",
            BinOp::Concat => "..",
            BinOp::Eq => "==",
            BinOp::Ne => "~=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "and",
            BinOp::Or => "or",
        }
    }
}

/// The binding power of any unary operator (`not`, `-`, `#`). Sits between the
/// arithmetic operators and `^`, matching reference Luau.
pub const UNARY_BINDING_POWER: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnOp {
    Neg, // -
    Not, // not
    Len, // #
}

impl UnOp {
    pub fn symbol(self) -> &'static str {
        match self {
            UnOp::Neg => "-",
            UnOp::Not => "not",
            UnOp::Len => "#",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompoundOp {
    Add,      // +=
    Sub,      // -=
    Mul,      // *=
    Div,      // /=
    FloorDiv, // //=
    Mod,      // %=
    Pow,      // ^=
    Concat,   // ..=
}

impl CompoundOp {
    /// The plain binary operator a compound assignment desugars to.
    pub fn to_bin_op(self) -> BinOp {
        match self {
            CompoundOp::Add => BinOp::Add,
            CompoundOp::Sub => BinOp::Sub,
            CompoundOp::Mul => BinOp::Mul,
            CompoundOp::Div => BinOp::Div,
            CompoundOp::FloorDiv => BinOp::FloorDiv,
            CompoundOp::Mod => BinOp::Mod,
            CompoundOp::Pow => BinOp::Pow,
            CompoundOp::Concat => BinOp::Concat,
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            CompoundOp::Add => "+=",
            CompoundOp::Sub => "-=",
            CompoundOp::Mul => "*=",
            CompoundOp::Div => "/=",
            CompoundOp::FloorDiv => "//=",
            CompoundOp::Mod => "%=",
            CompoundOp::Pow => "^=",
            CompoundOp::Concat => "..=",
        }
    }
}

// ===========================================================================
// Types
// ===========================================================================

/// A type annotation: a [`TypeKind`] plus its span.
#[derive(Clone, Debug, PartialEq)]
pub struct Type {
    pub kind: Box<TypeKind>,
    pub span: Span,
}

impl Type {
    pub fn new(kind: TypeKind, span: Span) -> Type {
        Type {
            kind: Box::new(kind),
            span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeKind {
    /// The `nil` type.
    Nil,
    /// A singleton boolean type (`true` / `false`).
    Bool(bool),
    /// A singleton string type (`"literal"`).
    String(StringValue),
    /// `NAME ['.' NAME] ['<' TypeParams '>']` — a named/reference type,
    /// optionally module-qualified and/or generic.
    Reference(TypeReference),
    /// `typeof '(' exp ')'`.
    Typeof(Expr),
    /// A table type (`{ ... }`, `{T}`, `{ [K]: V }`).
    Table(TableType),
    /// A function type (`(A, B) -> C`).
    Function(FunctionType),
    /// `T | U | ...` — a union (flattened; always >= 2 members).
    Union(Vec<Type>),
    /// `T & U & ...` — an intersection (flattened; always >= 2 members).
    Intersection(Vec<Type>),
    /// `T?` — sugar for `T | nil`, kept explicit for round-tripping.
    Optional(Type),
    /// `'(' Type ')'` — a parenthesized type.
    Paren(Type),
    /// `'...' Type` — a variadic type pack element.
    Variadic(Type),
    /// `NAME '...'` — a generic type pack reference.
    GenericPack(Name),
    /// `'(' TypeList ')'` used in argument / return position — a type pack.
    Pack(TypePack),
    /// A recovered error type.
    Error,
}

/// `NAME ['.' NAME] ['<' TypeParams '>']`.
#[derive(Clone, Debug, PartialEq)]
pub struct TypeReference {
    /// Optional module qualifier: in `React.Element`, `prefix` is `React`.
    pub prefix: Option<Name>,
    pub name: Name,
    /// Generic type arguments. Each argument is a [`Type`] that may itself be a
    /// [`TypeKind::Pack`] / [`TypeKind::Variadic`] / [`TypeKind::GenericPack`].
    pub args: Vec<Type>,
}

/// A type pack `'(' [TypeList] ')'`: a fixed list of types with an optional
/// variadic/generic-pack tail.
#[derive(Clone, Debug, PartialEq)]
pub struct TypePack {
    pub types: Vec<Type>,
    /// Trailing `...T` ([`TypeKind::Variadic`]) or `T...`
    /// ([`TypeKind::GenericPack`]), if present.
    pub tail: Option<Type>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableType {
    /// Named properties.
    pub props: Vec<TableTypeProp>,
    /// An optional indexer (`[K]: V`).
    pub indexer: Option<TableIndexer>,
    /// For the array shorthand `{ T }`, the element type. Mutually exclusive
    /// with `props`/`indexer`.
    pub array: Option<Type>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableTypeProp {
    pub access: Option<Access>,
    pub name: Name,
    pub ty: Type,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableIndexer {
    pub access: Option<Access>,
    pub key: Type,
    pub value: Type,
    pub span: Span,
}

/// A `read` / `write` access modifier on a table type member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Access {
    Read,
    Write,
}

/// `['<' generics '>'] '(' [BoundTypeList] ')' '->' ReturnType`.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionType {
    pub generics: Vec<GenericParam>,
    pub params: Vec<FunctionTypeParam>,
    /// Trailing variadic/generic-pack parameter, if any.
    pub vararg: Option<Type>,
    /// The return type (may be a [`TypeKind::Pack`] for multiple returns).
    pub return_type: Type,
    pub span: Span,
}

/// `[NAME ':'] Type` — a function-type parameter, optionally named.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionTypeParam {
    pub name: Option<Name>,
    pub ty: Type,
    pub span: Span,
}

/// A generic parameter in a `<...>` list. Covers both type parameters (`T`,
/// `T = number`) and generic type-pack parameters (`T...`, `T... = (a, b)`).
#[derive(Clone, Debug, PartialEq)]
pub struct GenericParam {
    pub name: Name,
    /// `true` when written `NAME '...'` (a generic type pack parameter).
    pub is_pack: bool,
    /// Optional default (only valid in `*WithDefaults` positions).
    pub default: Option<GenericDefault>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum GenericDefault {
    /// A default for a plain type parameter.
    Type(Type),
    /// A default for a generic type-pack parameter.
    Pack(TypePack),
}
