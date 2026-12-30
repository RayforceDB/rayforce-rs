# Changelog

All notable changes to `rayforce` are documented here. This project adheres to
[Semantic Versioning](https://semver.org).

## Unreleased

### Added

- **A native server has a password and a read-only setting of its own (#89).**
  `ipc::Wire::serve` and `q::Wire::serve` on one runtime may ask for different
  ones, such as a q feed that writes and native clients that only read. The
  second of the two was refused with `Nyi`, because the core kept one of each
  per runtime (RayforceDB/rayforce#2601). Two q servers still share them, and
  one that asks for another is still refused, now naming
  RayforceDB/rayforce-q#80. A connection made out of the runtime that sets
  no `read_only`, and a port Rayfall opens with `.sys.listen`, take the
  runtime's setting, the port its password too (RayforceDB/rayforce#3483): the
  first q server's, or the last native server's while there is no q server.
  Beside a read-only native server and a writable q server they are writable,
  and a server served later can open such a port up, so open it after the last
  server. `ipc::Wire::serve` has the table.
- **`ipc::ConnectOptions::keepalive` sets how a native connection notices a
  peer that vanished (#89).** It takes the `Keepalive` the q wire's options
  take, `Auto`, `Off` or `Budget(duration)`, now also at `ipc::Keepalive`. A
  native connection could only keep the core's default, a silent peer dead
  after about 60 s, because the core's public API had no setting for its own
  client (RayforceDB/rayforce#2602).
- **`rayforce-sys` has `RAY_IPC_OPEN_OPTS_DEFAULT` (#89).** It is the options
  `ray_ipc_connect_with` starts from, read off the core's header.

### Changed

- **Breaking: the vendored core is v3.7.0 (`47cba34`), from v3.6.0
  (`518d7d1`) (#89).** `CORE_VERSION` is `3.7.0` and `.sys.build` reports it.
  rayforce-q stays at 2.7.1. The list below is a selection: more queries with
  a helper, an `eval`, an `if` or an `enlist` answer differently. The core's
  [3.7.0 notes](https://github.com/RayforceDB/rayforce/blob/v3.7.0/releases/3.7.0.md)
  say what to check before upgrading, and its
  [list of changes](https://github.com/RayforceDB/rayforce/blob/v3.7.0/releases/CHANGELOG-3.7.0.md)
  has each breaking one.
  Still compiles, and does something else:
  - A `select` or `update` output never reads an output written after it. A
    name such an output shares with a column or global now reads that column
    or global, where some queries read the later output
    (RayforceDB/rayforce#2806). A dotted name in an aggregate without `by:`
    reads an earlier output, where it read a global of that name
    (RayforceDB/rayforce#2808).
  - A null cast to a bool is `false`: `(as 'bool 0Ni)` answered `true`
    (RayforceDB/rayforce#3040).
  - A grouped `update` whose expression mixes vectors of different lengths
    fails with `Length`, where it could store a list per row
    (RayforceDB/rayforce#3039), and one that sets a name twice with `Domain`,
    where it could make two columns of that name (RayforceDB/rayforce#3012).
  - `window` refuses, with `Domain`, an output named like an input column or
    another output (RayforceDB/rayforce#3049).
  - `.parquet.splayed` writes one symbol file per symbol column,
    `.<column>.sym`, where all shared one. `{symfile: 'shared}` asks for the
    one file (RayforceDB/rayforce#3008). An append to a table with a file per
    column leaves out the symbol-file path, `(.db.splayed.append dir t)`:
    with one, `(.db.splayed.append dir t "dir/.sym")`, it fails with `Domain`,
    where v3.6.0 took it.
  - A GUID column saved with `{compress: true}` may use an encoding that
    v3.6.0 refuses with `version`, so upgrade every reader of a shared
    database before a writer, or save with `{compress: false}`
    (RayforceDB/rayforce#3015).
  - `Csv::save` writes a whole number of an `F64` column as `150.0`, where it
    wrote `150`. A load that detects the types now reads the column back as
    `F64`, where it read `I64`, and one whose `column_types` says `I64` reads
    those cells as null, with no error. Name such a column `F64`
    (RayforceDB/rayforce#3104).
  - In a `select` without `by:`, an aggregate of an aggregate counts its one
    value once per row beside a literal or a column too, as it did alone, also
    with arithmetic around the inner one: over `[1 2 3 4]`, beside `k: 7`,
    `(sum (sum v))` is 40, where it was 10, `(prod (sum v))` 10000, where it
    was 10, and `(sum (div (sum v) 3))` 12, where it was 3
    (RayforceDB/rayforce#3250, RayforceDB/rayforce#3349,
    RayforceDB/rayforce#3351, RayforceDB/rayforce#3403). Drop the outer
    aggregate for the one value. Through a helper that aggregates it counts
    once: with `g` as `(fn [x] (sum x))`, `(sum (g v))` alone is 10, where it
    was 40. An `update` still answers 40 (RayforceDB/rayforce#3339,
    RayforceDB/rayforce#3388).
  - In a `select` without `by:`, a helper with an effect under an aggregate
    runs once, not once per row, also with arithmetic around it: with `E`
    counting its calls and adding 1, `(sum (+ 0 (E (sum v))))` is 44 after one
    call, where it was 14 after four (RayforceDB/rayforce#3371,
    RayforceDB/rayforce#3375, RayforceDB/rayforce#3364). For a call per row
    write `(map E v)`. An `if` whose test is one value gives the arm taken as
    it is (RayforceDB/rayforce#3189, RayforceDB/rayforce#3233).
  - In a `select` without `by:`, an aggregate of a helper that gives a
    constant is one row beside a literal, where it was one per row: with `P`
    as `(fn [] 'abc)`, `(count (P))` beside `k: 7` is `[4]`, where it was
    `[1 1 1 1]` (RayforceDB/rayforce#3370, RayforceDB/rayforce#3393). An
    aggregate of an `eval` whose code calls an aggregate runs that code once,
    where it ran per row: `(prod (eval (quote (sum v))))` over `[1 2 3 4]` is
    10, where it was 24 (RayforceDB/rayforce#3298).
  - A helper that starts with a `let` runs over the column at once, where it
    ran once per cell. With `F` as
    `(fn [x] (let y (+ x 1)) (+ y [10 20 30 40]))` over the four rows, `(F v)`
    is `[12 23 34 45]`, where each row held a list of four, and a vector of
    another length fails with `Length`. `(map F v)` still runs it per cell.
    Where its `if` has an `I64` and an `F64` arm, the column can come back as
    the other type; wrap the call in `(as 'F64 ..)` if you read it as `F64`
    (RayforceDB/rayforce#3384, RayforceDB/rayforce#3436).
  - Under `by:` with `where:`, an output that is a `scan`, `scan-left` or
    `scan-right` of a column runs over the whole table before the filter, as
    `sums` does, where it ran over the rows kept: with `g` `[1 1 2 2]` and `v`
    `[9 2 3 4]`, `(scan + v)` where `(< v 9)` gives `[11]` and `[14 18]`,
    where it gave `[2]` and `[5 9]`. Filter in `from:` to scan the rows kept
    (RayforceDB/rayforce#3425). Without `by:` such an output answers, over the
    whole table too, where it failed with `Type` (RayforceDB/rayforce#3423).
  - An integer `scan` that wraps onto the null value stays null
    (RayforceDB/rayforce#3237).
  - A column whose own name has a dot, `my.X`, comes before the member `X` of
    a global dict `my`, which an expression in a `select` or `update`, its
    `where:` and `by:` included, read instead (RayforceDB/rayforce#3139).
  - `avg` and `med` of the `first`, `last`, `min` or `max` of a date, time or
    timestamp column are an `F64` beside a literal output too, where `avg`
    gave the date and `med` failed (RayforceDB/rayforce#3273). `sum` of the
    `first`, `last`, `min` or `max` of a date or timestamp column fails with
    `Type` there, as it did alone, where it gave the date. Drop the `sum`
    (RayforceDB/rayforce#3331).
  - A query compares two constant `I64`s or timestamps exactly, where large
    neighbours compared equal: `(== 9007199254740993 9007199254740992)` kept
    every row (RayforceDB/rayforce#3279, RayforceDB/rayforce#3263).
  - `prod` over a group whose values are all null is null in every grouped
    `select`, where one with a string, list or several keys beside an output
    such as `(reverse v)` answered 1. A `select` without `by:` and a grouped
    `update` still answer 1 (RayforceDB/rayforce#3217).
  - `window` takes a quoted key, `part: 'k` or `asc: 'o`, where it ignored it
    (RayforceDB/rayforce#3235), and a trailing `sum` or `avg` counts only the
    rows in its frame, where a large value that had left it could still
    distort the result (RayforceDB/rayforce#3284). It refuses `sum` and `avg`
    of a string, GUID or list column with `Type`, where `sum` of a string
    column answered 0 (RayforceDB/rayforce#3285).
  - `.emb.cos-dist` and `.emb.l2-dist` are null when a coordinate is null
    (RayforceDB/rayforce#3360), and `.emb.ann` puts such a row last with a
    null distance, where it gave cosine distance 1.0
    (RayforceDB/rayforce#3353). An `F32` vector against another type is
    measured in `F64` (RayforceDB/rayforce#3343). `norm` of `[3e200 4e200]` is
    5e200, where it was null, and of `[3e-200 4e-200]` 5e-200, where it was 0
    (RayforceDB/rayforce#3344).
  - `count`, `take`, `reverse` and `at` by position of a `.parquet.scan` read
    the file's rows, where they read the descriptor: `(count scan)` is the row
    count, where it was 1, and `(at scan 0)` the first row, where it was null.
    `first`, `filter` and `distinct` answer too, where they failed. All but
    `count` read the whole file (RayforceDB/rayforce#3129).
  - A table's open no longer reliably notices a symbol index that belongs to
    another copy of its symbol file. Copy, back up and restore a database
    root as a whole, never a `.sym` alone (RayforceDB/rayforce#3127). Nor does
    it check a compressed column's chunk directory: damage there fails with
    `Corrupt` when the column is read, not at the load, or is not noticed.
- **Breaking: a builtin sent by value is the builtin at the other end, and a
  handler bound only under a builtin's name cannot be sent (#89).** A function
  goes on the wire, and through `Value::serialize`, by name. A builtin's name
  now always means the core's own builtin, where the receiver ran whatever it
  had bound under that name. A handler bound as `upper` and under no other
  name fails to serialize with `Domain`, and `frame_len` with it, where it
  went out as `upper` and arrived as the receiver's `upper`
  (RayforceDB/rayforce#3062). Bind the handler under a name of its own on both
  sides, or send the name as a symbol, which the receiver looks up among its
  own bindings. `converge`, `require` and `hconcat` are builtins since this
  core, so a handler bound only under one of those names cannot be sent any
  more.
  Still compiles, and does something else: a receiver that bound its own
  function under a builtin's name now runs the core's builtin for one sent by
  value, and sending such a handler fails. A peer on v3.6.0 still sends and
  resolves a function the old way, so upgrade both.
- **A `by` name given twice is refused with another message (#89).**
  `Select::execute` still fails with `Domain`, now with
  ``select: duplicate by: key `s` ``, where it read `by-dict has duplicate
  key` (RayforceDB/rayforce#3012).
- **Breaking, in `rayforce-sys`: `ray_ser`, `ray_ipc_handle_serial` and
  `ray_ipc_close_serial` are at the crate root, from `unstable` (#89).** The
  core's public header declares them now (RayforceDB/rayforce#2628).
  `unstable::ray_cow` is gone: `ray_vec_set` and `ray_str_vec_set` copy a
  shared vector themselves, and write a null. `unstable::ray_serde_fail_code`
  is gone for `ray_serde_fail_error`, which answers the failure as an owned
  error, its message included.
- **Breaking, in `rayforce-sys`: a raw `ray_poll_auth_set` or
  `ray_poll_set_restricted` no longer reaches a native server already served
  (#89).** Still compiles, and does something else: the server keeps the
  password and read-only setting it was served with, with no error, so one
  served without a password stays open. Set `password` and `read_only` in
  `ipc::ServeOptions`. To change them on a running server, for the clients
  it accepts from then on, call `ray_poll_listener_auth_set` with the
  listener's `id` from `(.sys.listeners)`.
- **A server that cannot listen keeps the OS error (#89).** The error of
  `ipc::Wire::serve` and of `q::Wire::serve` for a port in use is still `Io`,
  and `get_ref` now reaches a `std::io::Error` of the kind `AddrInUse`, where
  the native one gave the reason as text alone and the q one gave none.
- **`extend` of a fixed-width vector makes room once (#89).** It reserves the
  lower bound of the iterator's size hint before it appends, as `Vec` does,
  where the vector grew by doubling and copied what it held each time.

### Fixed

- **A close hook's sync send no longer waits on a silent peer when this side
  closes the connection (#89).** `(.ipc.send h ..)` with no time limit in
  `.ipc.on.close` fails at once with `io`, where the end of the runtime's
  scope, or `(.ipc.close h)`, waited for an answer for as long as the peer
  kept quiet (RayforceDB/rayforce#3035). A send with a time limit still waits
  up to it.
- **The core's query log keeps the code of an error an async request ended in
  (#89).** With `(.sys.querylog.enable 1)`, the `status` of an async request
  whose `.ipc.on.async` hook failed is the error's code, where it read `ok`
  (RayforceDB/rayforce#2823). An `ipc::Server` runs its requests through such
  a hook, so this covers every async request it serves.

## 2.0.0-beta.2 - 2026-12-17

### Added

- **Breaking: `ipc::Wire::serve` and `q::Wire::serve` listen on IPv6 (#89).**
  An address such as `[::1]:5000` is served, IPv6 alone, `[::]` too, where
  both wires refused it with `Nyi` (RayforceDB/rayforce#2600); `local_addr`
  reports it. On the native wire, port 0 is the core's own pick, where the
  crate picked a port on a socket of its own, handed it to the core and
  retried when another socket took it in between. The q wire still refuses
  port 0 with `Nyi` (RayforceDB/rayforce-q#80). An IPv6 address with a
  scope, such as `[fe80::1%1]`, is still refused with `Nyi`, as the core's
  listener does not take one.
  Still compiles, and does something else: a host name is served on the
  first of its addresses that binds, so `serve("localhost:5000", ..)` may
  bind `::1` alone, where `::1` was refused and `127.0.0.1` served, and a
  client that dials `127.0.0.1` is then refused. Serve `127.0.0.1:5000` to
  keep IPv4 clients.
- **`ipc::Server::close` stops a native server listening (#89).** The port is
  free again once it returns, where the socket stayed open until the runtime
  ended, dropped server or not. A client already accepted is still served,
  under the guard, until the runtime ends, so the runtime cannot
  `ipc::Wire::serve` again before then. It calls the core's new
  `ray_poll_listener_close`. A `q::Listener` has no `close` yet. That waits
  for rayforce-q to mark its listener, so a close goes through the same call.

### Changed

- **Breaking: the vendored core is v3.6.0 (`518d7d1`), from v3.5.0
  (`61a56d8`) (#89).** `CORE_VERSION` is `3.6.0` and `.sys.build` reports it.
  The core's own notes list what changed in Rayfall; most of its breaking
  changes make a query answer as the direct call does. Four reach code that
  did not change: a table or dict that names a column or key twice, or names
  one empty, is refused with `Domain` wherever the core builds one (`table`,
  `dict`, `xcol`, a CSV read, a decode); an `insert` whose columns add
  different row counts fails with `Length` and leaves the table as it was; an
  append of a type's null value is a null from the start, where the core's
  `nil?`, `sum` and printing read it as a value until another cell was nulled;
  and `date` and `time` read the clock only for the atom `0` and are a `Type`
  error for anything but it or a temporal value, `(date 'local)` included.
  rayforce-q stays at 2.7.1.
  Still compiles, and does something else: all but the null append now fail,
  with `Domain`, `Length` or `Type`. Give every column or key a non-empty
  name of its own, insert the same number of rows into every column, and pass
  `date` and `time` `0` or a temporal value.
- **Breaking: a bound handler shows the name it was bound under (#89).** The
  value of a handler bound as `upper` displays as `<upper>`, where it
  displayed as `<.upper>`, and a call with the wrong number of arguments
  fails with `upper: takes 1 argument, got 2`, where it named `.upper`. The
  binder put the `.` there so that `pmap` would not run the handler on its
  workers; the core now runs there only the builtins it registered itself
  (RayforceDB/rayforce#2577). `pmap` still calls a handler as `map` does.
  Still compiles: code that matched `<.upper>` or a `.upper:` message
  reads `<upper>` and `upper:`.
- **The `Select` builder leaves a column name used twice to the core (#89).**
  `Select::execute` still fails with `Domain`, now with the core's message:
  ``select: duplicate column name `x` ``, or `by-dict has duplicate key` for
  a `by` name given twice, where it read `the column name "x" is used twice`
  (RayforceDB/rayforce#2607). `Update::execute` keeps the crate's refusal
  and message for a `set` name given twice: the core's `update` refuses it
  only for a column the table lacks, and for one the table holds keeps the
  first expression. A clause word as a column name is still refused by both
  builders.
- **`Table::insert_row` and `insert_columns` leave uneven columns to the core
  (#89).** Values that add different row counts still fail with `Length`, the
  table unchanged, now with the core's message, where the crate's read
  `a column gains 1 rows where the first gains 2`
  (RayforceDB/rayforce#2606).
- **No copy of a password outlives its use (#89).** The core now clears its
  own copies, as the crate already cleared its: a client's login buffer once
  the handshake is over, a server's copy of each login once it is checked, and
  the password `ServeOptions::password` set when the loop closes
  (RayforceDB/rayforce#2589).
- **`q::Keepalive::Budget` takes a budget of 65,536 s or more (#89).**
  `connect` refused one with `Range`, because Linux refused the first probe's
  wait, half the budget, and the core ignored that, leaving the system's
  two-hour default. The core now caps each wait at 32,767 s on every platform
  (RayforceDB/rayforce#2587), so a silent peer is found dead before such a
  budget runs out. A budget past `i32::MAX` milliseconds is still `Range`.
- **Breaking: an empty or over-long `Splayed` or `Parted` path is `Domain`,
  where it was `Range` (#89).** The core now checks every path a save builds
  before it writes one, and names the longest that fits the table:
  `.db.splayed.set path is empty or too long, got 1012 bytes (at most 1011
  for this table)` (RayforceDB/rayforce#2588). The crate's own check, now
  gone, counted a path as given; the core counts it as the kernel walks it,
  with symlinks expanded, so a save under macOS's `/var` that passed the
  crate's check and then failed with `Io` part way is now refused before it
  starts. A `Parted` root with no room for the `/.sym` the core adds to it
  is the core's `Io`, where the crate refused it with `Range`. Still
  compiles: code that matches `ErrorCode::Range` for a path needs `Domain`,
  or `Io` for such a `Parted` root.
- **Breaking: on macOS, serving on a port held on an overlapping address
  fails with `Io`, as on Linux (#89).** `ipc::Wire::serve` and
  `q::Wire::serve` on `127.0.0.1:5000` while another socket listens on
  `0.0.0.0:5000`, or the other way round, are refused, where macOS let both
  sockets listen and split the clients between them
  (RayforceDB/rayforce#2612). Still compiles: a serve on macOS that shared
  such a port fails with `Io`; serve another port.
- **Breaking: a handler called in a `select` gets the column whole (#89).**
  Still compiles, and does something else. A handler bound with `bind_unary`
  or `bind_vary` and named in a query, `(select {u: (f s) from: t})`, was
  called once per row with that row's cell; it is now called once with the
  column, or with the rows `where:` keeps, and under `by:` once per group
  with the group's rows, as `update` and a direct call already called it
  (RayforceDB/rayforce#2586). A handler bound under a builtin's name, such as
  `upper`, now runs in a query too, where the core could run its own builtin
  instead (RayforceDB/rayforce#2585), and so does the `Select` builder's
  `col("v").sum()` for one bound as `sum`. Such a handler is no aggregate:
  without `by:`, an atom it answers is repeated on every row.
- **Breaking: `rayforce-sys`'s `ray_ipc_tx_info` binding is gone (#89).**
  `rayforce_sys::unstable::ray_ipc_tx_info` and its `ray_ipc_tx_info_t` are
  no longer generated. Nothing else called it: the safe crate read a
  connection's opened time from it as its identity, and now reads the
  serial (`ray_ipc_handle_serial`). Code that needs a connection's queue
  facts declares the core's function itself.

### Fixed

- **A failed `serve` closes the listener it opened (#89).** When the core or
  rayforce-q answered a listener that the crate then could not read back,
  `ipc::Wire::serve` and `q::Wire::serve` returned `Other` ("the listener on
  ... did not resolve") and left the port open. It accepted clients until
  the runtime ended. If this serve was the runtime's first, no password or
  read-only setting applied; otherwise the earlier serve's did. On the
  native wire no guard ran. The listener is now closed before the error.
  `rayforce-sys` binds `ray_poll_deregister` in `unstable` for it.
- **A closed `ipc::Connection` is told from any later connection in its slot,
  on any clock (#89).** The client knew its connection by the time it was
  opened and a closed latch, which left two gaps on a coarse wall clock: the
  event loop closed the connection and nothing asked the client before the
  next connection took the slot, or a frame the server pushed during an
  exchange closed it and opened another there. A stale client then reached the
  new connection, and dropping it closed that one. It now keeps the
  connection's serial, from a count the core never repeats
  (`ray_ipc_handle_serial`, core v3.6.0), and closes through
  `ray_ipc_close_serial`, which leaves a later connection open. The serial
  is the identity RayforceDB/rayforce#2380 asked for; the core documents and
  tests it as such. `rayforce-sys` binds both in `unstable`.
- **A closed `q::Subscription` is told from a client the runtime's own
  `q::Listener` accepted into its slot (#89).** The subscription knew its
  connection by its slot, the address of its state and a count the crate
  kept for each attach. An accepted client takes no count, and its state
  often lands at the freed address, so a stale subscription read that
  client as its own: `is_alive` answered true, a send reached the client,
  and dropping the subscription closed it. It now keeps the selector's
  serial, from a count the core never repeats in the process and sets for
  every connection, accepted ones included (core v3.6.0).

## 2.0.0-beta.1 - 2026-12-14

### Migrating from 1.x

Each 1.x call, grouped by area, with its 2.0 form. The entries under
*Changed* below give the reasons and the edge cases. A line marked
*Still compiles* names code that builds unchanged on 2.0 and does something
else, which the compiler will not point out.

#### Imports

The crate root keeps `Runtime`, `Poll`, `Value`, `Error`, `ErrorCode` and
`Result`, and the macros `row!`, `columns!` and `table!`, which
`#[macro_export]` places there. Every other item has one path, in its module; `env`, `ipc`
and `q` keep theirs.

- `rayforce::Guid` and `rayforce::VecElem` → `rayforce::types::Guid` and
  `rayforce::types::VecElem`. `rayforce::Table`, a value type in 1.x, is
  the kind `rayforce::types::Table`, under *Values*, and `rayforce::Str`
  the string vector's marker `rayforce::types::Str`, under *Text*.
- `rayforce::Select`, `Update` and `Operation` → `rayforce::expr::Select`,
  `expr::Update` and `expr::Operation`.
- `rayforce::col`, `lit` and `Expr` → `rayforce::expr::col`, `expr::lit`
  and `expr::Expr`; the aggregates are under *Expressions*.
- The items new in 2.0 have their module's path from the start:
  `rayforce::types` holds the kinds `Any`, `Dict`, `List`, `Lambda`,
  `Vector`, `Kind` and `Typed`, the element types `B8`, `U8`, `I16`, `I32`,
  `I64`, `F32`, `F64`, `Date`, `Time`, `Timestamp`, `Timespan` and `Sym`,
  and `Type`, `Elem`, `FixedElem`, `VectorIter`, `ListIter`, `DictIter`,
  `CellsIter`, `IntoArgs` and `WithCapacity`; `rayforce::text` holds `sym`, `string`,
  `SymText`, `StrText`, `Symbol`, `Text`, `TextBuf` and `TextIter`; and
  `rayforce::expr` holds `Order`.

#### Runtime

- `rayforce::eval(src)`, `eval_value(&ast)` and `set_global(name, &v)` →
  `rt.eval(src)`, `rt.eval_value(&ast)` and `rt.set_global(name, v)`, on
  the `rt` that `Runtime::scope` gives its closure.
- `get_global(name)` → `rt.get_global(name)`, which refuses an unbound
  name with `ErrorCode::Name`, where it was `ErrorCode::Other`.
- `env::bind_vary::<H>(name)` and `env::bind_unary::<H>(name)` →
  `rt.bind_vary::<H>(name)` and `rt.bind_unary::<H>(name)`.
- `VaryFn::call(args: Args)` → `VaryFn::call(rt: &Runtime, args: &[Value])`,
  and `UnaryFn::call(arg)` → `UnaryFn::call(rt: &Runtime, arg: Value)`,
  each answering `Result<Value>`: wrap the old body in `Ok(…)`.
  `env::Args` is gone: match on the slice.
- `Poll::install()` → `rt.poll()`.
- `on_runtime_thread()` → gone, with nothing in its place.
- Still compiles: `Runtime::scope` runs its closure on a thread of its own.
  The closure does not see the caller's thread-locals, and printing inside
  it while the caller holds `io::stdout().lock()` hangs. Teardown closes the
  event loop first, so from then on a kept `ipc::Connection` refuses to
  send, a close hook's send included.
- Still compiles: a handler bound as `upper` displays as `<.upper>`, and a
  call with the wrong number of arguments fails with
  `.upper: takes 1 argument, got 2`. The global keeps the name you bound;
  the core keeps 13 bytes of the shown name, so a longer one shows a byte
  shorter. `pmap` calls the handler as `map` does, on the scope's thread.
- Still compiles: `bind_vary` and `bind_unary` refuse a name under `.` with
  `ErrorCode::Reserved`, as `set_global` does, and the empty name with
  `ErrorCode::Domain`; bind a plain name.

#### Values

- `Value` → `Value<K>`: `Value` alone is `Value<Any>`, a value of unknown
  kind. Narrow it with `let t: Value<Table> = v.try_into()?`, try a kind
  with `v.downcast_ref::<Table>()`, and widen back with `into_any()`.
- `Table` → `Value<Table>`: `Table::new(&["a", "b"], &[a, b])` →
  `Value::table(["a", "b"], [a, b])`, arrays whose count the compiler
  checks, or `table! { "a" => a, "b" => b }`; `Table::new(&names, &cols)`
  with slices or `Vec`s → `Value::table_from(&names, &cols)`.
  `Table::from_value(v)` and `v.as_table()` → `v.try_into()`, `as_value()`
  → `as_any()`, `into_value()` → `into_any()`.
- `[Value::try_from(a)?, Value::try_from(b)?]` as `Value::table`'s columns
  does not infer which `Value` each is: pass `a` and `b` as they are when
  they share a type, name the array's type, `let cols: [Value; 2] = [..]`,
  or write `table!`.
- `Value::i64(x)` and `Value::f64(x)` → `Value::try_from(x)?`, which refuses
  `i64::MIN` and NaN; `Value::bool(b)` → `Value::from(b)`.
- `Value::i32(x)`, `i16`, `f32`, `date_days`, `time_millis`,
  `timestamp_nanos`, `timespan_nanos` and `guid` →
  `Value::from(I32::try_from(x)?)`, `Value::from(Date::try_from(days)?)`,
  `Value::from(Guid::try_from(bytes)?)` and the like, and `Value::u8(x)` →
  `Value::from(U8::from(x))`.
- `Value::new(x)`, `x.to_value()` and `ToValue` → `Value::try_from(x)` or
  `Value::from(x)`; `v.extract::<T>()` and `FromValue` → `T::try_from(&v)`
  for a number or `bool`, and `Guid::try_from(&v)?` for a GUID; text is
  under *Text*.
- `Guid(bytes)` → `Guid::try_from(bytes)?`, which refuses the all-zero
  null; a `Guid` prints and parses the 8-4-4-4-12 form.
  `Option::<i64>::try_from(&v)` of another type's null, such as an empty
  symbol, is an `ErrorCode::Type` error, where `extract` answered `None`.
- `v.as_i64()`, `as_i32()`, `as_i16()`, `as_u8()`, `as_f32()`, `as_f64()`
  and `as_bool()` → `i64::try_from(&v)?` and the like, or
  `I64::try_from(&v)?.get()` for the element, `None` for a null.
  `i64::try_from` of a null fails, where `as_i64` answered `i64::MIN`; read
  it with `Option::<i64>::try_from(&v)?`. `as_guid()` →
  `Guid::try_from(&v)?.get()`; the time readers are under *Time*.
- `Value::vec(&[1i64, 2])` → `Value::<Vector<I64>>::try_from([1, 2])?`,
  `Value::bool_vec(&bs)` → `Value::<Vector<B8>>::from(bs)` and
  `Value::guid_vec(&bytes)` → `Value::<Vector<Guid>>::from(guids)`, each
  built with `Guid::try_from(bytes)?`, which refuses the all-zero null. A column
  with missing values is built from the newtypes:
  `Value::<Vector<F64>>::from([F64::try_from(1.5)?, F64::NULL])`.
- `Value::vec(&xs)` of `i32`, `i16`, `u8` or `f32` →
  `Value::<Vector<I32>>::from(newtypes)`, each `I32::try_from(x)?`, and
  `U8::from(x)` for a byte.
- `Value::list(&items)` → `Value::<List>::try_from(&items[..])?`, and
  `list_push(v)` → `push(v)`.
- `Value::empty_vec(code, n)` → `Value::<Vector<I64>>::with_capacity(n)`,
  and `Value::empty_list(n)` → `Value::<List>::with_capacity(n)`, with
  `use rayforce::types::WithCapacity;`.
- `Value::typed_null(code)` → `Value::typed_null(Elem::I64)?`, and
  `none.to_value()` → `Value::null()` or `Value::typed_null(elem)?`.
- `v.as_slice::<i64>()?`, `bool_slice()`, `date_days_slice()`,
  `guid_slice()` and the other `*_slice` readers → `v.with_slice(|xs| ..)`
  on the typed vector, which lends the closure `&[I64]`, `&[B8]`, `&[Date]`,
  `&[Guid]` for the call alone, or `v.iter()` for copies; read an element
  with `.get()`, `None` for a null. A helper cannot return the slice: pass
  it a closure, or copy.
- `v.get(i)?` on a vector, which answered a boxed atom → `v.get(i)`, an
  `Option<I64>`; `to_vec()` → `v.iter().map(I64::get).collect()`;
  `is_null_at(i)` → `v.get(i).and_then(I64::get).is_none()`.
- `slice(offset, len)` → `slice(offset..offset + len)`; a range past the
  end is an `ErrorCode::Range` error.
- `set_null(i, true)` → `set_null(i)`; `set_null(i, false)`, which did
  nothing, → `set(i, value)`, which clears the null.
- `dict_keys()`, `dict_values()`, `dict_len()` and `dict_get(&k)` →
  `keys()`, `values()`, `len()` and `get(k)` on `Value<Dict>`. `get` takes
  anything that converts into a value, so `get(&k)` still compiles for a
  named `k` and `get(sym("a"))` needs no `Value` built first. A key built
  in the call, `get(&x.try_into()?)` or `get(&x.into())`, no longer
  infers: pass `x` itself.
  `Value::dict(keys, values)` returns a `Result`: add `?`.
- `insert_row(&[Value::sym("A"), Value::f64(1.5)])` →
  `insert_row(row![sym("A"), 1.5])`, and
  `insert_columns(&[..])` and `upsert_columns(n, &[..])` the same with
  `columns![..]`. The `&[Value]` forms still compile, as does an array, a
  `Vec` or a `&Vec` of `Value`. The macros convert each argument with
  `Value::try_from(x)?`, so the function they are written in must return a
  `Result` whose error converts from `rayforce::Error`.
- Still compiles: `insert_row`, `insert_columns` and `upsert_columns` given
  another count of values than the table has columns fail with
  `ErrorCode::Length`, where the core answered `ErrorCode::Domain`.
- `type_code()` and `abs_type()` → `ty()`, a `Type`; `is_atom()`,
  `is_vec()`, `is_list()`, `is_dict()` and `is_table()` → `ty()` or
  `downcast_ref`; `is_atom_null()` → `v.ty() == Type::Null`.
- `v.format()` → `v.to_string()`, which prints `<unprintable: code>` for a
  value the core cannot format, where `format()` gave `""`; `attrs()` →
  gone.
- `Value<List>::iter()` yields `Value`, where it yielded `Result<Value>`:
  drop the `?`.
- `v.get(i)?` on a list → `v.get(i)` on `Value<List>`, an `Option<Value>`,
  `None` past the end, where it was an error: replace the `?` with a
  check for `None`, such as `.ok_or(…)?`.
- Still compiles: `table.column(name)?` refuses a name the table lacks
  with `ErrorCode::Name`, where it was `ErrorCode::Other`. `get(key)` on a
  `Value<Dict>` answers `None` for a missing key.
- `head(n)`, `tail(n)` and `upsert_columns(n, ..)` take a `usize`;
  `take(n)` keeps its `i64`.
- The file methods → a struct per format in `rayforce::io`, whose `load`
  takes `rt` first:
  - `Table::read_csv(&["SYMBOL", "F64"], path)` →
    `Csv::new().column_types(&[Elem::Sym, Elem::F64]).load(rt, path)`, or
    `Csv::new().load(rt, path)` to let the core detect the types;
  - `t.write_csv(path)` → `Csv::new().save(&t, path)`;
  - `t.save_splayed(dir, Some(sym))` and `Table::load_splayed(dir,
    Some(sym))` → `let s = Splayed::new().sym(sym)`, then
    `s.save(&t, dir)` and `s.load(rt, dir)`; with `None`,
    `Splayed::new()`;
  - `Table::load_parted(root, name)` → `Parted::in_db(root).load(rt,
    name)`.

  A path given to `load` or `save` is `impl AsRef<Path>`, and a root or a
  symbol file given to `in_db` or `sym` is `impl Into<PathBuf>`.
- `len_raw()`, `Value::name_ref`, `VecIter` and `VecElem::RAY_TYPE` →
  gone from the public API.
- Still compiles: `is_null()` is true for an empty string or symbol and for
  a null atom of any type, where it was true for the untyped null alone.
- Still compiles: `head(n)` and `tail(n)` stop at the row count, where they
  cycled: `head(5)` of a 3-row table has 3 rows, and `head(2)` of an empty
  table none. `take(n)` still cycles; call it for the old result.
- Still compiles: `{:?}` of a value prints its kind, type, length and at
  most 80 characters, `Value<Vector<I64>>(I64, len 3, "[1 2 3]")`.

#### Text

- `Value::sym("A")` and `"A".to_value()` → `Value::try_from(sym("A"))?`;
  `Value::string("A")` and `Str("A").to_value()` →
  `Value::try_from(string("A"))?`. A function that takes any value takes
  `sym("A")` as it is: `rt.set_global("x", sym("A"))`.
- `Value::sym_vec(&["a", "b"])` →
  `Value::<Vector<Sym>>::try_from([sym("a"), sym("b")])?`, and
  `Value::str_vec` the same with `string`.
- `v.as_sym()`, `v.as_string()` and `v.extract::<String>()` →
  `String::try_from(&v)?`; `v.extract::<Option<String>>()` →
  `Option::<String>::try_from(&v)?`. Both fail on bytes that are not UTF-8,
  where the old reads put U+FFFD in their place; `v.with_text(|t| ..)`
  lends the bytes as `Option<&Text>`, whose `.as_bytes()` gives them as
  they are and `.to_string_lossy()` replaces them.
- `get(i)` on a symbol or string vector → a
  `Result<Option<Option<TextBuf>>>`: add `?`; `Some(None)` is the empty
  value, and `iter()` yields `Option<TextBuf>`: call `.into_string()` for a
  `String`, or `.to_string_lossy()` for the old replacement.
  `with_text(i, |t| ..)` lends the element's bytes and answers a
  `Result<Option<R>>`: add `?`.
- `column_names()`, a `Vec<String>` decoded with U+FFFD → a
  `Result<Vec<TextBuf>>` of the exact bytes: add `?`, then
  `name.into_string()` or `name.to_string_lossy()` for a `String`. It
  still compares with `&str`.
- `Str<S>` → gone: `Str` is the string vector's marker.
- `sym("")` and `string("")` fail with `ErrorCode::Range`: write
  `Sym::NULL` or `Str::NULL` for the null.

#### Time

- No time feature is on by default, where `chrono` was: add
  `features = ["chrono"]` to the `rayforce` dependency to keep the chrono
  conversions, or `features = ["jiff"]` for jiff's. A `Timestamp` converts
  to and from std's `SystemTime`, and a `Timespan` to and from its
  `Duration`, with neither.
- `Value::from(naive_date)` → `Value::from(Date::try_from(naive_date)?)`,
  and `NaiveDate::try_from(&v)` →
  `Option::<NaiveDate>::try_from(Date::try_from(&v)?)?`; likewise
  `NaiveTime` with `Time`, `DateTime<Utc>` with `Timestamp` and
  `chrono::Duration` with `Timespan`. A timestamp or duration past the
  core's range is an `ErrorCode::Range` error, where it saturated, and so is
  a `NaiveTime` leap second, which 1.x stored as a time past 24:00.
- `Value::date_days(d)`, `time_millis(ms)`, `timestamp_nanos(ns)` and
  `timespan_nanos(ns)` → `Value::from(Date::try_from(d)?)`, and `Time`,
  `Timestamp` and `Timespan` the same; each refuses the null's raw value.
- `v.as_date_days()`, `as_time_millis()`, `as_timestamp_nanos()` and
  `as_timespan_nanos()` → `Date::try_from(&v)?.get()` and the like, `None`
  for a null.
- `date_days_slice()`, `time_millis_slice()`, `timestamp_nanos_slice()` and
  `timespan_nanos_slice()` → `with_slice` on `Value<Vector<Date>>`,
  `Value<Vector<Time>>`, `Value<Vector<Timestamp>>` and
  `Value<Vector<Timespan>>`, which lend `&[Date]` and the like. A time
  vector is built from the newtypes:
  `Value::<Vector<Timestamp>>::from(stamps)`.

#### Expressions

- `Expr`'s variants → `col`, `lit`, `sym`, `string`, the operators and the
  methods; `Expr::Call` → `expr::call(name, args)`.
- `IntoExpr` → `impl Into<Expr>`. A bare `"MSFT"` → `sym("MSFT")` or
  `string("MSFT")`; an `i32`, `i16`, `u8` or `f32` →
  `I32::try_from(x)?` and the like.
- `lit(value)` of a `Value` → bind it with `rt.set_global(name, value)?` and
  name it with `col(name)`.
- `e.compile()` → gone, `{:?}` shows the tree; `e.execute()` →
  `e.execute(rt)`.
- `rayforce::{sum, avg, count, min, max, first, last, median, distinct}` →
  `rayforce::expr::{sum, avg, count, min, max, first, last, med, distinct}`.
- `.std()` → `.stddev()`, `.median()` → `.med()`, `.deviation()` → `.dev()`.
- `order_by(cols, true)` → `order_by(cols, Order::Desc)`, and `false` →
  `Order::Asc`.
- `Operation::Timestamp` →
  `Expr::op(Operation::As, [lit(sym("timestamp")), x])`, the Rayfall
  `(as 'timestamp x)`. `Operation::Timestamp` failed with `ErrorCode::Name`
  whenever it ran.
- A literal of `i64::MIN`, NaN or empty text makes `execute` fail with
  `ErrorCode::Range`, where it became a null: write `I64::NULL` and the
  like.

#### Lambdas

- `Fn` → `Value<Lambda>`: `Fn::new(src)` → `rt.eval(src)?.try_into()?`,
  `Fn::from_value(v)` → `v.try_into()?`, and `Fn::from_global(name)` →
  `rt.get_global(name)?.try_into()?`.
- `f.call(&[Value::i64(10), Value::i64(32)])` → `f.call((10, 32))`: a
  tuple of up to 8, an array, a `Vec` or a slice, `()` for none.
- `f.apply(args)` → `f.apply((col("a"), 1))`, the same shapes.
- `f.as_value()` → `f.as_any()`; `source()` and `meta()` → gone. A lambda
  prints `lambda`: keep its source in your own `String`.
- `call` quotes every argument, so a symbol reaches the lambda as a symbol,
  where it was looked up as a name.

#### IPC and q

- `TcpClient` → `ipc::Connection`, `IpcServer` → `ipc::Server`, and
  `RequestEnd`, `Ended`, `By` → `ipc::RequestEnd`, `ipc::Ended`,
  `ipc::By`.
- `poll.serve_ipc(port).budget(d).start()?` →
  `poll.ipc().serve(("0.0.0.0", port), &ipc::ServeOptions::default().budget(d))?`,
  and `poll.serve_q(port)?` →
  `poll.q().serve(("0.0.0.0", port), &q::ServeOptions::default())?`: the
  address is what `TcpListener::bind` takes, so name the interface,
  `127.0.0.1` for this host alone. `ServeIpc` is gone.
- Still compiles: a zero `send_timeout`, `execute_timeout` or
  `ServeOptions::budget` fails with `ErrorCode::Range`, where it was
  `ErrorCode::Other`.
- `ipc_server.port()` and `listener.port()` → `.local_addr().port()`.
  Native IPC serves port 0, and `local_addr` reports the port picked.
- Still compiles, refused at run time: `poll.q().serve` on port 0, and
  either wire on an IPv6 address, with `ErrorCode::Nyi`.
- `poll.set_restricted(true)?` → `.read_only(true)` on the first server's
  `ServeOptions`, and a password, which needed the raw `ray_poll_auth_set`,
  → `.password(p)`. The runtime keeps one of each for every server on both
  wires, so a later server that asks for another is refused with
  `ErrorCode::Nyi`.
- `poll.set_restricted(true)?` before connecting, in a runtime that serves
  nothing → `.read_only(true)` on the connection's `ipc::ConnectOptions` or
  `q::ConnectOptions`, which a q connection applies at `attach`. It is that
  connection's alone.
- `QConnection` → `q::Connection`, `QListener` → `q::Listener`, and
  `Subscription`, `Keepalive` → `q::Subscription`, `q::Keepalive`.
- `TcpClient::connect(host, port, "", "")` →
  `ipc::Connection::connect(rt, &format!("{host}:{port}"), &ipc::ConnectOptions::default())`,
  the address one `HOST:PORT` string, an IPv6 one in brackets,
  and with a user and password
  `&ipc::ConnectOptions::default().credentials(user, password)`. It is a
  string, not the address `serve` takes, because the core resolves a host
  name itself and tries each address it resolves to in turn; on q,
  rayforce-q does.
- `QConnection::connect(host, port)`, `connect_with(host, port, user,
  password, ms)`, `connect_opts` and `q::ConnectOpts` →
  `q::Connection::connect(rt, &format!("{host}:{port}"), &opts)`, with
  `q::ConnectOptions::default().credentials(user, password)`, and the
  `ms` as both `.connect_timeout(Duration::from_millis(ms))` and
  `.request_timeout(Duration::from_millis(ms))`, which the one q timeout
  bounded.
- Still compiles: `ipc::Connection::execute` and `send` wait as long as the
  server takes unless the options set a `request_timeout`; a native
  connection has no keepalive setting.
- `q::encode(&msg)` → `q::encode(&msg, MsgType::Sync)`.
- `q::decode_response(msg)` and `q::decode_response_cols(msg, cols)` →
  `q::decode_response(rt, msg)` and `q::decode_response_cols(rt, msg, cols)`,
  and `Value::deserialize(bytes)` → `Value::deserialize(rt, bytes)`.
- `Subscription<'_>`, `QListener<'_>` and `IpcServer<'_>` → the same types
  with no lifetime.
- `poll.run_for(200)` → `poll.run_for(Duration::from_millis(200))?`, and
  `run_for(0)` → `run_for(Duration::ZERO)`, the same one pass with no
  wait. A negative slice and `Poll::exit` → gone.
- `Clock`, `Monotonic`, `ServeIpc::clock` and `QListener::selector_id` →
  gone.
- A `match` on `Ended`, `By`, `RequestEnd` or `Keepalive` needs a `_` arm.
- `RequestEnd { text, duration, ended }` → `RequestEnd::new(text,
  duration, ended)`, and `.with_message(m)` for a failed end's message.
- `end.text` of an `ipc::RequestEnd` → a `TextBuf`: `{}` of it →
  `end.text.to_string_lossy()`, and a `String` → `end.text.into_string()`,
  which hands the bytes back when they are not UTF-8.
- A keyed table from a q peer is `Value<q::KeyedTable>`: `attrs()` → its
  `keys()` and `values()`.
- Still compiles: `q::decode_response_cols` keeps a keyed table keyed, where
  it answered a plain list of its two tables.
- Still compiles: a `B8` byte a q peer sent as 2 reads `true`, where it was
  a `u8` of 2.
- Still compiles: a connection with no credentials offers none, so a native
  IPC server that requires them answers `ErrorCode::Access`.
- Still compiles: a q connect failure prints
  `Q: connect to host:5010: timed out`, with a colon after the address,
  where 1.x printed `Q: connect to host:5010 timed out`, and a refused or
  failed socket ends with the OS error's text, such as
  `Q: connect to host:5010: Connection refused (os error 61)`, where 1.x
  printed `Q: connect to host:5010 connection failed`; for a host that does
  not resolve, or a refusal with a connect timeout set, it still ends with
  `connection failed`.
- Still compiles: an IPC server's hook that the embedding calls itself,
  from its own eval or a timer, is no longer budgeted and has no
  `RequestEnd`.
- Still compiles: `server.drain()` answers nothing unless
  `ServeOptions::request_log(n)` is set; set it, with room for the ends
  that come between two drains, to keep the 1.x log. `request_log(4096)`
  keeps as many ends as the core's own `.sys.querylog` keeps rows.

#### Errors

- `RayError` → `Error`. `err.code` → `err.code()`, `err.code_str` →
  `err.code().as_str()`, and `err.message` → `err.to_string()`, which reads
  `<code>: <message>`, where an error the bindings raised read
  `rayforce error: ...`. The printed code is `ErrorCode::as_str()`, which is
  not always the variant's name: `ErrorCode::Reserved` prints the core's
  `reserve`, `ErrorCode::Other` its `error`, and `ErrorCode::Busy`, which
  the core has no code for, `busy`.
- `err.clone()` and `err == other` → gone: compare `err.code()`s.
- An error of your own → `Error::other(e)` or `Error::new(code, e)`, which
  leaves a `Runtime::scope` closure with `?`. `err.get_ref()`, `get_mut()`
  and `into_inner()` reach the wrapped error, such as the `NulError` of
  an `ErrorCode::Domain` error or the OS error of a failed connect. As with
  `std::io::Error`, `source()` is the wrapped error's own source, so a
  report that walks `source()` (anyhow's `{:#}`) prints each cause once.
- Still compiles, finds nothing:
  `e.source().and_then(|s| s.downcast_ref::<io::Error>())`, and the same for
  a `NulError`. Write `e.get_ref().and_then(|s| s.downcast_ref::<io::Error>())`.
- Still compiles: an arm on `ErrorCode::Other` misses most errors the
  bindings raise, which carry a code now. Match on:
  - `ErrorCode::Type` for a value of the wrong kind or element type;
  - `ErrorCode::Range` for an index or count out of bounds;
  - `ErrorCode::Domain` for text holding a NUL byte, a value the q wire
    cannot carry or a q message that does not decode;
  - `ErrorCode::Io` for a refused or timed-out connect, a send on a
    connection that is gone and a failed q exchange;
  - `ErrorCode::Access` for a rejected password;
  - `ErrorCode::Nyi` for a q server on port 0, a server on an IPv6
    address, and a server asking for another password or read-only
    setting than the runtime's first;
  - `ErrorCode::Reserved` for a name under `.` given to `bind_vary` or
    `bind_unary`;
  - `ErrorCode::Busy`, a new code, for a `Runtime::scope` called while
    another thread's scope runs; the closure does not run. A retry gets the
    runtime once that scope ends, though never from a thread that scope
    waits on. A nested scope, a bug, keeps `ErrorCode::Other`.
- Still compiles: an arm on `ErrorCode::Domain` misses a `q::Subscription`
  send that timed out, which gives `ErrorCode::Io` now, and `insert_row`,
  `insert_columns` or `upsert_columns` given another count of values than
  the table has columns, which give `ErrorCode::Length`.
- Still compiles: a handler's sync send on a `q::Subscription` whose own
  send is waiting fails with `ErrorCode::Domain`, where it was
  `ErrorCode::Io`.

#### Build and minimum Rust

- The minimum supported Rust is 1.85, which jiff 1, behind the `jiff`
  feature, needs. The 1.x manifests said 1.74, though 1.x from 1.4.0 on
  built on 1.83 and later only: the bindings bindgen 0.73 generates hold a
  `const fn` taking `&mut self`.
- The default features are none, where they were `chrono`: a
  `default-features = false` written for 1.x changes nothing, and can go.
- `rayforce::sys` → gone: depend on `rayforce-sys` and name
  `rayforce_sys`.
- `rayforce_sys::ray_eval`, and every other binding the core's private
  headers declare, → `rayforce_sys::unstable::ray_eval`: the functions
  `ray_eval`, `ray_read_csv_fn`, `ray_write_csv_fn`, `ray_set_splayed_fn`,
  `ray_get_splayed_fn`, `ray_get_parted_fn`, `ray_lazy_materialize`,
  `ray_ser`, `ray_de`, `ray_serde_size`, `ray_serde_fail_code`,
  `ray_serde_fail_clear`, `ray_type_name`, `ray_ipc_tx_info`,
  `ray_poll_get`, `ray_fn_unary`, `ray_fn_vary`, `ray_env_bind`,
  `ray_env_bind_flat`, `ray_cow` and `ray_enccol_test_fail_alloc`;
  rayforce-q's `q_env_register`; the constants `RAY_LAZY` and the
  `RAY_FN_*` attributes; and the types `ray_ipc_header_t`,
  `ray_ipc_tx_info_t`, `ray_selector`, `ray_selector_t`, `ray_unary_fn`,
  `ray_vary_fn`, and the poll and transport types `ray_selector` reaches
  (`ray_poll_frame`, `ray_poll_buf`, `ray_xport`, `ray_xport_ops`, their
  `_t` aliases, and the callbacks `ray_io_fn`, `ray_read_fn`,
  `ray_event_fn` and `ray_poll_data_fn`).
- `rayforce_sys::ray_runtime_s` and `ray_poll`, with their `_t` aliases,
  and `ray_file_map_s` → incomplete types, as the public header declares
  them. In 1.x each was a complete `Copy` struct: the runtime and the poll
  opaque blobs of 560 and 328 bytes, the file map its fields `base`,
  `len`, `rc` and `next`. A pointer to one still works; a copy or a field
  does not compile.
- Still compiles: `size_of` of any of the three answers 0.
- `rayforce_sys::ray_update_fn`, `ray_insert_fn` and `ray_upsert_fn` →
  `rayforce_sys::ray_update`, `ray_insert` and `ray_upsert`, the public
  functions they forwarded to. `ray_error_msg` stays at the root, public in
  the core's header.

### Added

- **Every public type implements `Debug`.** `Runtime`, `Poll`,
  `ipc::Connection`, `q::Connection`, `q::Listener`, `q::Subscription`,
  `ipc::Server`, `Expr`, `Select` and `Update` had none, so a type of yours
  that holds one could not derive it. A handle prints what it refers to, an
  address, and whether its connection or loop
  is open, and never a pointer or a credential.
- **Lists and dicts iterate with `for`.** `for item in &list` yields each
  `Value`, and `for (key, value) in &dict` each pair, whether the dict
  keeps its keys in a typed vector or in a list. The iterators of a list, a
  dict and a fixed-width vector know their length and run from both ends.
- **`Value::ptr_eq(&a, &b)`** tells whether two handles refer to the same
  engine object, as `Rc::ptr_eq` does. It compares identity, not contents.
- **Values convert through the std traits.** `Value::try_from(42i64)` and
  `Value::try_from(4.5)` build atoms, and refuse `i64::MIN` and NaN, the
  bits the core reads as its null, with an `ErrorCode::Range` error;
  `Value::from(true)` builds a boolean atom.
  `Value::<Vector<I64>>::try_from(vec![1, 2])` builds a vector from a `Vec`,
  array or slice of `i64`, scanning it once for `i64::MIN`; `f64` builds a
  `Vector<F64>` the same way, and `bool` a `Vector<B8>` with `From`.
  `Value::<List>::try_from(values)` builds a list, and answers an error
  where `Value::list` panicked. `i64::try_from(&v)` reads an atom, and
  `Option::<i64>::try_from(&v)` reads the untyped null or a null i64 atom as
  `None`; likewise `bool`, `u8`, `i16`, `i32`, `f32` and `f64`.

- **An owned `Value` reads as a borrowed one does.** `TryFrom<Value>`
  delegates to `TryFrom<&Value>` for each element newtype, each native
  number and `bool` and their `Option`s, `String` and `Option<String>`, so
  `let n: i64 = rt.eval("42")?.try_into()?` types an answer with no `&`.
  Before, the read took `&Value` alone, and `(&rt.eval(src)?).try_into()?`
  was the one-liner.

- **`RequestEnd::new(text, duration, ended)` builds a request's end
  outside the crate.** `RequestEnd` is `#[non_exhaustive]`, so a test of
  the code that reads a server's ends could not make one. `.with_message(m)`
  adds a failed end's message, which `error()` reads back.

- **`text::Symbol` reads a symbol atom alone.** `String::try_from(&v)`
  takes a symbol or a string, so a read that must be a symbol checked the
  type first. `Symbol::try_from(&v)`, or `v.try_into()` on an owned value,
  copies a symbol atom's text and refuses anything else, a string atom
  included, with `ErrorCode::Type`; a null is refused as `String` refuses
  it, and `Option<Symbol>` reads it as `None`. A `Symbol` derefs to `str`,
  `String::from(symbol)` keeps its allocation, and `Value::from(symbol)`
  writes it back as a symbol atom.

- **`Value::cells()` walks the items of a vector or a list as `Value`s.**
  A dump that reads a value of any kind had to narrow it to each vector
  kind and to a list before it could walk the items. `v.cells()?` is a lazy
  view, a `CellsIter`, that boxes nothing up front: it yields a
  `Result<Value>` per item as it reaches it, a vector's elements as atoms,
  nulls included, and a list's items as they are, each read with
  `try_into`. It reads from either end and its `len` is the count left. An
  item is `Err` when the core cannot box it (`ErrorCode::Oom`, or
  `ErrorCode::Corrupt` for a loaded symbol outside its file's symbol
  table); an atom, a dict or a table is refused up front with
  `ErrorCode::Type`.

- **`Timestamp` and `Timespan` convert to and from std's `SystemTime` and
  `Duration`, with no feature.** `Timestamp::try_from(SystemTime)` and
  `Timespan::try_from(Duration)` refuse a value past the core's `i64`
  nanoseconds, about 292 years, or on its reserved value with an
  `ErrorCode::Range` error, and `Option::<SystemTime>::try_from(ts)` and
  `Option::<Duration>::try_from(span)` read the null as `None`, refusing a
  negative span, which a `Duration` cannot hold.

- **The time types convert to and from jiff's.** With the opt-in `jiff`
  feature, `Date::try_from(civil::Date)`,
  `Time::try_from(civil::Time)`, `Timestamp::try_from(jiff::Timestamp)` and
  `Timespan::try_from(SignedDuration)` refuse a value outside the type's
  range or on its reserved value with an `ErrorCode::Range` error, and
  `Option::<civil::Date>::try_from(date)` and its siblings read the null as
  `None`, refusing a core value jiff cannot hold, such as a date past the
  year 9999 or a time outside one day. A time keeps whole milliseconds,
  truncated toward zero, never rounded. jiff builds without its time zone
  database.

- **`q::Connection` gains `send` and `close`**, so `execute`, `send` and
  `close(self)` mean the same on `ipc::Connection`, `q::Connection` and
  `q::Subscription`. `send` takes any value a function that takes any value
  takes, sends it as a sync q frame and decodes the answer; `close` ends the
  connection before the drop would.

- **`Text::new` views any bytes as text, and the text types convert as
  `Path` and `PathBuf` do.** `Text::new("px")` borrows a `str` or a byte
  slice as a `&Text`, uncopied, so a `HashSet<TextBuf>` of column names is
  looked up with `names.contains(Text::new("px"))`. `TextBuf::from` takes a
  `String`, a `&str` or a `Vec<u8>`, UTF-8 or not, and `Vec::<u8>::from(buf)`
  hands the bytes back. `Text` and `TextBuf` are `AsRef<[u8]>`, so
  `string(&buf)` writes back what a read gave, and `Text` is `AsRef<Text>`,
  as `Path` is `AsRef<Path>`.

- **`Value::default()` is the untyped null**, as `Value::null()` makes it,
  so a struct holding a `Value` derives `Default`.

- **`Error::from(code)` makes an error of that code alone**, as
  `std::io::Error` is made from a `std::io::ErrorKind`:
  `Err(ErrorCode::Limit.into())` prints `limit` and allocates nothing.

- **`Select`, `Update` and a text vector's iterator are `Clone`.** A cloned
  builder is a second query over the same table, one reference-count
  increment, that goes on apart from the first: a base query kept and
  narrowed per call. A cloned `TextIter` goes on from where the first is.

- **`ipc::Connection::is_alive` and `q::Connection::is_alive`** say whether
  a connection is still usable, as `q::Subscription::is_alive` does, so a
  pool or a reconnect loop checks it without parsing `{:?}`. Neither asks
  the network: an ipc connection is dead once a send timed out, the server
  went away mid-exchange or the loop read its hang-up, and a q one once an
  exchange failed.

- **`rayforce::serde::from_table` reads a table's rows into your own types
  (#137).** Before, a row type was filled by zipping one iterator per
  column by hand. With the opt-in `serde` feature,
  `from_table::<Trade>(&t)` answers a `Vec<Trade>` for any type that
  derives `Deserialize`. Each row is a map from column name to cell, read
  by index from its column, so `rename`, an ignored extra column and a
  missing field's error are serde's own. Numbers and booleans come as
  themselves, symbols and strings as `str`, or as bytes to a target that
  asks for bytes, a GUID as its 16 bytes, a date, time or timestamp as ISO
  8601 text that jiff's and chrono's own `serde` features read, a timespan
  as `i64` nanoseconds, a vector or list cell as a sequence, and a null as
  `none`. An error names the row, counted from 0, and the column whose
  cell or name it met; a missing field's error names its row only, and an
  out-of-memory error neither. `Error` implements `serde::de::Error`, and
  its `custom` answers `ErrorCode::Domain`. Room for every row is reserved
  once row 0 has read; when the allocator refuses it, the rows grow one by
  one, so a later row's error still answers rather than aborting.

### Changed

- **Breaking: the crate root keeps the runtime, value and error types, and
  every other item is imported from its module.** The 1.x root held values,
  element types, query builders, expression functions, the runtime's free
  functions and the q and IPC types side by side. The root now holds
  `Runtime`, `Poll`, `Value`, `Error`, `ErrorCode` and `Result`, beside the
  macros `row!`, `columns!` and `table!`;
  `rayforce::types` holds the kinds, the element types with `Sym` and
  `Str`, `Type`, `Elem` and the iterators; `rayforce::text` holds `sym`,
  `string` and the text types; `rayforce::expr` holds `col`, `lit`,
  `Expr`, the aggregates, `Select`, `Update`, `Order` and `Operation`; and
  `rayforce::io` holds the storage formats, `Csv`, `Splayed` and `Parted`.
  *Migrating from 1.x*, under *Imports*, maps each 1.x path.

- **Breaking: the minimum supported Rust is 1.85.** The 1.x manifests said
  1.74, though 1.x from 1.4.0 on built on 1.83 and later only: the bindings
  bindgen 0.73 generates hold a `const fn` taking `&mut self`. jiff 1,
  which the opt-in `jiff` feature builds, needs 1.85. `rust-version` in the
  manifests says 1.85, and CI compiles the workspace with it on every pull
  request.

- **Breaking: `Type` and `Elem` name the engine's types, and the raw
  bindings are no longer re-exported.** `value.ty()` returns a `Type`:
  `Type::Atom(Elem::I64)` for an i64 atom, `Type::Vector(Elem::I64)` for a
  vector of them, `Type::List`, `Type::Dict`, `Type::Table`,
  `Type::Lambda`, `Type::Null` for the untyped null, and `Type::Other` for
  a type the crate does not model, such as a builtin. It prints as the
  core's `type` builtin names it: `i64`, `I64`, `LIST`, `null`. `Other`
  prints `?`, the core's name for a type it does not know, though the
  builtin names a builtin `UNARY`, `BINARY` or `VARY`. Move each
  use of a raw code:

  - `type_code()` and `abs_type()` to `ty()`;
  - `Value::typed_null(code)` to `Value::typed_null(Elem::I64)`, which
    fails only when the core cannot build the atom;
  - `Value::empty_vec(code, capacity)` to
    `Value::<Vector<Date>>::with_capacity(capacity)` (see the kinds entry
    below).

  `VecElem::RAY_TYPE` is gone, with nothing in its place. `rayforce::sys`
  is gone too. Code that needs the raw bindings depends on
  `rayforce-sys` and names `rayforce_sys`; a change bindgen makes to the
  core's header is no longer a breaking change of this crate.

- **Breaking: `is_null()` is the core's atom null test, and `is_atom_null()`
  is gone.** `is_null()` is now true for an empty string or symbol, so a
  `""` read from a table answers `true`. It follows the core, which keeps
  `""` and symbol 0 as those types' null, and is also true for the untyped
  null and a typed null atom of any type (`i64::MIN`, a NaN, a `typed_null`).
  It is false for every vector, list, dict and table. It was true for the
  untyped null alone; test `v.ty() == Type::Null` for that.

- **Breaking: `Value::format()` is gone; values print through `Display`.**
  Use `v.to_string()` or `{v}`. A value the core cannot format prints
  `<unprintable: code>`, naming the error's code, where `format()` gave an
  empty string. The untyped null prints `null` on any thread, with no
  runtime.

- **Breaking: a handle names its kind, `Value<K>`.** `Value` alone is
  `Value<Any>`, a value whose kind is not known, such as an eval result or
  an IPC reply. The typed handles are `Value<Table>`, `Value<Dict>`,
  `Value<List>`, `Value<Lambda>`, `Value<Vector<E>>` over the element
  markers `B8`, `U8`, `I16`, `I32`, `I64`, `F32`, `F64`, `Date`, `Time`,
  `Timestamp`, `Timespan`, `Guid`, `Sym` and `Str`, and
  `Value<q::KeyedTable>`. Each is the same one pointer. A method lives on
  the kind it applies to, so calling it on another kind does not compile:

  - narrow with `TryFrom`:
    `let t: Value<Table> = rt.eval(src)?.try_into()?;`, or
    `<&Value<Table>>::try_from(&v)` for a borrow. A miss is an
    `ErrorCode::Type` error, `expected TABLE, found DICT`. An empty untyped
    list narrows into an empty typed vector by value, not by reference.
    Generic code narrows too:
    `fn f<K: Typed>(v: Value) -> Result<Value<K>> { v.try_into() }`;
  - try one kind with `v.downcast_ref::<Table>()`, an `Option`;
  - widen with `into_any()`, `Value::from(&t)` (a clone), or `as_any()` for
    a borrow. A function that took `&Value` and only reads it, such as
    `eval_value` and `q::encode`, takes a handle of any kind; one that
    takes `&[Value]` needs `into_any()`.

  The constructors return typed handles: `Value::dict` a `Value<Dict>`,
  `Value::table` a `Value<Table>`, and a vector or list built from Rust data
  a `Value<Vector<E>>` or `Value<List>` (see the conversion entries below).
  Move each call:

  - `len()`, `is_empty()`, `get()` and `iter()` to the vector, list, dict
    (entry count) or table (row count) that has them;
  - `as_slice::<T>()?` and the `*_slice` readers (`bool_slice`,
    `date_days_slice`, `guid_slice` and the rest) to `with_slice` on the
    vector, which cannot fail and lends a closure the element newtypes:
    `&[Date]` for `Vector<Date>`, `&[B8]` for `Vector<B8>`. The slice
    lives for that call alone, as `LocalKey::with` lends its value, so a
    helper cannot return it and a struct cannot hold it: take a closure,
    or copy with `iter()`. A returned slice outlived the runtime when its
    value was leaked with `Box::leak`, being `'static` and `Send`, and was
    read after the runtime had unmapped the memory (#113); a lent one
    cannot leave the call;
  - `set`, `push`, `set_null`, `slice` and `concat` to `Value<Vector<E>>`;
    a `push` of the wrong element type no longer compiles. `is_null_at` and
    `to_vec` are gone (see the newtypes entry below);
  - `Value::empty_vec(elem, n)` to `Value::<Vector<E>>::with_capacity(n)`,
    whose `usize` capacity cannot be negative, and `Value::empty_list(n)`
    to `Value::<List>::with_capacity(n)`, both the method of the
    `WithCapacity` trait, so `let v: Value<Vector<I64>> =
    Value::with_capacity(n)` infers the kind. The trait is sealed: the
    crate implements it for those kinds alone;
  - `list_push` to `push`, which takes a handle of any kind;
  - `dict_keys`, `dict_values`, `dict_len` and `dict_get` to `keys()`,
    `values()`, `len()` and `get()`. `keys()` and `values()` return a new
    reference, not a borrowed view;
  - `is_atom`, `is_vec`, `is_list`, `is_dict` and `is_table` to `ty()` or
    `downcast_ref`.

  `len_raw` and `name_ref` are no longer public.

- **A function that takes any value takes anything that converts into
  one.** `set_global`, `ipc::Connection::send`, `send_timeout` and
  `send_async`, `q::Connection::send`, `q::Subscription::send`, `push` on a
  list, `Value::dict` and a dict's `get` take
  `impl TryInto<Value, Error: Into<Error>>`: a
  handle of any kind, by value or by reference, an `i64`, `f64` or `bool`,
  or a `Vec`, array, slice, `&Vec` or `&[T; N]` of them.
  `rt.set_global("x", 42)` stores an i64 atom, as the engine's own `42` is.
  A value the core would read as null is refused with the conversion's
  `ErrorCode::Range` error.

- **Breaking: `ToValue`, `FromValue`, `Value::new`, `extract` and the
  `Value::i64`, `Value::f64`, `Value::bool` and `Value::list` constructors
  are gone; the std conversions replace them.** Move each call:

  - `Value::i64(x)` and `Value::f64(x)` to `Value::try_from(x)?`, which
    refuses `i64::MIN` and NaN; build a null with
    `Value::typed_null(Elem::I64)`;
  - `Value::bool(b)` and `b.to_value()` to `Value::from(b)`;
  - `Value::list(&items)` to `Value::<List>::try_from(&items[..])?`;
  - `v.extract::<T>()` to `T::try_from(&v)`, and `Option<T>` the same way.
    An `Option<T>` read of a null atom of another type, such as
    `Option<i64>` from an empty symbol, is now an `ErrorCode::Type` error,
    where `extract` answered `None`;
  - `Str(s).to_value()` to `Value::try_from(string(s))?`, `Guid(b).to_value()`
    to `Value::from(Guid::try_from(b)?)`, and the chrono types' `to_value()`
    to `Value::from(Date::try_from(d)?)` and the like;
  - `"x".to_value()` to `Value::try_from(sym("x"))?`: no bare `&str` or
    `String` converts into a value;
  - `none.to_value()` for an `Option<T>` to `Value::null()` or
    `Value::typed_null(elem)`.

  No other native width converts, so an unsuffixed literal stays an `i64`
  or an `f64`; an `i16`, `i32`, `u8` or `f32` atom goes through its element
  type, `Value::from(I32::try_from(x)?)` (see the newtypes entry below).

- **Breaking: `Table` is `Value<Table>`.** `Table::new(names, cols)` is
  `Value::table(names, cols)` or `Value::table_from(&names, &cols)`, see
  below; `Table::from_value(v)` and `v.as_table()`
  are `v.try_into()`, `as_value()` is `as_any()`, `into_value()` is
  `into_any()`, and `Table::read_csv` and the other file methods are the
  formats of `rayforce::io`, see below. The query builders, joins, `head`,
  `tail` and `take` are on `Value<Table>` and return one.

- **Breaking: a table's files are read and written through a struct per
  format, in `rayforce::io`.** `Csv`, `Splayed` and `Parted` each hold how
  a table is laid out, and their `load` and `save` take which table: the
  1.x `read_csv`, `write_csv`, `save_splayed`, `load_splayed` and
  `load_parted` are gone. A setter takes the value and returns it, so one
  value, kept in a `let`, serves both directions and save and load agree on
  the layout. `Parted` has no `save` in this release; each partition is
  written with `Splayed::in_db(root)`.
  - `Csv::new().load(rt, path)` leaves each column's type to the core,
    which detects it by how the text looks, so a save and a load keep a
    column's type only when `column_types(&[Elem])` names it: text reads
    back as symbols, a symbol that looks like a number, a date or a boolean
    as that type, and a whole-number `F64` or an `I32` as an `I64`.
    `column_types` names the types, as `read_csv` required, and a save
    ignores them.
  - `Splayed::new()` keeps a table at the directory given, its symbols in
    `<dir>/.sym`, or in `<grandparent>/.sym` when the parent's name is
    digits and dots, as a partition's is; `Splayed::in_db(root)` keeps
    each table at `<root>/<name>` and their symbols in one `<root>/.sym`.
    `sym(path)` names another symbol file in both. Under `in_db` an empty
    root is refused with `ErrorCode::Range`, and a name that is empty or
    absolute, or has a `..` component or one that starts with `.`, with
    `ErrorCode::Domain`. With no `sym`, a load or save through `in_db` of a
    table with a symbol file in a directory on the way to it is refused
    with `ErrorCode::Domain` too: `Splayed::new()` leaves one at
    `<root>/<name>/.sym`, `in_db` on a partition at the partition, and the
    root's `.sym` decoded the table into other symbols without an error. A
    table saved with a `sym` of its own leaves no such file, so nothing
    stops a load of it with the root's `.sym`.
  - `Parted::in_db(root).load(rt, name)` refuses an empty root, or one with
    no room for the `/.sym` the core adds to it in the 1023 bytes it holds,
    with `ErrorCode::Range`, as `Splayed` refuses its paths. A partition
    with a symbol file of its own is refused with `ErrorCode::Domain`: the
    core decodes every partition with `<root>/.sym`.
    A `name` holding a NUL is refused with `ErrorCode::Domain`, wrapping the
    `NulError`, where the core cut it at the NUL and loaded another table.

- **Breaking: counts are `usize`, paths are path-like, and CSV column
  types are element types.** Move each call:

  - `head(n)` and `tail(n)` take a `usize`, so `head(-2)` does not
    compile where it silently meant `head(2)`. `take(n)` stays an `i64`:
    a negative `n` takes the last `|n|` rows.
  - `upsert_columns(key_columns, ..)` takes a `usize`.
  - `slice(offset, len)` is `slice(range)` over any `usize` range:
    `v.slice(1, 3)` is `v.slice(1..4)`. A range that ends past the vector or
    starts after its end is an `ErrorCode::Range` error, never clamped.
  - A path given to `load` or `save` in `rayforce::io` is
    `impl AsRef<Path>`, and a root or a symbol file given to `in_db` or
    `sym` is `impl Into<PathBuf>`, so a `PathBuf` passes as is to each. A
    path with an interior NUL is an `ErrorCode::Domain`
    error, as `std::fs` refuses it, where the core cut it at the NUL and
    opened another file.
  - CSV column types `&["SYMBOL", "F64"]` are
    `Csv::column_types(&[Elem::Sym, Elem::F64])`; a misspelled type is a
    compile error, and the string aliases (`BOOL`, `STRING`, lower case)
    are gone.

- **Breaking: a vector's elements are the core's own values, newtypes named
  as the core names them.** `I64`, `F64`, `Date`, `Guid` and the rest were
  markers; each is now the core's value, null included, laid out as the core
  stores it. `x.get()` is the only way out to Rust and answers `None` for
  the core's null; `I64::try_from(n)` is the only way in and refuses
  `i64::MIN` with an `ErrorCode::Range` error naming `I64::NULL`, which
  writes the null. `B8` and `U8` have no `NULL`, as their vectors hold none,
  and a `B8` byte a q peer sent as 2 reads `true` where it was a `u8` of 2.
  Move each call:

  - `v.with_slice(..)` lends `&[I64]`, not `&[i64]`: read with
    `v.iter().map(I64::get)` or `for x in &v`. `v.get(i)` answers
    `Option<I64>`, `None` only past the end, where it boxed an atom;
    `to_vec` and `is_null_at` are gone, and `VecIter` is `VectorIter`,
    which yields the newtypes and is neither `Send` nor `Sync`.
  - `push`, `set`, `collect` and `extend` take the newtype and never fail
    on its value: `v.push(I64::NULL)` writes a null the core counts, where
    `push(i64::MIN)` stored bits the core read as a number until another
    element was nulled.
  - `Value::vec(&[1i64, 2])` is `Value::<Vector<I64>>::try_from([1, 2])?`,
    which refuses `i64::MIN`, or `Value::<Vector<I64>>::from(newtypes)`.
    A column with missing values is built from newtypes:
    `Value::<Vector<F64>>::from([F64::try_from(1.5)?, F64::NULL])` stores
    the null with the core's null flag raised, so the engine skips it.
    `Value::bool_vec(&bs)` is `Value::<Vector<B8>>::from(bs)`, and
    `Value::guid_vec(&gs)` is `Value::<Vector<Guid>>::from(guids)`.
  - `Value::i32(x)`, `i16`, `u8`, `f32`, `date_days`, `time_millis`,
    `timestamp_nanos`, `timespan_nanos` and `guid` are
    `Value::from(I32::try_from(x)?)` and the like, `Value::from(U8::from(x))`
    for a byte; `Value::from(I64::NULL)` builds the typed null.
  - `v.as_i64()` and the other `as_*` readers of a number, a time or a GUID
    are `i64::try_from(&v)` or `I64::try_from(&v)`. `i64::try_from` of a
    null atom fails with `expected i64, found null`, where it answered
    `i64::MIN`; `Option::<i64>::try_from` reads it as `None`.
  - `Guid(bytes)` is `Guid::try_from(bytes)?`, which refuses the all-zero
    null; a `Guid` prints and parses the 8-4-4-4-12 form.
  - The chrono conversions sit on the time types: `Date::try_from(date)?`
    and `Option::<NaiveDate>::try_from(d)?` replace `Value::from(date)` and
    `NaiveDate::try_from(&v)`. A timestamp or a duration past the core's
    range is refused, where it saturated.
  - The refusal of `i64::MIN` and NaN names the null to write instead:
    `i64::MIN is the core's I64 null; write I64::NULL to store a null`.

- **Breaking: `Value<List>::iter()` yields `Value`**, where it yielded
  `Result<Value>`: drop the `?` on each item.

- **Breaking: `Value<List>::get(i)` answers `Option<Value>`, `None` past the
  end**, where it was a `Result` erring past the end. Past the end is the
  only way it fails, and every other `get` answers `None` there, as
  `slice::get` does: a vector's, a text vector's and a dict's for a missing
  key.

- **Breaking: text is written with `sym` and `string`, and read as its
  exact bytes.** `sym("A")` is a symbol and `string("A")` a string, so the
  kind of text shows at every call site; `string` also takes raw bytes. The
  core reads the empty value as its text null, so writing `sym("")` or
  `string("")` fails with an `ErrorCode::Range` error naming `Sym::NULL` or
  `Str::NULL`, which write the null. `String::try_from(&v)` fails on bytes
  that are not UTF-8, where the old reads replaced them with U+FFFD. Every
  other read keeps the bytes: a copy is a `TextBuf`, the owned twin of
  `Text` as `PathBuf` is of `Path`, whose `into_string()` gives a `String`
  or the buffer back, as `OsString::into_string` does, and `with_text` lends
  the bytes to a closure as `&Text`, with no copy, for that call alone. Both
  leave the decoding to you: `as_str()` fails on bytes that are not UTF-8,
  `as_bytes()` gives them as they are, and `to_string_lossy()` replaces
  them. Both compare, hash and order by their bytes, as `OsStr` and
  `OsString` do, so column names key a `HashSet` or a `BTreeMap`. Move each
  call:

  - `Value::sym("A")` and `Value::string("A")` are
    `Value::try_from(sym("A"))?` and `Value::try_from(string("A"))?`; a
    function that takes any value takes `sym("A")` as it is:
    `rt.set_global("x", sym("A"))?`. `Value::from(Str("A"))` is
    `Value::try_from(string("A"))?`, and the `Str<S>` wrapper is gone: `Str`
    is the string vector's marker alone, as `Sym` is the symbol vector's.
  - `Value::sym_vec(&["a", "b"])` is
    `Value::<Vector<Sym>>::try_from([sym("a"), sym("b")])?`, and
    `Value::str_vec` the same with `string`; a `Vec` or slice of them works
    too. Both answer the core's error where they panicked: a string vector
    past 4 GiB is an `ErrorCode::Range` error, and a symbol the core cannot
    intern is `ErrorCode::Oom`, where it was appended as id -1.
  - `v.as_sym()` and `v.as_string()` are `String::try_from(&v)`, which
    reads a symbol or a string atom alike and fails on a null with
    `expected sym or str, found null`; `Option::<String>::try_from(&v)`
    reads the null as `None`.
  - `get(i)` on a symbol or string vector answers
    `Result<Option<Option<TextBuf>>>`, `None` past the end and `Some(None)`
    for the empty value, where it boxed an atom; `iter()` and `for t in &v`
    yield `Option<TextBuf>`, know their length and run from both ends.
    `with_text(i, f)` lends element `i` and answers `Result<Option<R>>`.
    Both are `Err` with `ErrorCode::Oom` where the core cannot make a loaded
    symbol's text, and with `ErrorCode::Corrupt` for a string with bytes and
    no pool to hold them; the iterator panics there, as an `Iterator` has no
    `Result` to answer.
  - `column_names()` answers `Result<Vec<TextBuf>>`, where it decoded each
    name lossily into a `String`, `Err` with `ErrorCode::Oom` where it
    panicked; a `TextBuf` compares with `&str`, so
    `assert_eq!(t.column_names()?, ["a", "b"])` holds.
  - `ipc::RequestEnd::text` is a `TextBuf` of the bytes the client sent,
    where it was a `String` that replaced a byte that is not UTF-8; a log
    writes `end.text.to_string_lossy()`.

- **Breaking: an expression is plain data, built without a runtime, and a
  symbol literal compares as a value.** `col("p").gt(100)` no longer
  allocates the `100` in the engine: a literal keeps its Rust value until a
  query runs, and the query lowers the whole tree then. Building an `Expr`
  needs no runtime and never panics, and `Expr` is `Send`, `Sync`, `Debug`
  and `PartialEq`, so a query can be built at start-up or in a test and
  moved into `Runtime::scope`. `{:?}` prints it in Rayfall form:
  `col("account").eq(sym("A"))` prints `(== account (quote A))`. A symbol
  literal lowers to the core's constant form `(quote A)`, so
  `col("account").eq(sym("A"))` matches the rows whose account is `A`, where
  it failed with "'A' undefined", or compared with a column or global named
  `A`. Move each use:

  - `Expr`'s variants are private: build it with `col`, `lit`, `sym`,
    `string`, the conversions, the operators and the methods. `Expr::Call`
    is `expr::call(name, args)`, and `Expr::op` takes any iterator of
    operands.
  - `IntoExpr` is gone: every argument takes `impl Into<Expr>`. `i64`,
    `f64` and `bool`, every element newtype with its `NULL`, `sym(..)`,
    `string(..)`, `Sym::NULL`, `Str::NULL`, and a `Vec`, array or slice of
    any of them convert; an unsuffixed integer is an `i64`. Any other width
    goes through its newtype: `I32::try_from(x)?`, where `u8`, `i16`, `i32`
    and `f32` converted directly. A bare `&str` or `String`, which was a
    string literal, does not convert: write `sym("MSFT")` or
    `string("MSFT")`.
  - `lit(value)` takes anything that converts into an `Expr`, and no
    `Value`: an engine value, such as a dict from `eval`, is bound with
    `rt.set_global` and named with `col`. A literal is copied into the
    engine each time its query runs.
  - A native literal the core would read as a null, `i64::MIN`, NaN or
    empty text, makes `execute` fail with an `ErrorCode::Range` error naming
    the value, where it became a null. `I64::NULL`, `Sym::NULL` and the rest
    write a null.
  - `Expr::compile()` is gone, with no public lowered form; `{:?}` shows
    the tree. `Expr::execute()` takes the runtime token:
    `e.execute(rt)`.
  - The free aggregates move into the public `expr` module:
    `rayforce::expr::{sum, avg, count, min, max, first, last, med,
    distinct, dev, stddev}`, so a glob import of the crate no longer
    shadows `std::cmp::{min, max}`. `median` is `med`; `dev` and `stddev`
    are new. `col`, `lit` and `Expr` are there too, and only there.
  - The methods take the core's names: `std()` is `stddev()`, `median()`
    is `med()`, `deviation()` is `dev()`.
  - `order_by(cols, true)` is `order_by(cols, Order::Desc)`, and `false`
    is `Order::Asc`.
  - `agg`, `filter`, `by_expr` and `set` take `impl Into<Expr>`.

  A number works on either side of an operator: `2 * col("x")` and
  `100 - col("discount")`, for `i64`, `f64` and the numeric newtypes.
  `Select`, `Update` and `Expr` are `#[must_use]`, and so are the table
  methods that return a new table (`insert_row`, `insert_columns`,
  `upsert_columns`, `head`, `tail`, `take` and the joins): dropping one
  warns, except through `?`, where Rust does not fire the lint.

- **Breaking: each wire protocol's types live in its own module,
  `rayforce::ipc` or `rayforce::q`, and the crate root re-exports none of
  them.** A type no longer repeats its module's name. Move each name:

  - `TcpClient` is `ipc::Connection`;
  - `IpcServer` is `ipc::Server`, and `ServeIpc` is gone with
    `Poll::serve_ipc`, as the servers entry below says; `RequestEnd`, `Ended` and `By` are `ipc::RequestEnd`, `ipc::Ended` and
    `ipc::By`;
  - `QConnection` is `q::Connection` and `QListener` is `q::Listener`;
    `Subscription` and `Keepalive` are `q::Subscription` and `q::Keepalive`.

  An error that named `TcpClient` or `QConnection` names `ipc::Connection`
  or `q::Connection`. Dropping the `ipc::Server` that `serve` returns is a
  warning: it removes the guard, and the port goes on serving unguarded.

- **Breaking: each protocol has one `connect`, taking the runtime token and
  that protocol's `ConnectOptions`.**
  `ipc::Connection::connect(rt, addr, &ipc::ConnectOptions)` and
  `q::Connection::connect(rt, addr, &q::ConnectOptions)` replace
  `TcpClient::connect(host, port, user, password)`, `QConnection::connect`,
  `connect_with` and `connect_opts`. `addr` is `HOST:PORT` in one string, an
  IPv6 address in brackets (`[::1]:5000`). The core or rayforce-q
  resolves a host name as before and tries each address in turn, which is
  why `addr` is a string where a server takes `ToSocketAddrs`: resolving
  it here would hand the core one address to try. An `addr` without a host
  or a port from 1 to 65535 is refused with `ErrorCode::Domain`. The two
  options types have the same methods where the wires share a setting:
  `.credentials(user, password)`, `.connect_timeout(Duration)` and
  `.request_timeout(Duration)`; `q::ConnectOptions` adds
  `.keepalive(Keepalive)`. The default is no credentials, the protocol's
  default connect timeout, no request timeout and, on q, `Keepalive::Auto`.
  A dropped result is a warning, the fields are private, and `{:?}` shows
  the user and `<redacted>` for the password. `q::ConnectOpts` is gone. Move
  each call:

  - `TcpClient::connect(host, port, "", "")` is
    `ipc::Connection::connect(rt, &format!("{host}:{port}"), &ipc::ConnectOptions::default())`,
    and with a user and password
    `&ipc::ConnectOptions::default().credentials(user, password)`;
  - `QConnection::connect_with(host, port, user, password, ms)` and
    `connect_opts` set the same through `q::ConnectOptions`, the `ms`
    as `.connect_timeout` and `.request_timeout` both, which is what the
    one timeout bounded.

  Without credentials none are offered, so a native IPC server that requires
  them answers `access: ... server requires authentication`, where empty
  strings made it a rejected password. The connect timeout bounds the
  connect and the handshake on both protocols; a native IPC connection takes
  one now, where the core's 5 s was fixed. The request timeout is the
  deadline of every request on the connection: on native IPC each `execute`
  and `send` without a `_timeout` of its own, where they waited as long as
  the server took; on q every request, a `q::Subscription`'s included, which
  the one q timeout bounded before. A zero timeout is refused with
  `ErrorCode::Range` on both protocols, where q refused it with
  `ErrorCode::Other` and native IPC could not take one, and so is a zero
  keepalive budget; a value under 1 ms rounds up and one past `i32::MAX` ms
  is refused with `ErrorCode::Range`. Native IPC has no keepalive setting:
  the core's public API has none for its own client
  (RayforceDB/rayforce#2602). A password holding a NUL is refused with
  `ErrorCode::Domain` as before, but no longer carries the `NulError` as its
  source, whose `Debug` printed the whole password.

- **Breaking: `q::encode` takes the message type.**
  `q::encode(&msg, MsgType::Async)` stamps the header's message-type byte,
  where `encode(&msg)` stamped every frame sync and a publisher patched byte
  1 by hand. `MsgType` has `Async`, `Sync` and `Response`, the q wire's three
  kinds; `q::encode(&msg)` is `q::encode(&msg, MsgType::Sync)`.

- **Breaking: the event-loop handles carry no lifetime.** `Poll` is
  `Clone`, a second handle to the same loop, and still `!Send`.
  `q::Subscription`, `q::Listener` and `ipc::Server` keep a clone of the `Poll` they were made from, where they borrowed it, so
  a struct can hold a `Poll` and a `Subscription` side by side, and a
  `thread_local!` can keep a `Subscription` without `Box::leak`. Drop the
  lifetime argument: `Subscription<'_>` is `Subscription`, and likewise
  `Listener` and `Server`. As before, the runtime's
  teardown closes the loop whatever handles exist, and from then on every
  call that would reach the loop is refused, naming itself.

  `Poll::run_for` takes a `Duration` and returns `Result<()>`:
  `run_for(200)` is `run_for(Duration::from_millis(200))`. A slice under
  1 ms rounds up, and one past `i32::MAX` ms is refused with
  `ErrorCode::Range`. `Duration::ZERO` is one pass that waits for nothing,
  handling the events ready and the timers due, as `run_for(0)` was. A
  negative slice blocked until `Poll::exit`; both are gone, with the exit
  code `run_for` returned. `q::Listener::selector_id` is gone too: no
  public call takes the id.

  `Clock`, `Monotonic` and `ServeIpc::clock` are gone from the public
  API: a server measures its budget and each `RequestEnd::duration` on the
  monotonic clock. The injectable clock was a test seam; it stays inside the
  crate until the core enforces a request budget itself, and then goes.

  `ipc::Ended`, `ipc::By`, `ipc::RequestEnd` and `q::Keepalive` are
  `#[non_exhaustive]`, so a later outcome, cause or keepalive mode is not a
  breaking change: a `match` on one from outside the crate needs a `_` arm,
  and code outside the crate builds a `RequestEnd` with `RequestEnd::new`,
  under *Added*; its fields stay public to read. `Ended` and `By` implement
  `Hash`, so outcomes count in a map.

- **The reads on the IPC and q handles are `#[must_use]`.**
  `Poll::is_current`, `q::Subscription::is_alive`, `q::Listener::local_addr`,
  `ipc::Server::local_addr`, `ipc::Server::drain`, and `keys` and `values` on
  `Value<q::KeyedTable>` warn when their answer is dropped, where nothing
  warned. A dropped `drain` loses the request ends it took.

- **Breaking: a lambda is `Value<Lambda>`, called with plain Rust
  arguments, and `Fn` is gone.** Importing `rayforce::Fn` hid the prelude's
  `Fn` trait, so an `F: Fn()` bound in that file failed. A lambda comes only
  from evaluation and is typed with `try_into`, as every kind is; a value of
  another kind is refused with `ErrorCode::Type`, naming it. Move each use:

  - `Fn::new(src)` is `rt.eval(src)?.try_into()?`, `Fn::from_value(v)` is
    `v.try_into()?`, and `Fn::from_global(name)` is
    `rt.get_global(name)?.try_into()?`. The check that
    source is a `(fn ...)` form is gone with `new`.
  - `call` and `apply` take a tuple of up to 8, an array, a `Vec` or a slice,
    `()` for none: `add.call(&[Value::i64(10), Value::i64(32)])` is
    `add.call((10i64, 32i64))`, and `add.apply((col("a"), 1i64))` mixes a
    column and a number. A `call` argument is anything a function that takes
    any value takes; an `apply` argument is anything that converts into an
    `Expr`, and no `Value`.
  - `as_value()` is `as_any()`, as on every kind.
  - `source()` and `meta()` are gone. A lambda prints as the core prints it,
    `lambda`, where `Display` printed the source; keep the source in your
    own `String`.

  `call` quotes every argument, so a symbol reaches the lambda as a symbol,
  where it was looked up as a name and failed with "'A' undefined", and a
  list as a list, where it ran as a call. `call((i64::MIN,))` is refused
  with `ErrorCode::Range` before the lambda runs. A wrong argument count is
  the core's `ErrorCode::Domain` error, from `call` or from the query's
  `execute`.

  `apply` binds one generated global per lambda object, however many
  handles, clones and conversions refer to it, where each `Fn` value bound
  its own and none was ever removed. The global is removed when the last
  handle drops or, when the engine still refers to the lambda then, as a
  list element or under another global, by the first `apply` after the
  engine lets go. `apply` never takes a generated name already bound, and
  never removes a global it did not bind. An `Expr` whose lambda was freed,
  or run in another scope, fails with `ErrorCode::Name`. The core never
  frees an interned symbol, so each generated name stays in its symbol
  table: applying a fresh lambda object per request grows that table by one
  entry per object.

- **Breaking: no time feature is on by default, where `chrono` was.** std's
  `SystemTime` and `Duration` convert with no feature, and a time library is
  one a project asks for: code that uses the chrono conversions adds
  `features = ["chrono"]` to its `rayforce` dependency, and jiff's
  `features = ["jiff"]`. Either feature builds alone, and both build
  together.

- **Breaking: `column(name)` refuses a name the table lacks with
  `ErrorCode::Name`**, where it was `ErrorCode::Other`, and interns nothing
  to find out, where it interned the name. `rt.get_global(name)` refuses an
  unbound name with `ErrorCode::Name` too, so either types its answer in one
  line: `t.column(name)?.try_into()?`. `Value<Dict>::get` answers `Ok(None)`
  for a missing key.

- **Breaking: a keyed table from a q peer is `Value<q::KeyedTable>`, and
  `attrs()` is gone.** `keys()` and `values()` give its key and value
  tables. It does not narrow to `Value<List>`, which refuses it with
  `expected LIST, found keyed table`. `decode_response_cols` keeps a keyed
  table keyed when it converts a text column of the value table, where it
  returned a plain list of the two tables.

- **Breaking: `Debug` prints the kind, the type, the length and at most 80
  characters of the text**: `Value<Vector<I64>>(I64, len 3, "[1 2 3]")`,
  `Value(i64, "7")`. A million-row table stays one short line.

- **A type mismatch names what it found as `Type` prints it.** The untyped
  null reads `expected i64, found null`, where it read `found type 126`,
  and a builtin reads `found ?`.

- **Breaking: engine calls that hold no handle take the runtime token.**
  Each is a method on `Runtime` or takes an `rt: &Runtime` argument, and
  `&Runtime` cannot reach another thread, so calling one from a thread
  spawned inside the scope is a compile error where it was a panic at run
  time. Move each call:

  - `eval(src)`, `eval_value(ast)` and `set_global(name, v)` to
    `rt.eval(src)`, `rt.eval_value(ast)` and `rt.set_global(name, v)`;
  - `get_global(name)` to `rt.get_global(name)`, which refuses an unbound
    name with `ErrorCode::Name` where it was `ErrorCode::Other`;
  - `env::bind_vary::<H>(name)` and `env::bind_unary::<H>(name)` to
    `rt.bind_vary::<H>(name)` and `rt.bind_unary::<H>(name)`;
  - `Poll::install()` to `rt.poll()`;
  - `q::decode_response(msg)` and `q::decode_response_cols(msg, cols)` to
    `q::decode_response(rt, msg)` and `q::decode_response_cols(rt, msg,
    cols)`, and `Value::deserialize(bytes)` to
    `Value::deserialize(rt, bytes)`, so decoding on the thread that read the
    socket fails to compile;
  - `load` on `Csv`, `Splayed` and `Parted`, the table loaders, takes `rt`
    first.

  The free functions are gone, and so is `on_runtime_thread()`, with
  nothing in its place. A Native handler receives the token and its
  arguments as a slice: `VaryFn::call(rt: &Runtime, args: &[Value])` and
  `UnaryFn::call(rt: &Runtime, arg: Value)`, each answering
  `Result<Value>`. `env::Args` is gone; match on the slice, and clone an
  argument to keep it.

  A value constructor such as `Value::try_from(42)` takes no token and
  still panics on a thread with no live runtime, and so do
  `Value::serialize` and `Value::frame_len`, since `Value::null()` is made
  with no runtime (#79). That rule is stated once, on `Runtime`, and every
  function that can panic by it links there from a `# Panics` section.

- **Breaking: `RayError` is now `Error`, one opaque type shaped like
  `std::io::Error`.** Its fields are private: read the code with
  `err.code()`, the text with `Display`, and a wrapped error with
  `err.get_ref()` (`get_mut()`, `into_inner()`). `Display` is one line,
  `<code>: <message>`, where the code is `ErrorCode::as_str()`: the core's
  own word (`type`, `io`, `reserve` for `ErrorCode::Reserved`, and `error`
  for `ErrorCode::Other`), or `busy` for `ErrorCode::Busy`, which the core
  has no code for. An error the bindings raised printed
  `rayforce error: ...` before. `code_str` is gone; use
  `err.code().as_str()`. `Error` is no longer `Clone` or `PartialEq`, as
  `std::io::Error` is neither: compare `err.code()`s. `ErrorCode` gains
  `Hash` and `Display`. `Error::new(code, cause)` and `Error::other(cause)`
  build one from a message or from an error of your own, which `get_ref()`
  then returns, so your error leaves a `Runtime::scope` closure with its
  cause intact. As with `std::io::Error`, `source()` is the wrapped error's
  own source, not the wrapped error, whose text `Display` already prints, so
  a report that walks `source()` (anyhow's `{:#}`) prints each cause once.
  The compiler does not flag code that downcasts the wrapped error through
  `source()`: `e.source().and_then(|s| s.downcast_ref::<io::Error>())` still
  compiles but no longer finds the wrapped error. Write
  `e.get_ref().and_then(|s| s.downcast_ref::<io::Error>())` instead.
  `Result<T, E = Error>` takes another error type.

  Errors the bindings raise carry the core code that names the failure,
  where most carried `ErrorCode::Other`. Match on the new code where you
  matched `ErrorCode::Other`:

  - a value of the wrong kind or element type (`i64::try_from(&v)` on a
    symbol, `try_into` a kind the value is not, such as `Value<Table>` from
    a dict or `Value<Lambda>` from a number, and `Value::table` given a
    column that is no vector or list) gives `ErrorCode::Type`. Its text
    names what was expected and what was found, and a failed check allocates
    nothing, so trying one kind after another is cheap;
  - an index or count out of bounds (`set`, `column_at`, a chrono date,
    time or timestamp past chrono's range, a q timeout or keepalive past
    `i32::MAX` ms, more q column names than an `i32` counts) gives
    `ErrorCode::Range`;
  - text holding an interior NUL byte (`eval` source, a bound function's
    name, a host, user, password or q column name) gives
    `ErrorCode::Domain`, wrapping the `NulError`, except for a password;
  - a value q's wire cannot carry, such as a lambda, gives
    `ErrorCode::Domain` from `q::encode` and `q::Connection::send`, as from
    `q::Subscription::send`;
  - a q message that does not decode gives `ErrorCode::Domain`, from
    `q::decode_response`, `q::decode_response_cols` and a `q::Connection`
    reply, whatever the cause;
  - the scope's thread or the `serve_ipc` watcher thread failing to start
    still gives `ErrorCode::Other`, now wrapping the OS error.

  A closed event loop still refuses with `ErrorCode::Other` and a message
  naming the refusing call.

  A failed connect carries a code a caller can match, where every one
  carried `ErrorCode::Other`. `ipc::Connection::connect` gives
  `ErrorCode::Io` for a refused connection, a timeout, a socket error
  (wrapping the OS error), a handshake cut short, a handshake reply it does
  not know, a transport policy refusal and a failed upgrade;
  `ErrorCode::Access` for a missing or rejected password;
  `ErrorCode::Version` for another wire version; `ErrorCode::Range` for a
  `user:password` past 254 bytes; and
  `ErrorCode::Limit` when the core runs out of memory or connections.
  `q::Connection::connect` gives `ErrorCode::Io` for a socket failure or a
  timeout, and `ErrorCode::Access` for a failed login, which rayforce-q also
  reports for a peer that hangs up during it. Match on `ErrorCode::Io` where
  you matched `ErrorCode::Other` for a refused or timed-out connect, and on
  `ErrorCode::Access` for a rejected password. `q::Connection::execute`'s
  move to `ErrorCode::Io` is under #89, below.

  Each `ErrorCode::Io` failure of the link carries a `std::io::Error` as its
  cause, which `Error::get_ref` returns, so a retry tells a refusal from a
  timeout by its `std::io::ErrorKind`, not by the text: `ConnectionRefused`,
  `TimedOut`, `ConnectionAborted` for a handshake cut short, `InvalidData`
  for a handshake reply it does not know, `Unsupported` for a transport
  policy refusal, `Other` for a failed upgrade, and the OS error's own kind
  for a socket error. A q connect gets `Other` for a host that does not
  resolve, and, with a connect timeout set, for a refusal, as rayforce-q
  keeps no OS error then. The ipc messages read as before, but for a
  handshake reply the client does not know, which reads `unexpected
  handshake reply` where it read `handshake cut short`. A q one gains a
  colon after the address, `Q: connect to host:5010: timed out`, and a
  refused or failed socket ends with the OS error's text, where 1.x printed
  `connection failed`.

- **Breaking: an IPC server's request log is opt-in and capped.**
  `ipc::ServeOptions::request_log(cap)` keeps the ends of the last `cap`
  requests for `Server::drain`, and `Server::dropped()` counts the ends
  pushed out unread since the server started. It is off by default, and 0
  turns it off: the server then keeps no end, formats no request's text and
  copies no error's message. The 1.x log grew until drained, so a server
  that never drained held every request's text. A request sent as other
  than a string keeps its display form as its text, whole, where `{}` cuts
  a long vector, list or table short, so the end holds its formatted size
  and the loop's thread formats it after the request, outside its budget.
  The q wire has no request log.

- **`RequestEnd::error()` gives the error a failed request ended with**,
  its code and the core's message, where the end kept the code alone. For an
  ASYNC request it is the only record: the core frees the error
  (RayforceDB/rayforce#1962). It is the core's copy: `ErrorCode::Other`
  and `ErrorCode::Busy` read back as `ErrorCode::Domain`, the message holds
  at most 255 bytes, and a cause is gone. A request the loop runs nested in
  another has no end of its own, so its error is not recorded.

- **Breaking: a `Runtime::scope` called while another thread's runs fails
  with `ErrorCode::Busy`, a new code**, where it was `ErrorCode::Other`, the
  code a nested scope keeps. The core permits one live runtime per process,
  so the second caller meets a busy runtime, not a bug, and its closure does
  not run. A retry once the other scope ends gets the runtime; a thread that
  scope waits on, as by `join`, never does, so a retry loop bounds its
  tries. Or send the work to one long-lived scope. A nested scope cannot
  succeed however often it is retried, and stays `Other`. `ErrorCode::Limit`
  names the core's own limits: a size, a depth or a count of connections,
  and for a connect also out of memory, which the core reports with the
  same code as a poll that takes no more connections.

- **Breaking: `Runtime::scope` runs its closure on a thread of its own, and
  returns once that thread and its runtime are gone (#78).** The signature is
  the same, but code that leaned on the calling thread breaks two ways. The
  closure no longer sees the calling thread's thread-locals, a tracing span
  for one. And a reentrant lock the caller holds is no longer reentrant from
  the closure. Hold `io::stdout().lock()` across the call and `println!`
  inside, and the scope hangs. Each scope costs one thread start, about
  20 µs. The thread's stack is the size the process stack limit gives the
  main thread, up to 1 GiB. `RUST_MIN_STACK`, when set to a number, sizes it
  instead, and an unlimited limit gives Rust's default, 2 MiB. Teardown
  closes the event loop first, when the closure returns or unwinds, so
  `.ipc.on.close` hooks run with everything alive; then drops the thread's
  thread-locals; then destroys the runtime. From the moment the loop closes,
  `Poll`'s methods return errors, `rt.poll()` and
  `ipc::Connection::connect` refuse, a kept `ipc::Connection` refuses to
  send, a close hook's send included, and dropping one leaves the
  connections alone. Each refusal names the API that refused.

- **Breaking: an `ipc::Connection` or `q::Subscription` whose connection is
  gone fails with `ErrorCode::Io`, where it failed with `ErrorCode::Other`
  or `ErrorCode::Domain` (#86).** After a send timed out, or the server went
  away mid-exchange, every later call on an `ipc::Connection` gave a
  `binding` error, and so did `q::Subscription::send` once its q peer hung
  up. A `q::Subscription::send` that timed out gave `ErrorCode::Domain`,
  with the code string `timeout`. All now give the `ErrorCode::Io` error the
  core gives a send on a closed connection. Match on `ErrorCode::Io` where
  you matched `ErrorCode::Other` or `ErrorCode::Domain` for a send timeout
  and a server going away. A closed event loop still refuses with
  `ErrorCode::Other`, and `Subscription::send` and `Subscription::execute`
  now each name themselves there, where they said the subscription was
  closed.

- **Breaking: `q::Connection::execute` fails with `ErrorCode::Io` when its
  q server goes away, its timeout runs out or its reply is not a well-formed
  response frame, where it failed with `ErrorCode::Other` (#89).** It called
  rayforce-q's `q_send`, which returns the same null for a failed send or
  receive as for a message it cannot encode or a reply it cannot decode. It
  now calls `q_encode`, `q_exchange` and `q_decode` itself, as `q.h`
  suggests for bindings, so a failed exchange gives `ErrorCode::Io`, as an
  `ipc::Connection` and a `q::Subscription` do (#86). The exchange shuts the
  socket, so every later call on that connection fails with `ErrorCode::Io`
  too. Match on `ErrorCode::Io` where you matched `ErrorCode::Other` for a q
  server going away or a timeout. A reply that is not a well-formed response
  frame, such as an async message the server pushed or a body of 2 GiB or
  more, is a failed exchange too: it gives `ErrorCode::Io` where it gave
  `ErrorCode::Other`, and may come back on a new connection. A reply that
  arrives whole but cannot be decoded no longer shuts the connection, so the
  next call works. A message that cannot be encoded fails with
  `ErrorCode::Domain`, as it does on a `q::Subscription`. A server's own
  error, such as `'io`, leaves the connection open, so `ErrorCode::Io` alone
  does not mean it is shut.

- **`rayforce` builds for Linux and macOS only (#78).** A handle kept in a
  `thread_local!` is safe because the scope's thread drops its thread-locals
  newest first, the runtime last. `std` leaves that order unspecified. glibc
  keeps it, and on musl and macOS `std`'s own destructor list does. Other
  targets failed to build before as well, in the C build. Now the crate
  refuses them itself, with an error that names the assumption. No build
  that worked breaks.

- **Breaking: a `serve_ipc` hook the embedding calls itself is no longer
  budgeted, and has no `RequestEnd` (#92).** The guard budgeted every call
  of `.ipc.on.sync` or `.ipc.on.async`, a call from the embedding's own
  eval, a timer or a handler on the Q wire included, and reported each in
  `drain`. Its cancel is now the one a client's cancel byte raises, which
  only an IPC request answers to, so the guard budgets and reports IPC
  requests alone. A hook the embedding calls itself runs to its end and has
  no `RequestEnd`. Code that relied on the budget to stop such a call, or
  counted its end in `drain`, has to bound and record it itself.

- **Breaking: `Value::dict` returns `Result<Value<Dict>>`, and no longer
  panics on input the caller controls.** Keys and values of different
  lengths, or a side that is not a vector or a list, panicked with "failed
  to build dict". They now return the core's error, with
  `ErrorCode::Domain`, as `Value::table` returns an error rather than
  panicking. Add `?` or
  `.unwrap()` where you call it.

- **Breaking: `Value::typed_null` builds the typed null it is asked for, and
  returns `Result<Value>`.** It passed the positive type code its docs ask
  for to the core, which takes only the negative atom tag, and panicked on
  the refusal, so every call panicked. It now takes an `Elem`, so only an
  atom type can be asked for (see the `Type` and `Elem` entry), and fails
  only when the core cannot build the atom. No call could succeed before,
  so only the build breaks: add `?` or `.unwrap()` where you call it.

- **Breaking: `head(n)` and `tail(n)` stop at the row count.** They answer
  at most the table's rows, as `Iterator::take` does: `head(5)` of a 3-row
  table has 3 rows, and `head(2)` of an empty table has none. They passed
  `n` to the core's `take`, which cycles, so `head(5)` repeated rows 1 and
  2, and an empty table answered `n` rows. A count past `i64::MAX` now
  answers every row, where it was an `ErrorCode::Range` error. `take(n)` is
  unchanged and still cycles; code that relied on `head` or `tail` cycling
  calls `take` with the count as an `i64`, negated for the last rows.

- **Breaking: `Operation::Timestamp` is removed.** It named `timestamp`,
  which the core does not define, so every expression using it failed when
  it ran with `ErrorCode::Name`. The core makes a timestamp with a cast:
  `Expr::op(Operation::As, [lit(sym("timestamp")), x])`, the Rayfall
  `(as 'timestamp x)`.

- **The `lambda_demo` example is gone.** The functions page of the guide
  runs each case it showed as a doctest: a call on a number, on a vector
  and with two arguments, and `apply` in a query and inside `sum`.

- **The crate wipes its copies of a connect password.** `ipc::ConnectOptions`
  and `q::ConnectOptions`, their clones and the copy `connect` makes for the
  C call zero the password before freeing it, where they left it in freed
  memory. The core's and rayforce-q's own login buffers still keep it
  (RayforceDB/rayforce#2589, RayforceDB/rayforce-q#79).

- **Breaking: a keepalive budget of 65,536 s or more is refused with
  `ErrorCode::Range`.** Linux refuses the idle time it implies and the core
  ignores that, so the first probe silently waited the system's own, two
  hours by default (RayforceDB/rayforce#2587).

- **Breaking: `Splayed`'s `save` and `load` refuse a path the core
  cannot hold with `ErrorCode::Range`, naming its length and the limit.** An
  empty path or one of 1024 bytes or more failed as
  `type: expects a string dir path`, a save's dir with no room for
  `/<column>.tmp` failed as `the save failed`, and an over-long symbol file
  path was dropped silently, so a load reported no symbol file
  (RayforceDB/rayforce#2588).

- **Breaking: a server is served per wire, on the address it is given.**
  `poll.ipc().serve(addr, &ipc::ServeOptions)` and
  `poll.q().serve(addr, &q::ServeOptions)` replace
  `Poll::serve_ipc(port).budget(d).start()` and `Poll::serve_q(port)`, and
  `ipc::ServerBuilder` is gone. `addr` is what std's `TcpListener::bind`
  takes, tried the same way, so a server binds the interface it names, where
  both bound every interface. `ipc::Server::local_addr` and
  `q::Listener::local_addr` replace `port`, and report the port the kernel
  picked when given 0. Move each call:

  - `poll.serve_ipc(port).budget(d).start()?` is
    `poll.ipc().serve(("0.0.0.0", port), &ipc::ServeOptions::default().budget(d))?`,
    or `("127.0.0.1", port)` for this host alone;
  - `poll.serve_q(port)?` is
    `poll.q().serve(("0.0.0.0", port), &q::ServeOptions::default())?`.

  Native IPC takes port 0, where `start` refused it with `ErrorCode::Other`.
  The q listener still refuses it, now with `ErrorCode::Nyi`
  (RayforceDB/rayforce-q#80), and both refuse IPv6 with `ErrorCode::Nyi`
  (RayforceDB/rayforce#2600). A port the q listener cannot bind is
  `ErrorCode::Io`, where it was `ErrorCode::Other`.

- **Breaking: a server takes a password, and read-only moves onto it.**
  `ServeOptions::password` and `ServeOptions::read_only`, on both wires,
  replace `Poll::set_restricted` and the raw `ray_poll_auth_set` the docs
  pointed to, which `serve` now calls. The core keeps one password and one
  read-only flag per runtime, for every server on both wires, so the first
  server sets them and a later one that asks for another password or
  read-only setting is refused with `ErrorCode::Nyi`
  (RayforceDB/rayforce#2601), where a second `ray_poll_auth_set` silently
  re-keyed the servers already running. A password that is empty or holds a
  NUL is refused with `ErrorCode::Domain`, and one past 253 bytes with
  `ErrorCode::Range`, before anything listens. The options are plain data:
  `Clone`, and `{:?}` shows `<redacted>` for the password, whose copies the
  crate wipes. `poll.set_restricted(true)?` before `serve_q(port)` is
  `poll.q().serve(addr, &q::ServeOptions::default().read_only(true))?`; a
  runtime that restricted only its outbound connections sets `read_only` on
  their `ConnectOptions`, as the next entry says.

- **`ipc::ConnectOptions::read_only` and `q::ConnectOptions::read_only` run
  what the peer pushes read-only**, which protects a program that only
  connects out from its peer, as `Poll::set_restricted` did, and is the
  connection's own: the runtime's servers and other connections keep
  theirs. The core keeps one flag per runtime and each connection copies it
  when it is made, a q connection at `attach`, so the setting is applied
  for that moment and the flag found put back. A connection that does not
  ask takes the runtime's setting, as before.

- **Breaking: a zero `send_timeout`, `execute_timeout` or server budget is
  refused with `ErrorCode::Range`**, as a zero connect or request timeout
  is, where it was `ErrorCode::Other`.

- **Breaking: a q message that does not decode is `ErrorCode::Domain`,
  whatever the cause.** `q::decode_response`, `q::decode_response_cols` and
  a `q::Connection` reply refuse a message that is not a whole little-endian
  response, an empty body, one that does not decompress or has bytes left
  over, and a column named twice with `ErrorCode::Domain`, as they did a
  body the decoder cannot read and a column the table lacks, where those
  gave `ErrorCode::Other`. More column names than an `i32` counts stays
  `ErrorCode::Range`.

- **Breaking: a handler's sync send on a subscription whose send is waiting
  is refused with `ErrorCode::Domain`.** It failed with `ErrorCode::Io`
  while the connection stayed open, which read as a connection gone. Nothing
  is sent, and the waiting send still gets its answer. A handler the poll
  dispatches outside any send can send sync, as before.

- **An IPC server that fails to start leaves nothing bound.** When the
  listener or the hooks failed, `.serve.guard`, the native function the
  hooks call, stayed bound; it is removed with the hooks now.

- **Breaking: `Value::table` and `Value::table_from` refuse columns of
  different lengths, and `table_from` names and columns of different
  counts, with `ErrorCode::Domain`**, the code the core's own `table`
  gives, where it gave `ErrorCode::Other`. Match on `ErrorCode::Domain`
  where you matched `ErrorCode::Other`. `Value::table` takes arrays, so a
  count that differs there does not compile.

- **Breaking: binding a handler takes the names `set_global` takes.**
  `bind_vary` and `bind_unary` refuse a name under `.`, the system
  namespaces, with `ErrorCode::Reserved`, as `set_global` does, the five
  `.ipc.on.*` connection hooks excepted; they bound it. The empty name is
  refused with `ErrorCode::Domain` by all four of `bind_vary`,
  `bind_unary`, `set_global` and `get_global`, where the binders refused it
  with `ErrorCode::Other` and `set_global` bound a global to it.

- **Breaking: running out of memory is an error, not a panic, wherever a
  function answers a `Result`.** A query's `execute`, `Expr::execute`,
  `insert_row`, `insert_columns`, `upsert_columns`, `head`, `tail`,
  `take`, the joins, `Lambda::call`, `execute` on a native or q
  connection and the file functions panicked when the core
  could not allocate the form, the path or the atom they build; they
  answer `ErrorCode::Oom`. `column_names()` answers
  `Result<Vec<TextBuf>>` for the same reason. What still panics on it is
  what has no `Result` to answer, as `Vec` does: `From` and `FromIterator`,
  `Extend`, `with_capacity` and the iterators. An out-of-memory error
  without a message from the core names no operation, so making it
  allocates nothing: a failed `push` that printed `oom: push` prints `oom`.

- **Breaking: `insert_row` and `insert_columns` refuse values that would
  give the table's columns different row counts with `ErrorCode::Length`,
  the table unchanged.** The core appended each value as it was, so the
  table's columns disagreed on its row count, and a later `select` with a
  filter failed with `ErrorCode::Length` or a sum read past a column's end;
  the docs said the core padded the short ones. `insert_row` given a vector
  of two beside one of one did it, and so did `insert_columns` given a list
  for a list column, which the core boxes as one cell whatever its length.
  The check reads the table the core built, and goes once the core refuses
  them (RayforceDB/rayforce#2606). `insert_row`, `insert_columns` and
  `upsert_columns` also refuse another count of values than the table has
  columns with `ErrorCode::Length`, before the core sees them, where the
  core answered `ErrorCode::Domain`: the compiler cannot see a table's
  width, so the count is checked when the call runs.

- **Breaking: `Value::table` takes arrays, and the compiler checks that
  names and columns are as many.** `Value::table(["sym", "px"], [a, b])`
  takes `[S; N]` names and `[C; N]` columns, each column by the argument
  rule, so columns of one type go in as they are, a native `Vec<f64>` or
  `Vec<i64>` included, and two names with three columns do not compile.
  `table! { "sym" => syms, "px" => pxs }` writes each name beside its
  column and takes columns of mixed types; like `row!`, it converts each
  column with `Value::try_from(x)?`, whose `?` returns from the function it
  is written in. `Value::table_from(&names, &cols)` takes slices or `Vec`s
  and checks the count when it runs, with `ErrorCode::Domain`. It is the
  simpler way to zero columns, which state the name type, as neither
  `Value::table([], [])` nor `Value::table_from(&[], [])` can infer it:
  `Value::table_from::<&str>(&[], [])`. A table's `column_names()` feed it
  through `as_str()?`. Nothing caps a table's width.

- **Breaking: a row and its columns are arrays of `Value`, built with
  `row!` and `columns!`; a dict's key takes any value.** `insert_row`,
  `insert_columns` and `upsert_columns` take `impl AsRef<[Value]>`: an
  array, a slice or a `Vec` of `Value`, owned or borrowed, with no width
  cap, so a table of 90 columns takes a row as one of 2.
  `row![sym("AAPL"), 189.5, 100_i64]` builds the row from values of mixed
  types, and `columns![syms, pxs]` the columns, a native `Vec<f64>` or
  `Vec<i64>` included. Each macro converts every argument with
  `Value::try_from(x)?`: the `?` returns from the function the macro is
  written in, which must return a `Result` whose error converts from
  `rayforce::Error`, and a NaN or an `i64::MIN`, the core's nulls, makes it
  return `ErrorCode::Range`. `Value<Dict>::get` takes its key by the
  argument rule, as `Value::dict` takes its keys, so `d.get(sym("a"))`
  needs no `Value` built first and `d.get(&key)` still compiles for a
  named `key`. A key built in the call, `&x.try_into()?` or `&x.into()`,
  no longer infers: pass `x` itself. A lambda's
  `call` and `apply` take `&[T; N]` and `&Vec<T>` too.

- **Breaking: `set_null(i)` takes no flag.** `set_null(i, false)` did
  nothing, the core's documented no-op, as the core cannot know the value
  a null replaced, so the flag offered a call that could not work. Clear a
  null by writing the element with `set(i, value)`.

- **`Time::try_from(NaiveTime)` refuses a chrono leap second with
  `ErrorCode::Range`.** chrono writes one as a nanosecond count of a
  billion or more, which became a millisecond past the day's last:
  23:59:60.500 was stored as 24:00:00.500, which no time of day reads
  back. Its docs said the conversion never fails.

- **Breaking: `Value::table` refuses an empty or repeated column name, and
  `Value::dict` a repeated key, with `ErrorCode::Domain`.** The core kept
  them: a read found the first column or key of a name, `update` wrote
  every column of it and `concat` replaced only the first key, and an empty
  name has no literal to read it by. Keys are equal by the core's own rule,
  as `distinct` judges them, so two nulls are a repeat. The checks go once
  the core refuses them (RayforceDB/rayforce#2607).

- **Breaking: the `Select` and `Update` builders refuse a column name given
  twice, or one of the query's clause words (`from`, `where`, `by`, `take`,
  `asc`, `desc`, `nearest`), with `ErrorCode::Domain`.** Two projections of
  one name gave two columns of that name, and the core skipped a column
  named for a clause, or read it as that clause.

- **Breaking: a Native handler can fail.** `VaryFn::call` and
  `UnaryFn::call` answer `Result<Value>`, and an `Err` is raised in the
  core with its code and message: the Rayfall caller sees it, `try`
  catches it, and `rt.eval` returns it. A handler had no way to fail but
  to answer a value the caller could not tell from a reply. A panic in a
  handler is still caught, and now fails the call with an error naming the
  handler and the panic's message, where it answered the null with a line
  on stderr. A panic payload whose own `Drop` panics is caught as it drops,
  where that second panic aborted the process at the C boundary. Wrap the
  old body in `Ok(…)`.

- **`collect` and `extend` of a fixed-width vector append 256 elements at a
  time.** They gather the elements in a chunk on the stack and hand each
  chunk to the core in one append, where `extend` called the core once per
  element and `collect` first copied the whole iterator into a `Vec`. On
  100,000 `I64`s, `extend` takes about a sixth of the time, and `collect`
  of a million takes no memory from Rust's allocator, where it took 8 MB.
  A panic in the iterator leaves the vector valid, holding the chunks
  appended before it; up to 255 elements yielded last are lost, where
  every one yielded before the panic was kept. The core's raw append
  leaves its null flag to the caller, so each chunk that holds a null
  raises it (RayforceDB/rayforce#2594).

- **Breaking (`rayforce-sys`): the core's private symbols move to
  `rayforce_sys::unstable`.** The crate root held the public header's
  bindings and the private ones side by side, so nothing told a caller
  which carried a promise. `unstable` holds what no public header
  declares; the core may rename, remove or change any of it in any
  release. The `RAY_FN_*` attributes are generated from the core's header,
  where they were a hand copy that lacked `RAY_FN_ROWWISE`. The root's
  `ray_runtime_s`, `ray_poll` and `ray_file_map_s` are incomplete, as the
  public header declares them, where 1.x completed each as a `Copy`
  struct.

### Fixed

- **A `select` whose every projection was a two-operand `min` or `max`
  returned one row; it returns one per row.** The builder cut a select of
  aggregates alone to its first row, and counted `min` and `max` among
  them, though with two operands each is element-wise:
  `Expr::op(Operation::Min, [col("a"), col("b")])` gave the minimum of the
  first row only. The cut is gone; the core already answers one row for a
  select of aggregates.

- **`rayforce_sys::RAY_VERSION_MAJOR`, `_MINOR`, `_PATCH` and
  `RAY_VERSION_NUMBER` carry the core's version, where they read 0.** The
  core's header falls back to 0.0.0 unless the version is defined before
  it, as the core's `make lib` defines it, and bindgen read the header
  without it. For a core built from `RAYFORCE_SRC` they are the version
  that checkout's Makefile stamps.

- **An error from the core carries its own message.** The crate read the
  message the thread's last error left, not the one the error was made
  with. An error read after another was made took the later one's text, and
  the core's out-of-memory error, which has no message, took whatever an
  unrelated earlier error said. Each error now reads the message it holds.

- **`pmap` calls a bound handler as `map` does, whatever its name (#114).**
  The core picks the functions its parallel map runs on worker threads by
  the name stored in the function object, and a handler took the name it
  was bound under, so one bound as `upper` or `reverse` passed for the core's
  builtin. It then ran beside the map's worker threads while they changed
  reference counts, which is unsound, and could run twice for an element. A
  handler's function object is now named with a leading `.`, which the
  parallel map never runs on its workers; the global keeps the name you
  bound. Where the core prints the function itself, it shows the `.`: the
  value of `upper` displays as `<.upper>`, and a call with the wrong number
  of arguments fails with `.upper: takes 1 argument, got 2`. The core keeps
  13 bytes of that name, so a longer one shows a byte shorter. This is a
  workaround until the core decides by the function
  (RayforceDB/rayforce#2577), and it goes with the core update (#89).

- **`set_global`, `get_global`, `bind_vary`, `bind_unary`, `Value::table`
  and the queries fail with `ErrorCode::Oom` when the core cannot intern a
  name**, where they passed the core's failure, -1, on as a symbol id: a
  table's column name, and a column or function a query names.

- **Reading a symbol from a loaded column fails with `ErrorCode::Oom` when
  the core cannot map its symbols, where it answered a wrong symbol.** A
  column loaded from disk numbers its symbols in its own file, and the core
  builds the table that maps them to the process's symbols on first use.
  When that build failed, out of memory, a read (1.x `Value::get`) took the
  file's number as the process's own and boxed whatever symbol had that
  number.

- **A splayed save no longer keeps a reference to the table it saves.** The
  core answers a successful save with the table, retained, and the method
  dropped that answer without releasing it, so the table and its columns
  stayed on the heap until the runtime ended.

- **A CSV save no longer leaks a value on every call.** The core
  answers a successful write with a fresh `0` atom, which the method dropped
  without releasing, so each write kept one block on the heap until the
  runtime ended.

- **Reading an element of a string vector no longer rewrites bytes that are
  not UTF-8.** `Value::get` on a string vector copied the element through
  `String::from_utf8_lossy`, so each invalid sequence came back as U+FFFD,
  and a string read from an IPC peer, a file or `Value::deserialize` changed
  silently on its way through. A read now gives the stored bytes exactly.

- **A request `serve_ipc` serves is evaluated from the bytes its client
  sent.** The hook decoded the source text lossily before handing it to the
  core, so a string literal holding bytes that are not UTF-8 was evaluated
  with U+FFFD in their place: `(count "a\xffb")` answered 5, not 3.

- **Cloning a `Value` can no longer wrap the core's reference count (#25).**
  The count is 32 bits, and nothing checked it before a retain, so about four
  billion clones of one value, or reads of one element, from safe code took
  it from `u32::MAX` to 0, and the object was freed under every handle still
  holding it. A clone, and every read that takes a reference to an object the
  core holds, now aborts the process when the count is at 2^31 - 1 or above,
  as `Arc::clone` does near `isize::MAX`. The check comes before the retain,
  so the count is never changed past the limit, and it leaves half the range
  for the core's own retains, which do not check. An abort, not a panic: a
  panic can be caught and the loop that took the references resumed. A
  program that held 2^31 or more references to one object ran before and
  now aborts.

- **An `ipc::Connection` whose connection the event loop closed no longer
  reaches a later connection (#86).** A connection's handle is its slot in the loop, and
  the next connection opened takes a free slot. When the loop read a peer's
  hang-up and closed the connection, the client never heard of it, so its
  next send went to, and its drop closed, whichever connection took the slot
  next. The client now remembers when its connection was opened and checks
  that before each use, so a stale one fails with "the connection is closed"
  and `ErrorCode::Io`, the code the core gives a send on a closed connection.
  Once a client has found its connection gone, it stays closed. Two cases
  still pass, both on a coarse wall clock: the event loop closed the
  connection and nothing asked the client before the next connection took
  the slot; or a frame the server pushed during an exchange
  closed this connection and opened another in its slot. A connection opened
  within the clock tick the stale one was opened in looks like it, so the
  client reaches it. A connection id the core never reuses, requested
  upstream as RayforceDB/rayforce#2380, will close both gaps.

- **A handle kept in a `thread_local!` no longer outlives its runtime (#78).**
  The usual "compile it once" cache let a `Value`, a `Value<Lambda>`, a
  `Poll` or an `ipc::Connection` survive its scope. The core unmaps the
  heap at teardown whatever the refcounts say, and the next runtime's heap
  lands at the same addresses, so the handle read, freed or closed that
  runtime's objects, with nothing reported. A cached lambda called in the
  next scope failed with `head is not callable, got LIST`. The cache now
  belongs to the scope's thread, so it works for the whole scope and starts
  empty in the next.

- **A forgotten `ipc::Server` no longer blocks `serve_ipc` in later runtimes
  (#80).** Only its `Drop` released the process's guard, so after a
  `mem::forget` every later `serve_ipc` was refused and the watcher thread
  kept running, where it could cancel a later runtime's request. The
  runtime's teardown now releases the guard and stops the watcher.

- **A request that closes its own connection no longer hangs the event loop
  (#92).** A request may `.ipc.close` its own `.ipc.handle`, and the core
  frees the socket's number there and then. The `serve_ipc` watcher went on
  checking that number for a hang-up, so it read whatever socket the process
  opened next. A blocking socket with nothing to read held the watcher
  inside a lock the loop needs when the request ends, and the loop waited
  until data arrived on that socket, possibly forever. A reused socket whose
  peer had closed read as a hang-up instead, and cancelled the request. The
  watcher now checks a copy of the client's socket of its own, made when a
  SYNC request begins, and its check never waits. The copy keeps the
  connection open until the request ends, so the client sees the close then.

- **A request past its budget, or whose client hung up, is cancelled even
  when a sync send took the cancel (#92).** The `serve_ipc` watcher raised
  the core's process cancel once. A sync send the request was waiting in
  (`ipc::Connection::execute`, `.ipc.send`) takes that cancel for itself and
  forwards it to its server, and a server that answered anyway left the
  request running with no cancel pending. It ran on, past its budget or for
  a client that was gone, and was reported `Answered`. The watcher now
  raises the core's request cancel, the one a client's own cancel byte
  raises, and raises it again on every tick until the request ends: a
  request the server pushes back while it holds the answer runs nested in
  the waiting one, and its end put back the waiting one's cancel as it was
  before. A sync send forwards the cancel to its server once and leaves it
  set, so the request ends `Cancelled(Budget)` or `Cancelled(Hangup)` at
  its first check after the answer, and the server gets one cancel byte per
  sync send: a native function that sends again in a stopped request
  forwards it again. A request nested in a stopped one is cancelled too.
  The watcher is a stopgap until a core release has a per-request time
  limit and a stop on a hang-up (RayforceDB/rayforce#2505), tracked on #89.

- **A request whose client reset the connection, or sent another request
  before it hung up, is cancelled as a hang-up (#92).** The `serve_ipc`
  watcher took only a peek that read zero bytes for a hang-up. A client that
  aborted reset the connection, which reads as an error, and one that sent
  its next request before it closed left that request unread ahead of the
  close. Either way the request ran to its end for a client that was gone,
  and was reported `Answered`. The watcher now asks the core whether the
  client is gone, which counts a reset and sees a close behind unread bytes.

- **An ASYNC write whose client hung up runs to its end (#92).** A client
  may send a write as an ASYNC message, which has no answer, and close the
  connection at once. The `serve_ipc` watcher read the close as a hang-up
  and cancelled the write while it ran, so it was lost, reported
  `Cancelled(Hangup)`, and the core logged `.ipc.on.async hook raised an
  error`. The watcher now checks for a hang-up only while a SYNC request
  runs, as the core's own check does. The budget still bounds an ASYNC one.

- **A `q::Subscription` kept in a `thread_local!` no longer aborts the
  process at thread exit (#81).** Its drop read the crate's registry of attached
  connections after that registry was destroyed, and the panic inside a
  destructor aborted the process.

- **`Value::serialize` and `Value::frame_len` panic off the runtime's
  thread, as the constructors do, and printing the null singleton there no
  longer reaches the core (#79).** With no runtime on the thread they
  allocated anyway, and the core mapped a heap for that thread that nothing
  destroyed. Each such thread took one of the core's 1024 heap ids, and after
  about a thousand of them a value printed as an empty string.

- **The global names that `apply` generates for a lambda are unique across
  the process (#82).** The counter was per thread, so a name copied out of
  one scope as a `String` could run a different lambda in a runtime on
  another thread. It now fails there as undefined.

- **A `RAY_MARCH` change rebuilds the core rather than archiving objects
  built for two CPUs.** The core compiles for `-march=$(RAY_MARCH)`, `native`
  when unset, and the build script neither re-ran on `RAY_MARCH` nor stamped
  it, so a change kept the objects built for the previous CPU, and a binary
  could die with `SIGILL` on a machine without their instructions. It now
  rides in the stamp beside the core flavour, so setting or changing it drops
  the core's objects, in a `RAYFORCE_SRC` checkout too. An empty `RAY_MARCH`
  now means unset; it used to pass a bare `-march=`, which clang rejects.

- **A stale core file the build script cannot remove fails the build,
  rather than building into the library.** After a flavour or `RAY_MARCH`
  change the build script drops the core's objects and archive, and on a
  core bump the staged sources the new core no longer has. A removal that
  failed, as in a read-only directory, was ignored: the new stamp was
  written, and make archived the previous flavour's object beside the new
  ones. It now panics, naming the file; a file already gone is fine.

- **The core builds under an outer `make -e`.** Cargo sets `TARGET` to the
  target triple for the build script, and with `-e` in `MAKEFLAGS` the
  environment overrode the core Makefile's `TARGET = rayforce`: the library
  was archived as `lib<triple>.a`, and the build failed with "librayforce.a
  is missing", or linked the previous build's archive. The build script
  keeps `TARGET` out of the core's make.

- **The published crates carry the MIT licence text.** `rayforce` and
  `rayforce-sys` named MIT in their manifests, but a crate unpacked from
  crates.io held no `LICENSE` of its own, only the vendored core's and
  rayforce-q's. Both packages now include the repository's `LICENSE`.

## 1.8.0

### Added

- **`Value::frame_len` gives the length of the frame `serialize` would return,
  without building it (#28).** The core's size pass plus its IPC header: the
  same count as `serialize()?.len()`, for checking a byte budget before
  serializing. When the size pass refuses a value (a graph handle, a shared
  value past the size budget, an encoded column that fails to decode, `oom`
  included), it fails with the code `serialize` gives for that refusal and a
  message naming `frame_len`, and builds no frame; a lazy value is refused
  rather than evaluated.

### Changed

- **Breaking: `ErrorCode` is `#[non_exhaustive]`, and gains `Reserved`,
  `Version`, `FpEnv` and `Access` (#38).** They are the core's `ray_err_t`
  codes after `RAY_ERR_LIMIT`, with the code strings `reserve`, `version`,
  `fpenv` and `access`, so the enum mirrors `ray_err_t` again. A `match` on
  `ErrorCode` outside this crate needs a `_` arm, and stops compiling until it
  has one. That is the last time: a code the core adds later becomes a new
  variant without breaking such a `match` again.

- **`set_global`, `Value::set_null`, `TcpClient::send_async`, `bind_unary`
  and `bind_vary` report the core's error code (#41).** They took the core's
  `ray_err_t` and reported `ErrorCode::Other` with an empty `code_str`, the
  number in the message. They now carry the core's code (`reserve`, `range`,
  `type`, `io`, `oom` …), and the message names the call alone:
  `set_global(".sys.x", …)` read `rayforce error: set_global(.sys.x) failed
  (err 15)` and reads `reserve: set_global(.sys.x)`. A binder that fails to
  build its function object also frees the core's error, which it leaked.

- **A failed `push`, `set` or `list_push` reports the core's error code
  (`type`, `oom`) where it reported `Other` (#41).** The message names the
  call after the code: `Value::i64(5).push(1i64)` read `rayforce error: push:
  type: vec_append: …` and reads `type: push: vec_append: …`. The binding's
  own checks still report `Other`: a `push` or `set` of the wrong element
  type, a `set` past the end, and a `list_push` onto a value that is not a
  list. A builder's panic drops the doubled prefix: `rayforce: rayforce
  error: Value::str_vec: range: …` reads `rayforce: Value::str_vec: range: …`.

- **`rayforce-sys` no longer builds `prettyplease` (#44).** It took bindgen's
  default features, which compile `prettyplease` for a formatter the build
  script never selects: bindgen formats with `rustfmt` unless told otherwise.
  It now asks for `logging` and `runtime` alone. The generated `bindings.rs`
  is byte-identical.

### Fixed

- **`Value::set_null` no longer changes a clone's original or a global
  (#42).** It wrote the null in place, through whatever block the `Value`
  shared, so `a.clone().set_null(0, true)` nulled `a[0]` too, and a
  `set_null` on a value from `get_global` changed the global. It now copies a
  vector someone else holds before the write, as `push` and `set` do. It
  also answers `type` for an atom or a list, which it handed to the core:
  `Value::i64(-1).set_null(0, true)` answered `range`, and
  `set_null(0, false)` on a quoted symbol answered `Ok` and cleared its
  quoted attribute.

- **A request refused in restricted mode ends as
  `Failed(ErrorCode::Access)` (#38).** `ErrorCode` stopped at `Limit`, so the
  core's last four codes all read as `Other`. A `RayError` still told them
  apart by `code_str`, but `Poll::serve_ipc`'s `RequestEnd` carries the
  `ErrorCode` alone, so a request restricted mode refused looked like any other
  `Failed(ErrorCode::Other)`. A `RayError` from the core now carries `Reserved`,
  `Version`, `FpEnv` or `Access` for those codes, and `Other` is left to the
  errors the bindings raise themselves.

- **A failed `push`, `set` or `list_push` keeps the value (#32).** Since core
  #1862 a growing write that fails leaves its input untouched and still the
  caller's. The bindings still set the `Value` to null on an error, so the
  value lost its contents and the reference it held was never released:
  `Value::i64(5).push(1i64)` failed with `type` and left a null, and every
  such failure leaked one reference to the value. Now `self` keeps its value
  and its reference. `q::decode_response_cols`, which builds a text column
  with `ray_str_vec_append`, now releases the column when an append fails,
  where it leaked it. Its error now names `str_vector` in the message and keeps
  the core's code (`oom`, `range`), as before. The builders `Value::list`,
  `Value::str_vec` and `Value::sym_vec` release what they built when an
  append fails and they panic, naming the builder in the panic message.

- **`Poll::serve_ipc`'s budget and hangup check now hold an expression
  payload whose value is lazy (#24).** The guard evaluates a payload that is
  not a string with `ray_eval`, which hands back a lazy chain unforced, where
  `ray_eval_str` forces it. So the guard recorded such a request as `Answered`
  and let it go, and the core forced the chain afterwards, past the budget and
  a hangup, while every other client waited. The guard now forces the chain
  while the request is still its own, so a request that runs past its budget
  is `Cancelled(By::Budget)`, as it is when sent as source text. Its
  `RequestEnd` now records what forcing gave: an error raised while forcing is
  `Failed(code)` where it was `Answered`, a client's cancel then is
  `Cancelled(By::Client)`, and `duration` includes the forcing.

## 1.7.0

### Added

- **`Poll::set_restricted` turns on the core's restricted mode from safe
  code.** It wraps `ray_poll_set_restricted`. On either wire, a connection the
  poll makes from then on is refused the builtins the core registers
  `RAY_FN_RESTRICTED`, `set` and `.sys.exec` among them, and `update`,
  `delete`, `insert` and `upsert` on a named target. So a Rayforce IPC client
  cannot rebind the hooks `Poll::serve_ipc` guards it with. The wires differ
  in what a failed request's reply carries and what a bare string of source
  text does, and the method's documentation has a table of them. Outbound
  connections copy the flag too, which restricts what their server pushes. A
  connection copies the flag when it is made, so call it before the
  listener's first accept and before the first outbound connection. The
  core's `ray_poll_auth_set` sets the same flag. On a handle that outlived its
  runtime it returns an error, as `run_for` does.
- **rayforce-q's `.q.*` verbs in every runtime.** `rayforce-sys` compiles
  rayforce-q's `embed/rayforce_q.c`, and each runtime calls its
  `q_env_register` when it starts, as rayforce-q's binary does. So `.q.on`
  hooks, `.q.dispatch_sync`, `.q.handle`, `.q.post`, `.q.handles`,
  `.q.readonly` and the client verbs exist in an embedding. A sync frame on a
  connection with a sync hook used to fail with `name`, because rayforce-q
  evaluates it as `(.q.dispatch_sync (quote <request>))`. The verbs that
  connect, send, post, list connections or install a hook are registered
  restricted, so a restricted peer gains none of them. `.q.dispatch_sync` is
  not, so a restricted caller on either wire can hand a q sync hook a call
  list, and `Poll::set_restricted`'s documentation says what that hook has to
  check. The runtime releases a hook set before any poll existed when it is
  dropped. `rayforce-sys` binds `q_env_register` and `q_hooks_release`.

### Changed

- **rayforce-q is 2.7.1 (`0c04dde`), from 2.7.0 (`8bab7ec`).** It closes three
  ways a restricted q connection reached unrestricted evaluation: a request's
  `let` no longer binds into a frame the embedder has open, a `.q.on` hook no
  longer sees the frames of the request that reached it, and
  `.q.dispatch_sync` refuses a string from a restricted caller with `access`.
  A string nested in a call list still reaches a q sync hook, so a hook never
  parses its argument. A hook that read its caller's locals no longer can.

## 1.6.0

### Changed

- **The vendored core is v3.5.0 (`61a56d8`), from dev `e6deb32`.** A release
  pin again: `CORE_VERSION` is `3.5.0` and `.sys.build` reports it. The core's
  own notes list what changed in Rayfall, and several changes break source
  passed to `eval`: `read-csv`/`write-csv` are `.csv.read`/`.csv.write`,
  `stddev_pop` is `dev_pop`, and in a query `median`, `year`, `month`, `day`,
  `hour`, `second` and `cond` are gone (`med`, `yyyy`, `mm`, `dd`, `hh`, `ss`,
  nested `if`). rayforce-q stays at 2.7.0.
- **`rayforce-sys` takes the `ray_ipc_connect` failure codes from the core's
  header.** The core now publishes them, so the hand-kept `i64` constants are
  gone and bindgen's `i32` ones replace them, three under the core's names:
  `RAY_IPC_ERR_AUTH_REQUIRED` is `RAY_IPC_ERR_AUTH_NEEDED`,
  `RAY_IPC_ERR_WIRE_VERSION` is `RAY_IPC_ERR_WIRE` and `RAY_IPC_ERR_OS` is
  `RAY_IPC_ERR_SOCKET`. Code that names them needs the new name and a cast.
- **`TcpClient::connect` names six more causes.** -1 was the core's catch-all
  and is now only a refused connection; the rest have their own codes and
  messages: `transport not available on this link`, `no poll attached`,
  `handshake cut short`, `user:password too long`, `out of memory or
  connections` and `transport upgrade failed`. A code this build does not know
  reads `error <code>`, where it read `connection refused`.

## 1.5.0

### Added

- **`QConnection::connect_opts` chooses the keepalive.** It takes
  `ConnectOpts`: credentials, a timeout and a `Keepalive`, which is `Auto` (the
  core's 60 s default), `Off`, or `Budget(Duration)`, roughly when a silent peer
  counts as dead. `connect` and `connect_with` keep their signatures and get
  `Auto`. A zero timeout or budget is refused rather than passed on, because the
  C side reads 0 as no timeout or as the default keepalive, and so is either
  past `i32::MAX` milliseconds. `rayforce-sys` binds `q_connect_opts` and the
  `Q_KEEPALIVE_*` constants.
- **Timespan values.** The core's `TIMESPAN` (type 16), a signed duration in
  nanoseconds, is what subtracting two timestamps yields. `Value::timespan_nanos`
  builds an atom and `as_timespan_nanos` reads one; `timespan_nanos_slice`
  views a vector's `&[i64]`. With the `chrono` feature, `chrono::Duration`
  converts both ways; past the ±~292 years an i64 of nanoseconds holds, it
  saturates to that limit, never to `i64::MIN`, which is the null. A null
  timespan atom is `None` as `Option<chrono::Duration>`.

### Changed

- **Native IPC speaks wire version 4 and refuses 3: upgrade both ends
  together.** The core now sends a remote error's message across the wire
  with its code (core #1107), so a `TcpClient` error reads as the server's
  (`type: cannot add i64 and sym`, where it carried the code alone). The
  handshake requires the same version on both sides, so a `TcpClient` built on
  this release cannot connect to a v3.0.x or older server, failing with
  `wire version mismatch`, and a client on an older core cannot connect to
  `Poll::serve_ipc`. The Q wire is unaffected.

- **The vendored core is dev `e6deb32`, from v3.0.1 (`0aa2d6a`).** The core
  has released nothing since v3.0.2, so this pins a commit of its `dev` branch:
  v3.0.2 plus 248 commits, 32 features, 54 performance changes and 176 fixes
  past v3.0.1's sources. `CORE_VERSION` is `3.0.2`, the newest release the
  commit contains, which is what the core's own Makefile stamps on it, so
  `.sys.build` reports version 3.0.2.
  `scripts/check-vendored-pin.sh` and CI accept such a pin, and still refuse a
  `CORE_VERSION` the commit does not contain or one older than a release it
  does. What reaches this crate besides the wire version:
  - A native connection to a server on the same host moves from TCP to
    shared-memory rings once the handshake agrees (core #1046), and across
    hosts to RDMA where both sides have it. `TcpClient` connections do this by
    default, as the suite now exercises; `rt.eval("(.ipc.transport 'tcp)")`
    keeps this process on TCP. The RDMA transport is compiled in when `make
    lib` finds the verbs headers (`libibverbs-dev`) and then `dlopen`s the
    library, so `rayforce-sys` now links `-ldl` on Linux, as the core's own
    Makefile does (glibc 2.34 and later have it in libc).
  - `include/rayforce.h` grows: `RAY_ERR_ACCESS`, an evaluation refused in
    restricted mode (`ErrorCode::Other`, code string `access`); the heap's
    anon watermark (`ray_heap_set_anon_watermark`, `ray_heap_anon_watermark`,
    `ray_heap_anon_peak`); one password for every listener on a poll
    (`ray_poll_auth_set`, `ray_poll_auth_check`, `ray_poll_auth_restricted`,
    `RAY_POLL_AUTH_API`); and `ray_error_msg_set`, `ray_error_usage` and
    `ray_error_usage_set`. `rayforce-sys` binds them all; the safe crate wraps
    none yet. Of the private layouts the bindings carry, `ray_selector` gains
    three trailing transport fields and `ray_ipc_tx_info_t` a `transport` byte.
    The nineteen `INTERNAL_FNS` signatures are unchanged.
  - Rayfall changes a caller can see: `TIME - TIME` is a timespan; a builtin
    called with the wrong arguments names the ones it expects; a `try` handler
    gets `{code msg}` for an engine error, not 0; an explicit cast to I16,
    I32, DATE or TIME that lands on the minimum is null.
  - Engine highlights: `.json.parse`/`.json.get`/`.json.format`; `mmu`,
    `inv`, `lsq` and `gram` on lists of numeric rows; parquet LZ4, UINT64 and
    DECIMAL columns and multi-file `.parquet.parted`; `union-all` over parted
    tables; timestamp partition keys and partition pruning by column
    statistics; a GUID hash index; `.sys.profile` and `.sys.trust`; and
    faster grouping, joins, finds and parquet imports.

- **rayforce-q is 2.7.0 (`8bab7ec`), from 2.6.0 (`69b4210`).** What reaches
  this crate:
  - A q timespan decodes to a timespan, and a timespan encodes as q's. Before,
    `q::decode_response` and `QConnection::execute` refused a message holding
    one (`q: unsupported wire type`), and `q::encode` could not send one.
  - **A table's text column decodes as a string vector** (`RAY_STR`, type 13)
    where it was a list of string atoms (type 0). `get(i)` still yields string
    atoms, but `is_list()` is now false, so **code that read a q text column as
    a list needs updating**. A text column whose every cell is one character,
    which q sends as one char vector, now decodes instead of failing.
  - `q::decode_response_cols` returns text columns as `decode_response` does.
    rayforce-q 2.7.0's `q_decode_cols` skips that conversion, so this crate
    applies it to the projected table: plain, or a keyed table's value side.
    One shape it cannot repair: a kept one-character text column still fails
    inside rayforce-q (`domain: table add_col: column must be
    list/vector-like`), though `decode_response` decodes it. A fix is on
    rayforce-q branch `fix/decode-cols-text-columns`.
  - A `Poll::serve_q` listener sends an error's text to the q client
    (`'type: cannot add i64 and str`, and a raised value as raised), where only
    the category went. An empty request is answered with `(::)` rather than a
    parse error. A sync request is evaluated as data, with every list argument
    quoted, so a list argument whose head names a function reaches the handler
    as the list, where it used to be called. Replies are written directly, with
    `TCP_NODELAY`, and a hard send failure closes the connection.
  - `QConnection::connect_with` with an empty user and a password sends
    `:password`, where it sent the anonymous handshake.
  - rayforce-q's hooks, `.q.post`, `.q.readonly` and `q_serve_at` are not
    exposed here.

### Fixed

- **A timespan vector is a vector.** `Value::is_vec` stopped at type 13 while
  the core's `ray_is_vector_type` also counts 16, so a timespan vector reported
  `len() == 0`, `get` refused it as "not a vector or list", and
  `is_null_at` was always false. All three now treat it as the core does, and
  an `i64::MIN` timespan atom is `is_atom_null`. Rayfall could already produce
  one since core v3.0.1 (1.4.0); with rayforce-q 2.7.0 a q timespan decodes to
  one too.

## 1.4.0

### Changed

- **The vendored core is v3.0.1 (`0aa2d6a`), from v2.11.5 (`5d5f47c`).** One
  squashed release commit of about 230 changes across 475 files.
  `include/rayforce.h` grows: a `RAY_TIMESPAN` type (16) with `ray_timespan`,
  and nanosecond timespan literals in Rayfall; `ray_error_msg` and
  `ray_error_clear` made public, which this crate already bound as internal
  functions; `ray_table_col` and `ray_table_col_idx`; `ray_is_vector_type`;
  and the `RAY_ERR_VERSION` and `RAY_ERR_FPENV` error codes. No `Scalar` or
  `Vector` variant maps type 16 yet. The nineteen `INTERNAL_FNS` signatures
  are unchanged, and the private headers bindgen reads grow additively, for
  compiled closures, heap bounds and the pool. Engine highlights: q-style F32
  literals and `(times [i n] body...)`; generation-2 compressed columns read
  by range, per-column FSST-compressed symbol files, and files rayforce wrote
  read back without re-validation; bounded memory on small machines, wide
  dense grouping and two-pass top-k grouping, the default pool sized from the
  CPUs the process may run on; integer atom subtraction promotes both
  operands; `alter` amends a dotted target in place. The suite passes
  unchanged on both the release and the DFD-armed debug core.

- **`rayforce-q` is 2.6.0 (`69b4210`), from 2.5.0 (`c7582d2`)**, pinned by its
  tag again. Two changes reach this crate through the C client `QConnection`
  is built on. Every connection now has kernel TCP keepalive at the core's
  60 s default, so a publisher that vanishes without closing (a VPN tunnel
  reaped, a NAT flow dropped) fails the connection and `Subscription::is_alive`
  turns false within about a minute, where it used to wait forever; the other
  side is that an idle connection whose network is down for over a minute is
  closed where it used to resume, and this crate does not yet expose
  rayforce-q's `Q_KEEPALIVE_OFF`. And a connection this process opened takes
  frames up to 2 GiB, where every frame stopped at 256 MiB, so a publisher's
  catch-up no longer loses its largest frames; a pushed frame a subscription
  cannot decode now closes it, with the reason on stderr, instead of being
  dropped with the connection left open. A port served with `serve_q` keeps
  the 256 MiB limit. 2.6.0 needs core v2.11.0 or later, for
  `ray_sock_set_keepalive`.

- **bindgen is 0.73, from 0.70.** 0.73 parses C11 `_Atomic` in both of its
  spellings, so the `_Atomic` to `__volatile` defines 1.3.1 added to
  `rayforce-sys`'s build script for bindgen 0.70 are gone. The MSRV stays
  1.74; bindgen 0.73 needs 1.71.

## 1.3.2

### Added

- **`q::decode_response_cols`** decodes a complete Q response message keeping
  only the named columns of a table, in the order named, as q's `` cols#t ``
  does. The others are skipped by their serialized length: no string is built
  for a cell of a string column and no symbol of a symbol column is interned,
  so a caller that lands a few columns of a wide table no longer pays for all
  of them. rayforce-q measured a 100 000-row, 142-column window kept to 23
  columns at ~43 ms, against ~182 ms for the whole message. Skipping reads only
  lengths, so a timespan column, which `q::decode_response` refuses, can be
  dropped. A name the table lacks is an `Err` whose message names it
  (`` q: column `x` not in table ``), and so are a name given twice and one
  holding a NUL; every name is checked before any column is decoded. For a
  keyed table the key table comes back whole and the names pick among the
  value columns. A message that is not a table, or an empty name list, decodes
  as `q::decode_response` decodes it, and a compressed message is still
  decompressed whole. `rayforce-sys` declares the C function, `q_decode_cols`.

### Changed

- **`rayforce-q` is 2.5.0 (`c7582d2`)**, from 2.4.0 (`df8ced9`). The vendored
  core stays at v2.11.5 (`5d5f47c`). 2.5.0 adds `q_decode_cols` to `q.h`. The
  rest of `q.c`'s change is the fix below, and `q_decode` and the dict and
  keyed-table construction moved into helpers both decoders share. rayforce-q
  has pushed no 2.5.0 tag, so it is pinned by the merge of its pull request,
  whose tree is the "Release 2.5.0" commit's. `rayforce-sys`'s build script
  refuses a `RAYFORCE_Q_SRC` checkout whose `q.h` does not declare
  `q_decode_cols`, naming 2.5.0, where a caller of `q::decode_response_cols`
  would have failed to link.

### Fixed

- **A table decoded from the Q wire is no longer released twice when a column
  cannot be added to it.** `ray_table_add_col` consumes the table on every
  path, failure included, and rayforce-q's table builder released it again. A
  table whose column is an atom reaches this from the wire on every decode
  path, where the error object reusing the freed block masked it; on
  `ray_table_add_col`'s out-of-memory paths the block was freed twice.

- **`q::decode_response` passes its error buffer as `c_char`**, where it
  spelled it `i8`, which does not type-check where `c_char` is unsigned, as on
  aarch64 Linux.

- **CI and the release workflow point bindgen at libclang itself.** They took
  the first file under `/usr/lib` matching `libclang*.so*`, which also matches
  LLVM's `libclang_rt` runtime. On the runners of 2026-10-20 that came first,
  so bindgen found no libclang and the build script panicked. They now take the
  libclang of the installed `clang`'s LLVM, or the newest other one, and load
  it to check it exports `clang_createIndex` first. The README's Linux example
  had the same search and is fixed the same way.

## 1.3.1

### Changed

- **The vendored core is v2.11.5 (`5d5f47c`) and `rayforce-q` is 2.4.0
  (`df8ced9`)**, from v2.11.0 and 2.3.0. `include/rayforce.h` is unchanged, and
  the `bindings.rs` bindgen generates changes only in the opaque
  `ray_runtime_s`, 48 to 560 bytes for the limiting cgroup's directory; at that
  size bindgen no longer derives `Copy` / `Clone` for it, and the crate only
  ever holds it by pointer. The nineteen `INTERNAL_FNS` signatures are
  unchanged. Of the private headers bindgen reads, `src/lang/eval.h`,
  `src/lang/env.h`, `src/core/runtime.h` and `src/ops/ops.h` grow for compiled
  closures and for the row provenance of helpers called from a query, and
  `src/lang/internal.h` gains `ray_null_class`; none is in `INTERNAL_FNS`. The
  new sources `src/ops/select_merge.c`, `src/ops/symcmp.c`,
  `src/table/symgrp.c` and `src/table/symimp.c` are picked up by the Makefile's
  `src/*/*.c` wildcard and the packaged globs, and link against nothing new;
  the Makefile changes only its fuzz targets. rayforce-q has pushed no 2.4.0
  tag, so it is pinned by its "Release 2.4.0" commit. `q.c` is unchanged; 2.4.0
  adds `(.q.handle)`, the connection whose pushed frame a handler is running
  for, which `q_server.c` now records around each dispatch. The builtin is
  registered by rayforce-q's `embed/rayforce_q.c`, which this crate does not
  compile, and `q_conn_current` is not declared in `rayforce-sys`, so it does
  not reach this crate yet.

- **`rayforce-sys` erases both spellings of `_Atomic` for bindgen's parse.**
  v2.11.5's `src/lang/env.h` declares `extern _Atomic uint64_t g_global_epoch`,
  an atomic spelled as a qualifier at file scope, which bindgen 0.70 cannot
  type and aborts on ("Couldn't resolve constant type"), and which the
  function-like `-D_Atomic(T)=T` define could not reach. `_Atomic` is now
  defined as `__volatile` and `__volatile` as a function-like macro, so
  `_Atomic(T)` reads as `T` and `_Atomic T` as a volatile `T`. `rayforce-sys`
  1.3.0 cannot generate its bindings against a v2.11.5 core given through
  `RAYFORCE_SRC`. Only bindgen's parse is affected: no allowlisted item holds
  an atomic, and the core is compiled by its own Makefile.

- **The v2.11.5 engine deltas that reach this crate outside `eval`.**
  `Table::insert_row` appends an empty string to a string column, which raised
  `vec_append: str vectors use ray_str_vec_append`. `Table::upsert_columns` on
  a table with mapped columns, such as one from `Table::load_splayed`, checks
  each value column's length against the key's and fails with `length`, where
  a shorter column was read past its end. `Table::save_splayed` keeps one copy
  of a replaced table on disk instead of about three: only the selected
  generation is kept, and the first publish removes the root column files of
  the layout it retires. `Table::load_splayed` whose generation is removed
  while it opens retries for as long as the table keeps changing (at least
  eight times, for up to 60 seconds) and stops on an interrupt, where it
  failed with an I/O error after eight attempts; `Table::load_parted` reuses
  unchanged partitions across mounts. `Value::deserialize` refuses a lambda
  whose closure is not a dict of symbol keys to a list of values with `type`.
  Every block the core allocates outside its pools, the string arenas and hash
  tables of the symbol table and column domains included, now counts toward
  the spill watermark, and the default watermark sits a quarter below the RAM
  the process may use (at least 3 GiB below, at most half of it) rather than
  at all of it. Spill files are opened close-on-exec, so a `.sys.exec` child
  no longer holds them.

- **What changes through `eval` and the query builders.** Closures compile to
  bytecode, their captures bound as locals, and `return` ends a lambda on its
  first, interpreted call as it does once compiled. A lambda called from a
  query reads the query's source columns, and a `by:` key the planner cannot
  lower is evaluated once over the table and grouped on as a computed key.
  `in` compares a string element of a collection as one value (it answered
  per character), works over string columns inside a query (it raised `nyi`)
  and answers an empty boolean vector for an empty left operand, so
  `(where (in keys held))` no longer raises when `keys` is empty. Nulls of
  different types are different values in `in`, `find`, `distinct` and join
  keys, while numeric nulls still meet across widths, as `1` meets `1i`;
  `not-in` excludes null symbols. A dict row given to `upsert` may leave out
  non-key columns, and a row that leaves out a list column gets the null
  object, where reading the cell aborted. Ordered symbol columns compare by
  their text; a sort or take over a grouping with no outputs works on a
  computed key; a multi-key `select` takes a distinct count beside an
  expression aggregate; nested selects are composed before planning. Parquet
  imports go column by column when memory is short, hash indexes store 32-bit
  row ids and slots below 2^32 rows, scans read ahead on cold storage, and
  `sys-mapped` counts file mappings in whole pages, where it drifted below
  zero.

## 1.3.0

### Added

- **Q subscriptions.** A `QConnection` can now be handed to the event loop with
  [`attach`](https://rs.rayforcedb.com/content/documentation/ipc.html), turning it into a `Subscription` that
  receives frames the peer pushes unsolicited — a tickerplant or a dict-form
  publisher. The plain client could not do this: it is blocking
  request/response, so a pushed frame would be read as the answer to the next
  call.

  New `Poll` (the runtime's event loop), `Subscription`
  (`send` / `execute` / `is_alive`), and `env::bind_vary` / `env::bind_unary`
  for binding a Rust handler under the name a publisher calls. A handler is a
  type implementing `env::VaryFn` / `env::UnaryFn`; the generated trampoline
  borrows the arguments and catches panics, so the whole surface is safe.
  `Poll` and `Subscription` are `!Send` like every other engine-backed handle,
  so `Runtime::scope` refuses to let them out.

- **Q listener.** `Poll::serve_q(port)` registers the `rayforce-q` listener on
  the runtime's event loop, returning a `QListener`. Peers are served while the
  loop runs: a sync string is evaluated and answered, an async `(upd; payload)`
  is dispatched to whatever `upd` names in the environment. A runtime that
  defines `upd` in Rayfall and serves a port is what `rayforce -q` is, embedded.

- **Guarded IPC.** `Poll::serve_ipc(port)` serves the native IPC from a runtime,
  built with `budget` and `clock` and started with `start`, which returns an
  `IpcServer`. A request that runs past the budget, or whose client closes its
  connection, is cancelled through the core's interrupt; a client's own cancel
  works as before. `IpcServer::drain` hands back each request's end: the whole
  text, longer than the 256 characters the core's query log keeps, how long it
  was evaluated, and whether it was answered, failed or cancelled, and by whom.
  Nothing on the Q wire goes through the guard, so a writer there is never
  cancelled. One per process, because the core's hooks are globals.

- **`q::encode`** — the mirror of `q::decode_response`: turn a `Value` into a
  complete Q wire message for a transport you own. Together they let you write
  a Q *publisher*, not just a client.

- **`Value::attrs`** — the attribute byte. Rarely needed, but it is the only
  way to tell a keyed table (a 2-element list carrying `RAY_ATTR_DICT`) from a
  plain list, which no type code distinguishes.

### Changed

- **`rayforce-q` is 2.3.0 (`f4378a4`).** The vendored core stays at v2.11.0
  (`dc9b12a`). 2.3.0 is the hardening series: bounded nesting and
  overflow-checked sizes on both codec walks, server responses queued through
  the poll's writable events so a slow reader no longer parks the loop, large
  frames received in 64 KiB chunks, the blocking client shutting its socket
  down after a framing failure so a stale response cannot answer the next
  request, and header-only or malformed frames closing the connection. Two
  behaviour changes reach this crate: Q timespans now decode to an error
  instead of a wrong timestamp, and a keyed table round-trips as a Q dict of
  two tables.

- **`rayforce-sys` compiles `rayforce-q`'s `q_server.c` alongside `q.c`.**
  rayforce-q 2.1.0 is a floor rather than a preference — the `q_conn_*` API
  does not exist in 2.0.0. The server-side changes 1.2.0 lists as not reaching
  this crate — the deadline on poll-attached sync sends, `.q.*` registered as
  restricted builtins — now do.

## 1.2.0

### Added

- **`rayforce-sys` exports the four functions core v2.11.0 adds to
  `include/rayforce.h`:** `ray_git_commit` (the commit the library was built
  from — `CORE_COMMIT`, for the vendored build), `ray_sys_ram_limit` (the
  smaller of physical RAM and the process's cgroup memory limit),
  `ray_sym_bytes` (the global symbol table's string storage) and
  `ray_ipc_send_timeout` (`ray_ipc_send` with a round-trip deadline, which
  closes the connection on expiry). Of these, the safe crate wraps only
  `ray_ipc_send_timeout`, below.

- **`TcpClient::send_timeout` and `TcpClient::execute_timeout`** bound a
  request with a `Duration` that covers the whole round trip, sending the
  request included. On expiry the core cancels the query on the server, as
  Ctrl-C does, closes the connection and answers an `io` error. The client
  then stays closed: a reply carries no request id, so the connection cannot
  be reused. The timeout is rounded up to whole milliseconds, and
  `Duration::ZERO` is refused with a `binding` error, because the core reads
  0 as no deadline.

- **GUID vectors can be built and read in bulk.** `[u8; 16]` is now a
  `VecElem` mapped to `RAY_GUID`, so `Value::vec` builds a GUID vector with
  one copy, `as_slice::<[u8; 16]>()` borrows it without copying, and `push` /
  `set` are type-checked against it. `Value::guid_vec` and `Value::guid_slice`
  name the two bulk paths; an all-zero cell is the GUID null.

### Changed

- **`rayforce-sys` binds `ray_ipc_tx_info`** from the core's private
  `src/core/ipc.h`, which is now one of the headers bindgen reads.
  `TcpClient` uses it to tell whether a failed send closed its connection.
  That header completes `struct ray_poll`, so `ray_poll` is now generated as
  an opaque 320-byte blob instead of an incomplete type, the same treatment
  `ray_runtime_s` gets. Only pointers to it cross the API. With it come
  `ray_ipc_tx_info_t`, a plain six-field struct, and nothing else of the
  poll's or its selectors' private layout.

- **The vendored core is v2.11.0 and `rayforce-q` is 2.2.0 (`139e4fd`)** (from
  v2.9.1 and `1eabaf4`). Apart from the four additions above, the binding layer
  holds still. The opaque `ray_runtime_s` grows from 40 to 48 bytes by a
  `ram_limit` field, which nothing here can see: the crate only ever holds the
  runtime by pointer. The thirteen `INTERNAL_FNS` signatures are unchanged. Of
  the private headers bindgen reads, `src/lang/internal.h` declares the
  `.parquet.*` builtins and passes `ray_hsend_fn` an argument array,
  `src/ops/ops.h` adds a shared-node result memo to `ray_graph_t`, and
  `src/core/platform.h` adds `ray_os_cgroup_mem_limit` — none of them in
  `INTERNAL_FNS`, and `ray_graph_t` is not in the public surface. The new
  sources `src/core/crc32.c`, `src/io/parquet.c` and `src/store/stream.c` are
  picked up by the Makefile's `src/*/*.c` wildcard and the packaged
  `vendor/rayforce/src/**` globs, and link against nothing new. The Makefile
  now also writes a `build/.git-hash` stamp each time it runs: under `OUT_DIR`
  for the vendored build, inside the checkout for a `RAYFORCE_SRC` one.

  `rayforce-q` 2.2.0 is a release commit on top of `cdbdecb` that touches only
  its `VERSION` and changelog, so the q client built here is the one the two
  entries below describe. Upstream has pushed no `2.2.0` tag, so the pin is a
  commit, as before. Its server-side changes — a deadline on poll-attached sync
  sends, `.q.*` registered as restricted builtins — do not reach this crate,
  which builds only `q.c`.

- **The v2.10.0 and v2.11.0 engine deltas that reach this crate outside
  `eval`.** `TcpClient` connections run TCP keepalive after the handshake, so
  a server that vanishes without closing (a suspended host, a NAT dropping the
  flow) is detected in about 60 s, and a pending `TcpClient::execute` or
  `send` fails with an `io` error instead of waiting forever.
  `Value::serialize` refuses a value that holds a lazy query-graph handle at
  any depth. `Table::save_splayed` publishes its replacement atomically, and a
  failed first write removes the files it produced even when the directory was
  there before it. In a container, the heap starts spilling to disk at the
  cgroup's memory limit rather than at the host's physical RAM.

- **What changes through `eval` and the query builders.** The language gains
  native Parquet reads, scans and imports (`.parquet.read`, `.parquet.scan`,
  `.parquet.meta`, `.parquet.splayed`, `.parquet.parted` and more) and an
  optional deadline on `.ipc.send`. A zero of any numeric or temporal type is
  now falsy; only `i64` and `f64` zeros were, so an `if` over an `i32` zero
  took the then-branch. An integer `avg` divides the exact 128-bit sum, where
  the grouped engines divided a wrapped 64-bit one. Comparing an integer
  column with a computed float scalar, such as `(avg x)`, compared every row
  with 0. A `select` of a bare aggregate beside scalar expressions over
  aggregates answers one row instead of one per input row; grouping by a
  computed key works beside distinct aggregates; SYM and temporal columns keep
  their type through the eval fallback and a compiled `xbar`; `if` handles
  vector conditions, mixed branch types and one-element conditions; and
  `show` prints every column and row of a table. Storing a null into a narrow
  SYM column no longer clears the cells after it or writes past the column's
  end. A journal base takes one writer, and `.sys.gc` and `.log.*` reject
  arguments. The rest is performance: radix grouping with per-worker work
  stealing, fused top-k that prunes chunks by their zone extrema, parallel
  splayed CSV loads and hash index builds, and a memo that runs a shared
  query node once.

- **q minute, second and month values decode by unit.** `QConnection::execute`
  and `q::decode_response` re-tagged them without converting: a minute or
  second count became that many milliseconds of `TIME`, and a month count that
  many days of `DATE`, so `01:30` read back as `00:00:00.090` and `2024.03m` as
  `2000.10.17`. They now come back as `01:30:00.000` and `2024.03.01` — the
  month's first day, as q's `` `date$ `` gives it. A value the target cannot
  hold, such as the `0W` infinities or a datetime past the `TIMESTAMP` range,
  decodes to the typed null instead of wrapping into a plausible wrong value.

- **The q decoder rejects more malformed responses, and reports them
  differently.** A table frame without the `0 99` marker used to decode as a
  table and is now refused; a login handshake answering a capability above 3
  fails as `handshake/auth failed`; a compressed body declaring more than
  256 MiB fails as `decompression failed`. A failure inside the body used to
  surface as `Q: q: trailing bytes after object` whatever its cause. `q_decode`
  now hands back the decoder's own error object, which arrives as an engine
  `RayError` — but `rayforce-q` passes its reason as the error *code*, which
  the core cuts to seven bytes, so it reads `q: buff` or `q: malf` with an
  empty message. That wording is an upstream defect; do not match on the text
  of these errors.

### Fixed

- **A `TcpClient` whose connection the core has closed no longer reaches the
  next connection opened.** A handle is a slot in the runtime's poll, and the
  next connection takes the lowest free one. When a server went away
  mid-request, the core closed the connection and freed its slot, but the
  client kept the handle. Its next `send` then went to whichever connection
  had taken the slot since, and dropping it closed that connection. A failed
  send now asks the core whether the handle is still live, and if not the
  client forgets it: later calls fail without touching the network, and drop
  closes nothing. An error the server answers with leaves the connection
  open. The core's keepalive in v2.11.0 closes dead connections more often,
  and every `send_timeout` expiry closes one, which is why this mattered now.

- **`count()` of a `filter()` in a `select` aggregate counts the rows the
  predicate keeps.** `col("size").filter(col("price").gt(150.0)).count()`
  failed with `type: filter: vec and mask must be lists`, on v2.11.0 as on
  v2.9.1; the query path now lowers it to a sum of `if pred 1 0`.

- **`Value::len` is 0 for an atom**, and `is_empty` is true. It read the
  object's length field, which an atom shares with its value, so
  `Value::i64(42).len()` answered 42. Dicts answer their key count.

- **`Fn::new` accepts whitespace inside the opening form**, such as
  `( fn [x] (* x x))`, which the engine evaluates as a lambda but the source
  check refused with a `binding` error.

## 1.1.2

### Changed

- **The vendored core is v2.9.1 and `rayforce-q` is still `1eabaf4`** (from
  v2.9.0). Nothing in the binding layer moves: `include/rayforce.h` is
  unchanged, and the `bindings.rs` bindgen generates is byte-identical to
  v2.9.0's. Of the private headers bindgen reads, `src/lang/eval.h` gains the
  `while` / `times` forms, `src/lang/internal.h` gains `ray_fold_while_fn`, and
  `src/ops/ops.h` grows `ray_graph_t` by the select-alias and `if`-arm fields
  and adds `ray_active_query_literal` — none of them in `INTERNAL_FNS`, whose
  thirteen signatures are unchanged, and `ray_graph_t` is not in the public
  surface. No source file is added or removed, so `stage_core`, the packaged
  include globs and the link libraries are untouched; the Makefile's new
  Windows (MSYS2) branch is dormant on the platforms this crate builds on.

- **The v2.9.1 engine deltas that reach this crate.** `Value::deserialize`
  rejects a buffer whose payload runs past the object it encodes with a
  `domain` error (`N trailing payload bytes`) instead of answering the object:
  `ray_de` checked the header length but not that the object consumed all of
  it. Everything else arrives through `eval`. The language gains `while`,
  `times` and `fold-while`. In a `select`, a projection sees the projections
  before it, so a computed column is usable by the next one in the same query.
  Window, sort and limit queries release their input table on every path, and
  a grouped top-N keeps at most N groups when keys tie. `like` and `in` over
  text columns run their typed column kernels; a join skips per-cell null
  tests on key columns proven null-free; the worker pool wakes only the
  workers a dispatch can keep busy and hands each worker its freed blocks back
  at the end of every dispatch. The `.sys.*` builtins validate their integer
  arguments and report arity errors for extra arguments, and the server binary
  rejects a flag given as another flag's value, and unknown options. The i64
  formatting fix (a 32-bit `long` on the way out) and the Windows port — a
  WSAPoll event loop, Winsock errno mapping, the platform layer — change
  nothing on Linux or macOS.

### Fixed

- **`Table::head(n)` and `Table::tail(n)` use the magnitude of `n`**, as the
  table transform page says and as `take` does with the sign. Both handed `n`
  straight to the core's signed `take`, so `head(-2)` answered the last two
  rows and `tail(-2)` the first two; `i64::MIN` is a `binding` error now
  instead of an overflow.

- **A zero-copy slice of an empty vector is `&[]` without reading the data
  pointer.** `slice::from_raw_parts` requires a non-null, aligned pointer even
  for a zero length, so the empty case answers before the core's data pointer
  is consulted.

- **`Value::get` refuses a value that is neither a vector nor a list** with a
  `binding` error, and `Value::is_null_at` answers `false` for a non-vector or
  an out-of-range index, so neither reaches `ray_list_get` / `ray_vec_is_null`
  with an atom, a table or a dict.

- **`q::decode_response` validates the frame header before the body**: a
  big-endian frame, or a message type other than RESPONSE (2), is refused with
  an explicit error, as the C client already does inside `q_send`.
  `QConnection::execute` goes through that C path and was never affected.

## 1.1.1

### Changed

- **The vendored core is v2.9.0 and `rayforce-q` is still `1eabaf4`** (from
  v2.8.0). Nothing in the binding layer moves: `include/rayforce.h` changes by
  a comment only, and the `bindings.rs` bindgen generates is byte-identical to
  v2.8.0's. Of the private headers bindgen reads, only `src/lang/internal.h`
  changes — `ray_system_fn` takes the argument-array form and
  `ray_unsized_read_budget` is new — and neither is in `INTERNAL_FNS`. No
  source file is added or removed, so `stage_core`, the packaged include globs
  and the link libraries are untouched.

- **The table accessors are total over `ray_t`.** Handed a value that is not a
  `RAY_TABLE`, `ray_table_ncols` / `ray_table_nrows` answer 0,
  `ray_table_col_name` answers -1, `ray_table_schema` and `ray_table_get_col*`
  answer null, and the two setters do nothing, where v2.8.0 decoded the
  argument's payload as table slots and could segfault. `ray_table_add_col`
  answers a `type` error and releases its `tbl` argument — the consume-on-error
  contract a bad column already had. `Table` only ever passes a table, and
  `Table::new` already relied on that release, so this reaches raw
  `rayforce-sys` callers only.

- **The v2.8.1 and v2.9.0 engine deltas that reach this crate**, all through
  `eval`. `.sys.exec` answers the exit code a shell would report — `3` for
  `exit 3`, 128 + signum for a signal — rather than the raw `waitpid` status
  (`768`), and a second argument `'out` answers `{code, out}` with stdout
  captured; `.sys.info` gains `pid` and `hostname`. `guid` is seeded from the
  OS per thread: it ran off `rand()`'s default seed before, so every process
  drew the same GUID sequence, and two processes writing GUID row ids into one
  table collided. `read` and `read-bytes` read to EOF, so `/proc` and `/sys`
  files and FIFOs come back with their content instead of an empty string; an
  unsized stream is bounded by the heap's headroom and fails with `io` past it.
  A grouped `select` nested two levels under a `where` on a count is no longer
  filtered by that outer threshold — count-of-count under `where (> n N)` came
  back empty when the inner counts fell below `N`. Over a splayed or parted
  table whose symbol column is backed by a symfile, `like`, `strlen`, an `if`
  branch and a computed group key read the vocabulary off the mapping instead
  of interning all of it into the global symbol table. Grouping scales with
  cores, and a `take` on a grouped result selects its top N natively. The
  core's fixes for IPC lifecycle hooks on threads with no VM do not reach
  `TcpClient`, which is confined to the runtime's thread.

## 1.1.0

### Added

- **CI runs the suite against a debug-flavour engine.** Set
  `RAYFORCE_CORE_DEBUG=1` and `rayforce-sys` builds `librayforce.a` with
  `-DDEBUG`, which compiles in the core's invariant checks and its stale
  retain/release detector; arm it at runtime with `RAY_DFD=1`. This is the only
  tool that sees a use-after-free inside the engine's `mmap`-backed pool
  allocator — AddressSanitizer and Valgrind track `malloc`, which the engine
  never calls, and Miri cannot execute the C library at all. The `test` job now
  runs both flavours; the debug leg reproduces the `Value`-outliving-`Runtime`
  crash below on the commit before its fix. Both legs then assert the archive
  they built: `ray_dfd_check_live` must be present on the debug leg and absent on
  the release one. Without that pair, a break in the `RAYFORCE_CORE_DEBUG`
  plumbing would turn the debug leg into a second release run that stays green.

- **The IPC tests run in CI.** `tests/ipc.rs` drives `TcpClient` against a
  spawned server and was returning early for want of one — which reports as a
  pass, so the gap was invisible. CI now builds the server binary, and
  `RAYFORCE_REQUIRE_SERVER=1` turns a missing one into a failure rather than a
  skip. `tests/q_real.rs` still opts out via `RAYFORCE_Q_ADDR`: it needs a real
  `q` server, which cannot be provisioned on a runner.

- **`rayforce-sys` binds the core's new public entry points.** v2.7.0 added
  `ray_delete` — an in-place row removal on a named table that keeps its key
  map — and `ray_shallow_bytes` / `ray_retained_bytes`, the native footprint of
  a value in two well-defined senses, meant for charging a foreign runtime's
  garbage collector for a wrapper that keeps a Rayforce value alive. All three
  are declared in `include/rayforce.h`, so bindgen picks them up with no
  hand-written declaration; the safe crate does not wrap them yet.

### Changed

- **The vendored core is v2.8.0 and `rayforce-q` is `1eabaf4`** (from v2.5.8 and
  2.0.0). The core now recognises in-band nulls at construction, which changes
  what a vector built from a raw buffer reports: `Value::vec(&[1i64, i64::MIN, 3])`
  answers `is_null_at(1)` and `get(1)` returns the null singleton, where before
  the sentinel was ordinary data until `set_null` marked it — the engine scans
  the payload once and raises `HAS_NULLS`, so such values no longer aggregate as
  data. The empty symbol and the empty string are now their types' nulls:
  `is_null_at` reports them, but `get` returns the empty atom rather than the
  null singleton, so `to_vec::<String>()` keeps working and
  `to_vec::<Option<String>>()` yields `None` for them. `set_null(idx, false)` is
  a no-op in the core; overwrite the element with `set` instead. The docs no
  longer describe a "null bitmap": nulls are sentinels behind a `HAS_NULLS`
  fast-path hint.

- **A failed `TcpClient::connect` says why.** Every negative return from the
  core collapsed into `connect to {host}:{port} failed`, which reads the same
  whether nothing was listening, the password was wrong, or the peer speaks a
  wire version this build would misparse every atom of. The core distinguishes
  six causes — v2.6.1 added two of them — so the message now ends in
  `connection refused`, `authentication failed`, `wire version mismatch`,
  `timed out`, or the OS error text, the same shape `QConnection::connect_with`
  has always used for its own three codes. Two of those read less plainly than
  they look: `timed out` also covers a server that is alive but busy inside a
  long evaluation, because the core folds `EAGAIN`/`EWOULDBLOCK` in with
  `ETIMEDOUT`, and a host that fails to resolve surfaces as `No route to host`,
  which is the `errno` the core stamps on that failure. `rayforce-sys` gained
  `RAY_IPC_ERR_*` constants for the codes, mirroring the `Q_ERR_*` ones — the
  public header declares no contract for them, so they are maintained by hand
  against `connect_fail_code()` in the core, and an unrecognised code still
  falls through to `connection refused`. One cause stays out of reach:
  `server requires authentication` needs a null password, and an empty `&str`
  arrives as a valid pointer to an empty string.

- **`QConnection` no longer takes the process down when a q peer disappears.**
  The `rayforce-q` pin moves off the 2.1.1 tag to `1eabaf4` — six fixes to
  `q.c`, the one file of that repo this crate compiles, and no tag carries them
  yet. Writing to a closed peer used to raise `SIGPIPE`, whose default
  disposition kills the process: a library has no business doing that to its
  host, and `q_send_all` now passes `MSG_NOSIGNAL` (`SO_NOSIGPIPE` on the BSDs).
  A reply is accepted only when the frame says it is one, instead of any message
  type being decoded as the answer to the request in flight. A q identity reply
  (`::`, what an assignment answers) decodes to the null object rather than
  failing the exchange with "unsupported wire type". A native `RAY_DICT` result
  now encodes, where the serializer had no branch for it and gave up. And a
  malformed reply whose decode left trailing bytes freed an error object through
  `ray_release` rather than `ray_error_free`. `q.h` is untouched, so nothing in
  this crate's FFI declarations moves.

- **`count (distinct …)` counts a null as a value inside `by:` groups.** The
  v2.6.1 core retires the per-group kernel's null-skipping arm: a grouped
  `count distinct` over a null-bearing column now answers one more than it did,
  matching what the ungrouped form has always returned. The old convention was
  not even self-consistent — the serial, partitioned and per-group-buffer
  kernels disagreed, so the answer moved with the row count, the group count and
  the core count. Nothing in this crate's surface changes; the numbers coming
  back from `Select::by(…)` do.

- **The rest of the v2.6.1 engine deltas that reach this crate.** `.csv.read`
  also accepts Rayfall's dotted temporal spellings (`2024.01.02`,
  `2024.01.02D01:02:03`) alongside the ISO forms the CSV writer emits, so a file
  written by `dump` round-trips. `if` with a null branch no longer writes an
  ordinary huge number where a null belongs — a null atom stays null across
  widths, and an `F64` past the `int64` range narrows to the integer null rather
  than an undefined cast. A periodic timer that overruns its period re-arms at
  the next deadline instead of replaying every fire it missed, and a failing
  callback prints `timer <id>: error: <code>: <message>`. The engine binary now
  exits 1 when `-p` cannot bind, rather than running the script and exiting 0
  with no listener — relevant to `tests/ipc.rs`, which spawns one. `update
  where:` and `upsert` write in place on a *named* flat table; the builders here
  pass a table value rather than a quoted name, so they keep taking the copy
  path and are unaffected.

- **The v2.6.2 engine deltas that reach this crate.** A `Value::slice` of a
  vector holding nulls inherits its parent's `HAS_NULLS` hint; before, every
  gate that reads the bit took the window for null-free, so an aggregate over it
  folded the sentinel in as a value. `is_null_at` on a slice already asked the
  parent and is unchanged. `Table::save_splayed` derives the on-disk bit from
  the payload rather than trusting the in-memory header, so a column holding a
  sentinel reloads with its nulls. `nil?` (`Operation::NilQ`) is element-wise
  outside queries as it always was inside them: over a vector or a list it
  answers a `B8` vector, where it used to answer `false`. The parser rejects a
  symbol, keyword, name or number glued to a quote, a colon or another name
  character — `['a:1]` is a parse error rather than the two symbols `a` and `1`,
  and so is `0Na` — so Rayfall text handed to `eval` must separate its tokens.
  `Table::load_parted` no longer reads a calendar-impossible directory such as
  `2024.02.31` as a date partition, which it used to normalise silently into
  `2024.03.02`; a root holding one falls back to symbol partitions. `.log.write`
  is refused inside an auto-journaled IPC evaluation. The rest lives in the
  engine binary rather than this crate's surface: the per-connection transmit
  backlog is configurable (`.ipc.txlimit`, 256 MiB by default — the old fixed
  cap), `.mc.sub` no longer requires a filter argument, and a script or piped
  session stays alive until its pending timers are spent.

- **The v2.7.0 and v2.8.0 engine deltas that reach this crate.** A grouped
  `select` that matches no row keeps every aggregate column and every literal
  projection column, so an empty result has the same shape as a populated one
  instead of losing columns. Every sort path keeps equal keys in source order,
  and `pivot` emits its index rows and pivot columns in first-seen order.
  Grouped `var` / `stddev` are computed numerically stably, and `pearson_corr`
  answers null when either side has no variance rather than a division
  artefact. `count (distinct …)` accepts a symbol-vector `by:`. Integer atoms
  order as `i64` — the integer arms of range comparison no longer round-trip
  through `f64`. `Table::load_parted` orders integer partitions by value and
  rejects a directory name past `i64` as corrupt. The table key map that
  `upsert` builds is now kept on the table and maintained across in-place
  insert, non-key update and single-row upsert, so repeated keyed upserts stop
  rebuilding it; copying a table drops it, and `delete` — new in v2.7.0, in
  place on a named table like `update where:` — keeps it. `find`, `in` and dict
  `at` consult a hash index when one is attached, admit `STR` needles, and
  carry the index across `concat`. On the wire, `.ipc.open` takes an options
  dict with a `compress` threshold, loopback and UNIX-domain links are never
  compressed, `.ipc.on.close` fires for outbound connections too, and
  `.ipc.handle` reports the direction; `TcpClient` itself is unchanged, since
  `ray_ipc_connect` keeps its signature and the threshold variant is private to
  the core. The core's legacy IPC server API (`ray_ipc_server_t`,
  `ray_ipc_poll`) is gone; it was private and this crate never bound it. The
  rest lives in the engine binary: `RAYFORCE_HOME` as the fallback root for
  relative paths, datalog integer arithmetic checked to `0Nl` on overflow and
  division by zero, journal archives preserved when rolls share a timestamp,
  and a multicast framing failure that no longer drops subscribers.

- **A core-flavour switch rebuilds a `RAYFORCE_SRC` checkout from scratch.**
  Release and debug objects share every filename and `make` tracks headers but
  not flags, so a flavour flip would otherwise archive a mixed library. The
  build script now drops every object under the core's `src/` and the
  `librayforce.a` beside them on the first build after the flags change, and
  records them in an untracked `.stamp` file — in your own checkout as well as
  under `OUT_DIR`, which previously had the only such check. Nothing tracked by
  git is touched.

- **Breaking: `Runtime::scope` replaces `Runtime::new`.** `Runtime::new` is
  private; the only way to a runtime is
  `Runtime::scope(|rt| { … })`, which creates it, hands the closure a
  `&Runtime` you cannot drop or move out of, and tears it down when the closure
  returns — on the error path and on unwind alike. A nested scope errors rather
  than starting a second runtime. Migration is mechanical: delete
  `let _rt = Runtime::new()?;`, wrap the body, end it with `Ok(())`.

- **Nothing engine-backed leaves a scope.** `Runtime::scope` requires `Send` of
  its return type and of the closure, and `Value`, `Table`, `Fn`, `TcpClient`
  and `QConnection` are all `!Send` — so returning one, or assigning one into a
  variable declared outside, is a compile error reading `required by a bound in
  Runtime::scope`. The cost is that an unrelated `!Send` capture (an `Rc`, a
  `RefCell` borrow) is refused too, with a diagnostic about threads when no
  thread is involved; construct such values inside the closure, or move them in.

- **Breaking: `is_live()` is now `on_runtime_thread()`**, and answers a
  per-thread question rather than a per-process one. A live runtime is required
  for everything except reading and dropping handles you already hold: `eval`,
  `set_global`, `get_global`, the value constructors and the connection
  constructors all answer to this one predicate, which is true only inside a
  scope *and* only on the thread that entered it. A `false` result does not mean
  a runtime can be created — one may be live on another thread, and
  `Runtime::scope` says so.

### Fixed

- **Engine calls from another thread are refused instead of segfaulting.** The
  liveness flag was a process-wide `AtomicBool`, but everything it guards is
  thread-local: the core's VM (`__VM`) and heap (`ray_tl_heap`) both are. So
  inside a scope, any other thread saw a live runtime and every guard passed —
  `std::thread::spawn(|| rayforce::eval("(+ 1 1)"))` crashed in `ray_eval_str`,
  which dereferences `__VM` with no null check, from safe code with no `unsafe`
  anywhere. Constructors were quieter but not better: off-thread
  `Value::sym("hello")` succeeded, allocating into a per-thread heap that no
  `ray_runtime_destroy` would ever unmap. The guard is now a thread-local, so
  those calls panic naming the thread; creating a runtime stays process-wide,
  because the core's `__RUNTIME` is an unguarded global that a second
  `ray_runtime_create` would overwrite in silence.

- **A `Value` can no longer outlive its `Runtime`.** Dropping the runtime
  unmaps the engine heap, so a handle still alive afterwards released into
  memory that is no longer mapped. No check at the point of use could have
  helped: `ray_t.rc` counts references to an *object*, while
  `ray_runtime_destroy` munmaps every pool without consulting it, and by the
  time a stale handle is used the thing to check is the pointer — which is what
  became invalid. `Runtime::scope` removes the shape instead: the closure's
  locals are dropped before the runtime is, and its `Send` bounds stop a value
  leaving. `Value` stays one pointer wide, with no bookkeeping on clone or drop.

- **The connection types are confined to their scope too.** `TcpClient` and
  `QConnection` had no liveness tracking of any kind, so a client outliving its
  `Runtime` called `ray_ipc_close` / `q_close` against an unmapped heap. Both
  are now `!Send`/`!Sync` with `compile_fail` markers pinning it, which is what
  the scope's bounds read, and both `Drop`s run before the runtime's.

- **Building a value requires a live `Runtime`.** `Value::i64(1)` with no runtime
  was safe Rust calling straight into the engine with no check at all. It did not
  crash, which is why it went unnoticed: `ray_alloc` lazily maps a heap when none
  exists, so the value landed in an orphan one. The sharp case was symbols, which
  are runtime-scoped — `Value::sym("hello")` returned an *empty* symbol, dropping
  the string with no error anywhere.

- **The runtime tears down its event loop.** `TcpClient::connect` installs a
  poll on first use and `ray_runtime_destroy` does not touch it, so it leaked.
  `Runtime`'s `Drop` now takes it down first, while the heap it releases
  selector state into is still there.

- **`QConnection` is `!Send`/`!Sync`**, like every other handle in the crate.
  It was a bare file descriptor, so it inferred both, while `execute` interns
  symbols and builds engine objects that belong to the runtime's thread.

- Building with `--no-default-features` (no `chrono`) is now warning-free.


## 1.0.1

### Added

- **Decode Q wire messages from an external transport.** New
  [`q::decode_response`](https://rs.rayforcedb.com/content/documentation/ipc.html) turns a complete Q IPC message
  (8-byte wire header + body, compressed or not) into a `Value`. This lets
  socket I/O live in a separate transport thread that owns a plain `TcpStream`
  and just moves bytes, while deserialization into engine objects stays on the
  thread that owns the `Runtime`. Q server-side errors surface as `Err`.


## 1.0.0

Initial release of the Rust bindings for RayforceDB v2.

### Added

- **Value model.** A single reference-counted [`Value`](https://rs.rayforcedb.com/content/documentation/data-types/values.html)
  handle (`Clone` = retain, `Drop` = release) covering all atom types — bool,
  `u8`, `i16`/`i32`/`i64`, `f32`/`f64`, symbol, string, date, time, timestamp,
  and GUID — plus typed nulls.
- **Containers.** Vectors with zero-copy `as_slice::<T>()` reads, lists, and
  dictionaries.
- **Tables.** [`Table::new`](https://rs.rayforcedb.com/content/documentation/table/overview.html) from typed columns, column/row
  accessors, `head`/`tail`/`take`, and inner/left/asof joins.
- **Query DSL.** A fluent builder over `select` and `update` with `col(..)`
  expressions, arithmetic operator overloads, comparison and aggregation
  methods, filtering, grouping (`by`), and ordering.
- **CSV & splayed I/O.** `read_csv` / `write_csv`, plus `save_splayed`,
  `load_splayed`, and `load_parted` for on-disk columnar data.
- **Serialization.** [`Value::serialize`](https://rs.rayforcedb.com/content/documentation/serialization.html) /
  `Value::deserialize` round-trips using RayforceDB's native wire format.
- **Conversions.** `ToValue` / `FromValue` for native Rust types and an optional
  `chrono` feature (default) for temporal interop.
- **IPC client.** [`TcpClient`](https://rs.rayforcedb.com/content/documentation/ipc.html) to connect to a running RayforceDB
  server, `execute` queries, and `send` / `send_async` values.

### Notes

- A single live `Runtime` per process; `Value`, `Table`, and `TcpClient` are
  `!Send`/`!Sync`.
- An embedded IPC server, window joins, pivots, and feature-gated
  dataframe/SQL plugins are planned for future releases.
