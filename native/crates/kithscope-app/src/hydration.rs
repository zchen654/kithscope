//! Explicit full-object hydration experiment. No kubeconfig, cluster, credentials or UI access.
use k8s_openapi::api::core::v1::Pod;
use kube::{
    Api, Client, Config,
    api::{ListParams, ObjectList},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const PODS: usize = 10_000;
const NAMESPACES: usize = 500;
const CPU_SAMPLES: usize = 5;
const REQUEST_SAMPLES: usize = 10;
const NORMAL_ANNOTATION: usize = 1024;
const LARGE_ANNOTATION: usize = 1024 * 1024;
const LARGE_EVERY: usize = 2500;

type ExperimentResult<T> = Result<T, Box<dyn std::error::Error>>;

fn fixture(count: usize) -> Value {
    let items: Vec<_> = (0..count).map(|i| {
        let failing = i % 40 == 0;
        let annotation_bytes = if i % LARGE_EVERY == 0 { LARGE_ANNOTATION } else { NORMAL_ANNOTATION };
        let current = if failing { json!({"waiting":{"reason":"CrashLoopBackOff","message":"Synthetic application startup failure"}}) }
                      else { json!({"running":{"startedAt":"2026-11-01T10:00:00Z"}}) };
        json!({
            "apiVersion":"v1", "kind":"Pod",
            "metadata":{
                "name":format!("checkout-api-{i:06}-a7f9c"), "namespace":format!("team-{:04}", i % NAMESPACES),
                "uid":format!("hydration-fixture-uid-{i:08}"), "resourceVersion":(100_000+i).to_string(),
                "creationTimestamp":"2026-11-01T09:59:00Z",
                "labels":{"app.kubernetes.io/name":"checkout-api","app.kubernetes.io/part-of":"payments","fixture":"true"},
                "annotations":{"kithscope.dev/synthetic-payload":"x".repeat(annotation_bytes),"kithscope.dev/scenario":"generated-feasibility-data"},
                "ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":format!("checkout-api-rs-{}",i/100),"uid":format!("fixture-owner-{}",i/100),"controller":true,"blockOwnerDeletion":true}],
                "managedFields":[{"manager":"fixture-controller","operation":"Update","apiVersion":"v1","time":"2026-11-01T09:59:00Z","fieldsType":"FieldsV1","fieldsV1":{"f:metadata":{"f:labels":{}}}}]
            },
            "spec":{
                "nodeName":format!("worker-{:02}",i%20), "restartPolicy":"Always", "serviceAccountName":"checkout-api",
                "volumes":[{"name":"scratch","emptyDir":{}}],
                "initContainers":[{"name":"migrate","image":"example.invalid/migrate:fixture","command":["/fixture-migrate"],"resources":{"requests":{"cpu":"10m","memory":"16Mi"},"limits":{"cpu":"100m","memory":"64Mi"}}}],
                "containers":[
                    {"name":"app","image":"example.invalid/checkout:fixture","ports":[{"name":"http","containerPort":8080}],"env":[{"name":"FIXTURE_ONLY","value":"true"}],"volumeMounts":[{"name":"scratch","mountPath":"/scratch"}],"readinessProbe":{"httpGet":{"path":"/ready","port":"http"},"periodSeconds":5},"resources":{"requests":{"cpu":"100m","memory":"64Mi"},"limits":{"cpu":"500m","memory":"256Mi"}}},
                    {"name":"sidecar","image":"example.invalid/sidecar:fixture","resources":{"requests":{"cpu":"10m","memory":"16Mi"},"limits":{"cpu":"100m","memory":"64Mi"}}}
                ]
            },
            "status":{
                "phase":"Running", "startTime":"2026-11-01T09:59:01Z", "podIP":format!("10.20.{}.{}",(i/250)%250,i%250+1),
                "conditions":[
                    {"type":"PodScheduled","status":"True","lastTransitionTime":"2026-11-01T09:59:01Z"},
                    {"type":"Initialized","status":"True","lastTransitionTime":"2026-11-01T10:00:00Z"},
                    {"type":"Ready","status":if failing {"False"}else{"True"},"reason":if failing {"ContainersNotReady"}else{"ContainersReady"},"lastTransitionTime":"2026-11-01T10:00:00Z"}
                ],
                "initContainerStatuses":[{"name":"migrate","image":"example.invalid/migrate:fixture","imageID":"fixture://migrate","ready":false,"restartCount":0,"state":{"terminated":{"exitCode":0,"reason":"Completed","startedAt":"2026-11-01T09:59:02Z","finishedAt":"2026-11-01T10:00:00Z"}}}],
                "containerStatuses":[
                    {"name":"app","image":"example.invalid/checkout:fixture","imageID":"fixture://checkout","ready":!failing,"restartCount":if failing {12}else{0},"started":!failing,"state":current,"lastState":if failing {json!({"terminated":{"exitCode":1,"reason":"Error","startedAt":"2026-11-01T10:00:00Z","finishedAt":"2026-11-01T10:00:01Z"}})}else{json!({})}},
                    {"name":"sidecar","image":"example.invalid/sidecar:fixture","imageID":"fixture://sidecar","ready":true,"restartCount":0,"started":true,"state":{"running":{"startedAt":"2026-11-01T10:00:00Z"}}}
                ]
            }
        })
    }).collect();
    json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"fixture-list-rv-1"},"items":items})
}

/// A diagnostic projection of recorded metadata and container facts only.
/// It is not the production status normalizer and has no invented usage metrics.
#[derive(Debug)]
struct Row {
    uid: String,
    name: String,
    namespace: String,
    node: String,
    phase: String,
    ready_containers: usize,
    containers: usize,
    restarts: i32,
    owner_uid: Option<String>,
}
fn project(pods: Vec<Pod>) -> Result<Vec<Row>, String> {
    pods.into_iter()
        .map(|pod| {
            let status = pod.status.as_ref();
            let statuses = status.and_then(|s| s.container_statuses.as_ref());
            let ready_containers = statuses.map_or(0, |cs| cs.iter().filter(|c| c.ready).count());
            let restarts = statuses.map_or(0, |cs| cs.iter().map(|c| c.restart_count).sum());
            let containers = pod.spec.as_ref().map_or(0, |s| s.containers.len());
            let node = pod
                .spec
                .as_ref()
                .and_then(|s| s.node_name.clone())
                .unwrap_or_default();
            let phase = status.and_then(|s| s.phase.clone()).unwrap_or_default();
            let owner_uid = pod
                .metadata
                .owner_references
                .as_ref()
                .and_then(|o| o.first())
                .map(|o| o.uid.clone());
            Ok(Row {
                uid: pod.metadata.uid.ok_or("fixture missing UID")?,
                name: pod.metadata.name.ok_or("fixture missing name")?,
                namespace: pod.metadata.namespace.ok_or("fixture missing namespace")?,
                node,
                phase,
                ready_containers,
                containers,
                restarts,
                owner_uid,
            })
        })
        .collect()
}
fn validate(rows: &[Row], count: usize) -> Result<(), String> {
    if rows.len() != count {
        return Err(format!("expected {count} rows, got {}", rows.len()));
    }
    for (i, row) in rows.iter().enumerate() {
        if row.uid != format!("hydration-fixture-uid-{i:08}")
            || row.namespace != format!("team-{:04}", i % NAMESPACES)
            || row.name != format!("checkout-api-{i:06}-a7f9c")
            || row.node != format!("worker-{:02}", i % 20)
            || row.phase != "Running"
            || row.containers != 2
            || row.ready_containers != if i % 40 == 0 { 1 } else { 2 }
            || row.restarts != if i % 40 == 0 { 12 } else { 0 }
            || row.owner_uid.as_deref() != Some(format!("fixture-owner-{}", i / 100).as_str())
        {
            return Err(format!(
                "projection changed fixture identity/facts at row {i}"
            ));
        }
    }
    Ok(())
}
fn summary(raw: &[u128]) -> Value {
    let mut sorted = raw.to_vec();
    sorted.sort_unstable();
    json!({"unit":"nanoseconds","samples":raw.len(),"raw":raw,"median":sorted[(sorted.len()-1)/2],"p95":sorted[(sorted.len()*95).div_ceil(100)-1],"maximum":sorted.last()})
}

struct LocalServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    served: Arc<AtomicUsize>,
    thread: Option<std::thread::JoinHandle<Result<(), String>>>,
}
impl LocalServer {
    fn start(body: Arc<Vec<u8>>) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let served = Arc::new(AtomicUsize::new(0));
        let (thread_stop, thread_served) = (stop.clone(), served.clone());
        let thread = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        serve(stream, &body)?;
                        thread_served.fetch_add(1, Ordering::Release);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1))
                    }
                    Err(e) => return Err(e.to_string()),
                }
            }
            Ok(())
        });
        Ok(Self {
            address,
            stop,
            served,
            thread: Some(thread),
        })
    }
    fn finish(mut self) -> Result<usize, String> {
        self.stop.store(true, Ordering::Release);
        self.thread
            .take()
            .unwrap()
            .join()
            .map_err(|_| "hydration fixture server panicked".to_owned())??;
        Ok(self.served.load(Ordering::Acquire))
    }
}
impl Drop for LocalServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
fn serve(mut stream: TcpStream, body: &[u8]) -> Result<(), String> {
    // macOS may inherit nonblocking mode from the accept socket. Large writes
    // need a blocking stream with explicit deadlines, not an early WouldBlock.
    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(15)))
        .map_err(|e| e.to_string())?;
    let mut header = Vec::with_capacity(1024);
    while !header.windows(4).any(|w| w == b"\r\n\r\n") {
        if header.len() >= 8192 {
            return Err("fixture request headers exceed8KiB".into());
        }
        let mut chunk = [0; 512];
        let remaining = 8192 - header.len();
        let available = chunk.len().min(remaining);
        let n = stream
            .read(&mut chunk[..available])
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("fixture request ended before headers".into());
        }
        header.extend_from_slice(&chunk[..n]);
    }
    let first = std::str::from_utf8(&header)
        .map_err(|e| e.to_string())?
        .lines()
        .next()
        .unwrap_or_default();
    let mut fields = first.split_whitespace();
    if fields.next() != Some("GET")
        || !fields
            .next()
            .is_some_and(|p| p == "/api/v1/pods" || p.starts_with("/api/v1/pods?"))
    {
        return Err("unexpected fixture request".into());
    }
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).map_err(|e|e.to_string())?;
    stream.write_all(body).map_err(|e| e.to_string())
}

pub async fn run() -> ExperimentResult<()> {
    let generation = Instant::now();
    let encoded = Arc::new(serde_json::to_vec(&fixture(PODS))?);
    let generation_ns = generation.elapsed().as_nanos();
    let mut decode_ns = Vec::new();
    let mut projection_ns = Vec::new();
    let mut decode_project_ns = Vec::new();
    for _ in 0..CPU_SAMPLES {
        let begin = Instant::now();
        let parsed: ObjectList<Pod> = serde_json::from_slice(&encoded)?;
        let decoded = Instant::now();
        let projected = project(parsed.items)?;
        let finished = Instant::now();
        validate(&projected, PODS)?;
        decode_ns.push(decoded.duration_since(begin).as_nanos());
        projection_ns.push(finished.duration_since(decoded).as_nanos());
        decode_project_ns.push(finished.duration_since(begin).as_nanos());
    }
    let server = LocalServer::start(encoded.clone())?;
    let mut config = Config::new(format!("http://{}", server.address).parse()?);
    config.connect_timeout = Some(Duration::from_secs(3));
    config.read_timeout = Some(Duration::from_secs(15));
    let api: Api<Pod> = Api::all(Client::try_from(config)?);
    let mut request_ns = Vec::new();
    let mut request_projection_ns = Vec::new();
    let mut query_sort_ns = Vec::new();
    let mut matched = 0;
    for _ in 0..REQUEST_SAMPLES {
        let begin = Instant::now();
        let list = tokio::time::timeout(Duration::from_secs(20), api.list(&ListParams::default()))
            .await??;
        let received = Instant::now();
        if list.metadata.resource_version.as_deref() != Some("fixture-list-rv-1") {
            return Err("fixture resourceVersion was lost".into());
        }
        let rows = project(list.items)?;
        let projected = Instant::now();
        validate(&rows, PODS)?;
        request_ns.push(received.duration_since(begin).as_nanos());
        request_projection_ns.push(projected.duration_since(begin).as_nanos());
        let query_start = Instant::now();
        let mut indices: Vec<_> = rows
            .iter()
            .enumerate()
            .filter(|(_, p)| p.namespace == "team-0000")
            .map(|(i, _)| i)
            .collect();
        indices.sort_unstable_by(|&a, &b| rows[a].name.cmp(&rows[b].name));
        query_sort_ns.push(query_start.elapsed().as_nanos());
        matched = indices.len();
        std::hint::black_box(indices);
    }
    let served = server.finish()?;
    if served != REQUEST_SAMPLES || matched != PODS / NAMESPACES {
        return Err("hydration fixture request/projection validation failed".into());
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "schema":1,"measurement_scope":"full typed Kubernetes PodList decode and diagnostic compact projection; no native UI publication",
            "fixture":{"pods":PODS,"namespaces":NAMESPACES,"serialized_bytes":encoded.len(),"generation_ns":generation_ns,
                "annotation_distribution":{"normal_bytes":NORMAL_ANNOTATION,"normal_count":PODS-PODS.div_ceil(LARGE_EVERY),"large_bytes":LARGE_ANNOTATION,"large_count":PODS.div_ceil(LARGE_EVERY)},
                "app_containers_per_pod":2,"init_containers_per_pod":1,"failed_app_container_count":PODS.div_ceil(40),
                "fields":["labels","annotations","ownerReferences","managedFields","conditions","container states and last termination","resource requests and limits"]},
            "cpu_decode":summary(&decode_ns),"cpu_projection_and_full_object_drop":summary(&projection_ns),"cpu_decode_and_projection":summary(&decode_project_ns),
            "loopback_list_request_and_decode":summary(&request_ns),"loopback_list_decode_projection_and_drop":summary(&request_projection_ns),
            "compact_namespace_filter_and_name_sort":summary(&query_sort_ns),
            "validation":{"served_requests":served,"projected_rows_each_request":PODS,"namespace_filter_matches":matched,"all_row_identities_and_container_facts_checked":true,"list_resource_version_preserved":true},
            "limitations":["Generated full-shaped objects, not production cluster data","HTTP loopback only; no TLS handshake/authentication/credential helper","No kubeconfig is loaded","Single complete response; no pagination, watch, reconnect, concurrent updates or network RTT profile","Fixture bytes/generation are outside request timing","Process memory peak is not measured by these CPU samples","Diagnostic projection is not the production Pod status/attention normalizer","No NSH publication, presented frame, input, IME or accessibility timing","Five CPU samples and ten local requests are small feasibility samples, not release latency acceptance"]
        }))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_fixture_retains_large_fields_and_container_facts_through_typed_decode() {
        let bytes = serde_json::to_vec(&fixture(41)).unwrap();
        let list: ObjectList<Pod> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            list.items[0].metadata.annotations.as_ref().unwrap()["kithscope.dev/synthetic-payload"]
                .len(),
            LARGE_ANNOTATION
        );
        assert_eq!(
            list.items[1].metadata.annotations.as_ref().unwrap()["kithscope.dev/synthetic-payload"]
                .len(),
            NORMAL_ANNOTATION
        );
        let failed = &list.items[0];
        assert_eq!(
            failed
                .spec
                .as_ref()
                .unwrap()
                .init_containers
                .as_ref()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            failed
                .status
                .as_ref()
                .unwrap()
                .container_statuses
                .as_ref()
                .unwrap()[0]
                .last_state
                .as_ref()
                .unwrap()
                .terminated
                .as_ref()
                .unwrap()
                .exit_code,
            1
        );
        let rows = project(list.items).unwrap();
        validate(&rows, 41).unwrap();
        assert_eq!(rows[0].ready_containers, 1);
        assert_eq!(rows[1].ready_containers, 2);
        assert_eq!(rows[0].restarts, 12);
    }
}
