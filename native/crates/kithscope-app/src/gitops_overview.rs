//! An Argo CD Application's sync or a Flux object's reconciliation, then the
//! resources it manages. Prepared on the worker from one fetched object.
use crate::detail_model::{DetailField, DetailModel, DetailSection, text};
use kithscope_kube::{
    backend as service, dynamic as api,
    ecosystem::{self, EcosystemHealth},
};
use serde_json::Value;

/// Managed resources listed in an inspector.
pub(crate) const MAX_MANAGED: usize = 500;
/// Field ids above the generic detail model's.
const FIRST_FIELD: u32 = 10_000;

#[derive(Clone, Debug)]
pub(crate) struct Managed {
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
    /// Argo CD's sync and health for it, when reported.
    pub summary: String,
    /// The served type it resolves through when opened.
    pub resource: Option<api::ResourceType>,
    pub uid: Option<String>,
    pub error: String,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct Overview {
    pub managed: Vec<Managed>,
    /// How many the controller reports, beyond the listed bound.
    pub total: usize,
    /// Flux `spec.suspend`; None for Argo CD.
    pub suspended: Option<bool>,
}

fn string<'a>(object: &'a Value, pointer: &str) -> Option<&'a str> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
fn first_sentence(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default().trim();
    let end = line.find(". ").unwrap_or(line.len());
    text(line[..end].trim_end_matches('.'))
}
fn tone(value: &str) -> &'static str {
    match value {
        "OutOfSync" | "Progressing" | "Suspended" | "Running" | "Terminating" | "Unknown" => {
            "warning"
        }
        "Degraded" | "Missing" | "Failed" | "Error" | "False" => "danger",
        _ => "",
    }
}
fn served(
    discovery: Option<&api::DiscoverySnapshot>,
    group: &str,
    kind: &str,
) -> Option<api::ResourceType> {
    let discovery = discovery?;
    discovery
        .resources
        .iter()
        .filter(|r| r.group == group && r.kind == kind && r.supports("get"))
        .max_by_key(|r| discovery.preferred_versions.get(&r.group) == Some(&r.version))
        .cloned()
}

/// The Sync or Reconciliation section leads the Overview; the generic printer
/// columns it repeats are dropped. None for other kinds.
pub(crate) fn overview(
    target: &api::ResourceTarget,
    object: &Value,
    discovery: Option<&api::DiscoverySnapshot>,
    model: &mut DetailModel,
) -> Option<Overview> {
    service::gitops(&target.resource.group, &target.resource.kind)?;
    let projection = ecosystem::project(target.clone(), object).ok()?;
    let mut fields = Vec::new();
    let mut push = |name: &str, value: String, path: &str, tone: &str| {
        fields.push(DetailField {
            id: FIRST_FIELD + fields.len() as u32,
            name: name.into(),
            value: text(&value),
            path: path.into(),
            tone: tone.into(),
            group: vec![],
            link: 0,
        });
    };
    let not_reported = || "Not reported".to_owned();
    let (title, suspended, statuses) = match &projection.health {
        EcosystemHealth::Argo {
            sync,
            health,
            revision,
            operation_phase,
        } => {
            push(
                "Sync",
                sync.clone().unwrap_or_else(not_reported),
                "/status/sync/status",
                tone(sync.as_deref().unwrap_or_default()),
            );
            push(
                "Health",
                health.clone().unwrap_or_else(not_reported),
                "/status/health/status",
                tone(health.as_deref().unwrap_or_default()),
            );
            let revisions = object
                .pointer("/status/sync/revisions")
                .and_then(Value::as_array)
                .map(|r| {
                    r.iter()
                        .take(16)
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .filter(|r| !r.is_empty());
            push(
                "Revision",
                revision.clone().or(revisions).unwrap_or_else(not_reported),
                "/status/sync/revision",
                "",
            );
            if let Some(wanted) = string(object, "/spec/source/targetRevision") {
                push(
                    "Target revision",
                    wanted.into(),
                    "/spec/source/targetRevision",
                    "",
                );
            }
            if let Some(phase) = operation_phase {
                let message = string(object, "/status/operationState/message")
                    .map(first_sentence)
                    .filter(|m| !m.is_empty());
                push(
                    "Operation",
                    match message {
                        Some(message) => format!("{phase} · {message}"),
                        None => phase.clone(),
                    },
                    "/status/operationState/phase",
                    tone(phase),
                );
            }
            if let Some(at) = string(object, "/status/operationState/finishedAt")
                .or_else(|| string(object, "/status/reconciledAt"))
            {
                push(
                    "Last sync",
                    at.into(),
                    "/status/operationState/finishedAt",
                    "",
                );
            }
            // The same order the projection keeps, with Argo CD's per-resource state.
            let statuses: Vec<String> = object
                .pointer("/status/resources")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(1000)
                .filter(|r| r["kind"].is_string() && r["name"].is_string())
                .take(MAX_MANAGED)
                .map(|r| {
                    [
                        r["status"].as_str(),
                        r.pointer("/health/status").and_then(Value::as_str),
                    ]
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .map(text)
                    .collect::<Vec<_>>()
                    .join(" · ")
                })
                .collect();
            ("Sync", None, statuses)
        }
        EcosystemHealth::Flux {
            suspended,
            revision,
            reconciling,
        } => {
            let ready = projection.conditions.iter().find(|c| c.kind == "Ready");
            push(
                "Ready",
                ready.map_or_else(not_reported, |c| {
                    [Some(c.status.as_str()), c.reason.as_deref()]
                        .into_iter()
                        .flatten()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ")
                }),
                "/status/conditions",
                ready.map_or("", |c| tone(&c.status)),
            );
            push(
                "Revision",
                revision
                    .clone()
                    .or_else(|| string(object, "/status/lastAttemptedRevision").map(Into::into))
                    .unwrap_or_else(not_reported),
                "/status/lastAppliedRevision",
                "",
            );
            push(
                "Suspended",
                if *suspended { "Yes" } else { "No" }.into(),
                "/spec/suspend",
                if *suspended { "warning" } else { "" },
            );
            if *reconciling {
                push("Reconciling", "Yes".into(), "/status/conditions", "warning");
            }
            let ready_at = object
                .pointer("/status/conditions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(128)
                .find(|c| c["type"] == "Ready")
                .and_then(|c| c["lastTransitionTime"].as_str())
                .filter(|s| !s.is_empty());
            if let Some(at) = string(object, "/status/lastHandledReconcileAt").or(ready_at) {
                push(
                    "Last reconcile",
                    at.into(),
                    "/status/lastHandledReconcileAt",
                    "",
                );
            }
            ("Reconciliation", Some(*suspended), vec![])
        }
        _ => return None,
    };
    model
        .sections
        .retain(|s| s.advanced || s.title != crate::detail_model::custom::SUMMARY);
    model.sections.insert(
        0,
        DetailSection {
            title: title.into(),
            fields,
            ..Default::default()
        },
    );
    if let Some((health, _)) = service::gitops_health(object) {
        model.status = health.label().into();
        model.tone = match health {
            service::Health::Healthy => "success",
            service::Health::Progressing | service::Health::Suspended => "warning",
            service::Health::Unhealthy | service::Health::Missing => "danger",
            _ => "muted",
        }
        .into();
    }
    let total = match title {
        "Sync" => object.pointer("/status/resources"),
        _ => object.pointer("/status/inventory/entries"),
    }
    .and_then(Value::as_array)
    .map_or(0, Vec::len);
    let managed = projection
        .references
        .into_iter()
        .take(MAX_MANAGED)
        .enumerate()
        .map(|(index, reference)| {
            let resource = served(discovery, &reference.group, &reference.kind);
            let namespace = reference
                .namespace
                .filter(|_| resource.as_ref().is_none_or(|r| r.namespaced));
            let error = match &resource {
                None => "Not served by this cluster",
                Some(r) if r.namespaced && namespace.is_none() => "Namespace not reported",
                Some(_) => "",
            };
            Managed {
                kind: text(&reference.kind),
                name: text(&reference.name),
                summary: statuses.get(index).cloned().unwrap_or_default(),
                resource: resource.filter(|_| error.is_empty()),
                namespace: namespace.map(|n| text(&n)),
                uid: reference.uid,
                error: error.into(),
            }
        })
        .collect();
    Some(Overview {
        managed,
        total,
        suspended,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(group: &str, version: &str, kind: &str) -> api::ResourceTarget {
        api::ResourceTarget {
            stamp: kithscope_kube::Stamp {
                connection: "fixture".into(),
                epoch: 1,
                generation: 1,
            },
            resource: api::ResourceType {
                group: group.into(),
                version: version.into(),
                plural: "fixture".into(),
                kind: kind.into(),
                namespaced: true,
                ..Default::default()
            },
            namespace: Some("test".into()),
            name: "app".into(),
            uid: "app-uid".into(),
        }
    }

    #[test]
    fn an_application_leads_with_sync_and_lists_managed_resources_in_order() {
        let target = target("argoproj.io", "v1alpha1", "Application");
        let object = json!({"apiVersion":"argoproj.io/v1alpha1","kind":"Application","metadata":{"name":"app","namespace":"test","uid":"app-uid"},
            "spec":{"source":{"targetRevision":"main"}},
            "status":{"sync":{"status":"OutOfSync","revision":"4f0c2a91d3b6e7f8a9b0c1d2e3f4a5b6c7d8e9f0"},"health":{"status":"Degraded"},
                "operationState":{"phase":"Failed","message":"one or more objects failed to apply. Retrying"},
                "resources":[{"kind":"Deployment","group":"apps","namespace":"test","name":"web","status":"OutOfSync","health":{"status":"Missing"}},{"kind":"Broken"},{"kind":"Widget","group":"sample.io","namespace":"test","name":"one","status":"Synced"}]}});
        let mut model = DetailModel {
            sections: vec![DetailSection {
                title: crate::detail_model::custom::SUMMARY.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let discovery = api::DiscoverySnapshot {
            stamp: target.stamp.clone(),
            resources: vec![api::ResourceType {
                group: "sample.io".into(),
                version: "v1".into(),
                kind: "Widget".into(),
                namespaced: true,
                verbs: ["get".into()].into_iter().collect(),
                ..Default::default()
            }],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let view = overview(&target, &object, Some(&discovery), &mut model).unwrap();
        assert_eq!(
            model.sections.len(),
            1,
            "printer columns it repeats are dropped"
        );
        let sync = &model.sections[0];
        assert_eq!(sync.title, "Sync");
        let value = |name: &str| sync.fields.iter().find(|f| f.name == name).unwrap();
        assert_eq!(value("Sync").value, "OutOfSync");
        assert_eq!(value("Sync").tone, "warning");
        assert_eq!(value("Health").tone, "danger");
        assert_eq!(
            value("Revision").value,
            "4f0c2a91d3b6e7f8a9b0c1d2e3f4a5b6c7d8e9f0"
        );
        assert_eq!(value("Target revision").value, "main");
        assert_eq!(
            value("Operation").value,
            "Failed · one or more objects failed to apply"
        );
        assert_eq!(
            (model.status.as_str(), model.tone.as_str()),
            ("Unhealthy", "danger")
        );
        assert_eq!(view.total, 3);
        assert_eq!(view.managed.len(), 2);
        assert_eq!(view.managed[0].summary, "OutOfSync · Missing");
        assert_eq!(view.managed[0].error, "Not served by this cluster");
        assert!(view.managed[0].resource.is_none());
        assert_eq!(view.managed[1].summary, "Synced");
        assert_eq!(view.managed[1].error, "");
        assert!(view.managed[1].resource.is_some());
        assert_eq!(view.suspended, None);
    }

    #[test]
    fn a_kustomization_leads_with_reconciliation_and_bounds_its_inventory() {
        let target = target("kustomize.toolkit.fluxcd.io", "v1", "Kustomization");
        let entries: Vec<_> = (0..600)
            .map(|i| json!({"id":format!("test_web-{i}_apps_Deployment"),"v":"v1"}))
            .collect();
        let object = json!({"apiVersion":"kustomize.toolkit.fluxcd.io/v1","kind":"Kustomization","metadata":{"name":"app","namespace":"test","uid":"app-uid"},
            "spec":{"suspend":true},
            "status":{"lastAppliedRevision":"main@sha1:4f0c2a9","lastHandledReconcileAt":"2026-11-17T00:00:00Z",
                "conditions":[{"type":"Ready","status":"False","reason":"BuildFailed"},{"type":"Reconciling","status":"True"}],
                "inventory":{"entries":entries}}});
        let mut model = DetailModel::default();
        let view = overview(&target, &object, None, &mut model).unwrap();
        let section = &model.sections[0];
        assert_eq!(section.title, "Reconciliation");
        let value = |name: &str| section.fields.iter().find(|f| f.name == name).unwrap();
        assert_eq!(value("Ready").value, "False · BuildFailed");
        assert_eq!(value("Ready").tone, "danger");
        assert_eq!(value("Suspended").value, "Yes");
        assert_eq!(value("Reconciling").value, "Yes");
        assert_eq!(value("Last reconcile").value, "2026-11-17T00:00:00Z");
        assert_eq!(model.status, "Suspended");
        assert_eq!(view.suspended, Some(true));
        assert_eq!(view.total, 600);
        assert_eq!(view.managed.len(), MAX_MANAGED);
        assert_eq!(view.managed[0].name, "web-0");
        assert_eq!(view.managed[0].error, "Not served by this cluster");
    }

    #[test]
    fn other_kinds_are_left_alone() {
        let mut model = DetailModel::default();
        let target = target("sample.io", "v1", "Widget");
        let object = json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"app","namespace":"test","uid":"app-uid"}});
        assert!(overview(&target, &object, None, &mut model).is_none());
        assert!(model.sections.is_empty());
    }
}
