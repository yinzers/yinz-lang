#!/usr/bin/perl
# throwaway: move every non-entry alloca of each function into its entry block (hoistalloca experiment for #4244)
use strict; use warnings;
my $src = do { local $/; <STDIN> };
$src =~ s{(define [^\n]*\{\n)(.*?\n\}\n)}{
  my ($h,$b)=($1,$2); my @al; my $first=1; my @lines=split /\n/, $b; my @keep;
  my $inentry=1;
  for my $l (@lines) { if ($l =~ /^[\w.]+:/ && !$first) { $inentry=0; } if ($l =~ /^entry:/) {$first=0; $inentry=1;} 
    if (!$inentry && $l =~ /^\s+%[\w.]+ = alloca /) { push @al,$l; next; } push @keep,$l; }
  my $out=''; my $done=0; for my $l (@keep) { $out.="$l\n"; if(!$done && $l =~ /^entry:/){ $out.=join("\n",@al)."\n" if @al; $done=1; } }
  "$h$out"
}gse;
print $src;
