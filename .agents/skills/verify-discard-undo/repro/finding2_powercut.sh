#!/usr/bin/env bash
# Cuts the power on real ext4 disks after L1 Git's real Discard, Undo and Redo,
# and checks that Undo still brings the work back. It builds the code as it is,
# and once more without each part of the fix for finding 2, to show that every
# part is needed. Needs Docker, which runs it as root in a throwaway container.
#
#   .agents/skills/verify-discard-undo/repro/finding2_powercut.sh
#
# The cut is ext4's shutdown ioctl without a journal flush: whatever had not
# reached the disk is gone. Before the cut, one disk commits its metadata early,
# as it can at any time. Exit 0: the code keeps the work in every row, and each
# variant loses it in at least one.
set -euo pipefail

if [[ "${1:-}" != inside ]]; then
  ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd -P)"
  printf 'FROM rust:1.93-trixie\nRUN apt-get update -qq && apt-get install -yqq e2fsprogs >/dev/null\n' |
    docker build -q -t l1git-powercut - >/dev/null
  exec docker run --rm --privileged -v "$ROOT:/src:ro" -v l1git-powercut-target:/target \
    -v l1git-powercut-cargo:/usr/local/cargo/registry l1git-powercut \
    bash /src/.agents/skills/verify-discard-undo/repro/finding2_powercut.sh inside
fi

export CARGO_TARGET_DIR=/target
VARIANTS=(code without-2a without-2b without-2c without-2d without-2e)

build() {
  rm -rf /work && mkdir /work
  cp -r /src/Cargo.toml /src/Cargo.lock /src/crates /src/src-tauri /work/
  cd /work
  local write=crates/git-core/src/write
  case "$1" in
    without-2a) sed -i '/sync_copies(&files)/d' $write/discard.rs ;;
    without-2b) sed -i 's/if matches!(placement.to, /if direction == Direction::Redo \&\& matches!(placement.to, /' $write/files.rs ;;
    without-2c) sed -i '/flush::file(&temporary)?;/d; /flush::order(&temporary)?;/d' $write/store.rs ;;
    without-2d) sed -i 's/for path in paths {/for path in \&paths[..0] {/' $write/flush.rs ;;
    without-2e) sed -i 's/if matches!(discarded.after, Content::File { .. })/if false/' $write/discard.rs
      sed -i 's/if matches!(placement.to, /if direction == Direction::Undo \&\& matches!(placement.to, /' $write/files.rs ;;
  esac
  if [[ "$1" != code ]] && diff -rq /src/crates crates >/dev/null; then
    echo "$1 changed nothing: update the sed lines in $0" >&2
    exit 2
  fi
  mkdir -p crates/git-core/examples
  cp /src/.agents/skills/verify-discard-undo/repro/finding2_powercut.rs crates/git-core/examples/powercut.rs
  find crates -name '*.rs' -exec touch {} +
  cargo build -q --locked -p l1-git-core --example powercut
  cp /target/debug/examples/powercut "/usr/local/bin/$1"
}

# sync_disk metadata <mount>: an fsync of an unrelated file commits ext4's whole
# journal, without the data of other files. sync_disk all <mount>: syncfs.
sync_disk() {
  if [[ "$1" == metadata ]]; then echo x >"$2/unrelated"; sync "$2/unrelated"; else sync -f "$2"; fi
}

cut_power() {
  python3 - "$@" <<'PY'
import fcntl, os, struct, sys
EXT4_IOC_SHUTDOWN, NO_JOURNAL_FLUSH = 0x8004587D, 2
for mount in sys.argv[1:]:
    fcntl.ioctl(os.open(mount, os.O_RDONLY), EXT4_IOC_SHUTDOWN, struct.pack("I", NO_JOURNAL_FLUSH))
PY
}

run() {
  local l1=$1 disks=$2 committed=$3 disk
  for disk in store tree; do
    umount "/disk/$disk" 2>/dev/null || true
    mkdir -p "/disk/$disk" && rm -f "/$disk.img" && truncate -s 48M "/$disk.img"
    mkfs.ext4 -q "/$disk.img" && mount -o loop,commit=300 "/$disk.img" "/disk/$disk"
  done
  local undo=/disk/store/undo repo=/disk/tree/repo action
  [[ "$disks" == one ]] && undo=/disk/tree/undo
  "$l1" $undo $repo setup && sync
  for action in "${@:4}"; do
    if [[ "$action" == sync ]]; then sync; else "$l1" $undo $repo "$action"; fi
  done
  if [[ "$disks" == one ]]; then sync_disk metadata /disk/tree; else sync_disk all "/disk/$committed"; fi
  cut_power /disk/store /disk/tree
  for disk in store tree; do umount "/disk/$disk" && mount -o loop "/$disk.img" "/disk/$disk"; done
  "$l1" $undo $repo recover 2>/dev/null | cut -d' ' -f1
}

for variant in "${VARIANTS[@]}"; do build "$variant"; done
ROWS=(
  "one disk: discard|one tree discard"
  "one disk: discard, undo, stage|one tree discard sync undo stage"
  "two disks: discard|two tree discard"
  "two disks: discard, undo, redo|two tree discard undo sync redo"
  "two disks: discard, undo, stage|two store discard sync undo stage"
  "the same with only a deleted file|two store discard-deletion sync undo stage"
)
bad=0
declare -A lost
printf '%-34s' "then the power goes out"; printf '%-12s' "${VARIANTS[@]}"; echo
for row in "${ROWS[@]}"; do
  printf '%-34s' "${row%%|*}"
  for variant in "${VARIANTS[@]}"; do
    read -ra steps <<<"${row#*|}"
    result="$(run "$variant" "${steps[@]}")"
    printf '%-12s' "$result"
    [[ "$result" == kept ]] || lost[$variant]=1
  done
  echo
done
for variant in "${VARIANTS[@]}"; do
  if [[ "$variant" == code ]]; then [[ -z "${lost[$variant]:-}" ]] || bad=1; else [[ -n "${lost[$variant]:-}" ]] || bad=1; fi
done
[[ "$bad" == 0 ]] && echo "powercut: everything as expected" || echo "powercut: DIFFERENCES above"
exit "$bad"
