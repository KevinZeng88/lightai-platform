use crate::collector::registry::RegistryEntry;
use crate::models::{
    AgentRuntimeConfigFetchResponse, AgentTaskPollRequest, AgentTaskPollResponse,
    AgentTaskResultRequest, HeartbeatRequest, HeartbeatResponse, RegisterRequest, RegisterResponse,
};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::error::Error as StdError;
use std::io::BufReader;
use std::path::{Path, PathBuf};

/// Structured error for collector registry fetch.
#[derive(Debug)]
pub enum RegistryFetchError {
    /// Network or deserialization error.
    FetchFailed(String),
    /// Agent token invalid / not registered.
    Unauthorized,
    /// Token valid but insufficient permissions.
    Forbidden,
    /// Server returned a non-2xx status code.
    ServerError(u16),
}

impl std::fmt::Display for RegistryFetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FetchFailed(msg) => write!(f, "registry fetch failed: {msg}"),
            Self::Unauthorized => write!(f, "registry fetch unauthorized — agent token invalid"),
            Self::Forbidden => write!(f, "registry fetch forbidden"),
            Self::ServerError(code) => write!(f, "registry fetch server error (HTTP {code})"),
        }
    }
}

#[derive(Clone)]
pub struct ServerClient {
    base_url: String,
    client: reqwest::Client,
    tls_diagnostics: TlsClientDiagnostics,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TlsClientDiagnostics {
    pub resolved_ca_cert_path: Option<PathBuf>,
    pub ca_cert_sha256: Option<String>,
}

#[derive(Debug)]
struct HttpRequestError {
    method: &'static str,
    endpoint: String,
    status: Option<reqwest::StatusCode>,
    response_summary: Option<String>,
    source: Option<reqwest::Error>,
}

impl std::fmt::Display for HttpRequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "HTTP request failed method={} endpoint={}",
            self.method, self.endpoint
        )?;
        if let Some(status) = self.status {
            write!(f, " status={}", status.as_u16())?;
        }
        if let Some(summary) = &self.response_summary {
            write!(f, " response_summary={summary}")?;
        }
        if let Some(source) = &self.source {
            write!(f, " error_kind={}", reqwest_error_kind(source))?;
            for cause in error_chain(source) {
                write!(f, " cause={cause}")?;
            }
        }
        Ok(())
    }
}

impl StdError for HttpRequestError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source.as_ref().map(|error| error as _)
    }
}

impl ServerClient {
    pub fn new(
        base_url: String,
        ca_cert_path: Option<&str>,
        insecure_skip_tls_verify: bool,
    ) -> anyhow::Result<Self> {
        let mut client = reqwest::Client::builder();
        let tls_diagnostics;

        if insecure_skip_tls_verify {
            client = client.danger_accept_invalid_certs(true);
            tls_diagnostics = TlsClientDiagnostics::default();
        } else if let Some(path) = ca_cert_path {
            let (cert_pem, diagnostics) = load_ca_certificate(path)?;
            let cert = reqwest::tls::Certificate::from_pem(&cert_pem)?;
            client = client.add_root_certificate(cert);
            tls_diagnostics = diagnostics;
        } else {
            anyhow::bail!("TLS verification requires ca_cert_path or insecure_skip_tls_verify. Configure [server].ca_cert_path in agent.toml.");
        }

        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            client: client.build()?,
            tls_diagnostics,
        })
    }

    pub fn inspect_tls_config(
        ca_cert_path: Option<&str>,
        insecure_skip_tls_verify: bool,
    ) -> anyhow::Result<TlsClientDiagnostics> {
        if insecure_skip_tls_verify {
            return Ok(TlsClientDiagnostics::default());
        }
        let Some(path) = ca_cert_path else {
            anyhow::bail!("TLS verification requires ca_cert_path or insecure_skip_tls_verify. Configure [server].ca_cert_path in agent.toml.");
        };
        load_ca_certificate(path).map(|(_, diagnostics)| diagnostics)
    }

    pub fn tls_diagnostics(&self) -> &TlsClientDiagnostics {
        &self.tls_diagnostics
    }

    #[cfg(test)]
    fn new_for_test(base_url: String) -> Self {
        Self {
            base_url,
            client: reqwest::Client::new(),
            tls_diagnostics: TlsClientDiagnostics::default(),
        }
    }

    pub async fn register(&self, request: &RegisterRequest) -> anyhow::Result<RegisterResponse> {
        self.send_json(
            "POST",
            "/api/agent/register",
            self.client
                .post(format!("{}/api/agent/register", self.base_url))
                .json(request),
        )
        .await
    }

    /// Fetch the collector registry from Server, authenticated by agent token.
    /// Returns a structured error for each failure mode so callers can distinguish
    /// "fetch failed" from "registry empty".
    pub async fn fetch_collector_registry(
        &self,
        token: &str,
    ) -> Result<Vec<RegistryEntry>, RegistryFetchError> {
        let response = self
            .send(
                "GET",
                "/api/agent/collector-registry",
                self.client
                    .get(format!("{}/api/agent/collector-registry", self.base_url))
                    .bearer_auth(token),
            )
            .await
            .map_err(|error| {
                if error_has_status(&error, reqwest::StatusCode::UNAUTHORIZED) {
                    RegistryFetchError::Unauthorized
                } else if error_has_status(&error, reqwest::StatusCode::FORBIDDEN) {
                    RegistryFetchError::Forbidden
                } else if let Some(status) = http_error_status(&error) {
                    RegistryFetchError::ServerError(status.as_u16())
                } else {
                    RegistryFetchError::FetchFailed(format!("{error:#}"))
                }
            })?;

        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(RegistryFetchError::Unauthorized);
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            return Err(RegistryFetchError::Forbidden);
        }
        if !status.is_success() {
            return Err(RegistryFetchError::ServerError(status.as_u16()));
        }

        match response.json::<serde_json::Value>().await {
            Ok(payload) => {
                let entries: Vec<RegistryEntry> = payload
                    .get("collectors")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                Ok(entries)
            }
            Err(e) => Err(RegistryFetchError::FetchFailed(e.to_string())),
        }
    }

    pub async fn heartbeat(
        &self,
        token: &str,
        request: &HeartbeatRequest,
    ) -> anyhow::Result<HeartbeatResponse> {
        self.send_json(
            "POST",
            "/api/agent/heartbeat",
            self.client
                .post(format!("{}/api/agent/heartbeat", self.base_url))
                .bearer_auth(token)
                .json(request),
        )
        .await
    }

    pub async fn fetch_runtime_config(
        &self,
        token: &str,
        node_id: &str,
    ) -> anyhow::Result<AgentRuntimeConfigFetchResponse> {
        let endpoint = format!("/api/agent/runtime-config/{node_id}");
        self.send_json(
            "GET",
            &endpoint,
            self.client
                .get(format!("{}{}", self.base_url, endpoint))
                .bearer_auth(token),
        )
        .await
    }

    pub async fn poll_task(
        &self,
        token: &str,
        request: &AgentTaskPollRequest,
    ) -> anyhow::Result<AgentTaskPollResponse> {
        self.send_json(
            "POST",
            "/api/agent/tasks/poll",
            self.client
                .post(format!("{}/api/agent/tasks/poll", self.base_url))
                .bearer_auth(token)
                .json(request),
        )
        .await
    }

    pub async fn report_task_result(
        &self,
        token: &str,
        task_id: &str,
        request: &AgentTaskResultRequest,
    ) -> anyhow::Result<()> {
        let endpoint = format!("/api/agent/tasks/{task_id}/result");
        self.send(
            "POST",
            &endpoint,
            self.client
                .post(format!("{}{}", self.base_url, endpoint))
                .bearer_auth(token)
                .json(request),
        )
        .await?;
        Ok(())
    }

    async fn send_json<T: DeserializeOwned>(
        &self,
        method: &'static str,
        endpoint: &str,
        request: reqwest::RequestBuilder,
    ) -> anyhow::Result<T> {
        let response = self.send(method, endpoint, request).await?;
        response.json().await.map_err(|error| {
            HttpRequestError {
                method,
                endpoint: endpoint.to_string(),
                status: None,
                response_summary: None,
                source: Some(error),
            }
            .into()
        })
    }

    async fn send(
        &self,
        method: &'static str,
        endpoint: &str,
        request: reqwest::RequestBuilder,
    ) -> anyhow::Result<reqwest::Response> {
        let response = request.send().await.map_err(|error| HttpRequestError {
            method,
            endpoint: endpoint.to_string(),
            status: error.status(),
            response_summary: None,
            source: Some(error),
        })?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = response.text().await.unwrap_or_default();
        Err(HttpRequestError {
            method,
            endpoint: endpoint.to_string(),
            status: Some(status),
            response_summary: Some(sanitize_response_summary(&body, 1000)),
            source: None,
        }
        .into())
    }
}

fn load_ca_certificate(path: &str) -> anyhow::Result<(Vec<u8>, TlsClientDiagnostics)> {
    let configured_path = Path::new(path);
    let resolved_path = configured_path.canonicalize().map_err(|error| {
        anyhow::anyhow!(
            "cannot resolve CA certificate path configured_path={} working_dir={} error={error}",
            configured_path.display(),
            std::env::current_dir()
                .map(|dir| dir.display().to_string())
                .unwrap_or_else(|_| "<unavailable>".to_string())
        )
    })?;
    let cert_pem = std::fs::read(&resolved_path).map_err(|error| {
        anyhow::anyhow!(
            "cannot read CA certificate resolved_ca_cert_path={} error={error}",
            resolved_path.display()
        )
    })?;
    let mut reader = BufReader::new(cert_pem.as_slice());
    let cert_der = rustls_pemfile::certs(&mut reader)
        .next()
        .transpose()
        .map_err(|error| {
            anyhow::anyhow!(
                "cannot parse CA certificate resolved_ca_cert_path={} error={error}",
                resolved_path.display()
            )
        })?
        .ok_or_else(|| {
            anyhow::anyhow!(
                "CA certificate contains no PEM certificate resolved_ca_cert_path={}",
                resolved_path.display()
            )
        })?;
    let ca_cert_sha256 = format!("{:x}", Sha256::digest(cert_der.as_ref()));
    Ok((
        cert_pem,
        TlsClientDiagnostics {
            resolved_ca_cert_path: Some(resolved_path),
            ca_cert_sha256: Some(ca_cert_sha256),
        },
    ))
}

pub(crate) fn error_has_status(error: &anyhow::Error, status: reqwest::StatusCode) -> bool {
    http_error_status(error).is_some_and(|actual| actual == status)
}

fn http_error_status(error: &anyhow::Error) -> Option<reqwest::StatusCode> {
    for cause in error.chain() {
        if let Some(error) = cause.downcast_ref::<HttpRequestError>() {
            if error.status.is_some() {
                return error.status;
            }
        }
        if let Some(error) = cause.downcast_ref::<reqwest::Error>() {
            if error.status().is_some() {
                return error.status();
            }
        }
    }
    None
}

fn reqwest_error_kind(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else if error.is_decode() {
        "decode"
    } else if error.is_request() {
        "request"
    } else {
        "unknown"
    }
}

fn error_chain(error: &(dyn StdError + 'static)) -> Vec<String> {
    let mut output = vec![error.to_string()];
    let mut current = error.source();
    while let Some(cause) = current {
        output.push(cause.to_string());
        current = cause.source();
    }
    output
}

fn sanitize_response_summary(body: &str, max_chars: usize) -> String {
    fn redact(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                map.retain(|key, _| {
                    let lower = key.to_ascii_lowercase();
                    ![
                        "token",
                        "api_key",
                        "apikey",
                        "password",
                        "secret",
                        "authorization",
                    ]
                    .iter()
                    .any(|needle| lower.contains(needle))
                });
                for value in map.values_mut() {
                    redact(value);
                }
            }
            serde_json::Value::Array(values) => values.iter_mut().for_each(redact),
            _ => {}
        }
    }

    let normalized = if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(body) {
        redact(&mut value);
        value.to_string()
    } else {
        crate::platform_log::sanitize(body).replace(['\r', '\n', '\t'], " ")
    };
    let mut output = normalized.chars().take(max_chars).collect::<String>();
    if normalized.chars().count() > max_chars {
        output.push_str(" [truncated]");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};
    use axum_server::tls_rustls::RustlsConfig;
    use lightai_server::cert::{generate_ca, generate_server_cert};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tracing_subscriber::prelude::*;

    async fn one_response_server(status: &str, body: &str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let status = status.to_string();
        let body = body.to_string();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn poll_task_error_contains_status_endpoint_and_response_summary() {
        let base_url = one_response_server(
            "500 Internal Server Error",
            r#"{"message":"database temporarily unavailable","token":"must-not-leak"}"#,
        )
        .await;
        let client = ServerClient::new_for_test(base_url);

        let error = client
            .poll_task(
                "agent-secret",
                &AgentTaskPollRequest {
                    node_id: "node-1".to_string(),
                    current_config_version: 1,
                },
            )
            .await
            .unwrap_err();
        let message = format!("{error:#}");

        assert!(message.contains("method=POST"));
        assert!(message.contains("endpoint=/api/agent/tasks/poll"));
        assert!(message.contains("status=500"));
        assert!(message.contains("database temporarily unavailable"));
        assert!(!message.contains("must-not-leak"));
        assert!(!message.contains("agent-secret"));
    }

    #[tokio::test]
    async fn poll_task_unauthorized_remains_detectable() {
        let base_url =
            one_response_server("401 Unauthorized", r#"{"message":"invalid agent token"}"#).await;
        let client = ServerClient::new_for_test(base_url);

        let error = client
            .poll_task(
                "agent-secret",
                &AgentTaskPollRequest {
                    node_id: "node-1".to_string(),
                    current_config_version: 1,
                },
            )
            .await
            .unwrap_err();

        assert!(error_has_status(&error, reqwest::StatusCode::UNAUTHORIZED));
        assert!(format!("{error:#}").contains("status=401"));
    }

    #[tokio::test]
    async fn register_connection_error_contains_source_chain() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let client = ServerClient::new_for_test(format!("http://{address}"));
        let request = RegisterRequest {
            name: "node-1".to_string(),
            hostname: "node-1".to_string(),
            agent_version: "test".to_string(),
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
        };

        let error = client.register(&request).await.unwrap_err();
        let message = format!("{error:#}").to_ascii_lowercase();

        assert!(message.contains("endpoint=/api/agent/register"));
        assert!(message.contains("connection refused") || message.contains("connect"));

        let temp = tempfile::tempdir().unwrap();
        let policy = crate::platform_log::LogPolicy {
            log_dir: temp.path().to_string_lossy().into_owned(),
            log_file: "configured-agent.log".to_string(),
            ..crate::platform_log::LogPolicy::default()
        };
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(crate::platform_log::main_log_writer(policy)),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(error = %format!("{error:#}"), "register_failed");
        });
        let log = std::fs::read_to_string(temp.path().join("configured-agent.log")).unwrap();
        assert!(log.contains("register_failed"));
        assert!(log.contains("endpoint=/api/agent/register"));
        assert!(log.to_ascii_lowercase().contains("connect"));
    }

    #[tokio::test]
    async fn project_generated_ca_validates_with_agent_tls_client() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let temp = tempfile::tempdir().unwrap();
        let ca = generate_ca().unwrap();
        let server = generate_server_cert(
            &ca.ca_cert_pem,
            &ca.ca_key_pem,
            &["localhost".to_string()],
            &["127.0.0.1".to_string()],
        )
        .unwrap();
        let ca_path = temp.path().join("ca.crt");
        let cert_path = temp.path().join("server.crt");
        let key_path = temp.path().join("server.key");
        std::fs::write(&ca_path, &ca.ca_cert_pem).unwrap();
        std::fs::write(&cert_path, &server.cert_pem).unwrap();
        std::fs::write(&key_path, &server.key_pem).unwrap();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let tls_config = RustlsConfig::from_pem_file(&cert_path, &key_path)
            .await
            .unwrap();
        let server_task = tokio::spawn(async move {
            axum_server::from_tcp_rustls(listener, tls_config)
                .serve(
                    Router::new()
                        .route("/", get(|| async { "ok" }))
                        .into_make_service(),
                )
                .await
                .unwrap();
        });

        let client = ServerClient::new(
            format!("https://127.0.0.1:{}", address.port()),
            Some(ca_path.to_str().unwrap()),
            false,
        )
        .unwrap();
        let diagnostics = client.tls_diagnostics();
        assert_eq!(
            diagnostics.resolved_ca_cert_path.as_deref(),
            Some(ca_path.canonicalize().unwrap().as_path())
        );
        assert_eq!(
            diagnostics.ca_cert_sha256.as_deref(),
            Some(ca.ca_fingerprint.as_str())
        );

        let response = client
            .client
            .get(format!("https://127.0.0.1:{}", address.port()))
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        server_task.abort();
    }

    #[test]
    fn relative_ca_path_resolves_against_process_working_directory() {
        let working_dir = std::env::current_dir().unwrap();
        let temp = tempfile::tempdir_in(&working_dir).unwrap();
        let ca = generate_ca().unwrap();
        let ca_path = temp.path().join("ca.crt");
        std::fs::write(&ca_path, &ca.ca_cert_pem).unwrap();
        let relative_path = ca_path.strip_prefix(&working_dir).unwrap();

        let diagnostics =
            ServerClient::inspect_tls_config(Some(relative_path.to_str().unwrap()), false).unwrap();

        assert_eq!(
            diagnostics.resolved_ca_cert_path.as_deref(),
            Some(ca_path.canonicalize().unwrap().as_path())
        );
        assert_eq!(
            diagnostics.ca_cert_sha256.as_deref(),
            Some(ca.ca_fingerprint.as_str())
        );
    }
}
