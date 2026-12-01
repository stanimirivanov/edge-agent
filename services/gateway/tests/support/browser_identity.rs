use std::{collections::HashMap, io, net::SocketAddr, sync::Arc};

use axum::{Router, serve::Listener};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustls::pki_types::PrivatePkcs8KeyDer;
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

struct HttpsListener {
    tcp: TcpListener,
    tls: TlsAcceptor,
}

impl Listener for HttpsListener {
    type Io = TlsStream<tokio::net::TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (socket, addr) = Listener::accept(&mut self.tcp).await;
            if let Ok(stream) = self.tls.accept(socket).await {
                return (stream, addr);
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

pub const ISSUER: &str = "https://identity.invalid";
pub const API_AUDIENCE: &str = "invented-api-audience";
pub const SUBJECT: &str = "invented-browser-subject";
pub const CLIENT_ID: &str = "synthetic:client";
pub const CLIENT_SECRET: &str = "fixture/secret +";

pub struct Provider {
    pub endpoint: String,
    ca_pem: String,
    task: JoinHandle<io::Result<()>>,
}

impl Provider {
    pub async fn start(router: Router) -> Result<Self, Box<dyn std::error::Error>> {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
        let ca_pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            STANDARD.encode(cert.der())
        );
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
        )?;
        let listener = HttpsListener {
            tcp: TcpListener::bind("127.0.0.1:0").await?,
            tls: TlsAcceptor::from(Arc::new(tls)),
        };
        let endpoint = format!("https://{}/introspect", listener.local_addr()?);
        let task = tokio::spawn(async move { axum::serve(listener, router).await });
        Ok(Self {
            endpoint,
            ca_pem,
            task,
        })
    }

    pub fn configuration(&self) -> HashMap<&'static str, String> {
        HashMap::from([
            (
                "EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_URL",
                self.endpoint.clone(),
            ),
            ("EDGEAGENT_GATEWAY_BROWSER_ISSUER", ISSUER.into()),
            (
                "EDGEAGENT_GATEWAY_BROWSER_API_AUDIENCE",
                API_AUDIENCE.into(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CLIENT_ID",
                CLIENT_ID.into(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CLIENT_SECRET",
                CLIENT_SECRET.into(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_SUBJECTS",
                serde_json::json!([SUBJECT]).to_string(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CA_PEM",
                self.ca_pem.clone(),
            ),
        ])
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.task.abort();
    }
}
