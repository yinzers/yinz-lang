#!/bin/bash
# usage: exp.sh <workload> <name> <flags>  -> builds exp/<workload>.<name>
w=$1; n=$2; fl=$3
cd /work/repo/target/spike
perl scripts/xform.pl "$fl" < src/$w.ll > exp/$w.$n.ll && scripts/relink.sh exp/$w.$n.ll exp/$w.$n
