use std::{path::PathBuf, sync::Arc};

use dashmap::DashMap;
use tower::{Service, layer::util::Identity};
use tower_lsp_server::{
    jsonrpc::{self, Request, Response},
    ls_types::{
        PublishDiagnosticsParams, Uri,
        notification::{Notification, PublishDiagnostics},
    },
};

use lsp_bridge::{
    bridge::router::{DefaultingRouter, Router},
    connect::error::ExitedError,
    layer::{client::LanguageClient, server::LsServer},
};

use crate::java::document::JavaDocument;

pub struct JsonlsClient<S> {
    client: LsServer<S>,
    java_documents: Arc<DashMap<Uri, JavaDocument>>,
}

impl<S> JsonlsClient<S> {
    pub fn new(client: LsServer<S>, java_documents: Arc<DashMap<Uri, JavaDocument>>) -> Self {
        Self {
            client,
            java_documents,
        }
    }

    pub fn client(&self) -> LsServer<S>
    where
        S: Clone,
    {
        self.client.clone()
    }

    pub fn into_router(self) -> DefaultingRouter<Self, LsServer<S>, ExitedError>
    where
        S: Clone + Send + Sync + 'static,
        S: Service<Request, Response = Option<Response>> + Clone + Send + Sync + 'static,
        S::Error: Into<jsonrpc::Error>,
        S::Future: Send + 'static,
    {
        let client = self.client.clone();
        let mut result = Router::new(self);
        result.method(
            PublishDiagnostics::METHOD,
            Self::publish_diagnostics_impl,
            Identity::new(),
        );
        DefaultingRouter::new(result, client)
    }

    async fn publish_diagnostics_impl(&self, params: PublishDiagnosticsParams)
    where
        S: Service<Request, Response = Option<Response>> + Clone + Send + Sync + 'static,
        S::Error: Into<jsonrpc::Error>,
        S::Future: Send + 'static,
    {
        let PublishDiagnosticsParams {
            uri,
            diagnostics,
            version,
        } = params;
        self.publish_diagnostics(uri, diagnostics, version).await;
    }
}

impl<S> LanguageClient for JsonlsClient<S>
where
    S: Send + Sync + 'static + Clone,
    S: Service<Request, Response = Option<Response>> + Clone + Send + Sync + 'static,
    S::Error: Into<jsonrpc::Error>,
    S::Future: Send + 'static,
{
    async fn publish_diagnostics(
        &self,
        uri: Uri,
        diags: Vec<tower_lsp_server::ls_types::Diagnostic>,
        version: Option<i32>,
    ) {
        let path: PathBuf = uri.path().as_str().into();
        let parent_uri = path.parent().and_then(|p| Uri::from_file_path(p));
        let original_document = parent_uri
            .as_ref()
            .and_then(|u| self.java_documents.get_mut(&u));
        if let (Some(parent_uri), Some(mut original_document)) = (parent_uri, original_document) {
            let diagnostics: Vec<_> = diags
                .into_iter()
                .map(|d| {
                    original_document
                        .get_virtual_document(&uri)
                        .unwrap()
                        .translate_diagnostic(d)
                })
                .collect();
            let version = Some(original_document.inner.version);
            original_document
                .publish_diagnostics(
                    self.client(),
                    PublishDiagnosticsParams {
                        uri: parent_uri,
                        diagnostics,
                        version,
                    },
                )
                .await;
        } else {
            self.client.publish_diagnostics(uri, diags, version).await;
        }
    }
}
