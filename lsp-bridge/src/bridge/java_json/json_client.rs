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

use crate::{
    bridge::{
        error::ExitedError,
        router::{DefaultingRouter, Router},
    },
    java::document::JavaDocument,
    layer::{client::LanguageClient, server::LsServer},
};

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
        S: Send + Sync + 'static + Clone,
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
        if let Some(original_document) = path
            .parent()
            .and_then(|p| Uri::from_file_path(p))
            .and_then(|u| self.java_documents.get_mut(&u))
        {
            let diagnostics: Vec<_> = diags
                .into_iter()
                .map(|d| {
                    original_document
                        .get_virtual_document(&uri)
                        .unwrap()
                        .translate_diagnostic(d)
                })
                .collect();
            self.client
                .publish_diagnostics(
                    original_document.inner.uri.clone(),
                    diagnostics,
                    Some(original_document.inner.version),
                )
                .await;
        } else {
            self.client.publish_diagnostics(uri, diags, version).await;
        }
    }
}
