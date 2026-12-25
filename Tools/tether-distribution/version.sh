#!/usr/bin/env bash
# Prints the version of the checkout this file is in, from Core/Cargo.toml.
set -euo pipefail

manifest="$(dirname "$0")/../../Core/Cargo.toml"
version=$(sed -n '/^\[workspace\.package\]$/,/^\[workspace\.dependencies\]$/s/^version = "\(.*\)"$/\1/p' "$manifest")
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
  { echo 'error: Core/Cargo.toml has no release version' >&2; exit 1; }
printf '%s\n' "$version"
