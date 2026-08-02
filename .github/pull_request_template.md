## What this changes

## Why

<!-- If this fixes a bug, what was the wrong assumption? A comment recording it
     is often worth more than the fix. -->

## Checks

- [ ] `cargo fmt --all` and `cargo clippy --workspace --all-targets` are clean
- [ ] `cargo test --workspace` passes
- [ ] `npx svelte-check` is clean
- [ ] Ran the live transfer tests against a throwaway directory, if this touches
      `sift-transfer`
