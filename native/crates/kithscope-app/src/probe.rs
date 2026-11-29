use std::{
    io::{Read, Write},
    net::TcpListener,
    time::{Duration, Instant},
};

/// An explicit loopback fixture exercises kube client construction, request and typed decoding.
/// It never uses Config::infer/try_default or reads a kubeconfig.
pub async fn client_probe() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let server = std::thread::spawn(move || -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => return Err(e.to_string()),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .map_err(|e| e.to_string())?;
        let mut buf = [0u8; 8192];
        let _ = stream.read(&mut buf).map_err(|e| e.to_string())?;
        let body = r#"{"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"1"},"items":[{"apiVersion":"v1","kind":"Pod","metadata":{"name":"fixture-pod","namespace":"default","uid":"fixture-uid"},"spec":{"containers":[{"name":"app","image":"fixture:1"}]},"status":{"phase":"Running"}}]}"#;
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).map_err(|e|e.to_string())
    });
    let mut config = kube::Config::new(format!("http://{address}").parse()?);
    config.connect_timeout = Some(Duration::from_secs(2));
    config.read_timeout = Some(Duration::from_secs(3));
    let client = kube::Client::try_from(config)?;
    let pods: kube::Api<k8s_openapi::api::core::v1::Pod> = kube::Api::all(client);
    let list = pods.list(&kube::api::ListParams::default()).await?;
    assert_eq!(list.items[0].metadata.uid.as_deref(), Some("fixture-uid"));
    server.join().map_err(|_| "fixture server panicked")??;
    println!(
        "kube client + TLS connector construction + loopback PodList decode: PASS (HTTP fixture; no TLS handshake)"
    );
    Ok(())
}
