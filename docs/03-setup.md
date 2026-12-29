# 03 — Setup & Build

## Cara paling mudah (tanpa install apa-apa) ☁️

Build terjadi otomatis di GitHub Actions:

1. Push/merge apa pun ke `main` (yang menyentuh kode) → Actions jalan
2. Buka tab **Actions** → pilih run terbaru → download artifact `krativex-apk`
3. Atau: push tag (mis. `v0.1.0`) → APK langsung nempel di **Releases**

```bash
# trigger manual juga bisa:
gh workflow run android.yml

# lihat status:
gh run list --workflow android.yml

# download APK:
gh run download <run-id> -n krativex-apk
```

> Jalur build pertama memakan waktu ~15-25 menit (compile Rust 4 arsitektur).
> Build berikutnya lebih cepat karena cache.

## Install APK ke HP

1. Download APK (`app-universal-release.apk` atau `app-arm64-v8a-release.apk`)
2. Buka di HP → izinkan "install dari sumber tidak dikenal"
3. Selesai — buka Krativex

APK di-sign dengan **debug keystore** (cukup untuk sideload sendiri).
Signing resmi (release keystore) menyusul di v0.3.

## Build lokal (opsional) 💻

Butuh: Rust, Node.js, Android SDK + NDK, JDK 17.

```bash
npm install -g @tauri-apps/cli
npx tauri icon app-icon.png
npx tauri android init
npx tauri android build --apk              # semua target
npx tauri android build --apk --target aarch64   # arm64 saja (lebih cepat)
```

Hasil: `src-tauri/gen/android/app/build/outputs/apk/`

## Cek cepat pasangan app ↔ HP

Saat setting provider di app, `Base URL` harus bisa dijangkau HP:

| Sumber provider | Base URL untuk HP |
|---|---|
| Provider online (bihub, openrouter, dll via 9Router) | `http://<IP-LAPTOP>:20128/v1` — laptop & HP harus 1 WiFi |
| API provider langsung | URL resmi provider (mis. `https://openrouter.ai/api/v1`) |

> `localhost` / `10.0.2.2` hanya berlaku di emulator, bukan HP asli.
