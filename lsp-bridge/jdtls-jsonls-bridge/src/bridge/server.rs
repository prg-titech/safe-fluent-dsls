use std::error::Error;
use std::fmt::Display;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::process::Stdio;
use std::str::FromStr;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use std::{io, mem};

use dashmap::DashMap;
use futures::join;
use futures::{FutureExt, Sink};
use log::info;
use texter::tree_sitter::{Language, Parser, Tree};
use tokio::io::AsyncBufReadExt;
use tokio::process::{Child, Command};
use tokio::sync::RwLock;
use tower::layer::util::Identity;
use tower::{Layer, Service};
use tower_lsp_server::jsonrpc::{Request, Response};
use tower_lsp_server::ls_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, Notification,
};
use tower_lsp_server::ls_types::request::{Initialize, Request as LsRequest, Shutdown};
use tower_lsp_server::ls_types::{
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    InitializeParams, InitializeResult, PublishDiagnosticsClientCapabilities,
    TextDocumentClientCapabilities, Uri,
};
use tower_lsp_server::{LanguageServer, Loopback, Server, jsonrpc};

use lsp_bridge::bridge::router::{DefaultingRouter, Router};
use lsp_bridge::connect::error::ExitedError;
use lsp_bridge::document::PositionEncoding;
use lsp_bridge::document::lang_id::LangId;
use lsp_bridge::layer::layerable::Layerable;
use lsp_bridge::layer::log::{LogLayer, LogService};
use lsp_bridge::layer::server::LsServer;

use crate::java::client::{JdtlsClient, LanguageStatus};
use crate::java::document::JavaDocument;
use crate::json::client::JsonlsClient;

pub static JAVA_PARSER: LazyLock<std::sync::RwLock<Parser>> =
    LazyLock::new(|| std::sync::RwLock::new(LanguageId::Java.initialize_parser().unwrap()));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LanguageId {
    Java,
    Json,
}

impl Display for LanguageId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            match *self {
                LanguageId::Java => "java",
                LanguageId::Json => "json",
            }
        )
    }
}

impl LangId for LanguageId {
    fn is_parsable(&self) -> bool {
        match self {
            LanguageId::Java => true,
            LanguageId::Json => false,
        }
    }

    fn initialize_parser(&self) -> Option<Parser> {
        match self {
            LanguageId::Java => {
                let mut parser = Parser::new();
                parser
                    .set_language(&Language::new(tree_sitter_java::LANGUAGE))
                    .expect("Tree sitter java version out of sync with tree sitter version");
                Some(parser)
            }
            LanguageId::Json => None,
        }
    }

    fn parse(&self, source: impl AsRef<[u8]>, old: Option<&Tree>) -> Option<Tree> {
        match self {
            LanguageId::Java => {
                let mut parser = JAVA_PARSER.write().expect("Java parser was poisoned");
                parser.parse(source, old)
            }
            LanguageId::Json => None,
        }
    }
}

impl FromStr for LanguageId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "json" | "jsonc" => Ok(Self::Json),
            "java" => Ok(Self::Java),
            _ => Err(value.into()),
        }
    }
}

pub enum JavaJsonServerState<L> {
    Starting([L; 2]),
    Initialized([Child; 2]),
    Shutdown,
}

impl<L> Default for JavaJsonServerState<L> {
    fn default() -> Self {
        Self::Shutdown
    }
}

impl<L> JavaJsonServerState<L> {
    fn initialize<F>(&mut self, map: F)
    where
        F: FnOnce([L; 2]) -> [Child; 2],
    {
        if let Self::Starting(sockets) = mem::take(self) {
            let result = map(sockets);
            *self = Self::Initialized(result);
        } else {
            panic!("Java-Json server was already initialized");
        }
    }

    fn shutdown(&mut self) -> [Child; 2] {
        if let Self::Initialized(result) = mem::take(self) {
            result
        } else {
            panic!("Java-Json server has not been initialized yet")
        }
    }
}

pub struct JavaJsonServerInner<S, L> {
    client: JdtlsClient<S>,
    jdtls: LsServer<S>,
    jsonls: LsServer<S>,
    state: RwLock<JavaJsonServerState<L>>,
    log_enabled: bool,

    documents: Arc<DashMap<Uri, JavaDocument>>,
}

pub struct JdtlsJsonServer<S, L> {
    inner: Arc<JavaJsonServerInner<S, L>>,
}

impl<S, L> Clone for JdtlsJsonServer<S, L> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<S, L> JdtlsJsonServer<S, L>
where
    S: Clone,
{
    pub fn new(
        client: JdtlsClient<S>,
        jdtls: LsServer<S>,
        jsonls: LsServer<S>,
        jdtls_socket: L,
        jsonls_socket: L,
    ) -> Self {
        let documents = client.documents.clone();
        Self {
            inner: Arc::new(JavaJsonServerInner {
                client,
                jdtls,
                jsonls,
                state: RwLock::new(JavaJsonServerState::Starting([jdtls_socket, jsonls_socket])),
                log_enabled: false,
                documents,
            }),
        }
    }

    pub fn client(&self) -> JdtlsClient<S> {
        self.inner.client.clone()
    }

    pub fn jdtls(&self) -> LsServer<S> {
        self.inner.jdtls.clone()
    }

    pub fn jsonls(&self) -> LsServer<S> {
        self.inner.jsonls.clone()
    }

    pub fn with_log(self) -> JdtlsJsonServer<LogService<S>, L> {
        let JavaJsonServerInner {
            client,
            jdtls,
            jsonls,
            state,
            log_enabled: _,
            documents,
        } = Arc::into_inner(self.inner).unwrap();
        let client = client.layer(LogLayer::new("client", "bridge", true));
        let jdtls = jdtls.layer(LogLayer::new("bridge", "jdtls", false));
        let jsonls = jsonls.layer(LogLayer::new("bridge", "jsonls", false));
        JdtlsJsonServer {
            inner: Arc::new(JavaJsonServerInner {
                client,
                jdtls,
                jsonls,
                state,
                log_enabled: true,
                documents,
            }),
        }
    }

    pub fn into_router(self) -> DefaultingRouter<Self, LsServer<S>, ExitedError>
    where
        S: Service<Request, Response = Option<Response>> + Send + Sync + Clone + 'static,
        S::Error: Into<Box<dyn std::error::Error + Send + Sync>>
            + Into<ExitedError>
            + Display
            + Into<jsonrpc::Error>
            + Send,
        S::Future: Send + 'static,
        L: Loopback + Send + Sync + 'static,
        L::ResponseSink: Send,
        L::RequestStream: Send,
        <L::ResponseSink as Sink<Response>>::Error: Error,
    {
        let default = self.inner.jdtls.clone();
        let mut router = Router::new(self);
        let default_layer = Identity::new();
        router
            .method(Initialize::METHOD, Self::initialize, default_layer.clone())
            .method(Shutdown::METHOD, Self::shutdown, default_layer.clone())
            .method(
                DidOpenTextDocument::METHOD,
                Self::did_open,
                default_layer.clone(),
            )
            .method(
                DidChangeTextDocument::METHOD,
                Self::did_change,
                default_layer.clone(),
            )
            .method(
                DidCloseTextDocument::METHOD,
                Self::did_close,
                default_layer.clone(),
            );
        DefaultingRouter::new(router, default)
    }

    fn start_jdtls(&self, workspace_uri: &Uri, jdtls_socket: L) -> Result<Child, io::Error>
    where
        S: Service<Request, Response = Option<Response>> + Send + Sync + 'static,
        S::Future: Send + 'static,
        S::Error: Into<Box<dyn std::error::Error + Send + Sync>>
            + Into<ExitedError>
            + Into<jsonrpc::Error>
            + Display
            + Send,
        L: Loopback + Send + 'static,
        L::ResponseSink: Send,
        L::RequestStream: Send,
        <L::ResponseSink as Sink<Response>>::Error: Error,
    {
        let workspace_name = workspace_uri
            .to_file_path()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let workspace_hash = {
            let mut state = DefaultHasher::new();
            workspace_uri.hash(&mut state);
            format!("{:x}", state.finish())
        };
        let config_directory = std::env::home_dir().unwrap().join(".cache/jdtls/config");
        let data_directory = std::env::home_dir().unwrap().join(format!(
            ".cache/jdtls/workspace/{}_{}",
            workspace_name, workspace_hash
        ));

        let mut child = Command::new("jdtls")
            .args([
                "-configuration".as_ref(),
                config_directory.as_os_str(),
                "-data".as_ref(),
                data_directory.as_os_str(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let input = child.stdout.take().unwrap();
        let output = child.stdin.take().unwrap();
        let mut diagnostics = tokio::io::BufReader::new(child.stderr.take().unwrap()).lines();
        let forward_diagnostics_to_log = async move {
            while let Ok(Some(l)) = diagnostics.next_line().await {
                info!("jdtls - {l}")
            }
        };

        let server = Server::new(input, output, jdtls_socket);
        let service = self.inner.client.clone().into_router();
        let serve_jdtls_client = if self.inner.log_enabled {
            server
                .serve(LogLayer::new("bridge", "jdtls", true).layer(service))
                .boxed()
        } else {
            server.serve(service).boxed()
        };
        tokio::spawn(async move { join!(forward_diagnostics_to_log, serve_jdtls_client) });

        Ok(child)
    }

    fn start_jsonls(&self, jsonls_socket: L) -> Result<Child, io::Error>
    where
        S: Service<Request, Response = Option<Response>> + Send + Sync + 'static,
        S::Future: Send + 'static,
        S::Error: Into<jsonrpc::Error>
            + Into<Box<dyn std::error::Error + Send + Sync>>
            + Into<ExitedError>
            + Display
            + Send,
        L: Loopback + Send + 'static,
        L::ResponseSink: Send,
        L::RequestStream: Send,
        <L::ResponseSink as Sink<Response>>::Error: Error,
    {
        let mut child = Command::new("vscode-json-languageserver")
            .args(["--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;

        let input = child.stdout.take().unwrap();
        let output = child.stdin.take().unwrap();
        let server = Server::new(input, output, jsonls_socket);
        let service = JsonlsClient::new(self.inner.client.client(), self.inner.documents.clone())
            .into_router();
        let serve_jsonls = if self.inner.log_enabled {
            server
                .serve(LogLayer::new("bridge", "jsonls", true).layer(service))
                .boxed()
        } else {
            server.serve(service).boxed()
        };

        tokio::spawn(serve_jsonls);

        Ok(child)
    }
}

impl<S, L> LanguageServer for JdtlsJsonServer<S, L>
where
    S: Service<Request, Response = Option<Response>> + Send + Sync + Clone + 'static,
    S::Error: Into<Box<dyn std::error::Error + Send + Sync>>
        + Into<ExitedError>
        + Display
        + Into<jsonrpc::Error>
        + Send,
    S::Future: Send + 'static,
    L: Loopback + Send + Sync + 'static,
    L::ResponseSink: Send,
    L::RequestStream: Send,
    <L::ResponseSink as Sink<Response>>::Error: Error,
{
    async fn initialize(&self, mut params: InitializeParams) -> jsonrpc::Result<InitializeResult> {
        let workspace_uri = &params
            .workspace_folders
            .as_ref()
            .unwrap()
            .first()
            .unwrap()
            .uri;
        self.inner
            .state
            .write()
            .await
            .initialize(|[jdtls_socket, jsonls_socket]| {
                if let (Ok(jdtls_child), Ok(jsonls_child)) = (
                    self.start_jdtls(workspace_uri, jdtls_socket),
                    self.start_jsonls(jsonls_socket),
                ) {
                    [jdtls_child, jsonls_child]
                } else {
                    panic!("Unable to start jdtls or jsonls");
                }
            });
        if let Some(ref mut t) = params.capabilities.text_document {
            if let Some(ref mut p) = t.publish_diagnostics {
                p.version_support = None;
            }
        }
        let _ = self.inner.jsonls.initialize(params.clone()).await?;

        let mut t = params
            .capabilities
            .text_document
            .take()
            .unwrap_or_else(TextDocumentClientCapabilities::default);
        let mut p = t
            .publish_diagnostics
            .take()
            .unwrap_or_else(PublishDiagnosticsClientCapabilities::default);
        p.version_support = Some(true);
        t.publish_diagnostics = Some(p);
        params.capabilities.text_document = Some(t);
        let result = self.inner.jdtls.initialize(params).await?;
        while self.inner.client.get_status().await < LanguageStatus::Started {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(result)
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        if let Ok(lang_id) = LanguageId::from_str(&params.text_document.language_id) {
            match lang_id {
                LanguageId::Java => {
                    let uri = params.text_document.uri.clone();
                    let java_document = JavaDocument::new(params, PositionEncoding::Utf16);
                    self.inner.documents.insert(uri.clone(), java_document);
                    self.inner
                        .documents
                        .get_mut(&uri)
                        .unwrap()
                        .did_open(self.clone())
                        .await;
                }
                LanguageId::Json => {
                    self.jsonls().did_open(params).await;
                }
            }
        }
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        if let Some(mut document) = self.inner.documents.get_mut(&params.text_document.uri) {
            document.did_change(self.clone(), params).await;
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        if let Some((_, mut document)) = self.inner.documents.remove(&params.text_document.uri) {
            document.did_close(self.clone()).await;
        }
    }

    async fn shutdown(&self) -> jsonrpc::Result<()> {
        let _ = join!(self.inner.jdtls.shutdown(), self.inner.jsonls.shutdown());

        let children = self.inner.state.write().await.shutdown();
        for mut child in children {
            let _ = child.kill().await;
        }
        Ok(())
    }
}
