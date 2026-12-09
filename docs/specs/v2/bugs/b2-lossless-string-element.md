# fix(vector): reading a string-vector element rewrites non-UTF-8 bytes

Reading one element of a string vector returns a string atom whose bytes differ from the stored ones whenever they are
not valid UTF-8. `Value::get` on a `STR` vector (`rayforce/src/vector.rs:326`) copies the element through
`String::from_utf8_lossy`, which replaces each invalid sequence with U+FFFD, and builds the atom from that.

Strings in the core are bytes. A value read from an IPC peer, a file or `deserialize` can hold any bytes, and a
round trip through `get` corrupts them silently.

Expected: the element atom holds the stored bytes exactly. The fix builds it from the raw bytes, through
`ray_str(ptr, len)`.

Test: no public constructor builds a string holding invalid UTF-8, since they all take `&str`. So the test serializes
`str_vec(&["ab"])`, patches one byte of the element to `0xff`, deserializes the frame, calls `get(0)`, serializes the
atom, and compares its bytes with the patched ones.

`as_string`, `as_sym` and `Table::column_names` decode lossily as well. Their replacements (`as_str`, `as_bytes`,
`to_string_lossy`) belong to [S08](../08-element-values-nulls-text-time.md) (Element values: nulls, text, time), so this fix covers only the silent rewrite of
stored data.

Blocks: [S08](../08-element-values-nulls-text-time.md) (Element values: nulls, text, time), which rewrites text reads on top of this fix.
