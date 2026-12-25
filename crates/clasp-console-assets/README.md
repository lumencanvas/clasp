# clasp-console-assets

The built web UI of the CLASP Console, compiled into the binary that serves
it. The source is `apps/console` in the CLASP repository; `npm run build`
there writes into `dist/` here, and that output is committed so this crate
builds without Node or network access.

Used by `clasp-console`. Most projects depend on that crate instead.
