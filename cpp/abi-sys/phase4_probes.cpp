#include "phase4_probes.hpp"

#include "abi_trampoline.hpp"
#include "tls_context.hpp"
#include "veh_guard.hpp"

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <cstring>
#include <iostream>
#include <vector>

namespace yotei::abi {
namespace {

// Emite una pagina ejecutable W^X con instrucciones x86-64 dadas (para pruebas VEH).
void* emit_exec_page(const std::vector<std::uint8_t>& code, std::string& out_error) {
    auto* mem = static_cast<std::uint8_t*>(
        VirtualAlloc(nullptr, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (mem == nullptr) {
        out_error = "VirtualAlloc fallo al emitir pagina de prueba VEH";
        return nullptr;
    }
    std::memcpy(mem, code.data(), code.size());
    DWORD old_protect = 0;
    if (VirtualProtect(mem, 4096, PAGE_EXECUTE_READ, &old_protect) == 0) {
        VirtualFree(mem, 0, MEM_RELEASE);
        out_error = "VirtualProtect fallo al emitir pagina de prueba VEH";
        return nullptr;
    }
    FlushInstructionCache(GetCurrentProcess(), mem, code.size());
    return mem;
}

void free_exec_page(void* ptr) {
    if (ptr != nullptr) {
        VirtualFree(ptr, 0, MEM_RELEASE);
    }
}

// Callback que dispara un fallo hardware no recuperable (escritura en 0x1000)
// para validar que `VehGuard::execute_guarded` retorna de forma determinista.
std::uint64_t __cdecl raw_access_violation_callback(void* /*user_ctx*/) {
    volatile std::uint64_t* bad = reinterpret_cast<volatile std::uint64_t*>(0x1000);
    *bad = 0xDEADBEEFULL;
    return 0;
}

// Callback que ejecuta la instruccion `mov rax, qword ptr fs:[0x28]; ret`
// emitida aparte: en Windows x64 `FS` tiene base 0, por lo que provoca AV en 0x28
// que el VEH emula contra `TlsContext` devolviendo el canario PS5.
std::uint64_t __cdecl fs_canary_callback(void* user_ctx) {
    using ThunkFn = std::uint64_t (*)();
    auto fn = reinterpret_cast<ThunkFn>(user_ctx);
    return fn();
}

// Callback de la sonda viva: invoca un thunk de slot `JMPREL` a traves del
// puente SysV de `AbiTrampolinePool` bajo proteccion VEH.
struct LiveThunkCtx {
    const AbiTrampolinePool* pool = nullptr;
    std::uint32_t slot_index = 0;
    std::uint64_t arg0 = 0;
};

std::uint64_t __cdecl live_thunk_callback(void* user_ctx) {
    auto* ctx = static_cast<LiveThunkCtx*>(user_ctx);
    if (ctx == nullptr || ctx->pool == nullptr) {
        return 0;
    }
    SysvCallArgs args{};
    args.rdi = ctx->arg0;
    const std::uint64_t addr = ctx->pool->slot_trampoline_addr(ctx->slot_index);
    return ctx->pool->call_sysv(reinterpret_cast<const void*>(addr), args);
}

} // namespace

std::uint64_t __cdecl jmprel_slot_bridge(std::uint32_t slot_index,
                                         const std::uint64_t* args6,
                                         void* user_ctx) {
    auto* ctx = static_cast<SlotBridgeContext*>(user_ctx);
    if (ctx == nullptr) {
        return 0;
    }

    // Modo sink sintetico (autotests ABI sin runtime Rust): devuelve
    // `slot_index * 1000000 + suma(args6[0..6])` para validar el paso de argumentos.
    if (ctx->runtime == nullptr) {
        std::uint64_t sum = slot_index * 1000000ULL;
        if (args6 != nullptr) {
            for (int i = 0; i < 6; ++i) {
                sum += args6[i];
            }
        }
        ctx->dispatch_count += 1;
        ctx->last_value = sum;
        return sum;
    }

    // Modo real: despacha la llamada al HleDispatcher de Rust por indice de slot.
    std::uint64_t value = 0;
    const YoteiStatus st = yotei_runtime_dispatch_jmprel_slot(
        ctx->runtime, slot_index, args6, args6 != nullptr ? 6 : 0, &value);
    if (st != YoteiStatus::Ok) {
        return 0;
    }
    ctx->dispatch_count += 1;
    ctx->last_value = value;
    return value;
}

bool run_phase4_abi_self_tests() {
    bool ok = true;

    // 1) AbiTrampolinePool: puente Win64 -> SysV con 8 argumentos (6 registros + 2 pila)
    //    y preservacion de RDI/RSI/XMM6..15, mas puente SysV -> Win64 por slot.
    {
        SlotBridgeContext bridge_ctx{};
        std::string err;
        constexpr std::uint32_t kSyntheticSlots = 8;
        AbiTrampolinePool pool;
        if (!pool.initialize(kSyntheticSlots, &jmprel_slot_bridge, &bridge_ctx, err)) {
            std::cerr << "[ERROR] AbiTrampolinePool::initialize: " << err << "\n";
            return false;
        }

        void* probe = AbiTrampolinePool::allocate_synthetic_sysv_sum8_probe(err);
        if (probe == nullptr) {
            std::cerr << "[ERROR] allocate_synthetic_sysv_sum8_probe: " << err << "\n";
            pool.shutdown();
            return false;
        }

        SysvCallArgs args{};
        args.rdi = 1;
        args.rsi = 2;
        args.rdx = 3;
        args.rcx = 4;
        args.r8 = 5;
        args.r9 = 6;
        args.stack6 = 7;
        args.stack7 = 8;

        const std::uint64_t sum1 = pool.call_sysv(probe, args);
        const std::uint64_t sum2 = pool.call_sysv(probe, args);
        if (sum1 != 36 || sum2 != 36) {
            std::cerr << "[ERROR] ABI Win64->SysV sum8 esperado 36, obtenido "
                      << sum1 << "/" << sum2 << "\n";
            ok = false;
        }

        // Thunk de slot 3: entra como SysV, empaqueta args6 y llama bridge Win64.
        SysvCallArgs slot_args{};
        slot_args.rdi = 10;
        slot_args.rsi = 20;
        slot_args.rdx = 30;
        slot_args.rcx = 40;
        slot_args.r8 = 50;
        slot_args.r9 = 60;
        const std::uint64_t slot_addr = pool.slot_trampoline_addr(3);
        const std::uint64_t bridged =
            pool.call_sysv(reinterpret_cast<const void*>(slot_addr), slot_args);
        const std::uint64_t expected = 3ULL * 1000000ULL + 10 + 20 + 30 + 40 + 50 + 60;
        if (slot_addr == 0 || bridged != expected || bridge_ctx.dispatch_count != 1) {
            std::cerr << "[ERROR] ABI SysV->Win64 slot thunk: esperado " << expected
                      << ", obtenido " << bridged << " (dispatch_count="
                      << bridge_ctx.dispatch_count << ")\n";
            ok = false;
        }

        if (ok) {
            std::cout << "ABI: Win64<->SysV OK (sum8=36, slot_thunk=0x" << std::hex
                      << slot_addr << std::dec << " -> " << bridged
                      << ", RDI/RSI/XMM6..15 preservados)\n";
        }

        AbiTrampolinePool::free_executable_probe(probe);
        pool.shutdown();
    }

    // 2) TlsContext (Variante II x86-64 ELF ABI) + 3) VehGuard (emulacion FS: y recuperacion).
    {
        std::string err;
        std::vector<std::uint8_t> init_data(92, 0);
        init_data[0] = 0x5A; // marca `.tdata` para verificar copia inicial
        TlsContext tls;
        if (!tls.initialize(init_data.data(), init_data.size(), 392, 16, err)) {
            std::cerr << "[ERROR] TlsContext::initialize: " << err << "\n";
            return false;
        }

        std::uint64_t canary = 0;
        std::uint64_t self_ptr = 0;
        std::uint64_t errno_val = 1;
        const bool tls_ok = tls.read_fs_u64(0x28, canary) &&
                            tls.read_fs_u64(0x00, self_ptr) &&
                            tls.read_fs_u64(0x30, errno_val) &&
                            canary == TlsContext::kDefaultStackCanary &&
                            self_ptr == tls.tcb_address() &&
                            errno_val == 0 &&
                            tls.tls_memsz() == 392 &&
                            tls.tls_start_address() != 0;
        if (!tls_ok) {
            std::cerr << "[ERROR] TlsContext: canario/TCB/TLS invalido\n";
            ok = false;
        }

        VehGuard guard;
        if (!guard.install(&tls, err)) {
            std::cerr << "[ERROR] VehGuard::install: " << err << "\n";
            tls.shutdown();
            return false;
        }

        // `mov rax, qword ptr fs:[0x28]; ret` -> AV en 0x28 emulado por el VEH.
        const std::vector<std::uint8_t> fs_canary_code = {
            0x64, 0x48, 0x8B, 0x04, 0x25, 0x28, 0x00, 0x00, 0x00, // mov rax, fs:[0x28]
            0xC3                                                   // ret
        };
        void* fs_page = emit_exec_page(fs_canary_code, err);
        if (fs_page == nullptr) {
            std::cerr << "[ERROR] emit_exec_page FS: " << err << "\n";
            guard.uninstall();
            tls.shutdown();
            return false;
        }

        std::uint64_t fs_result = 0;
        const bool fs_ok = guard.execute_guarded(&fs_canary_callback, fs_page, fs_result);
        if (!fs_ok || fs_result != TlsContext::kDefaultStackCanary ||
            guard.report().fs_emulated_count != 1 ||
            guard.report().last_fs_offset != 0x28) {
            std::cerr << "[ERROR] VehGuard FS: emulacion fallo (ok=" << fs_ok
                      << " result=0x" << std::hex << fs_result << std::dec
                      << " emulated=" << guard.report().fs_emulated_count << ")\n";
            ok = false;
        }

        const std::uint64_t emulated_fs_count = guard.report().fs_emulated_count;
        const std::uint64_t emulated_fs_offset = guard.report().last_fs_offset;

        // Fallo hardware no recuperable: ejecutar_guarded debe recuperar y retornar false.
        std::uint64_t fault_result = 0;
        guard.reset_report();
        const bool normal_return =
            guard.execute_guarded(&raw_access_violation_callback, nullptr, fault_result);
        if (normal_return || !guard.report().fault_recovered ||
            guard.report().recovered_count != 1 ||
            guard.report().fault_code != static_cast<std::uint32_t>(EXCEPTION_ACCESS_VIOLATION)) {
            std::cerr << "[ERROR] VehGuard recuperacion: normal=" << normal_return
                      << " recovered=" << guard.report().fault_recovered
                      << " code=0x" << std::hex << guard.report().fault_code << std::dec
                      << "\n";
            ok = false;
        }

        if (ok) {
            std::cout << "TLS: TCB=0x" << std::hex << tls.tcb_address()
                      << " tls_start=0x" << tls.tls_start_address()
                      << " fs:[0x28]=0x" << canary << std::dec
                      << " memsz=392 align=16 OK\n";
            std::cout << "VEH: emulado FS:[0x" << std::hex << emulated_fs_offset
                      << std::dec << "]=" << emulated_fs_count
                      << " y recuperacion AV=" << (guard.report().fault_recovered ? "OK" : "FALLO")
                      << " (rip=0x" << std::hex << guard.report().fault_rip << std::dec << ")\n";
        }

        free_exec_page(fs_page);
        guard.uninstall();
        tls.shutdown();
    }

    return ok;
}

bool run_boot_probe(YoteiRuntime* runtime, bool verbose) {
    if (runtime == nullptr) {
        std::cerr << "[ERROR] run_boot_probe: runtime nulo\n";
        return false;
    }

    // Asegura el mapeo virtual de eboot.bin (si main no lo hizo ya).
    std::uint32_t slot_count = 0;
    if (yotei_runtime_jmprel_slot_count(runtime, &slot_count) != YoteiStatus::Ok ||
        slot_count == 0) {
        YoteiMapReport map_report{};
        if (yotei_runtime_map_and_relocate_eboot(runtime, &map_report) != YoteiStatus::Ok) {
            std::cerr << "[ERROR] boot-probe: mapeo de eboot.bin fallo\n";
            return false;
        }
        if (yotei_runtime_jmprel_slot_count(runtime, &slot_count) != YoteiStatus::Ok) {
            std::cerr << "[ERROR] boot-probe: no se obtuvo la tabla de slots JMPREL\n";
            return false;
        }
    }
    std::cout << "--- Fase 4: sonda de arranque controlada (--boot-probe) ---\n";
    std::cout << "  JMPREL slots: " << slot_count << "\n";

    // 1) PT_TLS real de eboot.bin (392 B) -> TlsContext PS5.
    const std::uint8_t* tls_init_ptr = nullptr;
    std::size_t tls_init_len = 0;
    std::uint64_t tls_memsz = 0;
    std::uint64_t tls_align = 0;
    if (yotei_runtime_get_eboot_tls(
            runtime, &tls_init_ptr, &tls_init_len, &tls_memsz, &tls_align) != YoteiStatus::Ok) {
        std::cerr << "[ERROR] boot-probe: PT_TLS de eboot.bin no disponible\n";
        return false;
    }

    std::string err;
    TlsContext tls;
    if (!tls.initialize(tls_init_ptr, tls_init_len, tls_memsz, tls_align, err)) {
        std::cerr << "[ERROR] boot-probe: TlsContext::initialize: " << err << "\n";
        return false;
    }
    std::uint64_t canary = 0;
    const bool canary_ok = tls.read_fs_u64(0x28, canary) &&
                           canary == TlsContext::kDefaultStackCanary;
    std::cout << "  PT_TLS: filesz=" << tls_init_len << " memsz=" << tls_memsz
              << " align=" << tls_align << " tcb=0x" << std::hex << tls.tcb_address()
              << " fs:[0x28]=0x" << canary << std::dec << "\n";
    if (!canary_ok || tls_memsz != 392 || tls_init_len != 92) {
        std::cerr << "[ERROR] boot-probe: PT_TLS de eboot.bin inesperado\n";
        tls.shutdown();
        return false;
    }

    // 2) VEH acotado al hilo propietario.
    VehGuard guard;
    if (!guard.install(&tls, err)) {
        std::cerr << "[ERROR] boot-probe: VehGuard::install: " << err << "\n";
        tls.shutdown();
        return false;
    }

    // 3) Pool W^X con un thunk por slot JMPREL y parcheo en vivo de las 715 GOT.
    SlotBridgeContext bridge_ctx{};
    bridge_ctx.runtime = runtime;
    AbiTrampolinePool pool;
    if (!pool.initialize(slot_count, &jmprel_slot_bridge, &bridge_ctx, err)) {
        std::cerr << "[ERROR] boot-probe: AbiTrampolinePool::initialize: " << err << "\n";
        guard.uninstall();
        tls.shutdown();
        return false;
    }

    std::uint32_t patched = 0;
    for (std::uint32_t i = 0; i < slot_count; ++i) {
        const std::uint64_t thunk = pool.slot_trampoline_addr(i);
        if (thunk == 0) {
            continue;
        }
        std::uint64_t previous = 0;
        if (yotei_runtime_patch_jmprel_slot(runtime, i, thunk, &previous) == YoteiStatus::Ok) {
            patched += 1;
        }
    }
    std::cout << "  AbiTrampolinePool: " << patched << "/" << slot_count
              << " GOT JMPREL parcheadas con thunks W^X (";
    {
        std::string probe_err;
        void* probe = AbiTrampolinePool::allocate_synthetic_sysv_sum8_probe(probe_err);
        std::uint64_t abi_sum = 0;
        if (probe != nullptr) {
            SysvCallArgs a{};
            a.rdi = 1; a.rsi = 2; a.rdx = 3; a.rcx = 4; a.r8 = 5; a.r9 = 6;
            a.stack6 = 7; a.stack7 = 8;
            abi_sum = pool.call_sysv(probe, a);
            AbiTrampolinePool::free_executable_probe(probe);
        }
        std::cout << "sum8=" << abi_sum << ")\n";
        if (patched != slot_count || abi_sum != 36) {
            std::cerr << "[ERROR] boot-probe: parcheo vivo/ABI incompleto\n";
            pool.shutdown();
            guard.uninstall();
            tls.shutdown();
            return false;
        }
    }

    // 4) Despacho HLE acotado (max 64) y llamada viva a traves de los thunks.
    yotei_runtime_set_hle_call_limit(runtime, 64);

    // Slots 0 y 1 de eboot.bin: primeras llamadas a libc (`bzQExy189ZI#2#x`, `8G2LB+A3rzg#2#x`).
    auto call_slot = [&](std::uint32_t idx, std::uint64_t arg0) -> std::uint64_t {
        SysvCallArgs a{};
        a.rdi = arg0;
        const std::uint64_t addr = pool.slot_trampoline_addr(idx);
        return pool.call_sysv(reinterpret_cast<const void*>(addr), a);
    };

    std::uint64_t first_value = 0;
    {
        LiveThunkCtx live{&pool, 0, 0};
        const bool recovered_ok = guard.execute_guarded(&live_thunk_callback, &live, first_value);
        std::cout << "  Primer slot JMPREL (slot 0) bajo VEH: ok=" << (recovered_ok ? "si" : "no")
                  << " retorno=" << first_value << "\n";
    }

    // Busca un slot conocido con handler HLE implementado (p. ej. libkernel) y despachalo.
    std::uint32_t known_slot = 0;
    bool found_known = false;
    std::uint32_t implemented_slot = 0;
    bool found_implemented = false;
    for (std::uint32_t i = 0; i < slot_count; ++i) {
        YoteiJmprelSlot info{};
        if (yotei_runtime_jmprel_slot(runtime, i, &info) != YoteiStatus::Ok) {
            continue;
        }
        if (verbose && i < 8) {
            std::cout << "    slot[" << i << "] got=0x" << std::hex << info.got_absolute << std::dec
                      << " " << (info.module_utf8 ? info.module_utf8 : "?")
                      << "::" << (info.symbol_utf8 ? info.symbol_utf8 : "?")
                      << (info.known_in_hle ? " [HLE]" : "")
                      << (info.implemented_in_hle ? " [impl]" : "") << "\n";
        }
        if (!found_known && info.known_in_hle) {
            known_slot = i;
            found_known = true;
        }
        if (info.implemented_in_hle &&
            info.symbol_utf8 != nullptr &&
            std::strstr(info.symbol_utf8, "pO96TwzOm5E") != nullptr) {
            implemented_slot = i;
            found_implemented = true;
            break;
        }
    }

    std::uint64_t impl_value = 0;
    if (found_implemented) {
        impl_value = call_slot(implemented_slot, 0);
        std::cout << "  Slot HLE implementado [" << implemented_slot
                  << "] sceKernelGetDirectMemorySize -> " << impl_value << " bytes\n";
        if (impl_value != 12ULL * 1024 * 1024 * 1024) {
            std::cerr << "[ERROR] boot-probe: despacho HLE por thunk devolvio valor inesperado\n";
            pool.shutdown();
            guard.uninstall();
            tls.shutdown();
            return false;
        }
    } else if (found_known) {
        (void)call_slot(known_slot, 0);
    }

    // 5) Estadisticas del runtime tras los despachos vivos.
    YoteiBootProbeReport report{};
    if (yotei_runtime_boot_probe_stats(runtime, &report) != YoteiStatus::Ok) {
        std::cerr << "[ERROR] boot-probe: estadisticas no disponibles\n";
        pool.shutdown();
        guard.uninstall();
        tls.shutdown();
        return false;
    }
    std::cout << "  Entry point (e_entry): 0x" << std::hex << report.entry_point_absolute << std::dec
              << " (sin salto nativo; ejecucion acotada via thunks HLE)\n";
    std::cout << "  Despachos HLE vivos: " << report.hle_dispatches
              << " (traza=" << report.slot_trace_entries
              << ", limite_alcanzado=" << (report.hle_call_limit_reached ? "si" : "no")
              << ", bridge_calls=" << bridge_ctx.dispatch_count << ")\n";

    // 6) Diagnostico LLE de sce_module/libc.prx.
    YoteiLleDiagnostic libc{};
    const YoteiStatus libc_st =
        yotei_runtime_diagnose_module(runtime, "sce_module/libc.prx", &libc);
    if (libc_st == YoteiStatus::Ok) {
        std::cout << "  libc.prx LLE: PT_LOAD=" << libc.pt_load_count
                  << " e_entry=0x" << std::hex << libc.entry_point << std::dec
                  << " PT_TLS(filesz=" << libc.tls_filesz << ",memsz=" << libc.tls_memsz
                  << ",align=" << libc.tls_align << ")\n";
        std::cout << "    RELA=" << libc.rela_count << " (relative=" << libc.rela_relative
                  << ", glob_dat=" << libc.rela_glob_dat
                  << ", dtpmod64=" << libc.rela_tls_dtpmod
                  << ", other=" << libc.rela_other << ")"
                  << " JMPREL=" << libc.jmprel_count << "\n";
        std::cout << "    imports: indefinidos=" << libc.undefined_symbols
                  << " (libs=" << libc.import_libs << ", exports=" << libc.export_libs << ")"
                  << " cobertura HLE: conocidos=" << libc.imports_known_nids
                  << ", implementados=" << libc.imports_implemented_nids
                  << ", sin HLE=" << libc.imports_missing_nids << "\n";
    } else {
        std::cout << "  libc.prx LLE: no disponible (status " << static_cast<int>(libc_st) << ")\n";
    }

    if (report.hle_dispatches < 2 || bridge_ctx.dispatch_count < 2) {
        std::cerr << "[ERROR] boot-probe: no se registraron despachos HLE vivos suficientes\n";
        pool.shutdown();
        guard.uninstall();
        tls.shutdown();
        return false;
    }

    pool.shutdown();
    guard.uninstall();
    tls.shutdown();

    std::cout << "BOOT PROBE OK\n";
    return true;
}

} // namespace yotei::abi
