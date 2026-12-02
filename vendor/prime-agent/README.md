# Copied from Prime Agent

These files come from [Prime Agent](https://github.com/PrimeIntellect-ai/prime-agent), from Prime Intellect, under the [MIT license](LICENSE).

- Commit: `e955fba0803be8450ade01644e3d8082052ae763`, of 2026-12-01
- `crates/pa-factory`: reads, checks and compiles the folder of a flow. The flow runner in [`src/`](../../src) uses it.
- `prime-agent-runtime/src/rlm/machines`: only the tests of `pa-factory` read it.

They are here because `pa-factory` is not on crates.io, and as a Git dependency it makes Cargo download the whole repository.

## Our changes

None so far. We can change `pa-factory`: each change goes in its own commit, with a test, and in this list, so that it is not lost in the next update.

## Updating

1. Copy the same paths and `LICENSE` from the new commit over these, and write the new commit above.
2. Apply again what is in the list of our changes, or take out of it what Prime Agent already has.
3. Check the versions and the dependencies that the crate takes from its workspace: here they are in the [`Cargo.toml`](../../Cargo.toml) of the root.
4. Run `cargo test --workspace`.
