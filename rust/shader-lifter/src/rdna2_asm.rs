//! Mini-ensamblador RDNA2 / GFX10.3 y programas reales de prueba (PS5).
//!
//! Permite construir secuencias binarias RDNA2 válidas en little-endian para
//! tests unitarios y para alimentar el primer dibujo real Vulkan 1.3 de Fase 3
//! con shaders Vertex, Fragment y Compute traducidos desde ISA RDNA2 auténtica.

use crate::rdna2_decode::{ExportTarget, Sgpr, Vgpr};

/// Origen tipado para el mini-ensamblador RDNA2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsmSrc {
    Sgpr(Sgpr),
    Vgpr(Vgpr),
    InlineInt(i32),
    FloatLit(u32),
    U32Lit(u32),
}

impl AsmSrc {
    pub const fn f32(val: f32) -> Self {
        Self::FloatLit(val.to_bits())
    }

    pub const fn u32(val: u32) -> Self {
        Self::U32Lit(val)
    }

    fn encode(self) -> (u16, Option<u32>) {
        match self {
            Self::Sgpr(s) => ((s & 0x7F) as u16, None),
            Self::Vgpr(v) => (256 + (v as u16), None),
            Self::InlineInt(v) if (0..=64).contains(&v) => ((128 + v) as u16, None),
            Self::InlineInt(v) if (-16..=-1).contains(&v) => ((192 + (-v)) as u16, None),
            Self::InlineInt(v) => (255, Some(v as u32)),
            Self::FloatLit(bits) => match inline_float_code(bits) {
                Some(code) => (code, None),
                None => (255, Some(bits)),
            },
            Self::U32Lit(v) if v <= 64 => ((128 + v) as u16, None),
            Self::U32Lit(v) => (255, Some(v)),
        }
    }
}

const fn inline_float_code(bits: u32) -> Option<u16> {
    if bits == 0 {
        return Some(128); // 0.0f y 0 comparten codificación 128 en RDNA2
    }
    match bits {
        0x3F00_0000 => Some(240), // 0.5
        0xBF00_0000 => Some(241), // -0.5
        0x3F80_0000 => Some(242), // 1.0
        0xBF80_0000 => Some(243), // -1.0
        0x4000_0000 => Some(244), // 2.0
        0xC000_0000 => Some(245), // -2.0
        0x4080_0000 => Some(246), // 4.0
        0xC080_0000 => Some(247), // -4.0
        _ => None,
    }
}

/// Ensamblador incremental RDNA2 (GFX10.3) en little-endian.
#[derive(Debug, Default, Clone)]
pub struct Rdna2Asm {
    bytes: Vec<u8>,
}

impl Rdna2Asm {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    fn push_u32(&mut self, w: u32) {
        self.bytes.extend_from_slice(&w.to_le_bytes());
    }

    fn emit_sopp(&mut self, op: u8, simm16: i16) {
        let w0 = (0b10111_1111u32 << 23) | (((op & 0x7F) as u32) << 16) | ((simm16 as u16) as u32);
        self.push_u32(w0);
    }

    fn emit_sop1(&mut self, op: u8, sdst: Sgpr, ssrc0: AsmSrc) {
        let (code, lit) = ssrc0.encode();
        debug_assert!(code <= 255, "SOP1 no acepta VGPR como ssrc0");
        let w0 = (0b10111_1101u32 << 23)
            | (((sdst & 0x7F) as u32) << 16)
            | ((op as u32) << 8)
            | ((code & 0xFF) as u32);
        self.push_u32(w0);
        if let Some(l) = lit {
            self.push_u32(l);
        }
    }

    fn emit_sop2(&mut self, op: u8, sdst: Sgpr, ssrc0: AsmSrc, ssrc1: AsmSrc) {
        let (c0, l0) = ssrc0.encode();
        let (c1, l1) = ssrc1.encode();
        debug_assert!(c0 <= 255 && c1 <= 255, "SOP2 solo admite fuentes escalares");
        debug_assert!(!(l0.is_some() && l1.is_some()), "SOP2 admite como maximo un literal");
        let w0 = (0b10u32 << 30)
            | (((op & 0x7F) as u32) << 23)
            | (((sdst & 0x7F) as u32) << 16)
            | (((c1 & 0xFF) as u32) << 8)
            | ((c0 & 0xFF) as u32);
        self.push_u32(w0);
        if let Some(l) = l0.or(l1) {
            self.push_u32(l);
        }
    }

    fn emit_vop1(&mut self, op: u8, vdst: Vgpr, src0: AsmSrc) {
        let (c0, lit) = src0.encode();
        let w0 = (0b0111_111u32 << 25)
            | ((vdst as u32) << 17)
            | ((op as u32) << 9)
            | ((c0 & 0x1FF) as u32);
        self.push_u32(w0);
        if let Some(l) = lit {
            self.push_u32(l);
        }
    }

    fn emit_vop2(&mut self, op: u8, vdst: Vgpr, src0: AsmSrc, vsrc1: Vgpr) {
        let (c0, lit) = src0.encode();
        let w0 = (((op & 0x3F) as u32) << 25)
            | ((vdst as u32) << 17)
            | ((vsrc1 as u32) << 9)
            | ((c0 & 0x1FF) as u32);
        self.push_u32(w0);
        if let Some(l) = lit {
            self.push_u32(l);
        }
    }

    fn emit_vopc(&mut self, op: u8, src0: AsmSrc, vsrc1: Vgpr) {
        let (c0, lit) = src0.encode();
        let w0 = (0b0111_110u32 << 25)
            | ((op as u32) << 17)
            | ((vsrc1 as u32) << 9)
            | ((c0 & 0x1FF) as u32);
        self.push_u32(w0);
        if let Some(l) = lit {
            self.push_u32(l);
        }
    }

    fn emit_vop3(&mut self, op: u16, vdst: Vgpr, src0: AsmSrc, src1: AsmSrc, src2: AsmSrc) {
        let (c0, l0) = src0.encode();
        let (c1, l1) = src1.encode();
        let (c2, l2) = src2.encode();
        debug_assert!(
            [l0, l1, l2].iter().filter(|x| x.is_some()).count() <= 1,
            "VOP3 admite como maximo un literal"
        );
        let w0 = (0b1101_01u32 << 26) | (((op & 0x3FF) as u32) << 16) | (vdst as u32);
        let w1 = (((c2 & 0x1FF) as u32) << 18)
            | (((c1 & 0x1FF) as u32) << 9)
            | ((c0 & 0x1FF) as u32);
        self.push_u32(w0);
        self.push_u32(w1);
        if let Some(l) = l0.or(l1).or(l2) {
            self.push_u32(l);
        }
    }

    // --- Instrucciones públicas legibles ---

    pub fn s_nop(&mut self, simm16: i16) -> &mut Self {
        self.emit_sopp(0, simm16);
        self
    }

    pub fn s_waitcnt(&mut self, simm16: i16) -> &mut Self {
        self.emit_sopp(12, simm16);
        self
    }

    pub fn s_endpgm(&mut self) -> &mut Self {
        self.emit_sopp(1, 0);
        self
    }

    pub fn s_mov_b32(&mut self, sdst: Sgpr, ssrc0: AsmSrc) -> &mut Self {
        self.emit_sop1(3, sdst, ssrc0);
        self
    }

    pub fn s_add_u32(&mut self, sdst: Sgpr, ssrc0: AsmSrc, ssrc1: AsmSrc) -> &mut Self {
        self.emit_sop2(0, sdst, ssrc0, ssrc1);
        self
    }

    pub fn s_mul_i32(&mut self, sdst: Sgpr, ssrc0: AsmSrc, ssrc1: AsmSrc) -> &mut Self {
        self.emit_sop2(38, sdst, ssrc0, ssrc1);
        self
    }

    pub fn s_load_dwordx4(&mut self, sdata: Sgpr, sbase: Sgpr, offset: i32) -> &mut Self {
        let w0 = (0b1111_01u32 << 26)
            | (2u32 << 18) // s_load_dwordx4
            | (((sdata & 0x7F) as u32) << 6)
            | (((sbase / 2) & 0x3F) as u32);
        // soffset = 125 (0x7D = NULL/0 en SMEM GFX10; 124 es M0), offset de 21 bits con signo.
        let w1 = (125u32 << 25) | ((offset as u32) & 0x1F_FFFF);
        self.push_u32(w0);
        self.push_u32(w1);
        self
    }

    pub fn v_mov_b32(&mut self, vdst: Vgpr, src0: AsmSrc) -> &mut Self {
        self.emit_vop1(1, vdst, src0);
        self
    }

    pub fn v_cvt_f32_i32(&mut self, vdst: Vgpr, src0: AsmSrc) -> &mut Self {
        self.emit_vop1(5, vdst, src0);
        self
    }

    pub fn v_cvt_f32_u32(&mut self, vdst: Vgpr, src0: AsmSrc) -> &mut Self {
        self.emit_vop1(6, vdst, src0);
        self
    }

    pub fn v_rcp_f32(&mut self, vdst: Vgpr, src0: AsmSrc) -> &mut Self {
        self.emit_vop1(42, vdst, src0);
        self
    }

    pub fn v_sin_f32(&mut self, vdst: Vgpr, src0: AsmSrc) -> &mut Self {
        self.emit_vop1(53, vdst, src0);
        self
    }

    pub fn v_cos_f32(&mut self, vdst: Vgpr, src0: AsmSrc) -> &mut Self {
        self.emit_vop1(54, vdst, src0);
        self
    }

    pub fn v_cndmask_b32(&mut self, vdst: Vgpr, src0_false: AsmSrc, vsrc1_true: Vgpr) -> &mut Self {
        self.emit_vop2(1, vdst, src0_false, vsrc1_true);
        self
    }

    pub fn v_add_f32(&mut self, vdst: Vgpr, src0: AsmSrc, vsrc1: Vgpr) -> &mut Self {
        self.emit_vop2(3, vdst, src0, vsrc1);
        self
    }

    pub fn v_sub_f32(&mut self, vdst: Vgpr, src0: AsmSrc, vsrc1: Vgpr) -> &mut Self {
        self.emit_vop2(4, vdst, src0, vsrc1);
        self
    }

    pub fn v_mul_f32(&mut self, vdst: Vgpr, src0: AsmSrc, vsrc1: Vgpr) -> &mut Self {
        self.emit_vop2(8, vdst, src0, vsrc1);
        self
    }

    pub fn v_and_b32(&mut self, vdst: Vgpr, src0: AsmSrc, vsrc1: Vgpr) -> &mut Self {
        self.emit_vop2(27, vdst, src0, vsrc1);
        self
    }

    pub fn v_cmp_eq_u32(&mut self, src0: AsmSrc, vsrc1: Vgpr) -> &mut Self {
        self.emit_vopc(0xC2, src0, vsrc1);
        self
    }

    pub fn v_cmp_lt_f32(&mut self, src0: AsmSrc, vsrc1: Vgpr) -> &mut Self {
        self.emit_vopc(0x01, src0, vsrc1);
        self
    }

    pub fn v_fma_f32(&mut self, vdst: Vgpr, src0: AsmSrc, src1: AsmSrc, src2: AsmSrc) -> &mut Self {
        self.emit_vop3(0x14B, vdst, src0, src1, src2);
        self
    }

    pub fn exp(
        &mut self,
        target: ExportTarget,
        en_mask: u8,
        done: bool,
        vm: bool,
        vsrcs: [Vgpr; 4],
    ) -> &mut Self {
        self.exp_with_compr(target, en_mask, done, vm, false, vsrcs)
    }

    /// Fase 19: variante de `exp` con bit `compr` explicito (f16x2 empaquetado en vsrcs[0]/vsrcs[1]).
    pub fn exp_with_compr(
        &mut self,
        target: ExportTarget,
        en_mask: u8,
        done: bool,
        vm: bool,
        compr: bool,
        vsrcs: [Vgpr; 4],
    ) -> &mut Self {
        let w0 = (0b1111_10u32 << 26)
            | ((vm as u32) << 12)
            | ((done as u32) << 11)
            | ((compr as u32) << 10)
            | (((target.to_raw() & 0x3F) as u32) << 4)
            | ((en_mask & 0xF) as u32);
        let w1 = (vsrcs[0] as u32)
            | ((vsrcs[1] as u32) << 8)
            | ((vsrcs[2] as u32) << 16)
            | ((vsrcs[3] as u32) << 24);
        self.push_u32(w0);
        self.push_u32(w1);
        self
    }
}

/// Construye un Vertex Shader RDNA2 real que genera un triángulo RGB en pantalla.
///
/// Convención RDNA2/PS5 usada:
/// - Entrada `v0` = `VertexIndex` (`0`, `1`, `2`).
/// - PushConstants de 16 bytes (`s0..s3`, cargados con `s_load_dwordx4`):
///   - `s0`: `pulse` (animación / escala cromática `[0, 1]`)
///   - `s1`: `aspect_inv` / factor de escala X
///   - `s2`: desplazamiento X sutil
///   - `s3`: escala Y
/// - Salidas:
///   - `exp pos0`: posición NDC `(x, y, 0.0, 1.0)`
///   - `exp param0`: color RGBA por vértice para interpolar hacia el Fragment Shader
pub fn sample_triangle_vertex_rdna2() -> Vec<u8> {
    let mut a = Rdna2Asm::new();

    // Carga 4 dwords (16 B) de PushConstants en s[0:3] y espera SMEM.
    a.s_load_dwordx4(0, 0, 0);
    a.s_waitcnt(0);

    // Prepara vértice 0 por defecto: pos = (-0.60, 0.55), color = (1.0, 0.25, 0.25)
    a.v_mov_b32(1, AsmSrc::f32(-0.60)); // v1 = x
    a.v_mov_b32(2, AsmSrc::f32(0.55));  // v2 = y
    a.v_mov_b32(3, AsmSrc::f32(0.0));   // v3 = z
    a.v_mov_b32(4, AsmSrc::f32(1.0));   // v4 = w

    a.v_mov_b32(5, AsmSrc::f32(1.0));   // v5 = r
    a.v_mov_b32(6, AsmSrc::f32(0.25));  // v6 = g
    a.v_mov_b32(7, AsmSrc::f32(0.25));  // v7 = b
    a.v_mov_b32(8, AsmSrc::f32(1.0));   // v8 = a

    // Si v0 == 1 -> pos = (0.60, 0.55), color = (0.20, 0.95, 0.45)
    a.v_cmp_eq_u32(AsmSrc::u32(1), 0);
    a.v_mov_b32(10, AsmSrc::f32(0.60));
    a.v_cndmask_b32(1, AsmSrc::Vgpr(1), 10);
    a.v_mov_b32(10, AsmSrc::f32(0.20));
    a.v_cndmask_b32(5, AsmSrc::Vgpr(5), 10);
    a.v_mov_b32(10, AsmSrc::f32(0.95));
    a.v_cndmask_b32(6, AsmSrc::Vgpr(6), 10);
    a.v_mov_b32(10, AsmSrc::f32(0.45));
    a.v_cndmask_b32(7, AsmSrc::Vgpr(7), 10);

    // Si v0 == 2 -> pos = (0.0, -0.65), color = (0.20, 0.50, 1.0)
    a.v_cmp_eq_u32(AsmSrc::u32(2), 0);
    a.v_mov_b32(10, AsmSrc::f32(0.0));
    a.v_cndmask_b32(1, AsmSrc::Vgpr(1), 10);
    a.v_mov_b32(10, AsmSrc::f32(-0.65));
    a.v_cndmask_b32(2, AsmSrc::Vgpr(2), 10);
    a.v_mov_b32(10, AsmSrc::f32(0.20));
    a.v_cndmask_b32(5, AsmSrc::Vgpr(5), 10);
    a.v_mov_b32(10, AsmSrc::f32(0.50));
    a.v_cndmask_b32(6, AsmSrc::Vgpr(6), 10);
    a.v_mov_b32(10, AsmSrc::f32(1.0));
    a.v_cndmask_b32(7, AsmSrc::Vgpr(7), 10);

    // Aplica PushConstants: x = x * s1 + s2 ; y = y * s3
    a.v_fma_f32(1, AsmSrc::Vgpr(1), AsmSrc::Sgpr(1), AsmSrc::Sgpr(2));
    a.v_mul_f32(2, AsmSrc::Sgpr(3), 2);

    // Exporta pos0 y param0 (color interpolado).
    a.exp(ExportTarget::Pos(0), 0xF, false, false, [1, 2, 3, 4]);
    a.exp(ExportTarget::Param(0), 0xF, true, false, [5, 6, 7, 8]);
    a.s_endpgm();

    a.into_bytes()
}

/// Construye un Fragment Shader RDNA2 real que modula el color `param0` con PushConstants.
///
/// Convención RDNA2/PS5 usada:
/// - Entradas `v0..v3`: `param0` interpolado (`r, g, b, a`).
/// - PushConstants (`s0..s3`): `s0` modula el brillo (`0.75 + 0.25 * s0`).
/// - Salida `exp mrt0`: color RGBA final al render target sRGB.
pub fn sample_triangle_fragment_rdna2() -> Vec<u8> {
    let mut a = Rdna2Asm::new();

    a.s_load_dwordx4(0, 0, 0);
    a.s_waitcnt(0);

    // v4 = 0.75 + 0.25 * s0 (usando FMA vectorial real)
    a.v_mov_b32(4, AsmSrc::f32(0.75));
    a.v_fma_f32(4, AsmSrc::Sgpr(0), AsmSrc::f32(0.25), AsmSrc::Vgpr(4));

    // Modula RGB con v4, mantiene alfa v3 = 1.0
    a.v_mul_f32(0, AsmSrc::Vgpr(4), 0);
    a.v_mul_f32(1, AsmSrc::Vgpr(4), 1);
    a.v_mul_f32(2, AsmSrc::Vgpr(4), 2);
    a.v_mov_b32(3, AsmSrc::f32(1.0));

    a.exp(ExportTarget::Mrt(0), 0xF, true, true, [0, 1, 2, 3]);
    a.s_endpgm();

    a.into_bytes()
}

/// Construye un Compute Shader RDNA2 mínimo válido para precompilación/async.
pub fn sample_compute_rdna2() -> Vec<u8> {
    let mut a = Rdna2Asm::new();
    a.s_mov_b32(0, AsmSrc::u32(1));
    a.v_cvt_f32_u32(1, AsmSrc::Vgpr(0));
    a.v_add_f32(1, AsmSrc::f32(1.0), 1);
    a.s_endpgm();
    a.into_bytes()
}
