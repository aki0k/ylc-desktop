//! Capture and inspect a live chat batch.

use std::{env, error::Error, fs::OpenOptions, io::Write};

use ylc_core::ChatSource;
use ylc_youtube::YouTubeSource;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
	let mut args = env::args_os().skip(1);
	let usage = "usage: capture <live-url-or-id> [new-fixture.json]";
	let target = args.next().ok_or(usage)?.into_string().map_err(|_| usage)?;
	let output = args.next();
	if args.next().is_some() {
		return Err(usage.into());
	}

	let mut source = YouTubeSource::builder().target(target.parse()?).build()?;
	source.connect().await?;
	let (raw, batch) = source.capture_batch().await?;
	if let Some(output) = output {
		OpenOptions::new().write(true).create_new(true).open(output)?.write_all(raw.as_bytes())?;
	}
	for event in batch.events {
		println!("{}", serde_json::to_string(&event)?);
	}
	Ok(())
}
