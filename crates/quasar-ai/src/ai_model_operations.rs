use super::*;
use crate::ai_transport::{Consent, Operation};
use std::time::Duration;
pub struct PendingImageOperation {
    selection: ResolvedSelection,
    receipt: ai_protocols::PendingImageJob,
}
impl PendingImageOperation {
    pub fn receipt(&self) -> &ai_protocols::PendingImageJob {
        &self.receipt
    }
    pub fn profile(&self) -> &ConnectionProfile {
        &self.selection.profile
    }
}
#[cfg_attr(not(test), allow(dead_code))]
pub struct PreparedImagePoll {
    pub urls: Vec<url::Url>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub model_route: String,
    pub consent: Consent,
}
#[cfg(any(test, feature = "test-support"))]
pub(super) fn qa_async_image_job() -> (ResolvedSelection, PendingImageOperation) {
    let catalog = Catalog::bundled().expect("bundled gallery catalog");
    let model = catalog
        .models
        .iter()
        .find(|model| {
            model.provider_id == "digitalocean"
                && model.model_type == "image"
                && model.api_routes.iter().any(|route| {
                    ai_integrations::image_family("digitalocean", route)
                        .is_ok_and(|family| family == ai_protocols::ImageFamily::DigitalOceanAsync)
                })
        })
        .expect("DigitalOcean image fixture");
    let index = model
        .api_routes
        .iter()
        .position(|route| {
            ai_integrations::image_family("digitalocean", route)
                .is_ok_and(|family| family == ai_protocols::ImageFamily::DigitalOceanAsync)
        })
        .expect("audited async route");
    let route = model.api_routes[index].clone();
    let profile = ConnectionProfile::new(
        "digitalocean".into(),
        "Synthetic image job".into(),
        route.base_url.clone(),
        route.protocol.clone(),
        crate::ai_registry::AuthMethod::ApiKey,
    )
    .unwrap();
    let selection = ResolvedSelection {
        operation: SelectionOperation::Image,
        environment_binding: None,
        binding: ModelBinding {
            connection_id: profile.id.clone(),
            model: ModelRef {
                provider_id: model.provider_id.clone(),
                catalog_key: model.catalog_key.clone(),
            },
            route_index: index,
            wire_model_id: model.wire_model_id.clone(),
        },
        profile,
        route,
        model_metadata: model.metadata.clone(),
        model_type: model.model_type.clone(),
        text_candidate: model.text_candidate,
        max_output_tokens: 1024,
        credential_generation: 0,
        access_credential_generation: 0,
        credential_persisted: false,
        access_credential_persisted: false,
    };
    let receipt = ai_protocols::PendingImageJob {
        provider_id: "digitalocean".into(),
        model_id: model.wire_model_id.clone(),
        request_id: "synthetic-gallery-job".into(),
    };
    let job = PendingImageOperation {
        selection: selection.clone(),
        receipt,
    };
    prepare_image_poll(&job).expect("pure gallery poll preview");
    (selection, job)
}
pub fn bind_image_job(
    selection: &ResolvedSelection,
    receipt: ai_protocols::PendingImageJob,
) -> Result<PendingImageOperation> {
    selection.validate_operation(SelectionOperation::Image)?;
    ensure!(
        matches!(
            selection.profile.provider_id.as_str(),
            "digitalocean" | "klingai" | "fastrouter"
        ) && receipt.provider_id == selection.profile.provider_id
            && receipt.model_id == selection.binding.wire_model_id,
        RuntimePhrase("msg.2ac6c36959deb61d")
    );
    current_selection(selection)?;
    check_credential_generations(selection)?;
    let job = PendingImageOperation {
        selection: selection.clone(),
        receipt,
    };
    prepare_image_poll(&job)?;
    Ok(job)
}
pub fn prepare_image_poll(job: &PendingImageOperation) -> Result<PreparedImagePoll> {
    let selection = &job.selection;
    selection.validate_operation(SelectionOperation::Image)?;
    let base = if job.receipt.provider_id == "fastrouter" {
        let reviewed = selection
            .profile
            .public_settings
            .get("base_url")
            .ok_or_else(|| anyhow::anyhow!(RuntimePhrase("msg.f8853774d053dc55")))?;
        ensure!(
            reviewed == ai_integrations::fastrouter::ENDPOINT,
            RuntimePhrase("msg.4bc6396d4aaf0cf8")
        );
        reviewed.clone()
    } else {
        expanded_endpoint(selection)?
    };
    let urls = match job.receipt.provider_id.as_str() {
        "digitalocean" => ai_integrations::digitalocean::poll_urls(&base, &job.receipt)?.to_vec(),
        "klingai" => ai_integrations::kling::poll_urls(&base, &job.receipt)?,
        "fastrouter" => ai_integrations::fastrouter::poll_urls(&base, &job.receipt)?,
        _ => bail!(RuntimePhrase("msg.ace2876c6b23c4e9")),
    };
    ensure!(
        !urls.is_empty() && urls.len() <= 2,
        RuntimePhrase("msg.3137d0c3ab68da6b")
    );
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&(
        "image-job-poll-v1",
        selection.model_route_binding()?,
        &job.receipt.provider_id,
        &job.receipt.model_id,
        &job.receipt.request_id,
        urls.iter().map(url::Url::as_str).collect::<Vec<_>>(),
    ))?);
    let model_route = format!("image-job:{:x}", hash.finalize());
    let consent = Consent {
        target_id: 0,
        session_epoch: 0,
        ssh_fingerprint: String::new(),
        connection_id: selection.profile.id.clone(),
        account_scope: selection.account_scope()?,
        credential_generation: selection.credential_generation,
        access_generation: selection.access_credential_generation,
        revision: selection.profile.revision,
        model_route: model_route.clone(),
        proxy_binding: crate::network_proxy::ai_binding(),
        operation: Operation::ImageJobPoll,
        destinations: urls.iter().map(ToString::to_string).collect(),
        ttl: Duration::from_secs(300),
    };
    Ok(PreparedImagePoll {
        urls,
        model_route,
        consent,
    })
}
fn check(job: &PendingImageOperation, lease: &RequestLease) -> Result<PreparedImagePoll> {
    let prepared = prepare_image_poll(job)?;
    lease.check_binding(&prepared.consent)?;
    current_selection(&job.selection)?;
    check_credential_generations(&job.selection)?;
    Ok(prepared)
}
pub async fn poll_image_job(
    job: &PendingImageOperation,
    override_secret: Option<Zeroizing<String>>,
    lease: &RequestLease,
) -> Result<ai_protocols::DecodedResponse> {
    let prepared = check(job, lease)?;
    let selection = &job.selection;
    let credential = resolved_credential(selection, override_secret, lease)?
        .ok_or_else(|| anyhow::anyhow!(RuntimePhrase("msg.9f8e2571ffd43df0")))?;
    let token = if credential.kind == CredentialKind::SensitiveHeaders {
        None
    } else {
        Some(auth_token(&credential, selection)?)
    };
    let known = known_secrets(Some(&credential), token.as_ref());
    validate_public_selection_secrets(selection, &known)?;
    async fn get(
        job: &PendingImageOperation,
        url: &url::Url,
        credential: &CredentialValue,
        token: Option<&Zeroizing<String>>,
        known: &[Zeroizing<String>],
        lease: &RequestLease,
    ) -> Result<ai_transport::HttpResponse> {
        check(job, lease)?;
        ensure!(
            !contains_known(url.as_str(), known),
            RuntimePhrase("msg.293a336d0c57cbbd")
        );
        credential_destination(&job.selection, url, credential)?;
        let mut headers = HeaderMap::new();
        if credential.kind == CredentialKind::SensitiveHeaders {
            sensitive_bundle_headers(&job.selection, credential, &mut headers, url)?;
        } else {
            let token =
                token.ok_or_else(|| anyhow::anyhow!(RuntimePhrase("msg.a43eba3624407ecb")))?;
            sensitive(
                &mut headers,
                "authorization",
                &format!("Bearer {}", token.as_str()),
            )?;
        }
        let response = ai_transport::execute(
            HttpRequest {
                method: reqwest::Method::GET,
                url: url.clone(),
                headers,
                body: Vec::new(),
                max_response_bytes: 128 * 1024,
            },
            lease,
        )
        .await?;
        check(job, lease)?;
        Ok(response)
    }
    for _ in 0..63 {
        let status = get(
            job,
            &prepared.urls[0],
            &credential,
            token.as_ref(),
            &known,
            lease,
        )
        .await?;
        let state = match job.receipt.provider_id.as_str() {
            "digitalocean" => {
                ai_integrations::digitalocean::decode_status(&job.receipt, &status.body)?
            }
            "klingai" => ai_integrations::kling::decode_status(&job.receipt, &status.body)?,
            "fastrouter" => ai_integrations::fastrouter::decode_status(&job.receipt, &status.body)?,
            _ => bail!(RuntimePhrase("msg.faaa971901f97848")),
        };
        if state == ai_integrations::digitalocean::ImageJobState::Completed {
            let images = if prepared.urls.len() == 1 {
                match job.receipt.provider_id.as_str() {
                    "klingai" => ai_integrations::kling::decode_result(&job.receipt, &status.body)?,
                    "fastrouter" => {
                        ai_integrations::fastrouter::decode_result(&job.receipt, &status.body)?
                    }
                    _ => bail!(RuntimePhrase("msg.1d2081980bb77ee5")),
                }
            } else {
                let response = get(
                    job,
                    &prepared.urls[1],
                    &credential,
                    token.as_ref(),
                    &known,
                    lease,
                )
                .await?;
                ai_integrations::digitalocean::decode_result(&job.receipt, &response.body)?
            };
            ensure!(
                !images.is_empty() && images.len() <= 1,
                RuntimePhrase("msg.af5d42c7a8a93f20")
            );
            for image in &images {
                if let ai_protocols::GeneratedImage::Remote { url } = image {
                    ensure!(
                        !contains_known(url.as_str(), &known),
                        RuntimePhrase("msg.b8bc986a73521fec")
                    );
                }
            }
            check(job, lease)?;
            return Ok(ai_protocols::DecodedResponse::Images(images));
        }
    }
    bail!(RuntimePhrase("msg.03f679103de257df"))
}


