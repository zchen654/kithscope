//! A workload's Events with those of the objects it owns through its UID
//! chain: Deployment → ReplicaSets → Pods, CronJob → Jobs → Pods, and a
//! StatefulSet, DaemonSet, ReplicaSet or Job → Pods. Labels only narrow a
//! list; an object is owned when its controller reference names the owner's
//! UID. Each object's Events are one `involvedObject.uid` read, so a
//! namespace's Events are never listed.
use super::*;

/// Owned ReplicaSets or Jobs read, active first and newest first. A
/// Deployment's default revision history (10) plus its current ReplicaSet fit.
pub(crate) const MAX_OWNED_SETS: usize = 11;
/// Owned Pods read, newest first.
pub(crate) const MAX_OWNED_PODS: usize = 16;
/// Merged Events kept, newest first.
pub const MAX_MERGED_EVENTS: usize = 512;
/// Concurrent owned reads per request.
const OWNED_READS: usize = 4;

/// Events for an original UID and, for a workload, its owned objects.
#[derive(Clone, Debug)]
pub struct ObjectEvents {
    pub stamp: Stamp,
    /// Newest first; unreported times last. Each names its object in
    /// `involvedObject`.
    pub objects: Vec<Value>,
    /// Owned kinds whose ownership or Events could not be read, chain order.
    pub unread: Vec<String>,
    /// Owned ReplicaSets or Jobs: kind, read, owned.
    pub sets: Option<(String, usize, usize)>,
    /// Owned Pods read and owned; zero for a kind without owned objects.
    pub pods: (usize, usize),
    /// More merged Events than `MAX_MERGED_EVENTS`; the newest are kept.
    pub truncated: bool,
}

impl ObjectEvents {
    /// What is missing from `objects`, in the warning's few words; empty when
    /// every owned read was allowed and within bounds.
    pub fn notice(&self) -> String {
        let mut parts = Vec::new();
        if !self.unread.is_empty() {
            parts.push(format!(
                "Some {} events could not be read",
                self.unread.join(" and ")
            ));
        }
        let mut bounded = Vec::new();
        if let Some((kind, read, owned)) = &self.sets
            && read < owned
        {
            bounded.push(format!("{read} of {owned} {kind}s"));
        }
        if self.pods.0 < self.pods.1 {
            bounded.push(format!("{} of {} Pods", self.pods.0, self.pods.1));
        }
        if !bounded.is_empty() {
            parts.push(format!("Events from the newest {}", bounded.join(" and ")));
        }
        if self.truncated {
            parts.push(format!("Newest {MAX_MERGED_EVENTS} events shown"));
        }
        parts.join(" · ")
    }
}

/// Kinds whose Events include their owned objects' Events.
pub(crate) fn owns_event_sources(resource: &ResourceType) -> bool {
    matches!(
        (resource.group.as_str(), resource.kind.as_str()),
        (
            "apps",
            "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet"
        ) | ("batch", "Job" | "CronJob")
    )
}

fn built_in(group: &str, plural: &str, kind: &str) -> ResourceType {
    ResourceType {
        group: group.into(),
        version: "v1".into(),
        plural: plural.into(),
        kind: kind.into(),
        namespaced: true,
        ..Default::default()
    }
}

/// The controller reference's UID, when it names `kind`.
fn controller_uid<'a>(object: &'a Value, kind: &str) -> Option<&'a str> {
    object
        .pointer("/metadata/ownerReferences")?
        .as_array()?
        .iter()
        .find(|owner| owner["controller"] == true)
        .filter(|owner| owner["kind"] == kind)
        .and_then(|owner| owner["uid"].as_str())
}

fn uid(object: &Value) -> Option<&str> {
    object
        .pointer("/metadata/uid")
        .and_then(Value::as_str)
        .filter(|uid| !uid.is_empty())
}

fn created(object: &Value) -> Option<k8s_openapi::jiff::Timestamp> {
    object
        .pointer("/metadata/creationTimestamp")
        .and_then(Value::as_str)
        .and_then(|t| t.parse().ok())
}

/// An Event's latest observation, as the inspector reads it.
pub(crate) fn event_seen(event: &Value) -> Option<k8s_openapi::jiff::Timestamp> {
    [
        "/series/lastObservedTime",
        "/lastTimestamp",
        "/eventTime",
        "/firstTimestamp",
        "/metadata/creationTimestamp",
    ]
    .iter()
    .find_map(|pointer| {
        event
            .pointer(pointer)
            .and_then(Value::as_str)
            .and_then(|t| t.parse().ok())
    })
}

fn newest_first(events: &mut [Value]) {
    events.sort_by_key(|event| std::cmp::Reverse(event_seen(event)));
}

/// A workload's label selector as a list query; labels only narrow the list.
fn selector_labels(object: &Value) -> Result<String, Error> {
    let selector: k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector =
        serde_json::from_value(
            object
                .pointer("/spec/selector")
                .cloned()
                .unwrap_or(Value::Null),
        )
        .map_err(|_| err(ErrorKind::Validation, "The workload has no valid selector."))?;
    let selector: kube::core::Selector = selector
        .try_into()
        .map_err(|_| err(ErrorKind::Validation, "Invalid workload selector."))?;
    if selector.selects_all() {
        return Err(err(
            ErrorKind::Validation,
            "An empty selector owns nothing.",
        ));
    }
    Ok(selector.to_string())
}

/// Owned objects whose Events are read, and what could not be resolved.
#[derive(Default)]
struct Owned {
    sources: Vec<(&'static str, String)>,
    unread: Vec<&'static str>,
    sets: Option<(String, usize, usize)>,
    pods: (usize, usize),
}

impl Connection {
    /// The original UID's Events and, for a workload, its owned objects'
    /// Events, newest first. The original read failing fails the result; an
    /// owned read that fails is named in `unread` and the rest are kept.
    pub async fn object_events(&self, target: &ResourceTarget) -> Result<ObjectEvents, Error> {
        let object = self.resource_get(target).await?;
        let generation = target.stamp.generation;
        let namespace = target.namespace.as_deref();
        let mut objects = self.uid_events(namespace, &target.uid, generation).await?;
        let mut owned = Owned::default();
        let mut truncated = false;
        if owns_event_sources(&target.resource)
            && let Some(namespace) = namespace
        {
            owned = self.owned_sources(target, namespace, &object).await?;
            // Collected first: a lazily mapped stream of borrowing futures is
            // not provably Send to the spawning callers.
            let reads: Vec<_> = owned
                .sources
                .iter()
                .map(|(kind, uid)| async move {
                    (
                        *kind,
                        self.uid_events(Some(namespace), uid, generation).await,
                    )
                })
                .collect();
            let mut reads = stream::iter(reads).buffer_unordered(OWNED_READS);
            while let Some((kind, read)) = reads.next().await {
                match read {
                    Ok(events) => {
                        objects.extend(events);
                        if objects.len() > 2 * MAX_MERGED_EVENTS {
                            newest_first(&mut objects);
                            objects.truncate(MAX_MERGED_EVENTS);
                            truncated = true;
                        }
                    }
                    Err(error) if error.kind == ErrorKind::Cancelled => return Err(error),
                    Err(_) => {
                        if !owned.unread.contains(&kind) {
                            owned.unread.push(kind);
                        }
                    }
                }
            }
        }
        newest_first(&mut objects);
        if objects.len() > MAX_MERGED_EVENTS {
            objects.truncate(MAX_MERGED_EVENTS);
            truncated = true;
        }
        // Chain order: sets before Pods.
        owned.unread.sort_by_key(|kind| *kind == "Pod");
        Ok(ObjectEvents {
            stamp: self.stamp(generation),
            objects,
            unread: owned.unread.iter().map(|kind| (*kind).into()).collect(),
            sets: owned.sets,
            pods: owned.pods,
            truncated,
        })
    }

    /// One UID's Events; the field selector only narrows, the UID decides.
    async fn uid_events(
        &self,
        namespace: Option<&str>,
        uid: &str,
        generation: u64,
    ) -> Result<Vec<Value>, Error> {
        let resource = built_in("", "events", "Event");
        let query = ResourceQuery {
            fields: format!("involvedObject.uid={uid}"),
            ..Default::default()
        };
        let mut result = self
            .resource_list(&resource, namespace, &query, generation)
            .await?;
        result
            .objects
            .retain(|o| o.pointer("/involvedObject/uid").and_then(Value::as_str) == Some(uid));
        Ok(result.objects)
    }

    async fn owned_list(
        &self,
        resource: &ResourceType,
        namespace: &str,
        labels: String,
        generation: u64,
    ) -> Result<Vec<Value>, Error> {
        let query = ResourceQuery {
            labels,
            ..Default::default()
        };
        Ok(self
            .resource_list(resource, Some(namespace), &query, generation)
            .await?
            .objects)
    }

    /// The bounded owned set: at most `MAX_OWNED_SETS` ReplicaSets or Jobs
    /// and `MAX_OWNED_PODS` Pods, each controlled by its owner's UID.
    async fn owned_sources(
        &self,
        target: &ResourceTarget,
        namespace: &str,
        object: &Value,
    ) -> Result<Owned, Error> {
        let generation = target.stamp.generation;
        let pods_type = built_in("", "pods", "Pod");
        let mut owned = Owned::default();
        let cancelled = |error: &Error| error.kind == ErrorKind::Cancelled;
        // The set kind (ReplicaSet or Job) and its owned, bounded members.
        let set_kind = match target.resource.kind.as_str() {
            "Deployment" => Some(("apps", "replicasets", "ReplicaSet")),
            "CronJob" => Some(("batch", "jobs", "Job")),
            _ => None,
        };
        let mut owners: Vec<(String, String)> = Vec::new();
        if let Some((group, plural, kind)) = set_kind {
            // A CronJob has no selector; its Jobs are listed and kept by UID.
            let labels = if kind == "Job" {
                Ok(String::new())
            } else {
                selector_labels(object)
            };
            let listed = match labels {
                Ok(labels) => {
                    self.owned_list(
                        &built_in(group, plural, kind),
                        namespace,
                        labels,
                        generation,
                    )
                    .await
                }
                Err(error) => Err(error),
            };
            let mut sets = match listed {
                Ok(sets) => sets,
                Err(error) if cancelled(&error) => return Err(error),
                Err(_) => {
                    owned.unread = vec![kind, "Pod"];
                    return Ok(owned);
                }
            };
            sets.retain(|set| {
                controller_uid(set, &target.resource.kind) == Some(target.uid.as_str())
                    && uid(set).is_some()
            });
            let number = |set: &Value, pointer: &str| set.pointer(pointer).and_then(Value::as_u64);
            sets.sort_by_key(|set| {
                let (ready, wanted) = if kind == "Job" {
                    (
                        number(set, "/status/ready").unwrap_or(0) > 0,
                        number(set, "/status/active").unwrap_or(0) > 0,
                    )
                } else {
                    (
                        number(set, "/status/readyReplicas").unwrap_or(0) > 0,
                        number(set, "/spec/replicas").unwrap_or(1) > 0,
                    )
                };
                std::cmp::Reverse((ready, wanted, created(set)))
            });
            let total = sets.len();
            sets.truncate(MAX_OWNED_SETS);
            owned.sets = Some((kind.into(), sets.len(), total));
            for set in &sets {
                let set_uid = uid(set).unwrap_or_default().to_owned();
                owned.sources.push((kind, set_uid.clone()));
                let labels = if kind == "Job" {
                    selector_labels(set).ok()
                } else {
                    None
                };
                owners.push((set_uid, labels.unwrap_or_default()));
            }
        } else {
            owners.push((target.uid.clone(), String::new()));
        }
        let pod_owner = set_kind.map_or(target.resource.kind.as_str(), |(_, _, kind)| kind);
        // Pods: one list by the workload's selector, or one per Job.
        let lists: Vec<Result<Vec<Value>, Error>> = if target.resource.kind == "CronJob" {
            let reads: Vec<_> = owners
                .iter()
                .map(|(_, labels)| {
                    let pods_type = &pods_type;
                    async move {
                        if labels.is_empty() {
                            return Err(err(ErrorKind::Validation, "A Job has no valid selector."));
                        }
                        self.owned_list(pods_type, namespace, labels.clone(), generation)
                            .await
                    }
                })
                .collect();
            stream::iter(reads)
                .buffer_unordered(OWNED_READS)
                .collect()
                .await
        } else if owners.is_empty() {
            Vec::new()
        } else {
            vec![match selector_labels(object) {
                Ok(labels) => {
                    self.owned_list(&pods_type, namespace, labels, generation)
                        .await
                }
                Err(error) => Err(error),
            }]
        };
        let mut pods = Vec::new();
        for list in lists {
            match list {
                Ok(list) => pods.extend(list),
                Err(error) if cancelled(&error) => return Err(error),
                Err(_) => {
                    if !owned.unread.contains(&"Pod") {
                        owned.unread.push("Pod");
                    }
                }
            }
        }
        let mut seen = BTreeSet::new();
        pods.retain(|pod| {
            uid(pod).is_some_and(|uid| seen.insert(uid.to_owned()))
                && controller_uid(pod, pod_owner)
                    .is_some_and(|owner| owners.iter().any(|(uid, _)| uid == owner))
        });
        pods.sort_by_key(|pod| std::cmp::Reverse(created(pod)));
        let total = pods.len();
        pods.truncate(MAX_OWNED_PODS);
        owned.pods = (pods.len(), total);
        owned.sources.extend(
            pods.iter()
                .filter_map(|pod| uid(pod).map(|uid| ("Pod", uid.to_owned()))),
        );
        Ok(owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    fn meta(name: &str, uid: &str, owner: Option<(&str, &str)>, created: &str) -> Value {
        let mut meta = json!({"name":name,"namespace":"test","uid":uid,"resourceVersion":"rv","labels":{"app":"web"},"creationTimestamp":created});
        if let Some((kind, owner)) = owner {
            meta["ownerReferences"] = json!([{"apiVersion":"apps/v1","kind":kind,"name":"owner","uid":owner,"controller":true}]);
        }
        meta
    }
    fn event(uid: &str, kind: &str, reason: &str, seen: &str) -> Value {
        json!({"apiVersion":"v1","kind":"Event","metadata":{"name":format!("{uid}.{reason}"),"namespace":"test","uid":format!("{uid}-{reason}"),"resourceVersion":"1"},
            "involvedObject":{"kind":kind,"name":uid,"namespace":"test","uid":uid},"type":"Warning","reason":reason,"lastTimestamp":seen})
    }
    fn listing(kind: &str, items: Vec<Value>) -> Value {
        json!({"apiVersion":"v1","kind":kind,"metadata":{"resourceVersion":"rv"},"items":items})
    }
    fn uid_of(query: &str) -> Option<String> {
        let decoded = query.replace("%3D", "=").replace("%2E", ".");
        decoded
            .split('&')
            .find_map(|pair| pair.strip_prefix("fieldSelector=involvedObject.uid="))
            .map(str::to_owned)
    }

    /// A fake API: objects by path, list items by path and Events by UID;
    /// `denied` UIDs answer 403. Every request is recorded.
    struct Api {
        objects: Vec<(String, Value)>,
        lists: Vec<(String, Vec<Value>)>,
        events: Vec<Value>,
        denied: Vec<String>,
    }
    fn serve(api: Api) -> (Connection, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        let conn = crate::tests::fake(move |request| {
            let path = request.uri().path().to_owned();
            let query = request.uri().query().unwrap_or_default().to_owned();
            record.lock().unwrap().push(format!("{path}?{query}"));
            let ok = |value: Value| (200, serde_json::to_vec(&value).unwrap());
            if path == "/api/v1/namespaces/test/events" {
                let uid = uid_of(&query).expect("events are read by involvedObject.uid");
                if api.denied.contains(&uid) {
                    return (
                        403,
                        serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403})).unwrap(),
                    );
                }
                return ok(listing(
                    "EventList",
                    api.events
                        .iter()
                        .filter(|e| e["involvedObject"]["uid"] == uid.as_str())
                        .cloned()
                        .collect(),
                ));
            }
            if let Some((_, object)) = api.objects.iter().find(|(p, _)| *p == path) {
                return ok(object.clone());
            }
            if let Some((_, items)) = api.lists.iter().find(|(p, _)| *p == path) {
                return ok(listing("List", items.clone()));
            }
            (
                404,
                serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404})).unwrap(),
            )
        });
        (conn, seen)
    }
    fn target(
        conn: &Connection,
        group: &str,
        plural: &str,
        kind: &str,
        name: &str,
        uid: &str,
    ) -> ResourceTarget {
        ResourceTarget {
            stamp: conn.stamp(3),
            resource: built_in(group, plural, kind),
            namespace: Some("test".into()),
            name: name.into(),
            uid: uid.into(),
        }
    }
    /// The UIDs whose Events were read, sorted; never an unfiltered list.
    fn event_reads(seen: &Mutex<Vec<String>>) -> Vec<String> {
        let mut uids: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.starts_with("/api/v1/namespaces/test/events?"))
            .map(|r| uid_of(r.split_once('?').unwrap().1).expect("a UID-filtered read"))
            .collect();
        uids.sort();
        uids
    }
    fn reasons(result: &ObjectEvents) -> Vec<String> {
        result
            .objects
            .iter()
            .map(|e| {
                format!(
                    "{} {}",
                    e["involvedObject"]["kind"].as_str().unwrap(),
                    e["reason"].as_str().unwrap()
                )
            })
            .collect()
    }
    fn deployment_target(conn: &Connection) -> ResourceTarget {
        target(conn, "apps", "deployments", "Deployment", "web", "web-uid")
    }

    fn deployment_api(denied: Vec<String>) -> Api {
        let rs = |name: &str, uid: &str, owner: &str, ready: u64| json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":meta(name,uid,Some(("Deployment",owner)),"2026-11-02T00:00:00Z"),"spec":{"replicas":1,"selector":{"matchLabels":{"app":"web"}}},"status":{"readyReplicas":ready}});
        let pod = |name: &str, uid: &str, owner: Option<&str>| json!({"apiVersion":"v1","kind":"Pod","metadata":meta(name,uid,owner.map(|o|("ReplicaSet",o)),"2026-11-03T00:00:00Z")});
        Api {
            objects: vec![(
                "/apis/apps/v1/namespaces/test/deployments/web".into(),
                json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":meta("web","web-uid",None,"2026-11-01T00:00:00Z"),"spec":{"selector":{"matchLabels":{"app":"web"}}}}),
            )],
            lists: vec![
                (
                    "/apis/apps/v1/namespaces/test/replicasets".into(),
                    vec![
                        rs("web-7d9", "rs-uid", "web-uid", 0),
                        rs("other-1", "foreign-rs", "other-uid", 1),
                    ],
                ),
                (
                    "/api/v1/namespaces/test/pods".into(),
                    vec![
                        pod("web-7d9-x2h8n", "pod-uid", Some("rs-uid")),
                        pod("stray", "stray-uid", None),
                        pod("other-1-a", "foreign-pod", Some("foreign-rs")),
                    ],
                ),
            ],
            events: vec![
                event(
                    "web-uid",
                    "Deployment",
                    "ScalingReplicaSet",
                    "2026-11-18T00:01:00Z",
                ),
                event(
                    "rs-uid",
                    "ReplicaSet",
                    "SuccessfulCreate",
                    "2026-11-18T00:02:00Z",
                ),
                event("pod-uid", "Pod", "BackOff", "2026-11-18T00:03:00Z"),
                event("stray-uid", "Pod", "Stray", "2026-11-18T00:04:00Z"),
                event(
                    "foreign-rs",
                    "ReplicaSet",
                    "Foreign",
                    "2026-11-18T00:05:00Z",
                ),
            ],
            denied,
        }
    }

    #[tokio::test]
    async fn deployment_events_merge_its_owned_replica_sets_and_pods_newest_first() {
        let (conn, seen) = serve(deployment_api(vec![]));
        let result = conn.object_events(&deployment_target(&conn)).await.unwrap();
        assert_eq!(result.stamp, conn.stamp(3));
        assert_eq!(
            reasons(&result),
            [
                "Pod BackOff",
                "ReplicaSet SuccessfulCreate",
                "Deployment ScalingReplicaSet"
            ]
        );
        assert_eq!(
            event_reads(&seen),
            ["pod-uid", "rs-uid", "web-uid"],
            "labels alone never qualify an object"
        );
        assert!(result.unread.is_empty());
        assert_eq!(result.notice(), "");
    }

    #[tokio::test]
    async fn a_denied_pod_events_read_keeps_the_rest_and_names_what_is_missing() {
        let (conn, _) = serve(deployment_api(vec!["pod-uid".into()]));
        let result = conn.object_events(&deployment_target(&conn)).await.unwrap();
        assert_eq!(
            reasons(&result),
            [
                "ReplicaSet SuccessfulCreate",
                "Deployment ScalingReplicaSet"
            ]
        );
        assert_eq!(result.unread, ["Pod"]);
        assert_eq!(result.notice(), "Some Pod events could not be read");
    }

    #[tokio::test]
    async fn the_original_events_read_failing_fails_the_section() {
        let (conn, _) = serve(deployment_api(vec!["web-uid".into()]));
        let error = conn
            .object_events(&deployment_target(&conn))
            .await
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Forbidden);
    }

    #[tokio::test]
    async fn owned_reads_are_bounded_to_eleven_sets_and_sixteen_pods() {
        let mut api = deployment_api(vec![]);
        api.lists = vec![
            (
                "/apis/apps/v1/namespaces/test/replicasets".into(),
                (0..12)
                    .map(|i| {
                        json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":meta(&format!("web-{i}"),&format!("rs-{i:02}"),Some(("Deployment","web-uid")),&format!("2026-11-{:02}T00:00:00Z",i+1)),"spec":{"replicas":0}})
                    })
                    .collect(),
            ),
            (
                "/api/v1/namespaces/test/pods".into(),
                (0..40)
                    .map(|i| {
                        json!({"apiVersion":"v1","kind":"Pod","metadata":meta(&format!("web-p{i}"),&format!("pod-{i:02}"),Some(("ReplicaSet",&format!("rs-{:02}",11-i%8))),&format!("2026-11-01T00:{i:02}:00Z"))})
                    })
                    .collect(),
            ),
        ];
        let (conn, seen) = serve(api);
        let result = conn.object_events(&deployment_target(&conn)).await.unwrap();
        let reads = event_reads(&seen);
        assert_eq!(reads.len(), 1 + MAX_OWNED_SETS + MAX_OWNED_PODS);
        // The newest ReplicaSets (rs-01..rs-11) and Pods (pod-24..pod-39).
        assert!(reads.contains(&"rs-11".to_owned()) && !reads.contains(&"rs-00".to_owned()));
        assert!(reads.contains(&"pod-39".to_owned()) && !reads.contains(&"pod-23".to_owned()));
        assert_eq!(
            result.notice(),
            "Events from the newest 11 of 12 ReplicaSets and 16 of 40 Pods"
        );
    }

    #[tokio::test]
    async fn cron_job_events_follow_its_jobs_to_their_pods() {
        let job = |name: &str, uid: &str, owner: &str| json!({"apiVersion":"batch/v1","kind":"Job","metadata":meta(name,uid,Some(("CronJob",owner)),"2026-11-02T00:00:00Z"),"spec":{"selector":{"matchLabels":{"batch.kubernetes.io/controller-uid":uid}}}});
        let api = Api {
            objects: vec![(
                "/apis/batch/v1/namespaces/test/cronjobs/nightly".into(),
                json!({"apiVersion":"batch/v1","kind":"CronJob","metadata":meta("nightly","cron-uid",None,"2026-11-01T00:00:00Z"),"spec":{"schedule":"@daily"}}),
            )],
            lists: vec![
                (
                    "/apis/batch/v1/namespaces/test/jobs".into(),
                    vec![
                        job("nightly-1", "job-uid", "cron-uid"),
                        job("other", "foreign-job", "other-cron"),
                    ],
                ),
                (
                    "/api/v1/namespaces/test/pods".into(),
                    vec![
                        json!({"apiVersion":"v1","kind":"Pod","metadata":meta("nightly-1-abc","job-pod",Some(("Job","job-uid")),"2026-11-03T00:00:00Z")}),
                    ],
                ),
            ],
            events: vec![
                event(
                    "cron-uid",
                    "CronJob",
                    "SuccessfulCreate",
                    "2026-11-18T00:01:00Z",
                ),
                event("job-uid", "Job", "Completed", "2026-11-18T00:02:00Z"),
                event("job-pod", "Pod", "Pulled", "2026-11-18T00:03:00Z"),
            ],
            denied: vec![],
        };
        let (conn, seen) = serve(api);
        let result = conn
            .object_events(&target(
                &conn, "batch", "cronjobs", "CronJob", "nightly", "cron-uid",
            ))
            .await
            .unwrap();
        assert_eq!(
            reasons(&result),
            ["Pod Pulled", "Job Completed", "CronJob SuccessfulCreate"]
        );
        assert_eq!(event_reads(&seen), ["cron-uid", "job-pod", "job-uid"]);
    }

    #[tokio::test]
    async fn a_service_reads_only_its_own_events() {
        let api = Api {
            objects: vec![(
                "/api/v1/namespaces/test/services/web".into(),
                json!({"apiVersion":"v1","kind":"Service","metadata":meta("web","svc-uid",None,"2026-11-01T00:00:00Z"),"spec":{"selector":{"app":"web"}}}),
            )],
            lists: vec![],
            events: vec![event(
                "svc-uid",
                "Service",
                "Updated",
                "2026-11-18T00:01:00Z",
            )],
            denied: vec![],
        };
        let (conn, seen) = serve(api);
        let result = conn
            .object_events(&target(&conn, "", "services", "Service", "web", "svc-uid"))
            .await
            .unwrap();
        assert_eq!(reasons(&result), ["Service Updated"]);
        assert_eq!(seen.lock().unwrap().len(), 2, "one GET and one events read");
        assert_eq!(result.notice(), "");
    }
}
