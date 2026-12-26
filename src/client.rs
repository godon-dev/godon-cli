use crate::{
    ApiConfig, ApiResponse, Credential, Systemtender, SystemtenderCreateRequest,
    SystemtenderSummary, SystemtenderUpdateRequest, Target, Wish, WishSummary,
};
use anyhow::{Context, Result};
use reqwest::Client;
use std::time::Duration;

pub struct GodonClient {
    config: ApiConfig,
    client: Client,
    debug: bool,
}

impl GodonClient {
    pub fn new(
        hostname: String,
        port: u16,
        api_version: String,
        insecure: bool,
        debug: bool,
    ) -> Result<Self> {
        // 90s default (designs/2026-10-10): enough headroom for bare
        // creates and slow lists; wait modes set their own per-request
        // budget (server bound + 30).
        let mut builder = Client::builder().timeout(Duration::from_secs(90));

        if insecure {
            builder = builder.danger_accept_invalid_certs(true);
        }

        let client = builder.build().context("Failed to create HTTP client")?;

        Ok(Self {
            config: ApiConfig {
                hostname,
                port,
                api_version,
            },
            client,
            debug,
        })
    }

    fn base_url(&self) -> String {
        let scheme = if self.config.hostname.starts_with("https://") {
            "https"
        } else {
            "http"
        };

        let clean_host = self
            .config
            .hostname
            .trim_start_matches("https://")
            .trim_start_matches("http://");

        format!("{}://{}:{}", scheme, clean_host, self.config.port)
    }

    async fn handle_response<T: serde::de::DeserializeOwned>(
        &self,
        response: reqwest::Response,
    ) -> ApiResponse<T> {
        let status = response.status();

        if status.is_success() {
            match response.text().await {
                Ok(body) => {
                    if self.debug {
                        eprintln!("Raw response body: {}", body);
                    }

                    if body.is_empty() {
                        return ApiResponse::error("Empty response body");
                    }

                    match serde_json::from_str::<T>(&body) {
                        Ok(data) => ApiResponse::success(data).with_status(status.as_u16()),
                        Err(e) => {
                            if self.debug {
                                eprintln!("JSON parse error: {}", e);
                            }
                            ApiResponse::error(format!("JSON parse error: {}", e))
                                .with_status(status.as_u16())
                        }
                    }
                }
                Err(e) => ApiResponse::error(format!("Failed to read response: {}", e)),
            }
        } else {
            match response.text().await {
                Ok(body) => {
                    if self.debug {
                        eprintln!("HTTP Error Response Body: {}", body);
                    }

                    let error_msg = serde_json::from_str::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(String::from))
                        .unwrap_or_else(|| format!("HTTP Error: {}", status));

                    ApiResponse::error(error_msg).with_status(status.as_u16())
                }
                Err(_) => ApiResponse::error(format!("HTTP Error: {}", status)),
            }
        }
    }

    pub async fn list_systemtenders(&self) -> ApiResponse<Vec<SystemtenderSummary>> {
        let url = format!("{}/systemtenders", self.base_url());

        match self.client.get(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn create_systemtender(
        &self,
        request: SystemtenderCreateRequest,
    ) -> ApiResponse<SystemtenderSummary> {
        let url = format!("{}/systemtenders", self.base_url());

        if self.debug {
            eprintln!(
                "Sending JSON: {}",
                serde_json::to_string_pretty(&request).unwrap_or_default()
            );
        }

        match self.client.post(&url).json(&request).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn create_systemtender_from_yaml(
        &self,
        yaml_content: &str,
        name: &str,
    ) -> ApiResponse<SystemtenderSummary> {
        let config: serde_json::Value = match serde_yaml::from_str(yaml_content) {
            Ok(c) => c,
            Err(e) => return ApiResponse::error(format!("YAML parse error: {}", e)),
        };

        let request = SystemtenderCreateRequest {
            name: name.to_string(),
            config,
        };

        self.create_systemtender(request).await
    }

    /// Wait mode (designs/2026-10-10): ?wait=active&timeout=N. The
    /// per-request client budget is N+30 so the server's bound always
    /// expires first — a timeout answers the row AS-IS (200), never a
    /// dangling connection. Returns the full row (Systemtender), whose
    /// status carries the verdict; a name clash answers 409 + the
    /// existing row's message.
    pub async fn create_systemtender_from_yaml_wait(
        &self,
        yaml_content: &str,
        name: &str,
        timeout_secs: u64,
    ) -> ApiResponse<Systemtender> {
        let config: serde_json::Value = match serde_yaml::from_str(yaml_content) {
            Ok(c) => c,
            Err(e) => return ApiResponse::error(format!("YAML parse error: {}", e)),
        };

        let url = format!("{}/systemtenders", self.base_url());
        let request = SystemtenderCreateRequest {
            name: name.to_string(),
            config,
        };

        if self.debug {
            eprintln!(
                "Sending JSON: {}",
                serde_json::to_string_pretty(&request).unwrap_or_default()
            );
        }

        match self
            .client
            .post(&url)
            .query(&[("wait", "active"), ("timeout", &timeout_secs.to_string())])
            .timeout(Duration::from_secs(timeout_secs + 30))
            .json(&request)
            .send()
            .await
        {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn get_systemtender(&self, uuid: &str) -> ApiResponse<Systemtender> {
        let url = format!(
            "{}/systemtenders/{}",
            self.base_url(),
            urlencoding::encode(uuid)
        );

        match self.client.get(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn update_systemtender(
        &self,
        uuid: &str,
        request: SystemtenderUpdateRequest,
    ) -> ApiResponse<serde_json::Value> {
        let url = format!(
            "{}/systemtenders/{}",
            self.base_url(),
            urlencoding::encode(uuid)
        );

        match self.client.put(&url).json(&request).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn update_systemtender_from_yaml(
        &self,
        uuid: &str,
        yaml_content: &str,
        force: bool,
    ) -> ApiResponse<serde_json::Value> {
        let config: serde_json::Value = match serde_yaml::from_str(yaml_content) {
            Ok(c) => c,
            Err(e) => return ApiResponse::error(format!("YAML parse error: {}", e)),
        };

        let request = SystemtenderUpdateRequest {
            config,
            force: if force { Some(true) } else { None },
        };

        self.update_systemtender(uuid, request).await
    }

    pub async fn delete_systemtender(
        &self,
        uuid: &str,
        force: bool,
    ) -> ApiResponse<serde_json::Value> {
        let mut url = format!(
            "{}/systemtenders/{}",
            self.base_url(),
            urlencoding::encode(uuid)
        );

        if force {
            url.push_str("?force=true");
        }

        match self.client.delete(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn stop_systemtender(&self, uuid: &str) -> ApiResponse<serde_json::Value> {
        let url = format!(
            "{}/systemtenders/{}/stop",
            self.base_url(),
            urlencoding::encode(uuid)
        );

        match self.client.post(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn start_systemtender(&self, uuid: &str) -> ApiResponse<serde_json::Value> {
        let url = format!(
            "{}/systemtenders/{}/start",
            self.base_url(),
            urlencoding::encode(uuid)
        );

        match self.client.post(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    // ─── Wishes ────────────────────────────────────────────────

    pub async fn list_wishes(&self) -> ApiResponse<Vec<WishSummary>> {
        let url = format!("{}/wishes", self.base_url());

        match self.client.get(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn declare_wish(&self, wish: serde_json::Value) -> ApiResponse<Wish> {
        // wish-shape freedom: the body is the declarer's own, forwarded
        // verbatim - the controller validates the grammar (the door)
        let url = format!("{}/wishes", self.base_url());

        if self.debug {
            eprintln!(
                "Sending JSON: {}",
                serde_json::to_string_pretty(&wish).unwrap_or_default()
            );
        }

        match self.client.post(&url).json(&wish).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn declare_wish_from_yaml(&self, yaml_content: &str) -> ApiResponse<Wish> {
        let parsed: serde_yaml::Value = match serde_yaml::from_str(yaml_content) {
            Ok(w) => w,
            Err(e) => return ApiResponse::error(format!("YAML parse error: {}", e)),
        };
        let wish = match serde_json::to_value(&parsed) {
            Ok(v) => v,
            Err(e) => return ApiResponse::error(format!("YAML to JSON error: {}", e)),
        };

        self.declare_wish(wish).await
    }

    pub async fn get_wish(&self, wish_id: &str) -> ApiResponse<Wish> {
        let url = format!("{}/wishes/{}", self.base_url(), wish_id);

        match self.client.get(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn close_wish(&self, wish_id: &str) -> ApiResponse<Wish> {
        let url = format!("{}/wishes/{}/close", self.base_url(), wish_id);

        match self.client.post(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn update_wish(&self, wish_id: &str, body: serde_json::Value) -> ApiResponse<Wish> {
        let url = format!("{}/wishes/{}/update", self.base_url(), wish_id);

        match self.client.post(&url).json(&body).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn delete_wish(&self, wish_id: &str) -> ApiResponse<serde_json::Value> {
        let url = format!("{}/wishes/{}", self.base_url(), wish_id);

        match self.client.delete(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    // ─── Positions ──────────────────────────────────────────────

    pub async fn get_positions(&self) -> ApiResponse<serde_json::Value> {
        // the standing picture is the door's own object - rows as they
        // stand, derived fresh on every read; shown, not reshaped
        let url = format!("{}/positions", self.base_url());

        match self.client.get(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    // ─── The wirkwit (the measured map) ────────────────────────

    pub async fn get_wirkwit(&self) -> ApiResponse<serde_json::Value> {
        // the map as it stands - every node and characterized edge
        // believed in; shown as read, never reshaped
        self.get_json("/wirkwit").await
    }

    pub async fn get_wirkwit_curves(&self) -> ApiResponse<serde_json::Value> {
        // every measured response curve, with its bars
        self.get_json("/wirkwit/curves").await
    }

    pub async fn get_wirkwit_artifact(&self) -> ApiResponse<serde_json::Value> {
        // the map persisted at last build - the citable object
        self.get_json("/wirkwit/artifact").await
    }

    pub async fn predict_wirkwit(
        &self,
        body: serde_json::Value,
        multihop: bool,
    ) -> ApiResponse<serde_json::Value> {
        // reads never touch the system: the ask is answered from the
        // measured curves (one hop, or composed along the chain)
        let path = if multihop {
            "/wirkwit/predict/multihop"
        } else {
            "/wirkwit/predict"
        };
        let url = format!("{}{}", self.base_url(), path);

        if self.debug {
            eprintln!(
                "Sending JSON: {}",
                serde_json::to_string_pretty(&body).unwrap_or_default()
            );
        }

        match self.client.post(&url).json(&body).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn get_wirkwit_impact(&self, id: &str) -> ApiResponse<serde_json::Value> {
        // what a systemtender's probing has moved across the map
        self.get_json(&format!("/wirkwit/impact/{}", id)).await
    }

    pub async fn get_wirkwit_causes(&self, id: &str) -> ApiResponse<serde_json::Value> {
        // the measured causes upstream of a systemtender's nodes
        self.get_json(&format!("/wirkwit/causes/{}", id)).await
    }

    async fn get_json(&self, path: &str) -> ApiResponse<serde_json::Value> {
        let url = format!("{}{}", self.base_url(), path);
        match self.client.get(&url).send().await {
            Ok(response) => self.handle_response(response).await,
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn list_credentials(&self) -> ApiResponse<Vec<Credential>> {
        let url = format!("{}/credentials", self.base_url());

        match self.client.get(&url).send().await {
            Ok(response) => {
                let status = response.status();

                if status.is_success() {
                    match response.text().await {
                        Ok(body) => {
                            let json: serde_json::Value = match serde_json::from_str(&body) {
                                Ok(j) => j,
                                Err(e) => {
                                    return ApiResponse::error(format!("JSON parse error: {}", e))
                                }
                            };

                            let credentials: Vec<Credential> = if json.is_array() {
                                match serde_json::from_value(json) {
                                    Ok(c) => c,
                                    Err(e) => {
                                        return ApiResponse::error(format!("Parse error: {}", e))
                                    }
                                }
                            } else if let Some(arr) = json.get("credentials") {
                                match serde_json::from_value(arr.clone()) {
                                    Ok(c) => c,
                                    Err(e) => {
                                        return ApiResponse::error(format!("Parse error: {}", e))
                                    }
                                }
                            } else {
                                return ApiResponse::error("Unexpected response format");
                            };

                            ApiResponse::success(credentials)
                        }
                        Err(e) => ApiResponse::error(e.to_string()),
                    }
                } else {
                    ApiResponse::error(format!("HTTP Error: {}", status))
                }
            }
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn create_credential(
        &self,
        credential_data: serde_json::Value,
    ) -> ApiResponse<Credential> {
        let url = format!("{}/credentials", self.base_url());

        match self.client.post(&url).json(&credential_data).send().await {
            Ok(response) => {
                let status = response.status();

                if status.is_success() {
                    match response.text().await {
                        Ok(body) => match serde_json::from_str::<Credential>(&body) {
                            Ok(cred) => ApiResponse::success(cred),
                            Err(e) => ApiResponse::error(format!("Parse error: {}", e)),
                        },
                        Err(e) => ApiResponse::error(e.to_string()),
                    }
                } else {
                    ApiResponse::error(format!("HTTP Error: {}", status))
                }
            }
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn get_credential(&self, credential_id: &str) -> ApiResponse<Credential> {
        let url = format!(
            "{}/credentials/{}",
            self.base_url(),
            urlencoding::encode(credential_id)
        );

        match self.client.get(&url).send().await {
            Ok(response) => {
                let status = response.status();

                if status.is_success() {
                    match response.text().await {
                        Ok(body) => match serde_json::from_str::<Credential>(&body) {
                            Ok(cred) => ApiResponse::success(cred),
                            Err(e) => ApiResponse::error(format!("Parse error: {}", e)),
                        },
                        Err(e) => ApiResponse::error(e.to_string()),
                    }
                } else {
                    ApiResponse::error(format!("HTTP Error: {}", status))
                }
            }
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn delete_credential(&self, credential_id: &str) -> ApiResponse<serde_json::Value> {
        let url = format!(
            "{}/credentials/{}",
            self.base_url(),
            urlencoding::encode(credential_id)
        );

        match self.client.delete(&url).send().await {
            Ok(response) => {
                let status = response.status();

                if status.is_success() {
                    match response.text().await {
                        Ok(body) => match serde_json::from_str(&body) {
                            Ok(v) => ApiResponse::success(v),
                            Err(e) => ApiResponse::error(format!("Parse error: {}", e)),
                        },
                        Err(e) => ApiResponse::error(e.to_string()),
                    }
                } else {
                    ApiResponse::error(format!("HTTP Error: {}", status))
                }
            }
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn create_credential_from_yaml(&self, yaml_content: &str) -> ApiResponse<Credential> {
        let yaml_data: std::collections::HashMap<String, String> =
            match serde_yaml::from_str(yaml_content) {
                Ok(d) => d,
                Err(e) => return ApiResponse::error(format!("YAML parse error: {}", e)),
            };

        let name = match yaml_data.get("name") {
            Some(n) => n.clone(),
            None => return ApiResponse::error("Missing required field: name"),
        };

        let credential_type = match yaml_data.get("credentialType") {
            Some(t) => t.clone(),
            None => return ApiResponse::error("Missing required field: credentialType"),
        };

        let content = match yaml_data.get("content") {
            Some(c) => c.clone(),
            None => return ApiResponse::error("Missing required field: content"),
        };

        let description = yaml_data.get("description").cloned().unwrap_or_default();

        let credential_data = serde_json::json!({
            "name": name,
            "credentialType": credential_type,
            "description": description,
            "content": content
        });

        self.create_credential(credential_data).await
    }

    pub async fn list_targets(&self) -> ApiResponse<Vec<Target>> {
        let url = format!("{}/targets", self.base_url());

        match self.client.get(&url).send().await {
            Ok(response) => {
                let status = response.status();

                if status.is_success() {
                    match response.text().await {
                        Ok(body) => {
                            let json: serde_json::Value = match serde_json::from_str(&body) {
                                Ok(j) => j,
                                Err(e) => {
                                    return ApiResponse::error(format!("JSON parse error: {}", e))
                                }
                            };

                            let targets: Vec<Target> = if json.is_array() {
                                match serde_json::from_value(json) {
                                    Ok(t) => t,
                                    Err(e) => {
                                        return ApiResponse::error(format!("Parse error: {}", e))
                                    }
                                }
                            } else if let Some(arr) = json.get("targets") {
                                match serde_json::from_value(arr.clone()) {
                                    Ok(t) => t,
                                    Err(e) => {
                                        return ApiResponse::error(format!("Parse error: {}", e))
                                    }
                                }
                            } else {
                                return ApiResponse::error("Unexpected response format");
                            };

                            ApiResponse::success(targets)
                        }
                        Err(e) => ApiResponse::error(e.to_string()),
                    }
                } else {
                    ApiResponse::error(format!("HTTP Error: {}", status))
                }
            }
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn create_target(&self, target_data: serde_json::Value) -> ApiResponse<Target> {
        let url = format!("{}/targets", self.base_url());

        match self.client.post(&url).json(&target_data).send().await {
            Ok(response) => {
                let status = response.status();

                if status.is_success() {
                    match response.text().await {
                        Ok(body) => match serde_json::from_str::<Target>(&body) {
                            Ok(target) => ApiResponse::success(target),
                            Err(e) => ApiResponse::error(format!("Parse error: {}", e)),
                        },
                        Err(e) => ApiResponse::error(e.to_string()),
                    }
                } else {
                    ApiResponse::error(format!("HTTP Error: {}", status))
                }
            }
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn get_target(&self, target_id: &str) -> ApiResponse<Target> {
        let url = format!(
            "{}/targets/{}",
            self.base_url(),
            urlencoding::encode(target_id)
        );

        match self.client.get(&url).send().await {
            Ok(response) => {
                let status = response.status();

                if status.is_success() {
                    match response.text().await {
                        Ok(body) => match serde_json::from_str::<Target>(&body) {
                            Ok(target) => ApiResponse::success(target),
                            Err(e) => ApiResponse::error(format!("Parse error: {}", e)),
                        },
                        Err(e) => ApiResponse::error(e.to_string()),
                    }
                } else {
                    ApiResponse::error(format!("HTTP Error: {}", status))
                }
            }
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn delete_target(&self, target_id: &str) -> ApiResponse<serde_json::Value> {
        let url = format!(
            "{}/targets/{}",
            self.base_url(),
            urlencoding::encode(target_id)
        );

        match self.client.delete(&url).send().await {
            Ok(response) => {
                let status = response.status();

                if status.is_success() {
                    match response.text().await {
                        Ok(body) => match serde_json::from_str(&body) {
                            Ok(v) => ApiResponse::success(v),
                            Err(e) => ApiResponse::error(format!("Parse error: {}", e)),
                        },
                        Err(e) => ApiResponse::error(e.to_string()),
                    }
                } else {
                    ApiResponse::error(format!("HTTP Error: {}", status))
                }
            }
            Err(e) => ApiResponse::error(e.to_string()),
        }
    }

    pub async fn create_target_from_yaml(&self, yaml_content: &str) -> ApiResponse<Target> {
        let yaml_data: std::collections::HashMap<String, serde_yaml::Value> =
            match serde_yaml::from_str(yaml_content) {
                Ok(d) => d,
                Err(e) => return ApiResponse::error(format!("YAML parse error: {}", e)),
            };

        let name = match yaml_data.get("name").and_then(|v| v.as_str()) {
            Some(n) => n.to_string(),
            None => return ApiResponse::error("Missing required field: name"),
        };

        let target_type = match yaml_data.get("targetType").and_then(|v| v.as_str()) {
            Some(t) => t.to_string(),
            None => return ApiResponse::error("Missing required field: targetType"),
        };

        let spec = match yaml_data.get("spec") {
            Some(s) => serde_json::to_value(s).unwrap_or_else(|_| serde_json::json!({})),
            None => return ApiResponse::error("Missing required field: spec"),
        };

        let mut target_data = serde_json::json!({
            "name": name,
            "targetType": target_type,
            "spec": spec
        });

        if let Some(m) = yaml_data.get("metadata") {
            target_data["metadata"] =
                serde_json::to_value(m).unwrap_or_else(|_| serde_json::json!({}));
        }

        self.create_target(target_data).await
    }
}
