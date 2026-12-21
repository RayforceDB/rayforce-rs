//! Criterion benchmarks for the performance-critical paths.
//!
//! Run with `cargo bench -p rayforce`. Highlights the design's headline wins:
//! single-`memcpy` column construction, chunked `collect` and `extend` (vs. a
//! push per element), zero-copy `&[I64]` reads (vs. boxing each element),
//! engine-side aggregation, group-by, and serialization; with the `serde`
//! feature, `cargo bench -p rayforce --features serde`, a wide table's rows
//! read into structs.
//!
//! The core is single-threaded with one live runtime per process; Criterion
//! runs benchmark routines synchronously on one thread, so a single
//! `Runtime::scope` brackets the whole run on that thread.
#![allow(
    clippy::unwrap_used,
    reason = "a benchmark stops at its first failure, and unwrap is how it says so"
)]

use criterion::{Criterion, Throughput};
use rayforce::expr::{col, sum};
use rayforce::text::sym;
use rayforce::types::{Sym, Vector, WithCapacity, I64};
use rayforce::{Runtime, Value};
use std::hint::black_box;

const N: usize = 100_000;

fn i64_data() -> Vec<I64> {
    (0i64..)
        .take(N)
        .map(|x| I64::try_from(x).unwrap())
        .collect()
}

fn bench_vector(c: &mut Criterion) {
    let data = i64_data();

    let mut g = c.benchmark_group("vector");
    g.throughput(Throughput::Elements(N as u64));

    // Build a column from a slice — one memcpy under the hood.
    g.bench_function("construct_memcpy", |b| {
        b.iter(|| {
            let v = Value::<Vector<I64>>::from(black_box(data.as_slice()));
            black_box(v.len());
        });
    });

    let v = Value::<Vector<I64>>::from(&data);

    // Zero-copy read: lend the storage as &[I64] and reduce it.
    g.bench_function("read_zero_copy_slice", |b| {
        b.iter(|| black_box(v.with_slice(|s| s.iter().filter_map(|x| x.get()).sum::<i64>())));
    });
    g.finish();
}

fn bench_extend(c: &mut Criterion) {
    let data = i64_data();

    let mut g = c.benchmark_group("extend");
    g.throughput(Throughput::Elements(N as u64));

    // From an iterator: one allocation from the size hint, then a stack
    // chunk of 256 cells per append.
    g.bench_function("collect", |b| {
        b.iter(|| {
            let v: Value<Vector<I64>> = black_box(&data).iter().copied().collect();
            black_box(v.len());
        });
    });

    // Onto an empty vector, with room made once from the size hint.
    g.bench_function("extend", |b| {
        b.iter(|| {
            let mut v: Value<Vector<I64>> = Value::with_capacity(0);
            v.extend(black_box(&data).iter().copied());
            black_box(v.len());
        });
    });

    // The baseline: one push, and one call into the core, per element.
    g.bench_function("push_each", |b| {
        b.iter(|| {
            let mut v: Value<Vector<I64>> = Value::with_capacity(0);
            for &x in black_box(&data) {
                v.push(x).unwrap();
            }
            black_box(v.len());
        });
    });
    g.finish();
}

fn bench_aggregation(c: &mut Criterion, rt: &Runtime) {
    // An engine value reaches an expression as a global, named with `col`.
    rt.set_global("bench_v", Value::<Vector<I64>>::from(i64_data()))
        .unwrap();
    let total = sum(col("bench_v"));

    let mut g = c.benchmark_group("aggregation");
    g.throughput(Throughput::Elements(N as u64));
    g.bench_function("engine_sum", |b| {
        b.iter(|| {
            let r = black_box(&total).execute(rt).unwrap();
            black_box(i64::try_from(&r).unwrap())
        });
    });
    g.finish();
}

fn bench_query(c: &mut Criterion) {
    // 100k rows over 10 symbol groups.
    let groups = ["g0", "g1", "g2", "g3", "g4", "g5", "g6", "g7", "g8", "g9"];
    let syms: Vec<_> = (0..N).map(|i| sym(groups[i % groups.len()])).collect();
    let sym = Value::<Vector<Sym>>::try_from(syms).unwrap().into_any();
    let price = Value::try_from((0u32..).take(N).map(f64::from).collect::<Vec<_>>()).unwrap();
    let size = Value::from(i64_data());
    let t = Value::table(["sym", "price", "size"], [sym, price, size]).unwrap();

    let mut g = c.benchmark_group("query");
    g.throughput(Throughput::Elements(N as u64));

    // total size by symbol
    g.bench_function("group_by_sum", |b| {
        b.iter(|| {
            let r = t
                .select()
                .agg("total", sum(col("size")))
                .by("sym")
                .execute()
                .unwrap();
            black_box(r.nrows())
        });
    });

    // filter + aggregate
    g.bench_function("filter_then_count", |b| {
        b.iter(|| {
            let r = t
                .select()
                .agg("n", col("size").count())
                .filter(col("price").gt(50_000.0))
                .execute()
                .unwrap();
            black_box(r.nrows())
        });
    });
    g.finish();
}

fn bench_serde(c: &mut Criterion, rt: &Runtime) {
    let v = Value::<Vector<I64>>::from(i64_data());
    let bytes = v.serialize().unwrap();

    let mut g = c.benchmark_group("serde");
    g.throughput(Throughput::Bytes(bytes.len() as u64));
    g.bench_function("serialize", |b| {
        b.iter(|| black_box(v.serialize().unwrap().len()));
    });
    g.bench_function("deserialize", |b| {
        b.iter(|| {
            let d = Value::deserialize(rt, black_box(&bytes)).unwrap();
            black_box(d.downcast_ref::<Vector<I64>>().unwrap().len())
        });
    });
    g.finish();
}

/// A row of a 90-column table that names 5 of its columns: every row walks
/// all 90 names, the 85 it lacks included.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[expect(dead_code, reason = "a field's read is the cost measured")]
struct FiveOf90 {
    c00: i64,
    c22: i64,
    c45: i64,
    c67: i64,
    c89: i64,
}

#[cfg(feature = "serde")]
fn bench_from_table(c: &mut Criterion, rt: &Runtime) {
    const ROWS: usize = 10_000;
    let names: Vec<String> = (0..90).map(|i| format!("c{i:02}")).collect();
    let column = rt.eval(&format!("(til {ROWS})")).unwrap();
    let t = Value::table_from(&names, vec![column; names.len()]).unwrap();

    let mut g = c.benchmark_group("from_table");
    g.throughput(Throughput::Elements(ROWS as u64));
    g.bench_function("90_columns_5_fields", |b| {
        b.iter(|| black_box(rayforce::serde::from_table::<FiveOf90>(&t).unwrap().len()));
    });
    g.finish();
}

// Hand-rolled `criterion_main!`: every benchmark has to run inside one scope,
// since the runtime is torn down when it ends.
fn main() {
    Runtime::scope(|rt| {
        let mut c = Criterion::default().configure_from_args();
        bench_vector(&mut c);
        bench_extend(&mut c);
        bench_aggregation(&mut c, rt);
        bench_query(&mut c);
        bench_serde(&mut c, rt);
        #[cfg(feature = "serde")]
        bench_from_table(&mut c, rt);
        c.final_summary();
        Ok(())
    })
    .unwrap();
}
