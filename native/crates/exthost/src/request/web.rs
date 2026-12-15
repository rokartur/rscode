//! The requests of the workbench in the browser. shortcut: none is sent; `fetch` is asynchronous and this API is not.

use super::{Request, Response, SessionProxy};

pub(super) fn resolve_proxy_with(_url: &str, _proxy: Option<&SessionProxy>) -> Option<String> {
    None
}

pub(super) fn lookup_kerberos_authorization(_spn: &str) -> anyhow::Result<String> {
    anyhow::bail!("no Kerberos in the browser")
}

pub(super) fn send(options: &Request, _proxy: Option<&SessionProxy>, _proxy_authorization: Option<&str>) -> anyhow::Result<Response> {
    anyhow::bail!("no request leaves the page: {}", options.url)
}
