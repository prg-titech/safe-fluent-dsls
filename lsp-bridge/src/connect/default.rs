use std::{
    collections::VecDeque,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use dashmap::{DashMap, Entry};
use futures::{
    Sink, SinkExt,
    channel::{
        mpsc::{self, Receiver, Sender},
        oneshot,
    },
    future::BoxFuture,
};
use tower::Service;
use tower_lsp_server::{
    Loopback,
    jsonrpc::{Id, Request, Response},
};

use crate::connect::error::{ExitedError, SendError};

pub fn create_service_socket_pair(buffer: usize) -> (DefaultService, DefaultSocket) {
    let (tx, rx) = mpsc::channel(buffer);
    let pending = Pending::default();
    (
        DefaultService {
            inner: Arc::new(DefaultServiceInner {
                tx,
                pending: pending.clone(),
            }),
        },
        DefaultSocket { rx, pending },
    )
}

#[derive(Debug, Clone, Default)]
pub struct Pending {
    pending: Arc<DashMap<Id, VecDeque<oneshot::Sender<Response>>>>,
}

impl Pending {
    pub fn insert(&self, id: Id) -> Option<oneshot::Receiver<Response>> {
        if id == Id::Null {
            return None;
        }

        let (response_tx, response_rx) = oneshot::channel();
        match self.pending.entry(id) {
            Entry::Occupied(mut o) => o.get_mut().push_back(response_tx),
            Entry::Vacant(v) => {
                v.insert(vec![response_tx].into());
            }
        };
        Some(response_rx)
    }
}

impl Sink<Response> for Pending {
    type Error = SendError;

    fn poll_ready(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn start_send(self: std::pin::Pin<&mut Self>, item: Response) -> Result<(), Self::Error> {
        if let Entry::Occupied(mut o) = self.pending.entry(item.id().clone()) {
            o.get_mut()
                .pop_front()
                .unwrap()
                .send(item)
                .map_err(|_| SendError::Disconnected)?;
            if o.get().is_empty() {
                o.remove();
            }
            Ok(())
        } else {
            Err(SendError::UnknownId(item.id().clone()))
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
}

#[derive(Clone)]
pub struct DefaultServiceInner {
    tx: Sender<Request>,
    pending: Pending,
}

pub struct DefaultService {
    inner: Arc<DefaultServiceInner>,
}

impl Clone for DefaultService {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl Service<Request> for DefaultService {
    type Response = Option<Response>;
    type Error = ExitedError;
    type Future = BoxFuture<'static, Result<Self::Response, Self::Error>>;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.tx.clone().poll_ready(cx).map_err(|e| e.into())
    }

    fn call(&mut self, req: Request) -> Self::Future {
        let mut tx = self.inner.tx.clone();
        let response_rx = req
            .id()
            .cloned()
            .and_then(|id| self.inner.pending.insert(id));

        Box::pin(async move {
            if tx.send(req).await.is_err() {
                return Err(ExitedError);
            }

            if let Some(response_rx) = response_rx {
                match response_rx.await {
                    Ok(fut) => Ok(Some(fut)),
                    Err(_) => Err(ExitedError),
                }
            } else {
                Ok(None)
            }
        })
    }
}

pub struct DefaultSocket {
    rx: Receiver<Request>,
    pending: Pending,
}

impl Loopback for DefaultSocket {
    type RequestStream = Receiver<Request>;
    type ResponseSink = Pending;

    fn split(self) -> (Self::RequestStream, Self::ResponseSink) {
        let Self { rx, pending } = self;
        (rx, pending)
    }
}
