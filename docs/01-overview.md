# 01 — Overview

## Apa itu Krativex?

**Krativex** adalah aplikasi Android yang membawa **agent AI coding + router provider** langsung di HP kamu — tanpa server luar, tanpa Termux, tanpa Node.js.

Satu APK (~10 MB), jalan mandiri:

```
┌─────────────────── HP ────────────────────┐
│  Krativex                                 │
│  ├─ UI chat (WebView, native-feel)        │
│  ├─ Mini-router Rust (fallback provider)  │
│  └─ Agent loop (v0.2+: baca/edit file)    │
└───────────────────────────────────────────┘
              ↓ butuh internet ↓
     Provider AI gratis (9Router, bihub, dll)
```

## Filosofi

1. **"Nggak kenal limit"** — kalau provider 1 limit, otomatis pindah ke provider 2, terus 3. Nama *Krativex* diambil dari ide *creative + vex* (pemecah kebuntuan).
2. **Laptop tipis, kerjaan berat di cloud** — build Rust/Android dilakukan GitHub Actions, bukan di laptop user.
3. **Local-first** — project & file tetap di HP, data provider tersimpan lokal.

## Kenapa Rust (bukan Node)?

| | Node ter-embed (jalur lama) | Rust (jalur sekarang) |
|---|---|---|
| Ukuran APK | ~80-120 MB | ~10 MB |
| RAM jalan | 150-300 MB | 30-80 MB |
| Butuh runtime besar | Ya (Next.js) | Tidak |

## Target user

- Developer yang mau ngoding/ngechat AI dari HP
- User biasa yang mau assistant AI gratis tanpa daftar akun
- Siapapun yang HP-nya jadi "server mini" tanpa ribet

## Status

**v0.1 — MVP**: chat UI + mini-router fallback + build otomatis via GitHub Actions.
Lihat [05-roadmap.md](05-roadmap.md) untuk rencana berikutnya.
