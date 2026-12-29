# ⚒ Krativex

> Agent AI coding lokal untuk Android — nggak kenal limit.

Krativex adalah aplikasi Android yang membawa **mini-router AI + agent coding** langsung di HP:
tanpa server luar, tanpa Termux, tanpa Node. Core-nya **Rust**, ringan (~10 MB).

## Fitur v0.1

- 💬 Chat UI modern (dark, native-feel)
- 🔀 **Multi-provider fallback** — daftar provider berurutan, kalau satu limit/gagal otomatis pindah ke bawahnya
- 📱 Build otomatis via GitHub Actions → APK siap install di Release

## Roadmap

- [ ] v0.2 — Agent mode: baca/edit file project di HP + diff view
- [ ] v0.3 — Model picker + info kuota provider
- [ ] v0.4 — Streaming response
- [ ] v0.5 — Trigger GitHub Actions (build project dari HP)

## Struktur

```
krativex/
├── ui/                    # Frontend (HTML/CSS/JS murni)
├── src-tauri/             # Core Rust (mini-router + agent)
│   ├── src/lib.rs         # Router fallback + Tauri commands
│   └── tauri.conf.json
├── app-icon.png           # Sumber icon
└── .github/workflows/     # Build APK di cloud
```

## Build

Build dilakukan otomatis oleh GitHub Actions setiap push ke `main`.
APK bisa diambil di tab **Actions → Artifacts**, atau dari **Releases** (jika ada tag).

Build lokal (opsional, butuh Rust + Android SDK):

```bash
npm i -g @tauri-apps/cli
npx tauri icon app-icon.png
npx tauri android init
npx tauri android build --apk
```
