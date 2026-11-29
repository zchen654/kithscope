//! Human groups, not flattened API breadcrumbs. This runs on the worker.
use super::*;
pub(super) fn organize(model: &mut DetailModel, object: &Value, kind: &str) {
    model.sections.sort_by_key(|s| s.title == "Metadata");
    for section in &mut model.sections {
        if section.hierarchy {
            continue;
        }
        for field in &mut section.fields {
            let parts: Vec<_> = field.name.split(" · ").map(str::to_owned).collect();
            if parts.len() > 1 {
                field.name = parts.last().cloned().unwrap_or_default();
                field.group = parts[..parts.len() - 1].to_vec();
                if field.group.len() > 1
                    && matches!(
                        field.group[0].as_str(),
                        "Containers" | "Init Containers" | "Ephemeral Containers" | "Volumes"
                    )
                {
                    field.group.remove(0);
                }
            }
        }
    }
    let root = match kind {
        "Pod" => "/spec",
        "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job" => "/spec/template/spec",
        "CronJob" => "/spec/jobTemplate/spec/template/spec",
        _ => return,
    };
    let Some(volumes) = object
        .pointer(&format!("{root}/volumes"))
        .and_then(Value::as_array)
    else {
        return;
    };
    let mut section = DetailSection {
        title: "Volumes".into(),
        advanced: true,
        ..Default::default()
    };
    let mut available = MAX_FIELDS.saturating_sub(
        model
            .sections
            .iter()
            .map(DetailSection::cell_count)
            .sum::<usize>(),
    );
    for (i, volume) in volumes.iter().take(32).enumerate() {
        let name = volume["name"].as_str().unwrap_or("Unnamed volume");
        let base = format!("{root}/volumes/{i}");
        let sources = volume
            .as_object()
            .into_iter()
            .flat_map(|m| m.iter())
            .filter(|(k, _)| k.as_str() != "name");
        for (key, source) in sources {
            let source_path = format!("{base}/{key}");
            let mut facts: Vec<(String, String, String)> =
                vec![("Type".into(), source_path.clone(), label(key))];
            match key.as_str() {
                "projected" => {
                    for (j, item) in source["sources"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .enumerate()
                        .take(32)
                    {
                        let path = format!("{source_path}/sources/{j}");
                        if let Some(token) = item.get("serviceAccountToken") {
                            facts.push((
                                "Service account token".into(),
                                format!("{path}/serviceAccountToken"),
                                format!(
                                    "{}{}",
                                    token["path"].as_str().unwrap_or("Path not reported"),
                                    token["expirationSeconds"]
                                        .as_u64()
                                        .map_or(String::new(), |n| format!(
                                            " · expires after {n}s"
                                        ))
                                ),
                            ));
                        }
                        for (field, label_name) in
                            [("configMap", "ConfigMap"), ("secret", "Secret")]
                        {
                            if let Some(reference) = item.get(field) {
                                facts.push((
                                    label_name.into(),
                                    format!("{path}/{field}"),
                                    reference["name"]
                                        .as_str()
                                        .unwrap_or("Name not reported")
                                        .into(),
                                ));
                            }
                        }
                        if let Some(downward) = item.get("downwardAPI") {
                            for (k, item) in downward["items"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .enumerate()
                                .take(32)
                            {
                                facts.push((
                                    "Downward API".into(),
                                    format!("{path}/downwardAPI/items/{k}"),
                                    format!(
                                        "{} → {}",
                                        item["fieldRef"]["fieldPath"]
                                            .as_str()
                                            .unwrap_or("Resource field"),
                                        item["path"].as_str().unwrap_or("Path not reported")
                                    ),
                                ));
                            }
                        }
                    }
                }
                "configMap" | "secret" | "persistentVolumeClaim" => {
                    let field = if key == "secret" {
                        "secretName"
                    } else if key == "persistentVolumeClaim" {
                        "claimName"
                    } else {
                        "name"
                    };
                    if let Some(name) = source[field].as_str() {
                        facts.push((
                            "Source".into(),
                            format!("{source_path}/{field}"),
                            name.into(),
                        ));
                    }
                }
                "hostPath" | "nfs" => {
                    for field in ["server", "path", "type"] {
                        if let Some(v) = source.get(field) {
                            facts.push((label(field), format!("{source_path}/{field}"), scalar(v)));
                        }
                    }
                }
                "emptyDir" => {
                    for field in ["medium", "sizeLimit"] {
                        if let Some(v) = source.get(field) {
                            facts.push((label(field), format!("{source_path}/{field}"), scalar(v)));
                        }
                    }
                }
                "csi" => {
                    if let Some(driver) = source["driver"].as_str() {
                        facts.push((
                            "Driver".into(),
                            format!("{source_path}/driver"),
                            driver.into(),
                        ));
                    }
                }
                _ => (),
            }
            for (label, path, value) in facts {
                if available == 0 || section.fields.len() >= 64 {
                    model.limited = true;
                    break;
                }
                available -= 1;
                section.fields.push(DetailField {
                    id: 1024 + section.fields.len() as u32,
                    name: label,
                    path: text(&path),
                    value: text(&value),
                    tone: String::new(),
                    group: vec![text(name)],
                    link: 0,
                });
            }
        }
    }
    model.limited |= volumes.len() > 32;
    if !section.fields.is_empty() {
        let at = model
            .sections
            .iter()
            .position(|s| s.title == "Metadata")
            .unwrap_or(model.sections.len());
        model.sections.insert(at, section);
    }
}
/// Secondary sections in the order people reach for them: what the containers
/// are given (environment, mounts, volumes), where and as whom they run, how the
/// controller behaves, then the exhaustive and identity material. Primary
/// sections keep their order; they are shown before the secondary ones.
pub(super) fn prioritize(model: &mut DetailModel) {
    let rank = |s: &DetailSection| -> u8 {
        if !s.advanced {
            return 0;
        }
        match s.title.as_str() {
            ENVIRONMENT => 1,
            "Mounts" => 2,
            "Volumes" => 3,
            "Scheduling and security" => 4,
            "Controller options" => 5,
            "Configuration and observations" => 6,
            "Container details" => 7,
            "Metadata" => 9,
            _ => 8,
        }
    };
    model.sections.sort_by_key(|s| rank(s));
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn commands_stay_hidden_until_show_values_like_environment_literals() {
        let object = json!({"kind":"Pod","apiVersion":"v1","spec":{"containers":[{"name":"web","image":"fixture:1","command":["/bin/run","--token=SECRET"],"args":["serve"]}]}});
        let (mut model, values) = project_protected(&object);
        let printed = format!("{model:?} {values:?}");
        assert!(
            !printed.contains("SECRET"),
            "the published model holds no command text"
        );
        let hidden: Vec<_> = model
            .sections
            .iter()
            .flat_map(|s| &s.fields)
            .filter(|f| f.path.ends_with("/command") || f.path.ends_with("/args"))
            .map(|f| (f.value.clone(), f.tone.clone()))
            .collect();
        assert!(!hidden.is_empty());
        assert!(
            hidden
                .iter()
                .all(|(v, t)| v == HIDDEN_VALUE && t == PROTECTED)
        );
        values.reveal(&mut model);
        let shown: Vec<_> = model
            .sections
            .iter()
            .flat_map(|s| &s.fields)
            .filter(|f| f.path.ends_with("/command"))
            .map(|f| (f.value.clone(), f.tone.clone()))
            .collect();
        assert_eq!(
            shown,
            vec![("/bin/run --token=SECRET".to_string(), REVEALED.to_string())]
        );
    }
    #[test]
    fn literal_environment_is_revealed_only_from_the_protected_values() {
        let object = json!({"kind":"Deployment","apiVersion":"apps/v1","spec":{"replicas":2,"revisionHistoryLimit":10,"selector":{"matchLabels":{"app":"web"}},"strategy":{"type":"RollingUpdate","rollingUpdate":{"maxSurge":"25%","maxUnavailable":0}},"template":{"spec":{"containers":[{"name":"web","image":"fixture:2","imagePullPolicy":"Always","env":[{"name":"MODE","value":"blue"},{"name":"TOKEN","valueFrom":{"secretKeyRef":{"name":"creds","key":"token"}}}],"volumeMounts":[{"name":"cache","mountPath":"/cache"}]}],"volumes":[{"name":"cache","emptyDir":{}}],"nodeSelector":{"pool":"a"}}}},"status":{"readyReplicas":2,"availableReplicas":2,"updatedReplicas":2}});
        let (mut model, values) = project_protected(&object);
        assert_eq!(
            project(&object),
            model,
            "the published projection is unchanged"
        );
        assert!(
            format!("{values:?}").contains("1 hidden") && !format!("{values:?}").contains("blue")
        );
        let field = |m: &DetailModel, name: &str| {
            m.sections
                .iter()
                .flat_map(|s| &s.fields)
                .find(|f| f.name == name)
                .cloned()
                .unwrap()
        };
        assert_eq!(
            (
                field(&model, "MODE").value.as_str(),
                field(&model, "MODE").tone.as_str()
            ),
            (HIDDEN_VALUE, PROTECTED)
        );
        assert_eq!(field(&model, "TOKEN").value, "Secret creds / token");
        assert_eq!(
            field(&model, "Strategy").value,
            "RollingUpdate · max surge 25% · max unavailable 0"
        );
        values.reveal(&mut model);
        assert_eq!(
            (
                field(&model, "MODE").value.as_str(),
                field(&model, "MODE").tone.as_str()
            ),
            ("blue", REVEALED)
        );
        assert_eq!(
            field(&model, "TOKEN").value,
            "Secret creds / token",
            "references are not resolved"
        );
        let titles: Vec<_> = model.sections.iter().map(|s| s.title.as_str()).collect();
        let at = |t: &str| {
            titles
                .iter()
                .position(|x| *x == t)
                .unwrap_or_else(|| panic!("{t} in {titles:?}"))
        };
        assert_eq!(at("Rollout"), 0, "{titles:?}");
        for pair in [
            ["Environment", "Mounts"],
            ["Mounts", "Volumes"],
            ["Volumes", "Scheduling and security"],
            ["Scheduling and security", "Controller options"],
            ["Controller options", "Container details"],
        ] {
            assert!(at(pair[0]) < at(pair[1]), "{titles:?}");
        }
        assert_eq!(titles.last(), Some(&"Metadata"));
    }
    #[test]
    fn container_facts_are_named_compact_and_do_not_expose_literal_environment() {
        let model = project(
            &json!({"kind":"Pod","spec":{"containers":[{"name":"api","image":"fixture:1","env":[{"name":"TOKEN","value":"fixture-secret"},{"name":"REGION","valueFrom":{"configMapKeyRef":{"name":"settings","key":"region"}}}],"volumeMounts":[{"name":"settings","mountPath":"/etc/settings","readOnly":true}],"readinessProbe":{"httpGet":{"path":"/ready","port":8080}}}]}}),
        );
        let fields: Vec<_> = model.sections.iter().flat_map(|s| &s.fields).collect();
        assert!(!fields.iter().any(|f| f.value.contains("fixture-secret")));
        assert!(fields.iter().any(|f| f.name == "TOKEN"
            && f.value.starts_with("Hidden")
            && f.tone == PROTECTED
            && f.group == ["api (app)"]));
        assert!(
            fields
                .iter()
                .any(|f| f.name == "settings" && f.value == "/etc/settings (read-only)")
        );
        assert!(
            fields
                .iter()
                .any(|f| f.name == "REGION" && f.value == "ConfigMap settings / region")
        );
        assert!(!fields.iter().any(|f| f.path.contains("/readinessProbe/")));
        assert_eq!(super::super::label("downwardAPI"), "Downward API");
    }
    #[test]
    fn projected_volumes_are_named_groups_without_breadcrumb_labels_or_raw_duplicates() {
        let model = project(
            &json!({"kind":"Pod","spec":{"volumes":[{"name":"api-access","projected":{"sources":[{"serviceAccountToken":{"path":"token","expirationSeconds":3607}},{"configMap":{"name":"root-ca"}},{"downwardAPI":{"items":[{"path":"namespace","fieldRef":{"fieldPath":"metadata.namespace"}}]}}]}}]}}),
        );
        let volumes = model
            .sections
            .iter()
            .find(|s| s.title == "Volumes")
            .unwrap();
        assert!(
            volumes
                .fields
                .iter()
                .all(|f| f.group == ["api-access"] && !f.name.contains('·'))
        );
        assert!(
            volumes
                .fields
                .iter()
                .any(|f| f.value == "metadata.namespace → namespace")
        );
        assert!(
            !model
                .sections
                .iter()
                .any(|s| s.title == "Specification" || s.title == "Status")
        );
    }
}
