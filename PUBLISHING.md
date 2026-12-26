# Publishing CLASP to Package Managers

## Pre-Publishing Checklist

- [ ] `cargo test --workspace` passes
- [ ] `cargo test --features full` passes in `deploy/relay/`
- [ ] `cargo clippy --workspace` clean (or acceptable warnings)
- [ ] `cargo fmt --all -- --check` passes
- [ ] Version bumped in root `Cargo.toml` (workspace version)
- [ ] Version bumped in `deploy/relay/Cargo.toml` + dep pins match workspace
- [ ] Versions bumped in `bindings/js/packages/*/package.json` (and `npm install --package-lock-only` in `bindings/js`), with the SDK's ranges on core and crypto
- [ ] Version bumped in `bindings/python/pyproject.toml` and `python/clasp/__init__.py` (a test checks they match)
- [ ] `cargo publish --workspace --dry-run` passes
- [ ] `CHANGELOG.md` updated

---

## Cargo (crates.io)

### Setup (One-time)

```bash
cargo login <your-api-token>
```

Get token from https://crates.io/settings/tokens

### Publish Order

With cargo 1.90 or newer, one command publishes every crate in dependency
order and verifies each against the ones published before it:

```bash
cargo publish --workspace --dry-run   # packages and verifies all 28 crates
cargo publish --workspace
```

`clasp-e2e`, `clasp-examples` (examples/rust), `clasp-router-server`
(tools/clasp-router), `clasp-service`, `clasp-bench` and `clasp-test` have
`publish = false` and are skipped. CLASP crates appear in each other's
`[dev-dependencies]` by path only, so cargo leaves them out of the published
crates; with `workspace = true` there, clasp-core and clasp-router would need
each other first and the publish stops.

By hand, publish by layer (optional dependencies included), waiting for
crates.io to index each layer:

```bash
# Layer 0
cargo publish -p clasp-core
cargo publish -p clasp-embedded
cargo publish -p clasp-identity
cargo publish -p clasp-lens
cargo publish -p clasp-presence
cargo publish -p clasp-console-assets

# Layer 1
cargo publish -p clasp-bridge
cargo publish -p clasp-bus
cargo publish -p clasp-caps
cargo publish -p clasp-journal
cargo publish -p clasp-registry
cargo publish -p clasp-rules
cargo publish -p clasp-transport
cargo publish -p clasp-wasm

# Layer 2
cargo publish -p clasp-client
cargo publish -p clasp-discovery
cargo publish -p clasp-federation
cargo publish -p clasp-journal-defra

# Layer 3
cargo publish -p clasp-config-defra
cargo publish -p clasp-crypto
cargo publish -p clasp-defra-bridge
cargo publish -p clasp-defra-transport
cargo publish -p clasp-registry-defra
cargo publish -p clasp-state-defra

# Layer 4
cargo publish -p clasp-cli
cargo publish -p clasp-router

# Layer 5
cargo publish -p clasp-test-utils
cargo publish -p clasp-console
```

### Dry Run

```bash
cargo publish -p clasp-core --dry-run
```

---

## npm (@clasp-to)

### Setup (One-time)

```bash
npm login
# Must be a member of the @clasp-to org on npmjs.com
```

### Publish

```bash
# Core protocol
cd bindings/js/packages/clasp-core
npm run build
npm publish --access public

# Encryption
cd ../clasp-crypto
npm run build
npm publish --access public

# High-level SDK (includes registry, journal, identity clients)
cd ../clasp-sdk
npm run build
npm publish --access public

# Relay wrapper
cd ../clasp-relay
npm run build
npm publish --access public
```

Then refresh the chat app's lockfile, which cannot name the new packages
before they are on npm (its Docker build runs `npm ci`):

```bash
cd apps/chat
npm install
git add package-lock.json
```

---

## PyPI (clasp-to)

```bash
cd bindings/python
pip install build twine
python -m build
twine upload dist/*
```

---

## Docker Image (ghcr.io)

A pushed `v*` tag builds and pushes the image in the release workflow (both tags below, signed with cosign). By hand, from the repository root (the root `Dockerfile` builds the relay from this checkout with `--locked --features full`):

```bash
docker build --target relay -t ghcr.io/lumencanvas/clasp-relay:5.1.0 .
docker tag ghcr.io/lumencanvas/clasp-relay:5.1.0 ghcr.io/lumencanvas/clasp-relay:latest
docker push ghcr.io/lumencanvas/clasp-relay:5.1.0
docker push ghcr.io/lumencanvas/clasp-relay:latest
```

`deploy/relay/Dockerfile` builds against the crates on crates.io instead, so it works only once they are published.

---

## Relay Binary (clasp-relay)

The relay is a standalone binary at `deploy/relay/`, not part of the cargo workspace. Publish separately:

```bash
cd deploy/relay
cargo publish
```

Note: The relay's `[patch.crates-io]` section must be removed before publishing. The `Cargo.toml` dep pins (e.g., `clasp-core = "5.1"`) must match published versions.

Publish the crates before merging to `main`: the App Platform deploy of `deploy/relay` builds from crates.io, so a merge that needs crates not yet published fails its build.

---

## DigitalOcean Marketplace Image

```bash
cd deploy/marketplace/digitalocean
export DIGITALOCEAN_TOKEN="your-token"
packer init .
packer build template.pkr.hcl
```

See `deploy/marketplace/digitalocean/README.md` for the full submission process.

---

## GitHub Release

```bash
git tag v5.1.0
git push --tags
```

The release workflow (`.github/workflows/release.yml`) builds the Rust binaries and the desktop app (macOS, Windows, Linux), attaches them to the release with signed checksums, and pushes the relay image.

---

## Package Names

| Manager | Package | Install |
|---------|---------|---------|
| Cargo | `clasp-cli` | `cargo install clasp-cli` |
| Cargo | `clasp-core` | `cargo add clasp-core` |
| Cargo | `clasp-router` | `cargo add clasp-router` |
| Cargo | `clasp-lens` | `cargo add clasp-lens` |
| Cargo | `clasp-relay` | `cargo install clasp-relay` |
| npm | `@clasp-to/core` | `npm install @clasp-to/core` |
| npm | `@clasp-to/sdk` | `npm install @clasp-to/sdk` |
| npm | `@clasp-to/crypto` | `npm install @clasp-to/crypto` |
| PyPI | `clasp-to` | `pip install clasp-to` |
| Docker | `ghcr.io/lumencanvas/clasp-relay` | `docker pull ghcr.io/lumencanvas/clasp-relay` |
| DO Marketplace | CLASP Relay | 1-Click Droplet |
