# 04 — Usage

## Pertama kali dibuka

1. Buka **Krativex** → layar sambutan
2. Ketuk ikon **⚙** (kanan atas)
3. Isi provider pertama, misal:

| Field | Contoh |
|---|---|
| Nama | `9Router Laptop` |
| Base URL | `http://192.168.1.10:20128/v1` (IP laptop kamu) |
| API Key | (isi bila 9Router kamu minta) |
| Models | `freetier, capek` |

4. **Simpan** → mulai chat!

## Multi-provider (fallback)

Tuk **+ Tambah provider** di layar ⚙ untuk menambah provider kedua, ketiga, dst.
Urutannya = urutan percobaan. Kalau provider atas limit/timeout, Krativex otomatis
mencoba provider di bawahnya — dan di bawah pesan jawaban, kamu lihat:

```
via 9Router Laptop · freetier (fallback dari 2 gagal)
```

Artinya: 2 percobaan gagal, berhasil di provider/model itu.

## Tips

- **Models dipisah koma** — urutan di dalam satu provider juga jadi fallback
- Chat menyimpan riwayat maksimal 20 pesan terakhir per request (hemat token)
- Kalau semua provider gagal, pesan error merinci provider/model yang dicoba — bagus buat debugging
- Ganti tema? Belum tersedia (v0.2) — saat ini dark theme saja

## Keterbatasan v0.1

- Non-streaming (jawaban muncul sekaligus) → streaming di v0.4
- Belum ada agent mode (baca/edit file) → v0.2
- API key di localStorage belum terenkripsi
