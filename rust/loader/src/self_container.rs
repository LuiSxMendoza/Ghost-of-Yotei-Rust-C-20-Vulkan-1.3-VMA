//! Contenedor SELF de consola (Sony): envoltorio propietario sobre el ELF64.
//!
//! Un SELF (`eboot.bin`, `.prx`, `.sprx`) no es un ELF plano: es un contenedor
//! con una cabecera de 0x20 bytes, una tabla de entradas de segmento y, despues
//! de esa tabla, el ELF64 embebido. Este modulo SOLO inspecciona y reporta;
//! nunca modifica el archivo ni intenta descifrar contenido.
//!
//! Cabecera SELF observada (little-endian):
//! - `0x00` magic u32: `4F 15 3D 1D` (PS4/PS5 antiguo) o `54 14 F5 EE` (PS5).
//! - `0x0C` header_size u16, `0x0E` meta_size u16.
//! - `0x10` file_size u64.
//! - `0x18` num_entries u16, `0x1A` flags u16.
//!
//! Cada entrada (0x20 bytes, 4 u64) describe un bloque del archivo:
//! `flags`, `offset` en archivo, tamano en archivo ("comprimido") y tamano
//! en memoria. En los binarios reales vienen de a pares por segmento:
//! una entrada de metadatos (sin bit de datos, contenido en cero) y una
//! entrada de datos (con bit `0x800`) cuyo contenido es el bloque real.

/// Magic SELF clasico PS4/PS5: bytes `4F 15 3D 1D` (u32 LE `0x1D3D_154F`).
pub const SELF_MAGIC_PS4: [u8; 4] = [0x4F, 0x15, 0x3D, 0x1D];
/// Magic SELF PS5 usado por los `.sprx` de fakelib: bytes `54 14 F5 EE`.
pub const SELF_MAGIC_PS5: [u8; 4] = [0x54, 0x14, 0xF5, 0xEE];
/// Tamano de la cabecera SELF (parte fija antes de la tabla de entradas).
pub const SELF_HEADER_SIZE: usize = 0x20;
/// Tamano de una entrada de segmento SELF en bytes.
pub const SELF_ENTRY_SIZE: usize = 0x20;
/// Bit observado en las entradas de datos reales (`0x2804`): "bloque de segmento".
pub const SELF_FLAG_DATA_SEGMENT: u64 = 0x0800;
/// Bit presente en todas las entradas observadas (`0x...4`).
pub const SELF_FLAG_PRESENT: u64 = 0x0004;
/// Bit presente solo en las entradas de datos observadas (`0x2000`).
pub const SELF_FLAG_DATA_EXTRA: u64 = 0x2000;

/// Error tipado del parser SELF (nunca panic ante datos corruptos).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfError {
    /// El buffer es mas corto que la cabecera SELF minima.
    TruncatedHeader,
    /// El magic de 4 bytes no es ninguno de los SELF conocidos.
    BadMagic([u8; 4]),
    /// La tabla de entradas se sale del buffer.
    TruncatedEntries { needed: usize, available: usize },
}

impl std::fmt::Display for SelfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SelfError::TruncatedHeader => write!(f, "buffer mas corto que la cabecera SELF"),
            SelfError::BadMagic(m) => write!(f, "magic SELF invalido: {m:02X?}"),
            SelfError::TruncatedEntries { needed, available } => {
                write!(f, "tabla SELF truncada: necesita {needed} bytes, hay {available}")
            }
        }
    }
}
impl std::error::Error for SelfError {}

/// Una entrada de la tabla SELF: describe un bloque dentro del archivo.
/// `offset` es donde empieza el bloque; `file_size` es su tamano en disco
/// ("comprimido") y `memory_size` el tamano en memoria. Si son iguales el
/// bloque no esta comprimido (caso de todos los binarios inspeccionados).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelfEntry {
    /// Banderas crudas de la entrada (se preservan tal cual se leyeron).
    pub flags: u64,
    /// Offset del bloque dentro del archivo.
    pub offset: u64,
    /// Tamano del bloque en el archivo.
    pub file_size: u64,
    /// Tamano del bloque en memoria (si difiere de file_size, habia compresion).
    pub memory_size: u64,
}

impl SelfEntry {
    /// `true` si es una entrada de datos real (bit `0x800` observado).
    /// Las entradas sin este bit son metadatos en cero que preceden a cada bloque.
    pub fn is_data_segment(&self) -> bool {
        self.flags & SELF_FLAG_DATA_SEGMENT != 0
    }
    /// `true` si el bloque parece comprimido (tamano en disco != en memoria).
    /// Solo se reporta; este modulo nunca descomprime ni descifra nada.
    pub fn is_compressed(&self) -> bool {
        self.file_size != self.memory_size
    }
    /// Bits crudos de almacenamiento observados (para el reporte).
    pub fn storage_bits(&self) -> u64 {
        self.flags & (SELF_FLAG_DATA_SEGMENT | SELF_FLAG_PRESENT | SELF_FLAG_DATA_EXTRA)
    }
}

/// Cabecera SELF parseada mas su tabla de entradas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfHeader {
    /// Magic original de 4 bytes.
    pub magic: [u8; 4],
    /// Tamano de cabecera declarado (u16 en 0x0C).
    pub header_size: u16,
    /// Tamano de metadatos declarado (u16 en 0x0E).
    pub meta_size: u16,
    /// Tamano total del archivo declarado (u64 en 0x10).
    pub file_size: u64,
    /// Banderas de cabecera (u16 en 0x1A).
    pub flags: u16,
    /// Entradas de segmento en orden de tabla.
    pub entries: Vec<SelfEntry>,
}

impl SelfHeader {
    /// Offset donde empieza el ELF64 embebido: tras cabecera + tabla completa.
    /// Se calcula dinamicamente (`0x20 + num_entries * 0x20`), nunca fijo.
    pub fn elf_offset(&self) -> usize {
        SELF_HEADER_SIZE + self.entries.len() * SELF_ENTRY_SIZE
    }
    /// Solo las entradas de datos reales (las que contienen bloques del ELF).
    pub fn data_entries(&self) -> impl Iterator<Item = &SelfEntry> {
        self.entries.iter().filter(|e| e.is_data_segment())
    }
}

/// Lee un u16 little-endian de forma segura.
fn u16le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
/// Lee un u64 little-endian de forma segura.
fn u64le(b: &[u8], off: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[off..off + 8]);
    u64::from_le_bytes(a)
}

/// Parsea un contenedor SELF desde bytes en memoria (solo lectura).
pub fn parse_self_header(bytes: &[u8]) -> Result<SelfHeader, SelfError> {
    if bytes.len() < SELF_HEADER_SIZE {
        return Err(SelfError::TruncatedHeader);
    }
    let magic = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if magic != SELF_MAGIC_PS4 && magic != SELF_MAGIC_PS5 {
        return Err(SelfError::BadMagic(magic));
    }
    let header_size = u16le(bytes, 0x0C);
    let meta_size = u16le(bytes, 0x0E);
    let file_size = u64le(bytes, 0x10);
    let num_entries = u16le(bytes, 0x18) as usize;
    let flags = u16le(bytes, 0x1A);
    let needed = SELF_HEADER_SIZE + num_entries * SELF_ENTRY_SIZE;
    if bytes.len() < needed {
        return Err(SelfError::TruncatedEntries { needed, available: bytes.len() });
    }
    let mut entries = Vec::with_capacity(num_entries);
    for i in 0..num_entries {
        let base = SELF_HEADER_SIZE + i * SELF_ENTRY_SIZE;
        entries.push(SelfEntry {
            flags: u64le(bytes, base),
            offset: u64le(bytes, base + 8),
            file_size: u64le(bytes, base + 16),
            memory_size: u64le(bytes, base + 24),
        });
    }
    Ok(SelfHeader { magic, header_size, meta_size, file_size, flags, entries })
}

/// `true` si los 4 primeros bytes son un magic SELF conocido.
pub fn is_self_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && (bytes[..4] == SELF_MAGIC_PS4 || bytes[..4] == SELF_MAGIC_PS5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_self() -> Vec<u8> {
        let mut b = vec![0u8; 0xA0];
        b[..4].copy_from_slice(&SELF_MAGIC_PS4);
        b[0x0C..0x0E].copy_from_slice(&0x560u16.to_le_bytes());
        b[0x0E..0x10].copy_from_slice(&0x510u16.to_le_bytes());
        b[0x10..0x18].copy_from_slice(&0x1000u64.to_le_bytes());
        b[0x18..0x1A].copy_from_slice(&2u16.to_le_bytes());
        b[0x1A..0x1C].copy_from_slice(&0x22u16.to_le_bytes());
        // Entrada 0: metadatos. Entrada 1: datos en 0xA0.
        let e0 = 0x20usize;
        b[e0..e0 + 8].copy_from_slice(&0x110004u64.to_le_bytes());
        b[e0 + 8..e0 + 16].copy_from_slice(&0xA0u64.to_le_bytes());
        b[e0 + 16..e0 + 24].copy_from_slice(&0x10u64.to_le_bytes());
        b[e0 + 24..e0 + 32].copy_from_slice(&0x10u64.to_le_bytes());
        let e1 = 0x40usize;
        b[e1..e1 + 8].copy_from_slice(&0x2804u64.to_le_bytes());
        b[e1 + 8..e1 + 16].copy_from_slice(&0xB0u64.to_le_bytes());
        b[e1 + 16..e1 + 24].copy_from_slice(&0x20u64.to_le_bytes());
        b[e1 + 24..e1 + 32].copy_from_slice(&0x20u64.to_le_bytes());
        b
    }

    #[test]
    fn self_valido_parsea_cabecera_y_entradas() {
        let bytes = synthetic_self();
        let h = parse_self_header(&bytes).expect("SELF valido");
        assert_eq!(h.header_size, 0x560);
        assert_eq!(h.meta_size, 0x510);
        assert_eq!(h.file_size, 0x1000);
        assert_eq!(h.flags, 0x22);
        assert_eq!(h.entries.len(), 2);
        assert!(!h.entries[0].is_data_segment());
        assert!(h.entries[1].is_data_segment());
        assert!(!h.entries[1].is_compressed());
        assert_eq!(h.elf_offset(), 0x60);
        assert_eq!(h.data_entries().count(), 1);
    }

    #[test]
    fn self_magics_invalidos_y_truncados_no_hacen_panic() {
        assert_eq!(parse_self_header(&[0u8; 4]), Err(SelfError::TruncatedHeader));
        let mut bad = synthetic_self();
        bad[0] = 0xDE;
        assert!(matches!(parse_self_header(&bad), Err(SelfError::BadMagic(_))));
        let trunc = &synthetic_self()[..0x30];
        assert!(matches!(parse_self_header(trunc), Err(SelfError::TruncatedEntries { .. })));
        assert!(is_self_magic(&SELF_MAGIC_PS5));
        assert!(!is_self_magic(b"ELF!"));
    }
}
