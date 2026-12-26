//! Roles, permissions and the user they belong to.

use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UserRole {
    Superadmin,
    Admin,
    Developer,
    Viewer,
    Service,
}

impl UserRole {
    pub const ALL: [UserRole; 5] = [
        UserRole::Superadmin,
        UserRole::Admin,
        UserRole::Developer,
        UserRole::Viewer,
        UserRole::Service,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            UserRole::Superadmin => "superadmin",
            UserRole::Admin => "admin",
            UserRole::Developer => "developer",
            UserRole::Viewer => "viewer",
            UserRole::Service => "service",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Permission {
    SystemFull,
    SystemRead,
    SystemWrite,
    FilesRead,
    FilesWrite,
    FilesDelete,
    ShellExecute,
    ConfigRead,
    ConfigWrite,
    UsersManage,
    AuditRead,
    AgentsManage,
}

impl Permission {
    pub const ALL: [Permission; 12] = [
        Permission::SystemFull,
        Permission::SystemRead,
        Permission::SystemWrite,
        Permission::FilesRead,
        Permission::FilesWrite,
        Permission::FilesDelete,
        Permission::ShellExecute,
        Permission::ConfigRead,
        Permission::ConfigWrite,
        Permission::UsersManage,
        Permission::AuditRead,
        Permission::AgentsManage,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Permission::SystemFull => "system:full",
            Permission::SystemRead => "system:read",
            Permission::SystemWrite => "system:write",
            Permission::FilesRead => "files:read",
            Permission::FilesWrite => "files:write",
            Permission::FilesDelete => "files:delete",
            Permission::ShellExecute => "shell:execute",
            Permission::ConfigRead => "config:read",
            Permission::ConfigWrite => "config:write",
            Permission::UsersManage => "users:manage",
            Permission::AuditRead => "audit:read",
            Permission::AgentsManage => "agents:manage",
        }
    }
}

/// A permission list is shared, as the original's arrays are: a user registered with a role holds
/// the matrix's own list.
pub type Permissions = Rc<RefCell<Vec<Permission>>>;

/// A list of the caller's own.
pub fn permissions(list: impl IntoIterator<Item = Permission>) -> Permissions {
    Rc::new(RefCell::new(list.into_iter().collect()))
}

fn matrix_row(role: UserRole) -> Vec<Permission> {
    use Permission::*;
    match role {
        UserRole::Superadmin => vec![SystemFull],
        UserRole::Admin => vec![
            SystemRead,
            SystemWrite,
            FilesRead,
            FilesWrite,
            FilesDelete,
            ShellExecute,
            ConfigRead,
            ConfigWrite,
            UsersManage,
            AuditRead,
            AgentsManage,
        ],
        UserRole::Developer => vec![
            SystemRead,
            FilesRead,
            FilesWrite,
            ShellExecute,
            ConfigRead,
            AgentsManage,
        ],
        UserRole::Viewer | UserRole::Service => vec![SystemRead, FilesRead, ConfigRead],
    }
}

thread_local! {
    static ROLE_PERMISSIONS: [Permissions; 5] =
        UserRole::ALL.map(|role| permissions(matrix_row(role)));
}

pub(super) fn self_registerable(role: UserRole) -> bool {
    role == UserRole::Viewer
}

#[derive(Clone, Debug)]
pub struct User {
    pub id: String,
    pub username: String,
    pub email: String,
    pub role: UserRole,
    pub permissions: Permissions,
    pub mfa_enabled: bool,
    pub mfa_secret: Option<String>,
    pub password_hash: Option<String>,
    pub failed_login_attempts: f64,
    pub locked_until: Option<f64>,
    pub last_login_at: Option<f64>,
    pub created_at: f64,
}

fn holds(user: &User, permission: Permission) -> bool {
    user.permissions.borrow().contains(&permission)
}

pub fn has_permission(user: &User, permission: Permission) -> bool {
    holds(user, Permission::SystemFull) || holds(user, permission)
}

pub fn has_any_permission(user: &User, wanted: &[Permission]) -> bool {
    holds(user, Permission::SystemFull) || wanted.iter().any(|&p| holds(user, p))
}

pub fn has_all_permissions(user: &User, wanted: &[Permission]) -> bool {
    holds(user, Permission::SystemFull) || wanted.iter().all(|&p| holds(user, p))
}

pub fn get_role_permissions(role: UserRole) -> Permissions {
    ROLE_PERMISSIONS.with(|matrix| {
        let [superadmin, admin, developer, viewer, service] = matrix;
        Rc::clone(match role {
            UserRole::Superadmin => superadmin,
            UserRole::Admin => admin,
            UserRole::Developer => developer,
            UserRole::Viewer => viewer,
            UserRole::Service => service,
        })
    })
}
