# clasp-console

A web console for a running CLASP router: who is connected and what they
may touch, the values the router holds, a live tap of the signals crossing
it, the program's settings, and the people allowed in, with an audit log.

Off unless turned on. The router tool and the relay start it with
`--console`; an application embedding `clasp-router` builds one from
`Router::admin()`:

```rust,no_run
# async fn run(router: clasp_router::Router) -> Result<(), String> {
let config = clasp_console::ConsoleConfig::new("/var/lib/clasp/console");
let console = clasp_console::Console::new(config, router.admin(), Default::default())?;
if let Some(link) = console.setup_link() {
    println!("Finish setting up the console at {link}");
}
console.serve().await.map_err(|e| e.to_string())
# }
```

## First admin

There is no default password. At first start the console prints a one-time
setup link (also written to `setup-token` in its data folder, owner-only).
Whoever opens it within 30 minutes chooses the admin's name (`admin` unless
changed) and password. For installs with no one at a browser, pass a
password file instead (`--console-admin-password-file`). A forgotten
password is reset on the server with `--console-reset-password <name>`.

## Security

- Listens on `127.0.0.1:7340` unless told otherwise; a public address over
  plain HTTP needs `--console-insecure`. Reach it through an SSH tunnel or
  a TLS proxy.
- Passwords: at least 15 characters, stored as Argon2id. Failed sign-ins
  slow down the address they come from and lock an account after 100 in a
  row.
- Sign-ins live in an HttpOnly, SameSite=Strict cookie, end after 30 idle
  minutes or 12 hours, and end at once when a password or role changes.
- Changes need the console's own origin and header; requests for other
  host names are refused (DNS rebinding); pages carry a strict CSP.
- Roles: viewer (sees everything, changes nothing), operator (also sets
  values and disconnects clients), admin (also manages people and reads
  the audit log). Every change goes to a hash-chained audit log.

## The UI

Built from `apps/console` (Vue 3) into `clasp-console-assets`, which embeds
it, so this crate builds without Node.
