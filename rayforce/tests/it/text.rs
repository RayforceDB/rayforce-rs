//! Text: symbols and strings are written with `sym` and `string`, read as a
//! `TextBuf` copy of their exact bytes or lent to a closure as `Text`
//! borrowed from the engine, and the empty value is the core's null.

use std::collections::{BTreeSet, HashSet};

use rayforce::text::{string, sym, Symbol, Text, TextBuf};
use rayforce::types::{Elem, Str, Sym, Table, Type, Vector};
use rayforce::{table, ErrorCode, Runtime, Value};

// A string that is not UTF-8 arrives as the q and IPC decoders build one:
// from a frame, here one whose element `ab` is patched to `a` and 0xff.
#[test]
fn a_string_that_is_not_utf8_reads_raw_strict_and_lossy() {
    Runtime::scope(|rt| {
        let mut frame = Value::<Vector<Str>>::try_from([string("ab")])?.serialize()?;
        let at = frame.windows(2).position(|w| w == b"ab");
        frame[at.expect("the frame holds `ab`") + 1] = 0xff;
        let v: Value<Vector<Str>> = Value::deserialize(rt, &frame)?.try_into()?;
        v.with_text(0, |text| {
            let text = text.expect("a string that is not empty");
            assert_eq!(text.as_bytes(), b"a\xff");
            let err = text.as_str().unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "{err}");
            assert_eq!(text.to_string_lossy(), "a\u{fffd}");
            assert_eq!(format!("{text:?}"), r#""a\xFF""#);
        })?;
        // The copies keep the bytes; `String` refuses them.
        let copy = v.get(0)?.flatten().expect("a string that is not empty");
        assert_eq!(copy.as_bytes(), b"a\xff");
        assert_eq!(copy.to_string_lossy(), "a\u{fffd}");
        let back = copy.clone().into_string().unwrap_err();
        assert_eq!(back, copy, "into_string gives the buffer back");
        let iterated: Vec<Option<TextBuf>> = v.iter().collect();
        assert_eq!(iterated, [Some(copy)]);
        let atom = Value::try_from(string(b"a\xff"))?;
        assert_eq!(
            String::try_from(&atom).unwrap_err().code(),
            ErrorCode::Domain
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn string_takes_raw_bytes_and_stores_them_exactly() {
    Runtime::scope(|_rt| {
        let bytes = [b'a', 0xff, b'b'];
        let atom = Value::try_from(string(&bytes[..]))?;
        assert_eq!(atom.ty(), Type::Atom(Elem::Str));
        assert!(atom.with_text(|t| t.unwrap().as_bytes() == b"a\xffb")?);
        let v = Value::<Vector<Str>>::try_from([string(&bytes[..]), string("c")])?;
        assert_eq!(
            v.with_text(0, |t| t.unwrap().as_bytes() == b"a\xffb")?,
            Some(true)
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_text_atom_read_takes_a_symbol_or_a_string() {
    Runtime::scope(|_rt| {
        let s = Value::try_from(sym("AAPL"))?;
        let t = Value::try_from(string("AAPL"))?;
        assert_eq!(s.ty(), Type::Atom(Elem::Sym));
        assert_eq!(t.ty(), Type::Atom(Elem::Str));
        assert_eq!(String::try_from(&s)?, "AAPL");
        assert_eq!(String::try_from(&t)?, "AAPL");
        assert!(s.with_text(|t| t.unwrap() == "AAPL")?);
        assert_eq!(Option::<String>::try_from(&s)?.as_deref(), Some("AAPL"));
        let one = Value::try_from(1i64)?;
        let err = String::try_from(&one).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type);
        assert_eq!(err.to_string(), "type: expected sym or str, found i64");
        let err = one.with_text(|_| ()).unwrap_err();
        assert_eq!(err.to_string(), "type: expected sym or str, found i64");
        Ok(())
    })
    .unwrap();
}

/// A `Symbol` reads a symbol atom alone, a string atom refused, and copies
/// its text out; it writes back a symbol atom.
#[test]
fn a_symbol_reads_a_symbol_atom_alone_and_writes_one_back() {
    Runtime::scope(|rt| {
        let aapl = Symbol::try_from(&Value::try_from(sym("AAPL"))?)?;
        assert_eq!(&*aapl, "AAPL");
        assert_eq!(aapl, "AAPL");
        let owned: Symbol = rt.eval("'MSFT")?.try_into()?;
        assert_eq!(owned.len(), 4, "derefs to str");

        let err = Symbol::try_from(&Value::try_from(string("AAPL"))?).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type);
        assert_eq!(err.to_string(), "type: expected sym, found str");
        let err = Symbol::try_from(Value::try_from(1i64)?).unwrap_err();
        assert_eq!(err.to_string(), "type: expected sym, found i64");

        let back = Value::from(aapl.clone());
        assert_eq!(back.ty(), Type::Atom(Elem::Sym));
        assert_eq!(back.to_string(), "AAPL");
        assert_eq!(String::from(aapl), "AAPL");
        Ok(())
    })
    .unwrap();
}

/// A null reads as `String` reads it: `Symbol` refuses it, and
/// `Option<Symbol>` reads `None`, a string null refused.
#[test]
fn a_null_symbol_reads_none_and_is_refused_as_a_symbol() {
    Runtime::scope(|_rt| {
        for null in [Value::typed_null(Elem::Sym)?, Value::null()] {
            assert_eq!(Option::<Symbol>::try_from(&null)?, None, "{null:?}");
            let err = Symbol::try_from(null).unwrap_err();
            assert_eq!(err.to_string(), "type: expected sym, found null");
        }
        let err = Option::<Symbol>::try_from(Value::typed_null(Elem::Str)?).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type);
        Ok(())
    })
    .unwrap();
}

#[test]
fn empty_text_is_the_cores_null_and_reads_none() {
    Runtime::scope(|_rt| {
        for null in [
            Value::typed_null(Elem::Sym)?,
            Value::typed_null(Elem::Str)?,
            Value::null(),
        ] {
            assert_eq!(Option::<String>::try_from(&null)?, None, "{null:?}");
            assert!(null.with_text(|t| t.is_none())?, "{null:?}");
            let err = String::try_from(&null).unwrap_err();
            assert_eq!(err.to_string(), "type: expected sym or str, found null");
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn writing_empty_text_is_refused_and_names_the_null() {
    Runtime::scope(|_rt| {
        let err = Value::try_from(sym("")).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        assert_eq!(
            err.to_string(),
            "range: an empty symbol is the core's Sym null; write Sym::NULL to store a null"
        );
        let err = Value::try_from(string("")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "range: an empty string is the core's Str null; write Str::NULL to store a null"
        );
        let err = Value::<Vector<Sym>>::try_from([sym("a"), sym("")]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "range: an empty symbol at index 1 is the core's Sym null; write Sym::NULL to store a null"
        );
        let err = Value::<Vector<Str>>::try_from(vec![string("")]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "range: an empty string at index 0 is the core's Str null; write Str::NULL to store a null"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn the_text_nulls_write_a_null_that_reads_none() {
    Runtime::scope(|rt| {
        let s = Value::try_from(Sym::NULL)?;
        assert_eq!(s.ty(), Type::Atom(Elem::Sym));
        assert!(s.is_null());
        let t = Value::try_from(Str::NULL)?;
        assert_eq!(t.ty(), Type::Atom(Elem::Str));
        assert!(t.is_null());

        let syms = Value::<Vector<Sym>>::try_from([sym("a"), Sym::NULL])?;
        assert_eq!(syms.get(1)?, Some(None));
        let strs = Value::<Vector<Str>>::try_from([Str::NULL, string("b")])?;
        assert_eq!(strs.get(0)?, Some(None));
        // The core counts each as null.
        rt.set_global("syms", &syms)?;
        rt.set_global("strs", &strs)?;
        assert_eq!(rt.eval("(where (nil? syms))")?.to_string(), "[1]");
        assert_eq!(rt.eval("(where (nil? strs))")?.to_string(), "[0]");
        Ok(())
    })
    .unwrap();
}

#[test]
fn text_vectors_build_from_arrays_and_vecs_and_iterate() {
    Runtime::scope(|_rt| {
        let syms = Value::<Vector<Sym>>::try_from([sym("a"), sym("bb"), sym("ccc")])?;
        let strs = Value::<Vector<Str>>::try_from(vec![string("x"), string("yy")])?;
        assert_eq!(syms.ty(), Type::Vector(Elem::Sym));
        assert_eq!(strs.ty(), Type::Vector(Elem::Str));
        assert_eq!(syms.get(3)?, None, "None only past the end");

        let it = syms.iter();
        assert_eq!(it.len(), 3);
        let back: Vec<TextBuf> = syms.iter().rev().flatten().collect();
        assert_eq!(back, ["ccc", "bb", "a"]);
        let mut seen = Vec::new();
        for t in &strs {
            seen.push(t.map(TextBuf::into_string));
        }
        assert_eq!(seen, [Some(Ok("x".to_owned())), Some(Ok("yy".to_owned()))]);

        // Into a value of unknown kind too, by the argument rule.
        let any: Value = Value::try_from([sym("a")])?;
        assert_eq!(any.ty(), Type::Vector(Elem::Sym));
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_empty_element_of_a_text_vector_reads_none() {
    Runtime::scope(|rt| {
        let syms: Value<Vector<Sym>> = rt.eval("[a ' b]")?.try_into()?;
        let strs: Value<Vector<Str>> = rt.eval("[\"a\" \"\" \"b\"]")?.try_into()?;
        assert_eq!(syms.get(1)?, Some(None));
        assert_eq!(strs.get(1)?, Some(None));
        Ok(())
    })
    .unwrap();
}

#[test]
fn column_names_are_copied_text() {
    Runtime::scope(|_rt| {
        let t = table! { "sym" => [sym("a"), sym("b")], "px" => [1i64, 2] }?;
        let names: Vec<TextBuf> = t.column_names()?;
        assert_eq!(names, ["sym", "px"]);
        assert_eq!(names[0], *"sym");
        // Keys of a hashed or an ordered set, looked up by `&Text` too.
        let hashed: HashSet<TextBuf> = t.column_names()?.into_iter().collect();
        assert!(hashed.contains(&*names[1]));
        let ordered: BTreeSet<TextBuf> = t.column_names()?.into_iter().collect();
        assert_eq!(ordered.into_iter().collect::<Vec<_>>(), ["px", "sym"]);
        assert!(names[1] < names[0], "byte order: px before sym");
        Ok(())
    })
    .unwrap();
}

// A name that is not UTF-8 arrives in a frame; `column_names` copies its
// bytes as they are.
#[test]
fn a_column_name_that_is_not_utf8_reads_raw() {
    Runtime::scope(|rt| {
        let t = Value::table(["qz", "px"], [[1i64, 2], [3, 4]])?;
        let mut frame = t.serialize()?;
        let at = frame.windows(2).position(|w| w == b"qz");
        frame[at.expect("the frame holds `qz`") + 1] = 0xff;
        let back: Value<Table> = Value::deserialize(rt, &frame)?.try_into()?;
        let names = back.column_names()?;
        assert_eq!(names[0].as_bytes(), b"q\xff");
        assert!(names[0].as_str().is_err());
        assert_eq!(names[0].to_string_lossy(), "q\u{fffd}");
        assert_eq!(names[1], "px");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_lent_text_converts_to_its_owned_twin() {
    Runtime::scope(|_rt| {
        let v = Value::try_from(string(b"a\xff"))?;
        let owned: Option<TextBuf> = v.with_text(|t| t.map(Text::to_owned))?;
        let from: Option<TextBuf> = v.with_text(|t| t.map(TextBuf::from))?;
        assert_eq!(owned, from);
        assert_eq!(owned.expect("not the null").as_bytes(), b"a\xff");
        Ok(())
    })
    .unwrap();
}

#[test]
fn text_new_views_any_bytes_as_text_to_look_up_by() {
    let names: HashSet<TextBuf> = [TextBuf::from("px"), TextBuf::from("qty")].into();
    assert!(names.contains(Text::new("px")));
    assert!(!names.contains(Text::new(b"bid")));
    let raw = Text::new(b"a\xff");
    assert_eq!(raw.as_bytes(), b"a\xff");
    assert_eq!(
        Text::new("").as_bytes(),
        b"",
        "a text you make may be empty"
    );
}

#[test]
fn a_textbuf_converts_from_and_into_owned_bytes_without_a_copy() {
    let from_string = TextBuf::from(String::from("AAPL"));
    assert_eq!(from_string, "AAPL");
    assert_eq!(TextBuf::from("AAPL"), from_string);
    let bytes = vec![b'a', 0xff];
    let at = bytes.as_ptr();
    let buf = TextBuf::from(bytes);
    assert_eq!(buf.as_bytes(), b"a\xff");
    let back = Vec::<u8>::from(buf);
    assert_eq!(back.as_ptr(), at, "the bytes move, uncopied");
}

#[test]
fn text_and_textbuf_lend_their_bytes_and_their_text() {
    fn bytes<B: AsRef<[u8]> + ?Sized>(b: &B) -> &[u8] {
        b.as_ref()
    }
    fn text<T: AsRef<Text> + ?Sized>(t: &T) -> &Text {
        t.as_ref()
    }
    let buf = TextBuf::from("px");
    let lent: &Text = &buf;
    assert_eq!(bytes(&buf), b"px");
    assert_eq!(bytes(lent), b"px");
    assert_eq!(text(&buf), lent);
    assert_eq!(text(lent), lent);
    // What a read gave writes back as a string, bytes and all.
    Runtime::scope(|_rt| {
        let raw = TextBuf::from(vec![b'a', 0xff]);
        let v = Value::try_from(string(&raw))?;
        assert!(v.with_text(|t| t == Some(&*raw))?);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_cloned_text_iterator_goes_on_from_where_it_was() {
    Runtime::scope(|_rt| {
        let v = Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?;
        let mut it = v.iter();
        assert_eq!(it.next(), Some(Some(TextBuf::from("a"))));
        let rest: Vec<_> = it.clone().flatten().collect();
        assert_eq!(rest, ["b", "c"]);
        assert_eq!(it.next_back(), Some(Some(TextBuf::from("c"))));
        assert_eq!(it.len(), 1);
        Ok(())
    })
    .unwrap();
}
