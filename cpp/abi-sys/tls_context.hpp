#pragma once

// Contexto TLS de PS5 (Variante II x86-64 ELF ABI) con DTV multimodulo para Windows x64.
//
// En FreeBSD/PS5:
//   - Los datos iniciales de `PT_TLS` del ejecutable principal (`module_id = 1`)
//     viven inmediatamente por debajo del TCB: `[TCB - aligned_memsz .. TCB)`.
//   - El registro de segmento `FS` apunta al TCB:
//       * `fs:[0x00]` -> puntero al propio TCB (`self_ptr`)
//       * `fs:[0x08]` -> puntero a la tabla DTV (`dtv_ptr`) usada por `__tls_get_addr`
//       * `fs:[0x10]` -> handle sintetico `pthread_self`
//       * `fs:[0x28]` -> canario de pila `__stack_chk_guard`
//       * `fs:[0x30]` -> `errno` por hilo
//   - Layout de la DTV en `fs:[0x08]` (Fase 5, soporte `R_X86_64_DTPMOD64`):
//       * `dtv[0]` -> contador de generacion de la DTV (se incrementa al cargar modulos)
//       * `dtv[1]` -> base del bloque TLS de `eboot.bin` (`module_id = 1`, 392 B)
//       * `dtv[2]` -> base del bloque TLS de `libc.prx` (`module_id = 2`, 1128 B)
//       * `dtv[N]` -> base del bloque TLS de modulos PRX adicionales (hasta `kMaxDtvModules`)
//   - En Windows x64 `GS:` pertenece al TEB nativo y no se modifica nunca;
//     los accesos `FS:[disp]` del codigo invitado se resuelven de forma segura
//     contra `tcb_addr + disp` mediante el manejador VEH.

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace yotei::abi {

/// Bloque de memoria virtual que aloja `PT_TLS` + TCB + DTV multimodulo.
class TlsContext {
public:
    static constexpr std::uint64_t kDefaultStackCanary = 0x594F5445495F474FULL; // "YOTEI_GO"
    static constexpr std::uint64_t kDefaultThreadSelf = 0x5053350000000001ULL;
    /// Numero maximo de modulos direccionables en la tabla DTV (`dtv[1..31]`).
    static constexpr std::uint64_t kMaxDtvModules = 31;

    TlsContext() = default;
    ~TlsContext();

    TlsContext(const TlsContext&) = delete;
    TlsContext& operator=(const TlsContext&) = delete;

    /// Reserva el bloque TLS principal (`module_id = 1`, `eboot.bin`) con `VirtualAlloc`
    /// (`PAGE_READWRITE`), copia `init_data[0..init_len)` (`.tdata`), rellena `.tbss`
    /// a cero hasta `tls_memsz` e inicializa el TCB (`fs:[0x00]`, `fs:[0x08]`,
    /// `fs:[0x28]`, `errno`) y la DTV (`dtv[0] = 1`, `dtv[1] = tls_start`, `dtv[2..] = 0`).
    bool initialize(const std::uint8_t* init_data,
                    std::size_t init_len,
                    std::uint64_t tls_memsz,
                    std::uint64_t tls_align,
                    std::string& out_error);

    /// Registra un bloque TLS dinamico para un modulo LLE adicional (p. ej.
    /// `module_id = 2` para `sce_module/libc.prx`, `PT_TLS` de 1128 B).
    /// Reserva una pagina independiente con `VirtualAlloc`, copia `.tdata`,
    /// deja `.tbss` a cero, escribe `dtv[module_id] = tls_block` e incrementa
    /// `dtv[0]` (generacion). El bloque se libera automaticamente en `shutdown()`.
    bool add_tls_module(std::uint64_t module_id,
                        const std::uint8_t* init_data,
                        std::size_t init_len,
                        std::uint64_t tls_memsz,
                        std::uint64_t tls_align,
                        std::string& out_error);

    /// Libera el bloque TLS principal y todos los bloques de modulos dinamicos.
    void shutdown();

    /// Resuelve `tcb_addr + disp` verificando estrictamente que caiga dentro
    /// de `[block_base, block_base + block_size)` para `access_bytes` bytes.
    void* resolve_fs_offset(std::int64_t disp, std::size_t access_bytes) const noexcept;

    /// Lectura/escritura segura de un entero de 64 bits relativo al TCB (`fs:[disp]`).
    bool read_fs_u64(std::int64_t disp, std::uint64_t& out_val) const noexcept;
    bool write_fs_u64(std::int64_t disp, std::uint64_t val) noexcept;

    /// Consulta la direccion base de la tabla DTV apuntada por `fs:[0x08]`.
    std::uint64_t dtv_address() const noexcept { return reinterpret_cast<std::uint64_t>(dtv_ptr_); }
    /// Lee `dtv[0]` (generacion actual de la DTV).
    std::uint64_t dtv_generation() const noexcept;
    /// Lee `dtv[module_id]` directamente desde la tabla DTV en memoria (`0` si no existe).
    std::uint64_t dtv_entry(std::uint64_t module_id) const noexcept;
    /// Devuelve la direccion base del bloque TLS del modulo indicado (`1` = eboot, `2` = libc.prx).
    std::uint64_t module_tls_start(std::uint64_t module_id) const noexcept;
    /// Numero total de modulos TLS registrados (1 tras `initialize`, +1 por cada `add_tls_module`).
    std::size_t module_count() const noexcept;

    bool is_initialized() const noexcept { return block_base_ != nullptr; }
    std::uint64_t tcb_address() const noexcept { return reinterpret_cast<std::uint64_t>(tcb_ptr_); }
    std::uint64_t tls_start_address() const noexcept { return reinterpret_cast<std::uint64_t>(tls_start_ptr_); }
    std::uint64_t tls_memsz() const noexcept { return tls_memsz_; }
    std::uint64_t aligned_tls_bytes() const noexcept { return aligned_tls_bytes_; }
    std::size_t tcb_reserve_bytes() const noexcept { return kTcbReserveBytes; }
    std::size_t total_allocated_bytes() const noexcept { return total_allocated_bytes_; }

private:
    struct DynamicTlsModule {
        std::uint64_t module_id = 0;
        std::uint8_t* raw_base = nullptr;
        std::uint8_t* tls_start = nullptr;
        std::size_t alloc_bytes = 0;
        std::uint64_t memsz = 0;
    };

    std::uint8_t* block_base_ = nullptr;
    std::size_t total_allocated_bytes_ = 0;
    std::uint8_t* tls_start_ptr_ = nullptr;
    std::uint8_t* tcb_ptr_ = nullptr;
    std::uint8_t* dtv_ptr_ = nullptr;
    std::uint64_t tls_memsz_ = 0;
    std::uint64_t aligned_tls_bytes_ = 0;
    std::vector<DynamicTlsModule> dynamic_modules_;
    static constexpr std::size_t kTcbReserveBytes = 512;
    static constexpr std::size_t kDtvReserveBytes = 256; // 32 entradas u64: gen + dtv[1..31]
};

} // namespace yotei::abi
