//! The docs site's pages, and the README, compiled as doctests.
//!
//! Each page under `docs/docs/` with a Rust block on it is the doc comment of
//! one item here, and so is the README, as `Readme`, so `cargo test --doc`
//! compiles and runs its blocks like any other doc example.
//! `tests/docs_site.rs` reads the `page!` lines below: it fails on a page
//! with Rust that is missing here, and on a page whose Rust block count
//! differs from the doctests rustdoc lists for it. The README is no `page!`,
//! so that check does not cover it. A page whose examples need a feature
//! names it, and compiles in that feature's builds alone.
//!
//! The pages sit outside the crate directory, so the published crate does not
//! carry them: `cargo test --doc` on a packaged copy fails on the missing
//! `include_str!`. Builds and rustdoc do not compile this module.

macro_rules! page {
    ($item:ident, $path:literal) => {
        #[doc = include_str!(concat!("../../docs/docs/", $path))]
        pub struct $item;
    };
    ($item:ident, $path:literal, feature = $feature:literal) => {
        #[cfg(feature = $feature)]
        page!($item, $path);
    };
}

page!(Home, "index.md");
page!(GetStartedOverview, "content/get-started/overview.md");
page!(Installation, "content/get-started/installation.md");
page!(TechnicalDetails, "content/get-started/technical-details.md");
page!(DocumentationOverview, "content/documentation/overview.md");
page!(
    DataTypesOverview,
    "content/documentation/data-types/overview.md"
);
page!(Values, "content/documentation/data-types/values.md");
page!(Integers, "content/documentation/data-types/integers.md");
page!(Float, "content/documentation/data-types/float.md");
page!(Boolean, "content/documentation/data-types/boolean.md");
page!(Symbol, "content/documentation/data-types/symbol.md");
page!(StringType, "content/documentation/data-types/string.md");
page!(Temporal, "content/documentation/data-types/temporal.md");
page!(Guid, "content/documentation/data-types/guid.md");
page!(Vector, "content/documentation/data-types/vector.md");
page!(List, "content/documentation/data-types/list.md");
page!(Dict, "content/documentation/data-types/dict.md");
page!(Functions, "content/documentation/data-types/functions.md");
page!(TableOverview, "content/documentation/table/overview.md");
page!(TableCreate, "content/documentation/table/create.md");
page!(
    TableAccessValues,
    "content/documentation/table/access-values.md"
);
page!(
    TableReadIntoStructs,
    "content/documentation/table/read-into-structs.md",
    feature = "serde"
);
page!(TableTransform, "content/documentation/table/transform.md");
page!(
    TableSaveAndFetch,
    "content/documentation/table/save-and-fetch.md"
);
page!(
    TableSplayedAndParted,
    "content/documentation/table/splayed-and-parted.md"
);
page!(
    QueryGuideOverview,
    "content/documentation/query-guide/overview.md"
);
page!(
    Expressions,
    "content/documentation/query-guide/expressions.md"
);
page!(Select, "content/documentation/query-guide/select.md");
page!(Where, "content/documentation/query-guide/where.md");
page!(GroupBy, "content/documentation/query-guide/group-by.md");
page!(OrderBy, "content/documentation/query-guide/order-by.md");
page!(Update, "content/documentation/query-guide/update.md");
page!(Insert, "content/documentation/query-guide/insert.md");
page!(Upsert, "content/documentation/query-guide/upsert.md");
page!(Joins, "content/documentation/query-guide/joins.md");
page!(Ipc, "content/documentation/ipc.md");
page!(Serialization, "content/documentation/serialization.md");

/// The repository's README, whose Quick Start is the first code a reader
/// copies.
#[doc = include_str!("../../README.md")]
pub struct Readme;
