#!/usr/bin/env bash
# Use portable userspace when emulating a CPU with fewer features than the runner.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
binary=${1:?Pass an executable path relative to the repository}
docker run --rm --mount "type=bind,src=$root,dst=/work,readonly" --workdir /work \
  ubuntu:26.04@sha256:d66b366dac61b575bee2aef07e9c26e8070096fbe84a3d4d3eb0da069b5d76db \
  bash -euc 'apt-get update -qq
    apt-get install -y --no-install-recommends python3 qemu-user libssl3t64
    python3 scripts/check-cpu-baseline.py --exe "$1"' baseline "$binary"
