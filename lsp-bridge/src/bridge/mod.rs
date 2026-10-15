pub mod error;
pub mod java_json;
pub mod router;

use dashmap::{DashMap, Entry};
use futures::{
    Sink, SinkExt,
    channel::{
        mpsc::{self},
        oneshot,
    },
    future::BoxFuture,
};
use std::{
    collections::{HashMap, VecDeque},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tower::Service;
use tower_lsp_server::{
    Loopback,
    jsonrpc::{Id, Request, Response},
};

use crate::{
    bridge::error::{ExitedError, SendError},
    layer::server::LsServer,
};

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

pub fn create_bridge(
    server_names: &[&'static str],
) -> (Bridge<StandardService>, BridgeSocket<StandardSocket>) {
    let (client, client_socket) = create_standard_service();
    let mut servers = HashMap::new();
    let mut sockets = HashMap::new();
    for &name in server_names {
        let (service, socket) = create_standard_service();
        servers.insert(name, LsServer::new(service, name));
        sockets.insert(name, socket);
    }
    let bridge = Bridge {
        inner: Arc::new(BridgeInner {
            client: LsServer::new(client, "client"),
            servers: Arc::new(servers),
        }),
    };
    let bridge_socket = BridgeSocket::new(client_socket, sockets);
    (bridge, bridge_socket)
}

pub struct BridgeInner<S> {
    client: LsServer<S>,
    servers: Arc<HashMap<&'static str, LsServer<S>>>,
}

pub struct Bridge<S> {
    inner: Arc<BridgeInner<S>>,
}

impl<S> Bridge<S> {
    pub fn new(client: S, servers: HashMap<&'static str, S>) -> Self {
        Self {
            inner: Arc::new(BridgeInner {
                client: LsServer::new(client, "bridge"),
                servers: Arc::new(
                    servers
                        .into_iter()
                        .map(|(n, s)| (n, LsServer::new(s, "bridge")))
                        .collect(),
                ),
            }),
        }
    }

    pub fn client(&self) -> LsServer<S>
    where
        S: Clone,
    {
        self.inner.client.clone()
    }

    pub fn server(&self, name: &str) -> Option<LsServer<S>>
    where
        S: Clone,
    {
        self.inner.servers.get(name).cloned()
    }
}

impl<S> Clone for Bridge<S> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

pub struct BridgeSocket<L> {
    client_socket: Option<L>,
    server_sockets: HashMap<&'static str, Option<L>>,
}

impl<L> BridgeSocket<L> {
    pub fn new(client_socket: L, server_sockets: HashMap<&'static str, L>) -> Self {
        Self {
            client_socket: Some(client_socket),
            server_sockets: server_sockets
                .into_iter()
                .map(|(n, s)| (n, Some(s)))
                .collect(),
        }
    }

    pub fn client_socket(&mut self) -> Option<L> {
        self.client_socket.take()
    }

    pub fn server_socket(&mut self, name: &str) -> Option<L> {
        self.server_sockets.get_mut(name).and_then(|s| s.take())
    }
}

pub fn create_standard_service() -> (StandardService, StandardSocket) {
    let (tx, rx) = mpsc::channel(0);
    let pending = Pending::default();
    (
        StandardService {
            inner: Arc::new(StandardServiceInner {
                tx,
                pending: pending.clone(),
            }),
        },
        StandardSocket { rx, pending },
    )
}

#[derive(Clone)]
pub struct StandardServiceInner {
    tx: mpsc::Sender<Request>,
    pending: Pending,
}

pub struct StandardService {
    inner: Arc<StandardServiceInner>,
}

impl Clone for StandardService {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl Service<Request> for StandardService {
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

pub struct StandardSocket {
    rx: mpsc::Receiver<Request>,
    pending: Pending,
}

impl Loopback for StandardSocket {
    type RequestStream = mpsc::Receiver<Request>;

    type ResponseSink = Pending;

    fn split(self) -> (Self::RequestStream, Self::ResponseSink) {
        let Self { rx, pending } = self;
        (rx, pending)
    }
}
