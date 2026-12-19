//! Explicit public-client authorization code flow. Tokens live only in the current MCP client.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::{
    net::TcpListener,
    sync::atomic::{AtomicBool, Ordering},
};
use url::Url;

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    client_id: String,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    redirect_port: u16,
}
fn nonce() -> Result<String, String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "Cannot initialize OAuth")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}
fn callback(line: &str, state: &str) -> Option<Result<String, String>> {
    let mut parts = line.split_ascii_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let path = parts.next()?;
    if !path.starts_with("/callback?") {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
    let single = |key: &str| {
        let mut values = url.query_pairs().filter(|(k, _)| k == key);
        let value = values.next()?.1.into_owned();
        (values.next().is_none() && !value.is_empty()).then_some(value)
    };
    if single("state")? != state {
        return None;
    }
    if url.query_pairs().any(|(k, _)| k == "error") {
        return Some(Err("OAuth authorization denied".into()));
    }
    Some(single("code").ok_or_else(|| "Invalid OAuth callback".into()))
}
impl Config {
    pub(super) fn valid(&self) -> bool {
        !self.client_id.trim().is_empty()
            && !self.client_id.chars().any(char::is_control)
            && !self.scope.chars().any(char::is_control)
            && [&self.authorization_endpoint, &self.token_endpoint]
                .iter()
                .all(|raw| http::endpoint(raw).is_some_and(|u| u.query().is_none()))
    }
    pub(super) fn description(&self) -> String {
        let origin = |raw: &str| {
            http::endpoint(raw)
                .map(|u| u.origin().ascii_serialization())
                .unwrap_or_default()
        };
        format!(
            " · OAuth browser sign-in at {} · token issuer {} · scope: {}",
            origin(&self.authorization_endpoint),
            origin(&self.token_endpoint),
            if self.scope.is_empty() {
                "default"
            } else {
                &self.scope
            }
        )
    }
    pub(super) fn authorize(&self, resource: &str, cancel: &AtomicBool) -> Result<String, String> {
        self.flow(resource, cancel, |url| {
            // A synchronous opener can wait for the callback page itself.
            open::that_detached(url.as_str()).map_err(|_| "Cannot launch browser for OAuth".into())
        })
    }
    fn flow(
        &self,
        resource: &str,
        cancel: &AtomicBool,
        launch: impl FnOnce(&Url) -> Result<(), String>,
    ) -> Result<String, String> {
        if !self.valid() {
            return Err("Invalid OAuth configuration".into());
        }
        let mut resource = http::endpoint(resource).ok_or("Invalid MCP resource")?;
        resource.set_query(None);
        let mut url = http::endpoint(&self.authorization_endpoint).ok_or(INVALID)?;
        let socket = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, self.redirect_port))
            .map_err(|_| "OAuth redirect port unavailable")?;
        socket.set_nonblocking(true).map_err(|_| CLOSED)?;
        let redirect = format!(
            "http://{}/callback",
            socket.local_addr().map_err(|_| CLOSED)?
        );
        let state = nonce()?;
        let verifier = nonce()?;
        let common = [
            ("client_id", self.client_id.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("resource", resource.as_str()),
        ];
        url.query_pairs_mut()
            .extend_pairs(common)
            .append_pair("response_type", "code")
            .append_pair("state", &state)
            .append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &challenge(&verifier));
        if !self.scope.is_empty() {
            url.query_pairs_mut().append_pair("scope", &self.scope);
        }
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        launch(&url)?;
        let deadline = Instant::now() + Duration::from_secs(120);
        let code = loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            if Instant::now() >= deadline {
                return Err("OAuth sign-in timed out".into());
            }
            let (mut stream, _) = match socket.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(40));
                    continue;
                }
                Err(_) => return Err("OAuth callback failed".into()),
            };
            stream
                .set_read_timeout(Some(Duration::from_millis(800)))
                .map_err(|_| CLOSED)?;
            stream
                .set_write_timeout(Some(Duration::from_millis(800)))
                .map_err(|_| CLOSED)?;
            let mut buffer = [0; 8192];
            let mut used = 0;
            while used < buffer.len()
                && !buffer[..used].windows(4).any(|w| w == b"\r\n\r\n")
                && Instant::now() < deadline
                && !cancel.load(Ordering::SeqCst)
            {
                match stream.read(&mut buffer[used..]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => used += n,
                }
            }
            let result = std::str::from_utf8(&buffer[..used])
                .ok()
                .and_then(|s| s.lines().next())
                .and_then(|line| callback(line, &state));
            let status = if result.is_some() {
                "200 OK"
            } else {
                "400 Bad Request"
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nReturn to the Agents window to check sign-in."
            );
            if let Some(result) = result {
                break result?;
            }
        };
        drop(socket);
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(common)
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", &code)
            .append_pair("code_verifier", &verifier)
            .finish();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .max_redirects(0)
            .proxy(None)
            .build()
            .into();
        let mut response = agent
            .post(&self.token_endpoint)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(body.as_bytes())
            .map_err(|_| "OAuth token exchange failed")?;
        if !response.status().is_success() {
            return Err("OAuth exchange rejected".into());
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| CLOSED)?;
        if bytes.len() > 65536 {
            return Err(INVALID.into());
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if !value["token_type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("bearer"))
        {
            return Err("Expected OAuth bearer token".into());
        }
        value["access_token"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 8185 && s.bytes().all(|b| b.is_ascii_graphic()))
            .map(String::from)
            .ok_or_else(|| "Invalid OAuth response".into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn state_and_pkce() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert!(callback("GET /callback?state=x&code=y HTTP/1.1", "bad").is_none());
        assert!(callback("GET /callback?state=x&state=x&code=y HTTP/1.1", "x").is_none());
        assert!(
            callback("GET /callback?state=x&error=access_denied HTTP/1.1", "x")
                .unwrap()
                .is_err()
        );
    }
    #[test]
    fn browser_and_exchange_loopback() {
        let issuer = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", issuer.local_addr().unwrap());
        let cfg = Config {
            authorization_endpoint: format!("{base}/authorize"),
            token_endpoint: format!("{base}/token"),
            client_id: "fixture".into(),
            scope: "read".into(),
            redirect_port: 0,
        };
        let token = cfg
            .flow(
                "https://example.org/mcp?private=1",
                &AtomicBool::new(false),
                |url| {
                    let fields: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
                    assert_eq!(fields["resource"], "https://example.org/mcp");
                    let redirect = Url::parse(&fields["redirect_uri"]).unwrap();
                    let mut browser =
                        std::net::TcpStream::connect(("127.0.0.1", redirect.port().unwrap()))
                            .unwrap();
                    write!(
                        browser,
                        "GET /callback?state={}&code=fixture HTTP/1.1\r\nHost: localhost\r\n\r\n",
                        fields["state"]
                    )
                    .unwrap();
                    std::thread::spawn(move || {
                        let (mut stream, _) = issuer.accept().unwrap();
                        let mut reader = BufReader::new(&stream);
                        let mut len = 0;
                        for line in reader.by_ref().lines() {
                            let line = line.unwrap().to_lowercase();
                            if line.is_empty() {
                                break;
                            }
                            if let Some(s) = line.strip_prefix("content-length:") {
                                len = s.trim().parse().unwrap();
                            }
                        }
                        let mut data = vec![0; len];
                        reader.read_exact(&mut data).unwrap();
                        let form: BTreeMap<_, _> =
                            url::form_urlencoded::parse(&data).into_owned().collect();
                        assert_eq!(challenge(&form["code_verifier"]), fields["code_challenge"]);
                        assert_eq!(form["code"], "fixture");
                        let body = r#"{"token_type":"Bearer","access_token":"fixture"}"#;
                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        )
                        .unwrap();
                    });
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(token, "fixture");
    }
}
