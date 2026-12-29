# 02 — Architecture

## Stack

| Layer | Teknologi | Kenapa |
|-------|-----------|--------|
| Core / router | **Rust** | Ringan, aman memory, 1 binary |
| Packaging mobile | **Tauri 2** | Rust core + WebView UI, support Android |
| UI | HTML/CSS/JS murni | Nggak perlu bundler, cepat |
| HTTP client | `reqwest` + rustls | Cross-compile Android tanpa openssl |
| CI/CD | GitHub Actions | Build APK di cloud, laptop nol install |

## Struktur folder

```
krativex/
├── ui/
│   └── index.html          # Seluruh UI chat (self-contained)
├── src-tauri/
│   ├── Cargo.toml          # Dependency Rust (tauri, reqwest, serde)
│   ├── build.rs
│   ├── tauri.conf.json     # ID app, window, bundle icon
│   ├── capabilities/
│   │   └── default.json    # Permission Tauri 2 (core:default)
│   └── src/
│       ├── main.rs         # Entry point
│       └── lib.rs          # ⭐ Mini-router + command `chat`
├── .github/workflows/
│   └── android.yml         # Build APK di cloud
├── app-icon.png            # Sumber icon (tauri icon generate semua ukuran)
└── docs/                   # Dokumentasi (folder ini)
```

## Alur data (v0.1 — chat)

```
[UI: input user]
      ↓ invoke("chat", { providers, messages })   ← IPC Tauri
[Rust: lib.rs::chat]
      ↓ loop provider → loop model
      ↓ POST {baseUrl}/chat/completions
[Provider AI]
      ↓ respons JSON
[Rust: ambil choices[0].message.content]
      ↓ ChatResult { content, provider_used, model_used, attempts }
[UI: render bubble + meta]
```

## Mini-router (fallback)

Logika inti di `src-tauri/src/lib.rs::chat`:

1. Terima daftar `Provider { name, base_url, api_key, models[] }` dari UI
2. **Berurutan**: provider 1 model 1 → gagal → provider 1 model 2 → gagal → provider 2 model 1 → dst.
3. Sukses = respons `choices[0].message.content` tidak kosong
4. Semua kegagalan dicatat di `attempts` dan ditampilkan di UI (transparan)
5. Timeout per request: 120 detik

## Keamanan

- API key provider disimpan di **localStorage HP** (frontend), dikirim per-request ke Rust — tidak pernah ditulis ke disk oleh core
- HTTP pakai **rustls** (TLS di Rust, bukan openssl) — wajib untuk cross-compile Android
- CSP saat ini `null` (MVP); akan diketatkan di v0.2

## Build pipeline

`push` ke `main` (yang menyentuh `src-tauri/**`, `ui/**`, workflow) →
Actions: Java 17 + Android SDK + NDK r27c + Rust (4 target arch) →
`tauri icon` → `tauri android init` → `tauri android build --apk` (arm64 + armv7) →
upload artifact; kalau push **tag** → APK otomatis nempel di **Releases**.
