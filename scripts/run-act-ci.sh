#!/usr/bin/env bash
# Local HuntOS CI runner powered by nektos/act and the cached HuntOS CI image.
#
# Usage:
#   scripts/run-act-ci.sh --build-image
#   scripts/run-act-ci.sh --job fast-gates
#   scripts/run-act-ci.sh --job ui-static
#   scripts/run-act-ci.sh --job python-orchestrator
#   scripts/run-act-ci.sh --job rust-clippy-wasm
#   scripts/run-act-ci.sh --all [--event pull_request|push|workflow_dispatch]
#   scripts/run-act-ci.sh --list
set -euo pipefail

IMAGE_TAG="${HUNT_CI_IMAGE:-ghcr.io/tyler274/hunt-os-ci:latest}"
WORKFLOW_FILE=".github/workflows/ci.yml"
EVENT_NAME="workflow_dispatch"
JOB_NAME=""
RUN_ALL=0
BUILD_IMAGE=0
LIST_JOBS=0

usage() {
  sed -n '2,12p' "$0"
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --build-image)
      BUILD_IMAGE=1
      ;;
    --job)
      shift
      JOB_NAME="${1:?--job requires a CI job name (e.g., fast-gates, ui-static, python-orchestrator, rust-clippy-wasm)}"
      ;;
    --job=*)
      JOB_NAME="${1#--job=}"
      ;;
    --all)
      RUN_ALL=1
      ;;
    --event)
      shift
      EVENT_NAME="${1:?--event requires an event name (e.g., pull_request, push, workflow_dispatch)}"
      ;;
    --event=*)
      EVENT_NAME="${1#--event=}"
      ;;
    --list)
      LIST_JOBS=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "run-act-ci.sh: unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

root=$(git rev-parse --show-toplevel)
cd "$root"

if [ "$BUILD_IMAGE" = "1" ]; then
  if ! command -v docker >/dev/null 2>&1; then
    echo "run-act-ci.sh: docker is required to build $IMAGE_TAG" >&2
    exit 1
  fi
  echo "==> Building local HuntOS CI image: $IMAGE_TAG (from ci.Dockerfile)"
  docker build -f ci.Dockerfile -t "$IMAGE_TAG" .
  if [ "$RUN_ALL" = "0" ] && [ -z "$JOB_NAME" ] && [ "$LIST_JOBS" = "0" ]; then
    exit 0
  fi
fi

if ! command -v act >/dev/null 2>&1; then
  echo "run-act-ci.sh: 'act' not found on PATH. Install nektos/act or run inside 'nix shell nixpkgs#act'." >&2
  exit 1
fi

if [ "$LIST_JOBS" = "1" ]; then
  exec act -W "$WORKFLOW_FILE" --list
fi

if ! docker image inspect "$IMAGE_TAG" >/dev/null 2>&1; then
  echo "run-act-ci.sh: local image '$IMAGE_TAG' not found." >&2
  echo "Run: scripts/run-act-ci.sh --build-image  (or: docker pull $IMAGE_TAG)" >&2
  exit 1
fi

if [ -n "$JOB_NAME" ]; then
  echo "==> Running HuntOS CI job '$JOB_NAME' locally via act ($EVENT_NAME)"
  exec act "$EVENT_NAME" -W "$WORKFLOW_FILE" -j "$JOB_NAME"
fi

if [ "$RUN_ALL" = "1" ]; then
  echo "==> Running full HuntOS CI DAG locally via act ($EVENT_NAME)"
  exec act "$EVENT_NAME" -W "$WORKFLOW_FILE"
fi

usage >&2
exit 2
