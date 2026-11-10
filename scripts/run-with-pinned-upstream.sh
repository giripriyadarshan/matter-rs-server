#!/usr/bin/env bash
# Runs cargo commands in a fresh copy of this workspace that builds upstream rs-matter-controller
# from a pinned clone of upstream matter-rs instead of the live checkout at ../matter-rs, which
# another session may be changing. Rules 10 and 11 of docs/agents/parallel-work.md say when and why.
#
# Usage: scripts/run-with-pinned-upstream.sh --upstream <commit> --name <name> [--commit <commit>]
#            [--keep-target] [--repin] '<cargo arguments>'...
#
#   --upstream <commit>  upstream commit to build against, resolved in ../matter-rs (required);
#                        `main` names upstream's main as it is when the run starts
#   --name <name>        names the copy and its target dir (required; letters, digits, '.', '_',
#                        '-')
#   --commit <commit>    copy this matter-rs-server commit instead of the working tree
#   --keep-target        keep the target dir for the next run with the same name and pin
#   --repin              re-create the pin from a fresh clone of upstream once no other run
#                        holds it
#
# Every other argument is one cargo command, its words split on whitespace (no quoting inside):
#
#   scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a38 \
#       'test -p rs-matter-ws-client --test dependency_guardrails' \
#       'clippy -p rs-matter-ws-client --all-targets -- -D warnings'
#
# Each upstream commit has its own pin directory, target/pin/<first 12 hex digits of the commit>/,
# so pins of different commits coexist and a pin never moves to another commit. In it, matter-rs
# is a clone of upstream detached at the commit (created when missing), and the copy
# matter-rs-server-<name> and its target dir target-<name> sit beside it, so the copy's
# ../matter-rs resolves to the pin. Every run holds the pin directory's lock shared; creating or
# re-creating the pin takes it exclusively, so it waits for every run that holds the pin. Every
# file of the copy gets a fresh modification time, so a kept target dir never serves a stale build.
# The script refuses to run while the pin's working tree is dirty or its HEAD is not the commit,
# deletes the copy and (without --keep-target) its target dir afterwards, and exits 0 when every
# command passed, 1 when one failed, and 2 when it refused to run or the pin changed during the run.
set -euo pipefail

die() {
    printf 'run-with-pinned-upstream: %s\n' "$*" >&2
    exit 2
}

say() {
    printf 'run-with-pinned-upstream: %s\n' "$*" >&2
}

usage() {
    awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"
}

upstream_rev='' name='' server_rev='' keep_target=false repin=false
commands=()
while (($#)); do
    case $1 in
    --upstream | --name | --commit)
        (($# >= 2)) || die "$1 needs a value (see --help)"
        case $1 in
        --upstream) upstream_rev=$2 ;;
        --name) name=$2 ;;
        --commit) server_rev=$2 ;;
        esac
        shift 2
        ;;
    --keep-target) keep_target=true && shift ;;
    --repin) repin=true && shift ;;
    -h | --help) usage && exit 0 ;;
    -*) die "unknown option $1 (see --help)" ;;
    *) commands+=("$1") && shift ;;
    esac
done
[[ -n $upstream_rev ]] || die "--upstream <commit> is required (see --help)"
[[ $name =~ ^[A-Za-z0-9._-]+$ ]] || die "--name <name> is required: letters, digits, '.', '_', '-'"
((${#commands[@]})) || die "give at least one cargo command (see --help)"

# Read the repositories without taking optional locks, so `git status` and `git diff` never
# rewrite an index, and never follow GIT_DIR and friends inherited from a calling git hook.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY \
    GIT_ALTERNATE_OBJECT_DIRECTORIES
export GIT_OPTIONAL_LOCKS=0

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && git rev-parse --show-toplevel)
[[ $repo != */target/pin/* ]] || die "run this from the main working tree, not from a copy"
upstream=$repo/../matter-rs # the checkout that the path dependency in the root Cargo.toml names

upstream_sha=$(git -C "$upstream" rev-parse --verify --quiet "$upstream_rev^{commit}") ||
    die "upstream $upstream has no commit $upstream_rev"
server_sha=$(git -C "$repo" rev-parse --verify --quiet "${server_rev:-HEAD}^{commit}") ||
    die "matter-rs-server has no commit ${server_rev:-HEAD}"
pin_root=$repo/target/pin/${upstream_sha:0:12}
pin=$pin_root/matter-rs # beside the copy, so that ../matter-rs in the copy resolves to the pin
copy=$pin_root/matter-rs-server-$name
target_dir=$pin_root/target-$name

# Prints why the pin is not a clean checkout of $upstream_sha on its own main, or nothing.
pin_problem() {
    local head changes
    if [[ ! -d $pin/.git ]]; then
        echo "$pin is not a git clone"
        return
    fi
    head=$(git -C "$pin" rev-parse --verify --quiet HEAD) || head=none
    [[ $head == "$upstream_sha" ]] || echo "its HEAD is $head, not $upstream_sha"
    changes=$(git -C "$pin" status --porcelain --untracked-files=all) ||
        changes='(git status failed)'
    [[ -z $changes ]] || printf 'its working tree is dirty:\n%s\n' "$changes"
    git -C "$pin" merge-base --is-ancestor "$upstream_sha" refs/heads/main 2>/dev/null ||
        echo "$upstream_sha is not reachable from its main"
}

# Takes the pin directory's lock in mode $1 (-s or -x), saying what it waits for, if anything.
lock_pin() {
    flock -n "$1" 9 || {
        say "waiting for $2"
        flock "$1" 9
    }
}

if $repin || [[ ! -e $pin ]]; then
    git -C "$upstream" merge-base --is-ancestor "$upstream_sha" refs/heads/main ||
        die "upstream commit $upstream_sha is not reachable from upstream main"
fi
mkdir -p -- "$pin_root"
exec 9>"$pin_root/.lock"
if $repin || [[ ! -e $pin ]]; then
    lock_pin -x "every run that holds the pin $pin to finish"
    if $repin || [[ ! -e $pin ]]; then
        say "cloning the pin $pin at $upstream_sha"
        rm -rf -- "$pin"
        # A clone, never `git worktree add`, which would write into upstream's .git.
        git clone --quiet --no-local --no-checkout --branch main -- "$upstream" "$pin"
        git -C "$pin" -c advice.detachedHead=false checkout --quiet --detach "$upstream_sha"
    fi
    flock -s 9
else
    lock_pin -s "the re-creation of the pin $pin to finish"
fi
problem=$(pin_problem)
[[ -z $problem ]] || die "refusing to run: the pin $pin is not a clean checkout of upstream" \
    "$upstream_sha: $problem (--repin re-creates it once no other run holds it)"

mkdir -- "$copy" 2>/dev/null || die "$copy exists: another run uses the name $name, or a" \
    "stopped run left it behind (delete it)"
cleanup() {
    rm -rf -- "$copy"
    $keep_target || rm -rf -- "$target_dir"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

git clone --quiet --no-local --no-checkout -- "$repo" "$copy"
git -C "$copy" cat-file -e "$server_sha^{commit}" 2>/dev/null ||
    die "matter-rs-server commit $server_sha is on no branch or tag, so the copy cannot hold it"
git -C "$copy" -c advice.detachedHead=false checkout --quiet --detach "$server_sha"
if [[ -z $server_rev ]]; then
    # Bring over the working tree: every path that differs from HEAD, staged or not (deletions
    # included), and every untracked path that is not ignored. Copied files get fresh mtimes.
    changed=$copy/.git/working-tree-paths
    {
        git -C "$repo" diff --name-only --no-renames -z HEAD --
        git -C "$repo" ls-files -z --others --exclude-standard
    } >"$changed"
    while IFS= read -r -d '' path; do
        if [[ -L $repo/$path || -f $repo/$path ]]; then
            mkdir -p -- "$(dirname -- "$copy/$path")"
            cp -P --preserve=mode -- "$repo/$path" "$copy/$path"
        elif [[ ! -e $repo/$path ]]; then
            rm -f -- "$copy/$path"
        fi
    done <"$changed"
    count=$(tr -cd '\0' <"$changed" | wc -c)
    server_source="the working tree on $server_sha ($count changed paths)"
else
    server_source="commit $server_sha"
fi
# Cargo judges freshness by modification times, not content, so a copy that kept its source's old
# times (as `rsync -a` or `cp -p` would) could reuse a stale build from a kept target dir. Give
# every file of the copy a fresh time, newer than any build there.
find "$copy" -path "$copy/.git" -prune -o -type f -exec touch -c -- {} +

# The guardrail dependency_rs_matter_controller_built_from_clean_upstream_main also checks that
# the pin is this commit.
export MATTER_RS_UPSTREAM_COMMIT=$upstream_sha
printf 'upstream: %s, clean and detached at %s (its main: %s)\n' \
    "$pin" "$upstream_sha" "$(git -C "$pin" rev-parse refs/heads/main)"
printf 'matter-rs-server: %s, copied to %s\n' "$server_source" "$copy"
printf 'target dir: %s%s\n' "$target_dir" "$($keep_target && echo ' (kept afterwards)' || true)"
results=()
status=0
for command in "${commands[@]}"; do
    read -r -a words <<<"$command"
    printf '\n==> cargo %s\n' "$command"
    if (cd -- "$copy" && CARGO_TARGET_DIR=$target_dir cargo "${words[@]}" 9>&-); then
        results+=("ok      cargo $command")
    else
        code=$?
        results+=("FAILED  cargo $command (exit $code)")
        status=1
    fi
done

printf '\n'
printf '%s\n' "${results[@]}"
problem=$(pin_problem)
[[ -z $problem ]] || die "the pin changed during the run, so these results are unverified: $problem"
printf 'upstream %s (pinned clone, clean), matter-rs-server %s\n' "$upstream_sha" "$server_source"
exit "$status"
