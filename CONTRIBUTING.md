# Contributing to CLASP

Thank you for your interest in contributing to CLASP! This document provides guidelines and information for contributors.

## Code of Conduct

Be respectful. We're all here to build cool stuff.

## How to Contribute

### Reporting Issues

- Check existing issues first to avoid duplicates
- Include reproduction steps for bugs
- For feature requests, explain the use case

### Pull Requests

1. **Fork** the repository
2. **Create a branch** for your changes: `git checkout -b feature/my-feature`
3. **Make your changes** with clear, focused commits
4. **Test** your changes: `cargo test --workspace`
5. **Format** your code: `cargo fmt --all` from the repository root
6. **Lint** your code: `cargo clippy`
7. **Submit** a pull request

### Commit Messages

Use clear, descriptive commit messages:

```
Add MQTT bridge support for QoS 2 messages

- Implement exactly-once delivery semantics
- Add configuration option for QoS level
- Update documentation with examples
```

## Development Setup

### Prerequisites

- Rust 1.95+ (install via [rustup](https://rustup.rs)); the library crates keep 1.89
- Node.js 22+ (for the web and desktop apps)
- Platform dependencies:
  - **Linux**: `sudo apt install libasound2-dev libudev-dev pkg-config`
  - **macOS**: Xcode Command Line Tools

### Building

```bash
# Clone your fork
git clone https://github.com/YOUR_USERNAME/clasp.git
cd clasp

# Build everything
cargo build

# Run tests
cargo test --workspace

# Run the desktop app (Vite and Electron together)
cd apps/bridge
npm install
npm run dev
```

### Project Structure

```
clasp/
├── crates/           # Rust crates
│   ├── clasp-core/   # Core types and codec
│   ├── clasp-bridge/ # Protocol bridges
│   ├── clasp-cli/    # CLI tool
│   └── ...
├── apps/bridge/      # Electron desktop app
├── apps/             # More apps: chat, demos, docs site
├── deploy/relay/     # clasp-relay, the server (its own workspace)
├── bindings/         # JavaScript, Python and Arduino libraries
├── site/             # clasp.to
├── docs/             # Markdown documentation
└── clasp-e2e/        # Integration tests across crates
```

## Adding a New Protocol Bridge

1. Create a new module in `crates/clasp-bridge/src/`
2. Implement the `Bridge` trait:

```rust
#[async_trait]
impl Bridge for MyBridge {
    fn config(&self) -> &BridgeConfig;
    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>>;
    async fn stop(&mut self) -> Result<()>;
    async fn send(&self, msg: Message) -> Result<()>;
    fn is_running(&self) -> bool;
    fn namespace(&self) -> &str;
}
```

3. Add feature flag in `Cargo.toml`
4. Export from `lib.rs`
5. Add tests
6. Update documentation

## Testing

### Unit Tests

```bash
cargo test -p clasp-core
cargo test -p clasp-bridge
```

### Integration Tests

```bash
cargo test -p clasp-e2e
```

### Manual Testing

The desktop app is useful for manual testing:

```bash
cd apps/bridge
npm run dev
```

## Documentation

- Update relevant docs in `/docs` for user-facing changes
- Add rustdoc comments to public APIs
- Include examples for new features

## Style Guide

### Rust

- Follow standard Rust conventions
- Use `cargo fmt` for formatting
- Use `cargo clippy` for linting
- Prefer explicit error handling over `unwrap()`

### JavaScript/Vue

- Use ES6+ features
- Follow the style of the file you change: some packages use semicolons and some do not

## Release Process

Releases are automated via GitHub Actions when a tag is pushed:

```bash
git tag v5.1.0
git push origin v5.1.0
```

This builds the Rust binaries and the desktop app for each platform, pushes the relay image, and publishes a GitHub release with signed checksums. Packages for crates.io, npm and PyPI are published by hand; see [PUBLISHING.md](PUBLISHING.md).

## Getting Help

- Open an issue for questions (for a vulnerability, see [SECURITY.md](SECURITY.md))
- Check existing documentation in `/docs`
- Look at existing implementations for examples

## License

By contributing, you agree that your contributions will be licensed under the same terms as the project (MIT/Apache-2.0).
