//! Handlers HLE solo lectura para `libSceAmpr` (PS5 Asynchronous Memory / APR Command Buffers).
//!
//! Permite que los hilos de E/S del juego (como `FaWorkerIo1`) construyan buffers
//! de comandos APR con `sceAmprAprCommandBufferReadFile` y los ejecuten mediante
//! `sceKernelAprSubmitCommandBuffer*` leyendo bytes reales desde `/app0/` a traves
//! de `ReadOnlyVfs` (estrictamente solo lectura).

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry};
use crate::vfs::AprReadCmd;

const MODULE: &str = "libSceAmpr";
const SCE_OK: u64 = 0;

const fn entry(
    nid: &'static str,
    symbol_name: &'static str,
    handler: fn(&mut HleRuntimeState, &[u64]) -> u64,
) -> HleStubEntry {
    HleStubEntry {
        module: MODULE,
        nid,
        symbol_name,
        implemented: true,
        handler,
    }
}

fn hle_ampr_cmdbuf_ctor(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    state.vfs.apr_cmdbuf_reset(cmd_buf);
    SCE_OK
}

fn hle_ampr_cmdbuf_dtor(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    state.vfs.apr_cmdbuf_destroy(cmd_buf);
    SCE_OK
}

fn hle_ampr_cmdbuf_reset(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    state.vfs.apr_cmdbuf_reset(cmd_buf);
    SCE_OK
}

fn hle_ampr_cmdbuf_set_buffer(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    let buf_addr = args.get(1).copied().unwrap_or(0);
    let buf_size = args.get(2).copied().unwrap_or(0) as usize;
    state.vfs.apr_cmdbuf_set_buffer(cmd_buf, buf_addr, buf_size);
    SCE_OK
}

fn hle_ampr_cmdbuf_get_size(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    state.vfs.apr_cmdbuf_size(cmd_buf) as u64
}

fn hle_ampr_cmdbuf_get_current_offset(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    (state.vfs.apr_cmdbuf_num_commands(cmd_buf) as u64).saturating_mul(32)
}

fn hle_ampr_cmdbuf_get_num_commands(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    state.vfs.apr_cmdbuf_num_commands(cmd_buf) as u64
}

/// `sceAmprCommandBufferWriteAddress_04_00(cmd_buf, dst_addr, value, flags)` (`j0+3uJMxYJY`):
/// Encola la escritura de un marcador de 64 bits en memoria invitada que se ejecuta en orden
/// al enviar el command buffer APR (usado por SCREAM para marcar lecturas completadas).
fn hle_ampr_cmdbuf_write_address(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    let dst_addr = args.get(1).copied().unwrap_or(0);
    let value = args.get(2).copied().unwrap_or(0);
    state.vfs.apr_cmdbuf_push_write_u64(cmd_buf, dst_addr, value);
    SCE_OK
}

/// `sceAmprAprCommandBufferReadFile(cmd_buf, state_a, state_b, file_id, dst, len, file_offset)`:
/// Encola una lectura solo lectura sobre `SceAprFileId` que se ejecutara al enviar el
/// command buffer via `sceKernelAprSubmitCommandBuffer*`.
fn hle_ampr_apr_read_file(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    let file_id = args.get(3).copied().unwrap_or(0) as u32;
    let dst_addr = args.get(4).copied().unwrap_or(0);
    let len = args.get(5).copied().unwrap_or(0) as usize;
    let file_offset = args.get(6).copied().unwrap_or(0);
    state.vfs.apr_cmdbuf_push_read(
        cmd_buf,
        AprReadCmd {
            file_id,
            dst_addr,
            len,
            file_offset,
        },
    );
    SCE_OK
}

pub const AMPR_ENTRIES: &[HleStubEntry] = &[
    entry("8aI7R7WaOlc", "sceAmprCommandBufferConstructor", hle_ampr_cmdbuf_ctor),
    entry("GuchCTefuZw", "sceAmprCommandBufferDestructor", hle_ampr_cmdbuf_dtor),
    entry("baQO9ez2gL4", "sceAmprCommandBufferReset", hle_ampr_cmdbuf_reset),
    entry("N-FSPA4S3nI", "sceAmprCommandBufferSetBuffer", hle_ampr_cmdbuf_set_buffer),
    entry("tZDDEo2tE5k", "sceAmprCommandBufferGetSize", hle_ampr_cmdbuf_get_size),
    entry("GnxKOHEawhk", "sceAmprCommandBufferGetCurrentOffset", hle_ampr_cmdbuf_get_current_offset),
    entry("gzndltBEzWc", "sceAmprCommandBufferGetNumCommands", hle_ampr_cmdbuf_get_num_commands),
    entry("j0+3uJMxYJY", "sceAmprCommandBufferWriteAddress_04_00", hle_ampr_cmdbuf_write_address),
    entry("a8uLzYY--tM", "sceAmprAprCommandBufferConstructor", hle_ampr_cmdbuf_ctor),
    entry("Qs1xtplKo0U", "sceAmprAprCommandBufferDestructor", hle_ampr_cmdbuf_dtor),
    entry("mQ16-QdKv7k", "sceAmprAprCommandBufferReadFile", hle_ampr_apr_read_file),
];

pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(AMPR_ENTRIES);
}
