//! Test-only one-shot HTTP server for chat-completions calls.
//!
//! It listens on `127.0.0.1:0`, accepts one connection, checks the request
//! line and the `Authorization` header, and sends one fixed response.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::JoinHandle;

/// Start a server that answers one `POST /v1/chat/completions` with
/// `status` (for example `"200 OK"`) and `body`.
///
/// `expected_auth` is the full `Authorization` value, for example
/// `Some("Bearer fake-test-key")`. `None` asserts that the request has no
/// `Authorization` header. Returns the base URL (`http://127.0.0.1:<port>/v1`)
/// and the server task; await the task so its assertions fail the test.
pub(crate) async fn serve_once(
    status: &str,
    body: &str,
    expected_auth: Option<&str>,
) -> (String, JoinHandle<()>) {
    let (base_url, task) = serve_once_capturing(status, body, expected_auth).await;
    let task = tokio::spawn(async move {
        task.await.unwrap();
    });
    (base_url, task)
}

/// [`serve_once`] that also returns the request body. Await the task with
/// [`finish_capturing`].
pub(crate) async fn serve_once_capturing(
    status: &str,
    body: &str,
    expected_auth: Option<&str>,
) -> (String, JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let expected_auth = expected_auth.map(|value| format!("authorization: {value}\r\n"));
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let (head, request_body) = read_request(&mut socket).await;
        let head = head.to_ascii_lowercase();
        assert!(head.starts_with("post /v1/chat/completions "), "{head}");
        match expected_auth {
            Some(line) => assert!(head.contains(&line.to_ascii_lowercase()), "{head}"),
            None => assert!(!head.contains("\r\nauthorization:"), "{head}"),
        }
        socket.write_all(response.as_bytes()).await.unwrap();
        request_body
    });
    (base_url, task)
}

/// Deadline for one mock exchange. A stuck connection fails the test.
pub(crate) const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Wait for the server task from [`serve_once`], at most [`DEADLINE`].
pub(crate) async fn finish(server: JoinHandle<()>) {
    tokio::time::timeout(DEADLINE, server)
        .await
        .expect("mock server did not finish in time")
        .unwrap();
}

/// Wait for the task from [`serve_once_capturing`], at most [`DEADLINE`];
/// returns the request body.
pub(crate) async fn finish_capturing(server: JoinHandle<String>) -> String {
    tokio::time::timeout(DEADLINE, server)
        .await
        .expect("mock server did not finish in time")
        .unwrap()
}

/// Read the request headers (up to 8 KiB), then a body of `Content-Length`
/// bytes. Returns `(head, body)`.
async fn read_request(socket: &mut tokio::net::TcpStream) -> (String, String) {
    let mut input = Vec::with_capacity(8192);
    let mut chunk = [0; 1024];
    let header_end = loop {
        if let Some(end) = input.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
        if input.len() >= 8192 {
            break input.len();
        }
        let size = socket.read(&mut chunk).await.unwrap();
        if size == 0 {
            break input.len();
        }
        input.extend_from_slice(&chunk[..size]);
    };
    let head = String::from_utf8_lossy(&input[..header_end]).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let mut body = input[header_end..].to_vec();
    while body.len() < length {
        let size = socket.read(&mut chunk).await.unwrap();
        if size == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..size]);
    }
    (head, String::from_utf8_lossy(&body).into_owned())
}
