use std::sync::Arc;

use dashmap::DashMap;
use log::{error, info};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use tower::{Layer, Service, layer::util::Identity};
use tower_lsp_server::{
    jsonrpc::{self, Request, Response},
    ls_types::{
        PublishDiagnosticsParams, Uri,
        notification::{Notification, PublishDiagnostics},
    },
};

use lsp_bridge::{
    bridge::{
        error::ExitedError,
        router::{DefaultingRouter, Router},
    },
    layer::{client::LanguageClient, layerable::Layerable, server::LsServer},
};

use crate::java::document::JavaDocument;

pub struct JdtlsClient<S> {
    client: LsServer<S>,
    status: Arc<RwLock<LanguageStatus>>,
    pub(crate) documents: Arc<DashMap<Uri, JavaDocument>>,
}

impl<S: Clone> Clone for JdtlsClient<S> {
    fn clone(&self) -> Self {
        Self {
            client: self.client.clone(),
            status: self.status.clone(),
            documents: self.documents.clone(),
        }
    }
}

impl<S> JdtlsClient<S> {
    pub fn new(client: LsServer<S>, documents: Arc<DashMap<Uri, JavaDocument>>) -> Self {
        Self {
            client,
            status: Arc::new(RwLock::new(LanguageStatus::Starting)),
            documents,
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
        S: Service<Request, Response = Option<Response>> + Clone + Send + Sync + 'static,
        S::Error: Into<jsonrpc::Error>,
        S::Future: Send + 'static,
    {
        let client = self.client.clone();
        let mut result = Router::new(self);
        result
            .method(LanguageStatus::METHOD, Self::status, Identity::new())
            .method(
                PublishDiagnostics::METHOD,
                Self::publish_diagnostics_impl,
                Identity::new(),
            );
        DefaultingRouter::new(result, client)
    }

    pub async fn get_status(&self) -> LanguageStatus {
        self.status.read().await.clone()
    }

    pub async fn status(&self, params: LanguageStatusParams) {
        Self::status_const(self.status.clone(), params).await
    }

    async fn status_const(status: Arc<RwLock<LanguageStatus>>, params: LanguageStatusParams) {
        if let Ok(status_type) = params._type.try_into() {
            let mut status = status.clone().write_owned().await;
            if *status < status_type {
                *status = status_type;
            }
        }
        match params._type {
            LanguageStatusType::Error => error!("Jdtls Error: {}", &params.message),
            s => info!(
                "Jdtls Status {}: {}",
                serde_json::to_string(&s).unwrap(),
                &params.message
            ),
        }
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

impl<S> LanguageClient for JdtlsClient<S>
where
    S: Service<Request, Response = Option<Response>> + Send + Sync + Clone + 'static,
    S::Error: Into<jsonrpc::Error>,
    S::Future: Send + 'static,
{
    async fn publish_diagnostics(
        &self,
        uri: tower_lsp_server::ls_types::Uri,
        diags: Vec<tower_lsp_server::ls_types::Diagnostic>,
        version: Option<i32>,
    ) {
        let Some(mut document) = self.documents.get_mut(&uri) else {
            self.client().publish_diagnostics(uri, diags, version).await;
            return;
        };
        document
            .publish_diagnostics(
                self.client(),
                PublishDiagnosticsParams {
                    uri,
                    diagnostics: diags,
                    version,
                },
            )
            .await;
    }
}

impl<S, L: Layer<S>> Layerable<S, L> for JdtlsClient<S> {
    type Layered = JdtlsClient<L::Service>;

    fn layer(self, layer: L) -> Self::Layered {
        let Self {
            client,
            status,
            documents,
        } = self;
        let client = client.layer(layer);
        JdtlsClient {
            client: client,
            status,
            documents,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LanguageStatus {
    Starting,
    Started,
    Ready,
}

impl TryFrom<LanguageStatusType> for LanguageStatus {
    type Error = ();

    fn try_from(value: LanguageStatusType) -> Result<Self, Self::Error> {
        match value {
            LanguageStatusType::Starting => Ok(Self::Starting),
            LanguageStatusType::Started => Ok(Self::Started),
            LanguageStatusType::ServiceReady => Ok(Self::Ready),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LanguageStatusParams {
    pub message: String,

    #[serde(rename = "type")]
    pub _type: LanguageStatusType,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
pub enum LanguageStatusType {
    Starting,
    Started,
    ServiceReady,
    Error,
    ProjectStatus,
    Message,
}

impl Notification for LanguageStatus {
    type Params = LanguageStatusParams;

    const METHOD: &'static str = "language/status";
}
