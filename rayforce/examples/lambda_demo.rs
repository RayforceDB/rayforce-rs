//! Демо: как работают лямбды (`Value<Lambda>`) в rayforce-rs.
//! Запуск: `cargo run -p rayforce --example lambda_demo`
#![allow(
    clippy::unwrap_used,
    reason = "an example stops at its first failure, and unwrap is how it says so"
)]

use rayforce::expr::sum;
use rayforce::{col, sym, Lambda, Runtime, Sym, Value, Vector, I64};

fn main() {
    // Нужен живой рантайм (один на процесс).
    Runtime::scope(|rt| {
        // 1. Лямбда получается только вычислением исходника Rayfall.
        let square: Value<Lambda> = rt.eval("(fn [x] (* x x))")?.try_into()?;
        println!("лямбда:        {square}");

        // 2. Прямой вызов на скаляре — режим `call` (немедленное вычисление).
        let r = square.call((5i64,)).unwrap();
        println!("square(5)    = {}", i64::try_from(&r).unwrap());

        // 3. Прямой вызов на векторе (лямбда применяется поэлементно).
        let r: Value<Vector<I64>> = square.call(([2i64, 3, 4],)).unwrap().try_into().unwrap();
        println!("square([2 3 4]) = {:?}", r.as_slice());

        // 4. Несколько аргументов.
        let add: Value<Lambda> = rt.eval("(fn [x y] (+ x y))")?.try_into()?;
        let r = add.call((10i64, 32i64)).unwrap();
        println!("add(10, 32)  = {}", i64::try_from(&r).unwrap());

        // 5. Применение внутри запроса — режим `apply`.
        //    Лямбда биндится в глобальный env под уникальным именем, чтобы
        //    DAG-компилятор запроса мог её раскрыть по имени; имя снимается,
        //    когда уходит последний хэндл.
        let table = Value::table(
            &["id", "value"],
            &[
                Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?.into_any(),
                Value::try_from([2i64, 3, 4])?,
            ],
        )
        .unwrap();

        let out = table
            .select()
            .col("id")
            .agg("squared", square.apply([col("value")]).unwrap())
            .execute()
            .unwrap();
        println!("\nselect id, squared = square(value):\n{out}");

        // 6. apply можно оборачивать в агрегаты — как обычное выражение.
        let out = table
            .select()
            .agg("sum_sq", sum(square.apply([col("value")]).unwrap()))
            .execute()
            .unwrap();
        println!(
            "\nsum of squares = {}",
            out.column("sum_sq")
                .unwrap()
                .unwrap()
                .downcast_ref::<Vector<I64>>()
                .unwrap()[0]
                .get()
                .unwrap()
        );
        Ok(())
    })
    .unwrap();
}
