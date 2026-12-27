//! Accounts: the first admin, signing in, passwords and people. Kept
//! apart from HTTP so a command line can do the same things on the data
//! directory, such as resetting a forgotten password.

use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use crate::audit::Audit;
use crate::password;
use crate::setup::Setup;
use crate::throttle::Throttle;
use crate::users::{name_problem, Role, User, Users, LOCK_AFTER};
use crate::{files, signins::Signins};

/// Why an account action failed, in words for the person who tried it.
#[derive(Debug, PartialEq, Eq)]
pub enum AccountError {
    /// The request is wrong in a way the person can fix.
    Invalid(String),
    /// Wrong name or password, or a used or expired setup token. Always the
    /// same words, so a guesser learns nothing.
    Denied,
    /// Too many failed attempts from this address.
    Wait(Duration),
    /// The account is locked.
    Locked,
    /// Too many passwords are being checked at once: try again shortly.
    Busy,
    /// The person may not do this.
    Forbidden(String),
    /// Something failed on the server.
    Internal(String),
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) | Self::Forbidden(reason) | Self::Internal(reason) => {
                f.write_str(reason)
            }
            Self::Denied => f.write_str("That name and password do not match."),
            Self::Wait(wait) => write!(
                f,
                "Too many failed sign-ins from here. Try again in {} minutes.",
                wait.as_secs().div_ceil(60)
            ),
            Self::Busy => {
                f.write_str("The console is busy checking passwords. Try again in a moment.")
            }
            Self::Locked => f.write_str(
                "This account is locked after too many failed sign-ins. An admin can unlock it, \
                 or set a new password on the server with --console-reset-password.",
            ),
        }
    }
}

/// The people store with the rules around it.
pub struct Accounts {
    pub(crate) users: Users,
    pub(crate) signins: Signins,
    pub(crate) setup: Setup,
    pub(crate) audit: Audit,
    throttle: Throttle,
}

fn internal(reason: String) -> AccountError {
    AccountError::Internal(reason)
}

impl Accounts {
    /// Open the accounts in `dir`, creating it owner-only.
    pub fn open(dir: &Path) -> Result<Self, String> {
        files::private_dir(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        Ok(Self {
            users: Users::load(dir)?,
            signins: Signins::default(),
            setup: Setup::new(dir),
            audit: Audit::open(dir),
            throttle: Throttle::default(),
        })
    }

    /// Make sure someone can become admin. With `password` (read from a
    /// file for an install with no one at a browser) the admin is made
    /// now; otherwise a pending admin waits for the setup link. Returns
    /// the setup token when one was made.
    pub fn bootstrap(&self, name: &str, password: Option<&str>) -> Result<Option<String>, String> {
        if self.users.has_ready_admin() {
            return Ok(None);
        }
        if let Some(password) = password {
            if let Some(problem) = password::problem(password, name) {
                return Err(format!("the admin password file is not usable: {problem}"));
            }
            let hash = password::hash(password)?;
            self.users.update(|list| {
                list.retain(|u| u.name != name);
                list.push(new_user(name, Role::Admin, Some(hash)));
                Ok(())
            })?;
            self.audit.record(
                "console",
                "create-admin",
                name,
                Some("from a password file".into()),
                None,
            );
            return Ok(None);
        }
        self.users.update(|list| {
            if !list
                .iter()
                .any(|u| u.role == Role::Admin && u.hash.is_none())
            {
                list.push(new_user(name, Role::Admin, None));
            }
            Ok(())
        })?;
        self.setup.mint().map(Some)
    }

    /// Finish setup: the holder of the setup token names the admin and
    /// chooses the password. Returns the sign-in token.
    pub fn complete_setup(
        &self,
        token: &str,
        name: &str,
        password: &str,
        ip: IpAddr,
    ) -> Result<String, AccountError> {
        self.throttle.attempt(ip).map_err(AccountError::Wait)?;
        if !self.setup.check(token) {
            return Err(AccountError::Denied);
        }
        // The right token with a name or password to fix is not a guess.
        if let Some(problem) = name_problem(name) {
            self.throttle.refund(ip);
            return Err(AccountError::Invalid(problem.to_string()));
        }
        if let Some(problem) = password::problem(password, name) {
            self.throttle.refund(ip);
            return Err(AccountError::Invalid(problem));
        }
        // Taken in one step, so two people sending the form at once do not
        // both become admin.
        if !self.setup.take(token) {
            return Err(AccountError::Denied);
        }
        let hash = password::hash(password).map_err(internal)?;
        self.users
            .update(|list| {
                list.retain(|u| !(u.role == Role::Admin && u.hash.is_none()) && u.name != name);
                list.push(new_user(name, Role::Admin, Some(hash)));
                Ok(())
            })
            .map_err(internal)?;
        self.throttle.refund(ip);
        self.audit
            .record(name, "setup", name, None, Some(ip.to_string()));
        Ok(self.signins.start(name))
    }

    /// Check a name and password. Returns the sign-in token. Slow on
    /// purpose (Argon2id): call it off the async threads.
    pub fn sign_in(&self, name: &str, password: &str, ip: IpAddr) -> Result<String, AccountError> {
        // Counted before any work, so a burst from one address gets no more
        // guesses than a slow one.
        self.throttle.attempt(ip).map_err(AccountError::Wait)?;
        let user = self.users.get(name).filter(|u| u.hash.is_some());
        // A locked account is refused before its password is checked: no
        // hashing for it, and the attempt still counts.
        if user.as_ref().is_some_and(|u| u.locked) {
            return Err(AccountError::Locked);
        }
        let stored = user.as_ref().and_then(|u| u.hash.clone());
        let good = match password::verify(password, stored.as_deref().unwrap_or(password::decoy()))
        {
            Ok(good) => good,
            Err(password::Busy) => {
                self.throttle.refund(ip);
                return Err(AccountError::Busy);
            }
        };
        let Some(_) = user else {
            return Err(AccountError::Denied);
        };
        if !good {
            let _ = self.users.update(|list| {
                if let Some(u) = list.iter_mut().find(|u| u.name == name) {
                    u.failed += 1;
                    u.locked = u.failed >= LOCK_AFTER;
                }
                Ok(())
            });
            self.audit
                .record(name, "sign-in-failed", name, None, Some(ip.to_string()));
            return Err(AccountError::Denied);
        }
        let rehash = stored.as_deref().is_some_and(password::needs_rehash);
        let fresh = if rehash {
            password::hash(password).ok()
        } else {
            None
        };
        let _ = self.users.update(|list| {
            if let Some(u) = list.iter_mut().find(|u| u.name == name) {
                u.failed = 0;
                if let Some(hash) = fresh {
                    u.hash = Some(hash);
                }
            }
            Ok(())
        });
        self.throttle.refund(ip);
        self.audit
            .record(name, "sign-in", name, None, Some(ip.to_string()));
        Ok(self.signins.start(name))
    }

    /// The person a sign-in token belongs to, if it is live and they still
    /// exist and are not locked.
    pub fn current(&self, token: &str) -> Option<User> {
        let name = self.signins.user(token)?;
        let user = self.users.get(&name)?;
        (!user.locked && user.hash.is_some()).then_some(user)
    }

    /// Like [`current`](Self::current), without counting as activity: for
    /// checks a page makes on its own, such as an open tap.
    pub fn still_signed_in(&self, token: &str) -> Option<User> {
        let name = self.signins.holder(token)?;
        let user = self.users.get(&name)?;
        (!user.locked && user.hash.is_some()).then_some(user)
    }

    pub fn sign_out(&self, token: &str) {
        self.signins.end(token);
    }

    /// Change your own password. Every other sign-in of yours ends.
    pub fn change_password(
        &self,
        name: &str,
        current: &str,
        new: &str,
        keep: &str,
    ) -> Result<(), AccountError> {
        let user = self.users.get(name).ok_or(AccountError::Denied)?;
        // A wrong current password is a mistake on a form, not a sign-in
        // that ended: the page must not sign the person out for it.
        match password::verify(current, user.hash.as_deref().unwrap_or(password::decoy())) {
            Ok(true) => {}
            Ok(false) => {
                return Err(AccountError::Invalid(
                    "That is not your current password.".into(),
                ))
            }
            Err(password::Busy) => return Err(AccountError::Busy),
        }
        if current == new {
            return Err(AccountError::Invalid(
                "Choose a password you have not used here.".into(),
            ));
        }
        self.set_password(name, new, false)?;
        self.signins.end_user(name, Some(keep));
        self.audit.record(name, "change-password", name, None, None);
        Ok(())
    }

    fn set_password(&self, name: &str, new: &str, must_change: bool) -> Result<(), AccountError> {
        if let Some(problem) = password::problem(new, name) {
            return Err(AccountError::Invalid(problem));
        }
        let hash = password::hash(new).map_err(internal)?;
        self.users
            .update(|list| {
                let user = list
                    .iter_mut()
                    .find(|u| u.name == name)
                    .ok_or("no such person")?;
                user.hash = Some(hash);
                user.must_change = must_change;
                user.failed = 0;
                user.locked = false;
                Ok(())
            })
            .map_err(internal)
    }

    /// Add a person with a first password they must change at sign-in.
    /// A developer needs namespaces: see [`add_in`](Self::add_in).
    pub fn add(
        &self,
        actor: &str,
        name: &str,
        role: Role,
        password: &str,
    ) -> Result<(), AccountError> {
        self.add_in(actor, name, role, password, &[])
    }

    /// Add a person, a developer with the namespaces they work in.
    pub fn add_in(
        &self,
        actor: &str,
        name: &str,
        role: Role,
        password: &str,
        namespaces: &[String],
    ) -> Result<(), AccountError> {
        let namespaces = namespaces_for(role, namespaces)?;
        if let Some(problem) = name_problem(name) {
            return Err(AccountError::Invalid(problem.to_string()));
        }
        if let Some(problem) = password::problem(password, name) {
            return Err(AccountError::Invalid(problem));
        }
        let hash = password::hash(password).map_err(internal)?;
        self.users
            .update(|list| {
                if list.iter().any(|u| u.name == name) {
                    return Err(format!("{name} is already taken."));
                }
                let mut user = new_user(name, role, Some(hash));
                user.must_change = true;
                user.namespaces = namespaces.clone();
                list.push(user);
                Ok(())
            })
            .map_err(AccountError::Invalid)?;
        let detail = match namespaces.is_empty() {
            true => role.as_str().to_string(),
            false => format!("{} in {}", role.as_str(), namespaces.join(" ")),
        };
        self.audit
            .record(actor, "add-person", name, Some(detail), None);
        Ok(())
    }

    /// Change another person's role, name, password or lock. An admin may
    /// not demote, lock or remove the last admin who can sign in.
    pub fn change(
        &self,
        actor: &str,
        name: &str,
        change: PersonChange,
    ) -> Result<(), AccountError> {
        let PersonChange {
            role,
            rename,
            password,
            locked,
            namespaces,
        } = change;
        // Checked against the role the person ends with, below.
        let namespaces = namespaces
            .map(|given| crate::namespaces::parse(&given).map_err(AccountError::Invalid))
            .transpose()?;
        let mut kept_namespaces: Option<Vec<String>> = None;
        if let Some(new) = &rename {
            if let Some(problem) = name_problem(new) {
                return Err(AccountError::Invalid(problem.to_string()));
            }
        }
        if let Some(password) = &password {
            if let Some(problem) = password::problem(password, rename.as_deref().unwrap_or(name)) {
                return Err(AccountError::Invalid(problem));
            }
        }
        let mut ended = false;
        self.users
            .update(|list| {
                let index = list
                    .iter()
                    .position(|u| u.name == name)
                    .ok_or("No such person.")?;
                if let Some(role) = role {
                    ended |= list[index].role != role;
                    list[index].role = role;
                }
                if role.is_some() || namespaces.is_some() {
                    let given = namespaces
                        .clone()
                        .unwrap_or_else(|| list[index].namespaces.clone());
                    let now =
                        namespaces_for(list[index].role, &given).map_err(|e| e.to_string())?;
                    if now != list[index].namespaces {
                        ended = true;
                        kept_namespaces = Some(now.clone());
                        list[index].namespaces = now;
                    }
                }
                if let Some(locked) = locked {
                    ended |= locked;
                    list[index].locked = locked;
                    if !locked {
                        list[index].failed = 0;
                    }
                }
                if let Some(new) = &rename {
                    if list.iter().any(|u| &u.name == new) {
                        return Err(format!("{new} is already taken."));
                    }
                    list[index].name = new.clone();
                }
                if !list
                    .iter()
                    .any(|u| u.role == Role::Admin && u.hash.is_some() && !u.locked)
                {
                    return Err("Keep at least one admin who can sign in.".to_string());
                }
                Ok(())
            })
            .map_err(AccountError::Invalid)?;
        if ended {
            self.signins.end_user(name, None);
        }
        if let Some(new) = &rename {
            self.signins.rename(name, new);
            self.audit
                .record(actor, "rename-person", name, Some(new.clone()), None);
        }
        let now_named = rename.as_deref().unwrap_or(name);
        if let Some(password) = &password {
            self.set_password(now_named, password, actor != name)?;
            self.signins.end_user(now_named, None);
            self.audit
                .record(actor, "set-password", now_named, None, None);
        }
        if let Some(role) = role {
            self.audit
                .record(actor, "set-role", name, Some(role.as_str().into()), None);
        }
        if let Some(now) = kept_namespaces {
            let detail = match now.is_empty() {
                true => "none".to_string(),
                false => now.join(" "),
            };
            self.audit
                .record(actor, "set-namespaces", now_named, Some(detail), None);
        }
        if let Some(locked) = locked {
            self.audit.record(
                actor,
                if locked { "lock" } else { "unlock" },
                name,
                None,
                None,
            );
        }
        Ok(())
    }

    /// Remove a person. Their sign-ins end.
    pub fn remove(&self, actor: &str, name: &str) -> Result<(), AccountError> {
        if actor == name {
            return Err(AccountError::Forbidden(
                "Ask another admin to remove you.".into(),
            ));
        }
        self.users
            .update(|list| {
                let before = list.len();
                list.retain(|u| u.name != name);
                if list.len() == before {
                    return Err("No such person.".to_string());
                }
                if !list
                    .iter()
                    .any(|u| u.role == Role::Admin && u.hash.is_some() && !u.locked)
                {
                    return Err("Keep at least one admin who can sign in.".to_string());
                }
                Ok(())
            })
            .map_err(AccountError::Invalid)?;
        self.signins.end_user(name, None);
        self.audit.record(actor, "remove-person", name, None, None);
        Ok(())
    }

    /// Whether setup is waiting for its link to be used.
    pub fn setup_pending(&self) -> bool {
        !self.users.has_ready_admin() && self.setup.pending()
    }

    pub fn people(&self) -> Vec<User> {
        self.users.all()
    }

    pub fn audit(&self) -> &Audit {
        &self.audit
    }
}

/// What to change about a person. Fields left None stay as they are.
#[derive(Default, Debug)]
pub struct PersonChange {
    pub role: Option<Role>,
    pub rename: Option<String>,
    pub password: Option<String>,
    pub locked: Option<bool>,
    /// A developer's namespaces. A person made a developer keeps the ones
    /// they had unless these are given; anyone else has none.
    pub namespaces: Option<Vec<String>>,
}

fn new_user(name: &str, role: Role, hash: Option<String>) -> User {
    User {
        name: name.to_string(),
        role,
        hash,
        must_change: false,
        created_at: files::now(),
        failed: 0,
        locked: false,
        namespaces: Vec::new(),
    }
}

/// The namespaces kept for a person of `role`: a developer's, checked and
/// at least one; nobody else has any.
fn namespaces_for(role: Role, given: &[String]) -> Result<Vec<String>, AccountError> {
    if role != Role::Developer {
        return Ok(Vec::new());
    }
    let namespaces = crate::namespaces::parse(given).map_err(AccountError::Invalid)?;
    if namespaces.is_empty() {
        return Err(AccountError::Invalid(
            "A developer works in at least one namespace, such as /myapp.".into(),
        ));
    }
    Ok(namespaces)
}

/// Set `name`'s password from the server's command line, creating the
/// person as admin if they do not exist, unlocking them, and ending any
/// pending setup. For a forgotten password: whoever can run this already
/// controls the data directory.
pub fn reset_password(dir: &Path, name: &str, new: &str) -> Result<(), String> {
    // A running console keeps the people in memory and would write its own
    // list over this change at its next sign-in.
    files::private_dir(dir).map_err(|e| format!("could not open {}: {e}", dir.display()))?;
    let Some(_held) = files::hold(dir)? else {
        return Err(
            "The console is running on this data directory. Stop the relay or router first, \
                    or have another admin set the password on the People page."
                .to_string(),
        );
    };
    let accounts = Accounts::open(dir)?;
    if let Some(problem) = name_problem(name) {
        return Err(problem.to_string());
    }
    if let Some(problem) = password::problem(new, name) {
        return Err(problem);
    }
    let hash = password::hash(new)?;
    accounts.users.update(|list| {
        match list.iter_mut().find(|u| u.name == name) {
            Some(user) => {
                user.hash = Some(hash);
                user.locked = false;
                user.failed = 0;
                user.must_change = false;
            }
            None => list.push(new_user(name, Role::Admin, Some(hash))),
        }
        list.retain(|u| u.hash.is_some());
        Ok(())
    })?;
    accounts.setup.finish();
    accounts
        .audit
        .record("command line", "reset-password", name, None, None);
    Ok(())
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
