# The public relay

`relay.clasp.to` runs on one DigitalOcean droplet, `clasp-public-relay`
(`s-2vcpu-4gb`, nyc1, $24 a month): Caddy for TLS and the relay, in Docker.
It is open, with no sign-in, and keeps values in memory only. It takes up to
12,000 clients (`--max-sessions` in `docker-compose.yml`).

## Deploys

A push to `main` that changes the relay (`crates/`, `deploy/relay/`, this
directory or the root `Dockerfile`) runs
`.github/workflows/deploy-public-relay.yml`. It builds the image from that
commit, and the droplet checks out the same commit and runs the image by
digest. If the new relay is not healthy, the droplet goes back to the image
before it and the run fails. Run the workflow by hand to deploy `main` again.

A deploy restarts the relay: clients reconnect, and values held in memory are
gone.

The workflow uses two secrets, `PUBLIC_RELAY_SSH_KEY` and
`PUBLIC_RELAY_KNOWN_HOSTS`, and one variable, `PUBLIC_RELAY_HOST`. The key can
only run `/usr/local/bin/clasp-deploy`, which takes a commit on `main` and a
relay image digest.

## A new droplet

1. Create it with `setup.sh` as user data, and allow ports 22, 80 and 443
   (TCP), and 443 (UDP).
2. Add the deploy key to `/root/.ssh/authorized_keys`, with
   `restrict,command="/usr/local/bin/clasp-deploy"` before it.
3. Set the secrets and the variable above, then run the workflow.
4. Point `relay.clasp.to` at it. Caddy gets the certificate once the name
   resolves there. To try it first under another name, put
   `RELAY_DOMAINS=relay.clasp.to, other.clasp.to` in `.env` here.
