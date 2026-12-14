// Shim de enlace para los primitivos de futex de Windows
// (WaitOnAddress / WakeByAddressSingle / WakeByAddressAll).
//
// Problema: Rust std (x86_64-pc-windows-msvc) referencia __imp_WaitOnAddress,
// __imp_WakeByAddressSingle y __imp_WakeByAddressAll, pero el Windows SDK
// 10.0.26100 no las expone en kernel32.lib ni en ntdll.lib (viven en
// KernelBase.dll reexportadas via api-ms-win-core-synch-l1-2-0).
//
// Solucion: este thunk define esos tres simbolos C resolviendo en tiempo de
// ejecucion las primitivas NT equivalentes de ntdll (RtlWaitOnAddress,
// RtlWakeAddressSingle, RtlWakeAddressAll). Asi el proyecto enlaza con
// cualquier SDK sin depender de libs de KernelBase.
//
// Nota de implementacion: synchapi.h del SDK declara estas funciones con
// __declspec(dllimport); se evita el conflicto renombrando la declaracion
// del SDK con #define y dejando que el enlazador resuelva __imp_* al thunk.
//
// Define el nombre real (sin dllimport) antes de incluir windows.h para que
// la declaracion del SDK no choque con la definicion posterior.

#ifndef YOTEI_FUTEX_SHIM_ALREADY_DEFINED
#define YOTEI_FUTEX_SHIM_ALREADY_DEFINED

#define WaitOnAddress YoteiSdkWaitOnAddress
#define WakeByAddressSingle YoteiSdkWakeByAddressSingle
#define WakeByAddressAll YoteiSdkWakeByAddressAll
#include <windows.h>
#undef WaitOnAddress
#undef WakeByAddressSingle
#undef WakeByAddressAll

#include <cstdint>

namespace {

using RtlWaitOnAddressFn = BOOLEAN(NTAPI*)(PVOID, PVOID, SIZE_T, PLARGE_INTEGER);
using RtlWakeAddressSingleFn = VOID(NTAPI*)(PVOID);
using RtlWakeAddressAllFn = VOID(NTAPI*)(PVOID);

HMODULE ntdll_module() noexcept {
    static HMODULE handle = nullptr;
    if (handle == nullptr) {
        handle = GetModuleHandleW(L"ntdll.dll");
        if (handle == nullptr) {
            handle = LoadLibraryW(L"ntdll.dll");
        }
    }
    return handle;
}

template <typename Fn>
Fn resolve_ntdll(const char* name) noexcept {
    const HMODULE module = ntdll_module();
    if (module == nullptr) return nullptr;
    return reinterpret_cast<Fn>(GetProcAddress(module, name));
}

} // namespace

extern "C" {

__declspec(noinline) BOOL WINAPI WaitOnAddress(PVOID address, PVOID compare_address,
                                                 SIZE_T address_size, DWORD timeout_ms) {
    static const RtlWaitOnAddressFn fn = resolve_ntdll<RtlWaitOnAddressFn>("RtlWaitOnAddress");
    if (fn == nullptr) {
        SetLastError(ERROR_PROC_NOT_FOUND);
        return FALSE;
    }
    LARGE_INTEGER timeout{};
    PLARGE_INTEGER timeout_ptr = nullptr;
    if (timeout_ms != INFINITE) {
        // RtlWaitOnAddress usa tiempo relativo en unidades de 100 ns (negativo).
        timeout.QuadPart = -static_cast<LONGLONG>(timeout_ms) * 10000LL;
        timeout_ptr = &timeout;
    }
    return fn(address, compare_address, address_size, timeout_ptr) ? TRUE : FALSE;
}

__declspec(noinline) VOID WINAPI WakeByAddressSingle(PVOID address) {
    static const RtlWakeAddressSingleFn fn = resolve_ntdll<RtlWakeAddressSingleFn>("RtlWakeAddressSingle");
    if (fn != nullptr) {
        fn(address);
    }
}

__declspec(noinline) VOID WINAPI WakeByAddressAll(PVOID address) {
    static const RtlWakeAddressAllFn fn = resolve_ntdll<RtlWakeAddressAllFn>("RtlWakeAddressAll");
    if (fn != nullptr) {
        fn(address);
    }
}

} // extern "C"

#endif // YOTEI_FUTEX_SHIM_ALREADY_DEFINED
