//! What each role may do in the console, in one table. Handlers check an
//! action here, and the page is told the actions of the person signed in so
//! it can offer only those. Hiding a button is a courtesy; this table is the
//! rule.

use crate::users::Role;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// See every page and number.
    View,
    /// Watch signals as they cross the router.
    Tap,
    /// Set or delete a value as the console.
    Write,
    /// Close a client's connection. It may come straight back.
    Disconnect,
    /// End a token, so its sessions close and it cannot come back.
    Revoke,
    /// Make a token for a client or a device.
    Mint,
    /// Turn rules on and off, add, change and remove them.
    EditRules,
    /// Download the address space or the client list.
    Export,
    /// See what people changed through the console, without where they
    /// signed in from.
    SeeChanges,
    /// Add and change people, read the audit log.
    ManagePeople,
    /// Change the host's settings and restart it; add, change and remove
    /// the bridges it runs.
    Configure,
    /// Stop a bridge the host runs and start it again.
    RestartBridges,
    /// Change what the host logs until it restarts.
    SetLogLevel,
}

impl Action {
    pub const ALL: [Action; 13] = [
        Action::View,
        Action::Tap,
        Action::Write,
        Action::Disconnect,
        Action::Revoke,
        Action::Mint,
        Action::EditRules,
        Action::Export,
        Action::SeeChanges,
        Action::ManagePeople,
        Action::Configure,
        Action::RestartBridges,
        Action::SetLogLevel,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Action::View => "view",
            Action::Tap => "tap",
            Action::Write => "write",
            Action::Disconnect => "disconnect",
            Action::Revoke => "revoke",
            Action::Mint => "mint",
            Action::EditRules => "edit_rules",
            Action::Export => "export",
            Action::SeeChanges => "see_changes",
            Action::ManagePeople => "manage_people",
            Action::Configure => "configure",
            Action::RestartBridges => "restart_bridges",
            Action::SetLogLevel => "set_log_level",
        }
    }

    /// The least role that may take this action.
    pub fn least_role(self) -> Role {
        match self {
            Action::View | Action::Tap => Role::Viewer,
            // A developer only inside their namespaces: each handler checks
            // the addresses, patterns and scopes too.
            Action::Write | Action::Revoke | Action::Mint | Action::EditRules => Role::Developer,
            Action::Disconnect
            | Action::Export
            | Action::SeeChanges
            | Action::RestartBridges
            | Action::SetLogLevel => Role::Operator,
            Action::ManagePeople | Action::Configure => Role::Admin,
        }
    }
}

/// Every action `role` may take, as the page names them.
pub fn allowed(role: Role) -> Vec<&'static str> {
    Action::ALL
        .into_iter()
        .filter(|a| role >= a.least_role())
        .map(Action::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewer_watches_and_changes_nothing() {
        assert_eq!(allowed(Role::Viewer), ["view", "tap"]);
    }

    #[test]
    fn a_developer_changes_values_keys_and_rules_but_runs_nothing() {
        let developer = allowed(Role::Developer);
        for may in ["view", "tap", "write", "mint", "revoke", "edit_rules"] {
            assert!(developer.contains(&may), "{may}");
        }
        for may_not in [
            "disconnect",
            "export",
            "see_changes",
            "restart_bridges",
            "set_log_level",
            "configure",
        ] {
            assert!(!developer.contains(&may_not), "{may_not}");
        }
    }

    #[test]
    fn only_an_admin_manages_people() {
        assert!(!allowed(Role::Operator).contains(&"manage_people"));
        assert!(allowed(Role::Admin).contains(&"manage_people"));
    }

    #[test]
    fn only_an_admin_changes_settings() {
        assert!(!allowed(Role::Operator).contains(&"configure"));
        assert!(allowed(Role::Admin).contains(&"configure"));
    }

    #[test]
    fn each_higher_role_keeps_what_the_lower_one_had() {
        let viewer = allowed(Role::Viewer);
        let developer = allowed(Role::Developer);
        let operator = allowed(Role::Operator);
        let admin = allowed(Role::Admin);
        assert!(viewer.iter().all(|a| developer.contains(a)));
        assert!(developer.iter().all(|a| operator.contains(a)));
        assert!(viewer.iter().all(|a| operator.contains(a)));
        assert!(operator.iter().all(|a| admin.contains(a)));
    }
}
