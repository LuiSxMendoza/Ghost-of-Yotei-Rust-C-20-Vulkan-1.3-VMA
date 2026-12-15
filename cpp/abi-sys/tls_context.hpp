#pragma once

// Contexto TLS de PS5 (Variante II x86-64 ELF ABI) para Windows x64.
//
// En FreeBSD/PS5:
//   - Los datos iniciales de `PT_TLS` viven inmediatamente por debajo del TCB:
//     `[TCB - aligned_memsz .. TCB)`.
//   - El registro de segmento `FS` apunta al TCB:
//       * `fs:[0x00]` -> puntero al propio TCB (`self_ptr`)
//       * `fs:[0x08]` -> puntero a la tabla DTV (`dtv_ptr`) usada por `__tls_get_addr`
//       * `fs:[0x10]` -> handle sintetico `pthread_self`
//       * `fs:[0x28]` -> canario de pila `__stack_chk_guard`
//       * `fs:[0x30]` -> `errno` por hilo
//   - En Windows x64 `GS:` pertenece al TEB nativo y no se modifica nunca;
//     los accesos `FS:[disp]` del codigo invitado se resuelven de forma segura
//     contra `tcb_addr + disp` mediante el manejador VEH.

#include <cstddef>
#include <cstdint>
#include <string>

namespace yotei::abi {

/// Bloque de memoria virtual que aloja la plantilla `PT_TLS` + TCB + DTV minima.
class TlsContext {
public:
    static constexpr std::uint64_t kDefaultStackCanary = 0x594F5445495F474FULL; // "YOTEI_GO"
    static constexpr std::uint64_t kDefaultThreadSelf = 0x5053350000000001ULL;

    TlsContext() = default;
    ~TlsContext();

    TlsContext(const TlsContext&) = delete;
    TlsContext& operator=(const TlsContext&) = delete;

    /// Reserva un bloque TLS con `VirtualAlloc` (`PAGE_READWRITE`), copia
    /// `init_data[0..init_len)` (`.tdata`), rellena `.tbss` a cero hasta `tls_memsz`
    /// e inicializa el TCB (`fs:[0x00]`, `fs:[0x08]`, `fs:[0x28]`, `errno`).
    bool initialize(const std::uint8_t* init_data,
                    std::size_t init_len,
                    std::uint64_t tls_memsz,
                    std::uint64_t tls_align,
                    std::string& out_error);

    /// Libera el bloque TLS mediante `VirtualFree(..., MEM_RELEASE)`.
    void shutdown();

    /// Resuelve `tcb_addr + disp` verificando estrictamente que caiga dentro
    /// de `[block_base, block_base + block_size)` para `access_bytes` bytes.
    void* resolve_fs_offset(std::int64_t disp, std::size_t access_bytes) const noexcept;

    /// Lectura/escritura segura de un entero de 64 bits relativo al TCB (`fs:[disp]`).
    bool read_fs_u64(std::int64_t disp, std::uint64_t& out_val) const noexcept;
    bool write_fs_u64(std::int64_t disp, std::uint64_t val) noexcept;

    bool is_initialized() const noexcept { return block_base_ != nullptr; }
    std::uint64_t tcb_address() const noexcept { return reinterpret_cast<std::uint64_t>(tcb_ptr_); }
    std::uint64_t tls_start_address() const noexcept { return reinterpret_cast<std::uint64_t>(tls_start_ptr_); }
    std::uint64_t tls_memsz() const noexcept { return tls_memsz_; }
    std::uint64_t aligned_tls_bytes() const noexcept { return aligned_tls_bytes_; }
    std::size_t tcb_reserve_bytes() const noexcept { return kTcbReserveBytes; }
    std::size_t total_allocated_bytes() const noexcept { return total_allocated_bytes_; }

private:
    std::uint8_t* block_base_ = nullptr;
    std::size_t total_allocated_bytes_ = 0;
    std::uint8_t* tls_start_ptr_ = nullptr;
    std::uint8_t* tcb_ptr_ = nullptr;
    std::uint64_t tls_memsz_ = 0;
    std::uint64_t aligned_tls_bytes_ = 0;
    static constexpr std::size_t kTcbReserveBytes = 512;
};

} // namespace yotei::abi
