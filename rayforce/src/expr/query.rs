//! Fluent query builders: select / update / insert / upsert / joins.
//!
//! `select` compiles to a dict AST `{projections…, from, where, by}` wrapped in
//! `(select dict)` and evaluated; `update`/`insert`/`upsert` call the core
//! query builtins directly. Mirrors `rayforce-py/types/table.py`.

use std::collections::HashSet;

use crate::error::{owned_materialized, Error, ErrorCode, Result};
use crate::expr::Operation;
use crate::expr::{col, Expr, Node};
use crate::runtime::eval_value;
use crate::types::Sym;
use crate::types::{Dict, Kind, Table, Vector};
use crate::value::Value;
use rayforce_sys as sys;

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

/// The keys the core reads as a clause of a query dict rather than as a
/// column: its `select` and `update` skip them among the outputs
/// (src/ops/query.c).
const CLAUSES: [&str; 7] = ["from", "where", "by", "take", "asc", "desc", "nearest"];

/// Refuse with `Domain` a column name a query dict cannot carry: a clause
/// word, whose column the core would skip or read as the clause, and a name
/// used twice, which the core's dict keeps twice (RayforceDB/rayforce#2607;
/// drop that half at the core bump that refuses it, #89).
fn refuse_column_names<'a>(api: &str, names: impl IntoIterator<Item = &'a String>) -> Result<()> {
    let mut seen = HashSet::new();
    for name in names {
        if CLAUSES.contains(&name.as_str()) {
            return Err(Error::msg(
                ErrorCode::Domain,
                format!("{api}: {name:?} is a clause of the query, not a column name"),
            ));
        }
        if !seen.insert(name) {
            return Err(Error::msg(
                ErrorCode::Domain,
                format!("{api}: the column name {name:?} is used twice"),
            ));
        }
    }
    Ok(())
}

/// `e` in the engine's form for the select/DAG path.
fn lower_query_expr(e: &Expr) -> Result<Value> {
    dag_rewrite(e).lower()
}

/// A query's `where` clause: every predicate a builder's `filter` was given,
/// joined with `and` as each is added, so a builder run again lowers the
/// chain only.
#[derive(Clone, Debug, Default)]
struct Where(Option<Expr>);

impl Where {
    /// Join `predicate` to the predicates held.
    fn and(&mut self, predicate: Expr) {
        self.0 = Some(match self.0.take() {
            Some(held) => held.and(predicate),
            None => predicate,
        });
    }

    /// Add the clause, lowered, to `dict`; nothing when no predicate was
    /// added.
    fn lower_into(&self, dict: &mut QueryDict<'_>) -> Result<()> {
        if let Some(predicate) = &self.0 {
            dict.push("where", lower_query_expr(predicate)?);
        }
        Ok(())
    }
}

/// A query dict as it is built: each column or clause name pushed with its
/// value, so no key lands without the value at its index.
#[derive(Default)]
struct QueryDict<'a> {
    keys: Vec<&'a str>,
    vals: Vec<Value>,
}

impl<'a> QueryDict<'a> {
    fn push(&mut self, key: &'a str, val: Value) {
        self.keys.push(key);
        self.vals.push(val);
    }

    /// The dict: the names as a symbol vector, the values as a list.
    fn finish(self) -> Result<Value<Dict>> {
        let keys = Value::<Vector<Sym>>::names(&self.keys)?.into_any();
        Value::dict_of_distinct_keys(keys, Value::list(&self.vals)?.into_any())
    }
}

/// The direction of [`Select::order_by`].
///
/// ```
/// use rayforce::expr::Order;
/// use rayforce::types::Table;
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|rt| {
///     let t: Value<Table> = rt.eval("(table [x] (list [2 3 1]))")?.try_into()?;
///     let up = t.select().order_by(["x"], Order::Asc).execute()?;
///     assert_eq!(up.column("x")?.expect("x").to_string(), "[1 2 3]");
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Order {
    /// Smallest first, the core's `xasc`.
    Asc,
    /// Largest first, the core's `xdesc`.
    Desc,
}

assert_send_sync!(Order);

/// A `select` query over a table, from [`Value::<Table>::select`]: it runs
/// nothing until [`execute`](Self::execute).
///
/// Each method adds to the query and hands the builder back. The result's
/// columns are the projections in the order they were added, after the
/// group keys of [`by`](Self::by) when there are any. With no projection the
/// query keeps every column, as SQL's `SELECT *` does.
///
/// ```
/// use rayforce::expr::{col, Order};
/// use rayforce::text::sym;
/// use rayforce::types::Table;
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|rt| {
///     let t: Value<Table> =
///         rt.eval("(table [sym price] (list ['A 'B 'A] [10 20 30]))")?.try_into()?;
///     let r = t
///         .select()
///         .agg("total", col("price").sum())
///         .by("sym")
///         .order_by(["total"], Order::Desc)
///         .execute()?;
///     assert_eq!(r.column("sym")?.expect("sym").to_string(), "[A B]");
///     assert_eq!(r.column("total")?.expect("total").to_string(), "[40 20]");
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// A builder dropped without `execute` is flagged:
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// # rayforce::Runtime::scope(|rt| {
/// # let t: rayforce::Value<rayforce::types::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
/// t.select().filter(rayforce::expr::col("x").gt(1));
/// # Ok(())
/// # }).unwrap();
/// ```
/// Control:
/// ```
/// #![deny(unused_must_use)]
/// # rayforce::Runtime::scope(|rt| {
/// # let t: rayforce::Value<rayforce::types::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
/// let big = t.select().filter(rayforce::expr::col("x").gt(1)).execute()?;
/// assert_eq!(big.nrows(), 2);
/// # Ok(())
/// # }).unwrap();
/// ```
///
/// A clone is a second builder over the same table, one reference-count
/// increment, which goes on apart from this one: a base query kept and
/// narrowed per call.
#[derive(Clone, Debug)]
#[must_use = "a query does nothing until `execute` runs it"]
pub struct Select {
    from: Value,
    proj: Vec<(String, Expr)>,
    filter: Where,
    by: Vec<(String, Expr)>,
    order: Option<(Vec<String>, Order)>,
}

impl Select {
    pub(crate) fn new(from: Value) -> Self {
        Self {
            from,
            proj: Vec::new(),
            filter: Where::default(),
            by: Vec::new(),
            order: None,
        }
    }

    /// Project the column `name` through unchanged.
    ///
    /// The name resolves as [`col`](crate::expr::col) resolves it: a name the
    /// table lacks is read as a **Global** or a builtin, and fails at
    /// [`execute`](Self::execute) when nothing has it.
    ///
    /// ```
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    /// let r = t.select().col("b").execute()?;
    /// assert_eq!(r.column_names()?, ["b"]);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn col(mut self, name: impl Into<String>) -> Self {
        let n = name.into();
        self.proj.push((n.clone(), col(n)));
        self
    }

    /// Project each of `names` through unchanged, as [`col`](Self::col)
    /// does one.
    ///
    /// ```
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [a b c] (list [1] [2] [3]))")?.try_into()?;
    /// let r = t.select().cols(["c", "a"]).execute()?;
    /// assert_eq!(r.column_names()?, ["c", "a"]);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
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

    /// Add the column `name`, computed by `expr`.
    ///
    /// An element-wise `expr` gives a value per row. An aggregate, such as
    /// [`Expr::sum`], gives one value: per group under [`by`](Self::by), and
    /// otherwise one row when every projection is an aggregate, or the value
    /// repeated on each row when one is not. A `name` used twice, or one of
    /// the query's clause words (`from`, `where`, `by`, `take`, `asc`,
    /// `desc`, `nearest`), fails [`execute`](Self::execute).
    ///
    /// ```
    /// # use rayforce::expr::col;
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [p q] (list [1 2 3] [10 20 30]))")?.try_into()?;
    /// let per_row = t.select().agg("pq", col("p") * col("q")).execute()?;
    /// assert_eq!(per_row.column("pq")?.expect("pq").to_string(), "[10 40 90]");
    /// let summary = t.select().agg("n", col("p").count()).agg("s", col("q").sum()).execute()?;
    /// assert_eq!(summary.nrows(), 1);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn agg(mut self, name: impl Into<String>, expr: impl Into<Expr>) -> Self {
        self.proj.push((name.into(), expr.into()));
        self
    }

    /// Keep the rows where `predicate`, a boolean per row, is true.
    ///
    /// Several calls are combined with `and`. The filter applies before
    /// grouping and aggregation.
    ///
    /// ```
    /// # use rayforce::expr::col;
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2 3 4]))")?.try_into()?;
    /// let r = t.select().filter(col("x").gt(1)).filter(col("x").lt(4)).execute()?;
    /// assert_eq!(r.column("x")?.expect("x").to_string(), "[2 3]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn filter(mut self, predicate: impl Into<Expr>) -> Self {
        self.filter.and(predicate.into());
        self
    }

    /// Group by the column `name`, one result row per distinct value.
    ///
    /// The group keys come first in the result. Several calls group by every
    /// key together. The order of the groups is the core's and changes with
    /// the table's size, so a query that needs one adds
    /// [`order_by`](Self::order_by). A column the table lacks fails at
    /// [`execute`](Self::execute) with
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain).
    ///
    /// ```
    /// # use rayforce::expr::{col, Order};
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [k x] (list ['b 'a 'b] [1 2 3]))")?.try_into()?;
    /// let r = t.select().agg("s", col("x").sum()).by("k").order_by(["k"], Order::Asc).execute()?;
    /// assert_eq!(r.column_names()?, ["k", "s"]);
    /// assert_eq!(r.column("s")?.expect("s").to_string(), "[2 4]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn by(mut self, name: impl Into<String>) -> Self {
        let n = name.into();
        self.by.push((n.clone(), col(n)));
        self
    }

    /// Group by the value of `expr`, kept as the key column `name`.
    ///
    /// ```
    /// # use rayforce::expr::{col, Order};
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// let r = t
    ///     .select()
    ///     .agg("s", col("x").sum())
    ///     .by_expr("odd", col("x") % 2)
    ///     .order_by(["odd"], Order::Asc)
    ///     .execute()?;
    /// assert_eq!(r.column("odd")?.expect("odd").to_string(), "[0 1]");
    /// assert_eq!(r.column("s")?.expect("s").to_string(), "[2 4]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn by_expr(mut self, name: impl Into<String>, expr: impl Into<Expr>) -> Self {
        self.by.push((name.into(), expr.into()));
        self
    }

    /// Sort the result by the columns `cols`, the first the main key, in
    /// `order`.
    ///
    /// The columns are the result's, so an [`agg`](Self::agg) name works. A
    /// later call replaces an earlier one. A column the result lacks fails at
    /// [`execute`](Self::execute) with
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain).
    ///
    /// ```
    /// # use rayforce::expr::Order;
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [2 3 1]))")?.try_into()?;
    /// let r = t.select().order_by(["x"], Order::Desc).execute()?;
    /// assert_eq!(r.column("x")?.expect("x").to_string(), "[3 2 1]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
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
        refuse_column_names("select", self.proj.iter().map(|(n, _)| n))?;
        refuse_column_names("select", self.by.iter().map(|(n, _)| n))?;
        let mut dict = QueryDict::default();
        for (name, expr) in &self.proj {
            dict.push(name, lower_query_expr(expr)?);
        }
        if !self.by.is_empty() {
            let mut by = QueryDict::default();
            for (name, expr) in &self.by {
                by.push(name, lower_query_expr(expr)?);
            }
            dict.push("by", by.finish()?.into_any());
        }
        dict.push("from", self.from.clone());
        self.filter.lower_into(&mut dict)?;
        dict.finish()
    }

    /// Run the query and return the result, a new table; the source table is
    /// unchanged.
    ///
    /// It borrows the builder, so the same query can run again, on the
    /// table as it was when [`select`](Value::<Table>::select) was called.
    ///
    /// # Errors
    ///
    /// - [`ErrorCode::Schema`](crate::ErrorCode::Schema) for a name in a
    ///   projection or a filter that neither the table nor the environment
    ///   has;
    /// - [`ErrorCode::Domain`](crate::ErrorCode::Domain) for a
    ///   [`by`](Self::by) column the table lacks, an
    ///   [`order_by`](Self::order_by) column the result lacks, and an output
    ///   or `by` name used twice or that is a clause word (`from`, `where`,
    ///   `by`, `take`, `asc`, `desc`, `nearest`);
    /// - [`ErrorCode::Range`](crate::ErrorCode::Range) for a native
    ///   **Literal** the core would read as a **Null**, as
    ///   [`Expr::execute`] refuses it;
    /// - the core's error when an expression refuses its operands, as
    ///   [`Expr::execute`] lists, and [`ErrorCode::Oom`](crate::ErrorCode::Oom)
    ///   when it cannot allocate the query the builder makes.
    ///
    /// ```
    /// # use rayforce::expr::col;
    /// # use rayforce::types::Table;
    /// # use rayforce::{ErrorCode, Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2]))")?.try_into()?;
    /// let err = t.select().col("nope").execute().unwrap_err();
    /// assert_eq!(err.code(), ErrorCode::Schema);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn execute(&self) -> Result<Value<Table>> {
        let dict = self.compile_dict()?;
        let select_ast = Value::list(&[Value::name_ref("select")?, dict.into_any()])?;

        let result = match &self.order {
            Some((cols, order)) => {
                let op = match order {
                    Order::Asc => Operation::Xasc,
                    Order::Desc => Operation::Xdesc,
                };
                let ast = Value::list(&[
                    Value::name_ref(op.as_str())?,
                    select_ast.into_any(),
                    Value::<Vector<Sym>>::names(cols)?.into_any(),
                ])?;
                eval_value(&ast)?
            }
            None => eval_value(&select_ast)?,
        };
        result.try_into()
    }
}

/// An `update` query over a table, from [`Value::<Table>::update`]: it runs
/// nothing until [`execute`](Self::execute), which returns a new table and
/// leaves the source unchanged.
///
/// ```
/// use rayforce::expr::col;
/// use rayforce::text::sym;
/// use rayforce::types::Table;
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|rt| {
///     let t: Value<Table> = rt.eval("(table [k x] (list ['a 'b] [1 2]))")?.try_into()?;
///     let r = t.update().set("x", col("x") * 10).filter(col("k").eq(sym("b"))).execute()?;
///     assert_eq!(r.column("x")?.expect("x").to_string(), "[1 20]");
///     assert_eq!(t.column("x")?.expect("x").to_string(), "[1 2]");
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// A clone is a second builder over the same table, which goes on apart
/// from this one, as a [`Select`]'s does.
#[derive(Clone, Debug)]
#[must_use = "a query does nothing until `execute` runs it"]
pub struct Update {
    from: Value,
    sets: Vec<(String, Expr)>,
    filter: Where,
}

impl Update {
    pub(crate) fn new(from: Value) -> Self {
        Self {
            from,
            sets: Vec::new(),
            filter: Where::default(),
        }
    }

    /// Set the column `name` to `expr`, adding it when the table has none.
    ///
    /// `expr` is computed per row, or broadcast when it is an atom or an
    /// aggregate. Under a [`filter`](Self::filter), only the matching rows
    /// change.
    ///
    /// ```
    /// # use rayforce::expr::col;
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// let r = t.update().set("y", col("x") * 10).execute()?;
    /// assert_eq!(r.column_names()?, ["x", "y"]);
    /// assert_eq!(r.column("y")?.expect("y").to_string(), "[10 20 30]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn set(mut self, name: impl Into<String>, expr: impl Into<Expr>) -> Self {
        self.sets.push((name.into(), expr.into()));
        self
    }

    /// Restrict the update to the rows where `predicate` is true; several
    /// calls are combined with `and`. The rows that do not match keep their
    /// values and stay in the result.
    ///
    /// ```
    /// # use rayforce::expr::col;
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// let r = t.update().set("x", 0).filter(col("x").gt(1)).execute()?;
    /// assert_eq!(r.column("x")?.expect("x").to_string(), "[1 0 0]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn filter(mut self, predicate: impl Into<Expr>) -> Self {
        self.filter.and(predicate.into());
        self
    }

    fn compile_dict(&self) -> Result<Value<Dict>> {
        refuse_column_names("update", self.sets.iter().map(|(n, _)| n))?;
        let mut dict = QueryDict::default();
        for (name, expr) in &self.sets {
            dict.push(name, lower_query_expr(expr)?);
        }
        dict.push("from", self.from.clone());
        self.filter.lower_into(&mut dict)?;
        dict.finish()
    }

    /// Run the update and return the new table; the source table is
    /// unchanged, and the builder can run again.
    ///
    /// # Errors
    ///
    /// For a name neither the table nor the environment has,
    /// [`ErrorCode::Schema`](crate::ErrorCode::Schema) in a
    /// [`set`](Self::set) and [`ErrorCode::Name`](crate::ErrorCode::Name) in
    /// a [`filter`](Self::filter);
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain) for a
    /// [`set`](Self::set) name used twice or that is a clause word; and the
    /// errors [`Select::execute`] lists
    /// for its expressions, [`ErrorCode::Oom`](crate::ErrorCode::Oom)
    /// included.
    ///
    /// ```
    /// # use rayforce::expr::col;
    /// # use rayforce::types::Table;
    /// # use rayforce::{ErrorCode, Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2]))")?.try_into()?;
    /// let err = t.update().set("y", col("nope")).execute().unwrap_err();
    /// assert_eq!(err.code(), ErrorCode::Schema);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn execute(&self) -> Result<Value<Table>> {
        let dict = self.compile_dict()?;
        let mut args = [dict.as_ptr()];
        // SAFETY: on the runtime's thread (building `dict` asserted it). It is
        // `ray_update`, which borrows its `n` forms (the header); `dict` is
        // live until the call returns.
        let r = unsafe { sys::ray_update(args.as_mut_ptr(), 1) };
        // SAFETY: `ray_update` answers an owned value (maybe lazy) or error, not
        // yet used, on this thread: what `owned_materialized` takes.
        unsafe { owned_materialized(r) }?.try_into()
    }
}

impl Value<Table> {
    /// A [`Select`] over this table, which runs when its
    /// [`execute`](Select::execute) is called.
    ///
    /// The builder holds its own handle to the table, so it outlives `self`.
    ///
    /// ```
    /// # use rayforce::expr::col;
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// let big = t.select().filter(col("x").gt(1)).execute()?;
    /// assert_eq!(big.nrows(), 2);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn select(&self) -> Select {
        Select::new(self.clone().into_any())
    }

    /// An [`Update`] over this table, which runs when its
    /// [`execute`](Update::execute) is called and leaves this table
    /// unchanged.
    ///
    /// ```
    /// # use rayforce::expr::col;
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// let r = t.update().set("x", col("x") + 1).execute()?;
    /// assert_eq!(r.column("x")?.expect("x").to_string(), "[2 3 4]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn update(&self) -> Update {
        Update::new(self.clone().into_any())
    }

    /// Append a single row of scalar values, returning the new table; `self`
    /// is unchanged, so a dropped result is flagged:
    ///
    /// ```compile_fail
    /// #![deny(unused_must_use)]
    /// # rayforce::Runtime::scope(|rt| {
    /// # let t: rayforce::Value<rayforce::types::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// t.insert_row(rayforce::row![4_i64]);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control:
    /// ```
    /// #![deny(unused_must_use)]
    /// # rayforce::Runtime::scope(|rt| {
    /// # let t: rayforce::Value<rayforce::types::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// let t = t.insert_row(rayforce::row![4_i64])?;
    /// assert_eq!(t.nrows(), 4);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// Rust does not fire the warning through `?`: `t.insert_row(row)?;`
    /// compiles silently.
    ///
    /// `values` holds one atom per column, in column order: an array, a
    /// slice or a `Vec` of [`Value`], owned or borrowed. [`row!`](crate::row)
    /// builds one from values of mixed types.
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::Table;
    /// use rayforce::{row, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [sym px] (list ['MSFT] [1.5]))")?.try_into()?;
    ///     let t = t.insert_row(row![sym("AAPL"), 189.5])?;
    ///     assert_eq!(t.column("px")?.expect("px").to_string(), "[1.5 189.5]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Length`](crate::ErrorCode::Length) when `values` holds
    /// another count than the table has columns, before the core sees
    /// them, and when the values would give the columns different row
    /// counts, as a vector of two beside atoms does;
    /// [`ErrorCode::Type`](crate::ErrorCode::Type) when a value's type is
    /// not its column's; [`ErrorCode::Oom`](crate::ErrorCode::Oom) when the
    /// core cannot allocate the query it builds.
    ///
    /// ```
    /// # use rayforce::types::Table;
    /// # use rayforce::{ErrorCode, Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [a b] (list [1] [2]))")?.try_into()?;
    /// let err = t.insert_row(rayforce::row![3_i64]).unwrap_err();
    /// assert_eq!(err.code(), ErrorCode::Length);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn insert_row(&self, values: impl AsRef<[Value]>) -> Result<Self> {
        let values = values.as_ref();
        self.check_width("insert_row", values)?;
        self.insert_data("insert_row", values)
    }

    /// Append rows given column-wise, returning the new table; `self` is
    /// unchanged.
    ///
    /// `columns` holds one vector per column, in column order, all of the
    /// same length: the rows to append. It is an array, a slice or a `Vec`
    /// of [`Value`], owned or borrowed; [`columns!`](crate::columns) builds
    /// one from columns of mixed types. The compiler cannot see a table's
    /// width, so the count is checked when this runs.
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::{Sym, Table, Vector};
    /// use rayforce::{columns, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [k x] (list ['a] [1]))")?.try_into()?;
    ///     let ks = Value::<Vector<Sym>>::try_from([sym("b"), sym("c")])?;
    ///     let t = t.insert_columns(columns![ks, [2_i64, 3]])?;
    ///     assert_eq!(t.column("x")?.expect("x").to_string(), "[1 2 3]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Length`] when `columns` holds another count than the
    /// table has columns, before the core sees them, or when the columns
    /// would gain different row counts; a non-empty list column gains one
    /// row, the core boxing its value as one cell. [`ErrorCode::Type`] when
    /// a column's type is not the table's.
    ///
    /// [`ErrorCode::Oom`] when the core cannot allocate the query it builds.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn insert_columns(&self, columns: impl AsRef<[Value]>) -> Result<Self> {
        let columns = columns.as_ref();
        self.check_width("insert_columns", columns)?;
        self.insert_data("insert_columns", columns)
    }

    /// Refuse with `Length` `values`, one per column, of another count than
    /// this table's columns: a row's atoms or the vectors of the columns.
    fn check_width(&self, op: &str, values: &[Value]) -> Result<()> {
        let width = self.ncols();
        if values.len() == width {
            return Ok(());
        }
        Err(Error::msg(
            ErrorCode::Length,
            format!(
                "{op}: {} values where the table has {width} columns",
                values.len()
            ),
        ))
    }

    /// Append `values`, one per column, through the core's `insert`.
    fn insert_data(&self, op: &str, values: &[Value]) -> Result<Self> {
        let data = Value::list(values)?;
        let mut args = [self.as_ptr(), data.as_ptr()];
        // SAFETY: on the runtime's thread (building `data` asserted it). It is
        // `ray_insert`, which borrows its `n` forms (the header); both are
        // live until the call returns.
        let r = unsafe { sys::ray_insert(args.as_mut_ptr(), 2) };
        // SAFETY: `ray_insert` answers an owned value (maybe lazy) or error, not
        // yet used, on this thread: what `owned_materialized` takes.
        let t: Self = unsafe { owned_materialized(r) }?.try_into()?;
        // The core's `insert` appends what each value holds, so values that
        // add different row counts leave a table whose columns disagree on
        // its row count (RayforceDB/rayforce#2606). How many rows a value
        // adds is the core's rule (a list column boxes a whole value as one
        // cell), so the check reads the table it built. Drop it at the core
        // bump that refuses them (#89).
        t.check_rows_added(op, self.nrows())?;
        Ok(t)
    }

    /// Refuse with `Length` this table, which an insert built from one of
    /// `before` rows, when its columns gained different row counts.
    fn check_rows_added(&self, op: &str, before: usize) -> Result<()> {
        let columns = self.columns()?;
        let mut added = columns.iter().map(|c| c.count().saturating_sub(before));
        let Some(first) = added.next() else {
            return Ok(());
        };
        match added.find(|&n| n != first) {
            None => Ok(()),
            Some(other) => Err(Error::msg(
                ErrorCode::Length,
                format!("{op}: a column gains {other} rows where the first gains {first}"),
            )),
        }
    }

    /// Insert or update rows given column-wise, returning the new table;
    /// `self` is unchanged.
    ///
    /// The first `key_columns` columns are the match key: a row whose key
    /// the table holds replaces that row, and any other row is appended.
    /// `columns` is laid out as for [`insert_columns`](Self::insert_columns),
    /// and [`columns!`](crate::columns) builds it.
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::{Sym, Table, Vector};
    /// use rayforce::{columns, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [k x] (list ['a 'b] [1 2]))")?.try_into()?;
    ///     let ks = Value::<Vector<Sym>>::try_from([sym("a"), sym("z")])?;
    ///     let t = t.upsert_columns(1, columns![ks, [10_i64, 26]])?;
    ///     assert_eq!(t.column("k")?.expect("k").to_string(), "[a b z]");
    ///     assert_eq!(t.column("x")?.expect("x").to_string(), "[10 2 26]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Length`] when `columns` holds another count than the
    /// table has columns, before the core sees them; [`ErrorCode::Domain`]
    /// when `key_columns` is 0 or more than the table's column count,
    /// [`ErrorCode::Range`] when it exceeds `i64::MAX`, the core's count,
    /// and the core's error when it refuses the rows.
    ///
    /// [`ErrorCode::Oom`] when the core cannot allocate the query it builds.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn upsert_columns(&self, key_columns: usize, columns: impl AsRef<[Value]>) -> Result<Self> {
        let columns = columns.as_ref();
        self.check_width("upsert_columns", columns)?;
        self.upsert_data(key_columns, columns)
    }

    /// Insert or update `columns`, matched on the first `key_columns`,
    /// through the core's `upsert`.
    fn upsert_data(&self, key_columns: usize, columns: &[Value]) -> Result<Self> {
        let keys = Value::i64(count_i64(key_columns, "upsert_columns")?)?;
        let data = Value::list(columns)?;
        let mut args = [self.as_ptr(), keys.as_ptr(), data.as_ptr()];
        // SAFETY: on the runtime's thread (building `keys` asserted it). It is
        // `ray_upsert`, which borrows its `n` forms (the header); all are
        // live until the call returns.
        let r = unsafe { sys::ray_upsert(args.as_mut_ptr(), 3) };
        // SAFETY: `ray_upsert` answers an owned value (maybe lazy) or error, not
        // yet used, on this thread: what `owned_materialized` takes.
        unsafe { owned_materialized(r) }?.try_into()
    }

    /// The first `n` rows, as a new table, or every row when the table has
    /// fewer: `head(5)` of a 3-row table has 3 rows, and `head(2)` of an
    /// empty table has none, as [`Iterator::take`] stops at the end.
    /// [`take`](Self::take) is the one that cycles past the row count.
    ///
    /// ```
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// assert_eq!(t.head(2)?.column("x")?.expect("x").to_string(), "[1 2]");
    /// assert_eq!(t.head(5)?.column("x")?.expect("x").to_string(), "[1 2 3]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// A count is a `usize`, so a negative one does not compile:
    ///
    /// ```compile_fail
    /// # rayforce::Runtime::scope(|rt| {
    /// # let t: rayforce::Value<rayforce::types::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// t.head(-1)?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control:
    /// ```
    /// # rayforce::Runtime::scope(|rt| {
    /// # let t: rayforce::Value<rayforce::types::Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// let _ = t.head(1)?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Oom`] when the core cannot allocate the rows or the query
    /// it builds.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn head(&self, n: usize) -> Result<Self> {
        take_rows(self, self.rows_at_most(n))?.try_into()
    }

    /// The last `n` rows, as a new table, or every row when the table has
    /// fewer, as [`head`](Self::head) stops at the row count.
    ///
    /// ```
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
    /// assert_eq!(t.tail(2)?.column("x")?.expect("x").to_string(), "[2 3]");
    /// assert_eq!(t.tail(5)?.column("x")?.expect("x").to_string(), "[1 2 3]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Oom`] when the core cannot allocate the rows or the query
    /// it builds.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn tail(&self, n: usize) -> Result<Self> {
        take_rows(self, -self.rows_at_most(n))?.try_into()
    }

    /// `n`, or the row count when that is smaller, as the core's count.
    fn rows_at_most(&self, n: usize) -> i64 {
        // The row count came from the core's i64, so the smaller one fits.
        i64::try_from(n.min(self.nrows())).unwrap_or(i64::MAX)
    }

    /// `|n|` rows, by the core's `take`: a positive `n` takes from the
    /// first row, a negative `n` ends with the last. Unlike
    /// [`head`](Self::head) and [`tail`](Self::tail), it always answers `|n|`
    /// rows: past the row count the rows repeat, so `take(5)` of a 3-row
    /// table is rows 1, 2, 3, 1, 2 and `take(-5)` is rows 2, 3, 1, 2, 3.
    ///
    /// ```
    /// # use rayforce::types::{Table, Vector, I64};
    /// # use rayforce::{Runtime, Value};
    /// Runtime::scope(|rt| {
    ///     let t = rt.eval("(table [x] (list [1 2 3 4 5]))")?;
    ///     let t: Value<Table> = t.try_into()?;
    ///     let last: Value<Vector<I64>> = t.take(-2)?.column("x")?.expect("x").try_into()?;
    ///     assert_eq!(last.iter().map(I64::get).collect::<Vec<_>>(), [Some(4), Some(5)]);
    ///     let cycled = t.take(7)?.column("x")?.expect("x");
    ///     assert_eq!(cycled.to_string(), "[1 2 3 4 5 1 2]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Oom`] when the core cannot allocate `|n|` rows or the query
    /// it builds.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn take(&self, n: i64) -> Result<Self> {
        take_rows(self, n)?.try_into()
    }

    /// The rows of `self` and `other` whose key columns `on` match, each
    /// with the columns of both; rows without a match on the other side are
    /// dropped.
    ///
    /// ```
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [k x] (list ['a 'b 'c] [1 2 3]))")?.try_into()?;
    /// let u: Value<Table> = rt.eval("(table [k y] (list ['a 'b 'z] [10 20 99]))")?.try_into()?;
    /// let j = t.inner_join(&u, &["k"])?;
    /// assert_eq!(j.column_names()?, ["k", "x", "y"]);
    /// assert_eq!(j.column("y")?.expect("y").to_string(), "[10 20]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Domain`] when a key column is missing from either table,
    /// and the core's error when it refuses the join.
    ///
    /// [`ErrorCode::Oom`] when the core cannot allocate the query it builds.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn inner_join<S: AsRef<str>>(&self, other: &Self, on: &[S]) -> Result<Self> {
        self.join(Operation::InnerJoin, other, on)
    }

    /// Every row of `self`, with the columns of the `other` row whose key
    /// columns `on` match, and nulls where none does.
    ///
    /// ```
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let t: Value<Table> = rt.eval("(table [k x] (list ['a 'c] [1 3]))")?.try_into()?;
    /// let u: Value<Table> = rt.eval("(table [k y] (list ['a 'b] [10 20]))")?.try_into()?;
    /// let j = t.left_join(&u, &["k"])?;
    /// assert_eq!(j.column("y")?.expect("y").to_string(), "[10 0Nl]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Domain`] when a key column is missing from either table,
    /// and the core's error when it refuses the join.
    ///
    /// [`ErrorCode::Oom`] when the core cannot allocate the query it builds.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn left_join<S: AsRef<str>>(&self, other: &Self, on: &[S]) -> Result<Self> {
        self.join(Operation::LeftJoin, other, on)
    }

    /// Every row of `self`, with the columns of the latest `other` row at or
    /// before it in time.
    ///
    /// The last of `on` is the time column; the others must match exactly.
    /// A row with no such `other` row gets nulls.
    ///
    /// ```
    /// # use rayforce::types::Table;
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let quotes: Value<Table> =
    ///     rt.eval("(table [k ts px] (list ['a 'a 'b] [1 3 2] [100 300 200]))")?.try_into()?;
    /// let trades: Value<Table> = rt.eval("(table [k ts] (list ['a 'a 'b] [2 3 1]))")?.try_into()?;
    /// let j = trades.asof_join(&quotes, &["k", "ts"])?;
    /// assert_eq!(j.column("px")?.expect("px").to_string(), "[100 300 0Nl]");
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The core's error when a key column is missing or cannot be matched:
    /// [`ErrorCode::Schema`] for a missing time column, and
    /// [`ErrorCode::Nyi`] for a missing other key.
    ///
    /// [`ErrorCode::Oom`] when the core cannot allocate the query it builds.
    #[must_use = "returns a new table; the original is unchanged"]
    pub fn asof_join<S: AsRef<str>>(&self, other: &Self, on: &[S]) -> Result<Self> {
        self.join(Operation::AsofJoin, other, on)
    }

    fn join<S: AsRef<str>>(&self, op: Operation, other: &Self, on: &[S]) -> Result<Self> {
        let on_vec = Value::<Vector<Sym>>::names(on)?;
        let ast = Value::list(&[
            Value::name_ref(op.as_str())?,
            on_vec.into_any(),
            self.clone().into_any(),
            other.clone().into_any(),
        ])?;
        eval_value(&ast)?.try_into()
    }
}

/// Evaluate `(take value n)` and return the result value.
fn take_rows<K: Kind>(table: &Value<K>, n: i64) -> Result<Value> {
    let ast = Value::list(&[Value::name_ref("take")?, table.into(), Value::i64(n)?])?;
    eval_value(&ast)
}

/// A count the caller gave `op`, as the core's `i64`.
fn count_i64(n: usize, op: &str) -> Result<i64> {
    i64::try_from(n)
        .map_err(|_| Error::msg(ErrorCode::Range, format!("{op}: count {n} overflows i64")))
}
