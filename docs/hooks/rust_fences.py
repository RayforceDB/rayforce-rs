"""Renders the pages' Rust blocks as a reader would write them.

The pages are compiled as doctests (rayforce/src/docs_site.rs), so a Rust block
carries rustdoc's hidden lines (`# ` prefixed) for setup the page does not show,
and rustdoc's attributes in the one form both parsers read: `rust no_run`,
`rust compile_fail`, `rust ignore`. This hook drops the hidden lines before the
page renders, and warns, which fails `mkdocs build --strict`, when:

- a Rust block's info string has another form: rustdoc reads `rust,no_run`,
  but the fence parser renders it as plain text;
- the page renders fewer Rust blocks than it has Rust fences, so one leaked
  into the text;
- a rendered Rust line still starts with `# `.
"""

import html
import logging
import re

log = logging.getLogger("mkdocs.hooks.rust_fences")

ATTRIBUTES = {"no_run", "compile_fail", "ignore"}
RUSTDOC_TOKENS = ATTRIBUTES | {"rust", "should_panic", "edition2015", "edition2018", "edition2021"}
FENCE = re.compile(r"^(?P<indent>\s*)(?P<fence>`{3,}|~{3,})(?P<info>.*)$")
RENDERED_RUST = re.compile(r'<div class="language-rust[^"]*"><pre>.*?<code>(.*?)</code></pre></div>', re.S)

# Rust fences per page, counted before rendering.
_fences = {}


def _is_rust(info):
    """Whether rustdoc reads a block with this info string as Rust, and so tests it."""
    tokens = [t for t in re.split(r"[\s,{}.]+", info) if t]
    return not tokens or any(t in RUSTDOC_TOKENS for t in tokens)


def _hidden(line):
    """rustdoc's rule: a line that is `#`, or starts with `# `, once trimmed."""
    trimmed = line.strip()
    return trimmed == "#" or trimmed.startswith("# ")


def on_page_markdown(markdown, page, **kwargs):
    out, count, fence = [], 0, None
    for line in markdown.split("\n"):
        if fence is not None:
            if line.strip() == fence:
                fence = None
            elif rust:
                if _hidden(line):
                    continue
                # `##` is rustdoc's escape for a shown line starting with `#`.
                line = line.replace("##", "#", 1) if line.strip().startswith("##") else line
            out.append(line)
            continue
        m = FENCE.match(line)
        if m:
            fence, info = m["fence"], m["info"].strip()
            rust = _is_rust(info)
            if rust:
                count += 1
                tokens = info.split()
                if not tokens or tokens[0] != "rust" or not set(tokens[1:]) <= ATTRIBUTES:
                    log.warning(
                        "%s: Rust block with info string %r; write `rust` followed by "
                        "space-separated attributes (%s)",
                        page.file.src_uri, info, ", ".join(sorted(ATTRIBUTES)),
                    )
        out.append(line)
    _fences[page.file.src_uri] = count
    return "\n".join(out)


def on_page_content(content, page, **kwargs):
    blocks = RENDERED_RUST.findall(content)
    expected = _fences.get(page.file.src_uri, 0)
    if len(blocks) != expected:
        log.warning(
            "%s: %d Rust fences, %d rendered as Rust; a fence the parser did not "
            "read shows as text",
            page.file.src_uri, expected, len(blocks),
        )
    for block in blocks:
        for line in html.unescape(re.sub(r"<[^>]+>", "", block)).split("\n"):
            if _hidden(line):
                log.warning("%s: a hidden line shows: %r", page.file.src_uri, line.strip())
    return content
