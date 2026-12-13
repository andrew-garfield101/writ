#!/usr/bin/env bash
# Finding 256: every file under a wheel's <dist>.data/scripts/ is installed as a
# command (pip, pipx and uv all do it), so the 0.4.6 wheel put an empty
# `.gitkeep` next to `writ` in ~/.local/bin. A wheel's .data/ must hold the
# writ binary and nothing else.
# Finding 258: the 0.4.6 sdist could not be built at all. Its pyproject.toml sits
# at the sdist root with `data = "writ.data"`, but the directory was only at
# crates/writ-py/writ.data, so `pip wheel` on it failed with "No such data
# directory" (any platform without a prebuilt wheel could not install writ-vcs).
# An sdist must hold its pyproject's data directory where that pyproject points,
# build with `pip wheel` in a clean venv, and the result must install and import.
#
# Usage: wheel_scripts.sh [ARTIFACT] [SCRATCH_DIR]
#   ARTIFACT  a .whl, an sdist .tar.gz, or a directory (every *.whl and *.tar.gz
#             in it, e.g. the release's dist/). Omitted: build both from this
#             tree's tracked files (as they are on disk) in SCRATCH_DIR: the sdist
#             first from the clean tree, as release.yml's build-sdist job does, then
#             WRIT_BIN (default target/release/writ, else writ on PATH) placed in
#             writ.data/scripts/ as the build job does, then the wheel.
#   Building needs maturin on PATH (source .venv311/bin/activate) and cargo.
#   The sdist build test needs network (pip fetches maturin for the isolated
#   build) and PYTHON >= 3.10 (default: python3.11, else python3) for the venv.
#   CARGO_TARGET_DIR is honored, so repeat builds can share one target dir.
# Exit 0 when every check passes, 1 on any FAIL, 2 on bad arguments.
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
PY="${PYTHON:-$(command -v python3.11 || command -v python3 || command -v python)}"
# Any Python 3 reads the archives; Windows runners (Git Bash) have `python`, not `python3`.
P3="${PYTHON:-$(command -v python3 || command -v python)}"
WHEELS=(); SDISTS=()
if [ -n "${1:-}" ]; then
    [ -e "$1" ] || { echo "not found: $1" >&2; exit 2; }
    T="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
    if [ -d "$T" ]; then
        for f in "$T"/*.whl; do [ -f "$f" ] && WHEELS+=("$f"); done
        for f in "$T"/*.tar.gz; do [ -f "$f" ] && SDISTS+=("$f"); done
    else
        case "$T" in *.whl) WHEELS=("$T") ;; *.tar.gz) SDISTS=("$T") ;; *) echo "not a .whl or .tar.gz: $T" >&2; exit 2 ;; esac
    fi
    [ $(( ${#WHEELS[@]} + ${#SDISTS[@]} )) -gt 0 ] || { echo "no .whl or .tar.gz in $T" >&2; exit 2; }
    [ ${#SDISTS[@]} -eq 0 ] || rc_setup .wheel_scripts wheel-scripts "${2:-}"
else
    command -v maturin >/dev/null || { echo "maturin not on PATH (source .venv311/bin/activate)" >&2; exit 2; }
    B="${WRIT_BIN:-}"
    [ -n "$B" ] || { [ -x "$ROOT/target/release/writ" ] && B="$ROOT/target/release/writ"; } || B=writ
    B="$(rc_bin "$B")"
    rc_setup .wheel_scripts wheel-scripts "${2:-}"
    mkdir src
    (cd "$ROOT" && git ls-files -z | rsync -a --from0 --files-from=- ./ "$D/src/")
    # maturin sdist takes its file list from git, so src gets this repo's index:
    # the .gitkeep is tracked but sits under an ignored path (.gitignore `scripts/`),
    # so a plain `git add -A` would drop it and the sdist with it.
    (cd src && git init -q) && (cd "$ROOT" && git ls-files -z) \
        | (cd src && git add -f --pathspec-from-file=- --pathspec-file-nul)
    # sdist first, from the clean tree, as release.yml's build-sdist job does.
    (cd src && maturin sdist --out "$D/dist" -m crates/writ-py/Cargo.toml) > build.log 2>&1 \
        || { tail -20 build.log; echo "FAIL maturin sdist"; exit 1; }
    install -m 755 "$B" src/crates/writ-py/writ.data/scripts/writ
    echo "binary: $B ($("$B" --version))"
    (cd src && maturin build --release --out "$D/dist" -m crates/writ-py/Cargo.toml) >> build.log 2>&1 \
        || { tail -20 build.log; echo "FAIL maturin build"; exit 1; }
    WHEELS=("$D"/dist/*.whl); SDISTS=("$D"/dist/*.tar.gz)
fi
data_entries() {  # print a wheel's .data/ entries with size and mode
    "$P3" - "$1" <<'PY' | sed 's/^/  /'
import sys, zipfile
for i in zipfile.ZipFile(sys.argv[1]).infolist():
    if ".data/" in i.filename:
        print(f"{i.filename}  {i.file_size} bytes  mode {oct((i.external_attr >> 16) & 0o777)}")
PY
}
for w in ${WHEELS[@]+"${WHEELS[@]}"}; do
    echo "wheel: $w"
    data_entries "$w"
    chk "$(basename "$w"): .data/ holds exactly one file, scripts/writ or scripts/writ.exe" \
      "\"$P3\" -c 'import sys,zipfile; n=[f for f in zipfile.ZipFile(sys.argv[1]).namelist() if \".data/\" in f and not f.endswith(\"/\")]; sys.exit(0 if len(n)==1 and n[0].split(\".data/\",1)[1] in (\"scripts/writ\",\"scripts/writ.exe\") else 1)' \"$w\""
    chk "$(basename "$w"): the binary is not empty and (unless .exe) executable" \
      "\"$P3\" -c 'import sys,zipfile; i=[i for i in zipfile.ZipFile(sys.argv[1]).infolist() if \".data/scripts/writ\" in i.filename]; sys.exit(0 if i and i[0].file_size>0 and (i[0].filename.endswith(\".exe\") or (i[0].external_attr>>16)&0o111) else 1)' \"$w\""
done
n=0
for s in ${SDISTS[@]+"${SDISTS[@]}"}; do
    n=$((n + 1)); b="$(basename "$s")"; V="$D/sdist-venv-$n"
    echo "sdist: $s"
    chk "$b: holds its pyproject's data directory where that pyproject points, and no binary" \
      "\"$P3\" - \"$s\" <<'PY'
import re, sys, tarfile
t = tarfile.open(sys.argv[1]); names = t.getnames(); top = names[0].split('/')[0]
pp = t.extractfile(top + '/pyproject.toml').read().decode()
m = re.search(r'^data\s*=\s*\"([^\"]+)\"', pp, re.M)
data = top + '/' + (m.group(1) if m else 'NO-DATA-KEY') + '/'
print('  data directory:', data, 'entries:', [x for x in names if x.startswith(data)])
bins = [x for x in names if re.search(r'writ\.data/scripts/writ(\.exe)?$', x)]
sys.exit(0 if any(x.startswith(data) for x in names) and not bins else 1)
PY"
    rm -rf "$V"; "$PY" -m venv "$V" || { echo "FAIL venv with $PY"; fail=1; continue; }
    "$V/bin/pip" -q install --upgrade pip > /dev/null 2>&1 || true
    "$V/bin/pip" wheel --no-deps -w "$V/wheel" "$s" > "$V/pip-wheel.log" 2>&1; rc=$?
    [ $rc -eq 0 ] || grep -E "Caused by|error:" "$V/pip-wheel.log" | head -3 | sed 's/^/  pip: /'
    chk "$b: pip wheel builds it in a clean venv ($("$PY" --version 2>&1))" "[ $rc -eq 0 ]"
    w2="$(ls "$V"/wheel/*.whl 2>/dev/null | head -1)"
    [ -z "$w2" ] || { echo "  built: $(basename "$w2")"; data_entries "$w2"; }
    chk "$b: the built wheel installs and imports writ._native, with no stray .data/ file" \
      "[ -n \"$w2\" ] && \"$V/bin/pip\" -q install --no-deps \"$w2\" > \"$V/pip-install.log\" 2>&1 && (cd \"$V\" && \"$V/bin/python\" -I -c 'import writ, writ._native') && ! \"$P3\" -c 'import sys,zipfile; sys.exit(0 if any(\".gitkeep\" in f for f in zipfile.ZipFile(sys.argv[1]).namelist()) else 1)' \"$w2\""
done
exit $fail
