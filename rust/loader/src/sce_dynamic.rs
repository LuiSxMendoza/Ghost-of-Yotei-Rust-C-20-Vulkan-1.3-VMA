//! Tabla dinamica SCE (`PT_DYNAMIC`) y simbolos con NIDs.
//!
//! En PS5 las llamadas al sistema no enlazan por nombre largo en texto,
//! sino por NID: una etiqueta corta en la tabla de strings con formato
//! `<11 chars base64>#<X>#<Y>` (ej. `bzQExy189ZI#2#x`). Los 11 caracteres
//! son el hash de la funcion en base64; el sufijo `#X#Y` codifica
//! libreria/origen (en eboot: `2#x` = libc, `1#J` = libkernel, etc.).
//! En los PRX locales el primer caracter del sufijo es el indice base64
//! dentro de la tabla de export libs del propio modulo (ej. `G` = el
//! modulo `libSceAgc`; `D` = el modulo `libc`).
//!
//! Tags dinamicos relevantes (mezcla estandar ELF + extensiones SCE):
//! - Estandar: DT_PLTRELSZ(2)=tamano PLT, DT_HASH(4), DT_STRTAB(5),
//!   DT_SYMTAB(6), DT_RELA(7), DT_RELASZ(8), DT_RELAENT(9), DT_STRSZ(10),
//!   DT_SYMENT(11), DT_INIT(12), DT_FINI(13), DT_PLTREL(20), DT_JMPREL(23),
//!   DT_INIT_ARRAY(25), DT_FINI_ARRAY(26), DT_NEEDED(1), DT_NULL(0).
//! - SCE: `0x61000017` (desconocida en eboot real, presente en PRX),
//!   `0x61000019` (DT_SCE_MODULE_INFO, 1 por mod., apunta a proc-param),
//!   `0x6100003D`/`0x6100003F` (tamanos de datos SCE), `0x61000041`
//!   (fingerprint: offset a string de ruta de build), `0x61000043`
//!   (nombre del modulo propio), `0x61000045` (DT_SCE_IMPORT_LIB),
//!   `0x61000047` (presente en PRX), `0x61000049` (DT_SCE_EXPORT_LIB),
//!   `0x6FFFFFF9` (tamano/total SCE).
//! Cualquier otra etiqueta se preserva con su codigo hex (sin perder info).

use std::collections::BTreeMap;

/// Tamano de una entrada `Elf64_Dyn` (tag u64 + valor u64).
pub const DYN_ENTRY_SIZE: usize = 16;
/// Tamano de un simbolo `Elf64_Sym`.
pub const SYM_ENTRY_SIZE: usize = 24;
/// Tamano de una relocalizacion `Elf64_Rela`.
pub const RELA_ENTRY_SIZE: usize = 24;

/// Etiquetas dinamicas SCE observadas (0x610000xx).
pub const DT_SCE_61000017: u64 = 0x6100_0017;
/// DT_SCE_MODULE_INFO: 1 entrada por modulo; en eboot apunta a PT_SCE_PROC_PARAM.
pub const DT_SCE_MODULE_INFO: u64 = 0x6100_0019;
/// Campo de tamano SCE (presente en eboot y PRX).
pub const DT_SCE_6100003D: u64 = 0x6100_003D;
/// Campo de tamano SCE (presente en eboot y PRX).
pub const DT_SCE_6100003F: u64 = 0x6100_003F;
/// Fingerprint: offset en STRTAB a la ruta de build (ej. `d:/projects/...`).
pub const DT_SCE_FINGERPRINT: u64 = 0x6100_0041;
/// Nombre del modulo propio: offset en STRTAB (ej. `ne_ps5_ship`, `libc`).
pub const DT_SCE_MODULE_NAME: u64 = 0x6100_0043;
/// DT_SCE_IMPORT_LIB: librerias que este modulo importa (una por entrada).
pub const DT_SCE_IMPORT_LIB: u64 = 0x6100_0045;
/// Etiqueta SCE presente en los PRX locales (desconocida en eboot).
pub const DT_SCE_61000047: u64 = 0x6100_0047;
/// DT_SCE_EXPORT_LIB: librerias que este modulo exporta (una por entrada).
pub const DT_SCE_EXPORT_LIB: u64 = 0x6100_0049;
/// Tamano/total SCE (0x6FFFFFF9 en el rango dinamico SCE).
pub const DT_SCE_6FFFFFF9: u64 = 0x6FFF_FFF9;

/// Error tipado del parser dinamico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DynamicError {
    /// `PT_DYNAMIC` demasiado corto para una sola entrada.
    TruncatedDynamic,
    /// STRTAB/SYMTAB ausentes o fuera de rango.
    MissingTables,
    /// Hash table sin nchain (no se puede contar simbolos).
    MissingHash,
}

impl std::fmt::Display for DynamicError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DynamicError::TruncatedDynamic => write!(f, "PT_DYNAMIC truncado"),
            DynamicError::MissingTables => write!(f, "faltan STRTAB/SYMTAB"),
            DynamicError::MissingHash => write!(f, "falta DT_HASH con nchain"),
        }
    }
}
impl std::error::Error for DynamicError {}

/// Una entrada cruda de `PT_DYNAMIC` (tag + valor), preservada tal cual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynEntry {
    /// Etiqueta (estandar ELF o `0x6100xxxx` SCE).
    pub tag: u64,
    /// Valor asociado (direccion virtual, tamano u offset de string).
    pub value: u64,
}

/// Un modulo requerido (`DT_NEEDED`): nombre del archivo `.prx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeededModule {
    /// Nombre tal cual en STRTAB (ej. `libSceAgc.prx`).
    pub name: String,
    /// Valor crudo del tag (offset en STRTAB).
    pub str_offset: u64,
}

/// Una libreria importada o exportada (`DT_SCE_IMPORT_LIB`/`EXPORT_LIB`).
/// El valor empaqueta: offset de string en los 32 bits bajos y, en los 32
/// altos, `id << 16 | atributos` (ej. import `0x00020101` = id 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceLibEntry {
    /// Nombre de la libreria sin extension (ej. `libSceAgc`).
    pub name: String,
    /// ID de la libreria (bits altos >> 16 del campo alto).
    pub id: u32,
    /// Atributos crudos del campo alto (bits bajos).
    pub high_word: u32,
    /// Offset de string en STRTAB.
    pub str_offset: u64,
}

impl SceLibEntry {
    fn from_value(value: u64, name: String) -> Self {
        // Formato real: 32 bits bajos = offset en STRTAB; 32 bits altos =
        // `id` en bits 16..31 y atributos en bits 0..15 (ej. import Agc
        // 0x00020101 -> id 2, attr 0x0101; export Agc 0x00010001 -> id 1).
        let high_word = (value >> 32) as u32;
        SceLibEntry { name, id: high_word >> 16, high_word, str_offset: value & 0xFFFF_FFFF }
    }
}

/// Un simbolo de la tabla dinamica: nombre/NID y si es import o export.
/// En eboot TODOS los simbolos son indefinidos (`shndx == 0`): son imports.
/// En los PRX hay definidos (exports del propio modulo, `shndx != 0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynSymbol {
    /// Nombre crudo en STRTAB: NID `<11 chars>#<X>#<Y>` o texto plano.
    pub name: String,
    /// `st_name`: offset del nombre en STRTAB.
    pub name_offset: u32,
    /// `st_info`: binding/tipo empaquetados (ej. 0x12 = GLOBAL FUNC).
    pub info: u8,
    /// `st_shndx`: 0 = indefinido (import); != 0 = definido (export).
    pub shndx: u16,
    /// `st_value`: direccion virtual (0 en imports).
    pub value: u64,
    /// `st_size`: tamano del simbolo.
    pub size: u64,
}

impl DynSymbol {
    pub fn is_undefined(&self) -> bool {
        self.shndx == 0 && !self.name.is_empty()
    }
    pub fn is_defined(&self) -> bool {
        self.shndx != 0
    }
    /// Primer componente del nombre antes de `#` (el hash base64 de 11 chars).
    pub fn nid_hash(&self) -> &str {
        self.name.split('#').next().unwrap_or(&self.name)
    }
    /// Sufijo tras el primer `#` (codifica libreria/origen; ej. `2#x`).
    pub fn nid_suffix(&self) -> Option<&str> {
        self.name.split_once('#').map(|(_, s)| s)
    }
}

/// Una relocalizacion (RELA o JMPREL): `Elf64_Rela` de 24 bytes.
/// `info` empaqueta simbolo (32 bits altos) y tipo (32 bits bajos):
/// tipo 1 = 64, 6 = GLOB_DAT, 7 = JUMP_SLOT (PLT), 8 = RELATIVE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelaEntry {
    /// Direccion virtual a parchear (offset de la relocalizacion).
    pub offset: u64,
    /// Indice de simbolo referenciado.
    pub sym_index: u32,
    /// Tipo de relocalizacion (7 = salto PLT en JMPREL; 8 = RELATIVE en RELA).
    pub rel_type: u32,
    /// Addend (generalmente 0 en JMPREL).
    pub addend: i64,
}

/// Resultado completo del analisis dinamico SCE de una imagen.
#[derive(Debug, Clone, Default)]
pub struct DynamicInfo {
    /// Entradas crudas de `PT_DYNAMIC` en orden (incluye desconocidas).
    pub entries: Vec<DynEntry>,
    /// Mapa tag -> valores (preserva etiquetas desconocidas con su hex).
    pub by_tag: BTreeMap<u64, Vec<u64>>,
    /// Modulos requeridos (`DT_NEEDED`).
    pub needed_modules: Vec<NeededModule>,
    /// Librerias importadas (`DT_SCE_IMPORT_LIB`).
    pub import_libs: Vec<SceLibEntry>,
    /// Librerias exportadas (`DT_SCE_EXPORT_LIB`).
    pub export_libs: Vec<SceLibEntry>,
    /// Simbolos dinamicos completos (imports + exports).
    pub symbols: Vec<DynSymbol>,
    /// Relocalizaciones de datos (`DT_RELA`).
    pub rela: Vec<RelaEntry>,
    /// Relocalizaciones PLT de saltos a funciones importadas (`DT_JMPREL`).
    pub jmprel: Vec<RelaEntry>,
    /// Nombre del modulo propio (`DT_SCE_MODULE_NAME`), si existe.
    pub module_name: Option<String>,
    /// Fingerprint/ruta de build (`DT_SCE_FINGERPRINT`), si existe.
    pub fingerprint: Option<String>,
    /// Valor crudo de `0x6FFFFFF9`, si existe.
    pub sce_total: Option<u64>,
}

/// Lee u16/u32/u64 LE asumiendo rango ya validado por el llamador.
fn u16le(b: &[u8], o: usize) -> u16 { u16::from_le_bytes([b[o], b[o + 1]]) }
fn u32le(b: &[u8], o: usize) -> u32 { u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) }
fn u64le(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

/// Extrae una cadena C de STRTAB en `offset` (devuelve "" si esta fuera).
fn str_at(strtab: &[u8], offset: u64) -> String {
    let off = offset as usize;
    if off >= strtab.len() {
        return String::new();
    }
    let slice = &strtab[off..];
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

/// Parsea los bytes crudos de `PT_DYNAMIC` (sin resolver todavia STRTAB).
pub fn parse_dyn_entries(raw: &[u8]) -> Result<Vec<DynEntry>, DynamicError> {
    if raw.len() < DYN_ENTRY_SIZE {
        return Err(DynamicError::TruncatedDynamic);
    }
    let mut out = Vec::with_capacity(raw.len() / DYN_ENTRY_SIZE);
    for i in 0..(raw.len() / DYN_ENTRY_SIZE) {
        let o = i * DYN_ENTRY_SIZE;
        out.push(DynEntry { tag: u64le(raw, o), value: u64le(raw, o + 8) });
    }
    Ok(out)
}

/// Lee `nchain` (contador de simbolos) de la hash table SYSV/EMU.
/// Layout: `nbucket: u32, nchain: u32, buckets[], chains[]`.
pub fn symbol_count_from_hash(hash_raw: &[u8]) -> Option<u64> {
    if hash_raw.len() < 8 {
        return None;
    }
    Some(u32le(hash_raw, 4) as u64)
}

/// Parsea simbolos `Elf64_Sym` (24 bytes) desde bytes en memoria.
pub fn parse_symbols(raw: &[u8], count: u64) -> Vec<DynSymbol> {
    let n = (count as usize).min(raw.len() / SYM_ENTRY_SIZE);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let o = i * SYM_ENTRY_SIZE;
        out.push(DynSymbol {
            name_offset: u32le(raw, o),
            info: raw[o + 4],
            shndx: u16le(raw, o + 6),
            value: u64le(raw, o + 8),
            size: u64le(raw, o + 16),
            name: String::new(),
        });
    }
    out
}

/// Parsea relocalizaciones `Elf64_Rela` (24 bytes) desde bytes en memoria.
pub fn parse_relas(raw: &[u8]) -> Vec<RelaEntry> {
    let mut out = Vec::with_capacity(raw.len() / RELA_ENTRY_SIZE);
    for i in 0..(raw.len() / RELA_ENTRY_SIZE) {
        let o = i * RELA_ENTRY_SIZE;
        let info = u64le(raw, o + 8);
        out.push(RelaEntry {
            offset: u64le(raw, o),
            sym_index: (info >> 32) as u32,
            rel_type: info as u32,
            addend: u64le(raw, o + 16) as i64,
        });
    }
    out
}

/// Construye el analisis dinamico completo juntando entradas + STRTAB +
/// SYMTAB + RELA/JMPREL ya resueltos a bytes por el llamador.
/// `strtab`/`symtab_raw`/`rela_raw`/`jmprel_raw` pueden ser vacios.
pub fn build_dynamic_info(
    entries: Vec<DynEntry>,
    strtab: &[u8],
    symtab_raw: &[u8],
    symbol_count: u64,
    rela_raw: &[u8],
    jmprel_raw: &[u8],
) -> DynamicInfo {
    let mut info = DynamicInfo::default();
    info.entries = entries;
    for e in &info.entries {
        info.by_tag.entry(e.tag).or_default().push(e.value);
    }
    let get_str = |off: u64| str_at(strtab, off);
    for e in &info.entries {
        match e.tag {
            1 => { // DT_NEEDED
                info.needed_modules.push(NeededModule { name: get_str(e.value), str_offset: e.value });
            }
            x if x == DT_SCE_IMPORT_LIB => {
                info.import_libs.push(SceLibEntry::from_value(e.value, get_str(e.value & 0xFFFF_FFFF)));
            }
            x if x == DT_SCE_EXPORT_LIB => {
                info.export_libs.push(SceLibEntry::from_value(e.value, get_str(e.value & 0xFFFF_FFFF)));
            }
            x if x == DT_SCE_MODULE_NAME => {
                info.module_name = Some(get_str(e.value & 0xFFFF_FFFF));
            }
            x if x == DT_SCE_FINGERPRINT => {
                info.fingerprint = Some(get_str(e.value));
            }
            x if x == DT_SCE_6FFFFFF9 => {
                info.sce_total = Some(e.value);
            }
            _ => {}
        }
    }
    let mut syms = parse_symbols(symtab_raw, symbol_count);
    for s in &mut syms {
        s.name = get_str(s.name_offset as u64);
    }
    info.symbols = syms;
    info.rela = parse_relas(rela_raw);
    info.jmprel = parse_relas(jmprel_raw);
    info
}

/// Cuenta simbolos indefinidos (imports reales) por libreria exportada.
/// En eboot el sufijo `#X#Y` usa X como indice base64 en la tabla de
/// export libs; en los PRX el X es el indice base64 de la libreria destino.
/// Aqui se agrupa por el primer caracter base64 del sufijo resuelto contra
/// `export_libs`, que reproduce el Top real en ambos casos.
pub fn undefined_by_module(info: &DynamicInfo) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for s in info.symbols.iter().filter(|s| s.is_undefined()) {
        if let Some(name) = module_for_symbol(info, s) {
            *counts.entry(name).or_insert(0) += 1;
        }
    }
    counts
}

/// Resuelve el modulo de un simbolo via su sufijo NID `#<b64>#<b64>`:
/// el primer caracter base64 es el indice en `export_libs`.
pub fn module_for_symbol(info: &DynamicInfo, sym: &DynSymbol) -> Option<String> {
    let suffix = sym.nid_suffix()?;
    let first = suffix.chars().next()?;
    let idx = base64_value(first)?;
    info.export_libs.get(idx).map(|e| e.name.clone())
}

/// Valor de un caracter en el alfabeto base64 estandar (`A=0..Z=25, a=26..`).
pub fn base64_value(c: char) -> Option<usize> {
    match c {
        'A'..='Z' => Some(c as usize - 'A' as usize),
        'a'..='z' => Some(c as usize - 'a' as usize + 26),
        '0'..='9' => Some(c as usize - '0' as usize + 52),
        '+' => Some(62),
        '/' => Some(63),
        _ => None,
    }
}

/// Conteo de simbolos indefinidos (imports) de la imagen.
pub fn undefined_count(info: &DynamicInfo) -> usize {
    info.symbols.iter().filter(|s| s.is_undefined()).count()
}

/// Conteo de simbolos definidos (exports) de la imagen.
pub fn defined_count(info: &DynamicInfo) -> usize {
    info.symbols.iter().filter(|s| s.is_defined()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_dynamic() -> (Vec<u8>, Vec<u8>) {
        // STRTAB: "\0libSceAgc.prx\0libSceAgc\0libc\0"
        let mut strtab = vec![0u8];
        strtab.extend_from_slice(b"libSceAgc.prx\0");
        let agc_off = (strtab.len() - 1) as u64; // offset de libSceAgc.prx sin .prx? simplificado abajo
        let _ = agc_off;
        // Construimos offsets exactos:
        let mut st = vec![0u8];
        st.extend_from_slice(b"libSceAgc.prx\0"); // 1
        st.extend_from_slice(b"libSceAgc\0"); // 15
        st.extend_from_slice(b"libc\0"); // 25
        let mut dyn_raw = Vec::new();
        let push = |raw: &mut Vec<u8>, tag: u64, val: u64| {
            raw.extend_from_slice(&tag.to_le_bytes());
            raw.extend_from_slice(&val.to_le_bytes());
        };
        push(&mut dyn_raw, 1, 1); // DT_NEEDED libSceAgc.prx
        push(&mut dyn_raw, DT_SCE_IMPORT_LIB, (2u64 << 48) | 1 | 15); // alto: id=2, attr=1
        push(&mut dyn_raw, DT_SCE_EXPORT_LIB, (0u64 << 48) | 0 | 15); // alto: id=0
        push(&mut dyn_raw, 0x6100_0045, (2u64 << 48) | 1 | 15);
        push(&mut dyn_raw, 0, 0); // DT_NULL
        (dyn_raw, st)
    }

    #[test]
    fn dinamico_sce_decodifica_needed_import_export() {
        let (dyn_raw, strtab) = synthetic_dynamic();
        let entries = parse_dyn_entries(&dyn_raw).expect("dyn ok");
        let info = build_dynamic_info(entries, &strtab, &[], 0, &[], &[]);
        assert_eq!(info.needed_modules.len(), 1);
        assert_eq!(info.needed_modules[0].name, "libSceAgc.prx");
        assert_eq!(info.import_libs[0].name, "libSceAgc");
        assert_eq!(info.import_libs[0].id, 2);
        assert_eq!(info.export_libs[0].name, "libSceAgc");
        // Etiqueta desconocida SCE preservada con su codigo hex en by_tag.
        assert!(info.by_tag.contains_key(&DT_SCE_IMPORT_LIB));
    }

    #[test]
    fn simbolos_y_relas_sinteticos_se_clasifican() {
        // STRTAB con un NID de import y un nombre de export.
        let mut st = vec![0u8];
        st.extend_from_slice(b"bzQExy189ZI#2#x\0"); // import en libc (idx 54? ver abajo)
        st.extend_from_slice(b"libc\0");
        // SYMTAB: 2 simbolos (24 bytes c/u).
        let mut sym = vec![0u8; 48];
        sym[0..4].copy_from_slice(&1u32.to_le_bytes()); // nombre 1
        sym[4] = 0x12; // info GLOBAL FUNC
        sym[6..8].copy_from_slice(&0u16.to_le_bytes()); // shndx 0 = import
        let lib_off = (1 + 15) as u32; // "bzQExy189ZI#2#x\0" ocupa 16? ajustado en runtime
        let _ = lib_off;
        // Segundo simbolo definido (export) sin nombre util.
        sym[24 + 4] = 0x12;
        sym[24 + 6..24 + 8].copy_from_slice(&3u16.to_le_bytes());
        sym[24 + 8..24 + 16].copy_from_slice(&0x1000u64.to_le_bytes());
        let mut syms = parse_symbols(&sym, 2);
        for s in &mut syms {
            s.name = str_at(&st, s.name_offset as u64);
        }
        assert!(syms[0].is_undefined());
        assert_eq!(syms[0].nid_hash(), "bzQExy189ZI");
        assert_eq!(syms[0].nid_suffix(), Some("2#x"));
        assert!(syms[1].is_defined());
        // RELA de prueba: offset 0x100, sym 1, tipo 7 (JUMP_SLOT), addend 0.
        let mut rela = vec![0u8; 24];
        rela[0..8].copy_from_slice(&0x100u64.to_le_bytes());
        rela[8..16].copy_from_slice(&((1u64 << 32) | 7).to_le_bytes());
        let r = parse_relas(&rela);
        assert_eq!(r[0].sym_index, 1);
        assert_eq!(r[0].rel_type, 7);
        // Hash sin datos -> None sin panic.
        assert_eq!(symbol_count_from_hash(&[0u8; 4]), None);
    }
}
