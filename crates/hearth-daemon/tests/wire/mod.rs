//! Keep a signed request, including its headers, to send the very same bytes again.

#![allow(dead_code)] // Each test file uses a part of this.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use hearth_client::auth::{
    MEMBER_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, answer_payload, request_payload,
};
use hearth_client::{Client, Credentials, PeerClient};
use hearth_core::{SecretKey, verify_signature};
use hearth_daemon::{broker_key, router};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

use crate::home::{AWAY, HOME, Home, Node, THIRD, open};

pub struct Server {
    pub address: SocketAddr,
    pub key: String,
}

pub async fn start(home: &Home) -> Server {
    let app = router(Arc::new(open(&home.config)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let key = broker_key(&home.config.data_dir).unwrap().public_key();
    Server { address, key }
}

pub struct Message {
    pub bytes: Vec<u8>,
    signature: String,
}

pub fn ask(method: &str, path: &str, body: &[u8]) -> Message {
    signed_at(
        AWAY,
        &SecretKey::from_seed([10; 32]),
        method,
        path,
        body,
        Utc::now(),
    )
}

pub fn signed_at(
    name: &str,
    key: &SecretKey,
    method: &str,
    path: &str,
    body: &[u8],
    when: DateTime<Utc>,
) -> Message {
    signed_for(HOME, name, key, method, path, body, when)
}

pub fn signed_for(
    domain: &str,
    name: &str,
    key: &SecretKey,
    method: &str,
    path: &str,
    body: &[u8],
    when: DateTime<Utc>,
) -> Message {
    let ms = when.timestamp_millis();
    let signature = key.sign(&request_payload(domain, name, method, path, ms, body));
    let headers = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
         {MEMBER_HEADER}: {name}\r\n{TIMESTAMP_HEADER}: {ms}\r\n\
         {SIGNATURE_HEADER}: {signature}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut bytes = headers.into_bytes();
    bytes.extend_from_slice(body);
    Message { bytes, signature }
}

impl Server {
    pub fn peer(&self, domain: &str) -> PeerClient {
        let seed = match domain {
            AWAY => 10,
            THIRD => 11,
            _ => panic!("unknown peer"),
        };
        let key = SecretKey::from_seed([seed; 32]);
        PeerClient::new(
            &format!("http://{}", self.address),
            HOME,
            &self.key,
            domain,
            key,
        )
        .unwrap()
    }

    pub fn member(&self, node: &Node) -> Client {
        let credentials = Credentials {
            identity: node.identity.clone(),
            key: node.key.clone(),
        };
        Client::new(&format!("http://{}", self.address), credentials).unwrap()
    }

    pub async fn connect(&self) -> TcpStream {
        TcpStream::connect(self.address).await.unwrap()
    }

    pub async fn send(&self, message: &Message, status: u16, signed: bool) -> String {
        let mut stream = self.connect().await;
        stream.write_all(&message.bytes).await.unwrap();
        self.read(stream, message, status, signed).await
    }

    /// For JSON and empty answers. File downloads go through the real client.
    pub async fn read(
        &self,
        mut stream: TcpStream,
        message: &Message,
        status: u16,
        signed: bool,
    ) -> String {
        let mut response = String::new();
        timeout(
            Duration::from_secs(15),
            stream.read_to_string(&mut response),
        )
        .await
        .unwrap()
        .unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        let code = headers.split_whitespace().nth(1).unwrap();
        assert_eq!(code, status.to_string(), "{headers}\n{body}");
        let signature = headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case(SIGNATURE_HEADER));
        assert_eq!(signature.is_some(), signed, "{headers}\n{body}");
        if let Some((_, signature)) = signature {
            let payload = answer_payload(&message.signature, status, body.as_bytes());
            verify_signature(&self.key, &payload, signature.trim()).unwrap();
        }
        body.to_string()
    }
}
