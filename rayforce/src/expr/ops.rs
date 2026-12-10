//! [`Operation`], the core's builtins by their Rayfall names. An expression
//! or a query lowers to a form whose head names one of them (mirrors
//! `rayforce-py/types/operators.py`).
#![warn(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::unused_self,
    clippy::wrong_self_convention,
    clippy::iter_without_into_iter,
    reason = "re-enables, for this audited module, the lints lib.rs allows until the 2.0 \
              release; the release removes both"
)]

/// A builtin of the core, named as Rayfall names it.
///
/// [`Expr::op`](crate::expr::Expr::op) applies one to its operands, for the
/// builtins [`Expr`](crate::expr::Expr) has no method or operator for. Each
/// variant's doc gives the Rayfall name; the core checks the operands when
/// the query runs, not when the expression is built.
///
/// ```
/// use rayforce::expr::{lit, Expr, Operation};
/// use rayforce::Runtime;
///
/// let e = Expr::op(Operation::Reverse, [lit([1i64, 2, 3])]);
/// assert_eq!(format!("{e:?}"), "(reverse [1 2 3])");
/// Runtime::scope(|rt| {
///     assert_eq!(e.execute(rt)?.to_string(), "[3 2 1]");
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// The enum is `#[non_exhaustive]`, so a later builtin is not a breaking
/// change: a `match` on one from outside the crate needs a `_` arm. `Debug`
/// prints the variant, `Display` the Rayfall name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Operation {
    // Arithmetic
    /// `+`, addition of numbers and of temporal values.
    Add,
    /// `-`, subtraction of numbers and of temporal values.
    Subtract,
    /// `*`, multiplication.
    Multiply,
    /// `/`, division, always answering `f64`.
    Divide,
    /// `%`, the remainder, with the sign of the divisor.
    Modulo,
    /// `div`, floor division, in the operands' promoted type.
    DivInt,
    /// `neg`, negation.
    Negate,
    // Comparison
    /// `==`, element-wise equality.
    Equals,
    /// `!=`, element-wise inequality.
    NotEquals,
    /// `>`, element-wise greater than.
    GreaterThan,
    /// `>=`, element-wise greater than or equal.
    GreaterEqual,
    /// `<`, element-wise less than.
    LessThan,
    /// `<=`, element-wise less than or equal.
    LessEqual,
    /// `like`, a glob match of text against a string pattern.
    Like,
    // Logical
    /// `and`, element-wise logical and.
    And,
    /// `or`, element-wise logical or.
    Or,
    /// `not`, element-wise logical not.
    Not,
    // Aggregation
    /// `sum`, the sum of the elements.
    Sum,
    /// `avg`, the arithmetic mean.
    Avg,
    /// `count`, the number of elements.
    Count,
    /// `min`, the smallest element, or the element-wise minimum of two values.
    Min,
    /// `max`, the largest element, or the element-wise maximum of two values.
    Max,
    /// `first`, the first element.
    First,
    /// `last`, the last element.
    Last,
    /// `med`, the median, as `f64`.
    Median,
    /// `dev`, the population standard deviation.
    Deviation,
    /// `stddev`, the sample standard deviation (Bessel-corrected).
    Stddev,
    /// `pearson_corr`, the Pearson correlation of two numeric vectors.
    PearsonCorr,
    /// `row`, one row of a table as a dict.
    Row,
    // Statistical / math
    /// `xbar`, each value rounded down to a multiple of a bucket size.
    Xbar,
    /// `ceil`, rounding up.
    Ceil,
    /// `floor`, rounding down.
    Floor,
    /// `round`, rounding to the nearest integer, halves away from zero, as
    /// `f64`.
    Round,
    /// `rand`, `n` pseudo-random integers below a bound, the same sequence in every process.
    Rand,
    // Collection
    /// `in`, element-wise membership in a vector or list.
    In,
    /// `distinct`, the elements without repeats, in order of first appearance.
    Distinct,
    /// `reverse`, the elements in reverse order.
    Reverse,
    /// `group`, a dict from each value to the indices it occurs at.
    Group,
    /// `take`, the first `n` elements, or the last for a negative `n`, cycling past the length.
    Take,
    /// `top`, the `n` largest elements, largest first.
    Top,
    /// `bot`, the `n` smallest elements, smallest first.
    Bot,
    /// `remove`, a dict without a key.
    Remove,
    /// `filter`, the elements where a boolean mask is true.
    Filter,
    /// `find`, the index of a value's first occurrence.
    Find,
    /// `within`, element-wise membership of an inclusive `[lo hi]` range.
    Within,
    /// `sect`, the elements of the left that are also in the right, repeats kept.
    Sect,
    /// `except`, the elements of the left not in the right, repeats kept.
    Except,
    /// `union`, the distinct elements of both, the left's first.
    Union,
    /// `raze`, a list of vectors flattened into one vector.
    Raze,
    // Query
    /// `select`, the query builtin behind [`Select`](crate::expr::Select).
    Select,
    /// `update`, the query builtin behind [`Update`](crate::expr::Update).
    Update,
    /// `insert`, appending rows to a table.
    Insert,
    /// `upsert`, inserting or updating table rows by key.
    Upsert,
    /// `where`, the indices where a boolean vector is true.
    Where,
    // Join
    /// `inner-join`, the rows that match on both sides.
    InnerJoin,
    /// `left-join`, every left row, with nulls where the right has no match.
    LeftJoin,
    /// `asof-join`, each left row with the latest right row at or before its time.
    AsofJoin,
    /// `window-join`, aggregates of the right rows inside a time window around each left row.
    WindowJoin,
    /// `window-join1`, `window-join` without the prevailing row before the window.
    WindowJoin1,
    // Sort
    /// `asc`, a vector sorted ascending.
    Asc,
    /// `desc`, a vector sorted descending.
    Desc,
    /// `xasc`, a table sorted ascending by columns.
    Xasc,
    /// `xdesc`, a table sorted descending by columns.
    Xdesc,
    /// `iasc`, the indices that sort a vector ascending.
    Iasc,
    /// `idesc`, the indices that sort a vector descending.
    Idesc,
    /// `rank`, each element's 0-based rank.
    Rank,
    /// `xrank`, each element's bucket among `n` quantile buckets.
    Xrank,
    // Accessor
    /// `at`, indexing a vector, list, dict or table.
    At,
    /// `key`, a dict's keys or a table's column names.
    Key,
    /// `value`, a dict's values or a table's columns.
    Value,
    /// `get`, a dict entry or a table column by name.
    Get,
    // Functional
    /// `map`, a function applied to each element.
    Map,
    /// `map-left`, a function applied to each element of the left with the whole right.
    MapLeft,
    /// `map-right`, a function applied to the whole left with each element of the right.
    MapRight,
    /// `pmap`, `map` run on the core's worker threads when the function is pure.
    Pmap,
    /// `fold`, a reduction with a function.
    Fold,
    /// `scan`, a running fold, every intermediate result kept.
    Scan,
    /// `apply`, a function called on two collections' elements taken in step.
    Apply,
    // Composition
    /// `til`, the integers from 0 up to `n`, not including it.
    Til,
    /// `enlist`, its arguments as one vector.
    Enlist,
    // Type
    /// `list`, its arguments as a list.
    List,
    /// `type`, the name of a value's type.
    Type,
    /// `as`, a value cast to another type: `(as 'timestamp x)` makes a
    /// timestamp.
    ///
    /// ```
    /// # use rayforce::expr::{lit, Expr, Operation};
    /// # use rayforce::text::sym;
    /// # use rayforce::Runtime;
    /// # Runtime::scope(|rt| {
    /// let ts = Expr::op(Operation::As, [lit(sym("timestamp")), lit(0i64)]);
    /// assert_eq!(ts.execute(rt)?.to_string(), "2000.01.01D00:00:00.000000000");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    As,
    /// `guid`, `n` random v4 GUIDs.
    Guid,
    /// `nil?`, an element-wise null test.
    NilQ,
    // Temporal
    /// `date`, today's date, or a timestamp's date.
    Date,
    /// `time`, the wall-clock time, or a timestamp's time of day.
    Time,
    // Serialization / eval
    /// `ser`, a value serialized to bytes.
    Ser,
    /// `de`, bytes deserialized to a value.
    De,
    /// `parse`, Rayfall source parsed into an expression tree.
    Parse,
    /// `eval`, a parsed expression evaluated.
    Eval,
    /// `quote`, its argument unevaluated.
    Quote,
    /// `load`, a Rayfall script file loaded and evaluated.
    Load,
    // Control flow
    /// `do`, its arguments evaluated in order, answering the last.
    Do,
    /// `if`, the first branch whose condition holds.
    If,
    /// `try`, an expression with a handler or fallback for its error.
    Try,
    /// `return`, an early return from the enclosing lambda.
    Return,
    /// `raise`, an error with a message.
    Raise,
    // Variables
    /// `set`, a value bound to a **Global**.
    Set,
    /// `let`, a value bound to a local; at the top level, to a **Global**.
    Let,
    /// `env`, every **Global** binding.
    Env,
    // Data structures
    /// `dict`, a dict built from keys and values.
    Dict,
    /// `table`, a table built from column names and columns.
    Table,
    /// `concat`, two values joined.
    Concat,
    // Metadata
    /// `meta`, a table's metadata.
    Meta,
    /// `rc`, an object's reference count.
    Rc,
}

impl Operation {
    /// The Rayfall name of this builtin, as an expression's `{:?}` and
    /// `Display` print it.
    ///
    /// ```
    /// use rayforce::expr::Operation;
    ///
    /// assert_eq!(Operation::GreaterEqual.as_str(), ">=");
    /// assert_eq!(Operation::Median.as_str(), "med");
    /// assert_eq!(Operation::InnerJoin.to_string(), "inner-join");
    /// ```
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per operation: the table reads best whole"
    )]
    pub fn as_str(self) -> &'static str {
        // An allow, not an expect: clippy skips the lint in the test build.
        #[allow(
            clippy::enum_glob_use,
            reason = "the arms read as a table of bare names"
        )]
        use Operation::*;
        match self {
            Add => "+",
            Subtract => "-",
            Multiply => "*",
            Divide => "/",
            Modulo => "%",
            DivInt => "div",
            Negate => "neg",
            Equals => "==",
            NotEquals => "!=",
            GreaterThan => ">",
            GreaterEqual => ">=",
            LessThan => "<",
            LessEqual => "<=",
            Like => "like",
            And => "and",
            Or => "or",
            Not => "not",
            Sum => "sum",
            Avg => "avg",
            Count => "count",
            Min => "min",
            Max => "max",
            First => "first",
            Last => "last",
            Median => "med",
            Deviation => "dev",
            Stddev => "stddev",
            PearsonCorr => "pearson_corr",
            Row => "row",
            Xbar => "xbar",
            Ceil => "ceil",
            Floor => "floor",
            Round => "round",
            Rand => "rand",
            In => "in",
            Distinct => "distinct",
            Reverse => "reverse",
            Group => "group",
            Take => "take",
            Top => "top",
            Bot => "bot",
            Remove => "remove",
            Filter => "filter",
            Find => "find",
            Within => "within",
            Sect => "sect",
            Except => "except",
            Union => "union",
            Raze => "raze",
            Select => "select",
            Update => "update",
            Insert => "insert",
            Upsert => "upsert",
            Where => "where",
            InnerJoin => "inner-join",
            LeftJoin => "left-join",
            AsofJoin => "asof-join",
            WindowJoin => "window-join",
            WindowJoin1 => "window-join1",
            Asc => "asc",
            Desc => "desc",
            Xasc => "xasc",
            Xdesc => "xdesc",
            Iasc => "iasc",
            Idesc => "idesc",
            Rank => "rank",
            Xrank => "xrank",
            At => "at",
            Key => "key",
            Value => "value",
            Get => "get",
            Map => "map",
            MapLeft => "map-left",
            MapRight => "map-right",
            Pmap => "pmap",
            Fold => "fold",
            Scan => "scan",
            Apply => "apply",
            Til => "til",
            Enlist => "enlist",
            List => "list",
            Type => "type",
            As => "as",
            Guid => "guid",
            NilQ => "nil?",
            Date => "date",
            Time => "time",
            Ser => "ser",
            De => "de",
            Parse => "parse",
            Eval => "eval",
            Quote => "quote",
            Load => "load",
            Do => "do",
            If => "if",
            Try => "try",
            Return => "return",
            Raise => "raise",
            Set => "set",
            Let => "let",
            Env => "env",
            Dict => "dict",
            Table => "table",
            Concat => "concat",
            Meta => "meta",
            Rc => "rc",
        }
    }
}

/// The Rayfall name, as [`Operation::as_str`] gives it.
impl std::fmt::Display for Operation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
