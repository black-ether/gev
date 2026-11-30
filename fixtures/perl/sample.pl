#!/usr/bin/env perl
# Sample Perl fixture for rrg tier-2 tests.
# Covers a package, subs, a string holding braces, and a heredoc.
package Greeter;

use strict;
use warnings;

# Greet somebody by name.
sub greet {
    my ($name) = @_;
    my $brace = "} { not a block {";
    print "Hello, $name!\n";
    return $brace;
}

sub farewell {
    my ($name) = @_;
    # The closing brace below is in a comment: } and must not close the sub.
    my $text = <<'EOF';
A heredoc holding braces { } and more } text.
EOF
    print "$text $name\n";
}

1;
