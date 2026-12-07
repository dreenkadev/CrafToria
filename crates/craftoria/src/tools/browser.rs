use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use url::Url;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::envelope::EventEnvelope;
use crate::security::prompt_guard::contains_suspicious_override;
use crate::storage::insert_outbox_event;
use crate::storage::sqlite::Database;
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput};
use crate::tools::ssrf::SsrfPolicy;
use crate::tools::web::extract_html_title_and_text;

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Manages isolated headless browser sessions (`D6`), SSRF proxy enforcement, and screenshot artifacts (`G5`).
#[derive(Clone)]
pub struct BrowserManager {
    db: Database,
    ssrf: SsrfPolicy,
    driver_url: Option<String>,
    browser_binary: Option<String>,
    artifacts_dir: Option<PathBuf>,
    events: Option<crate::events::EventBus>,
    http: reqwest::Client,
    sessions: Arc<Mutex<HashMap<String, (String, Arc<Mutex<BrowserSession>>)>>>,
}

struct BrowserSession {
    profile_dir: PathBuf,
    proxy_task: JoinHandle<()>,
    backend: BrowserBackend,
}

enum BrowserBackend {
    W3cWebDriver {
        driver_base: String,
        webdriver_session_id: String,
    },
    FirefoxBidi {
        child: Child,
        pgid: Option<u32>,
        browsing_context_id: String,
        next_cmd_id: AtomicU64,
        cmd_tx:
            tokio::sync::mpsc::Sender<(u64, String, oneshot::Sender<Result<serde_json::Value>>)>,
        ws_task: JoinHandle<()>,
    },
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        self.proxy_task.abort();
        if let BrowserBackend::FirefoxBidi {
            child,
            pgid,
            ws_task,
            ..
        } = &mut self.backend
        {
            ws_task.abort();
            let _ = child.start_kill();
            #[cfg(unix)]
            if let Some(pg) = pgid {
                unsafe {
                    let _ = kill(-(*pg as i32), 9);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.profile_dir);
    }
}

impl BrowserManager {
    pub fn new(
        db: Database,
        ssrf: SsrfPolicy,
        driver_url: Option<String>,
        browser_binary: Option<String>,
        artifacts_dir: Option<PathBuf>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            db,
            ssrf,
            driver_url,
            browser_binary,
            artifacts_dir,
            events: None,
            http,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_events(mut self, events: crate::events::EventBus) -> Self {
        self.events = Some(events);
        self
    }

    pub async fn active_session_count(&self) -> usize {
        self.sessions.lock().await.len()
    }

    /// Close all browser sessions belonging to a cancelled/finished task (`M4`, `D6`, `F-29`).
    /// Matches owner `task_id` from map metadata so locked active sessions are never skipped.
    pub async fn close_for_task(&self, task_id: &str) -> usize {
        let to_close: Vec<Arc<Mutex<BrowserSession>>> = {
            let mut map = self.sessions.lock().await;
            let ids: Vec<String> = map
                .iter()
                .filter(|(_, (owner, _))| owner == task_id)
                .map(|(sid, _)| sid.clone())
                .collect();
            ids.into_iter()
                .filter_map(|id| map.remove(&id).map(|(_, arc)| arc))
                .collect()
        };
        let count = to_close.len();
        for s in to_close {
            self.shutdown_session_arc(s).await;
        }
        count
    }

    /// Close all open browser sessions cleanly during daemon shutdown.
    pub async fn close_all(&self) -> usize {
        let all: Vec<Arc<Mutex<BrowserSession>>> = {
            let mut map = self.sessions.lock().await;
            map.drain().map(|(_, (_, v))| v).collect()
        };
        let count = all.len();
        for s in all {
            self.shutdown_session_arc(s).await;
        }
        count
    }

    pub async fn close_session(&self, session_id: &str) -> Result<()> {
        let removed = self.sessions.lock().await.remove(session_id);
        let Some((_, arc)) = removed else {
            return Err(CraftoriaError::not_found(
                "BROWSER_SESSION_NOT_FOUND",
                format!("browser session '{session_id}' not found"),
            ));
        };
        self.shutdown_session_arc(arc).await;
        Ok(())
    }

    pub async fn close_session_for_task(&self, session_id: &str, task_id: &str) -> Result<()> {
        let arc = {
            let mut map = self.sessions.lock().await;
            let Some((owner, _)) = map.get(session_id) else {
                return Err(CraftoriaError::not_found(
                    "BROWSER_SESSION_NOT_FOUND",
                    format!("browser session '{session_id}' not found"),
                ));
            };
            if owner != task_id {
                return Err(CraftoriaError::forbidden(
                    "BROWSER_SESSION_FORBIDDEN",
                    "cannot close browser session belonging to another task",
                ));
            }
            map.remove(session_id).map(|(_, a)| a).unwrap()
        };
        self.shutdown_session_arc(arc).await;
        Ok(())
    }

    async fn shutdown_session_arc(&self, arc: Arc<Mutex<BrowserSession>>) {
        let mut s = arc.lock().await;
        s.proxy_task.abort();
        match &mut s.backend {
            BrowserBackend::W3cWebDriver {
                driver_base,
                webdriver_session_id,
            } => {
                let url = format!(
                    "{}/session/{}",
                    driver_base.trim_end_matches('/'),
                    webdriver_session_id
                );
                let _ = tokio::time::timeout(Duration::from_secs(5), self.http.delete(&url).send())
                    .await;
            }
            BrowserBackend::FirefoxBidi {
                child,
                pgid,
                ws_task,
                ..
            } => {
                ws_task.abort();
                let _ = child.kill().await;
                #[cfg(unix)]
                if let Some(pg) = pgid {
                    unsafe {
                        let _ = kill(-(*pg as i32), 9);
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&s.profile_dir);
    }

    async fn get_or_create_session(
        &self,
        ctx: &ToolContext,
        requested_session_id: Option<&str>,
    ) -> Result<(String, Arc<Mutex<BrowserSession>>)> {
        if let Some(sid) = requested_session_id
            && !sid.trim().is_empty()
        {
            let map = self.sessions.lock().await;
            let (owner, s) = map.get(sid).cloned().ok_or_else(|| {
                CraftoriaError::not_found(
                    "BROWSER_SESSION_NOT_FOUND",
                    format!("browser session '{sid}' not found"),
                )
            })?;
            if owner != ctx.task_id {
                return Err(CraftoriaError::forbidden(
                    "BROWSER_SESSION_FORBIDDEN",
                    "cannot access browser session belonging to another task",
                ));
            }
            return Ok((sid.to_string(), s));
        }

        if self.sessions.lock().await.len() >= 16 {
            return Err(CraftoriaError::RateLimited(
                "maximum concurrent browser sessions reached".into(),
            ));
        }

        let session_id = format!("bs_{}", new_id());
        let profile_dir = create_isolated_profile_dir(&session_id)?;
        let (proxy_addr, proxy_task) = spawn_ssrf_proxy(self.ssrf.clone()).await?;

        let backend = match self.create_backend(&profile_dir, proxy_addr).await {
            Ok(b) => b,
            Err(err) => {
                proxy_task.abort();
                let _ = std::fs::remove_dir_all(&profile_dir);
                return Err(err);
            }
        };

        let sess = Arc::new(Mutex::new(BrowserSession {
            profile_dir,
            proxy_task,
            backend,
        }));
        self.sessions
            .lock()
            .await
            .insert(session_id.clone(), (ctx.task_id.clone(), sess.clone()));
        Ok((session_id, sess))
    }

    async fn create_backend(
        &self,
        profile_dir: &Path,
        proxy_addr: SocketAddr,
    ) -> Result<BrowserBackend> {
        if let Some(driver_url) = self.driver_url.as_deref().filter(|s| !s.trim().is_empty()) {
            let driver_base = driver_url.trim_end_matches('/').to_string();
            let proxy_str = proxy_addr.to_string();
            let payload = serde_json::json!({
                "capabilities": {
                    "alwaysMatch": {
                        "proxy": {
                            "proxyType": "manual",
                            "httpProxy": proxy_str,
                            "sslProxy": proxy_str,
                        }
                    }
                }
            });
            let resp = self
                .http
                .post(format!("{driver_base}/session"))
                .json(&payload)
                .send()
                .await
                .map_err(|e| CraftoriaError::ProviderUnavailable {
                    code: "BROWSER_UNAVAILABLE",
                    message: format!("failed to contact WebDriver endpoint '{driver_base}': {e}"),
                    retryable: true,
                })?;
            if !resp.status().is_success() {
                let code = resp.status();
                let txt = resp.text().await.unwrap_or_default();
                return Err(CraftoriaError::ProviderUnavailable {
                    code: "BROWSER_UNAVAILABLE",
                    message: format!("WebDriver session creation failed ({code}): {txt}"),
                    retryable: false,
                });
            }
            let body: serde_json::Value = resp.json().await.map_err(|e| {
                CraftoriaError::Internal(format!("invalid WebDriver session JSON: {e}"))
            })?;
            let wd_id = body
                .get("value")
                .and_then(|v| v.get("sessionId"))
                .or_else(|| body.get("sessionId"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    CraftoriaError::Internal(
                        "WebDriver session response missing sessionId".to_string(),
                    )
                })?
                .to_string();
            return Ok(BrowserBackend::W3cWebDriver {
                driver_base,
                webdriver_session_id: wd_id,
            });
        }

        if let Some(firefox_bin) = find_firefox_binary(self.browser_binary.as_deref()) {
            return launch_firefox_bidi(&firefox_bin, profile_dir, proxy_addr).await;
        }

        Err(CraftoriaError::ProviderUnavailable {
            code: "BROWSER_UNAVAILABLE",
            message: "no browser WebDriver URL or headless Firefox binary is configured/available"
                .to_string(),
            retryable: false,
        })
    }

    pub async fn navigate(
        &self,
        ctx: &ToolContext,
        url: &str,
        session_id: Option<&str>,
        wait_ms: u64,
    ) -> Result<(String, String, Option<String>)> {
        // Pre-flight SSRF & scheme check so blocked URLs fail synchronously with `I7` audit (`SSRF_BLOCKED`).
        let pinned = self.ssrf.validate_and_resolve_url(url).await?;
        let target_url = pinned.url.to_string();

        let (sid, sess_arc) = self.get_or_create_session(ctx, session_id).await?;
        let (final_url, title) = {
            let mut sess = sess_arc.lock().await;
            match &mut sess.backend {
                BrowserBackend::W3cWebDriver {
                    driver_base,
                    webdriver_session_id,
                } => {
                    let nav_url = format!("{driver_base}/session/{webdriver_session_id}/url");
                    let resp = self
                        .http
                        .post(&nav_url)
                        .json(&serde_json::json!({ "url": target_url }))
                        .send()
                        .await
                        .map_err(|e| CraftoriaError::ProviderUnavailable {
                            code: "BROWSER_ERROR",
                            message: format!("WebDriver navigate failed: {e}"),
                            retryable: true,
                        })?;
                    if !resp.status().is_success() {
                        let status = resp.status();
                        let txt = resp.text().await.unwrap_or_default();
                        return Err(CraftoriaError::Internal(format!(
                            "WebDriver navigate returned {status}: {txt}"
                        )));
                    }
                    if wait_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(wait_ms.min(30_000))).await;
                    }
                    let cur_url = wd_get_string(
                        &self.http,
                        &format!("{driver_base}/session/{webdriver_session_id}/url"),
                    )
                    .await
                    .unwrap_or(target_url);
                    let title = wd_get_string(
                        &self.http,
                        &format!("{driver_base}/session/{webdriver_session_id}/title"),
                    )
                    .await
                    .ok()
                    .filter(|s| !s.is_empty());
                    (cur_url, title)
                }
                BrowserBackend::FirefoxBidi { .. } => {
                    bidi_navigate(&mut sess.backend, &target_url).await?;
                    if wait_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(wait_ms.min(30_000))).await;
                    }
                    let cur_url = bidi_eval_string(&mut sess.backend, "window.location.href")
                        .await
                        .unwrap_or(target_url);
                    let title = bidi_eval_string(&mut sess.backend, "document.title")
                        .await
                        .ok()
                        .filter(|s| !s.is_empty());
                    (cur_url, title)
                }
            }
        };

        // Defense-in-depth: validate final landed URL against SSRF guard too!
        self.ssrf.validate_and_resolve_url(&final_url).await?;

        Ok((sid, final_url, title))
    }

    pub async fn interact(
        &self,
        task_id: &str,
        session_id: &str,
        action: &str,
        selector: &str,
        text: Option<&str>,
    ) -> Result<serde_json::Value> {
        let sess_arc = {
            let map = self.sessions.lock().await;
            let (owner, arc) = map.get(session_id).cloned().ok_or_else(|| {
                CraftoriaError::not_found(
                    "BROWSER_SESSION_NOT_FOUND",
                    format!("browser session '{session_id}' not found"),
                )
            })?;
            if owner != task_id {
                return Err(CraftoriaError::forbidden(
                    "BROWSER_SESSION_FORBIDDEN",
                    "browser session belongs to a different task",
                ));
            }
            arc
        };
        let mut sess = sess_arc.lock().await;
        match &mut sess.backend {
            BrowserBackend::W3cWebDriver {
                driver_base,
                webdriver_session_id,
            } => {
                let find_url = format!("{driver_base}/session/{webdriver_session_id}/element");
                let find_resp = self
                    .http
                    .post(&find_url)
                    .json(&serde_json::json!({
                        "using": "css selector",
                        "value": selector,
                    }))
                    .send()
                    .await
                    .map_err(|e| {
                        CraftoriaError::Internal(format!("WebDriver find element error: {e}"))
                    })?;
                let find_json: serde_json::Value = find_resp.json().await.map_err(|e| {
                    CraftoriaError::Internal(format!("invalid WebDriver find element JSON: {e}"))
                })?;
                let el_id = find_json
                    .get("value")
                    .and_then(|v| {
                        v.get("element-6066-11e4-a52e-4f735466cecf")
                            .or_else(|| v.get("ELEMENT"))
                    })
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        CraftoriaError::validation(
                            "ELEMENT_NOT_FOUND",
                            format!("selector '{selector}' did not match an element"),
                        )
                    })?;

                match action {
                    "click" => {
                        let url = format!(
                            "{driver_base}/session/{webdriver_session_id}/element/{el_id}/click"
                        );
                        let resp = self
                            .http
                            .post(&url)
                            .json(&serde_json::json!({}))
                            .send()
                            .await
                            .map_err(|e| {
                                CraftoriaError::Internal(format!("WebDriver click failed: {e}"))
                            })?;
                        if !resp.status().is_success() {
                            return Err(CraftoriaError::Internal(format!(
                                "WebDriver click returned {}",
                                resp.status()
                            )));
                        }
                    }
                    "type" => {
                        let txt = text.ok_or_else(|| {
                            CraftoriaError::validation(
                                "INVALID_TOOL_ARGS",
                                "text is required when action='type'",
                            )
                        })?;
                        let url = format!(
                            "{driver_base}/session/{webdriver_session_id}/element/{el_id}/value"
                        );
                        let resp = self
                            .http
                            .post(&url)
                            .json(&serde_json::json!({ "text": txt }))
                            .send()
                            .await
                            .map_err(|e| {
                                CraftoriaError::Internal(format!("WebDriver sendKeys failed: {e}"))
                            })?;
                        if !resp.status().is_success() {
                            return Err(CraftoriaError::Internal(format!(
                                "WebDriver sendKeys returned {}",
                                resp.status()
                            )));
                        }
                    }
                    "submit" => {
                        let exec_url =
                            format!("{driver_base}/session/{webdriver_session_id}/execute/sync");
                        let script = r#"
                            const sel = arguments[0];
                            const el = document.querySelector(sel);
                            if (!el) throw new Error("selector not found: " + sel);
                            const form = el.tagName === "FORM" ? el : (el.form || el.closest("form"));
                            if (form && typeof form.requestSubmit === "function") { form.requestSubmit(); }
                            else if (form && typeof form.submit === "function") { form.submit(); }
                            else { el.click(); }
                            return "submitted";
                        "#;
                        let resp = self
                            .http
                            .post(&exec_url)
                            .json(&serde_json::json!({
                                "script": script,
                                "args": [selector],
                            }))
                            .send()
                            .await
                            .map_err(|e| {
                                CraftoriaError::Internal(format!("WebDriver submit failed: {e}"))
                            })?;
                        if !resp.status().is_success() {
                            return Err(CraftoriaError::Internal(format!(
                                "WebDriver submit returned {}",
                                resp.status()
                            )));
                        }
                    }
                    other => {
                        return Err(CraftoriaError::validation(
                            "INVALID_TOOL_ARGS",
                            format!("unsupported browser interaction '{other}'"),
                        ));
                    }
                }

                let current_url = wd_get_string(
                    &self.http,
                    &format!("{driver_base}/session/{webdriver_session_id}/url"),
                )
                .await
                .unwrap_or_default();
                if !current_url.is_empty() {
                    let _ = self.ssrf.validate_and_resolve_url(&current_url).await?;
                }
                Ok(serde_json::json!({
                    "session_id": session_id,
                    "action": action,
                    "selector": selector,
                    "current_url": current_url,
                    "status": "completed",
                }))
            }
            BrowserBackend::FirefoxBidi { .. } => {
                let sel_json =
                    serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".to_string());
                let txt_json = serde_json::to_string(text.unwrap_or(""))
                    .unwrap_or_else(|_| "\"\"".to_string());
                let expr = match action {
                    "click" => format!(
                        "(() => {{ const el = document.querySelector({sel_json}); if (!el) return 'NOT_FOUND'; el.click(); return 'OK'; }})()"
                    ),
                    "type" => {
                        if text.is_none() {
                            return Err(CraftoriaError::validation(
                                "INVALID_TOOL_ARGS",
                                "text is required when action='type'",
                            ));
                        }
                        format!(
                            "(() => {{ const el = document.querySelector({sel_json}); if (!el) return 'NOT_FOUND'; el.focus(); el.value = {txt_json}; el.dispatchEvent(new Event('input', {{ bubbles: true }})); el.dispatchEvent(new Event('change', {{ bubbles: true }})); return 'OK'; }})()"
                        )
                    }
                    "submit" => format!(
                        "(() => {{ const el = document.querySelector({sel_json}); if (!el) return 'NOT_FOUND'; const form = el.tagName === 'FORM' ? el : (el.form || el.closest('form')); if (form && form.requestSubmit) form.requestSubmit(); else if (form && form.submit) form.submit(); else el.click(); return 'OK'; }})()"
                    ),
                    other => {
                        return Err(CraftoriaError::validation(
                            "INVALID_TOOL_ARGS",
                            format!("unsupported browser interaction '{other}'"),
                        ));
                    }
                };

                let res = bidi_eval_string(&mut sess.backend, &expr).await?;
                if res == "NOT_FOUND" {
                    return Err(CraftoriaError::validation(
                        "ELEMENT_NOT_FOUND",
                        format!("selector '{selector}' did not match an element"),
                    ));
                }
                let current_url = bidi_eval_string(&mut sess.backend, "window.location.href")
                    .await
                    .unwrap_or_default();
                if !current_url.is_empty() {
                    let _ = self.ssrf.validate_and_resolve_url(&current_url).await?;
                }
                Ok(serde_json::json!({
                    "session_id": session_id,
                    "action": action,
                    "selector": selector,
                    "current_url": current_url,
                    "status": "completed",
                }))
            }
        }
    }

    pub async fn extract(
        &self,
        task_id: &str,
        session_id: &str,
        selector: Option<&str>,
    ) -> Result<serde_json::Value> {
        let sess_arc = {
            let map = self.sessions.lock().await;
            let (owner, arc) = map.get(session_id).cloned().ok_or_else(|| {
                CraftoriaError::not_found(
                    "BROWSER_SESSION_NOT_FOUND",
                    format!("browser session '{session_id}' not found"),
                )
            })?;
            if owner != task_id {
                return Err(CraftoriaError::forbidden(
                    "BROWSER_SESSION_FORBIDDEN",
                    "browser session belongs to a different task",
                ));
            }
            arc
        };
        let mut sess = sess_arc.lock().await;
        match &mut sess.backend {
            BrowserBackend::W3cWebDriver {
                driver_base,
                webdriver_session_id,
            } => {
                let current_url = wd_get_string(
                    &self.http,
                    &format!("{driver_base}/session/{webdriver_session_id}/url"),
                )
                .await
                .unwrap_or_default();
                let title = wd_get_string(
                    &self.http,
                    &format!("{driver_base}/session/{webdriver_session_id}/title"),
                )
                .await
                .ok();

                let extracted = if let Some(sel) = selector.filter(|s| !s.trim().is_empty()) {
                    let find_url = format!("{driver_base}/session/{webdriver_session_id}/element");
                    let find_resp = self
                        .http
                        .post(&find_url)
                        .json(&serde_json::json!({ "using": "css selector", "value": sel }))
                        .send()
                        .await
                        .map_err(|e| {
                            CraftoriaError::Internal(format!("WebDriver extract find failed: {e}"))
                        })?;
                    let fj: serde_json::Value = find_resp.json().await.unwrap_or_default();
                    let el_id = fj
                        .get("value")
                        .and_then(|v| {
                            v.get("element-6066-11e4-a52e-4f735466cecf")
                                .or_else(|| v.get("ELEMENT"))
                        })
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            CraftoriaError::validation(
                                "ELEMENT_NOT_FOUND",
                                format!("selector '{sel}' did not match an element"),
                            )
                        })?;
                    wd_get_string(
                        &self.http,
                        &format!(
                            "{driver_base}/session/{webdriver_session_id}/element/{el_id}/text"
                        ),
                    )
                    .await
                    .unwrap_or_default()
                } else {
                    let exec_url =
                        format!("{driver_base}/session/{webdriver_session_id}/execute/sync");
                    if let Ok(text) = wd_execute_sync_string(
                        &self.http,
                        &exec_url,
                        "return document.body ? (document.body.innerText || document.body.textContent || '') : '';",
                    )
                    .await
                    {
                        text
                    } else {
                        let source = wd_get_string(
                            &self.http,
                            &format!("{driver_base}/session/{webdriver_session_id}/source"),
                        )
                        .await
                        .unwrap_or_default();
                        extract_html_title_and_text(&source).1
                    }
                };

                let suspicious = contains_suspicious_override(&extracted);
                Ok(serde_json::json!({
                    "session_id": session_id,
                    "url": current_url,
                    "title": title,
                    "selector": selector,
                    "untrusted_source": true,
                    "suspicious_prompt_injection_detected": suspicious,
                    "content": extracted,
                }))
            }
            BrowserBackend::FirefoxBidi { .. } => {
                let current_url = bidi_eval_string(&mut sess.backend, "window.location.href")
                    .await
                    .unwrap_or_default();
                let title = bidi_eval_string(&mut sess.backend, "document.title")
                    .await
                    .ok();
                let content = if let Some(sel) = selector.filter(|s| !s.trim().is_empty()) {
                    let sel_json =
                        serde_json::to_string(sel).unwrap_or_else(|_| "\"\"".to_string());
                    let expr = format!(
                        "(() => {{ const el = document.querySelector({sel_json}); return el ? (el.innerText || el.textContent || '') : '__NOT_FOUND__'; }})()"
                    );
                    let val = bidi_eval_string(&mut sess.backend, &expr).await?;
                    if val == "__NOT_FOUND__" {
                        return Err(CraftoriaError::validation(
                            "ELEMENT_NOT_FOUND",
                            format!("selector '{sel}' did not match an element"),
                        ));
                    }
                    val
                } else {
                    bidi_eval_string(
                        &mut sess.backend,
                        "document.body ? (document.body.innerText || document.body.textContent || '') : ''",
                    )
                    .await?
                };
                let suspicious = contains_suspicious_override(&content);
                Ok(serde_json::json!({
                    "session_id": session_id,
                    "url": current_url,
                    "title": title,
                    "selector": selector,
                    "untrusted_source": true,
                    "suspicious_prompt_injection_detected": suspicious,
                    "content": content,
                }))
            }
        }
    }

    pub async fn screenshot(
        &self,
        ctx: &ToolContext,
        session_id: Option<&str>,
        url: Option<&str>,
        filename: Option<&str>,
    ) -> Result<serde_json::Value> {
        let mut ephemeral_id: Option<String> = None;
        let active_sid = if let Some(target_url) = url.filter(|u| !u.trim().is_empty()) {
            let (sid, _final_url, _title) = self.navigate(ctx, target_url, session_id, 100).await?;
            if session_id.is_none() {
                ephemeral_id = Some(sid.clone());
            }
            sid
        } else if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
            sid.to_string()
        } else {
            return Err(CraftoriaError::validation(
                "INVALID_TOOL_ARGS",
                "either session_id or url is required for browser_screenshot",
            ));
        };

        let png_res = self
            .capture_png_for_session(&ctx.task_id, &active_sid)
            .await;
        if let Some(eph) = ephemeral_id.as_deref() {
            let _ = self.close_session(eph).await;
        }
        let (png_bytes, current_url) = png_res?;

        if !png_bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(CraftoriaError::Internal(
                "browser screenshot returned invalid non-PNG image payload".to_string(),
            ));
        }

        let artifact = self.persist_png_artifact(ctx, filename, &png_bytes).await?;

        Ok(serde_json::json!({
            "artifact_id": artifact.id,
            "session_id": active_sid,
            "url": current_url,
            "filename": artifact.filename,
            "mime_type": "image/png",
            "size_bytes": artifact.size_bytes,
            "checksum_sha256": artifact.checksum_sha256,
            "storage_path": artifact.storage_path,
            "untrusted_source": true,
        }))
    }

    async fn capture_png_for_session(
        &self,
        task_id: &str,
        session_id: &str,
    ) -> Result<(Vec<u8>, String)> {
        let sess_arc = {
            let map = self.sessions.lock().await;
            let (owner, arc) = map.get(session_id).cloned().ok_or_else(|| {
                CraftoriaError::not_found(
                    "BROWSER_SESSION_NOT_FOUND",
                    format!("browser session '{session_id}' not found"),
                )
            })?;
            if owner != task_id {
                return Err(CraftoriaError::forbidden(
                    "BROWSER_SESSION_FORBIDDEN",
                    "browser session belongs to a different task",
                ));
            }
            arc
        };
        let mut sess = sess_arc.lock().await;
        match &mut sess.backend {
            BrowserBackend::W3cWebDriver {
                driver_base,
                webdriver_session_id,
            } => {
                let current_url = wd_get_string(
                    &self.http,
                    &format!("{driver_base}/session/{webdriver_session_id}/url"),
                )
                .await
                .unwrap_or_default();
                let b64 = wd_get_string(
                    &self.http,
                    &format!("{driver_base}/session/{webdriver_session_id}/screenshot"),
                )
                .await?;
                let bytes = decode_base64(&b64)?;
                Ok((bytes, current_url))
            }
            BrowserBackend::FirefoxBidi { .. } => {
                let current_url = bidi_eval_string(&mut sess.backend, "window.location.href")
                    .await
                    .unwrap_or_default();
                let b64 = bidi_capture_screenshot(&mut sess.backend).await?;
                let bytes = decode_base64(&b64)?;
                Ok((bytes, current_url))
            }
        }
    }

    async fn persist_png_artifact(
        &self,
        ctx: &ToolContext,
        requested_filename: Option<&str>,
        png_bytes: &[u8],
    ) -> Result<PersistedArtifact> {
        let base_dir = if let Some(dir) = &self.artifacts_dir {
            dir.clone()
        } else if let Some(ws) = &ctx.workspace_root {
            ws.join(".craftoria").join("artifacts")
        } else {
            std::env::temp_dir().join("craftoria_artifacts")
        };
        tokio::fs::create_dir_all(&base_dir).await.map_err(|e| {
            CraftoriaError::Internal(format!("failed to create artifacts directory: {e}"))
        })?;

        let artifact_id = format!("art_{}", new_id());
        let raw_name = requested_filename
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("screenshot.png");
        let sanitized_name = sanitize_filename(raw_name);
        let final_filename = if sanitized_name.to_ascii_lowercase().ends_with(".png") {
            sanitized_name
        } else {
            format!("{sanitized_name}.png")
        };

        let storage_path = base_dir.join(format!("{artifact_id}_{final_filename}"));
        tokio::fs::write(&storage_path, png_bytes)
            .await
            .map_err(|e| {
                CraftoriaError::Internal(format!("failed to write screenshot artifact: {e}"))
            })?;

        let mut hasher = Sha256::new();
        hasher.update(png_bytes);
        let checksum_sha256 = hex::encode(hasher.finalize());
        let size_bytes = png_bytes.len() as i64;
        let storage_path_str = storage_path.to_string_lossy().into_owned();
        let now = now_utc_iso();

        let evt = EventEnvelope::new(
            "artifact.created",
            "browser-svc",
            SourceDomain::Agent,
            artifact_id.clone(),
            ctx.correlation_id.clone(),
            None,
            serde_json::json!({
                "artifact_id": artifact_id,
                "task_id": ctx.task_id,
                "filename": final_filename,
                "mime_type": "image/png",
                "size_bytes": size_bytes,
                "checksum_sha256": checksum_sha256,
            }),
        );

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "INSERT INTO artifacts \
             (id, task_id, workspace_id, filename, mime_type, size_bytes, storage_path, checksum_sha256, version, created_at) \
             VALUES (?1, (SELECT id FROM tasks WHERE id = ?2), (SELECT id FROM workspaces WHERE id = ?3), \
                     ?4, 'image/png', ?5, ?6, ?7, 1, ?8)",
        )
        .bind(&artifact_id)
        .bind(&ctx.task_id)
        .bind(ctx.workspace_id.as_deref().unwrap_or(""))
        .bind(&final_filename)
        .bind(size_bytes)
        .bind(&storage_path_str)
        .bind(&checksum_sha256)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;
        if let Some(ref bus) = self.events {
            bus.publish(evt);
        }

        Ok(PersistedArtifact {
            id: artifact_id,
            filename: final_filename,
            size_bytes,
            checksum_sha256,
            storage_path: storage_path_str,
        })
    }
}

struct PersistedArtifact {
    id: String,
    filename: String,
    size_bytes: i64,
    checksum_sha256: String,
    storage_path: String,
}

// ============================================================================
// D6 Tool Handlers
// ============================================================================

pub struct BrowserNavigateTool {
    pub browser: BrowserManager,
}

#[derive(Deserialize)]
struct BrowserNavigateArgs {
    url: String,
    session_id: Option<String>,
    #[serde(default)]
    capture_screenshot: bool,
    wait_ms: Option<u64>,
}

#[async_trait]
impl ToolHandler for BrowserNavigateTool {
    fn name(&self) -> &str {
        "browser_navigate"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: BrowserNavigateArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let (sid, final_url, title) = self
            .browser
            .navigate(
                ctx,
                &parsed.url,
                parsed.session_id.as_deref(),
                parsed.wait_ms.unwrap_or(0),
            )
            .await?;

        let mut payload = serde_json::json!({
            "session_id": sid,
            "final_url": final_url,
            "title": title,
            "untrusted_source": true,
        });
        if parsed.capture_screenshot {
            let shot = self.browser.screenshot(ctx, Some(&sid), None, None).await?;
            payload["screenshot"] = shot;
        }
        Ok(ToolHandlerOutput::text(payload.to_string()))
    }
}

pub struct BrowserInteractTool {
    pub browser: BrowserManager,
}

#[derive(Deserialize)]
struct BrowserInteractArgs {
    session_id: String,
    action: String,
    selector: String,
    text: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    is_sensitive: bool,
}

#[async_trait]
impl ToolHandler for BrowserInteractTool {
    fn name(&self) -> &str {
        "browser_interact"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: BrowserInteractArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let res = self
            .browser
            .interact(
                &ctx.task_id,
                &parsed.session_id,
                &parsed.action,
                &parsed.selector,
                parsed.text.as_deref(),
            )
            .await?;
        Ok(ToolHandlerOutput::text(res.to_string()))
    }
}

pub struct BrowserExtractTool {
    pub browser: BrowserManager,
}

#[derive(Deserialize)]
struct BrowserExtractArgs {
    session_id: String,
    selector: Option<String>,
}

#[async_trait]
impl ToolHandler for BrowserExtractTool {
    fn name(&self) -> &str {
        "browser_extract"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: BrowserExtractArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let res = self
            .browser
            .extract(&ctx.task_id, &parsed.session_id, parsed.selector.as_deref())
            .await?;
        Ok(ToolHandlerOutput::text(res.to_string()))
    }
}

pub struct BrowserScreenshotTool {
    pub browser: BrowserManager,
}

#[derive(Deserialize)]
struct BrowserScreenshotArgs {
    session_id: Option<String>,
    url: Option<String>,
    filename: Option<String>,
}

#[async_trait]
impl ToolHandler for BrowserScreenshotTool {
    fn name(&self) -> &str {
        "browser_screenshot"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: BrowserScreenshotArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let res = self
            .browser
            .screenshot(
                ctx,
                parsed.session_id.as_deref(),
                parsed.url.as_deref(),
                parsed.filename.as_deref(),
            )
            .await?;
        Ok(ToolHandlerOutput::text(res.to_string()))
    }
}

pub struct BrowserCloseTool {
    pub browser: BrowserManager,
}

#[derive(Deserialize)]
struct BrowserCloseArgs {
    session_id: String,
}

#[async_trait]
impl ToolHandler for BrowserCloseTool {
    fn name(&self) -> &str {
        "browser_close"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: BrowserCloseArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        self.browser
            .close_session_for_task(&parsed.session_id, &ctx.task_id)
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "session_id": parsed.session_id,
                "status": "closed"
            })
            .to_string(),
        ))
    }
}

// ============================================================================
// SSRF Proxy for Browser Connections (`SECURITY-ARCHITECTURE` §21.2)
// ============================================================================

async fn spawn_ssrf_proxy(ssrf: SsrfPolicy) -> Result<(SocketAddr, JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| CraftoriaError::Internal(format!("failed to bind browser SSRF proxy: {e}")))?;
    let addr = listener.local_addr().map_err(|e| {
        CraftoriaError::Internal(format!("failed to inspect browser proxy addr: {e}"))
    })?;

    let task = tokio::spawn(async move {
        while let Ok((stream, _peer)) = listener.accept().await {
            let policy = ssrf.clone();
            tokio::spawn(async move {
                let _ = handle_proxy_connection(stream, &policy).await;
            });
        }
    });

    Ok((addr, task))
}

async fn handle_proxy_connection(mut client: TcpStream, ssrf: &SsrfPolicy) -> std::io::Result<()> {
    let mut header_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end;
    loop {
        let n = client.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        header_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subslice(&header_buf, b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if header_buf.len() > 64 * 1024 {
            let _ = client
                .write_all(b"HTTP/1.1 431 Request Header Fields Too Large\r\n\r\n")
                .await;
            return Ok(());
        }
    }

    let head_str = String::from_utf8_lossy(&header_buf[..header_end]);
    let mut lines = head_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_host_port(target, 443);
        let addrs = match ssrf.resolve_and_check_host(&host, port).await {
            Ok(a) => a,
            Err(e) => {
                let msg = format!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{}",
                    e.client_message()
                );
                let _ = client.write_all(msg.as_bytes()).await;
                return Ok(());
            }
        };
        let Ok(mut upstream) = TcpStream::connect(addrs[0]).await else {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        };
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if header_end < header_buf.len() {
            upstream.write_all(&header_buf[header_end..]).await?;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return Ok(());
    }

    let pinned = match ssrf.validate_and_resolve_url(target).await {
        Ok(p) => p,
        Err(e) => {
            let msg = format!(
                "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{}",
                e.client_message()
            );
            let _ = client.write_all(msg.as_bytes()).await;
            return Ok(());
        }
    };

    let Ok(mut upstream) = TcpStream::connect(pinned.pinned_addrs[0]).await else {
        let _ = client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };

    let path_and_query = match pinned.url.query() {
        Some(q) => format!("{}?{q}", pinned.url.path()),
        None => pinned.url.path().to_string(),
    };
    let mut rebuilt = format!("{method} {path_and_query} {version}\r\n");
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if line.to_ascii_lowercase().starts_with("proxy-connection:")
            || line.to_ascii_lowercase().starts_with("connection:")
        {
            continue;
        }
        rebuilt.push_str(line);
        rebuilt.push_str("\r\n");
    }
    rebuilt.push_str("Connection: close\r\n\r\n");
    upstream.write_all(rebuilt.as_bytes()).await?;
    if header_end < header_buf.len() {
        upstream.write_all(&header_buf[header_end..]).await?;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn split_host_port(authority: &str, default_port: u16) -> (String, u16) {
    if let Some(rest) = authority.strip_prefix('[')
        && let Some((host, after)) = rest.split_once(']')
    {
        let port = after
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        return (host.to_string(), port);
    }
    if let Some((host, port_str)) = authority.rsplit_once(':')
        && let Ok(port) = port_str.parse::<u16>()
    {
        return (host.to_string(), port);
    }
    (authority.to_string(), default_port)
}

// ============================================================================
// Firefox Headless WebDriver BiDi Driver (`--remote-debugging-port=0`)
// ============================================================================

async fn launch_firefox_bidi(
    firefox_bin: &str,
    profile_dir: &Path,
    proxy_addr: SocketAddr,
) -> Result<BrowserBackend> {
    let user_js = format!(
        "user_pref(\"network.proxy.type\", 1);\n\
         user_pref(\"network.proxy.http\", \"{}\");\n\
         user_pref(\"network.proxy.http_port\", {});\n\
         user_pref(\"network.proxy.ssl\", \"{}\");\n\
         user_pref(\"network.proxy.ssl_port\", {});\n\
         user_pref(\"network.proxy.allow_hijacking_localhost\", true);\n\
         user_pref(\"network.proxy.no_proxies_on\", \"\");\n\
         user_pref(\"browser.shell.checkDefaultBrowser\", false);\n\
         user_pref(\"datareporting.healthreport.uploadEnabled\", false);\n",
        proxy_addr.ip(),
        proxy_addr.port(),
        proxy_addr.ip(),
        proxy_addr.port(),
    );
    tokio::fs::write(profile_dir.join("user.js"), user_js)
        .await
        .map_err(|e| CraftoriaError::Internal(format!("failed to write browser prefs: {e}")))?;

    let mut cmd = Command::new(firefox_bin);
    cmd.args([
        "--headless",
        "--no-remote",
        "-profile",
        &profile_dir.to_string_lossy(),
        "--remote-debugging-port=0",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    // Strip secrets from child env while retaining desktop/display vars headless Firefox may inspect (`I4`).
    cmd.env_clear();
    cmd.env("HOME", profile_dir);
    cmd.env("TMPDIR", profile_dir);
    for key in [
        "PATH",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "LANG",
        "LC_ALL",
    ] {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }

    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            libc_setpgid();
            Ok(())
        });
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| CraftoriaError::ProviderUnavailable {
            code: "BROWSER_UNAVAILABLE",
            message: format!("failed to start headless Firefox ({firefox_bin}): {e}"),
            retryable: false,
        })?;
    let pgid = child.id();

    let stderr = child.stderr.take();
    let stdout = child.stdout.take();
    let (ws_tx, ws_rx) = oneshot::channel::<String>();
    let ws_tx = Arc::new(std::sync::Mutex::new(Some(ws_tx)));

    if let Some(err_stream) = stderr {
        let tx = ws_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err_stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(ws) = extract_bidi_ws_url(&line)
                    && let Ok(mut g) = tx.lock()
                    && let Some(sender) = g.take()
                {
                    let _ = sender.send(ws);
                }
            }
        });
    }
    if let Some(out_stream) = stdout {
        let tx = ws_tx;
        tokio::spawn(async move {
            let mut lines = BufReader::new(out_stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(ws) = extract_bidi_ws_url(&line)
                    && let Ok(mut g) = tx.lock()
                    && let Some(sender) = g.take()
                {
                    let _ = sender.send(ws);
                }
            }
        });
    }

    let ws_url = match tokio::time::timeout(Duration::from_secs(15), ws_rx).await {
        Ok(Ok(u)) => u,
        _ => {
            let _ = child.kill().await;
            return Err(CraftoriaError::ProviderUnavailable {
                code: "BROWSER_UNAVAILABLE",
                message: "headless Firefox failed to expose WebDriver BiDi WebSocket".to_string(),
                retryable: false,
            });
        }
    };

    let (mut ws_read, mut ws_write) = ws_connect_loopback(&ws_url).await?;

    let (cmd_tx, mut cmd_rx) =
        tokio::sync::mpsc::channel::<(u64, String, oneshot::Sender<Result<serde_json::Value>>)>(32);

    let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<serde_json::Value>>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let pending_writer = pending.clone();
    let pending_reader = pending;

    let reader_task = tokio::spawn(async move {
        while let Ok(Some(txt)) = ws_read_text_frame(&mut ws_read).await {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&txt)
                && let Some(id) = val.get("id").and_then(|v| v.as_u64())
                && let Some(tx) = pending_reader.lock().await.remove(&id)
            {
                if val.get("type").and_then(|t| t.as_str()) == Some("error") {
                    let emsg = val
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("BiDi error");
                    let _ = tx.send(Err(CraftoriaError::Internal(format!(
                        "Firefox BiDi error: {emsg}"
                    ))));
                } else {
                    let res = val
                        .get("result")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    let _ = tx.send(Ok(res));
                }
            }
        }
        let mut map = pending_reader.lock().await;
        for (_, tx) in map.drain() {
            let _ = tx.send(Err(CraftoriaError::Internal(
                "Firefox BiDi WebSocket closed".into(),
            )));
        }
    });

    let ws_task = tokio::spawn(async move {
        while let Some((id, json_msg, reply_tx)) = cmd_rx.recv().await {
            pending_writer.lock().await.insert(id, reply_tx);
            if ws_write_text_frame(&mut ws_write, &json_msg).await.is_err() {
                if let Some(tx) = pending_writer.lock().await.remove(&id) {
                    let _ = tx.send(Err(CraftoriaError::Internal(
                        "Firefox BiDi WebSocket write failed".into(),
                    )));
                }
                break;
            }
        }
        reader_task.abort();
    });

    let mut backend = BrowserBackend::FirefoxBidi {
        child,
        pgid,
        browsing_context_id: String::new(),
        next_cmd_id: AtomicU64::new(1),
        cmd_tx,
        ws_task,
    };

    let _ = bidi_call(
        &mut backend,
        "session.new",
        serde_json::json!({ "capabilities": {} }),
    )
    .await?;
    let tree = bidi_call(
        &mut backend,
        "browsingContext.getTree",
        serde_json::json!({}),
    )
    .await?;
    let ctx_id = tree
        .get("contexts")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("context"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            CraftoriaError::Internal("Firefox BiDi returned no browsing context".to_string())
        })?
        .to_string();

    if let BrowserBackend::FirefoxBidi {
        browsing_context_id,
        ..
    } = &mut backend
    {
        *browsing_context_id = ctx_id;
    }

    Ok(backend)
}

#[cfg(unix)]
fn libc_setpgid() {
    unsafe extern "C" {
        fn setpgid(pid: i32, pgid: i32) -> i32;
    }
    unsafe {
        let _ = setpgid(0, 0);
    }
}

type WsReader = tokio::io::Chain<std::io::Cursor<Vec<u8>>, tokio::net::tcp::OwnedReadHalf>;

async fn ws_connect_loopback(ws_url: &str) -> Result<(WsReader, tokio::net::tcp::OwnedWriteHalf)> {
    let parsed = Url::parse(ws_url).map_err(|e| CraftoriaError::ProviderUnavailable {
        code: "BROWSER_UNAVAILABLE",
        message: format!("invalid Firefox BiDi WebSocket URL '{ws_url}': {e}"),
        retryable: false,
    })?;
    let host = parsed.host_str().unwrap_or("127.0.0.1");
    let port = parsed.port().unwrap_or(9222);
    let path_q = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_string(),
    };

    let stream = TcpStream::connect((host, port)).await.map_err(|e| {
        CraftoriaError::ProviderUnavailable {
            code: "BROWSER_UNAVAILABLE",
            message: format!("failed to connect to Firefox BiDi socket {host}:{port}: {e}"),
            retryable: false,
        }
    })?;
    let (mut rd, mut wr) = stream.into_split();

    let handshake = format!(
        "GET {path_q} HTTP/1.1\r\n\
         Host: {host}:{port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    wr.write_all(handshake.as_bytes()).await.map_err(|e| {
        CraftoriaError::Internal(format!("failed sending WebSocket handshake: {e}"))
    })?;
    wr.flush().await.map_err(|e| {
        CraftoriaError::Internal(format!("failed flushing WebSocket handshake: {e}"))
    })?;

    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 512];
    let head_end;
    loop {
        let n = rd.read(&mut tmp).await.map_err(|e| {
            CraftoriaError::Internal(format!("failed reading WebSocket handshake: {e}"))
        })?;
        if n == 0 {
            return Err(CraftoriaError::ProviderUnavailable {
                code: "BROWSER_UNAVAILABLE",
                message: "Firefox BiDi closed socket before handshake completion".into(),
                retryable: false,
            });
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            head_end = pos + 4;
            break;
        }
        if buf.len() > 16 * 1024 {
            return Err(CraftoriaError::Internal(
                "oversized WebSocket upgrade response".into(),
            ));
        }
    }

    let head = String::from_utf8_lossy(&buf[..head_end]);
    let status_line = head.lines().next().unwrap_or("");
    if !status_line.contains("101") {
        return Err(CraftoriaError::ProviderUnavailable {
            code: "BROWSER_UNAVAILABLE",
            message: format!("Firefox BiDi handshake rejected: {status_line}"),
            retryable: false,
        });
    }

    let leftover = buf[head_end..].to_vec();
    Ok((std::io::Cursor::new(leftover).chain(rd), wr))
}

async fn ws_write_text_frame(
    wr: &mut tokio::net::tcp::OwnedWriteHalf,
    text: &str,
) -> std::io::Result<()> {
    let bytes = text.as_bytes();
    let mut frame = Vec::with_capacity(bytes.len() + 14);
    frame.push(0x81); // FIN + text frame
    if bytes.len() <= 125 {
        frame.push(0x80 | (bytes.len() as u8));
    } else if bytes.len() <= 65535 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    }
    let mask: [u8; 4] = rand::random();
    frame.extend_from_slice(&mask);
    for (i, b) in bytes.iter().enumerate() {
        frame.push(b ^ mask[i % 4]);
    }
    wr.write_all(&frame).await?;
    wr.flush().await
}

async fn ws_read_text_frame(rd: &mut WsReader) -> std::io::Result<Option<String>> {
    let mut fragments = Vec::new();
    let mut capturing = false;
    loop {
        let mut hdr = [0u8; 2];
        if let Err(e) = rd.read_exact(&mut hdr).await {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                return Ok(None);
            }
            return Err(e);
        }
        let fin = (hdr[0] & 0x80) != 0;
        let opcode = hdr[0] & 0x0f;
        let masked = (hdr[1] & 0x80) != 0;
        let len7 = (hdr[1] & 0x7f) as u64;
        let len = match len7 {
            126 => {
                let mut b = [0u8; 2];
                rd.read_exact(&mut b).await?;
                u16::from_be_bytes(b) as usize
            }
            127 => {
                let mut b = [0u8; 8];
                rd.read_exact(&mut b).await?;
                u64::from_be_bytes(b) as usize
            }
            n => n as usize,
        };
        if len > 32 * 1024 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "WebSocket frame exceeded 32 MiB",
            ));
        }
        let mask = if masked {
            let mut m = [0u8; 4];
            rd.read_exact(&mut m).await?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; len];
        rd.read_exact(&mut payload).await?;
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }
        match opcode {
            0x08 => return Ok(None),
            0x09 | 0x0a => continue,
            0x01 => {
                fragments.clear();
                fragments.extend_from_slice(&payload);
                capturing = true;
                if fin {
                    return Ok(Some(String::from_utf8_lossy(&fragments).into_owned()));
                }
            }
            0x00 if capturing => {
                fragments.extend_from_slice(&payload);
                if fin {
                    return Ok(Some(String::from_utf8_lossy(&fragments).into_owned()));
                }
            }
            _ => {}
        }
    }
}

fn extract_bidi_ws_url(line: &str) -> Option<String> {
    let idx = line.find("ws://")?;
    let raw = line[idx..].split_whitespace().next()?;
    let trimmed = raw.trim_end_matches(|c: char| {
        !c.is_ascii_alphanumeric() && c != '/' && c != ':' && c != '.' && c != '-' && c != '_'
    });
    let base = trimmed.trim_end_matches('/');
    if base.ends_with("/session") {
        Some(base.to_string())
    } else {
        Some(format!("{base}/session"))
    }
}

async fn bidi_call(
    backend: &mut BrowserBackend,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let BrowserBackend::FirefoxBidi {
        next_cmd_id,
        cmd_tx,
        ..
    } = backend
    else {
        return Err(CraftoriaError::Internal(
            "expected FirefoxBiDi backend".into(),
        ));
    };

    let id = next_cmd_id.fetch_add(1, Ordering::Relaxed);
    let payload = serde_json::json!({
        "id": id,
        "method": method,
        "params": params,
    })
    .to_string();
    let (tx, rx) = oneshot::channel();
    cmd_tx
        .send((id, payload, tx))
        .await
        .map_err(|_| CraftoriaError::Internal("Firefox BiDi channel closed".into()))?;
    tokio::time::timeout(Duration::from_secs(30), rx)
        .await
        .map_err(|_| CraftoriaError::ProviderTimeout(format!("Firefox BiDi '{method}' timed out")))?
        .map_err(|_| CraftoriaError::Internal("Firefox BiDi response dropped".into()))?
}

async fn bidi_navigate(backend: &mut BrowserBackend, url: &str) -> Result<()> {
    let ctx_id = match backend {
        BrowserBackend::FirefoxBidi {
            browsing_context_id,
            ..
        } => browsing_context_id.clone(),
        _ => return Err(CraftoriaError::Internal("invalid backend".into())),
    };
    let _ = bidi_call(
        backend,
        "browsingContext.navigate",
        serde_json::json!({
            "context": ctx_id,
            "url": url,
            "wait": "complete",
        }),
    )
    .await?;
    Ok(())
}

async fn bidi_eval_string(backend: &mut BrowserBackend, expression: &str) -> Result<String> {
    let ctx_id = match backend {
        BrowserBackend::FirefoxBidi {
            browsing_context_id,
            ..
        } => browsing_context_id.clone(),
        _ => return Err(CraftoriaError::Internal("invalid backend".into())),
    };
    let res = bidi_call(
        backend,
        "script.evaluate",
        serde_json::json!({
            "expression": expression,
            "target": { "context": ctx_id },
            "awaitPromise": true,
            "resultOwnership": "none",
        }),
    )
    .await?;
    Ok(res
        .get("result")
        .and_then(|r| r.get("value"))
        .map(|v| match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default())
}

async fn bidi_capture_screenshot(backend: &mut BrowserBackend) -> Result<String> {
    let ctx_id = match backend {
        BrowserBackend::FirefoxBidi {
            browsing_context_id,
            ..
        } => browsing_context_id.clone(),
        _ => return Err(CraftoriaError::Internal("invalid backend".into())),
    };
    let res = bidi_call(
        backend,
        "browsingContext.captureScreenshot",
        serde_json::json!({ "context": ctx_id }),
    )
    .await?;
    res.get("data")
        .and_then(|d| d.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| CraftoriaError::Internal("BiDi screenshot missing base64 data".into()))
}

// ============================================================================
// W3C WebDriver HTTP Helpers & Utilities
// ============================================================================

async fn wd_get_string(client: &reqwest::Client, url: &str) -> Result<String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| CraftoriaError::Internal(format!("WebDriver GET failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(CraftoriaError::Internal(format!(
            "WebDriver GET '{url}' returned {}",
            resp.status()
        )));
    }
    let val: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| CraftoriaError::Internal(format!("invalid WebDriver JSON: {e}")))?;
    Ok(val
        .get("value")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string())
}

async fn wd_execute_sync_string(
    client: &reqwest::Client,
    exec_url: &str,
    script: &str,
) -> Result<String> {
    let resp = client
        .post(exec_url)
        .json(&serde_json::json!({ "script": script, "args": [] }))
        .send()
        .await
        .map_err(|e| CraftoriaError::Internal(format!("WebDriver execute/sync failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(CraftoriaError::Internal(format!(
            "WebDriver execute/sync returned {}",
            resp.status()
        )));
    }
    let val: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| CraftoriaError::Internal(format!("invalid WebDriver JSON: {e}")))?;
    Ok(val
        .get("value")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string())
}

fn find_firefox_binary(configured: Option<&str>) -> Option<String> {
    if let Some(cfg) = configured.filter(|s| !s.trim().is_empty()) {
        return Some(cfg.to_string());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join("firefox");
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

fn create_isolated_profile_dir(session_id: &str) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("craftoria_browser_{session_id}"));
    std::fs::create_dir_all(&dir).map_err(|e| {
        CraftoriaError::Internal(format!("failed to create browser profile dir: {e}"))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

fn sanitize_filename(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with('.') {
        out = "screenshot.png".to_string();
    }
    out
}

/// Self-contained RFC 4648 Base64 decoder for WebDriver/BiDi PNG screenshots.
fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => {
                return Err(CraftoriaError::Internal(
                    "invalid base64 character in screenshot payload".to_string(),
                ));
            }
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decoder_roundtrips_png_header() {
        // "\x89PNG\r\n\x1a\n" in base64 is "iVBORw0KGgo="
        let decoded = decode_base64("iVBORw0KGgo=").unwrap();
        assert_eq!(decoded, b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn host_port_splitter_handles_ipv4_and_ipv6() {
        assert_eq!(
            split_host_port("example.com:8443", 443),
            ("example.com".to_string(), 8443)
        );
        assert_eq!(
            split_host_port("[::1]:8080", 443),
            ("::1".to_string(), 8080)
        );
        assert_eq!(
            split_host_port("169.254.169.254", 80),
            ("169.254.169.254".to_string(), 80)
        );
    }

    #[test]
    fn extract_bidi_ws_url_parses_firefox_banner() {
        let line = "WebDriver BiDi listening on ws://127.0.0.1:41234";
        assert_eq!(
            extract_bidi_ws_url(line).as_deref(),
            Some("ws://127.0.0.1:41234/session")
        );
    }
}
