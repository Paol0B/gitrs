#!/bin/sh
# Samples a process's resident memory (VmRSS, kB) every 100 ms while a command runs and prints
# baseline, peak and growth (spec §16 criterion 2).   rss.sh <pid> <command...>
set -eu
pid=$1
shift
rss() { awk '/^VmRSS/ {print $2}' "/proc/$pid/status"; }
base=$(rss)
peak=$base
out=$(mktemp)
"$@" > "$out" 2>&1 &
cmd=$!
while kill -0 "$cmd" 2>/dev/null; do
  r=$(rss)
  [ "$r" -gt "$peak" ] && peak=$r
  sleep 0.1
done
wait "$cmd" && status=0 || status=$?
tail -3 "$out"
rm -f "$out"
echo "baseline_kB=$base peak_kB=$peak growth_kB=$((peak - base)) exit=$status"
