# Contributing

## Code style

`cargo fmt` must pass, and so must the two clippy runs below. CI runs them on a
pinned toolchain (see the `lint` job), so a newer clippy may report lints CI
does not. The FreeBSD run needs `rustup target add x86_64-unknown-freebsd`
first.

```sh
cargo clippy --all --tests --all-features -- -D warnings
cargo clippy --all --tests --no-default-features -- -D warnings
cargo clippy --all --tests --no-default-features --features alloc -- -D warnings
cargo clippy --all --tests --target x86_64-unknown-freebsd -- -D warnings
```

Using `#[allow(...)]` locally to suppress a specific lint is fine.

## Tests

Run the test suite with:

```sh
cargo test --workspace
cargo test --workspace --no-default-features
cargo test --workspace --no-default-features --features alloc
```

A build without `std` must not use it by accident. CI checks that by building for a target that
has no `std`, which needs `rustup target add thumbv7em-none-eabihf`:

```sh
cargo build --target thumbv7em-none-eabihf --no-default-features
cargo build --target thumbv7em-none-eabihf --no-default-features --features alloc
```

Doctests that need a feature are wrapped in `# #[cfg(feature = "...")] {` and `# }`, so that
they are skipped rather than broken in the feature sets that lack it.

The test fixtures in `tests/fixtures/` are binary disk images created by hand
using `fdisk`. If you need a new fixture, create a disk image the same way and
commit it.

## Code of Conduct

This project follows the [Rust Code of Conduct](https://www.rust-lang.org/policies/code-of-conduct).
