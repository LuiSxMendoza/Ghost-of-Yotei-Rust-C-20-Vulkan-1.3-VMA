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

struct EntryCallCtx {
    const AbiTrampolinePool* pool = nullptr;
    std::uint64_t entry_abs = 0;
    std::uint64_t entry_params = 0;
    std::uint64_t stack_top = 0;
};

std::uint64_t __cdecl entry_call_callback(void* user_ctx) {
    auto* ec = static_cast<EntryCallCtx*>(user_ctx);
    if (ec == nullptr || ec->pool == nullptr || ec->entry_abs == 0) {
        return 0;
    }
    SysvCallArgs a{};
    a.rdi = ec->entry_params; // RDI = puntero al bloque entryParams
    a.rsi = 0;                // RSI = 0 (reservado/aux)
    return ec->pool->call_sysv_on_stack(
        reinterpret_cast<const void*>(ec->entry_abs), a, ec->stack_top);
}

} // namespace

std::uint64_t __cdecl jmprel_slot_bridge(std::uint32_t slot_index,
                                         const std::uint64_t* args6,
                                         void* user_ctx,
                                         std::uint64_t guest_rsp) {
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

    // Si el despacho fue bloqueado por alcanzar `max_hle_calls` durante el salto
    // real a `e_entry`, solicitamos una parada controlada del VEH en el call-site
    // del invitado (direccion de retorno en `[guest_rsp]`), conservando los
    // registros SysV del invitado para el informe forense.
    if (ctx->stop_on_hle_limit) {
        bool limit_reached = false;
        if (yotei_runtime_hle_limit_reached(ctx->runtime, &limit_reached) == YoteiStatus::Ok &&
            limit_reached) {
            VehGuard* guard = VehGuard::current();
            if (guard != nullptr) {
                guard->set_pending_guest_context(args6, guest_rsp);
                std::uint64_t guest_return = 0;
                if (guest_rsp != 0) {
                    std::memcpy(&guest_return, reinterpret_cast<const void*>(guest_rsp),
                                sizeof(guest_return));
                }
                guard->request_hle_limit_stop(guest_return);
            }
        }
    }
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

        // Desplazamiento negativo real de `FS:` (Variante II x86-64 ELF ABI):
        // `mov rax, qword ptr fs:[rbx - 0x10]` con RBX=0 lee un slot dentro de
        // `.tdata/.tbss`, situado inmediatamente por debajo del TCB. En Windows x64
        // FS base = 0, por lo que el hardware provoca AV en 0xFFFFFFFFFFFFFFF0 y el
        // VEH debe decodificar el disp8 con signo (int8_t) y validarlo contra
        // `[tls_start .. TCB)`.
        const std::vector<std::uint8_t> fs_neg_wrapper = {
            0x53,                         // push rbx (RBX es callee-saved en Win64)
            0x48, 0x31, 0xDB,             // xor rbx, rbx
            0x64, 0x48, 0x8B, 0x43, 0xF0, // mov rax, qword ptr fs:[rbx - 0x10]
            0x5B,                         // pop rbx
            0xC3                          // ret
        };
        std::uint64_t neg_expected = 0xCAFEBABE11223344ULL;
        if (!tls.write_fs_u64(-0x10, neg_expected) ||
            !tls.read_fs_u64(-0x10, neg_expected)) {
            std::cerr << "[ERROR] TlsContext: no se pudo preparar fs:[-0x10]\n";
            ok = false;
        }
        void* fs_neg_page = emit_exec_page(fs_neg_wrapper, err);
        if (fs_neg_page == nullptr) {
            std::cerr << "[ERROR] emit_exec_page FS negativo: " << err << "\n";
            guard.uninstall();
            tls.shutdown();
            return false;
        }
        guard.reset_report();
        std::uint64_t fs_neg_result = 0;
        const bool fs_neg_ok = guard.execute_guarded(&fs_canary_callback, fs_neg_page, fs_neg_result);
        if (!fs_neg_ok || fs_neg_result != neg_expected ||
            guard.report().fs_emulated_tls_count != 1 ||
            guard.report().fs_emulated_tcb_count != 0 ||
            guard.report().last_fs_signed_offset != -0x10 ||
            guard.report().last_fs_offset != static_cast<std::uint64_t>(-0x10)) {
            std::cerr << "[ERROR] VehGuard FS negativo: ok=" << fs_neg_ok
                      << " result=0x" << std::hex << fs_neg_result << " esperado=0x" << neg_expected
                      << std::dec << " tls=" << guard.report().fs_emulated_tls_count
                      << " tcb=" << guard.report().fs_emulated_tcb_count
                      << " last_signed=" << guard.report().last_fs_signed_offset << "\n";
            ok = false;
        } else {
            std::cout << "FS:[-0x10] -> PT_TLS Variante II OK (tls_count="
                      << guard.report().fs_emulated_tls_count << ", tcb_count="
                      << guard.report().fs_emulated_tcb_count << ", valor=0x"
                      << std::hex << fs_neg_result << std::dec << ")\n";
        }
        free_exec_page(fs_neg_page);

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

        // `syscall` (0F 05) dentro de execute_guarded: en Windows x64 el opcode es
        // valido en user-mode y NO genera excepcion, por lo que lo armamos como
        // trampa `INT3` para detenernos de forma determinista justo antes de el.
        // El VEH debe reconocerlo explicitamente como VehStopReason::Syscall.
        const std::vector<std::uint8_t> syscall_code = {
            0x0F, 0x05, // syscall
            0xC3        // ret (no alcanzado)
        };
        void* syscall_page = emit_exec_page(syscall_code, err);
        if (syscall_page == nullptr) {
            std::cerr << "[ERROR] emit_exec_page syscall: " << err << "\n";
            guard.uninstall();
            tls.shutdown();
            return false;
        }
        guard.reset_report();
        std::string trap_err;
        if (!guard.arm_syscall_trap(reinterpret_cast<std::uint64_t>(syscall_page), trap_err)) {
            std::cerr << "[ERROR] arm_syscall_trap: " << trap_err << "\n";
            free_exec_page(syscall_page);
            guard.uninstall();
            tls.shutdown();
            return false;
        }
        std::uint64_t syscall_result = 0;
        const bool syscall_normal =
            guard.execute_guarded(&fs_canary_callback, syscall_page, syscall_result);
        if (syscall_normal || !guard.report().fault_recovered ||
            !guard.report().is_syscall ||
            guard.report().stop_reason != VehStopReason::Syscall) {
            std::cerr << "[ERROR] VehGuard syscall: normal=" << syscall_normal
                      << " recovered=" << guard.report().fault_recovered
                      << " is_syscall=" << guard.report().is_syscall
                      << " reason=" << static_cast<int>(guard.report().stop_reason) << "\n";
            ok = false;
        } else {
            std::cout << "VEH: syscall 0F 05 detectado y recuperado OK (rip_offset=0x"
                      << std::hex << guard.report().fault_rip_offset << std::dec << ")\n";
        }
        free_exec_page(syscall_page);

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
              << " (se ejecutara bajo VEH + TLS + thunks HLE)\n";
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

    // 5) Salto real controlado a `e_entry` (`base + 0x70`) bajo VEH + TLS + thunks.
    //    Volcamos antes los primeros 32 bytes de `DT_INIT` (`0x10`) y `e_entry` (`0x70`).
    const std::uint64_t base_abs = report.entry_point_absolute >= 0x70
                                       ? report.entry_point_absolute - 0x70
                                       : 0;
    guard.set_guest_base(base_abs);
    std::uint8_t init_bytes[32] = {};
    std::uint8_t entry_bytes[32] = {};
    std::size_t init_read = 0;
    std::size_t entry_read = 0;
    yotei_runtime_read_eboot_bytes(runtime, 0x10, init_bytes, sizeof(init_bytes), &init_read);
    yotei_runtime_read_eboot_bytes(runtime, 0x70, entry_bytes, sizeof(entry_bytes), &entry_read);
    auto hex_dump = [](const std::uint8_t* b, std::size_t n) {
        std::string s;
        static const char* kHex = "0123456789abcdef";
        for (std::size_t i = 0; i < n; ++i) {
            s.push_back(kHex[(b[i] >> 4) & 0xF]);
            s.push_back(kHex[b[i] & 0xF]);
            if (i + 1 < n) s.push_back(' ');
        }
        return s;
    };
    std::cout << "  DT_INIT (0x10) 32 B: " << hex_dump(init_bytes, init_read) << "\n";
    std::cout << "  e_entry (0x70) 32 B: " << hex_dump(entry_bytes, entry_read) << "\n";

    // Construimos el bloque `entryParams` que `_start` de PS5/FreeBSD espera en RDI:
    // en FreeBSD/PS5 el punto de entrada no recibe `argc` en RSI como SysV clasico;
    // recibe en RDI un puntero a un bloque `{ argc, argv, envp, auxv }` alineado a 16 B.
    // Layout: [0]=argc (1), [8]=argv ptr, [16]=envp ptr, [24]=auxv ptr (par 0,0).
    // Emitimos el bloque y las cadenas en una pagina RW; la pila invitada dedicada
    // (256 KiB + pagina de guarda) se aloca con VirtualAlloc.
    struct EntryParamsBlock {
        std::uint64_t argc;
        std::uint64_t argv;
        std::uint64_t envp;
        std::uint64_t auxv;
        char argv0[16];
        std::uint64_t argv_arr[2];
        std::uint64_t envp_arr[1];
        std::uint64_t auxv_arr[2];
    };
    auto* ep_page = static_cast<EntryParamsBlock*>(
        VirtualAlloc(nullptr, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (ep_page == nullptr) {
        std::cerr << "[ERROR] boot-probe: VirtualAlloc entryParams fallo\n";
        pool.shutdown();
        guard.uninstall();
        tls.shutdown();
        return false;
    }
    std::memset(ep_page, 0, sizeof(EntryParamsBlock));
    ep_page->argc = 1;
    std::memcpy(ep_page->argv0, "eboot.bin", 10); // incluye terminador NUL
    ep_page->argv_arr[0] = reinterpret_cast<std::uint64_t>(ep_page->argv0);
    ep_page->argv_arr[1] = 0;
    ep_page->envp_arr[0] = 0;
    ep_page->auxv_arr[0] = 0;
    ep_page->auxv_arr[1] = 0;
    ep_page->argv = reinterpret_cast<std::uint64_t>(ep_page->argv_arr);
    ep_page->envp = reinterpret_cast<std::uint64_t>(ep_page->envp_arr);
    ep_page->auxv = reinterpret_cast<std::uint64_t>(ep_page->auxv_arr);

    // Pila dedicada del invitado: 256 KiB (64 paginas) + 1 pagina de guarda inferior
    // (PAGE_NOACCESS) para detectar desbordamientos de pila dentro del VEH.
    constexpr std::size_t kGuestStackPages = 64;
    constexpr std::size_t kPageSize = 4096;
    const std::size_t stack_total = (kGuestStackPages + 1) * kPageSize;
    auto* stack_raw = static_cast<std::uint8_t*>(
        VirtualAlloc(nullptr, stack_total, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (stack_raw == nullptr) {
        std::cerr << "[ERROR] boot-probe: VirtualAlloc pila invitada fallo\n";
        VirtualFree(ep_page, 0, MEM_RELEASE);
        pool.shutdown();
        guard.uninstall();
        tls.shutdown();
        return false;
    }
    DWORD old_guard = 0;
    VirtualProtect(stack_raw, kPageSize, PAGE_NOACCESS, &old_guard);
    // Extremo alto de la pila invitada alineado a 16 B: el thunk empuja los dos
    // argumentos de pila SysV (16 B) y ejecuta `call`, de modo que `e_entry` entra
    // con RSP % 16 == 8 como exige la ABI System V AMD64.
    std::uint64_t stack_top = reinterpret_cast<std::uint64_t>(stack_raw + stack_total);
    stack_top &= ~static_cast<std::uint64_t>(0xF);

    // Contexto para invocar `e_entry` con RDI=&entryParams, RSI=0 y pila dedicada.
    EntryCallCtx entry_ctx{&pool, report.entry_point_absolute,
                           reinterpret_cast<std::uint64_t>(ep_page), stack_top};
    // Callback Win64 que cambia a la pila invitada y salta a `e_entry` con ABI SysV
    // (RDI=&entryParams, RSI=0). Usamos el puente `call_sysv_on_stack` del pool para
    // respetar la convencion SysV sobre la pila dedicada.
    bridge_ctx.stop_on_hle_limit = true;
    yotei_runtime_set_hle_call_limit(runtime, 64);
    guard.reset_report();
    guard.set_guest_base(base_abs);

    std::uint64_t entry_ret = 0;
    const bool entry_returned =
        guard.execute_guarded(&entry_call_callback, &entry_ctx, entry_ret);

    std::cout << "  Salto real a e_entry bajo VEH: "
              << (entry_returned ? "retorno normal" : "parada recuperada") << "\n";

    // Traza HLE completa en orden (indice, slot, modulo, NID, nombre, RDI/RSI, valor).
    std::uint32_t trace_count = 0;
    yotei_runtime_slot_trace_count(runtime, &trace_count);
    std::cout << "  Traza HLE (" << trace_count << " entradas):\n";
    for (std::uint32_t i = 0; i < trace_count; ++i) {
        YoteiSlotTraceEntry te{};
        if (yotei_runtime_slot_trace_entry(runtime, i, &te) == YoteiStatus::Ok) {
            std::cout << "    [" << i << "] slot=" << te.slot_index
                      << " " << te.module_utf8 << "::" << te.nid_utf8
                      << " name=" << (te.symbol_utf8[0] ? te.symbol_utf8 : "(fallback)")
                      << " rdi=0x" << std::hex << te.rdi << " rsi=0x" << te.rsi << std::dec
                      << " -> 0x" << std::hex << te.value << std::dec
                      << (te.used_fallback ? " [fallback]" : "") << "\n";
        }
    }

    const VehFaultReport& fr = guard.report();
    std::cout << "  FS: emuladas=" << fr.fs_emulated_count
              << " (TCB positivos=" << fr.fs_emulated_tcb_count
              << ", PT_TLS negativos=" << fr.fs_emulated_tls_count << ")\n";
    std::cout << "  Punto de detencion: motivo=" << static_cast<int>(fr.stop_reason)
              << " code=0x" << std::hex << fr.fault_code
              << " rip=0x" << fr.fault_rip
              << " offset=0x" << fr.fault_rip_offset
              << " addr=0x" << fr.fault_address
              << " is_syscall=" << (fr.is_syscall ? "si" : "no") << std::dec << "\n";
    std::cout << "    bytes RIP: " << hex_dump(fr.instruction_bytes, fr.instruction_bytes_valid)
              << "\n";
    std::cout << "    RAX=0x" << std::hex << fr.rax << " RDI=0x" << fr.rdi
              << " RSI=0x" << fr.rsi << " RDX=0x" << fr.rdx
              << " RCX=0x" << fr.rcx << " R8=0x" << fr.r8
              << " R9=0x" << fr.r9 << " RSP=0x" << fr.rsp << std::dec << "\n";

    // Clasificacion forense del punto de parada respecto a la imagen mapeada:
    // si el RIP cae en un `PT_LOAD` y que segmento es, y si la direccion fallida
    // (en AV) cae dentro del span reservado o fuera de el.
    std::uint32_t seg_count = 0;
    std::uint64_t seg_span = 0;
    if (yotei_runtime_load_segment_count(runtime, &seg_count, &seg_span) == YoteiStatus::Ok) {
        const std::uint64_t rip_vaddr =
            (base_abs != 0 && fr.fault_rip >= base_abs) ? (fr.fault_rip - base_abs) : 0;
        const std::uint64_t addr_vaddr =
            (base_abs != 0 && fr.fault_address >= base_abs) ? (fr.fault_address - base_abs) : 0;
        std::cout << "    Imagen: base=0x" << std::hex << base_abs
                  << " span_reservado=0x" << seg_span << std::dec
                  << " segmentos=" << seg_count << "\n";
        for (std::uint32_t i = 0; i < seg_count; ++i) {
            YoteiLoadSegment seg{};
            if (yotei_runtime_load_segment(runtime, i, &seg) != YoteiStatus::Ok) {
                continue;
            }
            const bool rip_in = rip_vaddr >= seg.vaddr && rip_vaddr < seg.vaddr + seg.memsz;
            const bool addr_in = fr.fault_address != 0 &&
                                addr_vaddr >= seg.vaddr && addr_vaddr < seg.vaddr + seg.memsz;
            std::cout << "      PT_LOAD[" << seg.index << "] vaddr=0x" << std::hex
                      << seg.vaddr << " memsz=0x" << seg.memsz
                      << " flags=R" << ((seg.flags & 4) ? "1" : "0")
                      << "W" << ((seg.flags & 2) ? "1" : "0")
                      << "X" << ((seg.flags & 1) ? "1" : "0")
                      << std::dec << (rip_in ? "  <- RIP" : "")
                      << (addr_in ? "  <- DIRECCION FALLIDA" : "") << "\n";
        }
        if (fr.fault_address != 0) {
            const bool addr_in_image =
                fr.fault_address >= base_abs && fr.fault_address < base_abs + seg_span;
            std::cout << "    Direccion fallida " << (addr_in_image ? "DENTRO" : "FUERA")
                      << " del span reservado de la imagen (offset=0x" << std::hex
                      << addr_vaddr << ")" << std::dec << "\n";
        }
    }

    // Diagnostico Fase 5 segun motivo de parada.
    if (fr.is_syscall) {
        std::cout << "  Fase 5: se requiere emulacion HLE de syscalls PS5/FreeBSD"
                     " (tabla sysvec) para continuar desde el primer `syscall`.\n";
    } else if (fr.stop_reason == VehStopReason::HleCallLimit) {
        std::cout << "  Fase 5: ampliar cobertura HLE (70 NIDs pendientes de libc.prx) y"
                     " ejecutar mas alla del limite de 64 llamadas HLE.\n";
    } else if (fr.stop_reason == VehStopReason::Fault) {
        if (fr.fault_address == 0) {
            std::cout << "  Fase 5: el invitado desreferencia direccion nula en offset 0x" << std::hex
                      << fr.fault_rip_offset << std::dec
                      << " (RAX=0x" << std::hex << fr.rax << std::dec
                      << "); causa probable: un fallback HLE sin implementar devolvio 0."
                         " Ampliar cobertura HLE (70 NIDs pendientes de libc.prx) y"
                         " emulacion de syscalls PS5/FreeBSD.\n";
        } else {
            std::cout << "  Fase 5: resolver el primer fallo en offset 0x" << std::hex
                      << fr.fault_rip_offset << std::dec
                      << " (direccion fallida 0x" << std::hex << fr.fault_address << std::dec
                      << "; instruccion no soportada / acceso FS o GS fuera de rango).\n";
        }
    } else if (entry_returned) {
        std::cout << "  Fase 5: e_entry retorno normalmente (retorno=0x" << std::hex
                  << entry_ret << std::dec << "); continuar con DT_INIT y libc.prx.\n";
    }

    VirtualFree(stack_raw, 0, MEM_RELEASE);
    VirtualFree(ep_page, 0, MEM_RELEASE);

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
