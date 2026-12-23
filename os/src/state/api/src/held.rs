// SPDX-License-Identifier: MPL-2.0

//! Held files, for the cluster's members: `holder.v1.Holder` on the API
//! port, so another node can fetch a file this one holds rather than
//! fetching it from its source.
//!
//! Only another node may ask, and only while the cluster's members program
//! publishes it as a member (`cluster.Member.v1.state`) whose `certificate`
//! is the SHA-256 of the certificate this session showed, with `tier`
//! `affirming` and `quarantined` false: a node this one has appraised, over
//! a quote bound to that very certificate. Each call names a held file: a
//! record of a type its owner published `holding: yes`, whose ID is the
//! file's SHA-256 in hex. api passes the call to the type's namespace's
//! holder socket (`store::holder_socket`), whose program serves the bytes,
//! with the member's name put in, so it serves each file only to the
//! members it is for.
//! The member checks every chunk against the chunk list, and the whole
//! file against the hash it asked for: a member is a courier, never an
//! authority.

use std::path::PathBuf;

use store::{
    HOLDING,
    api::{
        MAX_MESSAGE,
        holder::{self as holder_api, holder_client::HolderClient},
        store::{self as store_api, store_client::StoreClient},
    },
    client,
    tls::Peer,
};
use tonic::{Request, Response, Status, Streaming, transport::Channel};

/// The cluster's namespace and its members' observed state, which the
/// cluster's members program writes.
const CLUSTER: &str = "cluster";
const MEMBER_STATE: &str = "cluster.Member.v1.state";

/// Passes a member's calls for held files to their holders.
#[derive(Clone)]
pub struct Held {
    pub store: StoreClient<Channel>,
}

#[tonic::async_trait]
impl holder_api::holder_server::Holder for Held {
    type ReadStream = Streaming<holder_api::Piece>;

    async fn chunks(
        &self,
        request: Request<holder_api::File>,
    ) -> Result<Response<holder_api::ChunkList>, Status> {
        let mut file = request.get_ref().clone();
        file.member = self.allowed(&request, &file).await?;
        holder(&file.namespace)
            .await?
            .chunks(Request::new(file))
            .await
    }

    async fn read(
        &self,
        request: Request<holder_api::Range>,
    ) -> Result<Response<Self::ReadStream>, Status> {
        let mut file = request
            .get_ref()
            .file
            .clone()
            .ok_or_else(|| Status::invalid_argument("a range names no file"))?;
        file.member = self.allowed(&request, &file).await?;
        let namespace = file.namespace.clone();
        let range = holder_api::Range {
            file: Some(file),
            ..request.into_inner()
        };
        holder(&namespace).await?.read(Request::new(range)).await
    }
}

impl Held {
    /// The name of the member asking, unless the call is refused: its
    /// client must be an affirming, unquarantined member, and it must name
    /// a file a holding type's record says is held.
    async fn allowed<T>(
        &self,
        request: &Request<T>,
        file: &holder_api::File,
    ) -> Result<String, Status> {
        let peer = request
            .extensions()
            .get::<Peer>()
            .ok_or_else(|| Status::internal("a call with no session"))?;
        if !peer.node {
            return Err(Status::permission_denied(
                "held files are only for the cluster's members",
            ));
        }
        let member = self.member(&peer.certificate).await?;
        let sha256: [u8; 32] = file
            .sha256
            .as_slice()
            .try_into()
            .map_err(|_| Status::invalid_argument("a file is named by its 32-byte SHA-256"))?;
        if file.namespace.is_empty() || file.r#type.is_empty() {
            return Err(Status::invalid_argument(
                "a held file names its namespace and type",
            ));
        }
        let schema = format!("{}.schema", file.r#type);
        let class = self.spec(&file.namespace, &schema, "default").await?;
        if !class
            .as_deref()
            .is_some_and(|class| class.lines().any(|line| line == HOLDING))
        {
            return Err(Status::permission_denied(format!(
                "{} isn't a type of held files",
                file.r#type
            )));
        }
        // And only what its signed Member document lets it read, and the
        // program its carrier carried the call for may.
        let granted = crate::permissions(request);
        let readable = class
            .as_deref()
            .and_then(pki::Class::of_schema)
            .is_some_and(|class| pki::may(&granted, 'r', &file.r#type, class));
        if !readable {
            let kind = store::names::qualified_kind(&file.r#type);
            return Err(Status::permission_denied(format!(
                "member {member} may not read {kind}: its Member document lists {}",
                if granted.is_empty() {
                    "nothing".to_owned()
                } else {
                    granted.join(", ")
                }
            )));
        }
        let id = release::hex(&sha256);
        if self
            .spec(&file.namespace, &file.r#type, &id)
            .await?
            .is_none()
        {
            return Err(Status::not_found(format!(
                "this node holds no {}/{id}",
                file.r#type
            )));
        }
        Ok(member)
    }

    /// The name of the member whose observed state names `certificate`'s
    /// SHA-256, affirming and not quarantined; refused if none does. The
    /// line is there only while the member affirms; the other two are
    /// checked all the same.
    async fn member(&self, certificate: &[u8]) -> Result<String, Status> {
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, certificate);
        let certificate = format!("sha256:{}", release::hex(digest.as_ref()));
        let collection = store::Collection::new(CLUSTER, MEMBER_STATE);
        let members = self
            .store
            .clone()
            .list(Request::new(store_api::ListRequest {
                namespace: collection.namespace().to_owned(),
                r#type: collection.r#type,
                after: None,
                limit: 0,
            }))
            .await?
            .into_inner()
            .records;
        members
            .into_iter()
            .find(|member| {
                let read = store::Read::of(&store::api::spec(member.spec.clone()));
                read.get("certificate") == Some(certificate.as_str())
                    && read.get("tier") == Some("affirming")
                    && read.get("quarantined") == Some("false")
            })
            .and_then(|member| member.key)
            .map(|key| key.id)
            .ok_or_else(|| {
                Status::permission_denied(
                    "this node is not an affirming member of the cluster here",
                )
            })
    }

    /// The spec of `namespace`'s record `type/id`, as text, if there is one.
    async fn spec(
        &self,
        namespace: &str,
        r#type: &str,
        id: &str,
    ) -> Result<Option<String>, Status> {
        let key = store_api::Key::from(store::Key::new(namespace, r#type, id));
        let found = self
            .store
            .clone()
            .get(Request::new(key))
            .await?
            .into_inner();
        Ok(found
            .record
            .map(|record| String::from_utf8_lossy(&store::api::spec(record.spec)).into_owned()))
    }
}

/// A client of `namespace`'s holder socket, which its program may not
/// serve yet, or may restart: made for each call.
async fn holder(namespace: &str) -> Result<HolderClient<Channel>, Status> {
    let channel = client::channel(PathBuf::from(store::holder_socket(namespace)))
        .await
        .map_err(|err| {
            Status::unavailable(format!("{namespace} isn't serving its held files: {err}"))
        })?;
    Ok(HolderClient::new(channel)
        .max_decoding_message_size(MAX_MESSAGE)
        .max_encoding_message_size(MAX_MESSAGE))
}
