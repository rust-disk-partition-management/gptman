# Contributing

## Code style

`cargo fmt` must pass, and so must the two clippy runs below. CI runs them on a
pinned toolchain (see the `lint` job), so a newer clippy may report lints CI
does not. The FreeBSD run needs `rustup target add x86_64-unknown-freebsd`
first.

```sh
cargo clippy --all --tests --all-features -- -D warnings
cargo clippy --all --tests --target x86_64-unknown-freebsd -- -D warnings
```

Using `#[allow(...)]` locally to suppress a specific lint is fine.

## Tests

Run the test suite with:

```sh
cargo test --workspace
cargo test --workspace --no-default-features
```

The test fixtures in `tests/fixtures/` are binary disk images created by hand
using `fdisk`. If you need a new fixture, create a disk image the same way and
commit it.

## Code of Conduct

This project follows the [Rust Code of Conduct](https://www.rust-lang.org/policies/code-of-conduct).
