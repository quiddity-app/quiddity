#!/bin/sh
# Puts a process, and everything it goes on to start, in a cgroup that may not
# take the last 2 GiB of the machine. For a GitHub runner, where `sudo` asks no
# password and cgroups are version 2.
#
# A mutant can turn a parser into a loop that allocates for ever. Left alone, it
# takes all the memory within seconds and the runner is lost, with every result
# the job had. Under the limit, the kernel kills the biggest process in the
# group, which is the test that ran away: the test fails, and the mutant is
# caught.
#
# Usage: limit-memory.sh PID
set -eu

group=/sys/fs/cgroup/mutants
total_kib=$(awk '/^MemTotal:/ { print $2 }' /proc/meminfo)

sudo mkdir -p "$group"
echo $(((total_kib - 2 * 1024 * 1024) * 1024)) | sudo tee "$group/memory.max" >/dev/null
# Swapping would only put off the same end, slowly.
echo 0 | sudo tee "$group/memory.swap.max" >/dev/null
echo "$1" | sudo tee "$group/cgroup.procs" >/dev/null
