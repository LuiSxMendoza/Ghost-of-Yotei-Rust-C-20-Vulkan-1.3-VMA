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

constexpr std::size_t kTcbReserveBytes = 512;
constexpr std::size_t kDtvReserveBytes = 64;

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
    shutdown();
}

bool TlsContext::initialize(
    const std::uint8_t* init_data,
    std::size_t init_len,
    std::uint64_t tls_memsz,
    std::uint64_t tls_align,
    std::string& out_error) {
    shutdown();

    // Variante II x86-64 ELF ABI:
    //   [tls_start = TCB - aligned_tls_bytes .. TCB) -> plantilla .tdata + .tbss
    //   [TCB .. TCB + kTcbReserveBytes)             -> TCB (self, dtv, canary fs:[0x28], errno)
    //   [DTV .. DTV + kDtvReserveBytes)             -> tabla DTV minima
    const std::uint64_t effective_align = std::clamp<std::uint64_t>(
        (tls_align != 0 && (tls_align & (tls_align - 1)) == 0) ? tls_align : 16,
        16,
        4096);
    const std::uint64_t effective_memsz = std::max<std::uint64_t>(tls_memsz, init_len);
    const std::uint64_t aligned_tls = align_up_u64(effective_memsz, effective_align);

    const std::size_t raw_total =
        static_cast<std::size_t>(aligned_tls) + kTcbReserveBytes + kDtvReserveBytes;
    const std::size_t alloc_bytes = (raw_total + 0xFFF) & ~std::size_t(0xFFF);

    // VirtualAlloc entrega memoria inicializada a cero, cubriendo .tbss automaticamente.
    auto* mem = static_cast<std::uint8_t*>(
        VirtualAlloc(nullptr, alloc_bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (mem == nullptr) {
        out_error = "VirtualAlloc fallo al reservar TlsContext";
        return false;
    }

    std::uint8_t* tls_start = mem;
    std::uint8_t* tcb = mem + aligned_tls;
    std::uint8_t* dtv = tcb + kTcbReserveBytes;

    if (init_data != nullptr && init_len > 0) {
        std::memcpy(tls_start, init_data, init_len);
    }

    // DTV minima de PS5/FreeBSD: gen=1, modulo 1 apunta al bloque TLS estatico.
    write_u64(dtv + 0x00, 1);
    write_u64(dtv + 0x08, reinterpret_cast<std::uint64_t>(tls_start));
    write_u64(dtv + 0x10, reinterpret_cast<std::uint64_t>(tls_start));

    // Campos estandar del TCB PS5/FreeBSD relativos a `fs:`:
    //   fs:[0x00] = self_ptr (TCB)
    //   fs:[0x08] = dtv_ptr
    //   fs:[0x10] = pthread_self sintetico
    //   fs:[0x28] = __stack_chk_guard (canario de pila)
    //   fs:[0x30] = errno por hilo (0)
    write_u64(tcb + 0x00, reinterpret_cast<std::uint64_t>(tcb));
    write_u64(tcb + 0x08, reinterpret_cast<std::uint64_t>(dtv));
    write_u64(tcb + 0x10, kDefaultThreadSelf);
    write_u64(tcb + 0x28, kDefaultStackCanary);
    write_u64(tcb + 0x30, 0);

    block_base_ = mem;
    total_allocated_bytes_ = alloc_bytes;
    tls_start_ptr_ = tls_start;
    tcb_ptr_ = tcb;
    tls_memsz_ = effective_memsz;
    aligned_tls_bytes_ = aligned_tls;
    return true;
}

void TlsContext::shutdown() {
    if (block_base_ != nullptr) {
        VirtualFree(block_base_, 0, MEM_RELEASE);
        block_base_ = nullptr;
    }
    total_allocated_bytes_ = 0;
    tls_start_ptr_ = nullptr;
    tcb_ptr_ = nullptr;
    tls_memsz_ = 0;
    aligned_tls_bytes_ = 0;
}

void* TlsContext::resolve_fs_offset(std::int64_t disp, std::size_t access_bytes) const noexcept {
    if (block_base_ == nullptr || tcb_ptr_ == nullptr || access_bytes == 0) {
        return nullptr;
    }

    const auto base_addr = reinterpret_cast<std::uintptr_t>(block_base_);
    const auto end_addr = base_addr + total_allocated_bytes_;
    const auto tcb_addr = reinterpret_cast<std::int64_t>(tcb_ptr_);

    if (disp < 0 && static_cast<std::uint64_t>(-disp) > static_cast<std::uint64_t>(tcb_addr)) {
        return nullptr;
    }

    const auto target_addr = static_cast<std::uintptr_t>(tcb_addr + disp);
    if (target_addr < base_addr || target_addr > end_addr || access_bytes > (end_addr - target_addr)) {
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
