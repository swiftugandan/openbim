//! Project ACLs, token authentication, and discipline-scoped RBAC write checks.
//!
//! Configuration is loaded from JSON via `--auth-config <path>`:
//!
//! ```json
//! {
//!   "tokens": {
//!     "tok-arch": { "user": "alice", "disciplines": ["arch", "site", "annotation"], "role": "write" },
//!     "tok-read": { "user": "bob", "role": "read" }
//!   }
//! }
//! ```
//!
//! Optional fields per token entry:
//! - `branches`: allowed branch names (`"*"` allows all; trailing `*` matches a prefix such as `"feat/*"`).
//!   Omitted means all branches allowed.
//! - `disciplines`: allowed disciplines (`"arch"`, `"struct"`, `"mep"`, `"site"`, `"annotation"`, or `"*"`).
//!   Omitted on `"write"`/`"admin"` means all disciplines allowed; ignored on `"read"`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use bim_doc::EntityId;
use bim_schema::{kind_discipline, Discipline};
use serde_json::Value;

use crate::error::SyncError;
use crate::op::{StampedOp, SyncOp};

/// Access role assigned to an authenticated principal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Read-only: may sync down deltas and subscribe to broadcasts, never push writes.
    Read,
    /// Read/write: may push writes restricted to `disciplines` (or all if unrestricted).
    Write,
    /// Full administrative permissions.
    Admin,
}

/// Authenticated peer identity and ACL/RBAC permissions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    /// Human-readable user name.
    pub user: String,
    /// Access role.
    pub role: Role,
    /// Allowed write disciplines; `None` means all disciplines allowed.
    pub disciplines: Option<BTreeSet<Discipline>>,
    /// Allowed branch patterns; `None` means all branches allowed.
    pub branches: Option<Vec<String>>,
}

impl Principal {
    /// Checks whether this principal may access `branch`.
    pub fn allows_branch(&self, branch: &str) -> bool {
        let Some(patterns) = &self.branches else { return true };
        patterns.iter().any(|pat| {
            if pat == "*" {
                true
            } else if let Some(prefix) = pat.strip_suffix('*') {
                branch.starts_with(prefix)
            } else {
                branch == pat
            }
        })
    }

    /// Checks whether this principal may write entities belonging to `discipline`.
    pub fn allows_discipline(&self, discipline: Discipline) -> bool {
        if self.role == Role::Read {
            return false;
        }
        match &self.disciplines {
            None => true,
            Some(allowed) => allowed.contains(&discipline),
        }
    }

    /// Atomically validates every op in `ops` against this principal's role and discipline ACLs.
    /// `existing_kinds` maps every live entity id in the server document to its kind.
    /// Returns `Err((403, message))` on the first unauthorized op without mutating anything.
    pub fn authorize_ops(
        &self,
        ops: &[StampedOp],
        existing_kinds: &BTreeMap<EntityId, String>,
    ) -> Result<(), (u16, String)> {
        if ops.is_empty() {
            return Ok(());
        }
        if self.role == Role::Read {
            return Err((403, format!("user `{}` has read-only access", self.user)));
        }
        if self.disciplines.is_none() {
            return Ok(());
        }

        // First check all Create ops so entities created within the same batch have known kinds
        // even if a peer orders a Set ahead of its Create (or alongside updates).
        let mut batch_kinds: BTreeMap<EntityId, String> = BTreeMap::new();
        for stamped in ops {
            if let SyncOp::Create { name, kind } = &stamped.op {
                let id = EntityId::parse(name);
                if let Some(prev_kind) = existing_kinds.get(&id) {
                    let prev_disc = kind_discipline(prev_kind);
                    if !self.allows_discipline(prev_disc) {
                        return Err((
                            403,
                            format!(
                                "user `{}` is not permitted to modify {} entity `{name}` (discipline `{}`)",
                                self.user,
                                prev_kind,
                                prev_disc.name()
                            ),
                        ));
                    }
                }
                let disc = kind_discipline(kind);
                if !self.allows_discipline(disc) {
                    return Err((
                        403,
                        format!(
                            "user `{}` is not permitted to write {} entity `{name}` (discipline `{}`)",
                            self.user,
                            kind,
                            disc.name()
                        ),
                    ));
                }
                batch_kinds.insert(id, kind.clone());
            }
        }

        for stamped in ops {
            match &stamped.op {
                SyncOp::Create { .. } => {}
                SyncOp::Set { name, .. } => {
                    let id = EntityId::parse(name);
                    let Some(kind) = batch_kinds.get(&id).or_else(|| existing_kinds.get(&id)) else {
                        return Err((
                            403,
                            format!(
                                "user `{}` cannot write unknown-kind entity `{name}` under restricted discipline ACL",
                                self.user
                            ),
                        ));
                    };
                    let disc = kind_discipline(kind);
                    if !self.allows_discipline(disc) {
                        return Err((
                            403,
                            format!(
                                "user `{}` is not permitted to modify {} entity `{name}` (discipline `{}`)",
                                self.user,
                                kind,
                                disc.name()
                            ),
                        ));
                    }
                }
                SyncOp::Delete { name } => {
                    let id = EntityId::parse(name);
                    let Some(kind) = existing_kinds.get(&id).or_else(|| batch_kinds.get(&id)) else {
                        return Err((
                            403,
                            format!(
                                "user `{}` cannot delete unknown-kind entity `{name}` under restricted discipline ACL",
                                self.user
                            ),
                        ));
                    };
                    let disc = kind_discipline(kind);
                    if !self.allows_discipline(disc) {
                        return Err((
                            403,
                            format!(
                                "user `{}` is not permitted to delete {} entity `{name}` (discipline `{}`)",
                                self.user,
                                kind,
                                disc.name()
                            ),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Loaded token/ACL configuration for a `BIMS` server.
#[derive(Debug, Clone)]
pub struct AuthConfig {
    tokens: Vec<(Vec<u8>, Principal)>,
    project: Option<String>,
    default_branches: Option<Vec<String>>,
}

impl AuthConfig {
    /// Loads and validates an auth configuration JSON file.
    pub fn load(path: &Path) -> Result<AuthConfig, SyncError> {
        let text = fs::read_to_string(path)
            .map_err(|e| SyncError::Usage(format!("cannot read auth config `{}`: {e}", path.display())))?;
        AuthConfig::from_json(&text)
            .map_err(|e| SyncError::Usage(format!("invalid auth config `{}`: {e}", path.display())))
    }

    /// Parses and validates an auth configuration JSON string.
    pub fn from_json(text: &str) -> Result<AuthConfig, String> {
        let root: Value = serde_json::from_str(text).map_err(|e| format!("bad JSON: {e}"))?;
        let obj = root.as_object().ok_or_else(|| "root must be a JSON object".to_string())?;
        let project = match obj.get("project") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(_) => return Err("`project` must be a non-empty string".to_string()),
        };
        let default_branches = parse_opt_str_list(obj.get("branches"), "branches")?;
        let tokens_val = obj.get("tokens").ok_or_else(|| "missing `tokens` object".to_string())?;
        let tokens_obj = tokens_val.as_object().ok_or_else(|| "`tokens` must be an object".to_string())?;
        let mut tokens = Vec::with_capacity(tokens_obj.len());
        for (tok, entry) in tokens_obj {
            if tok.is_empty() {
                return Err("token key must not be empty".to_string());
            }
            let e = entry.as_object().ok_or_else(|| format!("entry for token `{tok}` must be an object"))?;
            let user = match e.get("user") {
                Some(Value::String(s)) if !s.is_empty() => s.clone(),
                _ => return Err(format!("entry for token `{tok}` needs a non-empty string `user`")),
            };
            let role = match e.get("role") {
                None => Role::Write,
                Some(Value::String(s)) => match s.to_ascii_lowercase().as_str() {
                    "read" => Role::Read,
                    "write" => Role::Write,
                    "admin" => Role::Admin,
                    other => return Err(format!("unknown role `{other}` for user `{user}` (expected read, write, or admin)")),
                },
                Some(_) => return Err(format!("`role` for user `{user}` must be a string")),
            };
            let disciplines = match e.get("disciplines") {
                None | Some(Value::Null) => None,
                Some(Value::Array(items)) => {
                    let mut all = false;
                    let mut set = BTreeSet::new();
                    for item in items {
                        let name = item
                            .as_str()
                            .ok_or_else(|| format!("`disciplines` for user `{user}` must contain strings"))?;
                        if name == "*" {
                            all = true;
                        } else {
                            let disc = Discipline::parse(name).ok_or_else(|| {
                                format!(
                                    "unknown discipline `{name}` for user `{user}` (expected arch, struct, mep, site, annotation, or *)"
                                )
                            })?;
                            set.insert(disc);
                        }
                    }
                    if all { None } else { Some(set) }
                }
                Some(_) => return Err(format!("`disciplines` for user `{user}` must be an array of strings")),
            };
            let branches = match parse_opt_str_list(e.get("branches"), &format!("branches for user `{user}`"))? {
                Some(b) => Some(b),
                None => default_branches.clone(),
            };
            tokens.push((tok.as_bytes().to_vec(), Principal { user, role, disciplines, branches }));
        }
        Ok(AuthConfig { tokens, project, default_branches })
    }

    /// Optional project identifier configured on this ACL.
    pub fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }

    /// Optional default branch allowlist.
    pub fn default_branches(&self) -> Option<&[String]> {
        self.default_branches.as_deref()
    }

    /// Authenticates `token` (in constant time over all configured tokens) and checks branch ACL.
    /// Returns `(401, msg)` for missing/invalid token and `(403, msg)` for unauthorized branch.
    pub fn authorize_hello(&self, token: Option<&str>, branch: &str) -> Result<Principal, (u16, String)> {
        let Some(token) = token.filter(|t| !t.is_empty()) else {
            return Err((401, "authentication token required".to_string()));
        };
        let candidate = token.as_bytes();
        let mut matched: Option<&Principal> = None;
        for (stored, principal) in &self.tokens {
            if constant_time_eq(stored, candidate) {
                matched = Some(principal);
            }
        }
        let Some(principal) = matched else {
            return Err((401, "invalid authentication token".to_string()));
        };
        if branch.is_empty() {
            return Err((403, "branch name must not be empty".to_string()));
        }
        if !principal.allows_branch(branch) {
            return Err((403, format!("user `{}` is not authorized for branch `{branch}`", principal.user)));
        }
        Ok(principal.clone())
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let n = a.len().min(b.len());
    for i in 0..n {
        diff |= usize::from(a[i] ^ b[i]);
    }
    diff == 0
}

fn parse_opt_str_list(val: Option<&Value>, field: &str) -> Result<Option<Vec<String>>, String> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let s = item.as_str().ok_or_else(|| format!("`{field}` must contain strings"))?;
                if s.is_empty() {
                    return Err(format!("`{field}` must not contain empty strings"));
                }
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(format!("`{field}` must be an array of strings")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Stamp;

    fn sample_cfg() -> AuthConfig {
        AuthConfig::from_json(
            r#"{
              "project": "oakridge",
              "tokens": {
                "tok-arch": { "user": "alice", "disciplines": ["arch", "site", "annotation"], "role": "write", "branches": ["main", "feat/*"] },
                "tok-read": { "user": "bob", "role": "read" },
                "tok-admin": { "user": "carol", "role": "admin" }
              }
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn hello_auth_enforces_401_and_403() {
        let cfg = sample_cfg();
        assert_eq!(cfg.authorize_hello(None, "main").unwrap_err().0, 401);
        assert_eq!(cfg.authorize_hello(Some(""), "main").unwrap_err().0, 401);
        assert_eq!(cfg.authorize_hello(Some("wrong"), "main").unwrap_err().0, 401);
        assert_eq!(cfg.authorize_hello(Some("tok-arch"), "secret").unwrap_err().0, 403);
        let alice = cfg.authorize_hello(Some("tok-arch"), "feat/roof").unwrap();
        assert_eq!(alice.user, "alice");
        assert_eq!(alice.role, Role::Write);
        assert_eq!(cfg.authorize_hello(Some("tok-read"), "main").unwrap().role, Role::Read);
        assert_eq!(cfg.authorize_hello(Some("tok-admin"), "anything").unwrap().role, Role::Admin);
    }

    #[test]
    fn rbac_enforces_read_only_and_discipline_scope() {
        let cfg = sample_cfg();
        let alice = cfg.authorize_hello(Some("tok-arch"), "main").unwrap();
        let bob = cfg.authorize_hello(Some("tok-read"), "main").unwrap();
        let carol = cfg.authorize_hello(Some("tok-admin"), "main").unwrap();

        let existing = BTreeMap::from([
            (EntityId::parse("W1"), "Wall".to_string()),
            (EntityId::parse("C1"), "Column".to_string()),
        ]);
        let st = |c| Stamp { counter: c, peer: 1 };
        let arch_batch = vec![
            StampedOp { stamp: st(1), op: SyncOp::Create { name: "W2".into(), kind: "Wall".into() } },
            StampedOp { stamp: st(2), op: SyncOp::Set { name: "W2".into(), key: "height".into(), value: crate::SyncValue::Num(3.0) } },
            StampedOp { stamp: st(3), op: SyncOp::Delete { name: "W1".into() } },
        ];
        assert!(alice.authorize_ops(&arch_batch, &existing).is_ok());
        assert_eq!(bob.authorize_ops(&arch_batch, &existing).unwrap_err().0, 403);
        assert!(bob.authorize_ops(&[], &existing).is_ok());

        let struct_create = vec![StampedOp { stamp: st(4), op: SyncOp::Create { name: "C2".into(), kind: "Column".into() } }];
        assert_eq!(alice.authorize_ops(&struct_create, &existing).unwrap_err().0, 403);
        assert!(carol.authorize_ops(&struct_create, &existing).is_ok());

        let struct_delete = vec![StampedOp { stamp: st(5), op: SyncOp::Delete { name: "C1".into() } }];
        assert_eq!(alice.authorize_ops(&struct_delete, &existing).unwrap_err().0, 403);

        // Overwriting an existing structural entity with an arch kind must also be denied.
        let hijack = vec![StampedOp { stamp: st(6), op: SyncOp::Create { name: "C1".into(), kind: "Wall".into() } }];
        assert_eq!(alice.authorize_ops(&hijack, &existing).unwrap_err().0, 403);

        // Modifying unknown entity under restricted discipline ACL is denied.
        let unknown = vec![StampedOp { stamp: st(7), op: SyncOp::Delete { name: "NOPE".into() } }];
        assert_eq!(alice.authorize_ops(&unknown, &existing).unwrap_err().0, 403);
    }
}
