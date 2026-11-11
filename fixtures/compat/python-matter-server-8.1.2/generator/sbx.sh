#!/bin/sh
# Run one generator step of the python-matter-server-8.1.2 fixture set in a bubblewrap sandbox.
#
#   generator/sbx.sh <script.py> [args...]    runs <script.py> of this directory with the venv's Python
#   generator/sbx.sh --exec <command> [args...]   runs any command (for checks)
#
# The CHIP SDK in home-assistant-chip-core 2025.7.0 writes /data/chip_factory.ini,
# /data/chip_config.ini, and /data/chip_counters.ini (chip-wheels patch 0002) and /tmp/chip_kvs.
# Inside the sandbox /data and /tmp are scratch directories under OUT, so the host's /data and
# /tmp are never touched, from the first start on. The sandbox has no network (--unshare-all
# gives it an empty network namespace), sees only /usr, /etc, OUT (read-write), and this
# directory (read-only), and starts with an empty environment. Python writes no bytecode next to
# these scripts, so the committed set stays exactly what SHA256SUMS lists.
set -eu

GEN_DIR=$(cd "$(dirname "$0")" && pwd -P)
REPO=$(cd "$GEN_DIR/../../../.." && pwd -P)
OUT="$REPO/target/compat-fixture-generator/python-matter-server-8.1.2"
mkdir -p "$OUT/sbx/data" "$OUT/sbx/tmp" "$OUT/sbx/home"

if [ "${1:-}" = "--exec" ]; then
    shift
else
    script=$1
    shift
    set -- "$OUT/venv/bin/python" -B "$GEN_DIR/$script" "$@"
fi

exec bwrap \
    --ro-bind /usr /usr \
    --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
    --symlink usr/bin /bin --symlink usr/bin /sbin \
    --ro-bind /etc /etc \
    --proc /proc --dev /dev \
    --bind "$OUT" "$OUT" \
    --ro-bind "$GEN_DIR" "$GEN_DIR" \
    --bind "$OUT/sbx/data" /data \
    --bind "$OUT/sbx/tmp" /tmp \
    --unshare-all --die-with-parent --new-session \
    --clearenv \
    --setenv PATH /usr/bin \
    --setenv HOME "$OUT/sbx/home" \
    --setenv LANG C.UTF-8 \
    --setenv TZ UTC \
    --setenv PYTHONDONTWRITEBYTECODE 1 \
    --chdir "$OUT" \
    "$@"
