# Rules for every agent

On the user's machine (`$HOME/.cache/web-spike/cef` or `$HOME/.cache/web-cef-build/dist` exists) all
rules apply. In a cloud session skip what is not available (live windows, CEF runs) and say in the PR
which local checks were skipped.

1. Start every tool-call description with `[<ITEM>] `.
2. Work in your own git worktree: `git fetch origin && git checkout -b web/<item-lowercase>-<slug> origin/main`.
   No `git stash`.
3. Read README.md, DECISIONS.md and TODO.txt first. The item's "Done when" line is the acceptance test:
   show it met with evidence. Never edit TODO.txt or TODO-DONE.txt (the coordinator owns them), and
   never add to PROMPTS.md.
4. Builds run as `nice -n 19 ionice -c3 cargo ...` with `CARGO_BUILD_JOBS=4`; test binaries run at
   normal priority. Run every test and web/CEF process under
   `systemd-run --user --scope -q -p MemoryMax=6G -p MemorySwapMax=0`. Never `ulimit -v`. A process
   killed by the cap is a bug to report, not a reason to raise it.
5. Never pkill/killall or kill by pattern. Kill only PIDs (or scopes) you started and recorded.
6. Never install (the coordinator installs from main).
7. Add or update tests; a regression test must be shown to fail on the old code. Before the PR, in
   shell/: `cargo fmt --check`, `cargo test --release --locked`,
   `cargo clippy --release --locked --all-targets -- -D warnings`. For host-cef/ changes also build and
   test it (CI does not).
8. /tmp and the scratchpad are RAM: build output and logs go under your worktree (`.qwork/`, `target/`).
9. Live windows only in the headless nested compositor, `tools/nest.sh` (at most one; stop it with
   `tools/nest.sh --stop`). Never the user's display. Give every web process its own state and config
   directory under your worktree; never read or write the user's.
10. Never log in to accounts, type credentials or use the user's browser profiles or cookies. Test with
    your own local pages and proxy.
11. Stage files by name, never `git add -A`/`.` or `commit -a`; check `git diff --cached --stat`. Never
    commit logs, screenshots, binaries or anything under `.qwork/` or `target/`. The repo is public.
12. Commit and push at least every 30 minutes and after each milestone.
13. Squash only onto your own base: `git reset --soft $(git merge-base HEAD origin/main)`, never onto a
    newer main. `git diff --stat origin/main...HEAD` must list only your item's files. No conflict
    markers.
14. Open a PR (`gh pr create`) and wait for CI with one bounded foreground
    `timeout 900 gh pr checks <n> --watch`. At most 2 CI fix attempts. A failure that looks unrelated
    is reported, not re-run until green. A conflicting PR gets no CI: rebase it.
15. Never merge. When green, delete your build dirs and reply with first line
    `READY #<pr> <ITEM> — <summary>`, then what changed, tests, and anything left out.
16. If blocked, open a draft PR labelled `needs-input` with what you tried and the exact question, and
    reply `DRAFT #<pr> <ITEM> — <question>`.
17. A denied command stays denied: don't rephrase it to get past the check; report it.
18. Commit messages: `web: <ITEM> <summary>`, ending with your own
    `Co-Authored-By: Claude <model> <noreply@anthropic.com>` line. PR bodies end with
    `🤖 Generated with [Claude Code](https://claude.com/claude-code)`.
19. For "why is this slow / why does this happen": measure with temporary timing or logging, don't guess (remove it
    afterwards). Keep the tests you write to verify a change.
