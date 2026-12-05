use std::{sync::Arc, time::{SystemTime, UNIX_EPOCH}};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use ylc_core::{ChannelId, MessageId};

use crate::{application::{BlockUserRequest, ChatStore, HistoryPermitGuard, HistoryService, ModerationPort}, domain::{ApiError, rpc::RpcRequest}};

pub(crate) struct RpcService<C: ChatStore> {
	history:    HistoryService<C>,
	moderation: Arc<dyn ModerationPort>,
}

impl<C: ChatStore> RpcService<C> {
	pub fn new(history: HistoryService<C>, moderation: Arc<dyn ModerationPort>) -> Self {
		Self { history, moderation }
	}

	pub async fn dispatch(
		&self,
		request: RpcRequest,
	) -> Result<(Value, Option<HistoryPermitGuard<C>>), ApiError> {
		if request.method == "history.page" {
			let query = decode(request.params)?;
			let history = self.history.clone();
			return blocking(move || {
				let (page, permit) = history.acquire_history(&query)?.into_parts();
				Ok((encode(&page)?, Some(permit)))
			})
			.await;
		}
		self.dispatch_value(request).await.map(|value| (value, None))
	}

	async fn dispatch_value(&self, request: RpcRequest) -> Result<Value, ApiError> {
		let params = request.params;
		match request.method.as_str() {
			"state.get" => encode(self.history.state()),
			"history.bounds" => encode(self.history.bounds()),
			"history.reveal" => {
				let raw = params["id"].as_str().ok_or_else(invalid_params)?;
				let id = MessageId::parse(raw)
					.ok_or_else(|| ApiError::bad_request("history.invalid_id", json!({ "id": raw })))?;
				encode(self.history.reveal(&id)?)
			}
			"moderation.lists.get" => {
				let moderation = Arc::clone(&self.moderation);
				blocking(move || encode(moderation.get_lists()?)).await
			}
			"moderation.block" => {
				let req: BlockUserRequest = decode(params)?;
				if ChannelId::parse(&req.channel_id).is_none() {
					return Err(ApiError::bad_request(
						"moderation.invalid_channel_id",
						json!({ "channel_id": req.channel_id }),
					));
				}
				let moderation = Arc::clone(&self.moderation);
				blocking(move || encode(moderation.block_user(req)?)).await
			}
			"moderation.unblock" => {
				let channel_id = params["channel_id"].as_str().ok_or_else(invalid_params)?.to_owned();
				let moderation = Arc::clone(&self.moderation);
				blocking(move || {
					let removed = moderation.unblock_user(&channel_id)?;
					Ok(json!({ "channel_id": channel_id, "removed": removed }))
				})
				.await
			}
			"moderation.log.list" => {
				let query = decode(params)?;
				let moderation = Arc::clone(&self.moderation);
				blocking(move || encode(moderation.moderation_log(&query)?)).await
			}
			"ping" => {
				let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
				Ok(json!({ "server_time_ms": now.as_millis() }))
			}
			_ => Err(ApiError::not_found("rpc.method_not_found", json!({ "method": request.method }))),
		}
	}
}

pub(crate) fn decode<T: DeserializeOwned>(params: Value) -> Result<T, ApiError> {
	serde_json::from_value(params).map_err(|_| invalid_params())
}

fn invalid_params() -> ApiError { ApiError::bad_request("rpc.invalid_params", json!({})) }

fn encode(value: impl Serialize) -> Result<Value, ApiError> {
	serde_json::to_value(value).map_err(|_| internal())
}

fn internal() -> ApiError {
	ApiError::new(http::StatusCode::INTERNAL_SERVER_ERROR, "server.internal", json!({}))
}

pub(crate) async fn blocking<T: Send + 'static>(
	task: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
	tokio::task::spawn_blocking(task).await.map_err(|_| internal())?
}
