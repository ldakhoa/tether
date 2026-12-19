#!/usr/bin/perl
# A Claude Code PreToolUse hook for Bash commands (see .claude/settings.json).
#
# On a Mac, a build or test run has to go through Scripts/heavy.sh, which lets one heavy command
# run at a time: several agents and a person often share the Mac, and unwrapped builds started
# together make it unusable (CLAUDE.md, "Building and checking"). An instruction can be forgotten,
# so this hook refuses the command and says how to run it instead.
#
# It reads the hook's JSON from standard input. Exit 0 lets the command run; exit 2 refuses it
# and gives Claude what was printed to standard error. Anything the hook cannot read is let
# through. Off a Mac (a cloud session, CI) there is nothing to share and heavy.sh's lock does not
# exist, so everything is let through there too.
use strict;
use warnings;
use JSON::PP;

exit 0 unless $^O eq 'darwin';

my $input = do { local $/; <STDIN> };
my $command = eval { decode_json($input)->{tool_input}{command} };
exit 0 unless defined $command && !ref $command;

# Text that is not a command: here-documents, then quoted strings (commit messages, patterns).
$command =~ s/<<-?\s*(['"]?)(\w+)\1.*?\n\s*\2\b//gs;
$command =~ s/"(?:[^"\\]|\\.)*"//gs;
$command =~ s/'[^']*'//gs;

my @problems;
for my $part (split /&&|\|\||[;|\n]|\$\(|[()`]/, $command) {
    my $wrapped = 0;
    # What may stand in front of the command itself.
    while (1) {
        next if $part =~ s/^\s+//;
        next if $part =~ s/^[A-Za-z_][A-Za-z0-9_]*=\S*//;
        next if $part =~ s/^(?:time|exec|command|env)\b//;
        next if $part =~ s/^nice(?:\s+-n\s*\d+|\s+-\d+)?//;
        if ($part =~ s/^\S*heavy\.sh\b//) { $wrapped = 1; next; }
        next if $part =~ s/^\S*with-(?:simulator|emulator)\.sh\s+\S+//;
        last;
    }
    my $heavy =
           $part =~ /^cargo(?:\s+\+\S+)?\s+(?:build|test|clippy|check|bench|doc|install)\b/
        || $part =~ /^swift\s+(?:build|test)\b/
        || $part =~ /^tuist\s+(?:generate|build|test|install|cache)\b/
        || $part =~ /^xcodebuild\b.*\s(?:build|test|archive|analyze)\b/
        || $part =~ /^xcodebuild\b.*\s(?:build-for-testing|test-without-building)\b/
        || $part =~ /^(?:\.\.?\/)*Scripts\/build-(?:core|remote-core|standalone)\.sh\b/;
    next unless $heavy;
    my ($shown) = $part =~ /^(\S+(?:\s+\S+)?)/;
    if (!$wrapped) {
        push @problems, "`$shown` is not wrapped in Scripts/heavy.sh.";
    }
    if ($part =~ /^swift\s+test\b.*\s--parallel\b/) {
        push @problems, "`swift test --parallel` starts one process per core; use `-j 8` instead.";
    }
}
exit 0 unless @problems;

print STDERR join("\n", @problems), "\n",
    "Builds and tests on this Mac run one at a time, so that it stays usable for everyone ",
    "working on it. Run the command as `Scripts/heavy.sh <command>` (with `-j 8` or `-jobs 8`), ",
    "from a package folder as `../../Scripts/heavy.sh <command>`, or use the make target that ",
    "already does (`make` lists them).\n";
exit 2;
