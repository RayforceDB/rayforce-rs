#!/usr/bin/env bash
# Make the docs site's virtualenv, docs/.venv, from docs/requirements.txt, and
# print its bin directory. `make docs` and `make docs-build` run mkdocs from it.
#
# The venv is kept while its stamp matches: the Python's version and the
# requirements file it was installed from. Any change to either makes it again
# from scratch, so a package a bump dropped does not linger, and an install
# that failed halfway left no stamp.
#
# The Python is the major.minor docs/.python-version names, found as
# python3.X or python3 on PATH. Without it, python3 makes the venv and a notice
# says so: the frozen set may still install there, and when it does not, pip
# names the package that failed.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

venv=docs/.venv
# The pin's major.minor: 3.15 from 3.15.2, or from a pin of 3.15.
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
  echo "docs: no Python $pinned on PATH (docs/.python-version); using $("$py" --version 2>&1)" >&2
fi

stamp="$("$py" --version 2>&1)
$(cat docs/requirements.txt)"
if [ ! -x "$venv/bin/mkdocs" ] || [ "$(cat "$venv/stamp" 2>/dev/null)" != "$stamp" ]; then
  echo "docs: making $venv from docs/requirements.txt" >&2
  "$py" -m venv --clear "$venv"
  "$venv/bin/pip" install --quiet --disable-pip-version-check --requirement docs/requirements.txt >&2
  printf '%s\n' "$stamp" > "$venv/stamp"
fi

echo "$root/$venv/bin"
