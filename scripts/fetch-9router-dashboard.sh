#!/usr/bin/env bash
# Ambil dashboard.js 9Router ASLI dari upstream (commit pinned) saat build.
#
# Kenapa dashboard.js tidak disimpan di repo ini:
# bundle upstream berisi Google OAuth client id/secret PUBLIK milik 9router
# (bukan rahasia kita) yang kena GitHub secret-scanning push protection.
# Daripada memalsukan/mengubah aset upstream, file asli (byte-identik) diambil
# dari upstream pada commit yang di-pin lalu diverifikasi SHA-256 di sini.
#
# Dipanggil oleh .github/workflows/android.yml sebelum build APK.
# (Jangan dijalankan di laptop user — build cuma di GitHub Actions.)
set -euo pipefail

UPSTREAM_REPO="SyaPratama/9router-rust"
UPSTREAM_SHA="c6ab079f1d90cbcb42a4ba4a7cb5115f32d0b1c3"
EXPECTED_SHA256="67d29a72e1591980b2c9d989166f9b79d27fbec4fd601fb8e7b6e015fa46656d"
DEST="src-tauri/router9/src/web/assets/dashboard.js"
URL="https://raw.githubusercontent.com/${UPSTREAM_REPO}/${UPSTREAM_SHA}/src/web/assets/dashboard.js"

TMP="${DEST}.download"
mkdir -p "$(dirname "$DEST")"
curl -fsSL --retry 3 --retry-delay 2 "$URL" -o "$TMP"

GOT=$(sha256sum "$TMP" | awk '{print $1}')
if [ "$GOT" != "$EXPECTED_SHA256" ]; then
  rm -f "$TMP"
  echo "dashboard.js upstream TIDAK cocok checksum: dapat $GOT, harus $EXPECTED_SHA256" >&2
  exit 1
fi
mv "$TMP" "$DEST"
echo "dashboard.js upstream OK: $GOT ($(wc -c < "$DEST") bytes, commit $UPSTREAM_SHA)"
