//! Plugin MapAndreas Rust Fase 8 — clean-room dari `mapandreas.inc`
//! (MapAndreas 1.2, awalnya Kalcor, diperbarui Mauzen; repo
//! philip1337/samp-plugin-mapandreas) + dokumentasi publik format
//! `.hmap`. Source C++ asli tidak dibaca/disalin.
//!
//! Native persis `.inc` (6):
//! `MapAndreas_Init(mode, name[]="", len=sizeof(name))`,
//! `MapAndreas_FindZ_For2DCoord(Float:X, Float:Y, &Float:Z)`,
//! `MapAndreas_FindAverageZ(Float:X, Float:Y, &Float:Z)`,
//! `MapAndreas_Unload()`,
//! `MapAndreas_SetZ_For2DCoord(Float:X, Float:Y, Float:Z)`,
//! `MapAndreas_SaveCurrentHMap(name[])`.
//!
//! Format data `.hmap` terdokumentasi publik: grid persegi
//! `u16` little-endian tanpa header, nilai = tinggi × 100
//! (resolusi 0,01, rentang 0..655,35; tinggi negatif tidak
//! terwakili). Mode FULL/NOBUFFER = 6000×6000 sel (72.000.000
//! byte, 1 unit/sel), MINIMAL = 2000×2000 (8.000.000 byte,
//! 3 unit/sel), mencakup X/Y −3000..3000. Orientasi baris:
//! baris 0 = tepi utara (Y=+3000), kolom 0 = tepi barat
//! (X=−3000) — terverifikasi dari data `SAfull.hmap` repo asli
//! (sel maksimum 525,63 jatuh di (−2432,−1620), puncak Mount
//! Chiliad). File data TIDAK dibundel di repo ini (data turunan
//! GTA, lisensi tidak jelas): server menyediakan sendiri
//! `scriptfiles/SAfull.hmap` / `scriptfiles/SAmin.hmap`
//! (default bila `name` kosong) atau path relatif lain.
//! Path absolut / mengandung `..` ditolak.
//!
//! Semantik return: `MapAndreas_Init` mengembalikan kode error
//! `.inc` (`MAP_ANDREAS_ERROR_SUCCESS`=0, FAILURE=1, MEMORY=2,
//! DATA_FILES=3, INVALID_AREA=4) — tabel README repo asli yang
//! menulis "0 failed/1 success" bertentangan dengan define
//! error di `.inc`, define yang diikuti. Native lain 1 sukses /
//! 0 gagal (README + `.inc` konsisten di situ).
//! Mode: NONE=0 (unload, sukses), MINIMAL=1, MEDIUM=2 (di `.inc`
//! "currently unused" → FAILURE), FULL=3, NOBUFFER=4 (file tidak
//! dimuat ke RAM; sel dibaca on-demand dari disk + overlay
//! `SetZ` di memori).
//!
//! ASUMSI (belum terverifikasi terhadap plugin asli):
//! `FindZ_For2DCoord` = nilai sel grid terdekat (floor);
//! `FindAverageZ` = interpolasi bilinear empat titik grid
//! terdekat. Koordinat di luar −3000..3000 → 0. `SetZ` di-clamp
//! ke 0..655,35. `SaveCurrentHMap` menulis ulang format `.hmap`
//! yang sama (mode NOBUFFER: materialisasi file + overlay).

use samp_plugin_sdk::{Host, NativeCall, Plugin};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const MODE_NONE: i32 = 0;
pub const MODE_MINIMAL: i32 = 1;
pub const MODE_MEDIUM: i32 = 2;
pub const MODE_FULL: i32 = 3;
pub const MODE_NOBUFFER: i32 = 4;

pub const ERR_SUCCESS: i32 = 0;
pub const ERR_FAILURE: i32 = 1;
#[allow(dead_code)]
pub const ERR_MEMORY: i32 = 2;
pub const ERR_DATA_FILES: i32 = 3;
pub const ERR_INVALID_AREA: i32 = 4;

/// Setengah lebar peta SA (unit).
pub const MAP_HALF: f32 = 3000.0;

fn dim_for_mode(mode: i32) -> Option<usize> {
    match mode {
        MODE_MINIMAL => Some(2000),
        MODE_FULL | MODE_NOBUFFER => Some(6000),
        _ => None,
    }
}

fn default_path(mode: i32) -> &'static str {
    if mode == MODE_MINIMAL {
        "scriptfiles/SAmin.hmap"
    } else {
        "scriptfiles/SAfull.hmap"
    }
}

/// Path relatif aman: tanpa komponen `..`, root, atau prefix.
fn safe_relative(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let p = Path::new(name);
    if p.is_absolute() {
        return None;
    }
    for c in p.components() {
        match c {
            Component::Normal(_) | Component::CurDir => {}
            _ => return None,
        }
    }
    Some(p.to_path_buf())
}

enum Backing {
    Ram(Vec<u16>),
    /// Mode NOBUFFER: baca sel dari file + overlay SetZ.
    File {
        file: File,
        overlay: HashMap<usize, u16>,
    },
}

/// Heightmap termuat.
pub struct HeightMap {
    dim: usize,
    backing: Backing,
}

impl HeightMap {
    /// Muat dari byte `.hmap` mentah (u16 LE, dim×dim).
    pub fn from_bytes(dim: usize, bytes: &[u8]) -> Option<HeightMap> {
        if bytes.len() != dim * dim * 2 {
            return None;
        }
        let cells = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Some(HeightMap {
            dim,
            backing: Backing::Ram(cells),
        })
    }

    /// Grid sintetis (test / fixture).
    pub fn from_cells(dim: usize, cells: Vec<u16>) -> Option<HeightMap> {
        if cells.len() != dim * dim {
            return None;
        }
        Some(HeightMap {
            dim,
            backing: Backing::Ram(cells),
        })
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Ukuran sel dalam unit dunia (6000/dim).
    fn cell_size(&self) -> f32 {
        (MAP_HALF * 2.0) / self.dim as f32
    }

    /// Indeks sel untuk koordinat dunia; `None` di luar peta.
    /// Baris 0 = utara: gy = floor((3000 − Y)/sel).
    fn index(&self, x: f32, y: f32) -> Option<usize> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        if x < -MAP_HALF || x >= MAP_HALF || y <= -MAP_HALF || y > MAP_HALF {
            return None;
        }
        let cs = self.cell_size();
        let gx = ((x + MAP_HALF) / cs).floor() as usize;
        let gy = ((MAP_HALF - y) / cs).floor() as usize;
        if gx >= self.dim || gy >= self.dim {
            return None;
        }
        Some(gy * self.dim + gx)
    }

    fn cell_raw(&mut self, idx: usize) -> Option<u16> {
        match &mut self.backing {
            Backing::Ram(cells) => cells.get(idx).copied(),
            Backing::File { file, overlay } => {
                if let Some(v) = overlay.get(&idx) {
                    return Some(*v);
                }
                let mut buf = [0u8; 2];
                file.seek(SeekFrom::Start((idx * 2) as u64)).ok()?;
                file.read_exact(&mut buf).ok()?;
                Some(u16::from_le_bytes(buf))
            }
        }
    }

    /// Tinggi sel terdekat di (x, y).
    pub fn find_z(&mut self, x: f32, y: f32) -> Option<f32> {
        let idx = self.index(x, y)?;
        Some(self.cell_raw(idx)? as f32 / 100.0)
    }

    /// Interpolasi bilinear empat titik grid terdekat.
    /// Titik grid (gx, gy) dianggap di koordinat
    /// (−3000 + gx·sel, 3000 − gy·sel).
    pub fn find_average_z(&mut self, x: f32, y: f32) -> Option<f32> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        if x < -MAP_HALF || x > MAP_HALF || y < -MAP_HALF || y > MAP_HALF {
            return None;
        }
        let cs = self.cell_size();
        let fx = ((x + MAP_HALF) / cs).clamp(0.0, (self.dim - 1) as f32);
        let fy = ((MAP_HALF - y) / cs).clamp(0.0, (self.dim - 1) as f32);
        let gx = fx.floor() as usize;
        let gy = fy.floor() as usize;
        let gx1 = (gx + 1).min(self.dim - 1);
        let gy1 = (gy + 1).min(self.dim - 1);
        let tx = fx - gx as f32;
        let ty = fy - gy as f32;
        let d = self.dim;
        let v00 = self.cell_raw(gy * d + gx)? as f32;
        let v10 = self.cell_raw(gy * d + gx1)? as f32;
        let v01 = self.cell_raw(gy1 * d + gx)? as f32;
        let v11 = self.cell_raw(gy1 * d + gx1)? as f32;
        let top = v00 + (v10 - v00) * tx;
        let bot = v01 + (v11 - v01) * tx;
        Some((top + (bot - top) * ty) / 100.0)
    }

    pub fn set_z(&mut self, x: f32, y: f32, z: f32) -> bool {
        if !z.is_finite() {
            return false;
        }
        let Some(idx) = self.index(x, y) else {
            return false;
        };
        let raw = (z.clamp(0.0, 655.35) * 100.0).round() as u16;
        match &mut self.backing {
            Backing::Ram(cells) => {
                cells[idx] = raw;
                true
            }
            Backing::File { overlay, .. } => {
                overlay.insert(idx, raw);
                true
            }
        }
    }

    /// Serialisasi ulang ke byte `.hmap`.
    pub fn to_bytes(&mut self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(self.dim * self.dim * 2);
        match &mut self.backing {
            Backing::Ram(cells) => {
                for c in cells.iter() {
                    out.extend_from_slice(&c.to_le_bytes());
                }
            }
            Backing::File { file, overlay } => {
                file.seek(SeekFrom::Start(0)).ok()?;
                file.read_to_end(&mut out).ok()?;
                if out.len() != self.dim * self.dim * 2 {
                    return None;
                }
                for (idx, v) in overlay.iter() {
                    out[idx * 2..idx * 2 + 2].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
        Some(out)
    }
}

#[derive(Default)]
struct State {
    map: Option<HeightMap>,
}

impl State {
    fn init(&mut self, mode: i32, name: &str) -> i32 {
        if mode == MODE_NONE {
            self.map = None;
            return ERR_SUCCESS;
        }
        let Some(dim) = dim_for_mode(mode) else {
            // MEDIUM "currently unused" + mode tak dikenal.
            return ERR_FAILURE;
        };
        let path_str = if name.is_empty() {
            default_path(mode)
        } else {
            name
        };
        let Some(path) = safe_relative(path_str) else {
            return ERR_DATA_FILES;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            return ERR_DATA_FILES;
        };
        if meta.len() != (dim * dim * 2) as u64 {
            return ERR_DATA_FILES;
        }
        if mode == MODE_NOBUFFER {
            match File::open(&path) {
                Ok(file) => {
                    self.map = Some(HeightMap {
                        dim,
                        backing: Backing::File {
                            file,
                            overlay: HashMap::new(),
                        },
                    });
                    ERR_SUCCESS
                }
                Err(_) => ERR_DATA_FILES,
            }
        } else {
            match std::fs::read(&path) {
                Ok(bytes) => match HeightMap::from_bytes(dim, &bytes) {
                    Some(map) => {
                        self.map = Some(map);
                        ERR_SUCCESS
                    }
                    None => ERR_DATA_FILES,
                },
                Err(_) => ERR_DATA_FILES,
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Native {
    Init,
    FindZ,
    FindAverageZ,
    Unload,
    SetZ,
    SaveHMap,
}

fn handle(state: &Arc<Mutex<State>>, kind: Native, call: &mut NativeCall) -> i32 {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    match kind {
        Native::Init => {
            let mode = call.cell(0);
            let name = call.string(1);
            st.init(mode, &name)
        }
        Native::FindZ | Native::FindAverageZ => {
            let (x, y) = (call.float(0), call.float(1));
            let z = st.map.as_mut().and_then(|m| match kind {
                Native::FindZ => m.find_z(x, y),
                _ => m.find_average_z(x, y),
            });
            match z {
                Some(z) => {
                    call.write_ref(2, z.to_bits() as i32);
                    1
                }
                None => 0,
            }
        }
        Native::Unload => {
            st.map = None;
            1
        }
        Native::SetZ => {
            let (x, y, z) = (call.float(0), call.float(1), call.float(2));
            match st.map.as_mut() {
                Some(m) => {
                    if m.set_z(x, y, z) {
                        1
                    } else {
                        0
                    }
                }
                None => 0,
            }
        }
        Native::SaveHMap => {
            let name = call.string(0);
            let Some(path) = safe_relative(&name) else {
                return 0;
            };
            let Some(map) = st.map.as_mut() else {
                return 0;
            };
            let Some(bytes) = map.to_bytes() else {
                return 0;
            };
            match File::create(&path).and_then(|mut f| f.write_all(&bytes)) {
                Ok(()) => 1,
                Err(_) => 0,
            }
        }
    }
}

/// Plugin MapAndreas (API 1.2).
#[derive(Default)]
pub struct MapAndreasPlugin {
    state: Arc<Mutex<State>>,
}

impl Plugin for MapAndreasPlugin {
    fn name(&self) -> &'static str {
        "plugin-mapandreas"
    }
    fn version(&self) -> &'static str {
        "0.1.0"
    }
    fn on_load(&mut self, host: &Host) -> Result<(), String> {
        let natives: &[(&str, &str, Native)] = &[
            ("MapAndreas_Init", "isi", Native::Init),
            ("MapAndreas_FindZ_For2DCoord", "ffr", Native::FindZ),
            ("MapAndreas_FindAverageZ", "ffr", Native::FindAverageZ),
            ("MapAndreas_Unload", "", Native::Unload),
            ("MapAndreas_SetZ_For2DCoord", "fff", Native::SetZ),
            ("MapAndreas_SaveCurrentHMap", "s", Native::SaveHMap),
        ];
        for &(name, sig, kind) in natives {
            let state = Arc::clone(&self.state);
            host.register_native(name, sig, move |call| handle(&state, kind, call))
                .map_err(|e| format!("{name} gagal daftar: {e}"))?;
        }
        host.log_info("plugin-mapandreas siap (6 native, data .hmap dari scriptfiles)");
        Ok(())
    }
}

#[cfg(feature = "export")]
samp_plugin_sdk::export_plugin!(MapAndreasPlugin);

#[cfg(test)]
mod tests {
    use super::*;

    /// Grid sintetis 4×4: sel = gy*4+gx (meter ×100 → raw = idx*100).
    fn synth() -> HeightMap {
        let cells = (0..16u16).map(|i| i * 100).collect();
        HeightMap::from_cells(4, cells).unwrap()
    }

    #[test]
    fn orientasi_baris_utara() {
        let mut m = synth();
        // Sel 1500 unit. Barat-laut (-3000,3000) = sel (0,0) = 0.
        assert_eq!(m.find_z(-2999.0, 2999.0), Some(0.0));
        // Timur-laut = sel (3,0) = 3.
        assert_eq!(m.find_z(2999.0, 2999.0), Some(3.0));
        // Barat-daya = sel (0,3) = 12.
        assert_eq!(m.find_z(-2999.0, -2999.0), Some(12.0));
        // Timur-daya = sel (3,3) = 15.
        assert_eq!(m.find_z(2999.0, -2999.0), Some(15.0));
    }

    #[test]
    fn luar_peta_dan_nan() {
        let mut m = synth();
        assert_eq!(m.find_z(3000.0, 0.0), None);
        assert_eq!(m.find_z(0.0, -3000.0), None);
        assert_eq!(m.find_z(-3000.1, 0.0), None);
        assert_eq!(m.find_z(f32::NAN, 0.0), None);
        assert_eq!(m.find_average_z(4000.0, 0.0), None);
    }

    #[test]
    fn average_bilinear() {
        let mut m = synth();
        // Titik grid (1,1): x=-3000+1500, y=3000-1500 → nilai 5.
        assert_eq!(m.find_average_z(-1500.0, 1500.0), Some(5.0));
        // Tengah empat titik 0,1,4,5 → 2.5.
        assert_eq!(m.find_average_z(-2250.0, 2250.0), Some(2.5));
    }

    #[test]
    fn set_z_clamp_dan_baca() {
        let mut m = synth();
        assert!(m.set_z(0.0, 0.0, 123.456));
        let z = m.find_z(0.0, 0.0).unwrap();
        assert!((z - 123.46).abs() < 0.001, "{z}");
        assert!(m.set_z(0.0, 0.0, 9999.0));
        assert_eq!(m.find_z(0.0, 0.0), Some(655.35));
        assert!(m.set_z(0.0, 0.0, -5.0));
        assert_eq!(m.find_z(0.0, 0.0), Some(0.0));
        assert!(!m.set_z(9999.0, 0.0, 1.0));
    }

    #[test]
    fn bytes_roundtrip_dan_ukuran_salah() {
        let mut m = synth();
        let bytes = m.to_bytes().unwrap();
        assert_eq!(bytes.len(), 32);
        let mut m2 = HeightMap::from_bytes(4, &bytes).unwrap();
        assert_eq!(m2.find_z(2999.0, -2999.0), Some(15.0));
        assert!(HeightMap::from_bytes(4, &bytes[..30]).is_none());
        assert!(HeightMap::from_cells(4, vec![0; 15]).is_none());
    }

    #[test]
    fn init_mode_dan_file() {
        let mut st = State::default();
        assert_eq!(st.init(MODE_NONE, ""), ERR_SUCCESS);
        assert_eq!(st.init(MODE_MEDIUM, ""), ERR_FAILURE);
        assert_eq!(st.init(99, ""), ERR_FAILURE);
        // File tidak ada / path berbahaya.
        assert_eq!(
            st.init(MODE_FULL, "scriptfiles/tidak-ada.hmap"),
            ERR_DATA_FILES
        );
        assert_eq!(st.init(MODE_FULL, "../SAfull.hmap"), ERR_DATA_FILES);
        assert_eq!(st.init(MODE_FULL, "/etc/passwd"), ERR_DATA_FILES);
        // File sintetis ukuran MINIMAL palsu tidak bisa: dim tetap
        // 2000, jadi uji lewat file sementara ukuran persis.
        let dir = std::env::temp_dir().join("mapandreas-test");
        std::fs::create_dir_all(&dir).unwrap();
        let rel = "mapandreas-test-tmp.hmap";
        let cells = vec![0u8; 2000 * 2000 * 2];
        std::fs::write(rel, &cells).unwrap();
        assert_eq!(st.init(MODE_MINIMAL, rel), ERR_SUCCESS);
        assert!(st.map.is_some());
        // Ukuran salah untuk FULL.
        assert_eq!(st.init(MODE_FULL, rel), ERR_DATA_FILES);
        std::fs::remove_file(rel).unwrap();
        let _ = dir;
    }

    #[test]
    fn nobuffer_overlay() {
        // File kecil tidak bisa lewat init (dim tetap 6000); uji
        // backing File langsung dengan grid 4×4.
        let rel = "mapandreas-nobuffer-tmp.hmap";
        let mut m = synth();
        std::fs::write(rel, m.to_bytes().unwrap()).unwrap();
        let mut hm = HeightMap {
            dim: 4,
            backing: Backing::File {
                file: File::open(rel).unwrap(),
                overlay: HashMap::new(),
            },
        };
        assert_eq!(hm.find_z(2999.0, -2999.0), Some(15.0));
        assert!(hm.set_z(2999.0, -2999.0, 42.0));
        assert_eq!(hm.find_z(2999.0, -2999.0), Some(42.0));
        let bytes = hm.to_bytes().unwrap();
        let mut m2 = HeightMap::from_bytes(4, &bytes).unwrap();
        assert_eq!(m2.find_z(2999.0, -2999.0), Some(42.0));
        drop(hm);
        std::fs::remove_file(rel).unwrap();
    }
}
