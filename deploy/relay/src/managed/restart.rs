//! Restarting the relay from the console: a request goes through the same
//! graceful drain as SIGTERM (clients told to go, state written), then the
//! process replaces itself with a fresh start on its original arguments,
//! where the settings held in the console are read again.

use std::ffi::OsString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use tokio::sync::Notify;

static REQUESTED: AtomicBool = AtomicBool::new(false);
static SERVING: AtomicBool = AtomicBool::new(false);

fn restart() -> &'static Notify {
    static NOTIFY: OnceLock<Notify> = OnceLock::new();
    NOTIFY.get_or_init(Notify::new)
}

fn serving_notify() -> &'static Notify {
    static NOTIFY: OnceLock<Notify> = OnceLock::new();
    NOTIFY.get_or_init(Notify::new)
}

type Hook = Box<dyn Fn() -> std::io::Result<()> + Send + Sync>;

fn hook() -> &'static OnceLock<Hook> {
    static HOOK: OnceLock<Hook> = OnceLock::new();
    &HOOK
}

/// Run `hook` just before every restart: the console keeps its sign-ins
/// with it, whichever way the restart comes (a change applied, one not
/// kept in time, one that failed while starting).
pub fn before_restart(hook_fn: impl Fn() -> std::io::Result<()> + Send + Sync + 'static) {
    let _ = hook().set(Box::new(hook_fn));
}

/// Run the hook set by [`before_restart`], if any.
pub fn prepare() {
    if let Some(carry) = hook().get() {
        if let Err(e) = carry() {
            tracing::warn!("Could not keep the console's sign-ins for the restart: {e}");
        }
    }
}

/// Whether this system can restart the relay in place.
pub fn supported() -> bool {
    cfg!(unix)
}

/// Ask for a restart: the relay drains as on SIGTERM, then starts again.
pub fn request() {
    REQUESTED.store(true, Ordering::SeqCst);
    restart().notify_one();
}

/// Whether a restart was asked for.
pub fn requested() -> bool {
    REQUESTED.load(Ordering::SeqCst)
}

/// Wait for a restart request.
pub async fn wait() {
    if requested() {
        return;
    }
    // notify_one keeps a permit when no one waits, so a request made
    // between the check and here is not lost.
    restart().notified().await;
}

/// The relay has finished starting and serves.
pub fn serving() {
    SERVING.store(true, Ordering::SeqCst);
    serving_notify().notify_waiters();
}

/// Wait until the relay serves.
pub async fn until_serving() {
    loop {
        let notified = serving_notify().notified();
        if SERVING.load(Ordering::SeqCst) {
            return;
        }
        notified.await;
    }
}

/// Replace this process with a fresh start on `args` (as given to it,
/// program first). Returns only on failure.
pub fn exec(args: &[OsString]) -> anyhow::Error {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // The running binary, if it is still there (an upgrade may have
        // replaced it, which is fine); otherwise the name it was started by.
        let program = std::env::current_exe()
            .ok()
            .filter(|p| p.exists())
            .map(OsString::from)
            .or_else(|| args.first().cloned())
            .unwrap_or_else(|| OsString::from("clasp-relay"));
        let error = std::process::Command::new(program)
            .args(args.iter().skip(1))
            .exec();
        anyhow::anyhow!("could not restart the relay: {error}")
    }
    #[cfg(not(unix))]
    {
        let _ = args;
        anyhow::anyhow!("the relay cannot restart itself on this system; start it again")
    }
}
