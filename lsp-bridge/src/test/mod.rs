use std::sync::Arc;

use dashmap::DashMap;
use futures::future::{self, Ready};
use ::log::info;
use rstest::fixture;
use serde_json::json;
use tower::{Layer, Service};
use tower_lsp_server::jsonrpc::{Id, Request, Response};

use crate::{bridge::error::ExitedError, layer::log::{LogLayer, LogService}};


pub mod log;

#[derive(Default, Clone)]
pub struct DummyService {
    pub encountered_requests: Arc<DashMap<Option<Id>, Vec<Request>>>,
}

impl DummyService {
    pub fn with_logger(source: &'static str, target: &'static str, reversed: bool) -> LogService<DummyService> {
        LogLayer::new(source, target, reversed).layer(Self::default())
    }
}

impl Service<Request> for DummyService {
    type Response = Option<Response>;
    type Error = ExitedError;
    type Future = Ready<Result<Self::Response, Self::Error>>;

    fn poll_ready(
        &mut self,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: Request) -> Self::Future {
        if let Some(id) = req.id().cloned() {
            self.encountered_requests
                .entry(Some(id.clone()))
                .and_modify(|u| {
                    u.push(req.clone())
                })
                .or_insert(vec![req]);
            future::ready(Ok(Some(Response::from_ok(id.clone(), json!({"id": id})))))
        } else {
            self.encountered_requests
                .entry(None)
                .and_modify(|u| {
                    u.push(req.clone())
                })
                .or_insert(vec![req]);
            future::ready(Ok(None))
        }
    }
}

#[fixture]
pub fn dummy_service() -> DummyService {
    DummyService::default()
}

pub fn dummy_request(id: i64) -> Request {
    Request::build("custom/ping").id(Id::Number(id)).finish()
}

pub fn dummy_notification() -> Request {
    Request::build("custom/nothing").finish()
}
