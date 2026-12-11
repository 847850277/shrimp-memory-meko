//! Outbound Streamable HTTP client only; this crate exposes no MCP endpoint.
use crate::config::Config;
use reqwest::{
    Client, Response,
    header::{HeaderMap, HeaderValue},
};
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Authentication,
    Quota,
    RateLimit,
    Transport,
    SessionExpired,
    Protocol,
    Remote,
}
#[derive(Debug, thiserror::Error)]
#[error("Meko {kind:?} failure ({code}); upstream bodies are omitted")]
pub struct McpError {
    pub kind: ErrorKind,
    pub code: String,
    pub retry_after: Option<Duration>,
}
impl McpError {
    fn new(kind: ErrorKind, code: impl Into<String>) -> Self {
        Self {
            kind,
            code: code.into(),
            retry_after: None,
        }
    }
    pub fn transient(&self) -> bool {
        matches!(
            self.kind,
            ErrorKind::RateLimit | ErrorKind::Transport | ErrorKind::SessionExpired
        )
    }
}
type Result<T> = std::result::Result<T, McpError>;
#[derive(Default)]
struct Session {
    ready: bool,
    id: Option<String>,
    version: String,
}
pub struct McpClient {
    http: Client,
    url: String,
    session: Mutex<Session>,
    next: AtomicU64,
    retry_base: Duration,
}
impl McpClient {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        let mut headers = HeaderMap::new();
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", config.meko_key))?;
        auth.set_sensitive(true);
        headers.insert("Authorization", auth);
        headers.insert(
            "Accept",
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        headers.insert(
            "User-Agent",
            HeaderValue::from_static("meko-mcp-installer/1.0 shrimp-memory-meko/0.1"),
        );
        Ok(Self {
            http: Client::builder()
                .default_headers(headers)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(config.timeout)
                .build()?,
            url: config.meko_url.clone(),
            session: Mutex::new(Session::default()),
            next: AtomicU64::new(1),
            retry_base: config.retry_base,
        })
    }
    async fn post(&self, session: &Session, body: Value) -> Result<Response> {
        let mut r = self.http.post(&self.url).json(&body);
        if let Some(id) = &session.id {
            r = r.header("Mcp-Session-Id", id);
        }
        if !session.version.is_empty() {
            r = r.header("MCP-Protocol-Version", &session.version);
        }
        let response = r
            .send()
            .await
            .map_err(|_| McpError::new(ErrorKind::Transport, "network_or_timeout"))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let kind = match status {
                401 | 403 => ErrorKind::Authentication,
                404 => ErrorKind::SessionExpired,
                429 => ErrorKind::RateLimit,
                500..=599 => ErrorKind::Transport,
                _ => ErrorKind::Remote,
            };
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|s| s.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .map(|s| Duration::from_secs(s.min(60)));
            return Err(McpError {
                kind,
                code: format!("http_{status}"),
                retry_after,
            });
        }
        Ok(response)
    }
    async fn initialize(&self, s: &mut Session) -> Result<()> {
        if s.ready {
            return Ok(());
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let r=self.post(s,json!({"jsonrpc":"2.0","id":id,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"shrimp-memory-meko","version":"0.1.0"}}})).await?;
        let session_id = r
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let result = read_response(r, id).await?;
        let version = result["protocolVersion"]
            .as_str()
            .ok_or_else(|| McpError::new(ErrorKind::Protocol, "missing_protocol_version"))?;
        if !["2025-03-26", "2025-06-18", "2025-11-25"].contains(&version) {
            return Err(McpError::new(
                ErrorKind::Protocol,
                "unsupported_protocol_version",
            ));
        }
        s.id = session_id;
        s.version = version.into();
        if let Err(e) = self
            .post(
                s,
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            )
            .await
        {
            *s = Session::default();
            return Err(e);
        }
        s.ready = true;
        Ok(())
    }
    /// `safe_retry` must be false for memory_add: reconciliation belongs to Store.
    pub async fn rpc(&self, method: &str, params: Value, safe_retry: bool) -> Result<Value> {
        let mut s = self.session.lock().await;
        for attempt in 0..3u32 {
            let result = async {
                self.initialize(&mut s).await?;
                let id = self.next.fetch_add(1, Ordering::Relaxed);
                let response = self
                    .post(
                        &s,
                        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
                    )
                    .await?;
                read_response(response, id).await
            }
            .await;
            match result {
                Ok(value) => return Ok(value),
                Err(error) => {
                    if error.kind == ErrorKind::SessionExpired {
                        *s = Session::default();
                    }
                    if !safe_retry || !error.transient() || attempt == 2 {
                        return Err(error);
                    }
                    tokio::time::sleep(
                        error
                            .retry_after
                            .unwrap_or(self.retry_base * (1 << attempt)),
                    )
                    .await;
                }
            }
        }
        unreachable!()
    }
    pub async fn call(&self, name: &str, args: Value, safe_retry: bool) -> Result<Value> {
        // Tool failures are part of the RPC result, not JSON-RPC errors.
        for attempt in 0..3u32 {
            let result = self
                .rpc(
                    "tools/call",
                    json!({"name":name,"arguments":args}),
                    safe_retry,
                )
                .await?;
            match unwrap_tool(result) {
                Ok(v) => return Ok(v),
                Err(e) if safe_retry && e.transient() && attempt < 2 => {
                    tokio::time::sleep(self.retry_base * (1 << attempt)).await
                }
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }
    pub async fn tools(&self) -> Result<Vec<Value>> {
        let mut tools = Vec::new();
        let mut cursor = None;
        for _ in 0..100 {
            let args = cursor
                .as_ref()
                .map(|c| json!({"cursor":c}))
                .unwrap_or(json!({}));
            let page = self.rpc("tools/list", args, true).await?;
            tools.extend(
                page["tools"]
                    .as_array()
                    .ok_or_else(|| McpError::new(ErrorKind::Protocol, "missing_tools"))?
                    .iter()
                    .cloned(),
            );
            match page["nextCursor"].as_str() {
                Some(c) => cursor = Some(c.to_owned()),
                None => return Ok(tools),
            }
        }
        Err(McpError::new(ErrorKind::Protocol, "tools_pagination_limit"))
    }
}
fn remote_error(v: &Value) -> McpError {
    let raw = v.to_string().to_lowercase();
    let (kind, code) = if raw.contains("free_tier_limit_reached") {
        (ErrorKind::Quota, "free_tier_limit_reached")
    } else if raw.contains("agent_id_mismatch") {
        (ErrorKind::Authentication, "agent_id_mismatch")
    } else if raw.contains("access_denied") || raw.contains("unauthorized") {
        (ErrorKind::Authentication, "access_denied")
    } else if raw.contains("rate_limit") || raw.contains("too many requests") {
        (ErrorKind::RateLimit, "rate_limit")
    } else {
        (ErrorKind::Remote, "tool_or_rpc_error")
    };
    McpError::new(kind, code)
}
fn rpc_result(v: Value, id: u64) -> Result<Value> {
    if v["jsonrpc"] != "2.0" || v["id"] != id {
        return Err(McpError::new(ErrorKind::Protocol, "rpc_id_mismatch"));
    }
    if let Some(e) = v.get("error") {
        return Err(remote_error(e));
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| McpError::new(ErrorKind::Protocol, "missing_rpc_result"))
}
async fn read_response(mut r: Response, id: u64) -> Result<Value> {
    let sse = r
        .headers()
        .get("content-type")
        .and_then(|x| x.to_str().ok())
        .is_some_and(|s| s.starts_with("text/event-stream"));
    let mut bytes = Vec::new();
    let mut total = 0;
    while let Some(chunk) = r
        .chunk()
        .await
        .map_err(|_| McpError::new(ErrorKind::Transport, "response_timeout"))?
    {
        total += chunk.len();
        if total > 16 * 1024 * 1024 {
            return Err(McpError::new(ErrorKind::Protocol, "response_too_large"));
        }
        bytes.extend_from_slice(&chunk);
        if sse {
            // Parse complete events without waiting for the server to close a persistent stream.
            loop {
                let end = bytes
                    .windows(2)
                    .position(|w| w == b"\n\n")
                    .map(|p| (p, 2))
                    .or_else(|| {
                        bytes
                            .windows(4)
                            .position(|w| w == b"\r\n\r\n")
                            .map(|p| (p, 4))
                    });
                let Some((end, delim)) = end else {
                    break;
                };
                let event = String::from_utf8(bytes.drain(..end + delim).collect())
                    .map_err(|_| McpError::new(ErrorKind::Protocol, "invalid_utf8"))?;
                let data = event
                    .lines()
                    .filter_map(|s| s.strip_prefix("data:").map(str::trim_start))
                    .collect::<Vec<_>>()
                    .join("\n");
                if data.is_empty() {
                    continue;
                }
                let v: Value = serde_json::from_str(&data)
                    .map_err(|_| McpError::new(ErrorKind::Protocol, "invalid_sse_json"))?;
                if v["id"] == id {
                    return rpc_result(v, id);
                }
            }
        }
    }
    if sse {
        return Err(McpError::new(
            ErrorKind::Transport,
            "sse_ended_without_result",
        ));
    }
    rpc_result(
        serde_json::from_slice(&bytes)
            .map_err(|_| McpError::new(ErrorKind::Protocol, "invalid_json"))?,
        id,
    )
}
fn unwrap_tool(v: Value) -> Result<Value> {
    if v["isError"] == true {
        return Err(remote_error(&v));
    }
    let result = if let Some(s) = v.get("structuredContent") {
        s.clone()
    } else {
        let texts = v["content"]
            .as_array()
            .ok_or_else(|| McpError::new(ErrorKind::Protocol, "missing_tool_content"))?
            .iter()
            .filter(|v| v["type"] == "text")
            .filter_map(|v| v["text"].as_str())
            .collect::<Vec<_>>();
        if texts.len() != 1 {
            return Err(McpError::new(
                ErrorKind::Protocol,
                "expected_one_json_text_block",
            ));
        }
        serde_json::from_str(texts[0])
            .map_err(|_| McpError::new(ErrorKind::Protocol, "invalid_tool_json"))?
    };
    if result.get("error").is_some_and(|v| !v.is_null())
        || result["success"] == false
        || result
            .get("detail")
            .is_some_and(|v| v.is_object() || v.is_string())
    {
        return Err(remote_error(&result));
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn errors_are_not_empty_results() {
        for e in [
            json!({"isError":true,"content":[]}),
            json!({"structuredContent":{"error":"free_tier_limit_reached"}}),
            json!({"structuredContent":{"detail":{"error":"denied"}}}),
        ] {
            assert!(unwrap_tool(e).is_err());
        }
    }
    #[test]
    fn supports_content_and_structured_results() {
        assert_eq!(
            unwrap_tool(json!({"content":[{"type":"text","text":"{\"results\":[]}"}]})).unwrap(),
            json!({"results":[]})
        );
        assert_eq!(
            unwrap_tool(json!({"structuredContent":{"total_pages":0}})).unwrap()["total_pages"],
            0
        );
    }
}
