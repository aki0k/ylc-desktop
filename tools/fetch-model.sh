#!/usr/bin/env bash
# Fetches the bundled Vietnamese toxicity ONNX model and tokenizer at a pinned
# Hugging Face revision, verifies SHA-256 checksums, and stages them into
# `apps/ylc/resources/model/`.
#
# Usage:
#   ./tools/fetch-model.sh
#
# Environment overrides:
#   HF_REPO             Hugging Face model repo (default: dangvansam/vietnamese-toxicity)
#   HF_REV              Pinned commit SHA or revision (default: main; pin to a commit SHA in release CI)
#   MODEL_SHA256        Expected SHA-256 hex digest for model.onnx (optional; verified when non-empty)
#   TOKENIZER_SHA256    Expected SHA-256 hex digest for tokenizer.json (optional; verified when non-empty)
#   OUT_DIR             Destination directory (default: <repo>/apps/ylc/resources/model)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

HF_REPO="${HF_REPO:-Horizon-Labs/multilingual-toxicity-small}"
HF_REV="${HF_REV:-6bdda41cf23da5f6178907cf87de794f95e9cdea}"
OUT_DIR="${OUT_DIR:-${REPO_ROOT}/apps/ylc/resources/model}"

# Known-good SHA-256 checksums for the pinned HF_REV above.
MODEL_SHA256="${MODEL_SHA256:-44d470dcb255c3b369dcfb2b0bab12610513e5cca635325ea86bf104a14f0080}"
TOKENIZER_SHA256="${TOKENIZER_SHA256:-4379fe7f4a7af10b1ac15ffc8ae90f446f92082393699e9dd54b8c3b5ec0abad}"

BASE_URL="https://huggingface.co/${HF_REPO}/resolve/${HF_REV}"

sha256_file() {
	local file="$1"
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum "$file" | awk '{print $1}'
	elif command -v shasum >/dev/null 2>&1; then
		shasum -a 256 "$file" | awk '{print $1}'
	else
		echo "error: neither sha256sum nor shasum is installed" >&2
		exit 1
	fi
}

download_and_verify() {
	local remote_path="$1"
	local dest_name="$2"
	local expected_sha="$3"
	local dest_path="${OUT_DIR}/${dest_name}"
	local tmp_path="${dest_path}.part"

	mkdir -p "${OUT_DIR}"

	if [[ -f "${dest_path}" && -n "${expected_sha}" ]]; then
		local existing_sha
		existing_sha="$(sha256_file "${dest_path}")"
		if [[ "${existing_sha}" == "${expected_sha}" ]]; then
			echo "[fetch-model] ${dest_name} already present and verified (${existing_sha})"
			return 0
		fi
	fi

	echo "[fetch-model] downloading ${BASE_URL}/${remote_path} -> ${dest_path}"
	curl --fail --location --retry 3 --retry-delay 2 --progress-bar \
		-o "${tmp_path}" "${BASE_URL}/${remote_path}"

	local actual_sha
	actual_sha="$(sha256_file "${tmp_path}")"
	if [[ -n "${expected_sha}" && "${actual_sha}" != "${expected_sha}" ]]; then
		rm -f "${tmp_path}"
		echo "error: SHA-256 mismatch for ${dest_name}: expected ${expected_sha}, got ${actual_sha}" >&2
		exit 1
	fi

	mv -f "${tmp_path}" "${dest_path}"
	echo "[fetch-model] staged ${dest_name} (sha256=${actual_sha})"
}

download_and_verify "onnx/model_quantized.onnx" "model.onnx" "${MODEL_SHA256}"
download_and_verify "tokenizer.json" "tokenizer.json" "${TOKENIZER_SHA256}"

cat <<EOF

[fetch-model] Model assets ready in: ${OUT_DIR}

ONNX Runtime dynamic library placement (required when building with --features moderation-ml):
  - macOS:   apps/ylc/resources/libonnxruntime.dylib
  - Windows: apps/ylc/resources/onnxruntime.dll
  - Linux:   apps/ylc/resources/libonnxruntime.so

Extract the matching Microsoft ONNX Runtime shared library from the official NuGet package:
  https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.32.0/microsoft.ml.onnxruntime.1.32.0.nupkg
EOF
