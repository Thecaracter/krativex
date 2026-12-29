# 06 — Decision Log (ADR)

Keputusan teknis penting & alasannya. Format ringkas: **Keputusan → Kenapa → Alternatif yang ditolak.**

---

## ADR-001: Rust + Tauri 2, bukan Node ter-embed

**Keputusan:** Core router & agent ditulis Rust, dikemas Tauri 2.

**Kenapa:** APK ~10 MB vs ~80-120 MB (embed Node/Next.js); RAM 30-80 MB vs 150-300 MB; HP low-end tetap lancar.

**Ditolak:** nodejs-mobile + 9router utuh — berat, bawa Next.js server ke HP itu overkill; Termux fork — build ribet, UX terminal kurang ramah user awam.

---

## ADR-002: UI HTML murni, tanpa framework

**Keputusan:** UI = satu file `ui/index.html` (CSS+JS inline), tanpa React/Vue/bundler.

**Kenapa:** Nol build step frontend, APK kecil, cepat iterasi. UI chat v0.1 butuhnya simpel.

**Ditolak:** React/Svelte — overhead bundler & dependency untuk fitur yang belum butuh.

---

## ADR-003: Provider config tinggal di frontend, dikirim per-request

**Keputusan:** Daftar provider (base URL, key, models) disimpan localStorage dan dikirim ke command Rust setiap call.

**Kenapa:** Nggak perlu storage aman di sisi Rust di v0.1; fallback list dinamis bisa diubah user kapan saja tanpa restart core.

**Trade-off:** API key lewat IPC per request — diterima untuk MVP; enkripsi/penyimpanan aman menyusul.

---

## ADR-004: reqwest + rustls (tanpa openssl)

**Keputusan:** `reqwest` dengan `default-features = false, features = ["json", "rustls-tls"]`.

**Kenapa:** Cross-compile Android untuk openssl itu mimpi (NDK + toolchain). rustls murni Rust — build mulus di semua target.

---

## ADR-005: Build di GitHub Actions, debug signing dulu

**Keputusan:** Semua build lewat Actions; APK pakai debug keystore untuk sideload.

**Kenapa:** Laptop user nol toolchain; debug signing cukup untuk pemakaian sendiri. Release keystore menyusul (v0.3).

---

## ADR-006: Nama Krativex

**Keputusan:** App bernama Krativex, package `com.krativex.app`.

**Kenapa:** Terverifikasi unik (0 hasil pencarian internet untuk string itu); bunyi techy; mudah diucap. Kandidat lain (Kancil, Triganti, dkk) digugurkan karena tabrakan nama atau kurang bermakna.

---

## ADR-007: Repo public

**Keputusan:** Repo GitHub public.

**Kenapa:** Actions gratis unlimited untuk public repo (private dibatasi 2000 menit/bulan). Kode app umum, tidak ada rahasia — API key user tidak pernah masuk repo.
