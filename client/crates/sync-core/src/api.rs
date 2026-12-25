//! HTTP API client for CloudCove Server (`/v1/*`).

use crate::framing::{decode_batch, decode_framed, encode_batch, encode_framed};
use crate::objects::Kind;
use anyhow::{Context, Result, anyhow, bail};
use reqwest::{Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const HEADER_OBJECT: &str = "CloudCove-Object";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Head {
    pub commit: Option<String>,
    pub seq: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub quota_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Usage {
    pub current: u64,
    pub history: u64,
    pub quota: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MeResponse {
    pub user: UserInfo,
    pub usage: Usage,
    pub storage: String,
    pub webdav_url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthResponse {
    pub token: String,
    pub user: UserInfo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LibraryInfo {
    pub id: String,
    pub name: String,
    pub head: Option<String>,
    pub seq: u64,
    pub bytes: u64,
    pub files: u64,
    pub created: u64,
    pub updated: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub before: Option<String>,
    pub sha: Option<String>,
    pub size: u64,
    pub mtime: Option<u64>,
    pub chunks: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChangesHead {
    pub head: Head,
    pub to: Option<String>,
    pub changes: Option<Vec<ChangedFile>>,
}

#[derive(Debug)]
pub enum MoveOutcome {
    Moved(Head),
    HeadMoved(Head),
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    error: ApiErrBody,
}

#[derive(Deserialize)]
struct ApiErrBody {
    code: String,
    message: String,
    head: Option<Head>,
}

#[derive(Clone)]
pub struct ApiClient {
    http: Client,
    base_url: String,
    token: Option<String>,
}

impl ApiClient {
    pub fn new(base_url: &str, token: Option<String>) -> Result<Self> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .build()?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            token,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    fn req(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self.http.request(method, format!("{}{path}", self.base_url));
        if let Some(tok) = &self.token {
            r = r.bearer_auth(tok);
        }
        r
    }

    async fn parse_error(resp: reqwest::Response) -> anyhow::Error {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if let Ok(env) = serde_json::from_str::<ErrorEnvelope>(&text) {
            return anyhow!("{} ({}): {}", env.error.code, status.as_u16(), env.error.message);
        }
        anyhow!("HTTP {}: {}", status.as_u16(), text)
    }

    pub async fn login(
        base_url: &str,
        username: &str,
        password: &str,
        device_id: &str,
        device_name: &str,
    ) -> Result<AuthResponse> {
        let client = Self::new(base_url, None)?;
        let resp = client
            .req(Method::POST, "/v1/auth/login")
            .json(&serde_json::json!({
                "username": username,
                "password": password,
                "kind": "client",
                "device_id": device_id,
                "device_name": device_name,
            }))
            .send()
            .await
            .context("连接服务器失败")?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn register(
        base_url: &str,
        username: &str,
        password: &str,
        display_name: &str,
        device_id: &str,
        device_name: &str,
    ) -> Result<AuthResponse> {
        let client = Self::new(base_url, None)?;
        let resp = client
            .req(Method::POST, "/v1/auth/register")
            .json(&serde_json::json!({
                "username": username,
                "password": password,
                "display_name": display_name,
                "kind": "client",
                "device_id": device_id,
                "device_name": device_name,
            }))
            .send()
            .await
            .context("连接服务器失败")?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn logout(&self) -> Result<()> {
        let _ = self.req(Method::POST, "/v1/auth/logout").send().await;
        Ok(())
    }

    pub async fn me(&self) -> Result<MeResponse> {
        let resp = self.req(Method::GET, "/v1/me").send().await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn list_libraries(&self) -> Result<Vec<LibraryInfo>> {
        #[derive(Deserialize)]
        struct Wrap {
            libraries: Vec<LibraryInfo>,
        }
        let resp = self.req(Method::GET, "/v1/libraries").send().await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json::<Wrap>().await?.libraries)
    }

    pub async fn create_library(&self, name: &str) -> Result<LibraryInfo> {
        let resp = self
            .req(Method::POST, "/v1/libraries")
            .json(&serde_json::json!({ "name": name }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn get_head(&self, library_id: &str) -> Result<Head> {
        let resp = self
            .req(Method::GET, &format!("/v1/libraries/{library_id}/head"))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn missing_objects(&self, shas: &[String]) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Resp {
            missing: Vec<String>,
        }
        let mut all = Vec::new();
        for chunk in shas.chunks(900) {
            let resp = self
                .req(Method::POST, "/v1/objects/missing")
                .json(&serde_json::json!({ "shas": chunk }))
                .send()
                .await?;
            if !resp.status().is_success() {
                return Err(Self::parse_error(resp).await);
            }
            all.extend(resp.json::<Resp>().await?.missing);
        }
        Ok(all)
    }

    pub async fn put_object(&self, sha: &str, kind: Kind, bytes: Vec<u8>) -> Result<()> {
        let resp = self
            .req(Method::PUT, &format!("/v1/objects/{sha}"))
            .header(HEADER_OBJECT, kind.as_str())
            .header("Content-Type", "application/octet-stream")
            .body(bytes)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(())
    }

    pub async fn get_object(&self, sha: &str) -> Result<(Kind, Vec<u8>)> {
        let resp = self
            .req(Method::GET, &format!("/v1/objects/{sha}"))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        let kind = resp
            .headers()
            .get(HEADER_OBJECT)
            .and_then(|v| v.to_str().ok())
            .and_then(Kind::parse)
            .unwrap_or(Kind::Blob);
        let bytes = resp.bytes().await?.to_vec();
        Ok((kind, bytes))
    }

    pub async fn upload_batch(&self, objects: &[(String, Kind, Vec<u8>)]) -> Result<()> {
        if objects.is_empty() {
            return Ok(());
        }
        let body = encode_batch(objects);
        let resp = self
            .req(Method::POST, "/v1/objects/upload")
            .header("Content-Type", "application/octet-stream")
            .body(body)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(())
    }

    pub async fn batch_download(&self, shas: &[String]) -> Result<Vec<(String, Kind, Vec<u8>)>> {
        if shas.is_empty() {
            return Ok(Vec::new());
        }
        let resp = self
            .req(Method::POST, "/v1/objects/batch")
            .json(&serde_json::json!({ "shas": shas }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        let bytes = resp.bytes().await?;
        decode_batch(&bytes)
    }

    pub async fn move_head(
        &self,
        library_id: &str,
        expect: Option<&str>,
        commit: &str,
    ) -> Result<MoveOutcome> {
        let resp = self
            .req(Method::POST, &format!("/v1/libraries/{library_id}/head"))
            .json(&serde_json::json!({ "expect": expect, "commit": commit }))
            .send()
            .await?;
        Self::parse_move_response(resp).await
    }

    pub async fn push_commit_framed(
        &self,
        library_id: &str,
        expect: Option<&str>,
        commit: &str,
        objects: &[(String, Kind, Vec<u8>)],
    ) -> Result<MoveOutcome> {
        #[derive(Serialize)]
        struct PushHead<'a> {
            expect: Option<&'a str>,
            commit: &'a str,
        }
        let body = encode_framed(&PushHead { expect, commit }, objects);
        let resp = self
            .req(Method::POST, &format!("/v1/libraries/{library_id}/commit"))
            .header("Content-Type", "application/octet-stream")
            .body(body)
            .send()
            .await?;
        Self::parse_move_response(resp).await
    }

    async fn parse_move_response(resp: reqwest::Response) -> Result<MoveOutcome> {
        if resp.status().is_success() {
            return Ok(MoveOutcome::Moved(resp.json().await?));
        }
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status == StatusCode::CONFLICT
            && let Ok(env) = serde_json::from_str::<ErrorEnvelope>(&text)
            && env.error.code == "head_moved"
            && let Some(head) = env.error.head
        {
            return Ok(MoveOutcome::HeadMoved(head));
        }
        if let Ok(env) = serde_json::from_str::<ErrorEnvelope>(&text) {
            bail!("{} ({}): {}", env.error.code, status.as_u16(), env.error.message);
        }
        bail!("HTTP {}: {}", status.as_u16(), text)
    }

    pub async fn pull_changes(
        &self,
        library_id: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<(ChangesHead, Vec<(String, Kind, Vec<u8>)>)> {
        let resp = self
            .req(Method::POST, &format!("/v1/libraries/{library_id}/changes"))
            .json(&serde_json::json!({ "from": from, "to": to }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        let bytes = resp.bytes().await?;
        decode_framed(&bytes)
    }
}
