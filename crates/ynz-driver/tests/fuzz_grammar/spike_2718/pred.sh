#!/bin/bash
# usage: pred.sh <kind: crash|leak> <ynz-bin> <file.ynz>  -> prints BAD if the program misbehaves (exit>=128, or alloc counters unbalanced with exit 0), else OK
kind=$1; ynz=$2; src=$3
d=$(mktemp -d /tmp/pred-XXXXXX)
cp "$src" $d/p.ynz
cd $d
if [ "$kind" = crash ]; then
  timeout 60 $ynz run p.ynz > out.txt 2> err.txt; code=$?
  if [ $code -ge 128 ] && [ $code -ne 124 ]; then echo BAD; else echo OK; fi
else
  timeout 60 $ynz build p.ynz > b.txt 2>&1 || { echo OK; cd /; rm -rf $d; exit 0; }
  YNZ_ALLOC_COUNTER=1 YNZ_ALLOC_COUNTER_OUTPUT=$d/c.txt timeout 60 ./p > out.txt 2> err.txt; code=$?
  if [ $code -ne 0 ] || [ ! -s c.txt ]; then echo OK; cd /; rm -rf $d; exit 0; fi
  a=$(grep '^alloc=' c.txt | cut -d= -f2); f=$(grep '^free=' c.txt | cut -d= -f2)
  ha=$(grep '^handle_alloc=' c.txt | cut -d= -f2); hf=$(grep '^handle_free=' c.txt | cut -d= -f2)
  sa=$(grep '^string_alloc=' c.txt | cut -d= -f2); sf=$(grep '^string_free=' c.txt | cut -d= -f2)
  if [ "$a" != "$f" ] || [ "$ha" != "$hf" ] || [ "$sa" != "$sf" ]; then echo BAD; else echo OK; fi
fi
cd /; rm -rf $d
