//! End-to-end check of the `rayforce-q` Q IPC client against a *real* `q`
//! server (not the mock in `q.rs`). Gated on `RAYFORCE_Q_ADDR=host:port`
//! so it's a no-op when no Q endpoint is available (CI, no `q` binary).
//!
//! Start a server first, e.g.:
//!   QHOME=~/lynx/q/m64 ~/lynx/q/m64/m64/q fixsrv.q -q
//! then:
//!   `RAYFORCE_Q_ADDR=127.0.0.1:5010` cargo test -p rayforce --test `q_real` -- --nocapture

use rayforce::{q, ConnectOptions, Runtime, Sym, Table, Value, Vector, I64};

fn addr() -> Option<(String, u16)> {
    let a = std::env::var("RAYFORCE_Q_ADDR").ok()?;
    let (h, p) = a.rsplit_once(':')?;
    Some((h.to_string(), p.parse().ok()?))
}

#[test]
fn real_q_roundtrips_atoms_vectors_and_tables() {
    let Some((host, port)) = addr() else {
        eprintln!("RAYFORCE_Q_ADDR unset — skipping real-q e2e");
        return;
    };
    Runtime::scope(|rt| {
        let conn = q::Connection::connect(rt, &host, port, &ConnectOptions::default()).unwrap();

        // scalar
        let v = conn.execute("ping 41").unwrap();
        assert_eq!(v.to_string(), "42");

        // vector
        let v: Value<Vector<I64>> = conn
            .execute("exec seq from fixmsgs")
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(
            v.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3), Some(4), Some(5)]
        );

        // full table
        let t: Value<Table> = conn
            .execute("select from fixmsgs")
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(t.shape(), (5, 4));
        let seq: Value<Vector<I64>> = t.column("seq").unwrap().unwrap().try_into().unwrap();
        assert_eq!(
            seq.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3), Some(4), Some(5)]
        );
        let sym: Value<Vector<Sym>> = t.column("sym").unwrap().unwrap().try_into().unwrap();
        assert_eq!(sym.get(0).flatten().unwrap(), "AAPL");
        assert_eq!(sym.get(4).flatten().unwrap(), "TSLA");

        // RevoLT-style pull-by-sequence: only rows past a cursor
        let t: Value<Table> = conn
            .execute("select from fixmsgs where seq > 3")
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(t.shape(), (2, 4));
        let seq: Value<Vector<I64>> = t.column("seq").unwrap().unwrap().try_into().unwrap();
        assert_eq!(
            seq.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(4), Some(5)]
        );

        // server-side error surfaces as Err
        assert!(conn.execute("1+`a").is_err());
        Ok(())
    })
    .unwrap();
}
