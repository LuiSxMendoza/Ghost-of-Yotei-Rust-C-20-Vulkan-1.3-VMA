//! Stubs HLE para `libkernel` (109 NIDs importados en `eboot.bin`).
//!
//! Incluye los servicios basicos de memoria directa (`sceKernelGetDirectMemorySize`,
//! `sceKernelAllocateDirectMemory`, `sceKernelMapNamedDirectMemory`,
//! `sceKernelBatchMap2`), sincronizacion (`sceKernelCreateSema`,
//! `sceKernelCreateEqueue`, `scePthread*`), temporizacion (`sceKernelGetProcessTime`,
//! `sceKernelUsleep`, `sceKernelNanosleep`) y E/S basica, junto con los NIDs aun no
//! resueltos por SHA-1 protegidos con stub seguro `0`.

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};

const MODULE: &str = "libkernel";

fn hle_get_direct_memory_size(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.direct_memory_total_bytes
}

fn hle_alloc_handle(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.alloc_handle()
}

fn hle_pthread_equal(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    if args.len() >= 2 {
        u64::from(args[0] == args[1])
    } else {
        0
    }
}

const fn implemented_entry(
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

const fn stub_entry(nid: &'static str) -> HleStubEntry {
    HleStubEntry {
        module: MODULE,
        nid,
        symbol_name: "",
        implemented: false,
        handler: stub_return_zero,
    }
}

/// Los 109 NIDs reales de `libkernel` importados por `eboot.bin`.
pub const KERNEL_ENTRIES: &[HleStubEntry] = &[
    implemented_entry("F8bUHwAG284", "scePthreadMutexattrInit", stub_return_zero),
    stub_entry("iMp8QpE+XO4"),
    implemented_entry("cmo1RIYva9o", "scePthreadMutexInit", stub_return_zero),
    implemented_entry("smWEktiyyG0", "scePthreadMutexattrDestroy", stub_return_zero),
    implemented_entry("6ULAa0fq4jA", "scePthreadRwlockInit", stub_return_zero),
    stub_entry("BB+kb08Tl9A"),
    stub_entry("mqdNorrB+gI"),
    stub_entry("+L98PIbGttk"),
    implemented_entry("Ox9i0c7L5w0", "scePthreadRwlockRdlock", stub_return_zero),
    stub_entry("n1-v6FgU7MQ"),
    stub_entry("tU5e3f9gSiU"),
    implemented_entry("pO96TwzOm5E", "sceKernelGetDirectMemorySize", hle_get_direct_memory_size),
    implemented_entry("rTXw65xmLIA", "sceKernelAllocateDirectMemory", stub_return_zero),
    stub_entry("NH6xARDOVv8"),
    stub_entry("2Of0f+3mhhE"),
    implemented_entry("9UK1vLZQft4", "scePthreadMutexLock", stub_return_zero),
    implemented_entry("tn3VlD0hG60", "scePthreadMutexUnlock", stub_return_zero),
    stub_entry("1-LFLmRFxxM"),
    implemented_entry("naInUjYt3so", "sceKernelRmdir", stub_return_zero),
    stub_entry("AUXVxWeJU-A"),
    implemented_entry("2Tb92quprl0", "scePthreadCondInit", stub_return_zero),
    implemented_entry("UK2Tl2DWUns", "sceKernelClose", stub_return_zero),
    stub_entry("kDh-NfxgMtE"),
    stub_entry("JGgj7Uvrl+A"),
    implemented_entry("WKAXJ4XBPQ4", "scePthreadCondWait", stub_return_zero),
    stub_entry("g+PZd2hiacg"),
    implemented_entry("1G3lF1Gg1k8", "sceKernelOpen", hle_alloc_handle),
    stub_entry("kBwCPsYX-m4"),
    implemented_entry("j2AIqSqJP0w", "sceKernelGetdents", stub_return_zero),
    stub_entry("oib76F-12fk"),
    implemented_entry("Cg4srZ6TKbU", "sceKernelRead", stub_return_zero),
    implemented_entry("4wSze92BhLI", "sceKernelWrite", stub_return_zero),
    stub_entry("52NcYU9+lEo"),
    implemented_entry("eV9wAD2riIA", "sceKernelStat", stub_return_zero),
    implemented_entry("9BcDykPmo1I", "__error", stub_return_zero),
    stub_entry("B+vc2AO2Zrc"),
    implemented_entry("1jfXLRVzisc", "sceKernelUsleep", stub_return_zero),
    implemented_entry("4czppHBiriw", "sceKernelSignalSema", stub_return_zero),
    implemented_entry("Zxa0VhQVTsk", "sceKernelWaitSema", stub_return_zero),
    implemented_entry("188x57JYp0g", "sceKernelCreateSema", hle_alloc_handle),
    stub_entry("2SKEx6bSq-4"),
    implemented_entry("vSMAm3cxYTY", "sceKernelMprotect", stub_return_zero),
    implemented_entry("MBuItvba6z8", "sceKernelReleaseDirectMemory", stub_return_zero),
    implemented_entry("D0OdFMjp46I", "sceKernelCreateEqueue", hle_alloc_handle),
    implemented_entry("fzyMKs9kim0", "sceKernelWaitEqueue", stub_return_zero),
    stub_entry("4R6-OvI2cEA"),
    implemented_entry("F6e0kwo4cnk", "sceKernelTriggerUserEvent", stub_return_zero),
    implemented_entry("LJDwdSNTnDg", "sceKernelDeleteUserEvent", stub_return_zero),
    stub_entry("L-Q3LEjIbgA"),
    implemented_entry("kBJzF8x4SyE", "sceKernelBatchMap2", stub_return_zero),
    implemented_entry("nsYoNRywwNg", "scePthreadAttrInit", stub_return_zero),
    implemented_entry("x1X76arYMxU", "scePthreadAttrGet", stub_return_zero),
    implemented_entry("UTXzJbWhhTE", "scePthreadAttrSetstacksize", stub_return_zero),
    implemented_entry("62KCwEMmzcM", "scePthreadAttrDestroy", stub_return_zero),
    implemented_entry("W0Hpm2X0uPE", "scePthreadSetprio", stub_return_zero),
    stub_entry("1j3S3n-tTW4"),
    implemented_entry("f7uOxY9mM1U", "__stack_chk_guard", stub_return_zero),
    implemented_entry("Ou3iL1abvng", "__stack_chk_fail", stub_return_zero),
    stub_entry("onNY9Byn-W8"),
    stub_entry("1FGvU0i9saQ"),
    stub_entry("m5-2bsNfv7s"),
    implemented_entry("waPcxYiR3WA", "scePthreadCondattrDestroy", stub_return_zero),
    implemented_entry("DzES9hQF4f4", "scePthreadAttrSetschedparam", stub_return_zero),
    stub_entry("-Wreprtu0Qs"),
    stub_entry("6UgtwV+0zb4"),
    stub_entry("-2IRUCO--PM"),
    stub_entry("WT-5NKy42fw"),
    stub_entry("gEpBkcwxUjw"),
    stub_entry("i3HWvW35jao"),
    stub_entry("w5fcCG+t31g"),
    stub_entry("eYAh2vlCY-U"),
    stub_entry("QzB4O+bJQyA"),
    stub_entry("VB-BtuIW8Xc"),
    stub_entry("C+Khtbbx2g8"),
    stub_entry("WvEu7yl3Ivg"),
    stub_entry("ApkYaHb8Sek"),
    stub_entry("eE4Szl8sil8"),
    stub_entry("qvMUCyyaCSI"),
    stub_entry("ASoW5WE-UPo"),
    stub_entry("rqwFKI4PAiM"),
    implemented_entry("4J2sUJmuHZQ", "sceKernelGetProcessTime", stub_return_zero),
    implemented_entry("ejekcaNQNq0", "sceKernelGettimeofday", stub_return_zero),
    implemented_entry("QvsZxomvUHs", "sceKernelNanosleep", stub_return_zero),
    implemented_entry("eXbUSpEaTsA", "scePthreadAttrSetinheritsched", stub_return_zero),
    implemented_entry("3qxgM4ezETA", "scePthreadAttrSetaffinity", stub_return_zero),
    stub_entry("aI+OeCz8xrQ"),
    implemented_entry("3PtV6p3QNX4", "scePthreadEqual", hle_pthread_equal),
    implemented_entry("1tKyG7RlMJo", "scePthreadGetprio", stub_return_zero),
    implemented_entry("bt3CTBKmGyI", "scePthreadSetaffinity", stub_return_zero),
    implemented_entry("rcrVFJsQWRY", "scePthreadGetaffinity", stub_return_zero),
    implemented_entry("NcaWUxfMNIQ", "sceKernelMapNamedDirectMemory", stub_return_zero),
    implemented_entry("rVjRvHJ0X6c", "sceKernelVirtualQuery", stub_return_zero),
    implemented_entry("cQke9UuBQOk", "sceKernelMunmap", stub_return_zero),
    stub_entry("EI-5-jlq2dE"),
    stub_entry("Ru36fiTtJzA"),
    implemented_entry("3kg7rT0NQIs", "scePthreadExit", stub_return_zero),
    implemented_entry("upoVrzMHFeE", "scePthreadMutexTrylock", stub_return_zero),
    implemented_entry("R1Jvn8bSCW8", "sceKernelDeleteSema", stub_return_zero),
    stub_entry("HgX7+AORI58"),
    stub_entry("2pOuoWoCxdk"),
    stub_entry("5TgME6AYty4"),
    implemented_entry("IafI2PxcPnQ", "scePthreadMutexTimedlock", stub_return_zero),
    implemented_entry("BmMjYxmew1w", "scePthreadCondTimedwait", stub_return_zero),
    stub_entry("KOF-oJbQVvc"),
    implemented_entry("fTx66l5iWIA", "sceKernelFsync", stub_return_zero),
    stub_entry("nu4a0-arQis"),
    stub_entry("vYU8P9Td2Zo"),
    stub_entry("XQ8C8y+de+E"),
    implemented_entry("vNe1w4diLCs", "__tls_get_addr", stub_return_zero),
];

/// Registra los 109 NIDs de `libkernel` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(KERNEL_ENTRIES);
}
