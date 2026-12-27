//! Authorization primitives for the lanting platform.
//!
//! The crate is deliberately small and pure: a [`Role`] (the value stored in
//! `memberships.role`), the [`Action`]s the M0 gateway exposes, and the
//! [`can`] decision function. Keeping the decision in one place means every
//! handler checks permissions the same way and the matrix can be tested
//! exhaustively.
//!
//! The permission ladder is:
//!
//! * `viewer` — read only: projects, sessions, the usage summary and the
//!   knowledge base;
//! * `member` — may additionally write projects, sessions and knowledge and
//!   create runs;
//! * `admin` / `owner` — everything, including cancelling runs and managing
//!   the BYOK credentials (which hold secret material and are admin only).
//!
//! Tenant and space isolation is enforced by PostgreSQL row level security
//! (see `crates/store`), not here: this crate only answers "may this role
//! perform this action inside the tenant and space it already belongs to".

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A membership role, mirroring the `memberships.role` check constraint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Owns the tenant.
    Owner,
    /// Administers the tenant.
    Admin,
    /// Regular participant.
    Member,
    /// Read only participant.
    Viewer,
}

impl Role {
    /// Every role, most privileged first.
    pub const ALL: [Role; 4] = [Role::Owner, Role::Admin, Role::Member, Role::Viewer];

    /// The value stored in `memberships.role`.
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Member => "member",
            Self::Viewer => "viewer",
        }
    }

    /// Parses a `memberships.role` value, returning `None` for anything the
    /// schema would reject.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "owner" => Some(Self::Owner),
            "admin" => Some(Self::Admin),
            "member" => Some(Self::Member),
            "viewer" => Some(Self::Viewer),
            _ => None,
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_db())
    }
}

/// Returned when a string is not a valid [`Role`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownRole(pub String);

impl fmt::Display for UnknownRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown role {:?}", self.0)
    }
}

impl std::error::Error for UnknownRole {}

impl FromStr for Role {
    type Err = UnknownRole;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_db(s).ok_or_else(|| UnknownRole(s.to_owned()))
    }
}

/// An action a principal may attempt through the gateway.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// List or read projects.
    ReadProject,
    /// Create, update or delete a project.
    WriteProject,
    /// List or read sessions and their run events.
    ReadSession,
    /// Update or delete a session.
    WriteSession,
    /// Create a session.
    CreateSession,
    /// Start a run in a session.
    CreateRun,
    /// Ask the gateway to cancel a run.
    CancelRun,
    /// Read the token usage summary.
    ReadUsage,
    /// List the BYOK credentials (redacted).
    ReadCredential,
    /// Store or revoke a BYOK credential.
    WriteCredential,
    /// List collections and documents and search the knowledge base.
    ReadKnowledge,
    /// Create or delete collections, upload or delete documents.
    WriteKnowledge,
    /// List and read remote computers.
    ReadComputer,
    /// Create and delete remote computers.
    WriteComputer,
    /// List and read long-term memories.
    ReadMemory,
    /// Create, update or delete long-term memories.
    WriteMemory,
    /// List and read agent definitions.
    ReadAgent,
    /// Create or delete agent definitions.
    WriteAgent,
    /// List MCP servers, skills and space policy.
    ReadTooling,
    /// Manage MCP servers, skills and space policy.
    WriteTooling,
    /// List and read spaces in the current tenant.
    ReadWorkspace,
    /// Create, rename or delete spaces.
    WriteWorkspace,
    /// List and read workspace members.
    ReadMember,
    /// Change roles or remove members.
    WriteMember,
    /// Create and revoke invitations.
    InviteMember,
    /// Read the space audit trail.
    ReadAudit,
}

impl Action {
    /// Every action, in declaration order.
    pub const ALL: [Action; 26] = [
        Action::ReadProject,
        Action::WriteProject,
        Action::ReadSession,
        Action::WriteSession,
        Action::CreateSession,
        Action::CreateRun,
        Action::CancelRun,
        Action::ReadUsage,
        Action::ReadCredential,
        Action::WriteCredential,
        Action::ReadKnowledge,
        Action::WriteKnowledge,
        Action::ReadComputer,
        Action::WriteComputer,
        Action::ReadMemory,
        Action::WriteMemory,
        Action::ReadAgent,
        Action::WriteAgent,
        Action::ReadTooling,
        Action::WriteTooling,
        Action::ReadWorkspace,
        Action::WriteWorkspace,
        Action::ReadMember,
        Action::WriteMember,
        Action::InviteMember,
        Action::ReadAudit,
    ];

    /// Stable snake_case name used in error messages.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadProject => "read_project",
            Self::WriteProject => "write_project",
            Self::ReadSession => "read_session",
            Self::WriteSession => "write_session",
            Self::CreateSession => "create_session",
            Self::CreateRun => "create_run",
            Self::CancelRun => "cancel_run",
            Self::ReadUsage => "read_usage",
            Self::ReadCredential => "read_credential",
            Self::WriteCredential => "write_credential",
            Self::ReadKnowledge => "read_knowledge",
            Self::WriteKnowledge => "write_knowledge",
            Self::ReadComputer => "read_computer",
            Self::WriteComputer => "write_computer",
            Self::ReadMemory => "read_memory",
            Self::WriteMemory => "write_memory",
            Self::ReadAgent => "read_agent",
            Self::WriteAgent => "write_agent",
            Self::ReadTooling => "read_tooling",
            Self::WriteTooling => "write_tooling",
            Self::ReadWorkspace => "read_workspace",
            Self::WriteWorkspace => "write_workspace",
            Self::ReadMember => "read_member",
            Self::WriteMember => "write_member",
            Self::InviteMember => "invite_member",
            Self::ReadAudit => "read_audit",
        }
    }
}

/// Whether `role` may perform `action` inside its own tenant and space.
///
/// `viewer` is read only (projects, sessions, usage and the knowledge base);
/// `member` may additionally write projects, sessions and knowledge and start
/// runs; `admin` / `owner` may do everything, including cancelling runs and
/// managing the BYOK credentials, which hold secret material and are therefore
/// admin only.
pub const fn can(role: Role, action: Action) -> bool {
    match role {
        Role::Owner | Role::Admin => true,
        Role::Member => matches!(
            action,
            Action::ReadProject
                | Action::WriteProject
                | Action::ReadSession
                | Action::WriteSession
                | Action::CreateSession
                | Action::CreateRun
                | Action::ReadUsage
                | Action::ReadKnowledge
                | Action::WriteKnowledge
                | Action::ReadComputer
                | Action::WriteComputer
                | Action::ReadMemory
                | Action::WriteMemory
                | Action::ReadAgent
                | Action::WriteAgent
                | Action::ReadTooling
                | Action::ReadWorkspace
                | Action::ReadMember
        ),
        Role::Viewer => matches!(
            action,
            Action::ReadProject
                | Action::ReadSession
                | Action::ReadUsage
                | Action::ReadKnowledge
                | Action::ReadComputer
                | Action::ReadMemory
                | Action::ReadAgent
                | Action::ReadTooling
                | Action::ReadWorkspace
                | Action::ReadMember
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The complete role × action matrix, written out so a change to [`can`]
    /// cannot pass unnoticed.
    ///
    /// Rows: owner, admin, member, viewer.
    /// Columns: read_project, write_project, read_session, write_session,
    /// create_session, create_run, cancel_run, read_usage, read_credential,
    /// write_credential, read_knowledge, write_knowledge, read_computer,
    /// write_computer, read_memory, write_memory, read_agent, write_agent,
    /// read_tooling, write_tooling, read_workspace, write_workspace,
    /// read_member, write_member, invite_member, read_audit.
    const EXPECTED: [[bool; 26]; 4] = [
        [
            true, true, true, true, true, true, true, true, true, true, true, true, true, true,
            true, true, true, true, true, true, true, true, true, true, true, true,
        ],
        [
            true, true, true, true, true, true, true, true, true, true, true, true, true, true,
            true, true, true, true, true, true, true, true, true, true, true, true,
        ],
        [
            true, true, true, true, true, true, false, true, false, false, true, true, true, true,
            true, true, true, true, true, false, true, false, true, false, false, false,
        ],
        [
            true, false, true, false, false, false, false, true, false, false, true, false, true,
            false, true, false, true, false, true, false, true, false, true, false, false, false,
        ],
    ];

    #[test]
    fn permission_matrix_matches_the_ladder() {
        for (role_index, role) in Role::ALL.into_iter().enumerate() {
            for (action_index, action) in Action::ALL.into_iter().enumerate() {
                assert_eq!(
                    can(role, action),
                    EXPECTED[role_index][action_index],
                    "can({role}, {action:?}) disagrees with the expected matrix"
                );
            }
        }
    }

    #[test]
    fn viewer_is_read_only() {
        assert!(can(Role::Viewer, Action::ReadSession));
        assert!(!can(Role::Viewer, Action::CreateSession));
        assert!(!can(Role::Viewer, Action::CreateRun));
        assert!(!can(Role::Viewer, Action::CancelRun));
    }

    #[test]
    fn member_creates_sessions_and_runs_but_cannot_cancel() {
        assert!(can(Role::Member, Action::ReadSession));
        assert!(can(Role::Member, Action::CreateSession));
        assert!(can(Role::Member, Action::CreateRun));
        assert!(!can(Role::Member, Action::CancelRun));
    }

    #[test]
    fn owner_and_admin_may_do_everything() {
        for role in [Role::Owner, Role::Admin] {
            for action in Action::ALL {
                assert!(can(role, action), "{role} should be allowed {action:?}");
            }
        }
    }

    #[test]
    fn role_roundtrips_through_its_db_value() {
        for role in Role::ALL {
            assert_eq!(Role::from_db(role.as_db()), Some(role));
            assert_eq!(role.to_string(), role.as_db());
            assert_eq!(role.as_db().parse::<Role>().unwrap(), role);
        }
    }

    #[test]
    fn unknown_roles_are_rejected() {
        assert_eq!(Role::from_db("superuser"), None);
        assert_eq!(Role::from_db("Owner"), None);
        let err = "superuser".parse::<Role>().unwrap_err();
        assert!(err.to_string().contains("superuser"));
    }

    #[test]
    fn action_names_are_stable() {
        let names: Vec<&str> = Action::ALL.into_iter().map(Action::as_str).collect();
        assert_eq!(
            names,
            vec![
                "read_project",
                "write_project",
                "read_session",
                "write_session",
                "create_session",
                "create_run",
                "cancel_run",
                "read_usage",
                "read_credential",
                "write_credential",
                "read_knowledge",
                "write_knowledge",
                "read_computer",
                "write_computer",
                "read_memory",
                "write_memory",
                "read_agent",
                "write_agent",
                "read_tooling",
                "write_tooling",
                "read_workspace",
                "write_workspace",
                "read_member",
                "write_member",
                "invite_member",
                "read_audit",
            ]
        );
    }

    #[test]
    fn viewers_read_computers_but_do_not_write_them() {
        assert!(can(Role::Viewer, Action::ReadComputer));
        assert!(!can(Role::Viewer, Action::WriteComputer));
        assert!(can(Role::Member, Action::ReadComputer));
        assert!(can(Role::Member, Action::WriteComputer));
        for role in [Role::Owner, Role::Admin] {
            assert!(can(role, Action::ReadComputer));
            assert!(can(role, Action::WriteComputer));
        }
    }

    #[test]
    fn viewers_read_knowledge_but_do_not_write_it() {
        assert!(can(Role::Viewer, Action::ReadKnowledge));
        assert!(!can(Role::Viewer, Action::WriteKnowledge));
        assert!(can(Role::Member, Action::ReadKnowledge));
        assert!(can(Role::Member, Action::WriteKnowledge));
    }

    #[test]
    fn credentials_are_admin_only() {
        for role in [Role::Owner, Role::Admin] {
            assert!(can(role, Action::ReadCredential));
            assert!(can(role, Action::WriteCredential));
        }
        for role in [Role::Member, Role::Viewer] {
            assert!(!can(role, Action::ReadCredential));
            assert!(!can(role, Action::WriteCredential));
        }
    }

    #[test]
    fn members_manage_projects_and_sessions_and_read_usage() {
        for action in [
            Action::ReadProject,
            Action::WriteProject,
            Action::ReadSession,
            Action::WriteSession,
            Action::ReadUsage,
        ] {
            assert!(
                can(Role::Member, action),
                "member should be allowed {action:?}"
            );
        }
    }
}
