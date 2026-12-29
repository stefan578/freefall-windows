use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Request, Response, StatusCode, body::Incoming, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};

const MAX_BODY: usize = 262_144;
type Reply = Response<Full<Bytes>>;

pub fn run(address: SocketAddr, stop: Arc<AtomicBool>) -> Result<(), String> {
    if address.ip() != std::net::IpAddr::V4(Ipv4Addr::LOCALHOST) || address.port() == 0 {
        return Err("MCP HTTP requires 127.0.0.1:PORT with a nonzero port".into());
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(async move {
            let listener = tokio::net::TcpListener::bind(address)
                .await
                .map_err(|e| format!("MCP HTTP bind: {e}"))?;
            eprintln!("MCP HTTP listening at http://{address}/mcp");
            let slots = Arc::new(tokio::sync::Semaphore::new(8));
            while !stop.load(Ordering::Acquire) {
                let accepted =
                    match tokio::time::timeout(Duration::from_millis(100), listener.accept()).await
                    {
                        Ok(result) => result,
                        Err(_) => continue,
                    };
                let (stream, remote) = accepted.map_err(|e| e.to_string())?;
                if !remote.ip().is_loopback() {
                    continue;
                }
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                tokio::spawn(async move {
                    let _permit = permit;
                    let service = service_fn(move |request| handle(request, address));
                    let mut builder = hyper::server::conn::http1::Builder::new();
                    builder
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(5))
                        .keep_alive(false)
                        .max_buf_size(32 * 1024);
                    let connection = builder.serve_connection(TokioIo::new(stream), service);
                    let _ = tokio::time::timeout(Duration::from_secs(110), connection).await;
                });
            }
            Ok(())
        })
}

fn response(status: StatusCode, body: impl Into<Bytes>) -> Reply {
    Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Full::new(body.into()))
        .expect("fixed HTTP response headers are valid")
}

fn validate_headers<B>(request: &Request<B>, address: SocketAddr) -> Result<(), StatusCode> {
    let authority = request
        .headers()
        .get("host")
        .and_then(|s| s.to_str().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;
    if ![
        format!("127.0.0.1:{}", address.port()),
        format!("localhost:{}", address.port()),
    ]
    .iter()
    .any(|host| host.eq_ignore_ascii_case(authority))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if let Some(origin) = request.headers().get("origin") {
        let origin = origin.to_str().map_err(|_| StatusCode::FORBIDDEN)?;
        if ![
            format!("http://127.0.0.1:{}", address.port()),
            format!("http://localhost:{}", address.port()),
        ]
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(origin))
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if request.uri().path() != "/mcp" || request.uri().query().is_some() {
        return Err(StatusCode::NOT_FOUND);
    }
    if request.method() != hyper::Method::POST {
        return Err(StatusCode::METHOD_NOT_ALLOWED);
    }
    if request
        .headers()
        .get("content-type")
        .and_then(|s| s.to_str().ok())
        .is_none_or(|mime| mime.split(';').next().unwrap_or_default().trim() != "application/json")
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let accept = request
        .headers()
        .get("accept")
        .and_then(|s| s.to_str().ok())
        .unwrap_or_default();
    if !accept
        .split(',')
        .any(|s| s.trim().split(';').next() == Some("application/json"))
        || !accept
            .split(',')
            .any(|s| s.trim().split(';').next() == Some("text/event-stream"))
    {
        return Err(StatusCode::NOT_ACCEPTABLE);
    }
    if request
        .headers()
        .get("content-length")
        .and_then(|s| s.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|length| length > MAX_BODY as u64)
    {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(())
}

async fn handle(mut request: Request<Incoming>, address: SocketAddr) -> Result<Reply, Infallible> {
    if let Err(status) = validate_headers(&request, address) {
        return Ok(response(status, Bytes::new()));
    }
    let body = tokio::time::timeout(Duration::from_secs(10), async {
        let mut bytes = Vec::new();
        while let Some(frame) = request.body_mut().frame().await {
            let frame = frame.map_err(|_| StatusCode::BAD_REQUEST)?;
            if let Some(data) = frame.data_ref() {
                if bytes.len() + data.len() > MAX_BODY {
                    return Err(StatusCode::PAYLOAD_TOO_LARGE);
                }
                bytes.extend_from_slice(data);
            }
        }
        Ok(bytes)
    })
    .await;
    let body = match body {
        Ok(Ok(body)) => body,
        Ok(Err(status)) => return Ok(response(status, Bytes::new())),
        Err(_) => return Ok(response(StatusCode::REQUEST_TIMEOUT, Bytes::new())),
    };
    let result = tokio::task::spawn_blocking(move || dispatch(&body)).await;
    Ok(match result {
        Ok(Ok(Some(value))) => response(StatusCode::OK, value.to_string()),
        Ok(Ok(None)) => response(StatusCode::ACCEPTED, Bytes::new()),
        Ok(Err(error)) => response(StatusCode::BAD_REQUEST, json!({"error":error}).to_string()),
        Err(_) => response(StatusCode::INTERNAL_SERVER_ERROR, Bytes::new()),
    })
}

fn dispatch(body: &[u8]) -> Result<Option<Value>, String> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| "request body is not valid JSON")?;
    let batch = value.is_array();
    let requests = if let Some(batch) = value.as_array() {
        if batch.is_empty() || batch.len() > 64 {
            return Err("MCP batches contain 1 to 64 messages".into());
        }
        batch.clone()
    } else {
        vec![value]
    };
    let mut replies = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(90);
    for request in requests {
        let mut input = request.to_string();
        input.push('\n');
        let mut output = Vec::new();
        crate::mcp::serve(std::io::Cursor::new(input), &mut output, &mut |request| {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err("HTTP request time budget exhausted".into());
            }
            freefall_brain::control_call(request, remaining)
        })?;
        if !output.is_empty() {
            replies.push(
                serde_json::from_slice::<Value>(&output)
                    .map_err(|_| "MCP returned invalid JSON")?,
            );
        }
    }
    if replies.is_empty() {
        Ok(None)
    } else if batch {
        Ok(Some(Value::Array(replies)))
    } else {
        Ok(replies.pop())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rebinding_foreign_origin_and_unbounded_body_are_rejected() {
        let address = "127.0.0.1:8769".parse().unwrap();
        let request = |host: &str, origin: &str, size: &str| {
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("Host", host)
                .header("Origin", origin)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json, text/event-stream")
                .header("Content-Length", size)
                .body(())
                .unwrap()
        };
        assert!(
            validate_headers(
                &request("127.0.0.1:8769", "http://127.0.0.1:8769", "5"),
                address
            )
            .is_ok()
        );
        assert_eq!(
            validate_headers(
                &request("attacker.invalid:8769", "http://127.0.0.1:8769", "5"),
                address
            ),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            validate_headers(
                &request("127.0.0.1:8769", "https://attacker.invalid", "5"),
                address
            ),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            validate_headers(
                &request("127.0.0.1:8769", "http://127.0.0.1:8769", "9999999"),
                address
            ),
            Err(StatusCode::PAYLOAD_TOO_LARGE)
        );
    }
    #[test]
    fn http_notifications_are_accepted_and_batches_preserve_ids() {
        assert!(
            dispatch(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
                .unwrap()
                .is_none()
        );
        let answer=dispatch(br#"[{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}},{"jsonrpc":"2.0","id":2,"method":"tools/list"}]"#).unwrap().unwrap();
        assert_eq!(answer[0]["id"], 1);
        assert_eq!(answer[1]["result"]["tools"].as_array().unwrap().len(), 9);
    }
}
