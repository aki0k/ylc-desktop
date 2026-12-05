//! Build script ensuring Vite production web assets exist in `web/dist/` before `rust-embed` runs.

use std::{env, path::{Path, PathBuf}, process::Command};

const REQUIRED_ASSETS: &[&str] = &[
	"index.html",
	"shared/fonts/lexend-deca-vietnamese-wght-normal.woff2",
	"shared/fonts/lexend-deca-latin-wght-normal.woff2",
	"shared/fonts/lexend-deca-latin-ext-wght-normal.woff2",
];

const WATCH_PATHS: &[&str] =
	&["package.json", "bun.lock", "tsconfig.json", "vite.config.ts", "index.html", "public", "src"];

fn main() {
	let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR set"));
	let web_dir = manifest_dir.join("../../web");
	let dist_dir = web_dir.join("dist");

	for rel in WATCH_PATHS {
		println!("cargo:rerun-if-changed={}", web_dir.join(rel).display());
	}
	println!("cargo:rerun-if-env-changed=YLC_SKIP_WEB_BUILD");

	let skip_build = env::var("YLC_SKIP_WEB_BUILD")
		.is_ok_and(|value| matches!(value.trim(), "1" | "true" | "TRUE" | "yes" | "YES"));

	let mut missing = missing_assets(&dist_dir);
	if !missing.is_empty() && !skip_build {
		build_web_assets(&web_dir);
		missing = missing_assets(&dist_dir);
	}

	assert!(
		missing.is_empty(),
		"Required embedded web assets are missing from {}:\n  - {}\nRun `cd web && bun install && bun run build` (or install Bun so Cargo can build them automatically).",
		dist_dir.display(),
		missing.join("\n  - "),
	);
}

fn missing_assets(dist_dir: &Path) -> Vec<&'static str> {
	REQUIRED_ASSETS.iter().copied().filter(|rel| !dist_dir.join(rel).is_file()).collect()
}

fn build_web_assets(web_dir: &Path) {
	let bun = env::var("BUN").unwrap_or_else(|_| "bun".to_owned());

	if !web_dir.join("node_modules").is_dir() {
		let status =
			Command::new(&bun).args(["install", "--frozen-lockfile"]).current_dir(web_dir).status();
		match status {
			Ok(code) if code.success() => {}
			Ok(code) => panic!("`{bun} install --frozen-lockfile` failed with status {code}"),
			Err(err) => panic!(
				"Failed to run `{bun} install --frozen-lockfile` in {}: {err}. Install Bun or prebuild `web/dist/` first.",
				web_dir.display()
			),
		}
	}

	let status = Command::new(&bun).args(["run", "build"]).current_dir(web_dir).status();
	match status {
		Ok(code) if code.success() => {}
		Ok(code) => panic!("`{bun} run build` failed with status {code}"),
		Err(err) => panic!(
			"Failed to run `{bun} run build` in {}: {err}. Install Bun or prebuild `web/dist/` first.",
			web_dir.display()
		),
	}
}
