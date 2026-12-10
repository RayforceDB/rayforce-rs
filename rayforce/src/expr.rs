//! Expression AST for the query DSL.
//!
//! An [`Expr`] is a column reference, a literal, or an operation applied to
//! sub-expressions. [`Expr::compile`] lowers it to a `Value` AST (a list whose
//! head is a name reference to a builtin); [`Expr::execute`] evaluates it.
//!
//! Comparisons are methods (`col("p").gt(100)`) because Rust's `==`/`<` must
//! return `bool`; arithmetic uses real operator overloads (`col("p") + 1`).

use crate::kinds::Kind;
use crate::ops::Operation;
use crate::runtime::eval_value;
use crate::value::Value;
use crate::Result;

/// A node in the query expression tree.
#[derive(Clone, Debug)]
pub enum Expr {
    /// A column / global-env name reference.
    Col(String),
    /// A literal value.
    Lit(Value),
    /// An operation applied to operands.
    Op(Operation, Vec<Self>),
    /// A call to a named, env-bound function (e.g. a user [`crate::Fn`] lambda)
    /// applied to operands. Compiles just like [`Expr::Op`] but with an
    /// arbitrary function name in head position.
    Call(String, Vec<Self>),
}

/// Anything convertible into an [`Expr`] operand: another `Expr`, a literal
/// scalar, or a [`Value`].
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
pub trait IntoExpr {
    fn into_expr(self) -> Expr;
}

impl IntoExpr for Expr {
    fn into_expr(self) -> Expr {
        self
    }
}
impl IntoExpr for &Expr {
    fn into_expr(self) -> Expr {
        self.clone()
    }
}
impl<K: Kind> IntoExpr for Value<K> {
    fn into_expr(self) -> Expr {
        Expr::Lit(Value::from(&self))
    }
}

/// A literal operand from a native number or `bool`, built through its
/// element newtype `$e` as it is: a reserved value such as `i64::MIN` stays
/// the core's null here.
macro_rules! into_expr_lit {
    ($($t:ident => $e:ident),*) => {$(
        impl IntoExpr for $t {
            fn into_expr(self) -> Expr { Expr::Lit(Value::from(crate::vector::$e::from_bits(self.into()))) }
        }
    )*};
}
into_expr_lit!(bool => B8, u8 => U8, i16 => I16, i32 => I32, i64 => I64, f32 => F32, f64 => F64);

// In expressions, bare string literals become STRING atoms (matching the
// Python query compiler): the select/DAG path compares symbol columns against
// string scalars, whereas a symbol scalar raises a schema error. (Outside
// expressions no bare `&str` converts into a value.)
impl IntoExpr for &str {
    fn into_expr(self) -> Expr {
        Expr::Lit(Value::string_bytes(self.as_bytes()))
    }
}
impl IntoExpr for String {
    fn into_expr(self) -> Expr {
        Expr::Lit(Value::string_bytes(self.as_bytes()))
    }
}
/// A string literal, `string("AAPL")`. Empty text is the core's null here,
/// as a reserved number is: an expression has no `Result` to refuse it in.
impl IntoExpr for crate::StrText<'_> {
    fn into_expr(self) -> Expr {
        Expr::Lit(self.atom_allowing_empty())
    }
}

/// A column / global name reference.
pub fn col(name: impl Into<String>) -> Expr {
    Expr::Col(name.into())
}

/// A literal value: a handle of any kind, or anything else that converts
/// into a [`Value`] with `From`.
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
pub fn lit(v: impl Into<Value>) -> Expr {
    Expr::Lit(v.into())
}

impl Expr {
    /// Build an operation node.
    pub fn op(op: Operation, operands: Vec<Self>) -> Self {
        Self::Op(op, operands)
    }

    fn binary(self, op: Operation, rhs: impl IntoExpr) -> Self {
        Self::Op(op, vec![self, rhs.into_expr()])
    }
    fn unary(self, op: Operation) -> Self {
        Self::Op(op, vec![self])
    }

    // ---- comparisons (methods: `==`/`<` can't return Expr in Rust) ----
    pub fn eq(self, rhs: impl IntoExpr) -> Self {
        self.binary(Operation::Equals, rhs)
    }
    pub fn ne(self, rhs: impl IntoExpr) -> Self {
        self.binary(Operation::NotEquals, rhs)
    }
    pub fn lt(self, rhs: impl IntoExpr) -> Self {
        self.binary(Operation::LessThan, rhs)
    }
    pub fn le(self, rhs: impl IntoExpr) -> Self {
        self.binary(Operation::LessEqual, rhs)
    }
    pub fn gt(self, rhs: impl IntoExpr) -> Self {
        self.binary(Operation::GreaterThan, rhs)
    }
    pub fn ge(self, rhs: impl IntoExpr) -> Self {
        self.binary(Operation::GreaterEqual, rhs)
    }
    pub fn like(self, pattern: impl IntoExpr) -> Self {
        self.binary(Operation::Like, pattern)
    }
    pub fn is_in(self, set: impl IntoExpr) -> Self {
        self.binary(Operation::In, set)
    }
    pub fn within(self, range: impl IntoExpr) -> Self {
        self.binary(Operation::Within, range)
    }

    // ---- logical ----
    pub fn and(self, rhs: impl IntoExpr) -> Self {
        self.binary(Operation::And, rhs)
    }
    pub fn or(self, rhs: impl IntoExpr) -> Self {
        self.binary(Operation::Or, rhs)
    }

    // ---- aggregations / reductions ----
    pub fn sum(self) -> Self {
        self.unary(Operation::Sum)
    }
    pub fn avg(self) -> Self {
        self.unary(Operation::Avg)
    }
    pub fn count(self) -> Self {
        self.unary(Operation::Count)
    }
    pub fn min(self) -> Self {
        self.unary(Operation::Min)
    }
    pub fn max(self) -> Self {
        self.unary(Operation::Max)
    }
    pub fn first(self) -> Self {
        self.unary(Operation::First)
    }
    pub fn last(self) -> Self {
        self.unary(Operation::Last)
    }
    pub fn median(self) -> Self {
        self.unary(Operation::Median)
    }
    pub fn deviation(self) -> Self {
        self.unary(Operation::Deviation)
    }
    pub fn std(self) -> Self {
        self.unary(Operation::Stddev)
    }
    pub fn distinct(self) -> Self {
        self.unary(Operation::Distinct)
    }

    // ---- math ----
    pub fn ceil(self) -> Self {
        self.unary(Operation::Ceil)
    }
    pub fn floor(self) -> Self {
        self.unary(Operation::Floor)
    }
    pub fn round(self) -> Self {
        self.unary(Operation::Round)
    }

    // ---- collection ----
    /// Keep elements where `mask` is true.
    pub fn filter(self, mask: impl IntoExpr) -> Self {
        self.binary(Operation::Filter, mask)
    }

    /// Lower this expression to a `Value` AST.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn compile(&self) -> Value {
        match self {
            Self::Col(name) => Value::name_ref(name),
            Self::Lit(v) => v.clone(),
            Self::Op(op, operands) => {
                let mut items = Vec::with_capacity(operands.len() + 1);
                // Head is a name reference to the builtin (as the parser emits);
                // `ray_eval` resolves and applies it. Aggregations return a lazy
                // DAG result that the eval entry points materialize.
                items.push(Value::name_ref(op.as_str()));
                for o in operands {
                    items.push(o.compile());
                }
                Value::list(&items).into_any()
            }
            Self::Call(name, operands) => {
                // Same shape as `Op`, but the head is a reference to a named
                // env binding (a user lambda bound by `Fn::apply`).
                let mut items = Vec::with_capacity(operands.len() + 1);
                items.push(Value::name_ref(name));
                for o in operands {
                    items.push(o.compile());
                }
                Value::list(&items).into_any()
            }
        }
    }

    /// Compile and evaluate this expression.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn execute(&self) -> Result<Value> {
        eval_value(&self.compile())
    }
}

// ---- operator overloads (arithmetic + logical) ----

macro_rules! bin_op {
    ($trait:ident, $method:ident, $op:expr) => {
        impl<R: IntoExpr> std::ops::$trait<R> for Expr {
            type Output = Expr;
            fn $method(self, rhs: R) -> Expr {
                Expr::Op($op, vec![self, rhs.into_expr()])
            }
        }
    };
}
bin_op!(Add, add, Operation::Add);
bin_op!(Sub, sub, Operation::Subtract);
bin_op!(Mul, mul, Operation::Multiply);
bin_op!(Div, div, Operation::Divide);
bin_op!(Rem, rem, Operation::Modulo);
bin_op!(BitAnd, bitand, Operation::And);
bin_op!(BitOr, bitor, Operation::Or);

impl std::ops::Neg for Expr {
    type Output = Self;
    fn neg(self) -> Self {
        self.unary(Operation::Negate)
    }
}
impl std::ops::Not for Expr {
    type Output = Self;
    fn not(self) -> Self {
        self.unary(Operation::Not)
    }
}

// ---- free-function aggregations: `sum(col("x"))` ----

macro_rules! free_agg {
    ($name:ident, $op:expr) => {
        pub fn $name(e: impl IntoExpr) -> Expr {
            Expr::Op($op, vec![e.into_expr()])
        }
    };
}
free_agg!(sum, Operation::Sum);
free_agg!(avg, Operation::Avg);
free_agg!(count, Operation::Count);
free_agg!(min, Operation::Min);
free_agg!(max, Operation::Max);
free_agg!(first, Operation::First);
free_agg!(last, Operation::Last);
free_agg!(median, Operation::Median);
free_agg!(distinct, Operation::Distinct);
