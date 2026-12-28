pub mod bridge;
pub mod java;
pub mod json;

use std::{error::Error, fs::File, sync::Arc};

use log::{LevelFilter, info};
use lsp_bridge::{bridge::create_bridge, layer::log::LogLayer};
use simplelog::{ConfigBuilder, WriteLogger};
use tower::Layer;
use tower_lsp_server::Server;

use crate::bridge::server::JdtlsJsonServer;
use crate::java::client::JdtlsClient;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let logger_config = ConfigBuilder::new().build();
    let _log_init: Result<(), _> = std::env::current_exe()
        .and_then(|p| {
            p.parent()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .ok_or(std::io::Error::last_os_error())
        })
        .and_then(|p| File::create(p.join("jdtls-jsonls-bridge.log")))
        .map_err(|err| Box::new(err) as Box<dyn Error>)
        .and_then(|f| {
            WriteLogger::init(LevelFilter::Trace, logger_config, f).map_err(|e| e.into())
        });

    info!("Constructing bridge...");

    let (bridge, mut socket) = create_bridge(&["jdtls", "jsonls"]);
    let client = JdtlsClient::new(bridge.client(), Arc::default());
    let client_socket = socket.client_socket().unwrap();
    let jdtls = bridge.server("jdtls").unwrap();
    let jdtls_socket = socket.server_socket("jdtls").unwrap();
    let jsonls = bridge.server("jsonls").unwrap();
    let jsonls_socket = socket.server_socket("jsonls").unwrap();
    let bridge = LogLayer::new("client", "bridge", false).layer(
        JdtlsJsonServer::new(client, jdtls, jsonls, jdtls_socket, jsonls_socket)
            .with_log()
            .into_router(),
    );
    info!("Bridge constructed");

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    Server::new(stdin, stdout, client_socket)
        .serve(bridge)
        .await;

    Ok(())
}
