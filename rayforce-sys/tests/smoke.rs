//! Linkage + liveness smoke test for the raw FFI.
//!
//! Proves the static `librayforce.a` links and the core actually runs: spin up
//! a runtime, evaluate `1+1`, and read back the formatted result.

use std::ffi::{CStr, CString};

#[test]
fn eval_one_plus_one() {
    unsafe {
        let rt = rayforce_sys::ray_runtime_create(0, std::ptr::null_mut());
        assert!(!rt.is_null(), "runtime creation failed");

        let src = CString::new("(+ 1 1)").unwrap();
        let result = rayforce_sys::ray_eval_str(src.as_ptr());
        assert!(!result.is_null(), "eval returned null");

        // Format the result to a STR atom and read its bytes.
        let formatted = rayforce_sys::ray_fmt(result, 1);
        assert!(!formatted.is_null(), "ray_fmt returned null");

        let ptr = rayforce_sys::ray_str_ptr(formatted);
        assert!(!ptr.is_null(), "ray_str_ptr returned null");
        let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
        assert!(
            text.contains('2'),
            "expected formatted result to contain '2', got {text:?}"
        );

        rayforce_sys::ray_runtime_destroy(rt);
    }
}

/// The header's version constants are the ones the library was compiled
/// with: bindgen reads `rayforce.h`, whose fallback is 0.0.0 unless the
/// version is defined on the command line, as `make lib` defines it.
#[test]
fn version_constants_are_the_compiled_core_version() {
    // SAFETY: each answers a constant compiled into the library.
    let compiled = unsafe {
        (
            rayforce_sys::ray_version_major(),
            rayforce_sys::ray_version_minor(),
            rayforce_sys::ray_version_patch(),
        )
    };
    let header = (
        rayforce_sys::RAY_VERSION_MAJOR,
        rayforce_sys::RAY_VERSION_MINOR,
        rayforce_sys::RAY_VERSION_PATCH,
    );
    assert_ne!(compiled, (0, 0, 0), "the library reports no version");
    assert_eq!(
        (
            i64::from(header.0),
            i64::from(header.1),
            i64::from(header.2)
        ),
        (
            i64::from(compiled.0),
            i64::from(compiled.1),
            i64::from(compiled.2)
        )
    );
    assert_eq!(
        rayforce_sys::RAY_VERSION_NUMBER,
        header.0 * 10000 + header.1 * 100 + header.2
    );
}

/// `RAY_IPC_OPEN_OPTS_DEFAULT` holds what the header's macro does: the peer
/// decides on compression, `(size_t)-2`, where a zero would compress every
/// frame; the other fields are 0, each its automatic choice.
#[test]
fn the_connect_defaults_are_the_headers() {
    let opts = rayforce_sys::RAY_IPC_OPEN_OPTS_DEFAULT;
    assert_eq!(opts.compress_threshold, usize::MAX - 1);
    assert_eq!(
        (opts.timeout_ms, opts.keepalive_ms, opts.transport),
        (0, 0, 0)
    );
}

/// The `RAY_FN_*` constants in `unstable` are the attributes `ray_fn_unary`
/// and `ray_fn_vary` take, typed as their `uint8_t`, generated from the
/// core's header. eval.h's `RAY_FN_COMPILED` and `RAY_FN_CAPALL`, a lambda's
/// own flags, and env.h's `RAY_FN_NAME_INLINE`, a name length, share the prefix
/// and are no attribute.
#[test]
fn the_fn_constants_are_the_fn_attributes() {
    let _: u8 = rayforce_sys::unstable::RAY_FN_ROWWISE;
    let generated = include_str!(concat!(env!("OUT_DIR"), "/unstable.rs"));
    assert!(
        generated.contains("const RAY_FN_ROWWISE:"),
        "a generated attribute reads as `const NAME:`"
    );
    for name in ["RAY_FN_COMPILED", "RAY_FN_CAPALL", "RAY_FN_NAME_INLINE"] {
        assert!(
            !generated.contains(&format!("const {name}:")),
            "{name} is no fn attribute"
        );
    }
}
