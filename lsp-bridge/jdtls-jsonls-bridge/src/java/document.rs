use std::{cmp::Ordering, error::Error, fmt::Display};

use futures::Sink;
use log::{error, warn};
use texter::tree_sitter::{QueryCursor, StreamingIterator, Tree};
use tower::Service;
use tower_lsp_server::{
    LanguageServer, Loopback,
    jsonrpc::{self, Request, Response},
    ls_types::{
        Diagnostic, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
        DidOpenTextDocumentParams, PublishDiagnosticsParams, TextDocumentIdentifier,
        TextDocumentItem, Uri,
    },
};

use lsp_bridge::{
    bridge::{
        error::ExitedError,
    },
    document::{Document, PositionEncoding, lang_id::LangId, virtual_document::VirtualDocument},
    layer::{client::LanguageClient, server::LsServer},
    ls_util::ls_to_lsp::convert_change_event,
};

use crate::java::ast::{iter_string_literals, java_string_to_tokens};

use crate::bridge::server::{JAVA_PARSER, JdtlsJsonServer, LanguageId};

pub struct JavaDocument {
    pub inner: Document<LanguageId>,
    ast: Tree,

    virtual_documents: Vec<VirtualDocument<LanguageId>>,
    diagnostics: Vec<Diagnostic>,
}

impl JavaDocument {
    pub fn new(params: DidOpenTextDocumentParams, encoding: PositionEncoding) -> Self {
        let ast = LanguageId::Java
            .parse(params.text_document.text.as_str(), None)
            .unwrap();
        Self {
            inner: Document {
                uri: params.text_document.uri,
                language_id: LanguageId::Java,
                version: params.text_document.version,
                encoding,
                text: encoding.encode(params.text_document.text),
            },
            ast,
            virtual_documents: vec![],
            diagnostics: vec![],
        }
    }

    pub fn get_virtual_document(&self, uri: &Uri) -> Option<&VirtualDocument<LanguageId>> {
        for v in self.virtual_documents.iter() {
            if &v.uri == uri {
                return Some(v);
            }
        }
        None
    }

    fn compute_virtual_documents(&self) -> Vec<VirtualDocument<LanguageId>> {
        let mut cursor = QueryCursor::new();
        let mut iter = iter_string_literals(
            &mut cursor,
            self.ast.root_node(),
            self.inner.text.text.as_bytes(),
        );
        let mut result = vec![];
        while let Some(&node) = iter.next() {
            let Ok(tokens) = java_string_to_tokens(node, &self.inner.text.text) else {
                continue;
            };
            let virtual_document = VirtualDocument::from_document(
                &self.inner,
                result.len().to_string(),
                tokens,
                LanguageId::Json,
            );
            result.push(virtual_document);
        }
        result
    }

    fn compute_did_open_params(&self) -> DidOpenTextDocumentParams {
        DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri: self.inner.uri.clone(),
                language_id: "java".to_string(),
                version: self.inner.version,
                text: self.inner.text.text.clone(),
            },
        }
    }

    pub async fn did_open<S, L>(&mut self, server: JdtlsJsonServer<S, L>)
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
        server
            .jdtls()
            .did_open(self.compute_did_open_params())
            .await;
        self.virtual_documents = self.compute_virtual_documents();
        for v in self.virtual_documents.iter() {
            v.did_open(server.jsonls()).await
        }
    }

    pub async fn did_change<S, L>(
        &mut self,
        server: JdtlsJsonServer<S, L>,
        changes: DidChangeTextDocumentParams,
    ) where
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
        server.jdtls().did_change(changes.clone()).await;
        if self.inner.version >= changes.text_document.version {
            error!(
                "Version error for file '{}': Current version {}, received version {}",
                self.inner.uri.as_str(),
                self.inner.version,
                changes.text_document.version
            );
        }
        self.inner.version = changes.text_document.version;
        self.diagnostics.clear();
        for change in changes.content_changes {
            let _ = self
                .inner
                .text
                .update(convert_change_event(change), &mut self.ast);
            self.ast = JAVA_PARSER
                .write()
                .unwrap()
                .parse(self.inner.text.text.as_bytes(), Some(&self.ast))
                .unwrap();
        }
        for v in self.virtual_documents.iter() {
            v.did_close(server.jsonls()).await;
        }
        self.virtual_documents = self.compute_virtual_documents();
        for v in self.virtual_documents.iter() {
            v.did_open(server.jsonls()).await;
        }
    }

    pub async fn did_close<S, L>(&mut self, server: JdtlsJsonServer<S, L>)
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
        server
            .jdtls()
            .did_close(DidCloseTextDocumentParams {
                text_document: TextDocumentIdentifier {
                    uri: self.inner.uri.clone(),
                },
            })
            .await;
        for v in self.virtual_documents.iter() {
            v.did_close(server.jsonls()).await;
        }
    }

    pub async fn publish_diagnostics<S>(
        &mut self,
        client: LsServer<S>,
        mut params: PublishDiagnosticsParams,
    ) where
        S: Service<Request, Response = Option<Response>> + Send + Sync + Clone + 'static,
        S::Error: Into<jsonrpc::Error>,
        S::Future: Send + 'static,
    {
        let version = params.version.unwrap_or(self.inner.version);
        match self.inner.version.cmp(&version) {
            Ordering::Less => {
                self.inner.version = version;
                self.diagnostics = params.diagnostics;
            }
            Ordering::Equal => {
                self.diagnostics.append(&mut params.diagnostics);
            }
            Ordering::Greater => {
                warn!(
                    "textDocument/publishDiagnostics: Got version {version}, expected >={}. Dropping diagnostics",
                    self.inner.version
                );
            }
        }
        client
            .publish_diagnostics(params.uri, self.diagnostics.clone(), Some(version))
            .await;
    }
}
