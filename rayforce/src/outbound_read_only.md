A connection made out of the runtime that sets no `read_only` of its own runs
what its peer pushes by the servers the runtime has served by then, in either
order:

| Native server | q server | The connection is |
|---|---|---|
| none | none | writable |
| writable | none | writable |
| read-only | none | read-only |
| none | writable | writable |
| none | read-only | read-only |
| writable | writable | writable |
| writable | read-only | read-only |
| read-only | writable | writable |
| read-only | read-only | read-only |

So the q server's setting holds, and the native server's only while there is
no q server: a read-only native server beside a writable q server leaves the
connection writable. That is so for an
[`ipc::Connection`](crate::ipc::Connection), a q connection from
[`q::Connection::attach`](crate::q::Connection::attach), and Rayfall's
`.ipc.open` and `.q.connect`. A connection keeps what it got when it was made.
A server that was closed or dropped still counts, and of two native servers,
the second served after the first was dropped, the later one does.
