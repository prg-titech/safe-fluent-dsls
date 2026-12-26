use std::{
    ffi::{OsStr, OsString},
    process::Stdio,
};

use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite, Stdin, Stdout},
    process::{ChildStdin, ChildStdout},
};
use tower_lsp_server::{
    Server,
    jsonrpc::{Request, Response},
};

use crate::connect::default::{DefaultService, DefaultSocket, create_service_socket_pair};

pub(crate) mod default;
pub mod error;

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Message {
    Request(Request),
    Response(Response),
}

pub trait Connectable {
    type Params;
    type Read: AsyncRead;
    type Write: AsyncWrite;

    fn connect(
        &self,
        params: Self::Params,
    ) -> (
        DefaultService,
        Server<Self::Read, Self::Write, DefaultSocket>,
    );
}

#[derive(Debug)]
pub struct ClientConnector;

impl Connectable for ClientConnector {
    type Params = ();
    type Read = Stdin;
    type Write = Stdout;

    fn connect(
        &self,
        _: Self::Params,
    ) -> (
        DefaultService,
        Server<Self::Read, Self::Write, DefaultSocket>,
    ) {
        let input = tokio::io::stdin();
        let output = tokio::io::stdout();
        let (service, socket) = create_service_socket_pair(0);
        (service, Server::new(input, output, socket))
    }
}

#[derive(Debug)]
pub struct ProcessConnector {
    program: OsString,
    args: Vec<OsString>,
}

impl ProcessConnector {
    pub fn new<S: AsRef<OsStr>>(program: S) -> ProcessConnector {
        Self {
            program: program.as_ref().into(),
            args: vec![],
        }
    }

    pub fn arg<S: AsRef<OsStr>>(mut self, arg: S) -> Self {
        self.args.push(arg.as_ref().into());
        self
    }

    pub fn args<S: AsRef<OsStr>, I: IntoIterator<Item = S>>(mut self, args: I) -> Self {
        self.args = args.into_iter().map(|o| o.as_ref().into()).collect();
        self
    }

    pub fn append_args<S: AsRef<OsStr>, I: IntoIterator<Item = S>>(mut self, args: I) -> Self {
        self.args
            .append(&mut args.into_iter().map(|o| o.as_ref().into()).collect());
        self
    }
}

impl Connectable for ProcessConnector {
    type Params = ();
    type Read = ChildStdout;
    type Write = ChildStdin;

    fn connect(
        &self,
        _: Self::Params,
    ) -> (
        DefaultService,
        Server<Self::Read, Self::Write, DefaultSocket>,
    ) {
        let mut child = tokio::process::Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdout.take().unwrap();
        let output = child.stdin.take().unwrap();
        let (service, socket) = create_service_socket_pair(0);
        (service, Server::new(input, output, socket))
    }
}

#[cfg(test)]
mod tests {
    use rstest::Context;
    use tower_lsp_server::{
        LanguageServer,
        ls_types::{InitializeParams, InitializedParams},
    };

    use crate::{
        layer::{layerable::Layerable, log::LogLayer, server::LsServer},
        test::{DummyService, log},
    };

    use super::*;

    #[tokio::test]
    #[rstest::rstest]
    async fn test_connect_to_json_language_server(#[context] ctx: Context) {
        log::configure_logger(ctx);

        let json_process_connector =
            ProcessConnector::new("vscode-json-languageserver").arg("--stdio");
        let (service, server) = json_process_connector.connect(());
        tokio::spawn(server.serve(DummyService::with_logger("dummy", "jsonls", true)));

        let service = LsServer::new(service, "test").layer(LogLayer::new("test", "jsonls", false));
        service
            .initialize(InitializeParams {
                ..Default::default()
            })
            .await
            .unwrap();
        service.initialized(InitializedParams {}).await;

        service.shutdown().await.unwrap();

        service.exit().await;
    }

    #[tokio::test]
    #[rstest::rstest]
    async fn test_connect_to_java_language_server(#[context] ctx: Context) {
        log::configure_logger(ctx);

        let config_directory = std::env::home_dir().unwrap().join(".cache/jdtls/config");
        let data_directory = std::env::home_dir()
            .unwrap()
            .join(".cache/jdtls/workspace/test");

        let java_process_connector = ProcessConnector::new("jdtls")
            .arg("-configuration")
            .arg(config_directory)
            .arg("-data")
            .arg(data_directory);
        let (service, server) = java_process_connector.connect(());
        tokio::spawn(server.serve(DummyService::with_logger("dummy", "jdtls", true)));

        let service = LsServer::new(service, "test").layer(LogLayer::new("test", "jdtls", false));
        service
            .initialize(InitializeParams {
                ..Default::default()
            })
            .await
            .unwrap();
        service.initialized(InitializedParams {}).await;

        service.shutdown().await.unwrap();

        service.exit().await;
    }
}
