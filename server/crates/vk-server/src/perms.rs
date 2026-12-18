//! Permissions: an action on a module, within a scope.
//!
//! Each workspace gets its own copy of these role templates when it is created, so a business
//! can adjust roles later. The server checks permissions on every request; the apps only use
//! them to hide what a person cannot do.

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    Own,
    Branch,
    Workspace,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Own => "own",
            Scope::Branch => "branch",
            Scope::Workspace => "workspace",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "own" => Some(Scope::Own),
            "branch" => Some(Scope::Branch),
            "workspace" => Some(Scope::Workspace),
            _ => None,
        }
    }
}

pub const ACTIONS: &[&str] = &[
    "view", "create", "edit", "delete", "approve", "export", "print", "assign", "manage",
];

/// Modules and the actions that make sense for each. Mirrors the 16 navigation sections.
pub const MODULES: &[(&str, &[&str])] = &[
    ("dashboard", &["view"]),
    (
        "parties",
        &["view", "create", "edit", "delete", "export", "print"],
    ),
    (
        "receivables",
        &[
            "view", "create", "edit", "delete", "approve", "export", "print",
        ],
    ),
    (
        "sales",
        &[
            "view", "create", "edit", "delete", "approve", "export", "print",
        ],
    ),
    (
        "inventory",
        &["view", "create", "edit", "delete", "export", "print"],
    ),
    // Price lists: see (view), change (edit), export. Phase 4.
    ("prices", &["view", "edit", "export"]),
    // Purchase cost and stock value. Phase 4.
    ("costs", &["view"]),
    (
        "dispatch",
        &[
            "view", "create", "edit", "delete", "assign", "export", "print",
        ],
    ),
    (
        "routes",
        &["view", "create", "edit", "delete", "assign", "export"],
    ),
    (
        "service",
        &[
            "view", "create", "edit", "delete", "assign", "approve", "export", "print",
        ],
    ),
    ("communication", &["view", "create", "edit", "manage"]),
    ("reports", &["view", "export", "print"]),
    ("tally", &["view", "approve", "manage"]),
    ("users", &["view", "create", "edit", "delete"]),
    ("roles", &["view", "manage"]),
    ("devices", &["view", "assign", "approve", "manage"]),
    ("workspace", &["view", "create", "edit", "manage"]),
    ("branches", &["view", "create", "edit", "delete"]),
    ("audit", &["view", "export"]),
    ("business", &["view", "edit"]),
    ("data", &["view", "create", "export", "manage"]),
    ("licence", &["view", "manage"]),
    // Photos and bill copies on entries, orders, dispatches, visits, parties and Tally vouchers.
    // Phase 5d. Seeing a file also needs the thing it belongs to; delete hides it (never erased).
    ("attachments", &["view", "create", "delete"]),
    // Supplier bills scanned and read (purchase bill by scan, P1). Approve will mean "push to
    // Tally" in P2: Owner and Accountant only, as for tally.approve.
    (
        "purchases",
        &["view", "create", "edit", "delete", "approve", "export"],
    ),
];

pub fn is_valid(module: &str, action: &str) -> bool {
    MODULES
        .iter()
        .any(|(m, acts)| *m == module && acts.contains(&action))
}

pub struct RoleTemplate {
    pub code: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub grants: fn() -> Vec<(&'static str, &'static str, Scope)>,
}

fn all(scope: Scope) -> Vec<(&'static str, &'static str, Scope)> {
    MODULES
        .iter()
        .flat_map(|(m, acts)| acts.iter().map(move |a| (*m, *a, scope)))
        .collect()
}

fn grant(
    module: &'static str,
    actions: &[&'static str],
    scope: Scope,
) -> Vec<(&'static str, &'static str, Scope)> {
    actions.iter().map(|a| (module, *a, scope)).collect()
}

use Scope::*;

pub const ROLE_TEMPLATES: &[RoleTemplate] = &[
    RoleTemplate {
        code: "owner",
        name: "Owner",
        description: "Full control of the business, including device approval, licence and restore.",
        grants: || all(Workspace),
    },
    RoleTemplate {
        code: "administrator",
        name: "Administrator",
        description: "Runs the system day to day. Cannot approve devices, manage the licence, restore data or push to Tally unless the Owner allows it.",
        grants: || {
            all(Workspace)
                .into_iter()
                .filter(|(m, a, _)| {
                    !matches!(
                        (*m, *a),
                        ("devices", "approve")
                            | ("licence", "manage")
                            | ("data", "manage")
                            | ("tally", "approve")
                            | ("purchases", "approve")
                    )
                })
                .collect()
        },
    },
    RoleTemplate {
        code: "accountant",
        name: "Accountant",
        description: "Money, stock and Tally. Approves entries before they are posted to Tally.",
        grants: || {
            [
                grant("dashboard", &["view"], Workspace),
                grant(
                    "parties",
                    &["view", "create", "edit", "export", "print"],
                    Workspace,
                ),
                grant(
                    "receivables",
                    &["view", "create", "edit", "approve", "export", "print"],
                    Workspace,
                ),
                grant(
                    "sales",
                    &["view", "create", "edit", "approve", "export", "print"],
                    Workspace,
                ),
                grant("inventory", &["view", "edit", "export", "print"], Workspace),
                grant("prices", &["view", "export"], Workspace),
                grant("costs", &["view"], Workspace),
                grant("dispatch", &["view", "export"], Workspace),
                grant("reports", &["view", "export", "print"], Workspace),
                grant("tally", &["view", "approve"], Workspace),
                grant("communication", &["view", "create"], Workspace),
                grant("business", &["view"], Workspace),
                grant("audit", &["view"], Workspace),
                grant("attachments", &["view", "create", "delete"], Workspace),
                grant(
                    "purchases",
                    &["view", "create", "edit", "delete", "approve", "export"],
                    Workspace,
                ),
            ]
            .concat()
        },
    },
    RoleTemplate {
        code: "salesperson",
        name: "Salesperson",
        description: "Enquiries, quotations and orders for their own parties.",
        grants: || {
            [
                grant("dashboard", &["view"], Own),
                grant("parties", &["view", "create", "edit"], Own),
                grant("receivables", &["view"], Own),
                grant("sales", &["view", "create", "edit"], Own),
                // Export: share the catalogue with their parties as a link or a PDF.
                grant("inventory", &["view", "export"], Workspace),
                grant("prices", &["view"], Workspace),
                grant("routes", &["view"], Own),
                grant("communication", &["view", "create"], Own),
                grant("attachments", &["view", "create"], Own),
            ]
            .concat()
        },
    },
    RoleTemplate {
        code: "collection_executive",
        name: "Collection Executive",
        description: "Collects payments on assigned routes and records receipts.",
        grants: || {
            [
                grant("dashboard", &["view"], Own),
                grant("parties", &["view"], Own),
                grant("receivables", &["view", "create"], Own),
                grant("routes", &["view", "edit"], Own),
                grant("communication", &["view", "create"], Own),
                grant("attachments", &["view", "create"], Own),
            ]
            .concat()
        },
    },
    RoleTemplate {
        code: "warehouse_staff",
        name: "Warehouse Staff",
        description: "Stock, picking, packing and dispatch.",
        grants: || {
            [
                grant("dashboard", &["view"], Branch),
                grant("inventory", &["view", "edit"], Branch),
                grant("dispatch", &["view", "create", "edit"], Branch),
                grant("sales", &["view"], Branch),
                grant("parties", &["view"], Branch),
                grant("attachments", &["view", "create"], Branch),
                // Photograph supplier bills as goods arrive; checking them is the office's job.
                // They see the bills they scanned (purchase cost is costs.view, which they lack).
                grant("purchases", &["view"], Own),
                grant("purchases", &["create"], Workspace),
            ]
            .concat()
        },
    },
    RoleTemplate {
        code: "service_technician",
        name: "Service Technician",
        description: "Service jobs assigned to them.",
        grants: || {
            [
                grant("dashboard", &["view"], Own),
                grant("service", &["view", "edit"], Own),
                grant("parties", &["view"], Own),
                grant("inventory", &["view"], Workspace),
                grant("attachments", &["view", "create"], Own),
            ]
            .concat()
        },
    },
    RoleTemplate {
        code: "viewer",
        name: "Viewer",
        description: "Can look, cannot change anything.",
        grants: || {
            [
                "dashboard",
                "parties",
                "sales",
                "inventory",
                "prices",
                "dispatch",
                "routes",
                "service",
                "reports",
                "attachments",
            ]
            .iter()
            .map(|m| (*m, "view", Workspace))
            .collect()
        },
    },
    RoleTemplate {
        code: "outside_ca",
        name: "Outside CA",
        description: "The business's chartered accountant: read and export money, stock and Tally data.",
        grants: || {
            [
                grant("receivables", &["view", "export", "print"], Workspace),
                grant("sales", &["view", "export", "print"], Workspace),
                grant("inventory", &["view", "export"], Workspace),
                grant("prices", &["view", "export"], Workspace),
                grant("parties", &["view", "export"], Workspace),
                grant("reports", &["view", "export", "print"], Workspace),
                grant("tally", &["view"], Workspace),
                grant("audit", &["view", "export"], Workspace),
                grant("business", &["view"], Workspace),
                grant("attachments", &["view"], Workspace),
            ]
            .concat()
        },
    },
    RoleTemplate {
        code: "support",
        name: "Vahikosha Support",
        description: "Vahikosha's support team. Works only while the Owner has granted time-limited access.",
        grants: || {
            [
                grant("workspace", &["view"], Workspace),
                grant("devices", &["view"], Workspace),
                grant("audit", &["view"], Workspace),
                grant("data", &["view"], Workspace),
                grant("tally", &["view"], Workspace),
            ]
            .concat()
        },
    },
];

/// The permissions a member holds in one workspace.
#[derive(Debug, Clone, Default)]
pub struct PermSet(HashMap<(String, String), Scope>);

impl PermSet {
    pub fn from_rows(rows: impl IntoIterator<Item = (String, String, String)>) -> Self {
        Self(
            rows.into_iter()
                .filter_map(|(m, a, s)| Scope::parse(&s).map(|sc| ((m, a), sc)))
                .collect(),
        )
    }
    pub fn scope(&self, module: &str, action: &str) -> Option<Scope> {
        self.0
            .get(&(module.to_string(), action.to_string()))
            .copied()
    }
    pub fn allows(&self, module: &str, action: &str) -> bool {
        self.scope(module, action).is_some()
    }
    pub fn list(&self) -> Vec<(String, String, &'static str)> {
        let mut v: Vec<_> = self
            .0
            .iter()
            .map(|((m, a), s)| (m.clone(), a.clone(), s.as_str()))
            .collect();
        v.sort();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_grant_is_a_real_permission() {
        for t in ROLE_TEMPLATES {
            for (m, a, _) in (t.grants)() {
                assert!(is_valid(m, a), "{} grants unknown {m}.{a}", t.code);
            }
        }
        assert_eq!(
            ROLE_TEMPLATES.len(),
            10,
            "8 business roles + Outside CA + Support"
        );
    }

    #[test]
    fn only_owner_and_administrator_change_prices_and_salespeople_never_see_cost() {
        let has = |code: &str, m: &str, a: &str| {
            let t = ROLE_TEMPLATES.iter().find(|t| t.code == code).unwrap();
            (t.grants)().iter().any(|(mm, aa, _)| *mm == m && *aa == a)
        };
        for code in ["owner", "administrator"] {
            assert!(has(code, "prices", "edit"), "{code} changes prices");
            assert!(has(code, "costs", "view"), "{code} sees cost");
        }
        assert!(has("accountant", "costs", "view") && !has("accountant", "prices", "edit"));
        for code in ["salesperson", "collection_executive", "warehouse_staff", "service_technician", "viewer", "outside_ca"] {
            assert!(!has(code, "prices", "edit"), "{code} must not change prices");
            assert!(!has(code, "costs", "view"), "{code} must not see cost");
        }
        assert!(has("salesperson", "prices", "view"));
    }

    #[test]
    fn only_owner_administrator_and_accountant_remove_files() {
        let has = |code: &str, a: &str| {
            let t = ROLE_TEMPLATES.iter().find(|t| t.code == code).unwrap();
            (t.grants)().iter().any(|(m, aa, _)| *m == "attachments" && *aa == a)
        };
        for code in ["owner", "administrator", "accountant"] {
            assert!(has(code, "view") && has(code, "create") && has(code, "delete"), "{code}");
        }
        for code in ["salesperson", "collection_executive", "warehouse_staff", "service_technician"] {
            assert!(has(code, "view") && has(code, "create") && !has(code, "delete"), "{code}");
        }
        for code in ["viewer", "outside_ca"] {
            assert!(has(code, "view") && !has(code, "create") && !has(code, "delete"), "{code}");
        }
        assert!(!has("support", "view"), "Vahikosha Support never sees customers' files");
    }

    #[test]
    fn purchases_grants_match_the_owner_decision() {
        let acts = |code: &str| -> Vec<&str> {
            let t = ROLE_TEMPLATES.iter().find(|t| t.code == code).unwrap();
            let mut v: Vec<&str> = (t.grants)().into_iter().filter(|(m, _, _)| *m == "purchases").map(|(_, a, _)| a).collect();
            v.sort();
            v
        };
        assert_eq!(acts("owner"), ["approve", "create", "delete", "edit", "export", "view"]);
        assert_eq!(acts("accountant"), ["approve", "create", "delete", "edit", "export", "view"]);
        assert_eq!(acts("administrator"), ["create", "delete", "edit", "export", "view"]);
        assert_eq!(acts("warehouse_staff"), ["create", "view"]);
        let wh = ROLE_TEMPLATES.iter().find(|t| t.code == "warehouse_staff").unwrap();
        let view = (wh.grants)().into_iter().find(|(m, a, _)| *m == "purchases" && *a == "view").unwrap();
        assert_eq!(view.2, Scope::Own, "warehouse staff see only the bills they scanned");
        for code in ["salesperson", "collection_executive", "service_technician", "viewer", "outside_ca", "support"] {
            assert!(acts(code).is_empty(), "{code} gets no purchases permission");
        }
    }

    #[test]
    fn administrator_cannot_approve_devices_but_owner_can() {
        let admin = (ROLE_TEMPLATES[1].grants)();
        assert!(
            !admin
                .iter()
                .any(|(m, a, _)| *m == "devices" && *a == "approve")
        );
        let owner = (ROLE_TEMPLATES[0].grants)();
        assert!(
            owner
                .iter()
                .any(|(m, a, _)| *m == "devices" && *a == "approve")
        );
    }
}
