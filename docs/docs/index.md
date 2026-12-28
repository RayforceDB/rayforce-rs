---
template: home.html
---

<section class="hero rf-screen" aria-labelledby="hero-title" markdown>
<div class="hero-art" aria-hidden="true"></div>
<div class="hero-glow" aria-hidden="true"></div>
<div class="rf-container hero-layout" markdown>

<div class="hero-copy">
<p class="rf-kicker"><span></span> Open source · Rust · Zero-copy</p>
<h1 id="hero-title">Experience database<br><em>like never before.</em></h1>
<p class="hero-lede">Get sub-millisecond <a href="https://rayforcedb.com">RayforceDB</a> performance on analytical workloads through columnar storage and SIMD vectorization — all from safe, zero-copy Rust.</p>
<div class="hero-actions">
<a class="rf-button rf-button--primary" href="content/get-started/overview.html">Get started <span>↗</span></a>
<a class="rf-button rf-button--quiet" href="content/documentation/overview.html">Docs</a>
<a class="rf-button rf-button--quiet" href="https://github.com/RayforceDB/rayforce-rs" target="_blank" rel="noopener">View on GitHub</a>
</div>
</div>

<div class="hero-console hero-console--code" markdown>
<div class="console-bar">
<div class="console-dots" aria-hidden="true"><i></i><i></i><i></i></div>
<span>main.rs</span>
<span class="console-status"><i></i> cargo add rayforce</span>
</div>
<div class="demo-code" markdown>

```rust
use rayforce::expr::{col, sum};
use rayforce::text::sym;
use rayforce::{table, Runtime};

Runtime::scope(|_rt| {
    let t = table! {
        "sym" => [sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG")],
        "price" => [100.0, 200.0, 110.0, 300.0],
        "size" => [10_i64, 20, 30, 40],
    }?;

    let totals = t
        .select()
        .agg("total", sum(col("size")))
        .filter(col("price").gt(150.0))
        .by("sym")
        .execute()?;

    println!("{totals}");
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

</div>
<div class="demo-foot">
<span>Build a table, aggregate it, print it</span>
<a href="content/documentation/query-guide/overview.html">Query guide ↗</a>
</div>
</div>

</div>

<div class="hero-foot rf-container">
<p>Find Rayforce-RS</p>
<div class="hero-socials" aria-label="Rayforce-RS links">
<a href="https://github.com/RayforceDB/rayforce-rs" target="_blank" rel="noopener">GitHub</a>
<a href="https://crates.io/crates/rayforce" target="_blank" rel="noopener">crates.io</a>
<a href="https://rayforcedb.zulipchat.com/#narrow/channel/549008-Discuss" target="_blank" rel="noopener">Zulip</a>
<a href="content/license.html">MIT License</a>
</div>
</div>
</section>

<section id="features" class="capabilities rf-screen">
<div class="rf-container capabilities-layout">
<div class="capabilities-intro reveal">
<p class="rf-kicker"><span></span> Why Rayforce-RS</p>
<h2>Native speed.<br>Safe Rust.</h2>
<p>Everything RayforceDB can do, through fluent Rust builders that call the engine's C API directly.</p>
</div>

<div class="capability-list">
<a class="capability reveal" href="content/get-started/technical-details.html">
<span>01</span><div><h3>Zero overhead</h3><p>Calls the RayforceDB core's C API directly — no marshalling shim. Reads are zero-copy: a numeric column is a <code>&amp;[T]</code> slice, not a per-element copy.</p></div><i>↗</i>
</a>
<a class="capability reveal" href="content/get-started/technical-details.html">
<span>02</span><div><h3>Performance</h3><p>Columnar storage and SIMD vectorization deliver consistent sub-millisecond latency on analytical workloads. Build a column in a single <code>memcpy</code>; read it back as a borrow.</p></div><i>↗</i>
</a>
<a class="capability reveal" href="content/documentation/query-guide/overview.html">
<span>03</span><div><h3>Fluent queries</h3><p>Chainable query builders that read like the operation. Operator overloads for arithmetic, methods for comparisons, aggregations either way.</p></div><i>↗</i>
</a>
<a class="capability reveal" href="content/documentation/data-types/overview.html">
<span>04</span><div><h3>Type-safe &amp; zero-copy</h3><p>A full value model — atoms, vectors, lists, dicts, tables — with std <code>From</code>/<code>TryFrom</code> conversions, std time, and <code>jiff</code> or <code>chrono</code> temporals on request.</p></div><i>↗</i>
</a>
<a class="capability reveal" href="content/documentation/ipc.html">
<span>05</span><div><h3>TCP servers</h3><p>Execute queries over TCP with low latency. Connect to servers, organize data in a distributed manner, and build distributed processing applications.</p></div><i>↗</i>
</a>
</div>
</div>
</section>

<section class="open-source rf-screen">
<div class="rf-container open-layout reveal">
<p class="rf-kicker"><span></span> Open source · MIT</p>
<h2>Get started<br>in seconds.</h2>
<p>Rayforce-RS is open source under the MIT license. The RayforceDB core ships inside the crate and links statically — nothing to install at runtime.</p>
<div class="open-actions">
<a class="rf-button rf-button--primary" href="content/get-started/installation.html">Install <span>↗</span></a>
<a class="rf-button rf-button--quiet" href="https://github.com/RayforceDB/rayforce-rs" target="_blank" rel="noopener">View on GitHub</a>
</div>
<div class="open-stats">
<div><strong>MIT</strong><span>licensed</span></div>
<div><strong>Linux · macOS</strong><span>supported today</span></div>
<div><strong>crates.io</strong><span>cargo add rayforce</span></div>
</div>
</div>
</section>

<footer class="footer landing-footer">
<div class="rf-container footer-grid">
<div class="footer-brand">
<img src="assets/logo_light_full.svg" alt="RayforceDB" width="172" height="58">
<p>Rust bindings for RayforceDB — columnar analytics at native speed.</p>
</div>
<div class="footer-column"><span>DOCUMENTATION</span><a href="content/get-started/overview.html">Getting started</a><a href="content/get-started/installation.html">Installation</a><a href="content/documentation/overview.html">Documentation</a><a href="content/get-started/technical-details.html">Technical details</a></div>
<div class="footer-column"><span>PROJECT</span><a href="https://github.com/RayforceDB/rayforce-rs" target="_blank" rel="noopener">GitHub</a><a href="https://crates.io/crates/rayforce" target="_blank" rel="noopener">crates.io</a><a href="content/CHANGELOG.html">Changelog</a><a href="https://github.com/RayforceDB/rayforce-rs/issues" target="_blank" rel="noopener">Issues</a><a href="content/license.html">MIT License</a></div>
<div class="footer-column"><span>ECOSYSTEM</span><a href="https://rayforcedb.com" target="_blank" rel="noopener">RayforceDB</a><a href="https://py.rayforcedb.com" target="_blank" rel="noopener">Rayforce-Py</a><a href="https://vscode.rayforcedb.com" target="_blank" rel="noopener">VS Code extension</a><a href="https://rayforcedb.zulipchat.com/#narrow/channel/549008-Discuss" target="_blank" rel="noopener">Zulip community</a></div>
</div>
<div class="rf-container footer-bottom"><span>© 2026 RayforceDB</span><span>MIT licensed</span></div>
</footer>
