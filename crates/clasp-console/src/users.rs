//! The people who may use the console, kept in `users.json` in the data
//! directory.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::files;

/// What a person may do in the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Sees every page and number, and taps signals. Changes nothing.
    Viewer,
    /// Works only inside the namespaces the person is given: sees, taps
    /// and sets values there, and makes client keys and rules there.
    Developer,
    /// Also sets values and disconnects clients.
    Operator,
    /// Also manages people and reads the audit log.
    Admin,
}

impl Role {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "viewer" => Some(Self::Viewer),
            "developer" => Some(Self::Developer),
            "operator" => Some(Self::Operator),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Developer => "developer",
            Self::Operator => "operator",
            Self::Admin => "admin",
        }
    }
}

/// Failed sign-ins in a row after which an account is locked until an
/// admin or the CLI unlocks it.
pub const LOCK_AFTER: u32 = 100;

/// One person.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct User {
    pub name: String,
    pub role: Role,
    /// The Argon2id hash. None while the account waits for setup.
    pub hash: Option<String>,
    /// Asked to choose a new password at the next sign-in.
    #[serde(default)]
    pub must_change: bool,
    /// Seconds since the Unix epoch.
    pub created_at: u64,
    /// Failed sign-ins since the last good one.
    #[serde(default)]
    pub failed: u32,
    #[serde(default)]
    pub locked: bool,
    /// For a developer, the namespaces they work in (`/myapp`). Empty for
    /// everyone else.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub namespaces: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct UsersFile {
    version: u32,
    users: Vec<User>,
}

/// Every person, loaded once and saved on each change.
pub struct Users {
    path: PathBuf,
    users: Mutex<Vec<User>>,
}

/// Names must be short and plain, so they read well in logs.
pub fn name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() || name.len() > 64 {
        return Some("Use a name of 1 to 64 characters.");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'))
    {
        return Some("Use letters, digits and . _ - @ only.");
    }
    None
}

impl Users {
    /// Load `users.json` from `dir`, or start empty.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join("users.json");
        let users = match std::fs::read(&path) {
            Ok(bytes) => {
                let file: UsersFile = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("{} is not readable: {e}", path.display()))?;
                file.users
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("could not read {}: {e}", path.display())),
        };
        Ok(Self {
            path,
            users: Mutex::new(users),
        })
    }

    fn save(&self, users: &[User]) -> Result<(), String> {
        let file = UsersFile {
            version: 1,
            users: users.to_vec(),
        };
        let json = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
        files::write_private(&self.path, &json)
            .map_err(|e| format!("could not save {}: {e}", self.path.display()))
    }

    /// Change the list and save it. Nothing changes if `change` fails or
    /// the save does.
    pub fn update<T>(
        &self,
        change: impl FnOnce(&mut Vec<User>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut users = self.users.lock().unwrap();
        let mut copy = users.clone();
        let out = change(&mut copy)?;
        self.save(&copy)?;
        *users = copy;
        Ok(out)
    }

    pub fn get(&self, name: &str) -> Option<User> {
        self.users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.name == name)
            .cloned()
    }

    pub fn all(&self) -> Vec<User> {
        self.users.lock().unwrap().clone()
    }

    /// Whether an admin who can sign in exists.
    pub fn has_ready_admin(&self) -> bool {
        self.users
            .lock()
            .unwrap()
            .iter()
            .any(|u| u.role == Role::Admin && u.hash.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("clasp-console-users-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::files::private_dir(&dir).unwrap();
        dir
    }

    fn user(name: &str, role: Role, hash: Option<&str>) -> User {
        User {
            name: name.into(),
            role,
            hash: hash.map(Into::into),
            must_change: false,
            created_at: 1,
            failed: 0,
            locked: false,
            namespaces: Vec::new(),
        }
    }

    #[test]
    fn changes_are_saved_and_reloaded() {
        let dir = temp_dir("save");
        let users = Users::load(&dir).unwrap();
        assert!(!users.has_ready_admin());
        users
            .update(|list| {
                list.push(user("admin", Role::Admin, None));
                Ok(())
            })
            .unwrap();
        assert!(!users.has_ready_admin(), "a pending admin cannot sign in");
        users
            .update(|list| {
                list[0].hash = Some("$argon2id$x".into());
                Ok(())
            })
            .unwrap();
        let again = Users::load(&dir).unwrap();
        assert!(again.has_ready_admin());
        assert_eq!(again.get("admin").unwrap().role, Role::Admin);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_change_leaves_everything_as_it_was() {
        let dir = temp_dir("fail");
        let users = Users::load(&dir).unwrap();
        let result: Result<(), String> = users.update(|list| {
            list.push(user("x", Role::Viewer, None));
            Err("no".into())
        });
        assert!(result.is_err());
        assert!(users.all().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_are_plain() {
        assert!(name_problem("ana.k_2@stage").is_none());
        assert!(name_problem("").is_some());
        assert!(name_problem("has space").is_some());
        assert!(name_problem("<script>").is_some());
    }

    #[test]
    fn roles_order_by_power() {
        assert!(Role::Viewer < Role::Operator && Role::Operator < Role::Admin);
        assert_eq!(Role::parse("operator"), Some(Role::Operator));
        assert_eq!(Role::parse("root"), None);
    }
}
