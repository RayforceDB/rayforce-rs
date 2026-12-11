//! Build script for `rayforce-sys`.
//!
//! 1. Locates the RayforceDB v2 core + `rayforce-q` source trees. Both ship
//!    inside this crate as git submodules under `vendor/` (see [`core_src_dir`]
//!    / [`q_src_dir`]), so a build never touches the network — docs.rs and
//!    other sandboxes have none.
//! 2. Stages the core into `OUT_DIR` ([`stage_core`]) and builds the static
//!    library `librayforce.a` there via the core's `make lib` (incremental — a
//!    no-op when objects are up to date).
//! 3. Emits the static link directives.
//! 4. Generates Rust bindings with `bindgen`, from the core's public header
//!    plus the private ones declaring [`INTERNAL_FNS`].

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Version stamped into the vendored core at compile time. The core's Makefile
/// normally takes the newest `vX.Y.Z` tag of its repository (`Makefile:26`),
/// but a crate unpacked from crates.io has no git history — without this the
/// core would report itself as `0.0.0`.
///
/// When `vendor/rayforce` is pinned to a release, as now, this is that release's tag.
/// When it is pinned to a `dev` commit, it is the newest release that
/// commit contains, which is what the core's own Makefile stamps on it.
/// Release tags sit on `master`: a dev commit contains one when the release
/// commit is in its history, or the release commit's parent with the same
/// tree, the release PR's head, is. CI asserts either form, see
/// `scripts/check-vendored-pin.sh` and the "Check vendored core pin" step in
/// `.github/workflows/ci.yml`.
const CORE_VERSION: &str = "3.5.0";

/// Commit the `vendor/rayforce` submodule is pinned to, stamped alongside
/// [`CORE_VERSION`]. Also checked by CI's "Check vendored core pin" step.
///
/// This must be passed explicitly for the same reason as the version, and for
/// one more: `Makefile:34` resolves it with `git rev-parse --short HEAD`, and
/// git searches *upward* from the working directory. Since the core is built
/// under OUT_DIR, an unset value does not fall back to "unknown" — it silently
/// reports the HEAD of whatever unrelated repository happens to enclose the
/// build directory.
const CORE_COMMIT: &str = "61a56d8";

/// Warning flags for the vendored core build — the core's own `WARNS_BASE`
/// (`Makefile:44`) minus `-Werror`. Consumers compile this with whatever
/// toolchain they happen to have, and a new diagnostic from a future compiler
/// should not be a hard failure inside someone else's dependency tree. The
/// core's own CI is where `-Werror` belongs. (Its `WARNS`, `Makefile:59`, adds
/// a demotion of clang's AVX10 feature-promotion warning that only matters
/// under `-Werror`.)
const CORE_WARNS: &str = "-Wall -Wextra -Wstrict-prototypes -Wno-unused-parameter";

/// Core headers outside `include/` that declare [`INTERNAL_FNS`]. Private to
/// the core, but they ship in this crate alongside the sources they belong to
/// (`Cargo.toml`'s `vendor/rayforce/src/**/*.h`), and each parses standalone
/// given `include/` and `src/` on the header search path.
const CORE_PRIVATE_HEADERS: &[&str] = &[
    "lang/eval.h",
    "lang/internal.h",
    "ops/ops.h",
    "store/serde.h",
    "core/ipc.h",
    "core/poll.h",
    "core/sock.h",
    "lang/env.h",
    "mem/heap.h",
    "store/enccol.h",
    "lang/format.h",
];

/// Symbols the safe crate calls that `include/rayforce.h` does not declare.
/// They are exported by `librayforce.a` all the same, and are read from
/// [`CORE_PRIVATE_HEADERS`] rather than redeclared here — C linkage matches on
/// name alone, so a hand-copied signature that drifts from the core is
/// undefined behavior with no diagnostic anywhere in the build.
///
/// Everything else bindgen generates comes from the public header, into the
/// crate root. This list, with the `ray_ipc_header_t` type, the `RAY_LAZY` and
/// `RAY_IPC_MSG_SYNC` constants and the `RAY_FN_*` attributes allowlisted
/// beside it in `main`, is the entire deliberate exception to that, generated
/// into `unstable`, so a core bump that renames or removes one of these fails
/// the build rather than passing silently.
///
/// The serve guard's watcher alone uses `ray_cancel_request`, `ray_ipc_request_kind` and
/// `ray_sock_peer_closed`; they go once a core release has RayforceDB/rayforce#2505 (#89).
const INTERNAL_FNS: &[&str] = &[
    // src/lang/eval.h — evaluate an already-compiled AST object
    "ray_eval",
    // src/lang/internal.h — CSV + on-disk table I/O
    "ray_read_csv_fn",
    "ray_write_csv_fn",
    "ray_set_splayed_fn",
    "ray_get_splayed_fn",
    "ray_get_parted_fn",
    // src/ops/ops.h — materialize a lazy DAG result
    "ray_lazy_materialize",
    // src/ops/ops.h — cancel the IPC request being evaluated, as its client's
    // cancel byte does; async-signal-safe, so callable from any thread. The
    // serve guard's watcher cancels with it for a budget or a hang-up, rather
    // than with `ray_request_interrupt`: a sync send the request waits in
    // forwards this cancel to its server once and leaves it set, whereas a sync
    // send takes the process cancel for itself and the request runs on.
    "ray_cancel_request",
    // src/store/serde.h — serialize / deserialize a U8 vector with IPC header
    "ray_ser",
    "ray_de",
    // src/store/serde.h — payload size `ray_ser` will emit (excluding the IPC header;
    // <= 0 on failure). Paired with the `ray_ipc_header_t` type below.
    "ray_serde_size",
    // src/store/serde.h — the code of the encoded column whose decode failed the last
    // size pass (NULL when none did), and its reset, called before the pass.
    "ray_serde_fail_code",
    "ray_serde_fail_clear",
    // src/lang/format.h — a type's name, as `ray_ser`'s refusals spell it
    "ray_type_name",
    // src/core/ipc.h — a handle's connection facts; the safe crate reads the
    // time it opened, as the connection's identity
    "ray_ipc_tx_info",
    // src/core/ipc.h — the message type of the IPC request being evaluated:
    // RAY_IPC_MSG_SYNC or RAY_IPC_MSG_ASYNC, or -1 when none is running. The
    // serve guard budgets only a request, and checks only a SYNC one's client
    // for a hang-up.
    "ray_ipc_request_kind",
    // src/core/poll.h — resolve a selector id. Returns NULL once the rx machine
    // has deregistered one, which is how a peer disconnect is observed: there is
    // no error, the id simply stops resolving. Pulls in `ray_selector` with its
    // real layout, deliberately — `data` is the per-connection state and doubles
    // as that connection's identity, and a layout copied by hand is exactly the
    // kind of thing that goes wrong silently.
    "ray_poll_get",
    // src/core/sock.h — whether a connected socket's peer has closed its end,
    // reset it, or the connection failed; 1 gone, 0 open or not known. A
    // poll(2) with no wait and a one-byte peek: it consumes nothing and keeps
    // no state, so the serve guard's watcher calls it on its own thread.
    "ray_sock_peer_closed",
    // src/lang/env.h — wrap a native function as a callable ray_t, and bind it
    // into the global environment so a pushed frame naming it dispatches there.
    // Both binders are needed: ray_env_bind walks the dotted-segment dicts,
    // while rayforce-q's inbound symbol lookup hits the FLAT binding
    // (rayforce-q's own embed/rayforce_q.c calls both).
    "ray_fn_unary",
    "ray_fn_vary",
    "ray_env_bind",
    "ray_env_bind_flat",
    // The global binding of a name alone, past any local frame that
    // shadows it: what the safe crate checks before it reuses or deletes a
    // global it generated. The public `ray_env_get` sees the local, and a
    // local holding the lambda under its generated name would then get the
    // user's global of that name deleted.
    "ray_env_get_global",
    // src/mem/heap.h — copy a shared block before an in-place write. Answers
    // its argument when the caller holds the only reference or the block is an
    // arena block; otherwise a copy, releasing one reference of the argument.
    // A failed copy answers NULL or an error object, and the argument keeps
    // its reference.
    "ray_cow",
    // src/store/enccol.h — test hook: the nth allocation inside an encoded column's
    // decode or materialization fails with `oom`, a transient failure (0 disarms).
    // Compiled into every core flavour; the safe crate's tests arm it, and
    // nothing in this crate can be `cfg(test)` for another crate's tests.
    "ray_enccol_test_fail_alloc",
];

fn main() {
    // An explicit override means the caller brought their own core, with its
    // own git history and its own version; only stamp CORE_VERSION on ours.
    let core_is_vendored = env::var_os("RAYFORCE_SRC").is_none();
    let core_src = core_src_dir();
    let header_src = core_src.join("include/rayforce.h");

    assert!(
        header_src.exists(),
        "rayforce core header not found at {}.\n\
         If this is a git checkout, the vendored core submodule is not \
         initialized — run `git submodule update --init --recursive`.\n\
         To build against a different core, point RAYFORCE_SRC at it.",
        header_src.display()
    );

    // Our own vendored copy has to be staged into OUT_DIR before it is built;
    // a checkout the caller pointed us at is theirs, and building it in place
    // keeps their incremental state and the version its git history reports.
    let core = if core_is_vendored {
        stage_core(&core_src)
    } else {
        core_src.clone()
    };
    let include = core.join("include");

    sanitize_libclang_path();
    let version_defines = build_core_lib(&core, core_is_vendored);

    // --- Q IPC client + server (rayforce-q's q.c / q_server.c) ---
    // Linked BEFORE librayforce so their undefined `ray_*` symbols resolve from
    // the core archive. Both need the core's private `src/` on the include path:
    // `q.c` for `table/sym.h`, `q_server.c` for `core/poll.h` and `lang/env.h`.
    //
    // `q_server.c` is what makes a *subscription* possible. `q.c`'s client is
    // blocking request/response, so a frame the peer pushes unsolicited would be
    // read as the answer to the next `q_send`. `q_conn_attach` hands the fd to a
    // rayforce poll instead, which reads every frame and routes it by message
    // type. Requires rayforce-q >= 2.1.0.
    let q_src = q_src_dir();
    let q_c = q_src.join("q.c");
    let q_server_c = q_src.join("q_server.c");
    assert!(
        q_c.exists(),
        "rayforce-q client not found at {}.\n\
         If this is a git checkout, the vendored submodule is not initialized \
         — run `git submodule update --init --recursive`.\n\
         To build against a different checkout, point RAYFORCE_Q_SRC at it.",
        q_c.display()
    );
    assert!(
        q_server_c.exists(),
        "rayforce-q server not found at {}.\n\
         It ships with rayforce-q >= 2.1.0; older checkouts have only q.c.",
        q_server_c.display()
    );
    // `q_decode_cols` (the projected decode behind `q::decode_response_cols`)
    // arrived in rayforce-q 2.5.0. Against an older checkout the build would
    // only fail at link time, on an undefined symbol, so say so here.
    let q_h = q_src.join("q.h");
    assert!(
        fs::read_to_string(&q_h).is_ok_and(|h| h.contains("q_decode_cols")),
        "rayforce-q at {} does not declare q_decode_cols in q.h.\n\
         It ships with rayforce-q >= 2.5.0; point RAYFORCE_Q_SRC at a newer \
         checkout, or unset it to build the vendored one.",
        q_src.display()
    );
    // rayforce-q's restricted-mode fixes, RayforceDB/rayforce-q#68: a
    // restricted q request binds only in frames it opens itself, a `.q.on`
    // hook runs isolated from its caller's frames, and `.q.dispatch_sync`
    // refuses a restricted caller's string. A checkout without them builds
    // and links, and `ipc::ServeOptions::read_only`'s table is then wrong for the q
    // wire, so say so here. q_server.h turns the frame guard on only when the
    // core's rayforce.h defines `RAY_POLL_AUTH_API` (core #1215), so an older
    // core under RAYFORCE_SRC drops it just as silently.
    let q_server_h = q_src.join("q_server.h");
    assert!(
        fs::read_to_string(&q_server_h).is_ok_and(|h| h.contains("Q_HAVE_RESTRICT_FRAMES"))
            && fs::read_to_string(&q_server_c).is_ok_and(|c| c.contains("q_source_refused")),
        "rayforce-q at {} lacks the restricted-mode fixes of RayforceDB/rayforce-q#68 \
         (Q_HAVE_RESTRICT_FRAMES in q_server.h, q_source_refused in q_server.c).\n\
         Point RAYFORCE_Q_SRC at a checkout that has them, or unset it to \
         build the vendored one.",
        q_src.display()
    );
    assert!(
        fs::read_to_string(&header_src).is_ok_and(|h| h.contains("RAY_POLL_AUTH_API")),
        "rayforce core at {} does not define RAY_POLL_AUTH_API in include/rayforce.h.\n\
         Core v3.5.0 does (#1215). Without it rayforce-q builds \
         Q_HAVE_RESTRICT_FRAMES as 0, and a restricted q request binds into \
         the embedder's frames. Point RAYFORCE_SRC at a newer core, or unset \
         it to build the vendored one.",
        core_src.display()
    );
    // `embed/rayforce_q.c` is rayforce-q's own glue: `q_env_register`, which
    // binds the `.q.*` verbs (`.q.on`, `.q.dispatch_sync`, `.q.post`, ...) in a
    // runtime, as rayforce-q's binary does. Without it an embedding cannot
    // install a q hook, and a sync frame on a hooked connection is evaluated
    // as `(.q.dispatch_sync (quote <request>))` (`eval_request` in
    // q_server.c) against a verb nobody bound. Reused rather than copied, so
    // which verbs are `RAY_FN_RESTRICTED` stays rayforce-q's call.
    let q_embed_c = q_src.join("embed/rayforce_q.c");
    assert!(
        q_embed_c.exists(),
        "rayforce-q's verb glue not found at {}.\n\
         Point RAYFORCE_Q_SRC at a rayforce-q checkout that ships embed/, \
         or unset it to build the vendored one.",
        q_embed_c.display()
    );
    // One list drives both the compile and its rerun lines, so a source
    // cannot be compiled without cargo watching it for an edit under
    // RAYFORCE_Q_SRC. The headers are watched only.
    let q_sources = [&q_c, &q_server_c, &q_embed_c];
    cc::Build::new()
        .files(q_sources)
        .include(&q_src)
        .include(&include)
        .include(core.join("src"))
        .warnings(false)
        .compile("rayforce_q");
    let q_headers = [q_h, q_server_h];
    for f in q_sources.into_iter().chain(&q_headers) {
        println!("cargo:rerun-if-changed={}", f.display());
    }

    // --- linking ---
    println!("cargo:rustc-link-search=native={}", core.display());
    println!("cargo:rustc-link-lib=static=rayforce");
    println!("cargo:rustc-link-lib=dylib=m");
    // The target's OS, not the host's that `cfg!` in a build script reads.
    if env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux") {
        println!("cargo:rustc-link-lib=dylib=pthread");
        // The core's RDMA transport (src/core/rdma.c) dlopens the verbs library
        // at run time when `make lib` found its headers, and glibc before 2.34
        // keeps dlopen in libdl. The core's own Linux LIBS carry -ldl for it.
        println!("cargo:rustc-link-lib=dylib=dl");
    }
    // Expose the staged core dir to downstream crates (e.g. for symfile
    // fixtures) — this is where librayforce.a and the headers actually live.
    println!("cargo:root={}", core.display());

    // --- bindgen ---
    // The public header into the crate root and the private symbols into
    // `unstable`, one run each, as bindgen writes one file per run.
    let public = bindings_builder(&include, &core)
        // `rayforce.h` reads 0.0.0 unless the version is defined before it,
        // as `make lib` defines it on the command line. The same definitions,
        // in a header of its own rather than as `-D` arguments, so bindgen
        // sees the macros and computes `RAY_VERSION_NUMBER` from them.
        .header_contents("ray_version.h", &version_defines)
        .allowlist_var("RAY_VERSION_.*")
        // Everything the public header declares. This bound is load-bearing:
        // the private headers declare the core's internal functions and
        // constants, so a blanket `ray_.*` would drag in that whole
        // surface. Anchored loosely because the staged path lives under
        // OUT_DIR, which may itself contain regex metacharacters.
        .allowlist_file(PUBLIC_HEADER);
    write_bindings(public, "bindings.rs");

    let mut private = bindings_builder(&include, &core)
        // What the public header declares is at the crate root already, which
        // `unstable` imports; generated twice it would be two distinct types.
        .blocklist_file(PUBLIC_HEADER)
        // The same for the structs the public header leaves incomplete and a
        // private header completes: bindgen places each where it is defined.
        // Completed here they would also publish the core's internals, the
        // runtime's VM state, the poll's selector table and every type they
        // reach, private layout that churns with each core bump. At the root
        // each stays a handle, which is all the public API passes around.
        .blocklist_type("ray_runtime_s|ray_poll|ray_file_map_s");
    for header in CORE_PRIVATE_HEADERS {
        private = private.header(core.join("src").join(header).display().to_string());
    }
    for func in INTERNAL_FNS {
        private = private.allowlist_function(func);
    }
    // src/store/serde.h — the IPC frame header `ray_ser` prepends, so the safe crate can
    // size a full frame from the real layout instead of a hand-copied constant.
    private = private.allowlist_type("ray_ipc_header_t");
    // src/ops/ops.h — the lazy DAG handle's type tag, so the safe crate can mirror the
    // header's static-inline `ray_is_lazy` (which bindgen does not emit).
    private = private.allowlist_var("RAY_LAZY");
    // src/core/ipc.h — the SYNC message type `ray_ipc_request_kind` answers, so the
    // safe crate tells a request that waits for its answer from the core's own value.
    private = private.allowlist_var("RAY_IPC_MSG_SYNC");
    // src/lang/eval.h — the attributes `ray_fn_unary` and `ray_fn_vary` take, as
    // `u8` (see [`FnAttrs`]). Every `RAY_FN_*` constant the private headers
    // define, so a flag the core adds arrives with the bump, but those that
    // are no attribute: eval.h's `RAY_FN_COMPILED`, a lambda's own flag on
    // `RAY_FN_ROWWISE`'s bit, and env.h's `RAY_FN_NAME_INLINE`, a name length.
    private = private
        .allowlist_var("RAY_FN_.*")
        .blocklist_item("RAY_FN_COMPILED|RAY_FN_NAME_INLINE")
        .parse_callbacks(Box::new(FnAttrs));
    write_bindings(private, "unstable.rs");

    println!("cargo:rerun-if-changed=build.rs");
}

/// The core's public header, as bindgen's file patterns match it.
const PUBLIC_HEADER: &str = ".*/include/rayforce\\.h";

/// What the bindgen runs share: the public header, the include paths and
/// the layout options.
fn bindings_builder(include: &Path, core: &Path) -> bindgen::Builder {
    bindgen::Builder::default()
        .header(include.join("rayforce.h").display().to_string())
        .clang_arg(format!("-I{}", include.display()))
        .clang_arg(format!("-I{}", core.join("src").display()))
        // ray_t is a union with a flexible array member + nested anon structs;
        // let bindgen represent it faithfully.
        .layout_tests(true)
        .derive_debug(false)
        .generate_comments(false)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
}

fn write_bindings(builder: bindgen::Builder, file: &str) {
    builder
        .generate()
        .unwrap_or_else(|e| panic!("failed to generate {file}: {e}"))
        .write_to_file(out_dir().join(file))
        .unwrap_or_else(|e| panic!("failed to write {file}: {e}"));
}

/// Types the `RAY_FN_*` constants `u8`, the `uint8_t fn_attrs` that
/// `ray_fn_unary` and `ray_fn_vary` take; bindgen would make each `u32`. A
/// value no `u8` holds is no attribute, and keeps bindgen's type: typed `u8`,
/// it would fail the build, or wrap silently under a consumer's
/// `--cap-lints allow`.
#[derive(Debug)]
struct FnAttrs;

impl bindgen::callbacks::ParseCallbacks for FnAttrs {
    fn int_macro(&self, name: &str, value: i64) -> Option<bindgen::callbacks::IntKind> {
        (name.starts_with("RAY_FN_") && u8::try_from(value).is_ok())
            .then_some(bindgen::callbacks::IntKind::U8)
    }
}

/// Resolve the RayforceDB core source tree, in order of precedence:
/// 1. `RAYFORCE_SRC` — an explicit checkout, for building the bindings against
///    an unreleased core.
/// 2. `vendor/rayforce` — the submodule shipped inside this crate, pinned to
///    [`CORE_VERSION`]. Present both in a git checkout (once submodules are
///    initialized) and in the `.crate` published to crates.io.
fn core_src_dir() -> PathBuf {
    println!("cargo:rerun-if-env-changed=RAYFORCE_SRC");
    let src = match env::var("RAYFORCE_SRC") {
        Ok(p) => PathBuf::from(p),
        Err(_) => vendored("rayforce"),
    };
    // Rebuild on a submodule bump, or on an edit to a RAYFORCE_SRC checkout.
    println!("cargo:rerun-if-changed={}", src.join("Makefile").display());
    println!("cargo:rerun-if-changed={}", src.join("include").display());
    println!("cargo:rerun-if-changed={}", src.join("src").display());
    src
}

/// Resolve the `rayforce-q` source tree; same precedence as [`core_src_dir`],
/// keyed off `RAYFORCE_Q_SRC` / the `vendor/rayforce-q` submodule.
fn q_src_dir() -> PathBuf {
    println!("cargo:rerun-if-env-changed=RAYFORCE_Q_SRC");
    match env::var("RAYFORCE_Q_SRC") {
        Ok(p) => PathBuf::from(p),
        Err(_) => vendored("rayforce-q"),
    }
}

/// Path to a submodule under `vendor/`, resolved against the crate root so it
/// works from a git checkout and from an unpacked `.crate` alike.
fn vendored(name: &str) -> PathBuf {
    PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is always set"))
        .join("vendor")
        .join(name)
}

fn out_dir() -> PathBuf {
    PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is always set"))
}

/// Mirror the parts of the vendored core that `make lib` needs into
/// `OUT_DIR/core`, and return that path.
///
/// The core's Makefile builds strictly in-tree — `Makefile:271` names objects
/// `src/<dir>/<file>.lib.o` and `Makefile:324` drops `librayforce.a` at the
/// root — so running it where the sources sit would write into the crate's own
/// directory. For a crates.io consumer that is the shared registry cache, and
/// it is what makes `cargo package`'s verify step fail with "files added".
/// Staging keeps the usual rule that a build script writes only under OUT_DIR.
///
/// Copies are skipped when the destination is already current, so `make` stays
/// incremental across rebuilds (OUT_DIR persists).
fn stage_core(src: &Path) -> PathBuf {
    let dst = out_dir().join("core");
    let mut staged = HashSet::new();
    copy_if_stale(&src.join("Makefile"), &dst.join("Makefile"), &mut staged);
    mirror(&src.join("include"), &dst.join("include"), &mut staged);
    mirror(&src.join("src"), &dst.join("src"), &mut staged);
    prune_stale(&dst, &staged);
    dst
}

/// Recursively copy `.c` / `.h` files from `src` into `dst`, recording every
/// destination touched in `staged`.
fn mirror(src: &Path, dst: &Path, staged: &mut HashSet<PathBuf>) {
    let entries =
        fs::read_dir(src).unwrap_or_else(|e| panic!("failed to read {}: {e}", src.display()));
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            mirror(&from, &to, staged);
        } else if is_source(&from) {
            copy_if_stale(&from, &to, staged);
        }
    }
}

fn is_source(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()), Some("c" | "h"))
}

fn copy_if_stale(from: &Path, to: &Path, staged: &mut HashSet<PathBuf>) {
    staged.insert(to.to_path_buf());
    if is_current(from, to) {
        return;
    }
    let parent = to.parent().expect("staged paths always have a parent");
    fs::create_dir_all(parent)
        .unwrap_or_else(|e| panic!("failed to create {}: {e}", parent.display()));
    fs::copy(from, to)
        .unwrap_or_else(|e| panic!("failed to copy {} to {}: {e}", from.display(), to.display()));
}

/// `fs::copy` does not preserve mtime, so a freshly staged file is always newer
/// than its source; the size check guards against a same-instant edit.
fn is_current(from: &Path, to: &Path) -> bool {
    let (Ok(f), Ok(t)) = (from.metadata(), to.metadata()) else {
        return false;
    };
    match (f.modified(), t.modified()) {
        (Ok(fm), Ok(tm)) => tm >= fm && f.len() == t.len(),
        _ => false,
    }
}

/// Delete staged sources that no longer exist upstream. Without this, a file
/// dropped by a core version bump would linger in OUT_DIR and still be compiled
/// in via the Makefile's `$(wildcard src/*/*.c)` (`Makefile:221`). Only `.c` /
/// `.h` are considered, so the objects and archive built here survive.
fn prune_stale(dst: &Path, staged: &HashSet<PathBuf>) {
    for root in [dst.join("src"), dst.join("include")] {
        walk(&root, &mut |path| {
            if is_source(path) && !staged.contains(path) {
                let _ = fs::remove_file(path);
            }
        });
    }
}

/// Visit every file under `root`. Missing directories are simply empty.
fn walk(root: &Path, visit: &mut dyn FnMut(&Path)) {
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                visit(&path);
            }
        }
    }
}

/// Drop the compiled objects when the flags stamped into them change. The
/// Makefile tracks header dependencies (`Makefile:69`) but not flag changes,
/// so editing [`CORE_VERSION`] on its own would otherwise leave the previous
/// string baked into objects that `make` still considers up to date.
///
/// The same blindness is what makes a [`Flavour`] switch or a `RAY_MARCH`
/// change unsafe: release and debug objects, and objects built for different
/// CPUs, share every filename, so make would archive a mixed library. Every
/// definition passed to make rides in the one stamp, the flavour, `RAY_MARCH`
/// and the version among them, so one comparison covers each.
///
/// # This runs for a `RAYFORCE_SRC` checkout too
///
/// It has to: only the vendored copy stamps a version, but either tree can flip
/// flavour or `RAY_MARCH`, and a mixed archive is as wrong in a checkout the
/// user owns as it is under OUT_DIR. The consequence is worth stating plainly —
/// in such a checkout the first build after a flavour or `RAY_MARCH` change
/// (setting it included) deletes every object under `src/` and the
/// `librayforce.a` beside them, forcing a full core rebuild, and leaves a
/// `.stamp` file behind. The objects are `.gitignore`d upstream so nothing
/// tracked is touched; `.stamp` is not, so it shows up as untracked.
fn invalidate_on_stamp_change(core: &Path, stamp: &str) {
    let marker = core.join(".stamp");
    if fs::read_to_string(&marker).is_ok_and(|current| current == stamp) {
        return;
    }
    walk(&core.join("src"), &mut |path| {
        if path.extension().is_some_and(|e| e == "o") {
            let _ = fs::remove_file(path);
        }
    });
    let _ = fs::remove_file(core.join("librayforce.a"));
    fs::write(&marker, stamp)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", marker.display()));
}

fn sanitize_libclang_path() {
    println!("cargo:rerun-if-env-changed=LIBCLANG_PATH");
    let Ok(p) = env::var("LIBCLANG_PATH") else {
        return;
    };
    let dir = Path::new(&p);
    let has_libclang = fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("libclang")
                && (name.contains(".so") || name.contains(".dylib") || name.contains(".dll"))
        })
    });
    if !has_libclang {
        println!(
            "cargo:warning=LIBCLANG_PATH ({p}) contains no libclang; ignoring it \
             so bindgen can auto-detect the system libclang."
        );
        // Safe: single-threaded build script, before bindgen runs.
        env::remove_var("LIBCLANG_PATH");
    }
}

/// Which flavour of `librayforce.a` to link.
///
/// `Release` is the default and what every published build uses. `Debug` adds
/// `-DDEBUG`, which compiles in the core's invariant checks and its stale
/// retain/release detector (`ray_dfd_check_live` in `src/mem/heap.c`) — the only
/// tool that can see a use-after-free inside the engine's `mmap`-backed pool
/// allocator, which ASan and Valgrind are structurally blind to. Opt in with
/// `RAYFORCE_CORE_DEBUG=1`, then run with `RAY_DFD=1` to arm the detector.
///
/// The flavours compile to the same object names, so switching forces a full
/// rebuild of the core — the flavour rides in the stamp
/// [`invalidate_on_stamp_change`] compares, and a change drops every object.
/// CI never pays that: each matrix leg is a fresh checkout building one
/// flavour. Locally it bites whenever you alternate, because `cargo clippy` and
/// a debug `cargo test` share one `OUT_DIR` and therefore one staged core.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Flavour {
    Release,
    Debug,
}

/// Read the flavour from `RAYFORCE_CORE_DEBUG`, using the same truthiness rule
/// as the core's own `dfd_enabled()` (`src/mem/heap.c`): set, non-empty, not
/// `"0"`. The empty-string case is not hypothetical — a GitHub Actions
/// conditional expression yields `''` for its false branch.
fn core_flavour() -> Flavour {
    println!("cargo:rerun-if-env-changed=RAYFORCE_CORE_DEBUG");
    match env::var("RAYFORCE_CORE_DEBUG") {
        Ok(v) if !v.is_empty() && v != "0" => Flavour::Debug,
        _ => Flavour::Release,
    }
}

/// Run the core's `make lib`, and answer the `RAY_VERSION_*` definitions it
/// compiled the library with, as `#define` lines; see [`version_defines`].
///
/// `stamp_version` is set when the core is our pinned submodule staged under
/// OUT_DIR, rather than a `RAYFORCE_SRC` checkout building in place with its
/// own git history. It selects whether to pass `RAY_VERSION`/`GIT_HASH`, or
/// leave make to read `RAY_VERSION` from the environment, and nothing else —
/// object invalidation is deliberately not gated on it, because
/// either tree can flip [`Flavour`] or `RAY_MARCH`. See
/// [`invalidate_on_stamp_change`].
fn build_core_lib(core: &Path, stamp_version: bool) -> String {
    // Cargo budgets build-script parallelism via NUM_JOBS. Without it make runs
    // serially — minutes of wall clock for the core's translation units at -O3,
    // which matters inside docs.rs's capped build.
    let jobs = env::var("NUM_JOBS").unwrap_or_else(|_| "1".to_string());

    // Make command-line assignments override the Makefile's own definitions,
    // including `?=` ones.
    let mut defs = vec![format!("WARNS={CORE_WARNS}")];
    // The Makefile compiles for `-march=$(RAY_MARCH)`, `native` when unset.
    // Passed as a definition, so it rides in the stamp; see
    // [`invalidate_on_stamp_change`]. Empty means unset.
    println!("cargo:rerun-if-env-changed=RAY_MARCH");
    if let Some(march) = env::var("RAY_MARCH").ok().filter(|m| !m.is_empty()) {
        defs.push(format!("RAY_MARCH={march}"));
    }
    if core_flavour() == Flavour::Debug {
        // `DEBUG_CFLAGS` from the core's Makefile minus `-fsanitize=address,
        // undefined`: the sanitizers cannot see into the pool allocator (the
        // engine says so itself, `src/mem/heap.c`) and linking their runtime
        // into every Rust test binary buys nothing for the cost. `$(WARNS)`,
        // `$(STD)` and `$(RAY_MARCH)` are expanded by make from its own
        // definitions, so only the flavour delta is restated here.
        defs.push(
            "RELEASE_CFLAGS=-fPIC $(WARNS) -std=$(STD) -g -O0 \
             -march=$(RAY_MARCH) -DDEBUG -fno-omit-frame-pointer"
                .to_string(),
        );
    }
    if stamp_version {
        // Staged under OUT_DIR, with no git history of its own — and `git`
        // searches upward, so leaving these unset would report the enclosing
        // repository rather than falling back to "unknown".
        defs.push(format!("RAY_VERSION={CORE_VERSION}"));
        defs.push(format!("GIT_HASH={CORE_COMMIT}"));
    } else {
        // Undefined here, make takes it from the environment.
        println!("cargo:rerun-if-env-changed=RAY_VERSION");
    }
    invalidate_on_stamp_change(core, &defs.join(" "));

    // The build and the version query are this one command, so the version
    // is make's answer under the definitions it compiled with.
    let make = || {
        let mut make = Command::new("make");
        // The definition above is make's only source of `RAY_MARCH`: `?=` would
        // keep an empty value from the environment and compile a bare `-march=`.
        make.env_remove("RAY_MARCH").args(&defs).current_dir(core);
        make
    };
    let status = make()
        .arg("lib")
        .arg(format!("-j{jobs}"))
        .status()
        .expect("failed to invoke `make` to build librayforce.a");
    assert!(
        status.success(),
        "`make lib` failed in {} (exit {:?})",
        core.display(),
        status.code()
    );
    assert!(
        core.join("librayforce.a").exists(),
        "make lib succeeded but librayforce.a is missing in {}",
        core.display()
    );
    version_defines(make())
}

/// The `-DRAY_VERSION_*` arguments the core's Makefile compiles with, asked
/// of `make` and turned into `#define` lines: the rule stays the Makefile's
/// alone, so the bindings cannot drift from the version the library was
/// compiled with when a core changes it.
///
/// The probe writes them to a file, not to stdout: make's stdout also carries
/// whatever MAKEFLAGS asks of it, such as `--debug`'s trace.
fn version_defines(mut make: Command) -> String {
    let probe = out_dir().join("ray-version-defs.mk");
    fs::write(
        &probe,
        ".PHONY: ray-version-defs\n\
         ray-version-defs:\n\
         \t@printf '%s\\n' $(filter -DRAY_VERSION_%,$(DEFS)) > \"$$RAY_VERSION_DEFS\"\n",
    )
    .unwrap_or_else(|e| panic!("failed to write {}: {e}", probe.display()));
    let defs_file = out_dir().join("ray-version-defs");
    // A file an earlier build left would answer for a run that wrote none.
    if let Err(e) = fs::remove_file(&defs_file) {
        assert!(
            e.kind() == io::ErrorKind::NotFound,
            "failed to remove {}: {e}",
            defs_file.display()
        );
    }
    let status = make
        .env("RAY_VERSION_DEFS", &defs_file)
        .args(["-f", "Makefile", "-f"])
        .arg(&probe)
        .arg("ray-version-defs")
        .status()
        .expect("failed to invoke `make` for the core's RAY_VERSION_* definitions");
    assert!(
        status.success(),
        "`make ray-version-defs` failed (exit {:?})",
        status.code()
    );
    let defs = fs::read_to_string(&defs_file).unwrap_or_else(|e| {
        panic!(
            "`make ray-version-defs` wrote no {}: {e}",
            defs_file.display()
        )
    });
    // One argument per line, as the compiler receives it. A core that passes
    // none in DEFS defines its version where the probe cannot see it, and the
    // bindings would read 0.0.0 against a library that reports its version.
    assert!(
        !defs.trim().is_empty(),
        "the core's Makefile passes no -DRAY_VERSION_* in DEFS"
    );
    defs.lines()
        .map(|def| {
            let (name, value) = def
                .strip_prefix("-D")
                .and_then(|def| def.split_once('='))
                .unwrap_or_else(|| panic!("`{def}` is no -DX=Y argument"));
            format!("#define {name} {value}\n")
        })
        .collect()
}
