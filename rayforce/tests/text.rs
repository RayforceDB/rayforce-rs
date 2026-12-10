//! Text: symbols and strings are written with `sym` and `string`, read as
//! `Text` borrowed from the engine, and the empty value is the core's null.

use rayforce::{string, sym, Elem, ErrorCode, Runtime, Str, Sym, Table, Text, Type, Value, Vector};

// A string that is not UTF-8 arrives as the q and IPC decoders build one:
// from a frame, here one whose element `ab` is patched to `a` and 0xff.
#[test]
fn a_string_that_is_not_utf8_reads_raw_strict_and_lossy() {
    Runtime::scope(|_rt| {
        let mut frame = Value::<Vector<Str>>::try_from([string("ab")])?.serialize()?;
        let at = frame.windows(2).position(|w| w == b"ab");
        frame[at.expect("the frame holds `ab`") + 1] = 0xff;
        let v: Value<Vector<Str>> = Value::deserialize(&frame)?.try_into()?;
        let text = v.get(0).flatten().expect("a string that is not empty");
        assert_eq!(text.as_bytes(), b"a\xff");
        let err = text.as_str().unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        assert_eq!(text.to_string_lossy(), "a\u{fffd}");
        assert_eq!(format!("{text:?}"), r#""a\xFF""#);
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
        assert_eq!(<&Text>::try_from(&atom)?.as_bytes(), b"a\xffb");
        let v = Value::<Vector<Str>>::try_from([string(&bytes[..]), string("c")])?;
        assert_eq!(v.get(0).flatten().map(Text::as_bytes), Some(&b"a\xffb"[..]));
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
        assert_eq!(<&Text>::try_from(&s)?, "AAPL");
        assert_eq!(<&Text>::try_from(&t)?.as_str()?, "AAPL");
        assert_eq!(
            Option::<&Text>::try_from(&s)?.map(Text::as_bytes),
            Some(&b"AAPL"[..])
        );
        let err = <&Text>::try_from(&Value::try_from(1i64)?).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type);
        assert_eq!(err.to_string(), "type: expected sym or str, found i64");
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
            assert_eq!(Option::<&Text>::try_from(&null)?, None, "{null:?}");
            let err = <&Text>::try_from(&null).unwrap_err();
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
        assert_eq!(syms.get(1), Some(None));
        let strs = Value::<Vector<Str>>::try_from([Str::NULL, string("b")])?;
        assert_eq!(strs.get(0), Some(None));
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
        assert_eq!(syms.get(3), None, "None only past the end");

        let it = syms.iter();
        assert_eq!(it.len(), 3);
        let back: Vec<&str> = syms
            .iter()
            .rev()
            .flatten()
            .map(|t| t.as_str().unwrap())
            .collect();
        assert_eq!(back, ["ccc", "bb", "a"]);
        let mut seen = Vec::new();
        for t in &strs {
            seen.push(t.map(Text::as_bytes));
        }
        assert_eq!(seen, [Some(&b"x"[..]), Some(&b"yy"[..])]);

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
        assert_eq!(syms.get(1), Some(None));
        assert_eq!(strs.get(1), Some(None));
        Ok(())
    })
    .unwrap();
}

#[test]
fn column_names_are_text_reads() {
    Runtime::scope(|_rt| {
        let t = Value::table(
            &["sym", "px"],
            &[
                Value::try_from([sym("a"), sym("b")])?,
                Value::try_from([1i64, 2])?,
            ],
        )?;
        let names: Vec<&Text> = t.column_names();
        assert_eq!(names, ["sym", "px"]);
        Ok(())
    })
    .unwrap();
}

// A name that is not UTF-8 arrives in a frame; it reads back as its bytes,
// where `column_names` decoded it into U+FFFD.
#[test]
fn a_column_name_that_is_not_utf8_reads_raw() {
    Runtime::scope(|_rt| {
        let t = Value::table(
            &["qz", "px"],
            &[Value::try_from([1i64, 2])?, Value::try_from([3i64, 4])?],
        )?;
        let mut frame = t.serialize()?;
        let at = frame.windows(2).position(|w| w == b"qz");
        frame[at.expect("the frame holds `qz`") + 1] = 0xff;
        let back: Value<Table> = Value::deserialize(&frame)?.try_into()?;
        let names = back.column_names();
        assert_eq!(names[0].as_bytes(), b"q\xff");
        assert!(names[0].as_str().is_err());
        assert_eq!(names[1], "px");
        Ok(())
    })
    .unwrap();
}
