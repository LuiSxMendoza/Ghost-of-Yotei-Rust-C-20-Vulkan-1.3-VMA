//! ELF64 estandar embebido en el SELF (o ELF plano directo en un `.prx`).
//!
//! El ELF64 define que bloques de codigo/datos hay que mapear en memoria:
//! cada Program Header (56 bytes) describe un segmento con tipo, permisos
//! y tamano. Tipos clave en PS5:
//! - `PT_LOAD` (1): bloque real de codigo/datos a mapear con VirtualAlloc.
//! - `PT_TLS` (7): Thread Local Storage; define la memoria privada por hilo.
//! - `PT_SCE_PROC_PARAM` (`0x61000001`): parametros del proceso (SDK real).
//! - `PT_SCE_DYNLIBDATA` (`0x61000000`): datos de librerias dinamicas SCE.
//! - `PT_DYNAMIC` (2): tabla dinamica (aqui en formato SCE, ver sce_dynamic).
//!
//! Nota de formato real: en estos binarios `p_offset` del ELF es logico
//! (espacio de direcciones del ELF); el contenido real vive en las entradas
//! de datos del SELF. El mapeo offset-logico -> offset-real-en-archivo se
//! resuelve cruzando `PT_LOAD` con las entradas SELF de datos por tamano.

use crate::self_container::SelfEntry;

/// Tipo ELF: ejecutable SCE (`e_type` observado en eboot.bin y en los PRX).
pub const ET_SCE_EXEC: u16 = 0xFE10;
/// Tipo ELF: libreria dinamica SCE (`e_type` observado en los PRX locales).
pub const ET_SCE_DYN: u16 = 0xFE18;
/// Maquina x86-64 (`e_machine`).
pub const EM_X86_64: u16 = 0x3E;

/// Program Header: bloque mapeable (`PT_LOAD`).
pub const PT_LOAD: u32 = 1;
/// Program Header: tabla dinamica.
pub const PT_DYNAMIC: u32 = 2;
/// Program Header: notas.
pub const PT_NOTE: u32 = 4;
/// Program Header: Thread Local Storage (memoria privada por hilo).
pub const PT_TLS: u32 = 7;
/// Program Header SCE: datos de librerias dinamicas (props de Sony).
pub const PT_SCE_DYNLIBDATA: u32 = 0x6100_0000;
/// Program Header SCE: parametros del proceso (tamano, SDK, stack).
pub const PT_SCE_PROC_PARAM: u32 = 0x6100_0001;
/// Program Header GNU: cabecera de unwind (eh_frame).
pub const PT_GNU_EH_FRAME: u32 = 0x6474_E550;
/// Program Header GNU: region de solo lectura tras relocalizar.
pub const PT_GNU_RELRO: u32 = 0x6474_E552;

/// Error tipado del parser ELF64 (nunca panic ante buffers malformados).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElfError {
    /// Buffer mas corto que la cabecera ELF64 (64 bytes).
    TruncatedHeader,
    /// Magic `\x7FELF` ausente en el offset indicado.
    BadMagic,
    /// Clase ELF distinta de 2 (64 bits).
    WrongClass(u8),
    /// Encoding distinta de 1 (little-endian).
    WrongData(u8),
    /// La tabla de program headers se sale del buffer.
    TruncatedPhdrs { needed: usize, available: usize },
}

impl std::fmt::Display for ElfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ElfError::TruncatedHeader => write!(f, "buffer mas corto que la cabecera ELF64"),
            ElfError::BadMagic => write!(f, "magic ELF invalido"),
            ElfError::WrongClass(c) => write!(f, "clase ELF no soportada: {c}"),
            ElfError::WrongData(d) => write!(f, "encoding ELF no soportado: {d}"),
            ElfError::TruncatedPhdrs { needed, available } => {
                write!(f, "program headers truncados: necesita {needed}, hay {available}")
            }
        }
    }
}
impl std::error::Error for ElfError {}

/// Un Program Header ELF64 (56 bytes): un bloque del ejecutable.
/// `flags` usa bits R=4, W=2, X=1 (orden ELF: X=1, W=2, R=4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramHeader {
    /// Tipo de segmento (PT_LOAD, PT_TLS, PT_SCE_*, ...).
    pub p_type: u32,
    /// Permisos del segmento (bits R/W/X de ELF).
    pub flags: u32,
    /// Offset logico dentro del espacio del ELF (no es offset en el SELF).
    pub offset: u64,
    /// Direccion virtual donde va mapeado.
    pub vaddr: u64,
    /// Direccion fisica (en PS5 suele igualar a vaddr).
    pub paddr: u64,
    /// Bytes presentes en el archivo.
    pub filesz: u64,
    /// Bytes en memoria (puede ser mayor: zona BSS a cero).
    pub memsz: u64,
    /// Alineacion requerida (tipicamente 0x4000 en estos binarios).
    pub align: u64,
}

impl ProgramHeader {
    /// `true` si es un bloque mapeable de codigo/datos.
    pub fn is_load(&self) -> bool {
        self.p_type == PT_LOAD
    }
    /// `true` si define la memoria TLS por hilo.
    pub fn is_tls(&self) -> bool {
        self.p_type == PT_TLS
    }
    /// `true` si es legible (bit R=4).
    pub fn is_readable(&self) -> bool {
        self.flags & 4 != 0
    }
    /// `true` si es escribible (bit W=2).
    pub fn is_writable(&self) -> bool {
        self.flags & 2 != 0
    }
    /// `true` si es ejecutable (bit X=1).
    pub fn is_executable(&self) -> bool {
        self.flags & 1 != 0
    }
    /// Nombre legible del tipo para reportes (preserva tipos SCE/desconocidos).
    pub fn type_name(&self) -> String {
        match self.p_type {
            PT_LOAD => "PT_LOAD".into(),
            PT_DYNAMIC => "PT_DYNAMIC".into(),
            PT_NOTE => "PT_NOTE".into(),
            PT_TLS => "PT_TLS".into(),
            PT_SCE_DYNLIBDATA => "PT_SCE_DYNLIBDATA".into(),
            PT_SCE_PROC_PARAM => "PT_SCE_PROC_PARAM".into(),
            PT_GNU_EH_FRAME => "PT_GNU_EH_FRAME".into(),
            PT_GNU_RELRO => "PT_GNU_RELRO".into(),
            t => format!("PT_0x{t:08X}"),
        }
    }
}

/// Parametros del proceso leidos de `PT_SCE_PROC_PARAM` en plano.
/// Layout real observado en `eboot.bin` (desde +0x00):
/// - `+0x00` u64 `size` (`0x60` en eboot, `0x20` en PRX).
/// - `+0x08` u32 `magic` (`0x4942524F` = "ORBI" en eboot; `0x3C13F4BF` en PRX).
/// - `+0x0C` u32 `entry_count` (`5` en eboot, `3` en PRX).
/// - `+0x10` u32 `sdk_version` (`0x09040001` = SDK 9.04).
/// - `+0x14` u32 `capability_word` (`0x04000031`), `+0x58` `tail_flag` (`1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceProcParam {
    /// Tamano declarado de la estructura (0x60 en eboot, 0x20 en PRX).
    pub size: u32,
    /// Magic crudo (deberia ser `0x4942524F` = "ORBI" LE en eboot).
    pub magic: u32,
    /// Numero de entradas declaradas (`+0x0C`; 5 en eboot, 3 en PRX).
    pub entry_count: u32,
    /// Version real del SDK con que se compilo (`+0x10`; `0x09040001` = SDK 9.04).
    pub sdk_version: u32,
    /// Mascara de capacidades del proceso (`+0x14`, cruda).
    pub capability_word: u32,
    /// Ultimo campo observado (1 en eboot; posible flag de proceso).
    pub tail_flag: u32,
}

/// Cabecera ELF64 parseada con sus program headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elf64Header {
    /// Tipo ELF (ET_SCE_EXEC 0xFE10 en eboot; ET_SCE_DYN 0xFE18 en PRX).
    pub e_type: u16,
    /// Maquina (0x3E = x86-64).
    pub e_machine: u16,
    /// Punto de entrada virtual.
    pub entry: u64,
    /// Offset de la tabla de program headers dentro del ELF.
    pub phoff: u64,
    /// Numero total de program headers.
    pub phnum: u16,
    /// Program headers en orden de tabla.
    pub phdrs: Vec<ProgramHeader>,
}

impl Elf64Header {
    /// Todos los `PT_LOAD` (bloques mapeables), en orden.
    pub fn loads(&self) -> Vec<&ProgramHeader> {
        self.phdrs.iter().filter(|p| p.is_load()).collect()
    }
    /// El primer `PT_TLS` si existe (memoria privada por hilo CPU).
    pub fn tls(&self) -> Option<&ProgramHeader> {
        self.phdrs.iter().find(|p| p.is_tls())
    }
    /// El primer `PT_DYNAMIC` si existe (tabla SCE).
    pub fn dynamic(&self) -> Option<&ProgramHeader> {
        self.phdrs.iter().find(|p| p.p_type == PT_DYNAMIC)
    }
    /// El primer `PT_SCE_PROC_PARAM` si existe.
    pub fn proc_param_phdr(&self) -> Option<&ProgramHeader> {
        self.phdrs.iter().find(|p| p.p_type == PT_SCE_PROC_PARAM)
    }
}

/// Lee un u16/u32/u64 little-endian asumiendo rango ya validado.
fn u16le(b: &[u8], o: usize) -> u16 { u16::from_le_bytes([b[o], b[o + 1]]) }
fn u32le(b: &[u8], o: usize) -> u32 { u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) }
fn u64le(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

/// Parsea la cabecera ELF64 en `elf_base` dentro de `bytes`.
/// Acepta tanto un ELF embebido en SELF (base = offset tras la tabla SELF)
/// como un ELF plano (base = 0).
pub fn parse_elf64(bytes: &[u8], elf_base: usize) -> Result<Elf64Header, ElfError> {
    if elf_base + 64 > bytes.len() {
        return Err(ElfError::TruncatedHeader);
    }
    let b = &bytes[elf_base..];
    if b[..4] != [0x7F, b'E', b'L', b'F'] {
        return Err(ElfError::BadMagic);
    }
    if b[4] != 2 {
        return Err(ElfError::WrongClass(b[4]));
    }
    if b[5] != 1 {
        return Err(ElfError::WrongData(b[5]));
    }
    let e_type = u16le(b, 16);
    let e_machine = u16le(b, 18);
    let entry = u64le(b, 24);
    let phoff = u64le(b, 32);
    let phentsize = u16le(b, 54) as usize;
    let phnum = u16le(b, 56);
    let needed = (phoff as usize).saturating_add(phnum as usize * phentsize);
    if phentsize != 0 && needed > b.len() {
        return Err(ElfError::TruncatedPhdrs { needed, available: b.len() });
    }
    let mut phdrs = Vec::with_capacity(phnum as usize);
    for i in 0..phnum as usize {
        let o = phoff as usize + i * phentsize;
        if o + 56 > b.len() {
            break;
        }
        phdrs.push(ProgramHeader {
            p_type: u32le(b, o),
            flags: u32le(b, o + 4),
            offset: u64le(b, o + 8),
            vaddr: u64le(b, o + 16),
            paddr: u64le(b, o + 24),
            filesz: u64le(b, o + 32),
            memsz: u64le(b, o + 40),
            align: u64le(b, o + 48),
        });
    }
    Ok(Elf64Header { e_type, e_machine, entry, phoff, phnum, phdrs })
}

/// Decodifica `PT_SCE_PROC_PARAM` desde sus bytes ya localizados en plano.
/// Devuelve `None` si el bloque es demasiado corto (sin panic).
pub fn parse_proc_param(raw: &[u8]) -> Option<SceProcParam> {
    if raw.len() < 0x20 {
        return None;
    }
    Some(SceProcParam {
        size: u32le(raw, 0),
        magic: u32le(raw, 8),
        entry_count: u32le(raw, 0x0C),
        sdk_version: u32le(raw, 0x10),
        capability_word: u32le(raw, 0x14),
        tail_flag: if raw.len() >= 0x60 { u32le(raw, 0x58) } else { 0 },
    })
}

/// Mapea un offset logico del ELF (`p_offset`) al offset real en el archivo
/// cruzando `PT_LOAD` con las entradas SELF de datos por tamano coincidente.
/// Es el puente clave: sin el no se puede leer `PT_DYNAMIC` en plano.
pub fn elf_offset_to_file_offset(
    elf: &Elf64Header,
    self_entries: &[SelfEntry],
    elf_offset: u64,
    size: u64,
) -> Option<usize> {
    let data: Vec<&SelfEntry> = self_entries.iter().filter(|e| e.is_data_segment()).collect();
    for load in elf.phdrs.iter().filter(|p| p.is_load()) {
        if elf_offset >= load.offset && elf_offset + size <= load.offset + load.filesz {
            if let Some(entry) = data.iter().find(|e| e.file_size == load.filesz) {
                let delta = elf_offset - load.offset;
                return usize::try_from(entry.offset + delta).ok();
            }
        }
    }
    // Fallback: ELF plano (sin SELF), el offset logico es el offset de archivo.
    if self_entries.is_empty() {
        return usize::try_from(elf_offset).ok();
    }
    None
}

/// Mapea una direccion virtual al offset real en el archivo (misma idea,
/// entrando por `vaddr`). Util para resolver `DT_STRTAB`/`DT_SYMTAB`.
pub fn vaddr_to_file_offset(
    elf: &Elf64Header,
    self_entries: &[SelfEntry],
    vaddr: u64,
    size: u64,
) -> Option<usize> {
    let data: Vec<&SelfEntry> = self_entries.iter().filter(|e| e.is_data_segment()).collect();
    for load in elf.phdrs.iter().filter(|p| p.is_load()) {
        if vaddr >= load.vaddr && vaddr + size <= load.vaddr + load.filesz {
            let delta = vaddr - load.vaddr;
            if let Some(entry) = data.iter().find(|e| e.file_size == load.filesz) {
                return usize::try_from(entry.offset + delta).ok();
            }
            if self_entries.is_empty() {
                return usize::try_from(load.offset + delta).ok();
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_elf_with_load_tls() -> Vec<u8> {
        let mut b = vec![0u8; 0x200];
        b[0] = 0x7F; b[1] = b'E'; b[2] = b'L'; b[3] = b'F';
        b[4] = 2; b[5] = 1;
        b[16..18].copy_from_slice(&ET_SCE_EXEC.to_le_bytes());
        b[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
        b[24..32].copy_from_slice(&0x70u64.to_le_bytes()); // entry
        b[32..40].copy_from_slice(&64u64.to_le_bytes()); // phoff
        b[52..54].copy_from_slice(&64u16.to_le_bytes()); // ehsize
        b[54..56].copy_from_slice(&56u16.to_le_bytes()); // phentsize
        b[56..58].copy_from_slice(&2u16.to_le_bytes()); // phnum
        // PH0: PT_LOAD R+X en vaddr 0.
        let p0 = 64usize;
        b[p0..p0 + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
        b[p0 + 4..p0 + 8].copy_from_slice(&5u32.to_le_bytes());
        b[p0 + 8..p0 + 16].copy_from_slice(&0x1000u64.to_le_bytes());
        b[p0 + 32..p0 + 40].copy_from_slice(&0x100u64.to_le_bytes());
        b[p0 + 40..p0 + 48].copy_from_slice(&0x180u64.to_le_bytes());
        // PH1: PT_TLS.
        let p1 = p0 + 56;
        b[p1..p1 + 4].copy_from_slice(&PT_TLS.to_le_bytes());
        b[p1 + 4..p1 + 8].copy_from_slice(&4u32.to_le_bytes());
        b[p1 + 32..p1 + 40].copy_from_slice(&0x5Cu64.to_le_bytes());
        b[p1 + 40..p1 + 48].copy_from_slice(&0x188u64.to_le_bytes());
        b[p1 + 48..p1 + 56].copy_from_slice(&0x10u64.to_le_bytes());
        b
    }

    #[test]
    fn elf64_con_pt_load_y_pt_tls_parsea() {
        let bytes = synthetic_elf_with_load_tls();
        let elf = parse_elf64(&bytes, 0).expect("ELF valido");
        assert_eq!(elf.e_type, ET_SCE_EXEC);
        assert_eq!(elf.entry, 0x70);
        assert_eq!(elf.phdrs.len(), 2);
        let loads = elf.loads();
        assert_eq!(loads.len(), 1);
        assert!(loads[0].is_readable() && loads[0].is_executable() && !loads[0].is_writable());
        let tls = elf.tls().expect("TLS presente");
        assert_eq!(tls.filesz, 0x5C);
        assert_eq!(tls.memsz, 0x188);
        assert_eq!(tls.align, 0x10);
    }

    #[test]
    fn elf64_truncado_y_magics_invalidos_no_hacen_panic() {
        assert_eq!(parse_elf64(&[0u8; 8], 0), Err(ElfError::TruncatedHeader));
        let mut bad = synthetic_elf_with_load_tls();
        bad[1] = b'X';
        assert_eq!(parse_elf64(&bad, 0), Err(ElfError::BadMagic));
        assert!(parse_proc_param(&[0u8; 4]).is_none());
        let mut pp = vec![0u8; 0x60];
        pp[0..4].copy_from_slice(&0x60u32.to_le_bytes());
        pp[8..12].copy_from_slice(&0x4942_524Fu32.to_le_bytes()); // "ORBI"
        pp[0x0C..0x10].copy_from_slice(&5u32.to_le_bytes()); // entry_count
        pp[0x10..0x14].copy_from_slice(&0x0904_0001u32.to_le_bytes()); // sdk_version 9.04
        let p = parse_proc_param(&pp).expect("proc param");
        assert_eq!(p.magic, 0x4942_524F);
        assert_eq!(p.entry_count, 5);
        assert_eq!(p.sdk_version, 0x0904_0001);
    }
}
