//! A host on this machine that answers with whatever a test puts there.

// Every test file compiles its own copy and uses a part of it.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tokio::net::TcpListener;

type Answer = (StatusCode, HeaderMap, Vec<u8>);

/// Serves fixed answers by path and remembers what was asked for.
#[derive(Clone, Default)]
pub struct Hub {
    answers: Arc<Mutex<BTreeMap<String, Answer>>>,
    pub requests: Arc<Mutex<Vec<String>>>,
}

async fn respond(State(hub): State<Hub>, request: Request) -> Response {
    let path = request.uri().path().to_string();
    hub.requests.lock().unwrap().push(path.clone());
    match hub.answers.lock().unwrap().get(&path) {
        Some(answer) => answer.clone().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

impl Hub {
    /// Start serving and return the URL.
    pub async fn start(&self) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(respond).with_state(self.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    pub fn put(&self, path: &str, body: &[u8]) {
        self.answer(path, StatusCode::OK, body);
    }

    pub fn answer(&self, path: &str, status: StatusCode, body: &[u8]) {
        let answer = (status, HeaderMap::new(), body.to_vec());
        let mut answers = self.answers.lock().unwrap();
        answers.insert(path.to_string(), answer);
    }

    /// Say that the answer continues on another page.
    pub fn link_next_page(&self, path: &str) {
        let mut answers = self.answers.lock().unwrap();
        let (_, headers, _) = answers.get_mut(path).unwrap();
        let next = "</next>; rel=\"next\"".parse().unwrap();
        headers.insert(header::LINK, next);
    }

    pub fn requested(&self, end: &str) -> usize {
        let requests = self.requests.lock().unwrap();
        requests.iter().filter(|path| path.ends_with(end)).count()
    }
}
