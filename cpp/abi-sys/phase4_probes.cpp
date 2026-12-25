#include "phase4_probes.hpp"

#include "abi_trampoline.hpp"
#include "guest_threads.hpp"
#include "sysvec.hpp"
#include "tls_context.hpp"
#include "veh_guard.hpp"
#include "audio/atrac9_host_decoder.hpp"
#include "media/mft_video_decoder.hpp"

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <iostream>
#include <mutex>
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
    std::uint64_t libc_dt_init_abs = 0;
};

std::uint64_t __cdecl entry_call_callback(void* user_ctx) {
    auto* ec = static_cast<EntryCallCtx*>(user_ctx);
    if (ec == nullptr || ec->pool == nullptr || ec->entry_abs == 0) {
        return 0;
    }
    if (ec->libc_dt_init_abs != 0) {
        // Inicializar libc.prx LLE (mspace global en .bss, .preinit_array y .ctors)
        // antes de saltar a e_entry para que fopen()/malloc() esten disponibles.
        SysvCallArgs init_args{};
        (void)ec->pool->call_sysv_on_stack(
            reinterpret_cast<const void*>(ec->libc_dt_init_abs), init_args, ec->stack_top);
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
        ctx->dispatch_count.fetch_add(1, std::memory_order_relaxed);
        ctx->last_value.store(sum, std::memory_order_relaxed);
        return sum;
    }

    // Modo real: despacha la llamada al HleDispatcher de Rust por indice de slot.
    // Incluimos hasta 6 argumentos de pila SysV (`[guest_rsp+8]` .. `[guest_rsp+48]`)
    // para llamadas con >6 argumentos como `sceAmprAprCommandBufferReadFile` y los emisores
    // PM4 de `libSceAgc` (`wr23dPKyWc0`, `WmAc2MEj6Io`, `-RnpfpxIhec`).
    std::uint64_t full_args[12] = {};
    std::size_t arg_count = 0;
    if (args6 != nullptr) {
        for (int i = 0; i < 6; ++i) {
            full_args[i] = args6[i];
        }
        arg_count = 6;
        if (guest_rsp != 0) {
            for (int s = 0; s < 6; ++s) {
                std::memcpy(&full_args[6 + s],
                            reinterpret_cast<const void*>(guest_rsp + 8ULL * (s + 1)),
                            sizeof(std::uint64_t));
            }
            arg_count = 12;
        }
    }
    std::uint64_t value = 0;
    const YoteiStatus st = yotei_runtime_dispatch_jmprel_slot(
        ctx->runtime, slot_index, full_args, arg_count, &value);
    if (st != YoteiStatus::Ok) {
        return 0;
    }
    ctx->dispatch_count.fetch_add(1, std::memory_order_relaxed);
    ctx->last_value.store(value, std::memory_order_relaxed);

    // Si el despacho fue detenido por alcanzar `max_hle_calls`, bucle sin progreso
    // o timeout cooperativo (`stop_requested`), propagamos la parada a todos los hilos
    // y detenemos el hilo actual de forma controlada en su call-site invitado.
    if (ctx->stop_on_hle_limit.load(std::memory_order_acquire)) {
        bool limit_reached = false;
        if (yotei_runtime_hle_limit_reached(ctx->runtime, &limit_reached) == YoteiStatus::Ok &&
            limit_reached) {
            if (ctx->thread_manager != nullptr) {
                ctx->thread_manager->request_stop();
            }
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

std::uint64_t __cdecl libc_jmprel_slot_bridge(std::uint32_t slot_index,
                                              const std::uint64_t* args6,
                                              void* user_ctx,
                                              std::uint64_t guest_rsp) {
    auto* ctx = static_cast<SlotBridgeContext*>(user_ctx);
    if (ctx == nullptr || ctx->runtime == nullptr) {
        return 0;
    }
    std::uint64_t value = 0;
    const YoteiStatus st = yotei_runtime_dispatch_libc_jmprel_slot(
        ctx->runtime, slot_index, args6, args6 != nullptr ? 6 : 0, &value);
    if (st != YoteiStatus::Ok) {
        return 0;
    }
    ctx->dispatch_count.fetch_add(1, std::memory_order_relaxed);
    ctx->last_value.store(value, std::memory_order_relaxed);

    if (ctx->stop_on_hle_limit.load(std::memory_order_acquire)) {
        bool limit_reached = false;
        if (yotei_runtime_hle_limit_reached(ctx->runtime, &limit_reached) == YoteiStatus::Ok &&
            limit_reached) {
            if (ctx->thread_manager != nullptr) {
                ctx->thread_manager->request_stop();
            }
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

        // 3) Fase 5: DTV multimodulo en fs:[0x08] (`dtv[0]=gen`, `dtv[1]=eboot`, `dtv[2]=libc.prx`).
        {
            std::uint8_t libc_tdata[16] = {};
            constexpr std::uint64_t kLibcTlsMagic = 0x1122334455667788ULL;
            std::memcpy(libc_tdata, &kLibcTlsMagic, sizeof(kLibcTlsMagic));
            std::string dtv_err;
            const bool mod_ok = tls.add_tls_module(2, libc_tdata, sizeof(libc_tdata), 1128, 16, dtv_err);
            std::uint64_t fs_dtv_ptr = 0;
            const bool read_dtv_ok = tls.read_fs_u64(0x08, fs_dtv_ptr);
            const std::uint64_t dtv_gen = tls.dtv_generation();
            const std::uint64_t dtv1 = tls.dtv_entry(1);
            const std::uint64_t dtv2 = tls.dtv_entry(2);
            std::uint64_t mod2_word = 0;
            if (dtv2 != 0) {
                std::memcpy(&mod2_word, reinterpret_cast<const void*>(dtv2), sizeof(mod2_word));
            }
            if (!mod_ok || !read_dtv_ok || fs_dtv_ptr != tls.dtv_address() ||
                dtv_gen != 2 || dtv1 != tls.tls_start_address() ||
                dtv2 == 0 || dtv2 != tls.module_tls_start(2) ||
                mod2_word != kLibcTlsMagic || tls.module_count() != 2) {
                std::cerr << "[ERROR] DTV multimodulo: mod_ok=" << mod_ok
                          << " gen=" << dtv_gen << " dtv1=0x" << std::hex << dtv1
                          << " dtv2=0x" << dtv2 << " word=0x" << mod2_word << std::dec << "\n";
                ok = false;
            } else {
                std::cout << "DTV: multimodulo OK (gen=" << dtv_gen
                          << ", dtv[1]=0x" << std::hex << dtv1
                          << ", dtv[2]=0x" << dtv2 << std::dec << ", modulos=" << tls.module_count() << ")\n";
            }
        }

        // 4) Fase 5: tabla `sysvec` sobre trampa `syscall` (`mov eax, 20; syscall; ret`).
        {
            const std::vector<std::uint8_t> getpid_code = {
                0xB8, 0x14, 0x00, 0x00, 0x00, // mov eax, 20 (SYS_getpid)
                0x0F, 0x05,                   // syscall
                0xC3                          // ret
            };
            void* sysvec_page = emit_exec_page(getpid_code, err);
            if (sysvec_page == nullptr) {
                std::cerr << "[ERROR] emit_exec_page sysvec: " << err << "\n";
                ok = false;
            } else {
                SysvecState sv;
                sv.fs_base = tls.tcb_address();
                std::string sv_trap_err;
                const std::uint64_t sc_addr = reinterpret_cast<std::uint64_t>(sysvec_page) + 5;
                if (!guard.arm_syscall_trap(sc_addr, sv_trap_err)) {
                    std::cerr << "[ERROR] arm_syscall_trap sysvec: " << sv_trap_err << "\n";
                    ok = false;
                } else {
                    guard.reset_report();
                    guard.set_syscall_dispatcher(&dispatch_ps5_sysvec, &sv);
                    std::uint64_t sv_ret = 0;
                    const bool sv_ok = guard.execute_guarded(&fs_canary_callback, sysvec_page, sv_ret);
                    guard.set_syscall_dispatcher(nullptr, nullptr);

                    // Pruebas directas del resto de entradas clave de la tabla `sysvec`.
                    std::uint64_t ret_v = 0;
                    bool carry = false;
                    std::int64_t ts[2] = {0, 0};
                    SyscallRegs clk{};
                    clk.num = ps5_syscall::kClockGettime;
                    clk.args[0] = 1;
                    clk.args[1] = reinterpret_cast<std::uint64_t>(ts);
                    const bool clk_ok = dispatch_ps5_sysvec(clk, ret_v, carry, &sv) && !carry && ret_v == 0;

                    std::uint64_t tid_out = 0;
                    SyscallRegs thr{};
                    thr.num = ps5_syscall::kThrSelf;
                    thr.args[0] = reinterpret_cast<std::uint64_t>(&tid_out);
                    const bool thr_ok = dispatch_ps5_sysvec(thr, ret_v, carry, &sv) && !carry && tid_out == sv.tid;

                    std::uint64_t fs_out = 0;
                    SyscallRegs sa{};
                    sa.num = ps5_syscall::kSysarch;
                    sa.args[0] = 128; // AMD64_GET_FSBASE
                    sa.args[1] = reinterpret_cast<std::uint64_t>(&fs_out);
                    const bool sa_ok = dispatch_ps5_sysvec(sa, ret_v, carry, &sv) && !carry && fs_out == tls.tcb_address();

                    SyscallRegs mm{};
                    mm.num = ps5_syscall::kMmap;
                    mm.args[1] = 4096;
                    mm.args[2] = 0x3; // PROT_READ | PROT_WRITE
                    std::uint64_t mapped_ptr = 0;
                    const bool mm_ok = dispatch_ps5_sysvec(mm, mapped_ptr, carry, &sv) && !carry && mapped_ptr != 0;
                    SyscallRegs mu{};
                    mu.num = ps5_syscall::kMunmap;
                    mu.args[0] = mapped_ptr;
                    mu.args[1] = 4096;
                    const bool mu_ok = mm_ok && dispatch_ps5_sysvec(mu, ret_v, carry, &sv) && !carry && ret_v == 0;

                    if (!sv_ok || sv_ret != sv.pid || guard.report().syscalls_emulated != 1 ||
                        !clk_ok || !thr_ok || !sa_ok || !mm_ok || !mu_ok) {
                        std::cerr << "[ERROR] sysvec autotest: sv_ok=" << sv_ok
                                  << " pid=0x" << std::hex << sv_ret << std::dec
                                  << " emul=" << guard.report().syscalls_emulated
                                  << " clk=" << clk_ok << " thr=" << thr_ok
                                  << " sa=" << sa_ok << " mmap=" << mm_ok << " munmap=" << mu_ok << "\n";
                        ok = false;
                    } else {
                        std::cout << "SYSVEC: getpid=0x" << std::hex << sv_ret << std::dec
                                  << " + clock_gettime/thr_self/sysarch/mmap/munmap OK (known="
                                  << sv.known_syscalls << ")\n";
                    }
                }
                free_exec_page(sysvec_page);
            }
        }

        // Fase 25: Autotest determinista de `int 0x41` (ignorado como no-op PS5 retail)
        // y `int 0x42` (NO ignorado -> `VehStopReason::Fault`).
        {
            const std::vector<std::uint8_t> int41_code = {
                0xCD, 0x41,                   // int 0x41 (SCE_BREAK / __builtin_debugtrap)
                0xB8, 0x2A, 0x00, 0x00, 0x00, // mov eax, 42
                0xC3                          // ret
            };
            const std::vector<std::uint8_t> int42_code = {
                0xB0, 0xF6, // mov al, 0xf6
                0xCD, 0x42, // int 0x42 (overflow fatal NCA -> debe fallar)
                0xC3        // ret
            };
            void* p41 = emit_exec_page(int41_code, err);
            void* p42 = emit_exec_page(int42_code, err);
            if (p41 == nullptr || p42 == nullptr) {
                std::cerr << "[ERROR] emit_exec_page int41/int42: " << err << "\n";
                ok = false;
            } else {
                guard.clear_guest_code_ranges();
                guard.add_guest_code_range(reinterpret_cast<std::uint64_t>(p41), 4096);
                guard.add_guest_code_range(reinterpret_cast<std::uint64_t>(p42), 4096);
                guard.reset_report();
                std::uint64_t r41 = 0;
                const bool ok41 = guard.execute_guarded(&fs_canary_callback, p41, r41);
                const std::uint64_t traps41 = guard.report().debug_traps_ignored;
                guard.reset_report();
                std::uint64_t r42 = 0;
                const bool ok42 = guard.execute_guarded(&fs_canary_callback, p42, r42);
                const auto rep42 = guard.report();
                guard.clear_guest_code_ranges();
                if (!ok41 || r41 != 42 || traps41 != 1 ||
                    ok42 || rep42.stop_reason != VehStopReason::Fault ||
                    rep42.fault_code != 0xC0000005u || rep42.fault_address != ~0ULL) {
                    std::cerr << "[ERROR] int41/int42 autotest: ok41=" << ok41
                              << " r41=" << r41 << " traps41=" << traps41
                              << " ok42=" << ok42 << " stop42=" << static_cast<int>(rep42.stop_reason)
                              << " code42=0x" << std::hex << rep42.fault_code
                              << " addr42=0x" << rep42.fault_address << std::dec << "\n";
                    ok = false;
                } else {
                    std::cout << "INT41/INT42: int41_noop=OK (ret=42, traps=1) | int42_fault=OK\n";
                }
            }
            if (p41 != nullptr) free_exec_page(p41);
            if (p42 != nullptr) free_exec_page(p42);
        }

        free_exec_page(fs_page);
        guard.uninstall();
        tls.shutdown();
    }

    // 4) Fase 7: Autotest determinista multihilo Win32 con >=2 hilos SysV invitados:
    //    valida VEH unico por proceso con estado thread_local, aislamiento TLS/DTV
    //    (`fs:[0x28]`, `fs:[-0x10]`, `dtv[2]`), exclusion mutua real via thunks y
    //    apagado cooperativo con `join()` antes de liberar memoria (anti-UAF).
    {
        struct MtBridgeState {
            std::mutex mtx;
            std::atomic<std::uint64_t> locks{0};
            std::atomic<std::uint64_t> unlocks{0};
        };
        auto mt_bridge = [](std::uint32_t slot_index,
                            const std::uint64_t* /*args6*/,
                            void* user_ctx,
                            std::uint64_t /*guest_rsp*/) -> std::uint64_t {
            auto* st = static_cast<MtBridgeState*>(user_ctx);
            if (st == nullptr) return 0;
            if (slot_index == 0) {
                st->mtx.lock();
                st->locks.fetch_add(1, std::memory_order_relaxed);
            } else if (slot_index == 1) {
                st->unlocks.fetch_add(1, std::memory_order_relaxed);
                st->mtx.unlock();
            }
            return 0;
        };

        struct MtWorkerArg {
            std::uint64_t worker_id = 0;
            std::uint64_t shared_counter_ptr = 0;
            std::uint64_t lock_thunk_addr = 0;
            std::uint64_t unlock_thunk_addr = 0;
            std::uint64_t iterations = 0;
            std::uint64_t out_canary = 0;
            std::uint64_t out_dtv_mod2 = 0;
            std::uint64_t out_tls_neg10 = 0;
        };

        // Construye una rutina SysV AMD64 que ejercita FS: positivo, FS: negativo,
        // DTV multimodulo y exclusion mutua real sobre un contador compartido.
        std::vector<std::uint8_t> code;
        auto emit = [&](std::initializer_list<std::uint8_t> bytes) {
            code.insert(code.end(), bytes.begin(), bytes.end());
        };
        // Prologo (5 pushes => RSP alineado a 16 B antes de cada `call`)
        emit({0x53, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57}); // push rbx, r12..r15
        emit({0x48, 0x89, 0xFB});                                     // mov rbx, rdi
        emit({0x64, 0x48, 0x8B, 0x04, 0x25, 0x28, 0x00, 0x00, 0x00}); // mov rax, fs:[0x28]
        emit({0x48, 0x89, 0x43, 0x28});                               // mov [rbx+0x28], rax
        emit({0x48, 0x8B, 0x03});                                     // mov rax, [rbx]
        emit({0x64, 0x48, 0x89, 0x04, 0x25, 0xF0, 0xFF, 0xFF, 0xFF}); // mov fs:[-0x10], rax
        emit({0x64, 0x48, 0x8B, 0x04, 0x25, 0x08, 0x00, 0x00, 0x00}); // mov rax, fs:[0x08]
        emit({0x48, 0x8B, 0x40, 0x10});                               // mov rax, [rax+0x10] (dtv[2])
        emit({0x48, 0x89, 0x43, 0x30});                               // mov [rbx+0x30], rax
        emit({0x4C, 0x8B, 0x63, 0x08});                               // mov r12, [rbx+0x08]
        emit({0x4C, 0x8B, 0x6B, 0x10});                               // mov r13, [rbx+0x10]
        emit({0x4C, 0x8B, 0x73, 0x18});                               // mov r14, [rbx+0x18]
        emit({0x4C, 0x8B, 0x7B, 0x20});                               // mov r15, [rbx+0x20]

        const std::size_t loop_start = code.size();
        emit({0x4D, 0x85, 0xFF});                                     // test r15, r15
        emit({0x74, 0x00});                                           // jz loop_done (parcheado)
        const std::size_t jz_disp_pos = code.size() - 1;
        emit({0x48, 0x89, 0xDF});                                     // mov rdi, rbx
        emit({0x41, 0xFF, 0xD5});                                     // call r13 (lock)
        emit({0x49, 0x8B, 0x04, 0x24});                               // mov rax, [r12]
        emit({0x48, 0xFF, 0xC0});                                     // inc rax
        emit({0x49, 0x89, 0x04, 0x24});                               // mov [r12], rax
        emit({0x48, 0x89, 0xDF});                                     // mov rdi, rbx
        emit({0x41, 0xFF, 0xD6});                                     // call r14 (unlock)
        emit({0x49, 0xFF, 0xCF});                                     // dec r15
        const std::int8_t back_rel =
            static_cast<std::int8_t>(static_cast<std::intptr_t>(loop_start) -
                                     static_cast<std::intptr_t>(code.size() + 2));
        emit({0xEB, static_cast<std::uint8_t>(back_rel)});            // jmp loop_start
        const std::size_t loop_done = code.size();
        code[jz_disp_pos] = static_cast<std::uint8_t>(loop_done - (jz_disp_pos + 1));

        emit({0x64, 0x48, 0x8B, 0x04, 0x25, 0xF0, 0xFF, 0xFF, 0xFF}); // mov rax, fs:[-0x10]
        emit({0x48, 0x89, 0x43, 0x38});                               // mov [rbx+0x38], rax
        emit({0x48, 0x8B, 0x03});                                     // mov rax, [rbx]
        emit({0x48, 0x69, 0xC0, 0xE8, 0x03, 0x00, 0x00});             // imul rax, rax, 1000
        emit({0x48, 0x83, 0xC0, 0x2A});                               // add rax, 42
        emit({0x41, 0x5F, 0x41, 0x5E, 0x41, 0x5D, 0x41, 0x5C, 0x5B}); // pop r15..r12, rbx
        emit({0xC3});                                                 // ret

        std::string err;
        void* worker_code = emit_exec_page(code, err);
        if (worker_code == nullptr) {
            std::cerr << "[ERROR] Autotest multihilo: " << err << "\n";
            return false;
        }

        std::vector<std::uint8_t> mod1_init(92, 0x11);
        std::vector<std::uint8_t> mod2_init(32, 0x22);
        TlsContext master_tls;
        if (!master_tls.initialize(mod1_init.data(), mod1_init.size(), 392, 16, err) ||
            !master_tls.add_tls_module(2, mod2_init.data(), mod2_init.size(), 128, 16, err)) {
            std::cerr << "[ERROR] Autotest multihilo TLS maestro: " << err << "\n";
            free_exec_page(worker_code);
            master_tls.shutdown();
            return false;
        }

        VehGuard mt_guard;
        if (!mt_guard.install(&master_tls, err)) {
            std::cerr << "[ERROR] Autotest multihilo VehGuard: " << err << "\n";
            free_exec_page(worker_code);
            master_tls.shutdown();
            return false;
        }

        MtBridgeState bridge_state{};
        AbiTrampolinePool mt_pool;
        if (!mt_pool.initialize(2, mt_bridge, &bridge_state, err)) {
            std::cerr << "[ERROR] Autotest multihilo AbiTrampolinePool: " << err << "\n";
            mt_guard.uninstall();
            free_exec_page(worker_code);
            master_tls.shutdown();
            return false;
        }

        GuestThreadManager mgr;
        if (!mgr.initialize(&master_tls, &mt_guard, &mt_pool, 8)) {
            std::cerr << "[ERROR] Autotest multihilo GuestThreadManager::initialize\n";
            mt_pool.shutdown();
            mt_guard.uninstall();
            free_exec_page(worker_code);
            master_tls.shutdown();
            return false;
        }

        constexpr std::uint64_t kItersPerThread = 200;
        std::uint64_t shared_counter = 0;
        MtWorkerArg arg1{};
        arg1.worker_id = 1;
        arg1.shared_counter_ptr = reinterpret_cast<std::uint64_t>(&shared_counter);
        arg1.lock_thunk_addr = mt_pool.slot_trampoline_addr(0);
        arg1.unlock_thunk_addr = mt_pool.slot_trampoline_addr(1);
        arg1.iterations = kItersPerThread;

        MtWorkerArg arg2 = arg1;
        arg2.worker_id = 2;

        const auto entry_addr = reinterpret_cast<std::uint64_t>(worker_code);
        const bool s1 = mgr.spawn_thread(0x7001, entry_addr, reinterpret_cast<std::uint64_t>(&arg1),
                                         0, "mt_self_1", err);
        const bool s2 = mgr.spawn_thread(0x7002, entry_addr, reinterpret_cast<std::uint64_t>(&arg2),
                                         0, "mt_self_2", err);
        std::uint64_t ret1 = 0;
        std::uint64_t ret2 = 0;
        const bool j1 = s1 && mgr.join_thread(0x7001, ret1);
        const bool j2 = s2 && mgr.join_thread(0x7002, ret2);

        // Apagado cooperativo estricto antes de liberar pool/VEH/TLS/codigo.
        mgr.shutdown_and_join_all(3000);
        const GuestThreadStats mt_stats = mgr.stats();
        const bool mt_ok =
            s1 && s2 && j1 && j2 &&
            ret1 == 1042 && ret2 == 2042 &&
            arg1.out_canary == TlsContext::kDefaultStackCanary &&
            arg2.out_canary == TlsContext::kDefaultStackCanary &&
            arg1.out_tls_neg10 == 1 && arg2.out_tls_neg10 == 2 &&
            arg1.out_dtv_mod2 != 0 && arg2.out_dtv_mod2 != 0 &&
            arg1.out_dtv_mod2 != arg2.out_dtv_mod2 &&
            arg1.out_dtv_mod2 != master_tls.dtv_entry(2) &&
            shared_counter == (kItersPerThread * 2) &&
            mt_stats.faulted == 0;
        if (!mt_ok) {
            std::cerr << "[ERROR] Autotest multihilo Fase 7 fallo: s=" << s1 << "/" << s2
                      << " j=" << j1 << "/" << j2 << " ret=" << ret1 << "/" << ret2
                      << " tls_neg10=" << arg1.out_tls_neg10 << "/" << arg2.out_tls_neg10
                      << " dtv2=0x" << std::hex << arg1.out_dtv_mod2 << "/0x" << arg2.out_dtv_mod2
                      << std::dec << " counter=" << shared_counter
                      << " faulted=" << mt_stats.faulted << "\n";
            ok = false;
        } else {
            std::cout << "MT: Win32 GuestThreads OK (2 hilos SysV, TLS/DTV aislados, mutex counter="
                      << shared_counter << "/" << (kItersPerThread * 2)
                      << ", fs_emul=" << mt_stats.total_fs_emulated
                      << ", ret=" << ret1 << "/" << ret2 << ")\n";
        }

        // 5) Fase 25: Autotest determinista del parche `fs:[0] -> gs:[0x1480 + idx*8]`
        //    en hilo principal y 2 trabajadores concurrentes con 0 excepciones VEH.
        {
            const std::vector<std::uint8_t> fs_zero_fn = {
                0x66, 0x66, 0x66, 0x64, 0x48, 0x8B, 0x04, 0x25, 0x00, 0x00, 0x00, 0x00,
                0xC3,
            };
            void* fs0_page = emit_exec_page(fs_zero_fn, err);
            if (fs0_page == nullptr) {
                std::cerr << "[ERROR] Autotest Fase 25 emit_exec_page fallo: " << err << "\n";
                ok = false;
            } else {
                const std::size_t patched = mt_guard.patch_fs_zero_loads(
                    reinterpret_cast<std::uint64_t>(fs0_page), fs_zero_fn.size());
                mt_guard.reset_report();
                std::uint64_t main_tcb_ret = 0;
                const bool main_ok = mt_guard.execute_guarded(&fs_canary_callback, fs0_page, main_tcb_ret);
                const std::uint64_t main_fs = mt_guard.report().fs_emulated_count;

                TlsContext t1;
                TlsContext t2;
                std::string t_err;
                const bool c1 = master_tls.clone_for_thread(0x7101, t1, t_err);
                const bool c2 = master_tls.clone_for_thread(0x7102, t2, t_err);
                std::uint64_t r1 = 0;
                std::uint64_t r2 = 0;
                VehFaultReport rep1{};
                VehFaultReport rep2{};
                const bool w1 = c1 && mt_guard.execute_guarded_on_thread(&t1, 0x7101, &fs_canary_callback, fs0_page, r1, rep1);
                const bool w2 = c2 && mt_guard.execute_guarded_on_thread(&t2, 0x7102, &fs_canary_callback, fs0_page, r2, rep2);

                const bool fs0_ok =
                    patched == 1 && main_ok && main_tcb_ret == master_tls.tcb_address() && main_fs == 0 &&
                    w1 && w2 && r1 == t1.tcb_address() && r2 == t2.tcb_address() &&
                    r1 != r2 && r1 != main_tcb_ret &&
                    rep1.fs_emulated_count == 0 && rep2.fs_emulated_count == 0;
                if (!fs0_ok) {
                    std::cerr << "[ERROR] Autotest Fase 25 GS-TLS fallo: patched=" << patched
                              << " main_ok=" << main_ok << " main_fs=" << main_fs
                              << " w=" << w1 << "/" << w2
                              << " w_fs=" << rep1.fs_emulated_count << "/" << rep2.fs_emulated_count << "\n";
                    ok = false;
                } else {
                    std::cout << "TLS-GS: patch fs:[0] -> gs:[TEB+TLS] OK (patched=" << patched
                              << ", main/w1/w2 TCB aislados, veh_fs=0)\n";
                }
                t1.shutdown();
                t2.shutdown();
                free_exec_page(fs0_page);
            }
        }

        mt_pool.shutdown();
        mt_guard.uninstall();
        free_exec_page(worker_code);
        master_tls.shutdown();
    }

    return ok;
}

bool run_boot_probe(YoteiRuntime* runtime,
                    bool verbose,
                    bool lle_libc,
                    std::uint64_t max_hle_calls,
                    bool enable_threads,
                    std::uint64_t timeout_ms,
                    std::uint64_t target_flips,
                    const BootWindowHooks* window_hooks) {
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
    std::cout << "--- Fase 9: sonda de arranque controlada (--boot-probe"
              << (lle_libc ? " --lle-libc" : "")
              << (enable_threads ? " --threads" : " --no-threads")
              << ", max_hle_calls=" << max_hle_calls
              << ", timeout_ms=" << timeout_ms
              << ", target_flips=" << target_flips << ") ---\n";
    std::cout << "  JMPREL slots eboot.bin: " << slot_count << "\n";

    // 1) PT_TLS real de eboot.bin (392 B, module_id = 1) -> TlsContext PS5 + DTV multimodulo.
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
    // Sincronizamos el bloque TLS del modulo 1 (`eboot.bin`) en la DTV HLE de Rust.
    yotei_runtime_register_tls_module(runtime, 1, tls.tls_start_address(), tls_memsz);

    std::uint64_t canary = 0;
    const bool canary_ok = tls.read_fs_u64(0x28, canary) &&
                           canary == TlsContext::kDefaultStackCanary;
    std::cout << "  PT_TLS eboot (mod=1): filesz=" << tls_init_len << " memsz=" << tls_memsz
              << " align=" << tls_align << " tcb=0x" << std::hex << tls.tcb_address()
              << " dtv=0x" << tls.dtv_address()
              << " fs:[0x28]=0x" << canary << std::dec << "\n";
    if (!canary_ok || tls_memsz != 392 || tls_init_len != 92) {
        std::cerr << "[ERROR] boot-probe: PT_TLS de eboot.bin inesperado\n";
        tls.shutdown();
        return false;
    }

    // 1.b) Si `--lle-libc` esta activo: cargar y relocalizar `sce_module/libc.prx`
    //      (module_id = 2, 3 entradas `R_X86_64_DTPMOD64`), enlazar sus exports hacia
    //      la GOT/relocs de eboot.bin y registrar su PT_TLS (1128 B) en `dtv[2]`.
    YoteiLleLoadReport lle_report{};
    if (lle_libc) {
        if (yotei_runtime_load_lle_libc(runtime, &lle_report) != YoteiStatus::Ok) {
            std::cerr << "[ERROR] boot-probe --lle-libc: fallo carga LLE de sce_module/libc.prx\n";
            tls.shutdown();
            return false;
        }
        const std::uint8_t* libc_tls_ptr = nullptr;
        std::size_t libc_tls_len = 0;
        std::uint64_t libc_tls_memsz = 0;
        std::uint64_t libc_tls_align = 0;
        if (yotei_runtime_get_libc_tls(
                runtime, &libc_tls_ptr, &libc_tls_len, &libc_tls_memsz, &libc_tls_align) != YoteiStatus::Ok) {
            std::cerr << "[ERROR] boot-probe --lle-libc: PT_TLS de libc.prx no disponible\n";
            tls.shutdown();
            return false;
        }
        if (!tls.add_tls_module(lle_report.module_id, libc_tls_ptr, libc_tls_len,
                                libc_tls_memsz, libc_tls_align, err)) {
            std::cerr << "[ERROR] boot-probe --lle-libc: TlsContext::add_tls_module: " << err << "\n";
            tls.shutdown();
            return false;
        }
        yotei_runtime_register_tls_module(
            runtime, lle_report.module_id, tls.module_tls_start(lle_report.module_id), libc_tls_memsz);

        std::cout << "  LLE libc.prx (mod=" << lle_report.module_id << "): base=0x" << std::hex
                  << lle_report.mapped_base << " dt_init=0x" << lle_report.dt_init_absolute
                  << " dtv[2]=0x" << tls.dtv_entry(2) << std::dec
                  << " PT_TLS(" << libc_tls_len << "/" << libc_tls_memsz << " B)\n";
        std::cout << "    RELA: rel=" << lle_report.rela_relative_applied
                  << " glob=" << lle_report.rela_glob_dat_applied
                  << " dtpmod64=" << lle_report.rela_tls_dtpmod_applied
                  << " | exports=" << lle_report.exported_symbols
                  << " | eboot GOT enlazados=" << lle_report.jmprel_linked_eboot
                  << " (faltantes=" << lle_report.jmprel_missing_eboot
                  << ", data_relocs=" << lle_report.data_relocs_linked_eboot
                  << ") | libc JMPREL=" << lle_report.libc_jmprel_count << "\n";
    }

    // 2) VEH acotado al hilo propietario.
    VehGuard guard;
    if (!guard.install(&tls, err)) {
        std::cerr << "[ERROR] boot-probe: VehGuard::install: " << err << "\n";
        tls.shutdown();
        return false;
    }

    // 3) Pool W^X con un thunk por slot JMPREL de eboot.bin y parcheo vivo de las GOT
    //    no enlazadas directamente a exports LLE de libc.prx.
    SlotBridgeContext bridge_ctx{};
    bridge_ctx.runtime = runtime;
    AbiTrampolinePool pool;
    if (!pool.initialize(slot_count, &jmprel_slot_bridge, &bridge_ctx, err)) {
        std::cerr << "[ERROR] boot-probe: AbiTrampolinePool::initialize: " << err << "\n";
        guard.uninstall();
        tls.shutdown();
        return false;
    }

    SlotBridgeContext libc_bridge_ctx{};
    libc_bridge_ctx.runtime = runtime;
    AbiTrampolinePool libc_pool;
    auto cleanup_pools = [&]() {
        libc_pool.shutdown();
        pool.shutdown();
        guard.uninstall();
        tls.shutdown();
    };

    std::uint32_t patched = 0;
    std::uint32_t lle_slots = 0;
    for (std::uint32_t i = 0; i < slot_count; ++i) {
        bool is_lle = false;
        if (lle_libc &&
            yotei_runtime_is_slot_lle_linked(runtime, i, &is_lle) == YoteiStatus::Ok &&
            is_lle) {
            // Este slot de eboot.bin ya apunta directamente a un export real de libc.prx.
            lle_slots += 1;
            continue;
        }
        const std::uint64_t thunk = pool.slot_trampoline_addr(i);
        if (thunk == 0) {
            continue;
        }
        std::uint64_t previous = 0;
        if (yotei_runtime_patch_jmprel_slot(runtime, i, thunk, &previous) == YoteiStatus::Ok) {
            patched += 1;
        }
    }
    std::cout << "  AbiTrampolinePool eboot: " << patched << " HLE + " << lle_slots
              << " LLE = " << (patched + lle_slots) << "/" << slot_count << " GOT JMPREL (";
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
        if ((patched + lle_slots) != slot_count || abi_sum != 36) {
            std::cerr << "[ERROR] boot-probe: parcheo vivo/ABI incompleto\n";
            cleanup_pools();
            return false;
        }
    }

    // 3.b) En modo `--lle-libc`, crear segundo pool W^X para los 114 slots JMPREL
    //      propios de `libc.prx` (`libkernel`, `libSceLibcInternalExt`, `libSceSysmodule`).
    if (lle_libc) {
        std::uint32_t libc_slot_count = 0;
        if (yotei_runtime_libc_jmprel_slot_count(runtime, &libc_slot_count) != YoteiStatus::Ok ||
            libc_slot_count == 0) {
            std::cerr << "[ERROR] boot-probe --lle-libc: tabla JMPREL de libc.prx vacia\n";
            cleanup_pools();
            return false;
        }
        if (!libc_pool.initialize(libc_slot_count, &libc_jmprel_slot_bridge, &libc_bridge_ctx, err)) {
            std::cerr << "[ERROR] boot-probe --lle-libc: libc_pool.initialize: " << err << "\n";
            cleanup_pools();
            return false;
        }
        std::uint32_t libc_patched = 0;
        for (std::uint32_t i = 0; i < libc_slot_count; ++i) {
            const std::uint64_t thunk = libc_pool.slot_trampoline_addr(i);
            std::uint64_t prev = 0;
            if (thunk != 0 &&
                yotei_runtime_patch_libc_jmprel_slot(runtime, i, thunk, &prev) == YoteiStatus::Ok) {
                libc_patched += 1;
            }
        }
        std::cout << "  AbiTrampolinePool libc.prx: " << libc_patched << "/" << libc_slot_count
                  << " GOT JMPREL parcheadas con thunks W^X\n";
        if (libc_patched != libc_slot_count) {
            std::cerr << "[ERROR] boot-probe --lle-libc: parcheo JMPREL de libc.prx incompleto\n";
            cleanup_pools();
            return false;
        }
    }

    // 4) Despacho HLE acotado y llamada viva de verificacion a traves de los thunks.
    yotei_runtime_set_hle_call_limit(runtime, 64);

    auto call_slot = [&](std::uint32_t idx, std::uint64_t arg0) -> std::uint64_t {
        SysvCallArgs a{};
        a.rdi = arg0;
        const std::uint64_t addr = pool.slot_trampoline_addr(idx);
        return pool.call_sysv(reinterpret_cast<const void*>(addr), a);
    };

    // Elegimos el primer slot no-LLE para la verificacion rapida del thunk bajo VEH.
    std::uint32_t first_hle_slot = 0;
    if (lle_libc) {
        for (std::uint32_t i = 0; i < slot_count; ++i) {
            bool is_lle = false;
            if (yotei_runtime_is_slot_lle_linked(runtime, i, &is_lle) == YoteiStatus::Ok && !is_lle) {
                first_hle_slot = i;
                break;
            }
        }
    }
    std::uint64_t first_value = 0;
    {
        LiveThunkCtx live{&pool, first_hle_slot, 0};
        const bool recovered_ok = guard.execute_guarded(&live_thunk_callback, &live, first_value);
        std::cout << "  Primer slot JMPREL HLE (slot " << first_hle_slot << ") bajo VEH: ok="
                  << (recovered_ok ? "si" : "no") << " retorno=" << first_value << "\n";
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
            cleanup_pools();
            return false;
        }
    } else if (found_known) {
        (void)call_slot(known_slot, 0);
    }

    // 5) Estadisticas del runtime tras los despachos vivos.
    YoteiBootProbeReport report{};
    if (yotei_runtime_boot_probe_stats(runtime, &report) != YoteiStatus::Ok) {
        std::cerr << "[ERROR] boot-probe: estadisticas no disponibles\n";
        cleanup_pools();
        return false;
    }
    std::cout << "  Entry point (e_entry): 0x" << std::hex << report.entry_point_absolute << std::dec
              << " (se ejecutara bajo VEH + TLS + thunks HLE)\n";
    std::cout << "  Despachos HLE vivos: " << report.hle_dispatches
              << " (traza=" << report.slot_trace_entries
              << ", limite_alcanzado=" << (report.hle_call_limit_reached ? "si" : "no")
              << ", bridge_calls=" << bridge_ctx.dispatch_count.load(std::memory_order_relaxed) << ")\n";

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
        cleanup_pools();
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

    // Pila dedicada del invitado: 4 MiB (1024 paginas, acorde al hilo principal de PS5,
    // donde funciones del motor como 0xb50714 reservan marcos > 384 KiB) + 1 pagina de guarda
    // inferior (PAGE_NOACCESS) para detectar desbordamientos de pila.
    constexpr std::size_t kGuestStackPages = 1024;
    constexpr std::size_t kPageSize = 4096;
    const std::size_t stack_total = (kGuestStackPages + 1) * kPageSize;
    auto* stack_raw = static_cast<std::uint8_t*>(
        VirtualAlloc(nullptr, stack_total, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (stack_raw == nullptr) {
        std::cerr << "[ERROR] boot-probe: VirtualAlloc pila invitada fallo\n";
        VirtualFree(ep_page, 0, MEM_RELEASE);
        cleanup_pools();
        return false;
    }
    DWORD old_guard = 0;
    VirtualProtect(stack_raw, kPageSize, PAGE_NOACCESS, &old_guard);
    const std::uint64_t main_stack_rw_base =
        reinterpret_cast<std::uint64_t>(stack_raw) + kPageSize;
    const std::size_t main_stack_rw_bytes = kGuestStackPages * kPageSize;
    yotei_guest_range_register_rw(main_stack_rw_base, main_stack_rw_bytes);
    // Extremo alto de la pila invitada alineado a 16 B: el thunk empuja los dos
    // argumentos de pila SysV (16 B) y ejecuta `call`, de modo que `e_entry` entra
    // con RSP % 16 == 8 como exige la ABI System V AMD64.
    std::uint64_t stack_top = reinterpret_cast<std::uint64_t>(stack_raw + stack_total);
    stack_top &= ~static_cast<std::uint64_t>(0xF);

    // Contexto para invocar `libc.prx` DT_INIT (si LLE) y luego `e_entry` con
    // RDI=&entryParams, RSI=0 y pila dedicada.
    EntryCallCtx entry_ctx{&pool, report.entry_point_absolute,
                           reinterpret_cast<std::uint64_t>(ep_page), stack_top,
                           lle_libc ? lle_report.dt_init_absolute : 0};
    // Fase 5: escanear todos los sitios `syscall` (`0F 05`) en segmentos ejecutables
    // de eboot.bin (y de libc.prx si `--lle-libc`), armar trampas `INT3` y activar
    // el despachador `sysvec` PS5/FreeBSD en `VehGuard`.
    SysvecState sysvec_state{};
    sysvec_state.fs_base = tls.tcb_address();
    auto arm_module_syscalls = [&](bool use_libc, const char* label) {
        std::uint32_t count = 0;
        if (yotei_runtime_collect_syscall_sites(runtime, use_libc, nullptr, 0, &count) != YoteiStatus::Ok ||
            count == 0) {
            return;
        }
        std::vector<std::uint64_t> addrs(count, 0);
        std::uint32_t actual = 0;
        if (yotei_runtime_collect_syscall_sites(runtime, use_libc, addrs.data(), count, &actual) != YoteiStatus::Ok) {
            return;
        }
        std::uint32_t armed = 0;
        std::string trap_err;
        for (std::uint32_t i = 0; i < actual && i < count; ++i) {
            if (guard.arm_syscall_trap(addrs[i], trap_err)) {
                armed += 1;
            }
        }
        std::cout << "  Trampas `syscall` (0F 05) en " << label << ": " << armed << "/" << actual
                  << " armadas (primera=0x" << std::hex << addrs[0] << std::dec << ")\n";
    };
    arm_module_syscalls(false, "eboot.bin");
    if (lle_libc) {
        arm_module_syscalls(true, "libc.prx");
    }
    guard.set_syscall_dispatcher(&dispatch_ps5_sysvec, &sysvec_state);

    // Callback Win64 que cambia a la pila invitada y salta a `e_entry` con ABI SysV
    // (RDI=&entryParams, RSI=0). En Fase 7 conectamos GuestThreadManager y los hooks
    // FFI por hilo (`current_tid`, `current_errno`, `current_dtv`, `spawn`, `join`,
    // `detach`, `exit_thread`) y el apagado cooperativo anti-UAF.
    auto stop_notify_rust = [](void* ctx) {
        if (ctx != nullptr) {
            yotei_runtime_request_stop(static_cast<YoteiRuntime*>(ctx));
        }
    };
    auto stop_query_rust = [](void* ctx) -> bool {
        if (ctx == nullptr) return false;
        bool stopped = false;
        return yotei_runtime_is_stop_requested(static_cast<YoteiRuntime*>(ctx), &stopped) ==
                   YoteiStatus::Ok &&
               stopped;
    };
    auto hook_current_tid = [](void* /*ctx*/) -> std::uint64_t {
        return VehGuard::current_guest_tid();
    };
    auto hook_current_errno = [](void* /*ctx*/) -> std::uint64_t {
        return VehGuard::current_errno_address();
    };
    auto hook_current_dtv = [](std::uint64_t module_id, void* /*ctx*/) -> std::uint64_t {
        return VehGuard::current_dtv_entry(module_id);
    };
    auto hook_exit_thread = [](std::uint64_t retval, void* /*ctx*/) {
        VehGuard* g = VehGuard::current();
        if (g != nullptr) {
            g->request_thread_exit(retval);
        }
    };

    GuestThreadManager thread_mgr;
    thread_mgr.initialize(&tls, &guard, &pool, GuestThreadManager::kDefaultMaxThreads,
                          stop_notify_rust, stop_query_rust, runtime);

    YoteiThreadHooks thread_hooks{};
    thread_hooks.spawn_fn = &GuestThreadManager::ffi_spawn_callback;
    thread_hooks.join_fn = &GuestThreadManager::ffi_join_callback;
    thread_hooks.detach_fn = &GuestThreadManager::ffi_detach_callback;
    thread_hooks.current_tid_fn = hook_current_tid;
    thread_hooks.current_errno_fn = hook_current_errno;
    thread_hooks.current_dtv_fn = hook_current_dtv;
    thread_hooks.exit_thread_fn = hook_exit_thread;
    thread_hooks.call_sysv_fn = &GuestThreadManager::ffi_call_sysv_callback;
    thread_hooks.user_ctx = &thread_mgr;
    yotei_runtime_set_thread_hooks(runtime, &thread_hooks, enable_threads);

    // Fase 10: registrar decodificador nativo Windows Media Foundation MFT para `libSceVideodec2`.
    yotei::media::MftVideoDecoderManager mft_mgr;
    YoteiVideodec2Hooks vd2_hooks{};
    vd2_hooks.create_fn = &yotei::media::MftVideoDecoderManager::ffi_create;
    vd2_hooks.destroy_fn = &yotei::media::MftVideoDecoderManager::ffi_destroy;
    vd2_hooks.reset_fn = &yotei::media::MftVideoDecoderManager::ffi_reset;
    vd2_hooks.decode_fn = &yotei::media::MftVideoDecoderManager::ffi_decode;
    vd2_hooks.user_ctx = &mft_mgr;
    yotei_runtime_set_videodec2_hooks(runtime, &vd2_hooks);

    // Fase 13: registrar decodificador nativo LibAtrac9 (MIT) para `libSceAjm`.
    yotei::audio::Atrac9HostDecoderManager at9_mgr;
    YoteiAjmAt9Hooks at9_hooks{};
    at9_hooks.create_fn = &yotei::audio::Atrac9HostDecoderManager::ffi_create;
    at9_hooks.destroy_fn = &yotei::audio::Atrac9HostDecoderManager::ffi_destroy;
    at9_hooks.decode_fn = &yotei::audio::Atrac9HostDecoderManager::ffi_decode;
    at9_hooks.user_ctx = &at9_mgr;
    yotei_runtime_set_ajm_at9_hooks(runtime, &at9_hooks);

    bridge_ctx.thread_manager = &thread_mgr;
    libc_bridge_ctx.thread_manager = &thread_mgr;
    bridge_ctx.stop_on_hle_limit.store(true, std::memory_order_release);
    libc_bridge_ctx.stop_on_hle_limit.store(true, std::memory_order_release);
    yotei_runtime_set_hle_call_limit(runtime, max_hle_calls);
    yotei_runtime_set_timeout_ms(runtime, timeout_ms);
    yotei_runtime_set_target_flips(runtime, target_flips);
    guard.reset_report();
    guard.set_guest_base(base_abs);
    guard.clear_guest_code_ranges();
    // Registramos el rango ejecutable de eboot.bin y libc.prx para el watchdog de `--timeout-ms`
    // y aceleramos en RAM los accesos LLVM/PS5 `mov rax, fs:[0]` hacia el slot TLS nativo Win64.
    std::size_t fs0_patched_eboot = 0;
    std::size_t fs0_patched_libc = 0;
    if (base_abs != 0) {
        std::uint32_t seg_count_w = 0;
        std::uint64_t seg_span_w = 0;
        if (yotei_runtime_load_segment_count(runtime, &seg_count_w, &seg_span_w) == YoteiStatus::Ok) {
            for (std::uint32_t si = 0; si < seg_count_w; ++si) {
                YoteiLoadSegment sinfo{};
                if (yotei_runtime_load_segment(runtime, si, &sinfo) == YoteiStatus::Ok && (sinfo.flags & 1u) != 0) {
                    guard.add_guest_code_range(base_abs + sinfo.vaddr, sinfo.memsz);
                    fs0_patched_eboot += guard.patch_fs_zero_loads(
                        base_abs + sinfo.vaddr, static_cast<std::size_t>(sinfo.memsz));
                }
            }
        }
    }
    if (lle_libc && lle_report.mapped_base != 0 && lle_report.reserved_bytes != 0) {
        guard.add_guest_code_range(lle_report.mapped_base, lle_report.reserved_bytes);
        fs0_patched_libc = guard.patch_fs_zero_loads(
            lle_report.mapped_base, static_cast<std::size_t>(lle_report.reserved_bytes));
    }
    std::cout << "  TLS-GS aceleracion en RAM: eboot_fs0=" << fs0_patched_eboot
              << " libc_fs0=" << fs0_patched_libc << "\n";

    // Hilo watchdog cooperativo para `--timeout-ms`: despierta esperas en Rust y, si el
    // hilo principal queda en un spinlock puro sin llamadas HLE, lo recupera limpiamente.
    struct WatchdogCtx {
        std::atomic<bool> done{false};
        std::uint64_t timeout_ms = 0;
        YoteiRuntime* runtime = nullptr;
        GuestThreadManager* thread_mgr = nullptr;
        VehGuard* guard = nullptr;
        HANDLE main_thread_handle = nullptr;
        DWORD main_win32_tid = 0;
    };
    WatchdogCtx wd{};
    wd.timeout_ms = timeout_ms;
    wd.runtime = runtime;
    wd.thread_mgr = &thread_mgr;
    wd.guard = &guard;
    wd.main_win32_tid = GetCurrentThreadId();
    const bool use_window_bridge = (window_hooks != nullptr && window_hooks->tick_fn != nullptr);
    HANDLE wd_thread = nullptr;
    if (timeout_ms > 0 && !use_window_bridge) {
        DuplicateHandle(GetCurrentProcess(), GetCurrentThread(), GetCurrentProcess(),
                        &wd.main_thread_handle, THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_SET_CONTEXT,
                        FALSE, 0);
        auto wd_proc = [](LPVOID param) -> DWORD {
            auto* w = static_cast<WatchdogCtx*>(param);
            const std::uint64_t deadline_slices = (w->timeout_ms + 9ULL) / 10ULL;
            for (std::uint64_t i = 0; i < deadline_slices; ++i) {
                if (w->done.load(std::memory_order_acquire)) {
                    return 0;
                }
                Sleep(10);
            }
            if (w->done.load(std::memory_order_acquire)) {
                return 0;
            }
            yotei_runtime_request_stop(w->runtime);
            w->thread_mgr->request_stop();
            // Margen breve para parada cooperativa normal en HLE antes de intervenir spinlocks puros.
            for (int i = 0; i < 15; ++i) {
                if (w->done.load(std::memory_order_acquire)) {
                    return 0;
                }
                Sleep(10);
            }
            while (!w->done.load(std::memory_order_acquire)) {
                if (w->main_thread_handle != nullptr) {
                    if (w->guard->try_force_cooperative_stop_thread(w->main_thread_handle, w->main_win32_tid)) {
                        break;
                    }
                }
                Sleep(20);
            }
            return 0;
        };
        wd_thread = CreateThread(nullptr, 0, wd_proc, &wd, 0, nullptr);
    }

    std::uint64_t entry_ret = 0;
    bool entry_returned = false;
    bool guest_main_joined = true;
    if (use_window_bridge) {
        // Modo --boot-window (Fase 9): el codigo invitado (`e_entry`) corre en un hilo Win32
        // dedicado bajo el VEH unico del proceso, dejando libre el hilo principal del host
        // para bombear mensajes Win32 y presentar en el swapchain Vulkan 1.3 sin bloqueos.
        struct GuestMainLaunch {
            VehGuard* guard = nullptr;
            EntryCallCtx* entry_ctx = nullptr;
            std::atomic<bool> done{false};
            std::atomic<bool> returned{false};
            std::uint64_t ret_val = 0;
        };
        GuestMainLaunch launch{};
        launch.guard = &guard;
        launch.entry_ctx = &entry_ctx;
        auto guest_main_proc = [](LPVOID param) -> DWORD {
            auto* l = static_cast<GuestMainLaunch*>(param);
            std::uint64_t r = 0;
            const bool ok = l->guard->execute_guarded(&entry_call_callback, l->entry_ctx, r);
            l->ret_val = r;
            l->returned.store(ok, std::memory_order_release);
            l->done.store(true, std::memory_order_release);
            return 0;
        };
        constexpr SIZE_T kGuestMainHostStack = 2u * 1024u * 1024u;
        DWORD guest_tid = 0;
        HANDLE guest_main_handle = CreateThread(
            nullptr, kGuestMainHostStack, guest_main_proc, &launch, STACK_SIZE_PARAM_IS_A_RESERVATION, &guest_tid);
        if (guest_main_handle == nullptr) {
            std::cerr << "[ERROR] boot-window: CreateThread fallo para hilo invitado principal\n";
            yotei_runtime_request_stop(runtime);
            thread_mgr.shutdown_and_join_all(1000);
            yotei_runtime_set_ajm_at9_hooks(runtime, nullptr);
            at9_mgr.shutdown();
            yotei_runtime_set_videodec2_hooks(runtime, nullptr);
            mft_mgr.shutdown();
            yotei_runtime_set_thread_hooks(runtime, nullptr, false);
            yotei_guest_range_unregister(main_stack_rw_base, main_stack_rw_bytes);
            VirtualFree(stack_raw, 0, MEM_RELEASE);
            VirtualFree(ep_page, 0, MEM_RELEASE);
            cleanup_pools();
            return false;
        }

        const std::uint64_t start_ms = GetTickCount64();
        // Bucle principal de ventana Win32 + presentacion Vulkan 1.3.
        while (!launch.done.load(std::memory_order_acquire)) {
            const bool keep_going = window_hooks->tick_fn(runtime, window_hooks->user_ctx);
            if (!keep_going) {
                break;
            }
            if (timeout_ms > 0 && (GetTickCount64() - start_ms) >= timeout_ms) {
                break;
            }
        }
        // Presentamos un ultimo tick tras completar `target_flips` o salida del invitado para reflejar
        // en pantalla y titulo el estado final antes de iniciar el apagado cooperativo.
        if (launch.done.load(std::memory_order_acquire)) {
            (void)window_hooks->tick_fn(runtime, window_hooks->user_ctx);
        }

        // Apagado cooperativo del hilo invitado principal antes de unir trabajadores.
        yotei_runtime_request_stop(runtime);
        thread_mgr.request_stop();
        for (int i = 0; i < 20 && !launch.done.load(std::memory_order_acquire); ++i) {
            Sleep(10);
        }
        for (int i = 0; i < 40 && !launch.done.load(std::memory_order_acquire); ++i) {
            if (guard.try_force_cooperative_stop_thread(guest_main_handle, guest_tid)) {
                break;
            }
            Sleep(15);
        }
        DWORD main_wait = WaitForSingleObject(guest_main_handle, 3000);
        if (main_wait != WAIT_OBJECT_0) {
            (void)guard.try_force_cooperative_stop_thread(guest_main_handle, guest_tid);
            main_wait = WaitForSingleObject(guest_main_handle, 1000);
        }
        if (main_wait == WAIT_OBJECT_0) {
            CloseHandle(guest_main_handle);
        } else {
            guest_main_joined = false;
            std::cerr << "[WARN] boot-window: hilo invitado principal sin unir (win32_tid="
                      << guest_tid << ", wait_res=" << main_wait << ")\n";
            std::cerr.flush();
        }
        entry_ret = launch.ret_val;
        entry_returned = launch.returned.load(std::memory_order_acquire);
    } else {
        entry_returned = guard.execute_guarded(&entry_call_callback, &entry_ctx, entry_ret);
    }

    wd.done.store(true, std::memory_order_release);
    if (wd_thread != nullptr) {
        WaitForSingleObject(wd_thread, 2000);
        CloseHandle(wd_thread);
    }
    if (wd.main_thread_handle != nullptr) {
        CloseHandle(wd.main_thread_handle);
    }

    // Fase 7 (anti-UAF): activamos `stop_requested` y hacemos `join()` de TODOS los
    // hilos trabajadores Win32 ANTES de leer reportes finales o liberar pilas/VEH/TLS/runtime.
    yotei_runtime_request_stop(runtime);
    thread_mgr.shutdown_and_join_all(1000);
    // Libera instancias LibAtrac9 y MFT vivas tras unir todos los hilos invitados (anti-UAF).
    yotei_runtime_set_ajm_at9_hooks(runtime, nullptr);
    at9_mgr.shutdown();
    yotei_runtime_set_videodec2_hooks(runtime, nullptr);
    mft_mgr.shutdown();
    yotei_runtime_set_thread_hooks(runtime, nullptr, false);
    bridge_ctx.thread_manager = nullptr;
    libc_bridge_ctx.thread_manager = nullptr;
    const GuestThreadStats thread_stats = thread_mgr.stats();
    const auto thread_snaps = thread_mgr.snapshots();

    std::cout << "  Salto real a e_entry bajo VEH: "
              << (entry_returned ? "retorno normal" : "parada recuperada") << "\n";

    // Estadisticas actualizadas tras el salto a `e_entry`.
    YoteiBootProbeReport post_report{};
    yotei_runtime_boot_probe_stats(runtime, &post_report);
    YoteiGuestHeapStats heap_stats{};
    yotei_runtime_get_guest_heap_stats(runtime, &heap_stats);

    // Fase 6: bufer circular de traza HLE (conserva siempre las ultimas 64 llamadas).
    // Mostramos las ultimas 32 llamadas previas a la parada con secuencia global, RDI/RSI/RDX y RAX.
    std::uint32_t trace_count = 0;
    yotei_runtime_slot_trace_count(runtime, &trace_count);
    std::cout << "  Traza HLE circular (" << trace_count << " en ventana, total_global="
              << post_report.hle_dispatches << ", fallbacks=" << post_report.hle_fallbacks
              << ", limite=" << (post_report.hle_call_limit_reached ? "si" : "no")
              << ", bucle=" << (post_report.hle_loop_detected ? "si" : "no")
              << ", timeout=" << (post_report.hle_timeout_reached ? "si" : "no") << "):\n";
    auto print_trace_entry = [&](std::uint32_t idx) {
        YoteiSlotTraceEntry te{};
        if (yotei_runtime_slot_trace_entry(runtime, idx, &te) == YoteiStatus::Ok) {
            const bool is_libc_slot = te.slot_index >= 1000000u;
            std::cout << "    [#" << te.call_seq << " tid=0x" << std::hex << te.guest_tid
                      << std::dec << "] " << (is_libc_slot ? "libc_slot=" : "slot=")
                      << (is_libc_slot ? (te.slot_index - 1000000u) : te.slot_index)
                      << " " << te.module_utf8 << "::" << te.nid_utf8
                      << " name=" << (te.symbol_utf8[0] ? te.symbol_utf8 : "(fallback)")
                      << " rdi=0x" << std::hex << te.rdi
                      << " rsi=0x" << te.rsi
                      << " rdx=0x" << te.rdx;
            if (verbose) {
                std::cout << " rcx=0x" << te.rcx
                          << " r8=0x" << te.r8
                          << " r9=0x" << te.r9;
            }
            std::cout << " -> 0x" << te.value << std::dec
                      << (te.used_fallback ? " [fallback]" : (!te.is_implemented ? " [stub0]" : "")) << "\n";
        }
    };
    const std::uint32_t show_tail = verbose ? 64u : 32u;
    const std::uint32_t start_idx = (trace_count > show_tail) ? (trace_count - show_tail) : 0;
    if (start_idx > 0) {
        std::cout << "    ... (mostrando ultimas " << (trace_count - start_idx)
                  << " de " << trace_count << " en bufer circular) ...\n";
    }
    for (std::uint32_t i = start_idx; i < trace_count; ++i) {
        print_trace_entry(i);
    }

    // Resumen de fallbacks desconocidos y stubs sin implementar invocados durante la sonda.
    std::uint32_t unimpl_count = 0;
    yotei_runtime_unimplemented_summary_count(runtime, &unimpl_count);
    std::cout << "  Fallbacks/stubs no implementados invocados: " << unimpl_count << "\n";
    for (std::uint32_t i = 0; i < unimpl_count && i < 24; ++i) {
        YoteiNidUsageSummary u{};
        if (yotei_runtime_unimplemented_summary_entry(runtime, i, &u) == YoteiStatus::Ok) {
            std::cout << "    - " << u.module_utf8 << "::" << u.nid_utf8
                      << (u.symbol_utf8[0] ? (std::string(" (") + u.symbol_utf8 + ")") : "")
                      << " x" << u.count
                      << (u.known_in_table ? " [stub0]" : " [fallback]") << "\n";
        }
    }

    // Histograma compacto (top 12 NIDs mas invocados en la sonda) + auditoria completa de libSceAgc.
    std::uint32_t hist_count = 0;
    yotei_runtime_nid_histogram_count(runtime, &hist_count);
    if (hist_count > 0) {
        std::cout << "  Histograma NIDs (top " << (hist_count < 12 ? hist_count : 12)
                  << " de " << hist_count << " unicos):\n";
        std::vector<YoteiNidUsageSummary> agc_nids;
        for (std::uint32_t i = 0; i < hist_count; ++i) {
            YoteiNidUsageSummary h{};
            if (yotei_runtime_nid_histogram_entry(runtime, i, &h) == YoteiStatus::Ok) {
                if (i < 12) {
                    std::cout << "    " << (i + 1) << ". " << h.module_utf8 << "::" << h.nid_utf8
                              << " (" << (h.symbol_utf8[0] ? h.symbol_utf8 : "?") << ") x"
                              << h.count << (h.implemented ? "" : " [stub0/fb]") << "\n";
                }
                if (std::strcmp(h.module_utf8, "libSceAgc") == 0) {
                    agc_nids.push_back(h);
                }
            }
        }
        if (!agc_nids.empty()) {
            std::cout << "  Auditoria libSceAgc invocados (" << agc_nids.size() << " unicos):";
            for (const auto& a : agc_nids) {
                std::cout << " [" << a.nid_utf8 << "(" << (a.symbol_utf8[0] ? a.symbol_utf8 : "?") << "):" << a.count << "]";
            }
            std::cout << "\n";
        }
    }

    const VehFaultReport& fr = guard.report();
    std::cout << "  GuestAllocator: allocs=" << heap_stats.alloc_count
              << " frees=" << heap_stats.free_count
              << " activas=" << heap_stats.active_allocs
              << " en_uso=" << heap_stats.bytes_in_use << " B"
              << " pico=" << heap_stats.peak_bytes_in_use << " B"
              << " arenas=" << heap_stats.arenas
              << " mmaps=" << heap_stats.mmap_count << "\n";
    std::cout << "  VFS (/app0/ solo lectura): opens_ok=" << post_report.vfs_opens_ok
              << " unique=" << post_report.vfs_unique_paths_count
              << " not_found=" << post_report.vfs_opens_not_found
              << " writes_rejected=" << post_report.vfs_writes_rejected
              << " bytes_read=" << post_report.vfs_bytes_read;
    if (post_report.vfs_last_path_utf8[0] != '\0') {
        std::cout << " last_path=\"" << post_report.vfs_last_path_utf8 << "\"";
    }
    std::cout << " | scePthreadCreate=" << post_report.spawned_thread_requests << "\n";
    // Fase 8: lista unica de archivos abiertos en VFS/APR destacando shaders, UI, audio y video/intro.
    std::uint32_t vfs_path_count = 0;
    if (yotei_runtime_vfs_opened_path_count(runtime, &vfs_path_count) == YoteiStatus::Ok &&
        vfs_path_count > 0) {
        std::cout << "  VFS/APR archivos unicos (" << vfs_path_count << "):\n";
        for (std::uint32_t i = 0; i < vfs_path_count && i < 32; ++i) {
            char pbuf[256] = {};
            if (yotei_runtime_vfs_opened_path_entry(runtime, i, pbuf, sizeof(pbuf)) == YoteiStatus::Ok) {
                std::string ps(pbuf);
                const char* tag = "";
                if (ps.find("shader") != std::string::npos) {
                    tag = " [SHADER]";
                } else if (ps.find(".mp4") != std::string::npos || ps.find(".webm") != std::string::npos ||
                           ps.find(".bik") != std::string::npos || ps.find("movie") != std::string::npos ||
                           ps.find("video") != std::string::npos || ps.find("intro") != std::string::npos) {
                    tag = " [VIDEO/INTRO]";
                } else if (ps.find("ui") != std::string::npos || ps.find("font") != std::string::npos ||
                           ps.find("menu") != std::string::npos || ps.find("hud") != std::string::npos) {
                    tag = " [UI]";
                } else if (ps.find("audio") != std::string::npos || ps.find("sound") != std::string::npos ||
                           ps.find(".bus") != std::string::npos) {
                    tag = " [AUDIO]";
                }
                std::cout << "    - " << ps << tag << "\n";
            }
        }
        if (vfs_path_count > 32) {
            std::cout << "    ... (+" << (vfs_path_count - 32) << " archivos mas)\n";
        }
    }
    // Fase 8: telemetria de VideoOut, AGC/AgcDriver y AudioOut2.
    std::cout << "  VideoOut: ports=" << post_report.video_out_ports_opened
              << " reg_calls=" << post_report.video_out_register_buffers_calls
              << " buffers=" << post_report.video_out_registered_buffers
              << " flips=" << post_report.video_out_flips;
    if (post_report.video_out_last_width > 0 && post_report.video_out_last_height > 0) {
        std::cout << " last_fb=" << post_report.video_out_last_width << "x"
                  << post_report.video_out_last_height;
    }
    std::cout << "\n";
    std::cout << "  AGC/AgcDriver: config_entries=" << post_report.agc_config_entries
              << " shaders=" << post_report.agc_shaders_created
              << " dcb_submits=" << post_report.agc_dcb_submits
              << " acb_submits=" << post_report.agc_acb_submits
              << " cmd_bytes=" << post_report.agc_cmd_bytes
              << " pm4_pkts=" << post_report.agc_pm4_packets
              << " suspend_pts=" << post_report.agc_suspend_points << "\n";
    // Fase 9: telemetria PM4 Type-3, snapshot de framebuffer VideoOut y auditoria de shaders reales.
    YoteiPm4Report pm4_rep{};
    if (yotei_runtime_pm4_report(runtime, &pm4_rep) == YoteiStatus::Ok) {
        std::cout << "  PM4 RDNA2: total=" << pm4_rep.total_packets
                  << " type3=" << pm4_rep.type3_packets
                  << " type0=" << pm4_rep.type0_packets
                  << " type2=" << pm4_rep.type2_packets
                  << " nop=" << pm4_rep.nop_packets
                  << " ib_followed=" << pm4_rep.ib_followed << "\n";
        std::cout << "    regs: SET_CONTEXT=" << pm4_rep.set_context_reg_pkts
                  << " (uniq=" << pm4_rep.unique_context_regs << ")"
                  << " SET_SH=" << pm4_rep.set_sh_reg_pkts
                  << " (uniq=" << pm4_rep.unique_sh_regs << ")"
                  << " SET_UCONFIG=" << pm4_rep.set_uconfig_reg_pkts
                  << " (uniq=" << pm4_rep.unique_uconfig_regs << ")"
                  << " SET_CONFIG=" << pm4_rep.set_config_reg_pkts << "\n";
        std::cout << "    sync/dma/exec: RELEASE_MEM=" << pm4_rep.release_mem_pkts
                  << " WRITE_DATA=" << pm4_rep.write_data_pkts
                  << " COPY_DATA=" << pm4_rep.copy_data_pkts
                  << " DMA_FILL=" << pm4_rep.dma_fill_pkts
                  << " DMA_COPY=" << pm4_rep.dma_copy_pkts
                  << " DRAWS=" << pm4_rep.draw_count
                  << " (sh_match=" << pm4_rep.matched_shader_draws << ")"
                  << " DISPATCHES=" << pm4_rep.dispatch_count
                  << " (sh_match=" << pm4_rep.matched_shader_dispatches << ")\n";
        if (pm4_rep.last_cb0_base != 0 || pm4_rep.last_vs_pgm != 0 || pm4_rep.last_ps_pgm != 0 || pm4_rep.last_cs_pgm != 0) {
            std::cout << "    state: CB0=0x" << std::hex << pm4_rep.last_cb0_base << std::dec
                      << " (" << pm4_rep.last_cb0_width << "x" << pm4_rep.last_cb0_height << ")"
                      << " VS=0x" << std::hex << pm4_rep.last_vs_pgm
                      << " PS=0x" << pm4_rep.last_ps_pgm
                      << " CS=0x" << pm4_rep.last_cs_pgm << std::dec
                      << " prim=" << pm4_rep.last_primitive_type << "\n";
        }
        if (pm4_rep.vsharp_decoded_total > 0 || pm4_rep.tsharp_decoded_total > 0 ||
            pm4_rep.ssharp_decoded_total > 0 || pm4_rep.srt_ptrs_followed_total > 0) {
            std::cout << "    RDNA2 descriptors: V#=" << pm4_rep.vsharp_decoded_total
                      << " T#=" << pm4_rep.tsharp_decoded_total
                      << " S#=" << pm4_rep.ssharp_decoded_total
                      << " SRTs=" << pm4_rep.srt_ptrs_followed_total
                      << " (draws_desc=" << pm4_rep.draws_with_descriptors
                      << ", disp_desc=" << pm4_rep.dispatches_with_descriptors << ")\n";
            if (pm4_rep.last_vsharp_addr != 0 || pm4_rep.last_tsharp_addr != 0) {
                std::cout << "    last desc: V#=0x" << std::hex << pm4_rep.last_vsharp_addr << std::dec
                          << " (" << pm4_rep.last_vsharp_size << " B, stride=" << pm4_rep.last_vsharp_stride << ")"
                          << " | T#=0x" << std::hex << pm4_rep.last_tsharp_addr << std::dec
                          << " (" << pm4_rep.last_tsharp_width << "x" << pm4_rep.last_tsharp_height
                          << ", fmt=0x" << std::hex << pm4_rep.last_tsharp_format << std::dec << ")"
                          << " | S#(mag=" << static_cast<unsigned>(pm4_rep.last_ssharp_mag_filter)
                          << ",min=" << static_cast<unsigned>(pm4_rep.last_ssharp_min_filter) << ")\n";
            }
        }
        std::uint32_t op_cnt = 0;
        if (yotei_runtime_pm4_opcode_count(runtime, &op_cnt) == YoteiStatus::Ok && op_cnt > 0) {
            std::cout << "    PM4 opcodes (" << op_cnt << " unicos):";
            for (std::uint32_t i = 0; i < op_cnt; ++i) {
                YoteiPm4OpcodeEntry e{};
                if (yotei_runtime_pm4_opcode_entry(runtime, i, &e) == YoteiStatus::Ok) {
                    std::cout << " [0x" << std::hex << static_cast<unsigned>(e.opcode)
                              << " " << e.name_utf8 << ":" << std::dec << e.count << "]";
                }
            }
            std::cout << "\n";
        }
    }
    YoteiVideoOutSnapshot vo_snap{};
    if (yotei_runtime_video_out_snapshot(runtime, &vo_snap) == YoteiStatus::Ok && vo_snap.flip_seq > 0) {
        std::cout << "  VideoOut FB snapshot: flip#" << vo_snap.flip_seq
                  << " buf_idx=" << vo_snap.buffer_index
                  << " addr=0x" << std::hex << vo_snap.buffer_addr << std::dec
                  << " " << vo_snap.width << "x" << vo_snap.height
                  << " pitch=" << vo_snap.pitch_in_pixels
                  << " fmt=0x" << std::hex << vo_snap.pixel_format
                  << " tiling=" << std::dec << vo_snap.tiling_mode
                  << " readable=" << (vo_snap.readable ? "si" : "no")
                  << " nonzero=" << (vo_snap.has_nonzero_pixels ? "si" : "no")
                  << " (" << vo_snap.nonzero_bytes_sampled << "/" << vo_snap.sample_bytes_checked << " B"
                  << ", flips_nz=" << vo_snap.flips_with_nonzero_pixels
                  << ", fnv64=0x" << std::hex << vo_snap.checksum_fnv64
                  << ", first_px=0x" << vo_snap.first_nonzero_pixel << std::dec << ")\n";
    }
    // Fase 10: telemetria de decodificacion H.264/HEVC (`libSceVideodec2` + Windows MFT).
    YoteiVideodec2Report vd2_rep{};
    if (yotei_runtime_videodec2_report(runtime, &vd2_rep) == YoteiStatus::Ok &&
        (vd2_rep.compute_queues_created > 0 || vd2_rep.decoders_created > 0 || vd2_rep.decode_calls > 0)) {
        std::cout << "  Videodec2 (MFT=" << (vd2_rep.host_mft_active ? "activo" : "fallback")
                  << ", codec=" << (vd2_rep.last_codec_type == 1 ? "HEVC" : "H.264")
                  << "): queues=" << vd2_rep.compute_queues_created
                  << " decoders=" << vd2_rep.decoders_created
                  << " decode_calls=" << vd2_rep.decode_calls
                  << " flush=" << vd2_rep.flush_calls
                  << " reset=" << vd2_rep.reset_calls
                  << " aus=" << vd2_rep.annex_b_aus_parsed
                  << " frames_decoded=" << vd2_rep.frames_decoded;
        if (vd2_rep.last_width > 0 && vd2_rep.last_height > 0) {
            std::cout << " last_res=" << vd2_rep.last_width << "x" << vd2_rep.last_height;
        }
        if (vd2_rep.last_frame_seq > 0) {
            std::cout << " seq#" << vd2_rep.last_frame_seq
                      << " fnv64=0x" << std::hex << vd2_rep.last_frame_checksum << std::dec;
        }
        std::cout << "\n";

    }
    YoteiShaderAuditReport sh_audit{};
    if (yotei_runtime_audit_captured_shaders(runtime, 256, &sh_audit) == YoteiStatus::Ok &&
        sh_audit.catalog_count > 0) {
        std::cout << "  Shader Lifter audit: catalog=" << sh_audit.catalog_count
                  << " hdr_1234=" << sh_audit.valid_header_count
                  << " audited=" << sh_audit.audited_count
                  << " readable=" << sh_audit.readable_code_count
                  << " lifted_ok=" << sh_audit.lifted_ok_count << "\n";
        std::cout << "    ISA RDNA2: total_inst=" << sh_audit.total_instructions
                  << " decoded=" << sh_audit.decoded_instructions
                  << " unknown=" << sh_audit.unknown_opcodes
                  << " (SOPP=" << sh_audit.sopp_count
                  << " SOP=" << sh_audit.sop_count
                  << " VOP=" << sh_audit.vop_count
                  << " SMEM=" << sh_audit.smem_count
                  << " EXP=" << sh_audit.exp_count
                  << " MEM/IMG/DS/FLAT=" << sh_audit.mem_vbuf_mimg_ds_flat_count
                  << " VINTRP=" << sh_audit.vintrp_count << ")\n";
        std::cout << "    stages[0..7]:";
        for (int st = 0; st < 8; ++st) {
            if (sh_audit.stage_counts[st] > 0) {
                std::cout << " [s" << st << "=" << sh_audit.stage_counts[st] << "]";
            }
        }
        std::cout << "\n";
    }
    std::cout << "  AudioOut2: contexts=" << post_report.audio_out2_contexts
              << " ports=" << post_report.audio_out2_ports
              << " pushes=" << post_report.audio_out2_pushes
              << " advances=" << post_report.audio_out2_advances << "\n";
    YoteiAudioOut2Report audio_rep{};
    if (yotei_runtime_audio_out2_report(runtime, &audio_rep) == YoteiStatus::Ok &&
        (audio_rep.pcm_blocks_received > 0 || audio_rep.ajm_run_split_calls > 0)) {
        std::cout << "    AudioOut2 PCM (wasapi=" << (audio_rep.host_wasapi_active ? "activo" : "silenciado")
                  << "): blocks=" << audio_rep.pcm_blocks_received
                  << " frames=" << audio_rep.pcm_frames_forwarded
                  << " nonzero=" << audio_rep.pcm_nonzero_blocks
                  << " peak=" << (static_cast<double>(audio_rep.pcm_peak_milli) / 1000.0)
                  << " rms=" << (static_cast<double>(audio_rep.pcm_rms_milli) / 1000.0)
                  << " fmt=" << audio_rep.last_sample_rate << "Hz/" << audio_rep.last_channels << "ch/"
                  << (audio_rep.last_is_float32 ? "f32" : "s16")
                  << " (" << audio_rep.last_block_bytes << " B)"
                  << " | AJM: calls=" << audio_rep.ajm_run_split_calls
                  << " samples=" << audio_rep.ajm_samples_produced
                  << " codecs_mask=0x" << std::hex << audio_rep.ajm_codecs_mask << std::dec
                  << " at9_sf_ok=" << at9_mgr.superframes_decoded_ok()
                  << " at9_sf_fail=" << at9_mgr.superframes_failed() << "\n";
    }
    std::cout << "  Multihilo Win32: habilitado=" << (enable_threads ? "si" : "no")
              << " creados=" << thread_stats.spawned
              << " completados=" << thread_stats.completed
              << " stop_coop=" << thread_stats.stopped_cooperatively
              << " fallos=" << thread_stats.faulted
              << " pico_activos=" << thread_stats.active_peak
              << " unjoined=" << thread_stats.unjoined
              << " joined_hle=" << post_report.real_threads_joined
              << " | fs_workers=" << thread_stats.total_fs_emulated
              << " syscalls_workers=" << thread_stats.total_syscalls_emulated << "\n";
    std::cout << "  Sync real: mutex_locks=" << post_report.sync_mutex_locks
              << " cond_waits=" << post_report.sync_cond_waits
              << " eflag_waits=" << post_report.sync_eflag_waits
              << " sema_waits=" << post_report.sync_sema_waits
              << " sleeps=" << post_report.sync_sleeps << "\n";
    std::uint32_t pt_count = 0;
    if (yotei_runtime_per_thread_dispatch_count(runtime, &pt_count) == YoteiStatus::Ok && pt_count > 0) {
        std::cout << "  Despachos HLE por hilo (" << pt_count << " hilos activos):";
        for (std::uint32_t i = 0; i < pt_count && i < 40; ++i) {
            std::uint64_t tid = 0;
            std::uint64_t calls = 0;
            if (yotei_runtime_per_thread_dispatch_entry(runtime, i, &tid, &calls) == YoteiStatus::Ok) {
                std::cout << " [tid=0x" << std::hex << tid << std::dec << ":" << calls << "]";
            }
        }
        if (pt_count > 40) {
            std::cout << " ... (+" << (pt_count - 40) << ")";
        }
        std::cout << "\n";
    }
    if (!thread_snaps.empty()) {
        std::cout << "  Resumen hilos secundarios (" << thread_snaps.size() << "):\n";
        for (std::size_t i = 0; i < thread_snaps.size() && i < 40; ++i) {
            const auto& ts = thread_snaps[i];
            std::cout << "    - tid=0x" << std::hex << ts.guest_tid
                      << " win32=" << std::dec << ts.win32_tid
                      << " name=\"" << ts.name << "\""
                      << " entry_off=0x" << std::hex
                      << ((base_abs != 0 && ts.entry_rip >= base_abs) ? (ts.entry_rip - base_abs) : ts.entry_rip)
                      << std::dec
                      << " stop=" << static_cast<int>(ts.veh_report.stop_reason)
                      << " fs=" << ts.veh_report.fs_emulated_count;
            if (ts.veh_report.debug_traps_ignored > 0) {
                std::cout << " int41=" << ts.veh_report.debug_traps_ignored
                          << "(last_off=0x" << std::hex << ts.veh_report.last_debug_trap_offset << ")" << std::dec;
            }
            if (ts.veh_report.stop_reason == VehStopReason::Fault) {
                std::cout << " FAULT(code=0x" << std::hex << ts.veh_report.fault_code
                          << ", rip=0x" << ts.veh_report.fault_rip
                          << ", off=0x" << ts.veh_report.fault_rip_offset
                          << ", caller=0x" << ts.veh_report.caller_rip_offset
                          << ", acc=" << std::dec << ts.veh_report.access_type
                          << ", addr=0x" << std::hex << ts.veh_report.fault_address
                          << ", mbi(st=0x" << ts.veh_report.fault_mbi_state
                          << ",prot=0x" << ts.veh_report.fault_mbi_protect
                          << ",aprot=0x" << ts.veh_report.fault_mbi_alloc_protect
                          << ",type=0x" << ts.veh_report.fault_mbi_type
                          << ",sz=0x" << ts.veh_report.fault_mbi_region_size << ")";
                if (ts.veh_report.fault_last_error != 0) {
                    std::cout << ", gle=" << std::dec << ts.veh_report.fault_last_error << std::hex;
                }
                std::cout << ", rax=0x" << ts.veh_report.rax
                          << ", rdi=0x" << ts.veh_report.rdi
                          << ", rsi=0x" << ts.veh_report.rsi
                          << ", rbp=0x" << ts.veh_report.rbp
                          << ", rsp=0x" << ts.veh_report.rsp << ")";
                if (ts.veh_report.instruction_bytes_valid > 0) {
                    std::cout << " bytes=";
                    for (std::uint8_t bi = 0; bi < ts.veh_report.instruction_bytes_valid && bi < 8; ++bi) {
                        if (bi > 0) std::cout << ' ';
                        std::cout << std::hex << static_cast<unsigned>(ts.veh_report.instruction_bytes[bi]);
                    }
                }
                std::cout << std::dec;
            } else if (ts.veh_report.stop_reason == VehStopReason::StopRequested &&
                       ts.veh_report.fault_rip_offset != 0) {
                std::cout << " STOP(off=0x" << std::hex << ts.veh_report.fault_rip_offset << ")" << std::dec;
            }
            std::cout << "\n";
        }
        if (thread_snaps.size() > 40) {
            std::cout << "    ... (" << (thread_snaps.size() - 40) << " hilos mas)\n";
        }
    }
    std::cout << "  Sysvec (0F 05): emuladas=" << fr.syscalls_emulated
              << " (conocidas=" << sysvec_state.known_syscalls
              << ", desconocidas=" << sysvec_state.unknown_syscalls << ")";
    if (fr.syscalls_emulated > 0) {
        std::cout << " ultima=" << fr.last_syscall_num << " ("
                  << ps5_syscall_name(fr.last_syscall_num) << ") -> 0x"
                  << std::hex << fr.last_syscall_ret << std::dec;
    }
    std::cout << "\n";
    std::cout << "  FS: emuladas=" << fr.fs_emulated_count
              << " (TCB positivos=" << fr.fs_emulated_tcb_count
              << ", PT_TLS negativos=" << fr.fs_emulated_tls_count
              << ") | demand_commits=" << fr.demand_commits
              << " | int41_traps=" << guard.total_debug_traps_ignored_all_threads() << "\n";
    std::cout << "  Punto de detencion: motivo=" << static_cast<int>(fr.stop_reason)
              << " code=0x" << std::hex << fr.fault_code
              << " rip=0x" << fr.fault_rip
              << " offset=0x" << fr.fault_rip_offset
              << " addr=0x" << fr.fault_address
              << " is_syscall=" << (fr.is_syscall ? "si" : "no") << std::dec << "\n";
    if (lle_libc && lle_report.mapped_base != 0 &&
        fr.fault_rip >= lle_report.mapped_base &&
        fr.fault_rip < lle_report.mapped_base + lle_report.reserved_bytes) {
        std::cout << "    RIP dentro de libc.prx LLE: offset_libc=0x" << std::hex
                  << (fr.fault_rip - lle_report.mapped_base) << std::dec << "\n";
    }
    if (fr.pre_rip_bytes_valid > 0) {
        std::cout << "    bytes [RIP-" << static_cast<unsigned>(fr.pre_rip_bytes_valid)
                  << "..RIP): " << hex_dump(fr.pre_rip_bytes, fr.pre_rip_bytes_valid) << "\n";
    }
    std::cout << "    bytes [RIP..RIP+" << static_cast<unsigned>(fr.instruction_bytes_valid)
              << "): " << hex_dump(fr.instruction_bytes, fr.instruction_bytes_valid) << "\n";
    std::cout << "    RAX=0x" << std::hex << fr.rax << " RDI=0x" << fr.rdi
              << " RSI=0x" << fr.rsi << " RDX=0x" << fr.rdx
              << " RCX=0x" << fr.rcx << " R8=0x" << fr.r8
              << " R9=0x" << fr.r9 << " RBP=0x" << fr.rbp
              << " RSP=0x" << fr.rsp << std::dec << "\n";
    if (fr.caller_rip != 0) {
        std::cout << "    Caller [RBP+8]=0x" << std::hex << fr.caller_rip
                  << " caller_offset=0x" << fr.caller_rip_offset << std::dec << "\n";
    }

    // Clasificacion forense del punto de parada respecto a la imagen mapeada.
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

    // Diagnostico Fase 5/6/8 segun motivo de parada.
    if (fr.is_syscall) {
        std::cout << "  Diagnostico: syscall PS5/FreeBSD detenido sin emulador en offset 0x"
                  << std::hex << fr.fault_rip_offset << std::dec << ".\n";
    } else if (fr.stop_reason == VehStopReason::HleCallLimit ||
               fr.stop_reason == VehStopReason::StopRequested) {
        const char* why = post_report.target_flips_reached
                              ? "objetivo de flips (--target-flips) alcanzado"
                              : ((post_report.hle_timeout_reached || fr.stop_reason == VehStopReason::StopRequested)
                                     ? "timeout cooperativo (--timeout-ms) alcanzado"
                                     : (post_report.hle_loop_detected
                                            ? "bucle sin progreso detectado"
                                            : "limite max_hle_calls alcanzado"));
        std::cout << "  Diagnostico: parada controlada HLE (" << why
                  << ") en offset 0x" << std::hex << fr.fault_rip_offset << std::dec << ".\n";
    } else if (fr.stop_reason == VehStopReason::Fault) {
        std::cout << "  Diagnostico: nueva frontera en offset 0x" << std::hex
                  << fr.fault_rip_offset << " (addr=0x" << fr.fault_address
                  << ", RAX=0x" << fr.rax << ")" << std::dec << ".\n";
    } else if (entry_returned) {
        std::cout << "  Diagnostico: e_entry retorno normalmente (retorno=0x" << std::hex
                  << entry_ret << std::dec << ").\n";
    }

    std::cout.flush();

    const bool has_unjoined_threads = (!guest_main_joined || thread_stats.unjoined > 0);
    if (has_unjoined_threads) {
        std::cerr << "[WARN] boot-probe: omitiendo liberacion de pilas/thunks/VEH por hilos invitados sin unir (main_joined="
                  << (guest_main_joined ? "si" : "no")
                  << ", workers_unjoined=" << thread_stats.unjoined << ")\n";
        std::cerr.flush();
        libc_pool.set_skip_shutdown_on_destroy(true);
        pool.set_skip_shutdown_on_destroy(true);
        guard.set_skip_uninstall_on_destroy(true);
        tls.set_skip_shutdown_on_destroy(true);
    } else {
        yotei_guest_range_unregister(main_stack_rw_base, main_stack_rw_bytes);
        VirtualFree(stack_raw, 0, MEM_RELEASE);
        VirtualFree(ep_page, 0, MEM_RELEASE);
    }

    const std::uint64_t total_bridge =
        bridge_ctx.dispatch_count.load(std::memory_order_relaxed) +
        libc_bridge_ctx.dispatch_count.load(std::memory_order_relaxed);
    if (post_report.hle_dispatches < 2 || total_bridge < 2) {
        std::cerr << "[ERROR] boot-probe: no se registraron despachos HLE vivos suficientes\n";
        if (!has_unjoined_threads) {
            cleanup_pools();
        }
        return false;
    }

    if (!has_unjoined_threads) {
        cleanup_pools();
    }

    std::cout << "BOOT PROBE OK\n";
    std::cout.flush();
    return true;
}

} // namespace yotei::abi
