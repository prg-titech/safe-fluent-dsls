pub mod router;

use std::{collections::HashMap, sync::Arc};

use crate::{
    connect::default::{DefaultService, DefaultSocket, create_service_socket_pair},
    layer::server::LsServer,
};

pub fn create_bridge(
    server_names: &[&'static str],
) -> (Bridge<DefaultService>, BridgeSocket<DefaultSocket>) {
    let (client, client_socket) = create_service_socket_pair(0);
    let mut servers = HashMap::new();
    let mut sockets = HashMap::new();
    for &name in server_names {
        let (service, socket) = create_service_socket_pair(0);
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
