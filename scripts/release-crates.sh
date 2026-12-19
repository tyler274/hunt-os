#!/usr/bin/env bash
# Publish the crates.io crates when their version is ahead of the registry.
#
# Usage:
#   scripts/release-crates.sh --check    # decide and dry-run; never uploads
#   scripts/release-crates.sh --publish  # upload crates that are ahead
#
# Order is fixed: agent-board-sqlite, then agent-board, then agent-board-cli.
# A crate whose version already matches crates.io is skipped. A version that is
# not greater than crates.io fails. A dirty tree fails. Nothing is uploaded
# unless --publish is set and CARGO_REGISTRY_TOKEN is present.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

mode=""
case "${1:-}" in
  --check) mode=check ;;
  --publish) mode=publish ;;
  *)
    echo "usage: scripts/release-crates.sh --check|--publish" >&2
    exit 2
    ;;
esac

if [ -n "$(git status --porcelain)" ]; then
  echo "release-crates: refusing a dirty tree" >&2
  git status --porcelain >&2
  exit 1
fi

# name, then the crates.io dependency that must already be published.
crates=(agent-board-sqlite agent-board agent-board-cli)

crate_version() {
  cargo metadata --locked --no-deps --format-version 1 \
    | python3 -c 'import json,sys; name=sys.argv[1]; pkgs=json.load(sys.stdin)["packages"];
print(next(p["version"] for p in pkgs if p["name"]==name))' "$1"
}

# Prints the highest non-yanked version, or empty when the crate is absent.
registry_version() {
  local name="$1"
  local body status
  body=$(mktemp)
  status=$(curl -sS -A 'hunt-os-release (https://github.com/tyler274/hunt-os)' \
    -o "$body" -w '%{http_code}' "https://crates.io/api/v1/crates/${name}")
  if [ "$status" = "404" ]; then
    rm -f "$body"
    return 0
  fi
  if [ "$status" != "200" ]; then
    echo "release-crates: crates.io returned HTTP ${status} for ${name}" >&2
    rm -f "$body"
    exit 1
  fi
  python3 -c 'import json,sys
def key(v):
    core=v.split("-",1)[0].split("+",1)[0]
    return tuple(int(p) for p in core.split("."))
data=json.load(open(sys.argv[1]))
versions=[v["num"] for v in data["versions"] if not v["yanked"]]
print(max(versions, key=key) if versions else "")' "$body"
  rm -f "$body"
}

# Exit 0 when left > right, 1 when equal, 2 when left < right, 3 on a bad version.
semver_cmp() {
  python3 -c 'import sys
def parse(v):
    core=v.split("-",1)[0].split("+",1)[0]
    parts=core.split(".")
    if len(parts)!=3 or not all(p.isdigit() for p in parts):
        print(f"release-crates: unsupported version {v}", file=sys.stderr)
        raise SystemExit(3)
    return tuple(int(p) for p in parts)
left, right = parse(sys.argv[1]), parse(sys.argv[2])
raise SystemExit(0 if left>right else 1 if left==right else 2)' "$1" "$2"
}

wait_for_index() {
  local name="$1" want="$2" tries=0 got=""
  while [ "$tries" -lt 30 ]; do
    got=$(registry_version "$name")
    if [ "$got" = "$want" ]; then
      echo "release-crates: ${name} ${want} is visible on crates.io"
      return 0
    fi
    tries=$((tries + 1))
    sleep 10
  done
  echo "release-crates: ${name} ${want} did not appear on crates.io" >&2
  exit 1
}

declare -A local_ver=()
declare -A remote_ver=()
declare -A action=()

for name in "${crates[@]}"; do
  local_ver[$name]=$(crate_version "$name")
  remote_ver[$name]=$(registry_version "$name")
  local_v=${local_ver[$name]}
  remote_v=${remote_ver[$name]}
  if [ -z "$remote_v" ]; then
    action[$name]=publish
    echo "release-crates: ${name} ${local_v} is not on crates.io; will publish"
    continue
  fi
  set +e
  semver_cmp "$local_v" "$remote_v"
  cmp=$?
  set -e
  case "$cmp" in
    0)
      action[$name]=publish
      echo "release-crates: ${name} ${local_v} is ahead of crates.io ${remote_v}; will publish"
      ;;
    1)
      action[$name]=skip
      echo "release-crates: ${name} ${local_v} is already on crates.io; skip"
      ;;
    2)
      echo "release-crates: ${name} ${local_v} is not greater than crates.io ${remote_v}" >&2
      exit 1
      ;;
    *)
      echo "release-crates: could not compare ${name} ${local_v} with crates.io ${remote_v}" >&2
      exit 1
      ;;
  esac
done

# A dependent crate cannot publish until its dependency version is on the index
# or is published earlier in this same run.
require_dep() {
  local dep="$1" need="$2" consumer="$3"
  if [ "${action[$dep]}" = "publish" ]; then
    return 0
  fi
  local have=${remote_ver[$dep]}
  if [ -z "$have" ]; then
    echo "release-crates: ${consumer} needs ${dep} ${need}, which is not on crates.io" >&2
    exit 1
  fi
  set +e
  semver_cmp "$need" "$have"
  local cmp=$?
  set -e
  # need > have means the dependency version this crate requires is not published.
  if [ "$cmp" -eq 0 ]; then
    echo "release-crates: ${consumer} needs ${dep} ${need}, but crates.io has ${have}" >&2
    exit 1
  fi
  if [ "$cmp" -ne 1 ] && [ "$cmp" -ne 2 ]; then
    echo "release-crates: could not compare ${dep} ${need} with crates.io ${have}" >&2
    exit 1
  fi
}

if [ "${action[agent-board]}" = "publish" ]; then
  require_dep agent-board-sqlite "${local_ver[agent-board-sqlite]}" agent-board
fi
if [ "${action[agent-board-cli]}" = "publish" ]; then
  require_dep agent-board "${local_ver[agent-board]}" agent-board-cli
fi

to_publish=()
for name in "${crates[@]}"; do
  if [ "${action[$name]}" = "publish" ]; then
    to_publish+=("$name")
  fi
done

if [ "${#to_publish[@]}" -eq 0 ]; then
  echo "release-crates: every published crate already matches crates.io; nothing to do"
  exit 0
fi

# Package only the first crate that will publish. Later crates resolve their
# workspace dependency from crates.io, so they are packaged after that
# dependency is indexed.
first=${to_publish[0]}
echo "release-crates: packaging ${first} ${local_ver[$first]}"
cargo package --locked -p "$first"

if [ "$mode" = "check" ]; then
  if [ "$first" = "agent-board-sqlite" ]; then
    cargo publish --locked --dry-run -p agent-board-sqlite
  else
    echo "release-crates: ${first} dry-run waits until its dependency is on crates.io"
  fi
  echo "release-crates: check passed; no crate was uploaded"
  exit 0
fi

if [ -z "${CARGO_REGISTRY_TOKEN:-}" ]; then
  echo "release-crates: CARGO_REGISTRY_TOKEN is unset; refusing to publish" >&2
  exit 1
fi

for name in "${to_publish[@]}"; do
  echo "release-crates: dry-run ${name} ${local_ver[$name]}"
  cargo publish --locked --dry-run -p "$name"
  echo "release-crates: publishing ${name} ${local_ver[$name]}"
  cargo publish --locked -p "$name"
  wait_for_index "$name" "${local_ver[$name]}"
done

echo "release-crates: publish finished"
