//! Integration coverage for the public chat engine API.

use std::time::Duration;

use serde_json::{Value, json};
use ylc_youtube::{ChatResponse, LiveTarget};

#[test]
fn converts_trimmed_live_captures() {
	let batch =
		ChatResponse::parse(include_str!("fixtures/live-captured.json")).unwrap().into_batch();
	let events = serde_json::to_value(batch.events).unwrap();
	assert_eq!(batch.retry_after, Duration::from_secs(1));
	assert_eq!(events.as_array().unwrap().len(), 5);
	assert_eq!(events[0]["kind"], "message");
	assert_eq!(events[0]["author"]["channel_id"], "UCabcdefghijklmnopqrstuv");
	assert_eq!(events[0]["t"], 1_796_436_000_123_i64);
	assert_eq!(events[0]["parts"], json!([{"text":"Xin chào! "},{"emoji":"😊"}]));
	assert_eq!(events[1]["kind"], "membership");
	assert_eq!(events[1]["variant"], "new_member");
	assert_eq!(events[1]["label"], "Example tier");
	assert_eq!(events[1]["author"]["member"]["months"], 2);
	assert_eq!(events[2]["kind"], "super_chat");
	assert_eq!(events[2]["colors"]["header"], "#00B8D4");
	assert_eq!(events[2]["colors"]["body"], "#00E5FF");
	assert_eq!(events[2]["tier"], 2);
	assert!(!events[2]["amount"].as_str().unwrap().is_empty());
	assert_eq!(events[3]["kind"], "membership");
	assert_eq!(events[3]["variant"], "gift_purchase");
	assert_eq!(events[3]["author"]["name"], "@giver");
	assert_eq!(events[3]["count"], 5);
	assert_eq!(events[4], json!({"kind":"removed","id":"removed-1"}));
}

#[test]
fn handles_renderer_variants_and_skips_unknown_items() {
	let batch =
		ChatResponse::parse(include_str!("fixtures/renderer-cases.json")).unwrap().into_batch();
	assert_eq!(batch.retry_after, Duration::from_secs(3));
	let events = serde_json::to_value(batch.events).unwrap();
	assert_eq!(events.as_array().unwrap().len(), 8);
	assert_eq!(events[0]["author"]["roles"], json!(["owner", "moderator", "verified", "member"]));
	assert_eq!(events[0]["author"]["member"]["months"], 12);
	assert_eq!(events[0]["parts"][2]["custom"]["url"], "https://example.com/party.png");
	assert_eq!(events[1]["kind"], "super_sticker");
	assert_eq!(events[1]["sticker"]["alt"], "A dancing cat");
	assert_eq!(events[1]["colors"]["text"], "#0B1A1F80");
	assert_eq!(events[1]["tier"], 3);
	assert_eq!(events[2]["kind"], "membership");
	assert_eq!(events[2]["variant"], "milestone");
	assert_eq!(events[2]["months"], 12);
	assert_eq!(events[2]["parts"], json!([{"text":"Still here!"}]));
	assert_eq!(events[3]["variant"], "gift_redeemed");
	assert_eq!(events[3]["from"], "@giver");
	assert_eq!(events[3]["author"]["roles"], json!(["member"]));
	assert_eq!(events[4], json!({"kind":"removed","id":"deleted-1"}));
	assert_eq!(events[5], json!({"kind":"removed","id":"roles-1"}));
	assert_eq!(events[6]["parts"], json!([{"text":"Updated"}]));
	assert_eq!(events[7], json!({"kind":"removed","id":"placeholder-1"}));
}

#[test]
fn missing_actions_and_unknown_continuations_are_tolerated() {
	let body = json!({
			"continuationContents": { "liveChatContinuation": { "continuations": [
					{"unknownContinuationData": {}},
					{"timedContinuationData": {"continuation":"use-this","timeoutMs":20}}
			]}}
	});
	let batch = ChatResponse::parse(&body.to_string()).unwrap().into_batch();
	assert!(batch.events.is_empty());
	assert_eq!(batch.retry_after, Duration::from_secs(1));
	assert!(ChatResponse::parse(&Value::Null.to_string()).is_err());
}

#[test]
fn accepts_live_targets_and_normalizes_the_destination() {
	for link in [
		"abcdefghijk",
		"http://youtu.be/abcdefghijk?si=unused",
		"https://www.youtube.com/watch?list=other&v=abcdefghijk",
		"https://m.youtube.com/live/abcdefghijk",
	] {
		assert_eq!(
			link.parse::<LiveTarget>().unwrap().live_url().as_str(),
			"https://www.youtube.com/watch?v=abcdefghijk"
		);
	}
	let handle = "https://www.youtube.com/@%C4%90an/live".parse::<LiveTarget>().unwrap();
	assert_eq!(handle, "@Đan".parse::<LiveTarget>().unwrap());
	assert_eq!(handle.live_url().as_str(), "https://www.youtube.com/@%C4%90an/live");
	assert_eq!(
		"UCabcdefghijklmnopqrstuv".parse::<LiveTarget>().unwrap().live_url().as_str(),
		"https://www.youtube.com/channel/UCabcdefghijklmnopqrstuv/live"
	);
	for bad in [
		"https://www.youtube.com.example/watch?v=abcdefghijk",
		"https://user@www.youtube.com/watch?v=abcdefghijk",
		"https://youtu.be/bad",
		"https://www.youtube.com/@example%2Fwatch/live",
		"ftp://youtube.com/watch?v=abcdefghijk",
	] {
		assert!(bad.parse::<LiveTarget>().is_err(), "{bad}");
	}
}

#[test]
fn converts_captured_super_sticker_and_gift_redemption() {
	let batch =
		ChatResponse::parse(include_str!("fixtures/replay-captured.json")).unwrap().into_batch();
	let [sticker, redemption] = batch.events.as_slice() else {
		panic!("expected a sticker and a gift redemption");
	};
	let sticker = serde_json::to_value(sticker).unwrap();
	assert_eq!(sticker["kind"], "super_sticker");
	assert_eq!(sticker["amount"], "¥200");
	assert_eq!(sticker["tier"], 2);
	assert_eq!(sticker["colors"]["header"], "#00E5FF");
	assert_eq!(sticker["colors"]["body"], "#00E5FF");
	assert_eq!(sticker["colors"]["text"], "#000000");
	assert_eq!(
		sticker["sticker"],
		json!({"url": "https://example.com/sticker.png", "alt": "Sticker description"})
	);

	let redemption = serde_json::to_value(redemption).unwrap();
	assert_eq!(redemption["variant"], "gift_redeemed");
	assert_eq!(redemption["author"]["name"], "@recipient");
	assert_eq!(redemption["author"]["roles"], json!(["member"]));
	assert_eq!(redemption["from"], "@example from chat");
}
