//! Fluent query builders: select / update / insert / upsert / joins.
//!
//! `select` compiles to a dict AST `{projections…, from, where, by}` wrapped in
//! `(select dict)` and evaluated; `update`/`insert`/`upsert` call the core
//! query builtins directly. Mirrors `rayforce-py/types/table.py`.

use crate::error::{owned_materialized, Error, ErrorCode, Result};
use crate::expr::{col, Expr, Node};
use crate::kinds::{Dict, Kind, List, Table, Vector};
use crate::ops::Operation;
use crate::runtime::eval_value;
use crate::text::Sym;
use crate::value::Value;
use rayforce_sys as sys;

/// Aggregation operations that collapse a column to a single value.
fn is_aggregation(op: Operation) -> bool {
    matches!(
        op,
        Operation::Sum
            | Operation::Avg
            | Operation::Count
            | Operation::Min
            | Operation::Max
            | Operation::First
            | Operation::Last
            | Operation::Median
    )
}

/// Rewrite `(sum (filter c m))` → `(sum (if m c 0))` for the select/DAG path,
/// where `filter` isn't DAG-lowerable but `if` lowers to an element-wise mask.
/// Recurses through the tree.
fn dag_rewrite(e: &Expr) -> Expr {
    let Expr(node) = e;
    match node {
        Node::Op(op @ (Operation::Sum | Operation::Count), ops) if ops.len() == 1 => {
            if let Expr(Node::Op(Operation::Filter, f)) = &ops[0] {
                if let [c, m] = f.as_slice() {
                    // A count sums a 1 per kept row.
                    let kept = if *op == Operation::Sum {
                        dag_rewrite(c)
                    } else {
                        Expr::from(1)
                    };
                    return Expr::op(
                        Operation::Sum,
                        [Expr::op(
                            Operation::If,
                            [dag_rewrite(m), kept, Expr::from(0)],
                        )],
                    );
                }
            }
            Expr::op(*op, [dag_rewrite(&ops[0])])
        }
        Node::Op(op, ops) => Expr::op(*op, ops.iter().map(dag_rewrite)),
        Node::Call(name, ops) => Expr(Node::Call(
            name.clone(),
            ops.iter().map(dag_rewrite).collect(),
        )),
        Node::Col(_) | Node::Lit(_) => e.clone(),
    }
}

/// `e` in the engine's form for the select/DAG path.
fn lower_query_expr(e: &Expr) -> Result<Value> {
    dag_rewrite(e).lower()
}

/// The direction of [`Select::order_by`], the core's `asc` and `desc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Order {
    /// Smallest first, the core's `xasc`.
    Asc,
    /// Largest first, the core's `xdesc`.
    Desc,
}

/// A `select` query builder: it runs nothing until [`execute`](Self::execute).
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// # rayforce::Runtime::scope(|rt| {
/// # let t: rayforce::Value<rayforce::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
/// t.select().filter(rayforce::col("x").gt(1));
/// # Ok(())
/// # }).unwrap();
/// ```
/// Control:
/// ```
/// #![deny(unused_must_use)]
/// # rayforce::Runtime::scope(|rt| {
/// # let t: rayforce::Value<rayforce::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
/// let big = t.select().filter(rayforce::col("x").gt(1)).execute()?;
/// assert_eq!(big.nrows(), 2);
/// # Ok(())
/// # }).unwrap();
/// ```
#[derive(Debug)]
#[must_use = "a query does nothing until `execute` runs it"]
pub struct Select {
    from: Value,
    proj: Vec<(String, Expr)>,
    wheres: Vec<Expr>,
    by: Vec<(String, Expr)>,
    order: Option<(Vec<String>, Order)>,
}

impl Select {
    pub(crate) fn new(from: Value) -> Self {
        Self {
            from,
            proj: Vec::new(),
            wheres: Vec::new(),
            by: Vec::new(),
            order: None,
        }
    }

    /// Project a column through unchanged.
    pub fn col(mut self, name: impl Into<String>) -> Self {
        let n = name.into();
        self.proj.push((n.clone(), col(n)));
        self
    }

    /// Project several columns through unchanged.
    pub fn cols<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        for n in names {
            let n = n.into();
            self.proj.push((n.clone(), col(n)));
        }
        self
    }

    /// Add a named computed / aggregation column.
    pub fn agg(mut self, name: impl Into<String>, expr: impl Into<Expr>) -> Self {
        self.proj.push((name.into(), expr.into()));
        self
    }

    /// Add a `where` predicate (multiple predicates are AND-combined).
    pub fn filter(mut self, predicate: impl Into<Expr>) -> Self {
        self.wheres.push(predicate.into());
        self
    }

    /// Group by a column.
    pub fn by(mut self, name: impl Into<String>) -> Self {
        let n = name.into();
        self.by.push((n.clone(), col(n)));
        self
    }

    /// Group by a named computed expression.
    pub fn by_expr(mut self, name: impl Into<String>, expr: impl Into<Expr>) -> Self {
        self.by.push((name.into(), expr.into()));
        self
    }

    /// Order the result by columns, in `order`:
    /// `order_by(["price"], Order::Desc)`.
    pub fn order_by<I, S>(mut self, cols: I, order: Order) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.order = Some((cols.into_iter().map(Into::into).collect(), order));
        self
    }

    /// Build the select dict AST.
    fn compile_dict(&self) -> Result<Value<Dict>> {
        let mut keys: Vec<String> = Vec::new();
        let mut vals: Vec<Value> = Vec::new();

        for (name, expr) in &self.proj {
            keys.push(name.clone());
            vals.push(lower_query_expr(expr)?);
        }

        if !self.by.is_empty() {
            let bk: Vec<String> = self.by.iter().map(|(n, _)| n.clone()).collect();
            let bv: Vec<Value> = self
                .by
                .iter()
                .map(|(_, e)| lower_query_expr(e))
                .collect::<Result<_>>()?;
            keys.push("by".to_string());
            vals.push(Value::dict(Value::<Vector<Sym>>::names(&bk)?, Value::list(&bv))?.into_any());
        }

        keys.push("from".to_string());
        vals.push(self.from.clone());

        if !self.wheres.is_empty() {
            let mut combined = self.wheres[0].clone();
            for w in &self.wheres[1..] {
                combined = combined.and(w.clone());
            }
            keys.push("where".to_string());
            vals.push(lower_query_expr(&combined)?);
        }

        Value::dict(Value::<Vector<Sym>>::names(&keys)?, Value::list(&vals))
    }

    fn is_aggregation_only(&self) -> bool {
        if !self.by.is_empty() || self.proj.is_empty() {
            return false;
        }
        self.proj
            .iter()
            .all(|(_, e)| matches!(e, Expr(Node::Op(op, _)) if is_aggregation(*op)))
    }

    /// Compile, evaluate, and return the resulting table.
    pub fn execute(&self) -> Result<Value<Table>> {
        let dict = self.compile_dict()?;
        let select_ast = Value::list(&[Value::name_ref("select"), dict.into_any()]);

        let result = match &self.order {
            Some((cols, order)) => {
                let op = match order {
                    Order::Asc => Operation::Xasc,
                    Order::Desc => Operation::Xdesc,
                };
                let ast = Value::list(&[
                    Value::name_ref(op.as_str()),
                    select_ast.into_any(),
                    Value::<Vector<Sym>>::names(cols)?.into_any(),
                ]);
                eval_value(&ast)?
            }
            None => eval_value(&select_ast)?,
        };

        let result = if self.is_aggregation_only() {
            take_rows(&result, 1)?
        } else {
            result
        };
        result.try_into()
    }
}

/// An `update` query builder: it runs nothing until
/// [`execute`](Self::execute).
#[derive(Debug)]
#[must_use = "a query does nothing until `execute` runs it"]
pub struct Update {
    from: Value,
    sets: Vec<(String, Expr)>,
    wheres: Vec<Expr>,
}

impl Update {
    pub(crate) fn new(from: Value) -> Self {
        Self {
            from,
            sets: Vec::new(),
            wheres: Vec::new(),
        }
    }

    /// Set / add a column to the given expression.
    pub fn set(mut self, name: impl Into<String>, expr: impl Into<Expr>) -> Self {
        self.sets.push((name.into(), expr.into()));
        self
    }

    /// Restrict the update to matching rows.
    pub fn filter(mut self, predicate: impl Into<Expr>) -> Self {
        self.wheres.push(predicate.into());
        self
    }

    fn compile_dict(&self) -> Result<Value<Dict>> {
        let mut keys: Vec<String> = Vec::new();
        let mut vals: Vec<Value> = Vec::new();
        for (name, expr) in &self.sets {
            keys.push(name.clone());
            vals.push(lower_query_expr(expr)?);
        }
        keys.push("from".to_string());
        vals.push(self.from.clone());
        if !self.wheres.is_empty() {
            let mut combined = self.wheres[0].clone();
            for w in &self.wheres[1..] {
                combined = combined.and(w.clone());
            }
            keys.push("where".to_string());
            vals.push(lower_query_expr(&combined)?);
        }
        Value::dict(Value::<Vector<Sym>>::names(&keys)?, Value::list(&vals))
    }

    /// Apply the update and return the new table.
    pub fn execute(&self) -> Result<Value<Table>> {
        let dict = self.compile_dict()?;
        let mut args = [dict.as_ptr()];
        // SAFETY: on the runtime's thread (building `dict` asserted it). It is
        // `ray_update`, which borrows its `n` forms (the header); `dict` is
        // live until the call returns.
        let r = unsafe { sys::ray_update_fn(args.as_mut_ptr(), 1) };
        // SAFETY: `ray_update` answers an owned value (maybe lazy) or error, not
        // yet used, on this thread: what `owned_materialized` takes.
        unsafe { owned_materialized(r) }?.try_into()
    }
}

impl Value<Table> {
    /// Begin a `select` over this table.
    pub fn select(&self) -> Select {
        Select::new(self.clone().into_any())
    }

    /// Begin an `update` over this table.
    pub fn update(&self) -> Update {
        Update::new(self.clone().into_any())
    }

    /// Append a single row of scalar values, returning the new table; `self`
    /// is unchanged, so a dropped result is flagged:
    ///
    /// ```compile_fail
    /// #![deny(unused_must_use)]
    /// # rayforce::Runtime::scope(|rt| {
    /// # let t: rayforce::Value<rayforce::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// let row = [rayforce::Value::try_from(4)?];
    /// t.insert_row(&row);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control:
    /// ```
    /// #![deny(unused_must_use)]
    /// # rayforce::Runtime::scope(|rt| {
    /// # let t: rayforce::Value<rayforce::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// let row = [rayforce::Value::try_from(4)?];
    /// let t = t.insert_row(&row)?;
    /// assert_eq!(t.nrows(), 4);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// Rust does not fire the warning through `?`: `t.insert_row(&row)?;`
    /// compiles silently.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn insert_row(&self, values: &[Value]) -> Result<Self> {
        let data = Value::list(values);
        self.insert_data(&data)
    }

    /// Append rows column-wise (each `Value` is a column vector).
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn insert_columns(&self, columns: &[Value]) -> Result<Self> {
        let data = Value::list(columns);
        self.insert_data(&data)
    }

    fn insert_data(&self, data: &Value<List>) -> Result<Self> {
        let mut args = [self.as_ptr(), data.as_ptr()];
        // SAFETY: on the runtime's thread (building `data` asserted it). It is
        // `ray_insert`, which borrows its `n` forms (the header); both are
        // live until the call returns.
        let r = unsafe { sys::ray_insert_fn(args.as_mut_ptr(), 2) };
        // SAFETY: `ray_insert` answers an owned value (maybe lazy) or error, not
        // yet used, on this thread: what `owned_materialized` takes.
        unsafe { owned_materialized(r) }?.try_into()
    }

    /// Upsert rows column-wise, treating the first `key_columns` columns as the
    /// match key.
    ///
    /// # Errors
    /// [`ErrorCode::Range`] when `key_columns` exceeds `i64::MAX`, the core's
    /// count, and the core's error when it refuses the upsert.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn upsert_columns(&self, key_columns: usize, columns: &[Value]) -> Result<Self> {
        let keys = Value::i64(count_i64(key_columns, "upsert_columns")?);
        let data = Value::list(columns);
        let mut args = [self.as_ptr(), keys.as_ptr(), data.as_ptr()];
        // SAFETY: on the runtime's thread (building `keys` asserted it). It is
        // `ray_upsert`, which borrows its `n` forms (the header); all are
        // live until the call returns.
        let r = unsafe { sys::ray_upsert_fn(args.as_mut_ptr(), 3) };
        // SAFETY: `ray_upsert` answers an owned value (maybe lazy) or error, not
        // yet used, on this thread: what `owned_materialized` takes.
        unsafe { owned_materialized(r) }?.try_into()
    }

    /// First `n` rows.
    ///
    /// A count is a `usize`, so a negative one does not compile:
    ///
    /// ```compile_fail
    /// # rayforce::Runtime::scope(|rt| {
    /// # let t: rayforce::Value<rayforce::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// t.head(-1)?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control:
    /// ```no_run
    /// # rayforce::Runtime::scope(|rt| {
    /// # let t: rayforce::Value<rayforce::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// t.head(1)?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// # Errors
    /// [`ErrorCode::Range`] when `n` exceeds `i64::MAX`, the core's count.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn head(&self, n: usize) -> Result<Self> {
        take_rows(self, count_i64(n, "head")?)?.try_into()
    }

    /// Last `n` rows.
    ///
    /// # Errors
    /// [`ErrorCode::Range`] when `n` exceeds `i64::MAX`, the core's count.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn tail(&self, n: usize) -> Result<Self> {
        take_rows(self, -count_i64(n, "tail")?)?.try_into()
    }

    /// `n` rows, by the core's `take`: a positive `n` takes the first `n`
    /// rows, as [`head`](Self::head) does, and a negative `n` the last `|n|`,
    /// as [`tail`](Self::tail) does.
    ///
    /// ```
    /// # use rayforce::{Runtime, Table, Value, Vector, I64};
    /// Runtime::scope(|rt| {
    ///     let t = rt.eval("(table [x] (list [1 2 3 4 5]))")?;
    ///     let t: Value<Table> = t.try_into()?;
    ///     let last: Value<Vector<I64>> = t.take(-2)?.column("x")?.expect("x").try_into()?;
    ///     assert_eq!(last.iter().map(I64::get).collect::<Vec<_>>(), [Some(4), Some(5)]);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn take(&self, n: i64) -> Result<Self> {
        take_rows(self, n)?.try_into()
    }

    /// Inner join with `other` on the given key columns.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn inner_join<S: AsRef<str>>(&self, other: &Self, on: &[S]) -> Result<Self> {
        self.join(Operation::InnerJoin, other, on)
    }

    /// Left join with `other` on the given key columns.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn left_join<S: AsRef<str>>(&self, other: &Self, on: &[S]) -> Result<Self> {
        self.join(Operation::LeftJoin, other, on)
    }

    /// As-of join with `other` on the given key columns.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn asof_join<S: AsRef<str>>(&self, other: &Self, on: &[S]) -> Result<Self> {
        self.join(Operation::AsofJoin, other, on)
    }

    fn join<S: AsRef<str>>(&self, op: Operation, other: &Self, on: &[S]) -> Result<Self> {
        let on_vec = Value::<Vector<Sym>>::names(on)?;
        let ast = Value::list(&[
            Value::name_ref(op.as_str()),
            on_vec.into_any(),
            self.clone().into_any(),
            other.clone().into_any(),
        ]);
        eval_value(&ast)?.try_into()
    }
}

/// Evaluate `(take value n)` and return the result value.
fn take_rows<K: Kind>(table: &Value<K>, n: i64) -> Result<Value> {
    let ast = Value::list(&[Value::name_ref("take"), table.into(), Value::i64(n)]);
    eval_value(&ast)
}

/// A count the caller gave `op`, as the core's `i64`.
fn count_i64(n: usize, op: &str) -> Result<i64> {
    i64::try_from(n)
        .map_err(|_| Error::msg(ErrorCode::Range, format!("{op}: count {n} overflows i64")))
}
