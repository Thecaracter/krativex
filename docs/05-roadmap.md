# 05 — Roadmap

## ✅ v0.1 — MVP *(sekarang)*

- Chat UI dark theme
- Mini-router fallback multi-provider & multi-model
- Build APK otomatis via GitHub Actions (arm64 + armv7)
- Dokumentasi di `docs/`

## 🔜 v0.2 — Agent Mode

- Pilih folder project di storage HP (SAF file picker)
- Agent loop: list files → read → edit (dengan konfirmasi diff)
- Diff view merah-hijau, tombol approve/reject per perubahan
- Ketatkan CSP

## 🔜 v0.3 — Model Picker & Signing

- Dropdown model di header (ambil `/v1/models` dari provider aktif)
- Info kuota/status provider
- Release keystore + signed APK
- Tema terang/gelap

## 🔜 v0.4 — Streaming & Polish

- Streaming response (SSE) — jawaban muncul kata-per-kata
- Onboarding pertama kali yang lebih halus
- Widget quick-chat

## 🔜 v0.5 — Integrasi GitHub

- Trigger GitHub Actions build dari HP (pakai token user)
- Baca log build → auto-fix loop
- Release APK langsung dari HP

## 💭 Ide jauh

- TTS/STT (chat suara)
- Sinkron project via git (clone/push dari HP)
- Plugin system mini
