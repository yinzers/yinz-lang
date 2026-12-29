#!/usr/bin/perl
# usage: xform.pl flag,flag,... < in.ll > out.ll   (throwaway IR edits for spike #4206)
use strict; use warnings;
my %f = map { $_ => 1 } split /,/, $ARGV[0];
my $src = do { local $/; <STDIN> };
my @out; my $cur = ""; my $pcblock = ""; my @pcblocks; my $pck = 0;
for my $line (split /\n/, $src) {
  if ($line =~ /^([\w.]+):/) { $cur = $1; }
  if ($f{nopreempt} && $line =~ /\@ynz_rt_check_preempt\(/ && $line =~ /^\s+(?:%\w+ = )?(?:tail )?call/) { next; }
  if ($f{nostack} && $line =~ /\@llvm\.stackrestore\.p0\(/ && $line =~ /^\s+(?:tail )?call/) { next; }
  if ($f{nostack} && $line =~ /^\s+%\w+ = (?:tail )?call ptr \@llvm\.stacksave\.p0\(\)/) { next; }
  if ($f{noovf} && $line =~ /^\s+(%[\w.]+) = (?:tail )?call \{ i64, i1 \} \@llvm\.(sadd|smul)\.with\.overflow\.i64\((i64 [^,]+), (i64 [^)]+)\)/) {
    my ($x,$op,$a,$b)=($1,$2,$3,$4); my $ir = $op eq 'sadd' ? 'add' : 'mul';
    $a =~ s/^i64 //; $b =~ s/^i64 //; 
    push @out, "  $x.v = $ir i64 $a, $b";
    push @out, "  $x.a = insertvalue { i64, i1 } poison, i64 $x.v, 0";
    push @out, "  $x = insertvalue { i64, i1 } $x.a, i1 false, 1";
    next;
  }
  if ($f{inlineget} && $line =~ /^\s+%\w+ = (?:tail )?call i64 \@ynz_array_get\(/ && $line =~ s/\@ynz_array_get\(/\@get_i64_inline(/) { }
  if ($f{pure_count} && $line =~ /^declare i64 \@ynz_string_count\(ptr\)/) { $line = 'declare i64 @ynz_string_count(ptr) memory(argmem: read) nounwind willreturn speculatable'; }
  if ($f{pure_get} && $line =~ /^declare i64 \@ynz_array_get\(/) { $line = 'declare i64 @ynz_array_get(ptr, i64, ptr) memory(argmem: readwrite) nounwind willreturn'; }
  if ($f{strlen} && $line =~ s/\@ynz_string_count\(/\@ynz_string_byte_count(/) { }
  if ($f{regpreempt} && $line =~ /^\s+(?:%\w+ = )?(?:tail )?call i8 \@ynz_rt_check_preempt\(ptr null\)/) {
    my $k = $pck++; push @pcblocks, [$cur, "pc.cont$k"];
    push @out, "  %pc.v$k = load i32, ptr %pc.slot, align 4", "  %pc.n$k = add i32 %pc.v$k, -1", "  store i32 %pc.n$k, ptr %pc.slot, align 4", "  %pc.z$k = icmp eq i32 %pc.n$k, 0", "  br i1 %pc.z$k, label %pc.slow$k, label %pc.cont$k", "pc.slow$k:", "  %pc.r$k = call i8 \@ynz_rt_check_preempt(ptr null)", "  store i32 1048576, ptr %pc.slot, align 4", "  br label %pc.cont$k", "pc.cont$k:";
    next;
  }
  if ($f{inlinepreempt} && $line =~ /^\s+%(\w+) = (?:tail )?call i8 \@ynz_rt_check_preempt\(ptr null\)/) {
    $pcblock = $cur;
    push @out, "  %pc.v = load i32, ptr \@preempt_countdown, align 4";
    push @out, "  %pc.n = add i32 %pc.v, -1";
    push @out, "  store i32 %pc.n, ptr \@preempt_countdown, align 4";
    push @out, "  %pc.exp = icmp ule i32 %pc.v, 1";
    push @out, "  br i1 %pc.exp, label %pc.slow, label %pc.cont";
    push @out, "pc.slow:";
    push @out, "  %pc.r = call i8 \@ynz_rt_check_preempt(ptr null)";
    push @out, "  store i32 1048576, ptr \@preempt_countdown, align 4";
    push @out, "  br label %pc.cont";
    push @out, "pc.cont:";
    next;
  }
  if ($f{nobudget} && $line =~ /^\s+store i64 %preempt_budget_after[\w]*, ptr \@ynz_preempt_budget/) { next; }
  if ($f{inlinecount} && $line =~ /^(\s+)(%[\w.]+) = (?:tail )?call i64 \@ynz_array_count\((ptr [^)]+)\)/) { my ($ind,$res,$a)=($1,$2,$3); push @out, "${ind}${res}.lp = getelementptr inbounds i8, $a, i64 8", "${ind}$res = load i64, ptr ${res}.lp, align 8"; next; }
  push @out, $line;
}
my $o = join("\n", @out) . "\n";
for my $pb (@pcblocks) { my ($from,$to) = @$pb; $o =~ s/(\[ [^,\]]+, )%\Q$from\E( \])/$1%$to$2/g; }
if ($f{regpreempt}) { $o =~ s/(define [^\n]*\n)entry:\n(.*?\n\}\n)/my ($h,$b)=($1,$2); (index($b,"%pc.slot")>=0) ? "${h}entry:\n  %pc.slot = alloca i32, align 4\n  store i32 1048576, ptr %pc.slot, align 4\n$b" : "${h}entry:\n$b"/gse; }
if ($pcblock ne "") { $o =~ s/(\[ [^,\]]+, )%\Q$pcblock\E( \])/$1%pc.cont$2/g; }
if ($f{hoistcount} && $o =~ s/^(\s+%s_count = (?:tail )?call i64 \@ynz_string_count\(ptr %1\))\n//m) { my $call = $1; $o =~ s/(define i64 \@member\([^\n]*\n)entry:\n/$1entry:\n$call\n/; }
if ($f{constreps} && $o =~ m/(define i64 \@member\(.*?\n\}\n)/s) { my $body = $1; my $nb = $body; $nb =~ s/(?<![\w%.])%2(?![\w.])/33554432/g; $nb =~ s/define i64 \@member\(([^)]*)33554432/define i64 \@member($1%2/; $o =~ s/\Q$body\E/$nb/; }
if ($f{inlineget64}) { $o =~ s/(= (?:tail )?call i64 )\@ynz_array_get\(/$1\@get_64_inline(/g; $o .= <<'IR';

declare void @llvm.memcpy.p0.p0.i64(ptr noalias nocapture writeonly, ptr noalias nocapture readonly, i64, i1 immarg)
declare void @llvm.memset.p0.i64(ptr nocapture writeonly, i8, i64, i1 immarg)
define internal i64 @get_64_inline(ptr noalias readonly %arr, i64 %idx, ptr noalias %out) alwaysinline {
entry:
  %lenp = getelementptr inbounds i8, ptr %arr, i64 8
  %len = load i64, ptr %lenp, align 8
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %oobb, label %ok
ok:
  %data = load ptr, ptr %arr, align 8
  %off = mul nsw i64 %idx, 64
  %slot = getelementptr inbounds i8, ptr %data, i64 %off
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %out, ptr align 8 %slot, i64 64, i1 false)
  ret i64 1
oobb:
  call void @llvm.memset.p0.i64(ptr align 8 %out, i8 0, i64 64, i1 false)
  ret i64 0
}
IR
}
if ($f{inlineget}) {
  $o .= <<'IR';

define internal i64 @get_i64_inline(ptr noalias readonly %arr, i64 %idx, ptr %out) alwaysinline {
entry:
  %lenp = getelementptr inbounds i8, ptr %arr, i64 8
  %len = load i64, ptr %lenp, align 8
  %oob = icmp uge i64 %idx, %len
  %oob.nb = and i1 %oob, false
  br i1 %oob, label %oobb, label %ok
ok:
  %data = load ptr, ptr %arr, align 8
  %slot = getelementptr inbounds i64, ptr %data, i64 %idx
  %v = load i64, ptr %slot, align 8
  store i64 %v, ptr %out, align 8
  ret i64 1
oobb:
  store i64 0, ptr %out, align 8
  ret i64 0
}
IR
}
if ($f{nobounds}) { $o =~ s/br i1 %oob, label %oobb, label %ok/br i1 %oob.nb, label %oobb, label %ok/; }
if ($f{deref}) { $o =~ s/(define i64 \@member\(ptr noalias readonly )(%0)/$1dereferenceable(32) $2/; }
if ($f{strlen}) { $o =~ s/(declare i64 \@ynz_string_count\(ptr\)[^\n]*\n)/$1declare i64 \@ynz_string_byte_count(ptr)\n/; }
if ($f{inlinepreempt}) { $o .= "\n\@preempt_countdown = internal thread_local(localexec) global i32 1048576, align 4\n"; }
print $o;
