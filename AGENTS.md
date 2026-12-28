# Widetok

## Releases

The owner must explicitly request each release. A request to build, verify, install, commit, push, or update a computer only authorizes those actions. Never create or push a release tag, change a version, run the release workflow, or publish a GitHub release unless the owner specifically requests a release. This applies on every computer.

Push regular changes to the requested branch. CI checks Windows and macOS on pushes and pull requests. For local use, build from that commit with `cargo build --locked --release -p wt-app -p wt-cli`.

## Development

Use the workspace's stable Rust toolchain. Run `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, and `cargo test --locked --workspace` before pushing. Keep the Rune dependencies on the same pinned revision.

Use an isolated `WIDETOK_DATA_DIR` and synthetic logs for tests. Never commit local databases, agent logs, pairing codes, bot tokens, or generated builds. Keep sync compatible with existing vaults and test interrupted uploads and repeated imports.
