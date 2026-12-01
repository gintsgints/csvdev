# Agent instructions

## After every change

Run both of these before calling a change done, and fix what they report:

```sh
cargo clippy --all-targets -- -W clippy::pedantic
cargo test
```

- Clippy runs with the pedantic lints on and the code is warning-free; keep
  it that way. Fix the warning rather than silencing it; use `#[allow(...)]`
  only when the lint is wrong for that spot, and add a comment saying why.
- `cargo test` runs the unit tests and the headless UI tests (`tests/ui.rs`).
  All of them must pass.
- For changes to the window layout or interactions on macOS, also run the
  visual tour and look at the screenshots in `target/visual-tour`:

  ```sh
  cargo test --test visual
  ```
