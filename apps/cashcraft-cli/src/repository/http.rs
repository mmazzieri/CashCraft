use anyhow::{Context, Result, ensure};
use cashcraft_engine::i18n::tr;
use craft_repository_protocol::{Endpoint, JSON, Method, Request, Response};
use std::time::Duration;
use ureq::{
    http::Uri,
    tls::{Certificate, RootCerts, TlsConfig},
};

pub(super) struct Http {
    url: String,
    agent: ureq::Agent,
}
pub(super) fn origin(url: &str) -> Result<String> {
    let uri: Uri = url.parse()?;
    let scheme = uri.scheme_str().context(tr("missing scheme"))?;
    let authority = uri.authority().context(tr("missing authority"))?;
    ensure!(
        !authority.as_str().contains('@')
            && uri.query().is_none()
            && uri.path() == "/"
            && (scheme == "https" || (scheme == "http" && matches!(authority.host(), "127.0.0.1" | "[::1]"))),
        tr("use an HTTPS origin or an HTTP loopback address")
    );
    Ok(format!("{scheme}://{authority}"))
}
impl Http {
    pub fn new(url: &str) -> Result<Self> {
        let url = origin(url)?;
        let certs = rustls_native_certs::load_native_certs().certs;
        let roots = certs.iter().map(|c| Certificate::from_der(c.as_ref()).to_owned()).collect();
        let agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .timeout_connect(Some(Duration::from_secs(10)))
            .tls_config(TlsConfig::builder().root_certs(RootCerts::Specific(std::sync::Arc::new(roots))).build())
            .build()
            .into();
        Ok(Self { url, agent })
    }
    fn call(&self, r: Request) -> Result<Response> {
        let method = match r.method {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        };
        let mut b = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{}", self.url, r.path))
            .header("Content-Type", JSON);
        if let Some(t) = r.token {
            b = b.header("Authorization", format!("Bearer {t}"));
        }
        let mut answer = self.agent.run(b.body(r.body)?)?;
        let status = answer.status().as_u16();
        let body = answer.body_mut().with_config().limit(96 * 1024 * 1024).read_to_vec()?;
        Ok(Response { status, content_type: JSON, body })
    }
}
impl Endpoint for Http {
    fn handle(&mut self, r: Request) -> Response {
        self.call(r).unwrap_or_else(|_| Response::error(503, "unavailable", tr("cannot contact Craft Repository")))
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn restrict_origins() {
        for url in [
            "http://example.org",
            "https://name@site",
            "http://127.0.0.1.attacker",
            "https://site/path",
            "https://site/?q",
        ] {
            assert!(super::origin(url).is_err());
        }
        assert_eq!(super::origin("https://site/").unwrap(), "https://site");
        assert!(super::origin("http://127.0.0.1:8080").is_ok());
    }
}
