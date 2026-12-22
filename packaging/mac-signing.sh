# Source from macos.sh. Only a complete credential set enables distribution signing;
# otherwise everything is signed ad hoc and the build continues (never aborts).
sign_app=(--sign -)
sign_worker=(--sign -)
signing_dir=
if [[ -n "${MAC_CERTIFICATES_P12:-}" && -n "${MAC_P12_PASSWORD:-}" && -n "${MAC_APP_IDENTITY:-}" \
      && -n "${APPLE_API_P8:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ]]; then
  umask 077
  signing_dir=$(mktemp -d)
  keychain="$signing_dir/build.keychain-db"
  cleanup_signing() {
    security delete-keychain "$keychain" >/dev/null 2>&1 || true
    rm -rf "$signing_dir"
  }
  trap cleanup_signing EXIT
  printf '%s' "$MAC_CERTIFICATES_P12" | tr -d '[:space:]' | base64 -D > "$signing_dir/certs.p12"
  printf '%s' "$APPLE_API_P8" | tr -d '[:space:]' | base64 -D > "$signing_dir/key.p8"
  password=$(openssl rand -hex 32)
  security create-keychain -p "$password" "$keychain"
  # Ohne diese Zeile sperrt sich der Bund nach fuenf Minuten, mitten im Signieren der GStreamer-Dateien.
  security set-keychain-settings -lut 21600 "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  security list-keychains -d user -s "$keychain" $(security list-keychains -d user | tr -d '"')
  security import "$signing_dir/certs.p12" -k "$keychain" -P "$MAC_P12_PASSWORD" -T /usr/bin/codesign
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
  unset password MAC_P12_PASSWORD MAC_CERTIFICATES_P12 APPLE_API_P8
  sign_app=(--options runtime --timestamp --keychain "$keychain" --sign "$MAC_APP_IDENTITY")
  sign_worker=("${sign_app[@]}" --entitlements packaging/gstreamer.entitlements)
  echo "macOS: Developer ID ($MAC_APP_IDENTITY), Notarisierung mit notarytool"
else
  echo "macOS: keine vollständigen Signier-Secrets – ad hoc signiert, nicht notarisiert"
fi
notarize() {
  xcrun notarytool submit "$1" --key "$signing_dir/key.p8" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER" --wait
  xcrun stapler staple "$2"
  xcrun stapler validate "$2"
}
