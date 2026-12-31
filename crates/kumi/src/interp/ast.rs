//! The tree a body is parsed into. Only what the evaluator needs: types are kept where a
//! value's kind is decided by one (`let x: T`, `as T`, a turbofish), and dropped elsewhere.

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    /// `Vec<i64>` is `Path("Vec", [Path("i64", [])])`. Only the last segment of a path is kept.
    Path(String, Vec<Ty>),
    Ref(Box<Ty>),
    RefMut(Box<Ty>),
    Tuple(Vec<Ty>),
    Slice(Box<Ty>),
    /// `[T; N]`: the length is dropped.
    Array(Box<Ty>),
    Infer,
    /// `impl Fn(..) -> ..` and anything else the evaluator has no use for.
    Other,
}

#[derive(Debug, Clone)]
pub enum Lit {
    Int(i128, Option<String>),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    Char(char),
    Bool(bool),
}

#[derive(Debug, Clone)]
pub enum Pat {
    Wild,
    Bind(String, Option<Box<Pat>>),
    Lit(Lit),
    Range(Option<Lit>, Option<Lit>, bool),
    Tuple(Vec<Pat>),
    /// `None`, `Error::NotFound`, a constant.
    Path(Vec<String>),
    /// `Some(x)`, `Ok(v)`, `Shape::Circle(r)`.
    TupleStruct(Vec<String>, Vec<Pat>),
    Struct(Vec<String>, Vec<(String, Pat)>),
    Or(Vec<Pat>),
    Ref(Box<Pat>),
    Slice(Vec<Pat>),
    /// `..` inside a tuple or slice pattern.
    Rest,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
pub enum FmtArg {
    /// Index into the macro's positional arguments.
    Pos(usize),
    /// A name: a named argument of the macro, or a variable in scope.
    Name(String),
}

#[derive(Debug, Clone, Default)]
pub struct FmtSpec {
    pub fill: Option<char>,
    pub align: Option<char>,
    pub plus: bool,
    pub alt: bool,
    pub zero: bool,
    pub width: Option<usize>,
    pub precision: Option<usize>,
    /// A width or a precision that is one of the arguments (`{:>w$}`, `{:.*}`).
    pub width_from: Option<FmtArg>,
    pub precision_from: Option<FmtArg>,
    /// `""`, `"?"`, `"x"`, `"X"`, `"b"`, `"o"`.
    pub kind: String,
}

#[derive(Debug, Clone)]
pub enum FmtPiece {
    Text(String),
    Arg(FmtArg, FmtSpec),
}

#[derive(Debug, Clone)]
pub enum Expr {
    Lit(Lit),
    Path(Vec<String>, Vec<Ty>),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Deref(Box<Expr>),
    Ref(Box<Expr>),
    RefMut(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Assign(Box<Expr>, Option<BinOp>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Method(Box<Expr>, String, Vec<Ty>, Vec<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Try(Box<Expr>),
    Cast(Box<Expr>, Ty),
    /// `let PAT = EXPR` in a condition: true when it matches, and then its names are bound.
    Let(Pat, Box<Expr>),
    If(Box<Expr>, Block, Option<Box<Expr>>),
    Match(Box<Expr>, Vec<(Pat, Option<Expr>, Expr)>),
    Block(Block),
    For(Pat, Box<Expr>, Block),
    /// Parameters with the types they are declared with, body, and whether it is a `move` closure.
    /// The parameters, the types written for them and for the answer, the body, and whether it is `move`.
    Closure(Vec<Pat>, Vec<Option<Ty>>, Option<Ty>, Box<Expr>, bool),
    Return(Option<Box<Expr>>),
    Break,
    Continue,
    Tuple(Vec<Expr>),
    /// The items, and whether it is an array (`[a, b]`) and not a `vec![a, b]`.
    Array(Vec<Expr>, bool),
    /// `[x; n]` or, when `false`, `vec![x; n]`.
    Repeat(Box<Expr>, Box<Expr>, bool),
    Struct(Vec<String>, Vec<(String, Expr)>, Option<Box<Expr>>),
    Range(Option<Box<Expr>>, Option<Box<Expr>>, bool),
    Format(Vec<FmtPiece>, Vec<Expr>, Vec<(String, Expr)>),
    Matches(Box<Expr>, Pat, Option<Box<Expr>>),
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let(Pat, Option<Ty>, Option<Expr>, Option<Block>),
    /// An expression and whether a semicolon follows it.
    Expr(Expr, bool),
}

#[derive(Debug, Clone, Default)]
pub struct Block {
    pub stmts: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub struct Func {
    pub name: String,
    /// Its type parameters. Lifetimes and what a parameter is bound by are dropped: the
    /// compiler has checked them, and a value here carries its own type.
    pub generics: Vec<String>,
    /// `self` is a parameter named `self`.
    pub params: Vec<(Pat, Ty)>,
    pub ret: Option<Ty>,
    pub body: Block,
    /// Where the function starts in body.rs.
    #[allow(dead_code)]
    pub line: usize,
    /// When set, the function used a construct the interpreter does not support (e.g. a
    /// `const` parameter). Scripts that never call it still run in the interpreter;
    /// calling it falls back to the compiled tests with this reason.
    pub unsupported: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub enum VariantKind {
    Unit,
    Tuple(usize),
    Named(Vec<String>),
}

#[derive(Debug, Default)]
pub struct File {
    pub funcs: Vec<Func>,
    /// A constant: its name (`Type::NAME` for an associated one), its declared type, its value.
    pub consts: Vec<(String, Ty, Expr)>,
    /// The declared types of the fields of a struct (by its name) or of an enum variant with
    /// fields (by `Enum::Variant`), in declaration order.
    pub field_tys: Vec<(String, Vec<Ty>)>,
    /// A struct by name: its field names, or `None` for a tuple struct.
    pub structs: Vec<(String, Option<Vec<String>>)>,
    pub enums: Vec<(String, Vec<(String, VariantKind)>)>,
    /// Methods and associated functions: `(type, function)`.
    pub methods: Vec<(String, Func)>,
    /// Helper imports (`use helpers::<stem>::<item>;` or `use helpers::<stem>::*;`):
    /// `(local_name, stem, item)` where `local_name == "*"` means wildcard import of `stem`.
    pub imports: Vec<(String, String, String)>,
    /// Type aliases (`type Name = Ty;`).
    pub type_aliases: Vec<(String, Ty)>,
    /// The items written inside a function: the name and the line of each. They are kept with the file's own:
    /// an item sees nothing of the function around it, so only its name could tell them apart.
    pub nested: Vec<(String, usize)>,
}
