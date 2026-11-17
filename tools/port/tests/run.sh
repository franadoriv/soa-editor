#!/bin/bash
# Tests for tools/port/becc.py. Run in WSL (Ubuntu) from the repository root:
#     bash tools/port/tests/run.sh
# Needs clang-18, gcc-multilib, gcc-powerpc-linux-gnu and qemu-user.
# For each test: the PowerPC build under qemu is the reference, the becc build must print the same, and
# the plain x86 build must not (otherwise the test does not depend on byte order).
set -u
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && cd .. && pwd)"
out="${BECC_TEST_OUT:-/tmp/becc-tests}"
mkdir -p "$out"
status=0
for source in "$here"/be_*.c; do
  name="$(basename "$source" .c)"
  powerpc-linux-gnu-gcc -static -O1 -fsigned-char -fno-builtin -w "$source" -o "$out/$name.ppc" || { status=1; continue; }
  qemu-ppc "$out/$name.ppc" > "$out/$name.ref" || { echo "FAIL $name: reference run"; status=1; continue; }
  python3 "$root/tools/port/becc.py" --keep-ir -w -o "$out/$name.o" "$source" || { echo "FAIL $name: becc"; status=1; continue; }
  clang-18 --target=i386-linux-gnu -fno-pic -no-pie -O1 "$out/$name.o" "$root/port/host/becc_rt.c" "$here/wg_stub.c" -o "$out/$name.be" || { status=1; continue; }
  "$out/$name.be" > "$out/$name.out" || { echo "FAIL $name: becc run"; status=1; continue; }
  clang-18 --target=i386-linux-gnu -O1 -malign-double -fno-builtin -w "$source" -o "$out/$name.le" && "$out/$name.le" > "$out/$name.native"
  if ! diff -q "$out/$name.ref" "$out/$name.out" > /dev/null; then
    echo "FAIL $name: becc output differs from the PowerPC reference"
    diff "$out/$name.ref" "$out/$name.out" | head -20
    status=1
  elif diff -q "$out/$name.ref" "$out/$name.native" > /dev/null; then
    echo "FAIL $name: the native x86 build prints the same, so the test proves nothing"
    status=1
  else
    echo "ok   $name: $(wc -l < "$out/$name.ref") lines equal to PowerPC; native x86 differs in $(diff "$out/$name.ref" "$out/$name.native" | grep -c '^>') lines"
  fi
done
exit $status
