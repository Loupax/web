#!/bin/bash
# Merge ONE PR safely. usage: coordinator/merge_pr.sh <pr-number>
# Rebase onto origin/main in a temp worktree, wait for CI (not for docs-only PRs), squash-merge.
# Exit 0 = merged; 1 = CI not green; 2 = rebase conflict or conflict markers; 3 = other.
set -u
N=${1:?usage: merge_pr.sh <pr-number>}
cd "$(dirname "$0")/.." || exit 3
W=$PWD/.coordinator/tmp/mq-$N
mkdir -p "$PWD/.coordinator/tmp"
git fetch -q origin || exit 3
BR=$(gh pr view "$N" --json headRefName -q .headRefName) || exit 3
git fetch -q origin "$BR" || exit 3
git worktree prune
git worktree add -q --detach "$W" "origin/$BR" || exit 3
trap 'git worktree remove --force "$W" 2>/dev/null' EXIT
if ! git -C "$W" rebase -q origin/main; then
  echo "PR #$N: rebase CONFLICT"; git -C "$W" rebase --abort; exit 2
fi
if git -C "$W" diff origin/main HEAD | grep -qE '^\+(<<<<<<< |=======$|>>>>>>> )'; then
  echo "PR #$N: conflict markers in the diff"; exit 2
fi
SHA=$(git -C "$W" rev-parse HEAD)
FILES=$(git -C "$W" diff --name-only origin/main HEAD)
if [ "$SHA" != "$(git rev-parse "origin/$BR")" ]; then
  git -C "$W" push -q --force-with-lease="$BR:origin/$BR" origin "HEAD:$BR" || exit 3
fi
if echo "$FILES" | grep -qvE '\.md$|(^|/)TODO[^/]*\.txt$'; then
  # the run for the pushed sha may take a while to appear
  RUN=
  for _ in $(seq 1 240); do
    RUN=$(gh run list --commit "$SHA" --event pull_request --limit 1 --json databaseId -q '.[0].databaseId')
    [ -n "$RUN" ] && break
    sleep 10
  done
  [ -n "$RUN" ] && timeout 2700 gh run watch "$RUN" --exit-status >/dev/null 2>&1 || { echo "PR #$N: CI NOT green"; exit 1; }
else
  echo "PR #$N: docs-only, not waiting for CI"
fi
for _ in 1 2 3 4 5 6; do
  gh pr merge "$N" --squash --delete-branch --match-head-commit "$SHA" >/dev/null 2>&1
  S=$(gh pr view "$N" --json state,mergeCommit -q '"\(.state) \(.mergeCommit.oid[0:7])"')
  case $S in MERGED*) echo "PR #$N: $S"; exit 0 ;; esac
  sleep 10
done
echo "PR #$N: $S"; exit 3
