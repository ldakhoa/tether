#!/bin/sh
# Checks the bookkeeping of running display streams between processes. Needs no device.
set -eu
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$(dirname "$0")"
xcrun swiftc -swift-version 6 -warnings-as-errors -parse-as-library StreamLedger.swift StreamLedgerTests.swift -o "$work/tests"
"$work/tests"
