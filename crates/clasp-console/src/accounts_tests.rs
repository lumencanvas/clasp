use super::*;

const GOOD: &str = "violet ferry lamp orbit";
const OTHER: &str = "copper meadow rain signal";

fn ip() -> IpAddr {
    "127.0.0.1".parse().unwrap()
}

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(tag: &str) -> Dir {
    let path =
        std::env::temp_dir().join(format!("clasp-console-acct-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    Dir(path)
}

/// Accounts with an admin `admin` who has signed in through setup.
fn ready(dir: &Dir) -> (Accounts, String) {
    let accounts = Accounts::open(&dir.0).unwrap();
    let token = accounts.bootstrap("admin", None).unwrap().unwrap();
    let signin = accounts
        .complete_setup(&token, "admin", GOOD, ip())
        .unwrap();
    (accounts, signin)
}

#[test]
fn setup_needs_the_token_and_works_once() {
    let dir = dir("setup");
    let accounts = Accounts::open(&dir.0).unwrap();
    let token = accounts
        .bootstrap("admin", None)
        .unwrap()
        .expect("a setup token");
    assert!(accounts.setup_pending());
    assert!(
        accounts.sign_in("admin", GOOD, ip()).is_err(),
        "no password yet"
    );

    assert_eq!(
        accounts.complete_setup("forged", "admin", GOOD, ip()),
        Err(AccountError::Denied)
    );
    assert!(matches!(
        accounts.complete_setup(&token, "admin", "short", ip()),
        Err(AccountError::Invalid(_))
    ));
    let signin = accounts.complete_setup(&token, "ana", GOOD, ip()).unwrap();
    assert_eq!(accounts.current(&signin).unwrap().name, "ana");
    assert!(!accounts.setup_pending());
    assert_eq!(
        accounts.complete_setup(&token, "mallory", OTHER, ip()),
        Err(AccountError::Denied),
        "the token is spent"
    );
    let names: Vec<String> = accounts.people().into_iter().map(|u| u.name).collect();
    assert_eq!(
        names,
        ["ana"],
        "the pending admin was replaced by the chosen name"
    );

    let again = Accounts::open(&dir.0).unwrap();
    assert_eq!(
        again.bootstrap("admin", None).unwrap(),
        None,
        "no setup once an admin exists"
    );
}

#[test]
fn a_password_file_makes_the_admin_without_a_link() {
    let dir = dir("file");
    let accounts = Accounts::open(&dir.0).unwrap();
    assert!(accounts.bootstrap("admin", Some("weak")).is_err());
    assert_eq!(accounts.bootstrap("admin", Some(GOOD)).unwrap(), None);
    assert!(!accounts.setup_pending());
    assert!(accounts.sign_in("admin", GOOD, ip()).is_ok());
}

#[test]
fn sign_in_failures_look_alike_and_slow_an_address_down() {
    let dir = dir("signin");
    let (accounts, _) = ready(&dir);
    assert_eq!(
        accounts.sign_in("admin", OTHER, ip()),
        Err(AccountError::Denied)
    );
    assert_eq!(
        accounts.sign_in("nobody", OTHER, ip()),
        Err(AccountError::Denied)
    );
    let guesser: IpAddr = "10.1.1.1".parse().unwrap();
    for _ in 0..crate::throttle::FAILURES_ALLOWED {
        let _ = accounts.sign_in("admin", OTHER, guesser);
    }
    assert!(matches!(
        accounts.sign_in("admin", GOOD, guesser),
        Err(AccountError::Wait(_))
    ));
    assert!(
        accounts.sign_in("admin", GOOD, ip()).is_ok(),
        "other addresses still get in"
    );
}

#[test]
fn changing_your_password_ends_your_other_sign_ins() {
    let dir = dir("change");
    let (accounts, first) = ready(&dir);
    let second = accounts.sign_in("admin", GOOD, ip()).unwrap();
    // A wrong current password is a form to fix (400), not a sign-in that
    // ended (401), so the page does not sign the person out.
    assert!(matches!(
        accounts.change_password("admin", OTHER, "brand new long phrase", &first),
        Err(AccountError::Invalid(_))
    ));
    assert!(accounts.current(&first).is_some());
    accounts
        .change_password("admin", GOOD, OTHER, &first)
        .unwrap();
    assert!(accounts.current(&first).is_some());
    assert!(accounts.current(&second).is_none());
    assert!(accounts.sign_in("admin", OTHER, ip()).is_ok());
}

#[test]
fn people_are_added_changed_and_removed_but_one_admin_stays() {
    let dir = dir("people");
    let (accounts, _) = ready(&dir);
    accounts.add("admin", "ben", Role::Operator, OTHER).unwrap();
    assert!(accounts.add("admin", "ben", Role::Viewer, OTHER).is_err());
    assert!(accounts
        .people()
        .iter()
        .any(|u| u.name == "ben" && u.must_change));
    let ben = accounts.sign_in("ben", OTHER, ip()).unwrap();

    accounts
        .change(
            "admin",
            "ben",
            PersonChange {
                role: Some(Role::Viewer),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        accounts.current(&ben).is_none(),
        "a role change ends the sign-in"
    );

    let demote_self = PersonChange {
        role: Some(Role::Viewer),
        ..Default::default()
    };
    assert!(matches!(
        accounts.change("admin", "admin", demote_self),
        Err(AccountError::Invalid(_))
    ));
    let lock_self = PersonChange {
        locked: Some(true),
        ..Default::default()
    };
    assert!(accounts.change("admin", "admin", lock_self).is_err());

    accounts
        .change(
            "admin",
            "admin",
            PersonChange {
                rename: Some("ana".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(accounts
        .people()
        .iter()
        .any(|u| u.name == "ana" && u.role == Role::Admin));
    assert!(accounts.remove("ana", "ana").is_err());
    accounts.remove("ana", "ben").unwrap();
    assert_eq!(accounts.people().len(), 1);
}

#[test]
fn an_admin_set_password_must_be_changed_and_ends_sign_ins() {
    let dir = dir("setpw");
    let (accounts, _) = ready(&dir);
    accounts.add("admin", "ben", Role::Viewer, OTHER).unwrap();
    let ben = accounts.sign_in("ben", OTHER, ip()).unwrap();
    let change = PersonChange {
        password: Some("a fresh long password".into()),
        ..Default::default()
    };
    accounts.change("admin", "ben", change).unwrap();
    assert!(accounts.current(&ben).is_none());
    let user = accounts
        .people()
        .into_iter()
        .find(|u| u.name == "ben")
        .unwrap();
    assert!(user.must_change);
}

#[test]
fn reset_password_recovers_a_lost_admin() {
    let dir = dir("reset");
    let (accounts, _) = ready(&dir);
    drop(accounts);
    reset_password(&dir.0, "admin", OTHER).unwrap();
    let accounts = Accounts::open(&dir.0).unwrap();
    assert!(accounts.sign_in("admin", OTHER, ip()).is_ok());
    assert!(reset_password(&dir.0, "admin", "short").is_err());
    assert!(accounts.audit().verify().is_ok());
}

#[test]
fn a_locked_account_is_refused_before_its_password_is_checked() {
    let dir = dir("locked");
    let (accounts, _) = ready(&dir);
    accounts
        .users
        .update(|list| {
            list[0].locked = true;
            Ok(())
        })
        .unwrap();
    let from: IpAddr = "10.2.2.2".parse().unwrap();
    for _ in 0..crate::throttle::FAILURES_ALLOWED {
        assert_eq!(
            accounts.sign_in("admin", GOOD, from),
            Err(AccountError::Locked)
        );
    }
    // Attempts at a locked account count like any other.
    assert!(matches!(
        accounts.sign_in("admin", GOOD, from),
        Err(AccountError::Wait(_))
    ));
}

#[test]
fn a_reset_is_refused_while_a_console_holds_the_directory() {
    let dir = dir("reset-held");
    let (accounts, _) = ready(&dir);
    let held = crate::files::hold(&dir.0).unwrap().expect("free");
    assert!(reset_password(&dir.0, "admin", OTHER)
        .unwrap_err()
        .contains("running"));
    drop(held);
    drop(accounts);
    reset_password(&dir.0, "admin", OTHER).unwrap();
}

#[test]
fn a_setup_token_makes_one_admin_even_when_sent_twice() {
    let dir = dir("setup-twice");
    let accounts = Accounts::open(&dir.0).unwrap();
    let token = accounts.bootstrap("admin", None).unwrap().unwrap();
    assert!(accounts.complete_setup(&token, "ana", GOOD, ip()).is_ok());
    assert_eq!(
        accounts.complete_setup(&token, "ben", OTHER, ip()),
        Err(AccountError::Denied)
    );
    assert!(accounts.users.get("ben").is_none());
}
