use serde_json::json;
use threadterm_client::Client;

/// Reuse a lease already held by an open Chat in this window; release a lease
/// acquired just for this operation even if the provider refuses a change.
pub(crate) async fn with_member_lease<T, F>(
    client: &Client,
    session_id: &str,
    held_epoch: Option<i64>,
    apply: impl FnOnce(i64) -> F,
) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>>,
{
    if let Some(epoch) = held_epoch {
        return apply(epoch).await;
    }
    let claim = client
        .request(
            "session.claim",
            json!({
                "sessionId":session_id,"clientId":client.principal,
            }),
        )
        .await
        .map_err(|error| error.message)?;
    let epoch = claim["leaseEpoch"]
        .as_i64()
        .ok_or_else(|| "stale_lease".to_owned())?;
    let result = apply(epoch).await;
    let release = client
        .request(
            "session.release",
            json!({
                "sessionId":session_id,"leaseEpoch":epoch,
            }),
        )
        .await
        .map_err(|error| error.message);
    result.and_then(|value| release.map(|_| value))
}
