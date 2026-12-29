#!/usr/bin/env bash
set -euo pipefail

# Packages the self-contained PdfPort Manifest V3 browser extension (Chrome, Edge, Brave, Firefox).
# Includes the offline web viewer (HTML/CSS/JS + PDF.js + compiled WASM bundle) inside viewer/.
#
# Usage:
#   ./scripts/package_extension.sh [--out dist/pdfport-extension.zip] [--stage-dir dist/pdfport-extension]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

OUT_ZIP="${ROOT_DIR}/dist/pdfport-extension.zip"
STAGE_DIR=""
KEEP_STAGE=false

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      OUT_ZIP="$2"
      shift 2
      ;;
    --stage-dir)
      STAGE_DIR="$2"
      KEEP_STAGE=true
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

# Convert relative OUT_ZIP to absolute path
case "${OUT_ZIP}" in
  /*) ;;
  *) OUT_ZIP="$(pwd)/${OUT_ZIP}" ;;
esac

if [[ -z "${STAGE_DIR}" ]]; then
  STAGE_DIR="$(mktemp -d)"
  trap 'rm -rf "${STAGE_DIR}"' EXIT
else
  rm -rf "${STAGE_DIR}"
  mkdir -p "${STAGE_DIR}"
fi

mkdir -p "$(dirname "${OUT_ZIP}")"

# Copy core MV3 extension files (exclude store docs/README from the distributable zip)
cp "${ROOT_DIR}/extension/manifest.json" "${STAGE_DIR}/"
cp "${ROOT_DIR}/extension/background.js" "${STAGE_DIR}/"
cp "${ROOT_DIR}/extension/popup.html" "${STAGE_DIR}/"
cp "${ROOT_DIR}/extension/popup.css" "${STAGE_DIR}/"
cp "${ROOT_DIR}/extension/popup.js" "${STAGE_DIR}/"
cp -r "${ROOT_DIR}/extension/icons" "${STAGE_DIR}/icons"

# Always bundle the offline pure-JS viewer; include WASM engine when web/pkg is built
mkdir -p "${STAGE_DIR}/viewer"
cp "${ROOT_DIR}/web/index.html" "${STAGE_DIR}/viewer/"
cp "${ROOT_DIR}/web/theme-init.js" "${STAGE_DIR}/viewer/"
cp "${ROOT_DIR}/web/styles.css" "${STAGE_DIR}/viewer/"
cp "${ROOT_DIR}/web/app.js" "${STAGE_DIR}/viewer/"
cp "${ROOT_DIR}/web/js-portfolio.js" "${STAGE_DIR}/viewer/"
cp "${ROOT_DIR}/web/icon-192.png" "${STAGE_DIR}/viewer/"
cp "${ROOT_DIR}/web/icon-512.png" "${STAGE_DIR}/viewer/"
cp -r "${ROOT_DIR}/web/vendor" "${STAGE_DIR}/viewer/vendor"

if [[ -f "${ROOT_DIR}/web/pkg/pdfport_wasm.js" && -f "${ROOT_DIR}/web/pkg/pdfport_wasm_bg.wasm" ]]; then
  mkdir -p "${STAGE_DIR}/viewer/pkg"
  cp "${ROOT_DIR}/web/pkg/pdfport_wasm.js" "${STAGE_DIR}/viewer/pkg/"
  cp "${ROOT_DIR}/web/pkg/pdfport_wasm_bg.wasm" "${STAGE_DIR}/viewer/pkg/"
  echo "Bundled offline WASM + pure-JS fallback viewer into extension/viewer/."
else
  echo "Bundled offline pure-JS viewer into extension/viewer/ (web/pkg/ not found; WASM editor disabled)." >&2
fi

rm -f "${OUT_ZIP}"
(cd "${STAGE_DIR}" && zip -qr "${OUT_ZIP}" .)

echo "Created ${OUT_ZIP} ($(wc -c < "${OUT_ZIP}") bytes)"
if [[ "${KEEP_STAGE}" == "true" ]]; then
  echo "Unpacked extension staged at ${STAGE_DIR}"
fi
