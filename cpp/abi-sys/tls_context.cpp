#include "tls_context.hpp"

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <algorithm>
#include <cstring>

namespace yotei::abi {
namespace {

std::uint64_t align_up_u64(std::uint64_t value, std::uint64_t align) noexcept {
    if (align <= 1) {
        return value;
    }
    return (value + align - 1) & ~(align - 1);
}

void write_u64(std::uint8_t* ptr, std::uint64_t value) noexcept {
    std::memcpy(ptr, &value, sizeof(value));
}

std::uint64_t read_u64(const std::uint8_t* ptr) noexcept {
    std::uint64_t value = 0;
    std::memcpy(&value, ptr, sizeof(value));
    return value;
}

} // namespace

TlsContext::~TlsContext() {
    if (!skip_shutdown_on_destroy_) {
        shutdown();
    }
}

bool TlsContext::initialize(
    const std::uint8_t* init_data,
    std::size_t init_len,
    std::uint64_t tls_memsz,
    std::uint64_t tls_align,
    std::string& out_error,
    std::uint64_t guest_tid) {
    shutdown();

    // Variante II x86-64 ELF ABI con DTV multimodulo por hilo:
    //   [tls_start = TCB - aligned_tls_bytes .. TCB) -> .tdata + .tbss de eboot.bin (module_id = 1)
    //   [TCB .. TCB + kTcbReserveBytes)             -> TCB (self, dtv fs:[0x08], tid fs:[0x10], canary fs:[0x28], errno fs:[0x30])
    //   [DTV .. DTV + kDtvReserveBytes)             -> tabla DTV privada del hilo (dtv[0]=gen, dtv[1]=eboot, dtv[2..31]=PRX)
    const std::uint64_t effective_align = std::clamp<std::uint64_t>(
        (tls_align != 0 && (tls_align & (tls_align - 1)) == 0) ? tls_align : 16,
        16,
        4096);
    const std::uint64_t effective_memsz = std::max<std::uint64_t>(tls_memsz, init_len);
    const std::uint64_t aligned_tls = align_up_u64(effective_memsz, effective_align);

    const std::size_t raw_total =
        static_cast<std::size_t>(aligned_tls) + kTcbReserveBytes + kDtvReserveBytes;
    const std::size_t alloc_bytes = (raw_total + 0xFFF) & ~std::size_t(0xFFF);

    // VirtualAlloc entrega memoria inicializada a cero, cubriendo .tbss y entradas DTV libres.
    auto* mem = static_cast<std::uint8_t*>(
        VirtualAlloc(nullptr, alloc_bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (mem == nullptr) {
        out_error = "VirtualAlloc fallo al reservar TlsContext";
        return false;
    }

    std::uint8_t* tls_start = mem;
    std::uint8_t* tcb = mem + aligned_tls;
    std::uint8_t* dtv = tcb + kTcbReserveBytes;

    main_init_template_.clear();
    if (init_data != nullptr && init_len > 0) {
        std::memcpy(tls_start, init_data, init_len);
        main_init_template_.assign(init_data, init_data + init_len);
    }

    // Tabla DTV multimodulo en `fs:[0x08]`:
    //   dtv[0] = generacion (1 tras cargar eboot.bin)
    //   dtv[1] = base TLS de eboot.bin (`module_id = 1`)
    //   dtv[2..] = 0 hasta que se registre un modulo LLE (p. ej. libc.prx con `module_id = 2`)
    write_u64(dtv + 0x00, 1);
    write_u64(dtv + 0x08, reinterpret_cast<std::uint64_t>(tls_start));
    write_u64(dtv + 0x10, 0);

    // Campos estandar del TCB PS5/FreeBSD relativos a `fs:`:
    //   fs:[0x00] = self_ptr (TCB)
    //   fs:[0x08] = dtv_ptr (puntero a la tabla DTV multimodulo privada)
    //   fs:[0x10] = guest_tid unico del hilo (`pthread_self`)
    //   fs:[0x28] = __stack_chk_guard (canario de pila)
    //   fs:[0x30] = errno privado del hilo (0)
    const std::uint64_t effective_tid = (guest_tid != 0) ? guest_tid : kDefaultThreadSelf;
    write_u64(tcb + 0x00, reinterpret_cast<std::uint64_t>(tcb));
    write_u64(tcb + 0x08, reinterpret_cast<std::uint64_t>(dtv));
    write_u64(tcb + 0x10, effective_tid);
    write_u64(tcb + 0x28, kDefaultStackCanary);
    write_u64(tcb + 0x30, 0);

    block_base_ = mem;
    total_allocated_bytes_ = alloc_bytes;
    tls_start_ptr_ = tls_start;
    tcb_ptr_ = tcb;
    dtv_ptr_ = dtv;
    tls_memsz_ = effective_memsz;
    tls_align_ = effective_align;
    aligned_tls_bytes_ = aligned_tls;
    guest_tid_ = effective_tid;
    return true;
}

bool TlsContext::add_tls_module(
    std::uint64_t module_id,
    const std::uint8_t* init_data,
    std::size_t init_len,
    std::uint64_t tls_memsz,
    std::uint64_t tls_align,
    std::string& out_error) {
    if (block_base_ == nullptr || dtv_ptr_ == nullptr) {
        out_error = "TlsContext::add_tls_module: TlsContext no inicializado";
        return false;
    }
    if (module_id < 2 || module_id > kMaxDtvModules) {
        out_error = "TlsContext::add_tls_module: module_id fuera de rango [2..31]";
        return false;
    }

    // Si el mismo module_id ya existia (re-carga), liberamos el bloque anterior.
    for (auto it = dynamic_modules_.begin(); it != dynamic_modules_.end(); ++it) {
        if (it->module_id == module_id) {
            if (it->raw_base != nullptr) {
                VirtualFree(it->raw_base, 0, MEM_RELEASE);
            }
            dynamic_modules_.erase(it);
            break;
        }
    }

    const std::uint64_t effective_align = std::clamp<std::uint64_t>(
        (tls_align != 0 && (tls_align & (tls_align - 1)) == 0) ? tls_align : 16,
        16,
        4096);
    const std::uint64_t effective_memsz = std::max<std::uint64_t>(std::max<std::uint64_t>(tls_memsz, init_len), 16);
    const std::uint64_t aligned_memsz = align_up_u64(effective_memsz, effective_align);
    const std::size_t alloc_bytes =
        static_cast<std::size_t>((aligned_memsz + 0xFFF) & ~std::uint64_t(0xFFF));

    // VirtualAlloc garantiza alineacion a 64 KiB y relleno inicial a cero (.tbss).
    auto* mem = static_cast<std::uint8_t*>(
        VirtualAlloc(nullptr, alloc_bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (mem == nullptr) {
        out_error = "TlsContext::add_tls_module: VirtualAlloc fallo";
        return false;
    }

    DynamicTlsModule mod{};
    mod.module_id = module_id;
    mod.raw_base = mem;
    mod.tls_start = mem;
    mod.alloc_bytes = alloc_bytes;
    mod.memsz = effective_memsz;
    mod.align = effective_align;
    if (init_data != nullptr && init_len > 0) {
        std::memcpy(mem, init_data, init_len);
        mod.init_template.assign(init_data, init_data + init_len);
    }

    // Actualiza la entrada `dtv[module_id]` usada por `R_X86_64_DTPMOD64` +
    // `__tls_get_addr({module_id, offset})` e incrementa la generacion `dtv[0]`.
    const std::uint64_t new_gen = read_u64(dtv_ptr_) + 1;
    write_u64(dtv_ptr_, new_gen);
    write_u64(dtv_ptr_ + module_id * sizeof(std::uint64_t), reinterpret_cast<std::uint64_t>(mem));

    dynamic_modules_.push_back(std::move(mod));
    return true;
}

bool TlsContext::clone_for_thread(
    std::uint64_t guest_tid,
    TlsContext& out_clone,
    std::string& out_error) const {
    if (!is_initialized()) {
        out_error = "TlsContext::clone_for_thread: contexto maestro no inicializado";
        return false;
    }
    // Cada hilo secundario recibe su propia copia de PT_TLS (eboot.bin + PRX),
    // TCB, tabla DTV privada, canario, errno y `guest_tid` unico en `fs:[0x10]`.
    if (!out_clone.initialize(
            main_init_template_.empty() ? nullptr : main_init_template_.data(),
            main_init_template_.size(),
            tls_memsz_,
            tls_align_,
            out_error,
            guest_tid)) {
        return false;
    }
    for (const auto& mod : dynamic_modules_) {
        if (!out_clone.add_tls_module(
                mod.module_id,
                mod.init_template.empty() ? nullptr : mod.init_template.data(),
                mod.init_template.size(),
                mod.memsz,
                mod.align,
                out_error)) {
            out_clone.shutdown();
            return false;
        }
    }
    return true;
}

void TlsContext::set_guest_tid(std::uint64_t guest_tid) noexcept {
    guest_tid_ = guest_tid;
    if (tcb_ptr_ != nullptr) {
        write_u64(tcb_ptr_ + 0x10, guest_tid);
    }
}

void TlsContext::shutdown() {
    for (auto& mod : dynamic_modules_) {
        if (mod.raw_base != nullptr) {
            VirtualFree(mod.raw_base, 0, MEM_RELEASE);
            mod.raw_base = nullptr;
            mod.tls_start = nullptr;
        }
    }
    dynamic_modules_.clear();
    main_init_template_.clear();

    if (block_base_ != nullptr) {
        VirtualFree(block_base_, 0, MEM_RELEASE);
        block_base_ = nullptr;
    }
    total_allocated_bytes_ = 0;
    tls_start_ptr_ = nullptr;
    tcb_ptr_ = nullptr;
    dtv_ptr_ = nullptr;
    tls_memsz_ = 0;
    tls_align_ = 16;
    aligned_tls_bytes_ = 0;
    guest_tid_ = kDefaultThreadSelf;
}

std::uint64_t TlsContext::dtv_generation() const noexcept {
    if (dtv_ptr_ == nullptr) {
        return 0;
    }
    return read_u64(dtv_ptr_);
}

std::uint64_t TlsContext::dtv_entry(std::uint64_t module_id) const noexcept {
    if (dtv_ptr_ == nullptr || module_id > kMaxDtvModules) {
        return 0;
    }
    return read_u64(dtv_ptr_ + module_id * sizeof(std::uint64_t));
}

std::uint64_t TlsContext::module_tls_start(std::uint64_t module_id) const noexcept {
    if (module_id == 0 || module_id > kMaxDtvModules) {
        return 0;
    }
    if (module_id == 1) {
        return tls_start_address();
    }
    return dtv_entry(module_id);
}

std::size_t TlsContext::module_count() const noexcept {
    if (block_base_ == nullptr) {
        return 0;
    }
    return 1 + dynamic_modules_.size();
}

void* TlsContext::resolve_fs_offset(std::int64_t disp, std::size_t access_bytes) const noexcept {
    if (block_base_ == nullptr || tcb_ptr_ == nullptr || access_bytes == 0) {
        return nullptr;
    }

    // Variante II x86-64 ELF ABI: el registro FS apunta al TCB.
    //   - disp < 0  -> variables `thread_local` en `.tdata`/`.tbss`, almacenadas
    //                  inmediatamente antes del TCB: [tls_start .. TCB).
    //   - disp >= 0 -> campos del TCB (self, DTV, tid, canario fs:[0x28], errno fs:[0x30]).
    const auto tls_start_addr = reinterpret_cast<std::uintptr_t>(tls_start_ptr_);
    const auto block_end_addr = reinterpret_cast<std::uintptr_t>(block_base_) + total_allocated_bytes_;

    if (disp < 0) {
        if (disp == INT64_MIN) {
            return nullptr;
        }
        const auto back = static_cast<std::uint64_t>(-disp);
        if (back < access_bytes || back > aligned_tls_bytes_) {
            return nullptr;
        }
    } else {
        const auto forward = static_cast<std::uint64_t>(disp);
        if (forward > kTcbReserveBytes || access_bytes > kTcbReserveBytes - forward) {
            return nullptr;
        }
    }

    const auto tcb_addr = reinterpret_cast<std::uintptr_t>(tcb_ptr_);
    const std::uintptr_t target_addr =
        (disp < 0)
            ? (tcb_addr - static_cast<std::uintptr_t>(-disp))
            : (tcb_addr + static_cast<std::uintptr_t>(disp));
    const auto min_addr = tls_start_addr;
    const auto max_addr = tcb_addr + kTcbReserveBytes;
    if (target_addr < min_addr || target_addr > max_addr || target_addr > block_end_addr ||
        access_bytes > block_end_addr - target_addr ||
        access_bytes > max_addr - target_addr) {
        return nullptr;
    }
    return reinterpret_cast<void*>(target_addr);
}

bool TlsContext::read_fs_u64(std::int64_t disp, std::uint64_t& out_val) const noexcept {
    void* ptr = resolve_fs_offset(disp, sizeof(std::uint64_t));
    if (ptr == nullptr) {
        return false;
    }
    out_val = read_u64(static_cast<const std::uint8_t*>(ptr));
    return true;
}

bool TlsContext::write_fs_u64(std::int64_t disp, std::uint64_t val) noexcept {
    void* ptr = resolve_fs_offset(disp, sizeof(std::uint64_t));
    if (ptr == nullptr) {
        return false;
    }
    write_u64(static_cast<std::uint8_t*>(ptr), val);
    return true;
}

} // namespace yotei::abi
