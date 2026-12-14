#!/usr/bin/env bash
# Make the docs site's virtualenv, docs/.venv, from docs/requirements.txt, and
# print its bin directory. `make docs` and `make docs-build` run mkdocs from it.
#
# The venv is kept while its mkdocs runs and its stamp matches: the Python's
# version and the requirements file it was installed from. Any change to
# either makes it again from scratch, so a package a bump dropped does not
# linger. The stamp is written last, so an install that failed halfway leaves
# none and the next run starts over. Running mkdocs catches what the stamp
# cannot: the Python the venv links to gone, a moved checkout, or a venv that
# two runs at once left without its Python.
#
# The Python is the major.minor docs/.python-version names, found as
# python3.X or python3 on PATH. Without it, python3 makes the venv: the frozen
# set may still install there. A notice says so and names the Python to install
# if it does not.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

venv=docs/.venv
# The pin's major.minor: X.Y from X.Y.Z, or from a pin of X.Y.
pinned="$(cut -d. -f1,2 docs/.python-version)"

major_minor() { "$1" -c 'import sys; print("%d.%d" % sys.version_info[:2])' 2>/dev/null; }

py=
for candidate in "python$pinned" python3; do
  if [ "$(major_minor "$candidate")" = "$pinned" ]; then
    py="$candidate"
    break
  fi
done
if [ -z "$py" ]; then
  py=python3
  echo "docs: no Python $pinned on PATH (docs/.python-version); using $("$py" --version 2>&1); install Python $pinned if the docs packages fail to install" >&2
fi

stamp="$("$py" --version 2>&1)
$(cat docs/requirements.txt)"
if ! "$venv/bin/mkdocs" --version >/dev/null 2>&1 || [ "$(cat "$venv/stamp" 2>/dev/null)" != "$stamp" ]; then
  echo "docs: making $venv from docs/requirements.txt" >&2
  # Debian's python3 without python3-venv prints its apt hint on stdout, where
  # the Makefile's bin=$(...) would swallow it.
  "$py" -m venv --clear "$venv" >&2
  "$venv/bin/pip" install --quiet --disable-pip-version-check --requirement docs/requirements.txt >&2
  printf '%s\n' "$stamp" > "$venv/stamp"
fi

echo "$root/$venv/bin"
