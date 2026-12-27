# QA Ledger — plugin-mapandreas Rust (Fase 8 P7)

Clean-room dari `pawn/mapandreas.inc` (MapAndreas 1.2, Kalcor/
Mauzen, repo philip1337/samp-plugin-mapandreas) + dokumentasi
publik format `.hmap`. Source C++ asli tidak dibaca/disalin.
Fork EvilNathan: BELUM (GitHub secondary rate-limit
"submitted too quickly" saat batch ini; clone original ada di
luar repo server).

## Native (6/6 `.inc`)

| Native | Signature | Return |
|---|---|---|
| `MapAndreas_Init` | `isi` | kode error `.inc` (0 sukses, 1 failure, 3 data files) |
| `MapAndreas_FindZ_For2DCoord` | `ffr` | 1/0, Z via ref |
| `MapAndreas_FindAverageZ` | `ffr` | 1/0, Z via ref |
| `MapAndreas_Unload` | — | 1 |
| `MapAndreas_SetZ_For2DCoord` | `fff` | 1/0 |
| `MapAndreas_SaveCurrentHMap` | `s` | 1/0 |

Mode NONE/MINIMAL/FULL/NOBUFFER jalan; MEDIUM (`.inc`:
"currently unused") → `MAP_ANDREAS_ERROR_FAILURE`.

## Data

Format `.hmap` terdokumentasi publik: grid u16 LE tanpa
header, nilai = tinggi×100; FULL/NOBUFFER 6000×6000
(72.000.000 B, 1 unit/sel), MINIMAL 2000×2000 (8.000.000 B,
3 unit/sel), cakupan ±3000. Orientasi baris 0 = utara
terverifikasi dari data `SAfull.hmap` repo asli (maksimum
525,63 di (−2432,−1620) = puncak Mount Chiliad). File data
TIDAK dibundel (turunan GTA, lisensi tak jelas) — server
menyediakan `scriptfiles/SAfull.hmap`/`SAmin.hmap` sendiri;
path absolut/`..` ditolak. NOBUFFER membaca sel on-demand
dari disk + overlay SetZ (tidak memuat 72 MB ke RAM).

## Test (7 hijau)

`cargo test -p plugin-mapandreas`: orientasi baris utara,
luar peta/NaN, bilinear average, SetZ clamp 0..655,35,
roundtrip bytes, init mode/file/path berbahaya, NOBUFFER
overlay + save.

## Batas / BELUM

- Data heightmap asli belum diuji end-to-end di server live
  (file tidak dibundel); format+orientasi terverifikasi dari
  file repo asli secara offline.
- `FindZ` = sel terdekat, `FindAverageZ` = bilinear: asumsi,
  belum A/B terhadap plugin asli.
- Return `Init` mengikuti define error `.inc`, bertentangan
  dengan tabel README repo asli ("0 failed/1 success").
- Fork + sync `rust/` subtree menunggu rate-limit GitHub.
