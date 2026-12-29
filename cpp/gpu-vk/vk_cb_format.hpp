// Decodificacion y mapeo de formatos RDNA2 (GFX10/GFX10.3 `CB_COLORn_INFO`) a Vulkan 1.3.
//
// Centraliza:
// - `CbFormatCaps`: capacidades reales del `VkPhysicalDevice` para uso dual CB/MRT + UAV2D + blit.
// - Decodificacion de bits [6:2] (formato), [10:8] (number_type) y [12:11] (comp_swap).
// - Reticulo monotono `join_surface_vk_format` (promocion a `R16G16B16A16_SFLOAT` ante conflicto).
// - Utilidades de BPP, conversion f16->f32 / f32->f16, linear->sRGB y decodificacion de pixeles
//   para capturas PNG y trazas `YOTEI_TRACE_FRAME=1`.

#pragma once

#include <volk.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <string>

namespace yotei::gpu {

struct CbColorInfoDecoded {
    std::uint8_t format = 0;      // bits [6:2]
    std::uint8_t number_type = 0; // bits [10:8] (0=UNORM, 1=SNORM, 4=UINT, 5=SINT, 6=SRGB, 7=FLOAT)
    std::uint8_t comp_swap = 0;   // bits [12:11]
    std::uint32_t raw = 0;
};

inline CbColorInfoDecoded decode_cb_color_info(std::uint32_t raw) noexcept {
    return CbColorInfoDecoded{
        static_cast<std::uint8_t>((raw >> 2u) & 0x1Fu),
        static_cast<std::uint8_t>((raw >> 8u) & 0x07u),
        static_cast<std::uint8_t>((raw >> 11u) & 0x03u),
        raw,
    };
}

inline constexpr VkFormatFeatureFlags kRequiredDualCbFeatures =
    VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT |
    VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BLEND_BIT |
    VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT |
    VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT |
    VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT |
    VK_FORMAT_FEATURE_TRANSFER_SRC_BIT |
    VK_FORMAT_FEATURE_TRANSFER_DST_BIT |
    VK_FORMAT_FEATURE_BLIT_SRC_BIT |
    VK_FORMAT_FEATURE_BLIT_DST_BIT;

/// Fase 25: flags minimos para superficies Depth/Stencil en `depth_surface_cache_` (sin STORAGE_BIT).
inline constexpr VkFormatFeatureFlags kRequiredDepthFeatures =
    VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT |
    VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT |
    VK_FORMAT_FEATURE_TRANSFER_SRC_BIT |
    VK_FORMAT_FEATURE_TRANSFER_DST_BIT;

/// Fase 28: flags minimos para texturas comprimidas BCn (`BC6H`/`BC7`) solo muestreo + transferencia.
inline constexpr VkFormatFeatureFlags kRequiredSampledBcFeatures =
    VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT |
    VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT |
    VK_FORMAT_FEATURE_TRANSFER_DST_BIT;

struct CbFormatCaps {
    VkPhysicalDevice physical_device = VK_NULL_HANDLE;
    VkFormat fallback_unorm = VK_FORMAT_R8G8B8A8_UNORM;
    VkFormat hdr_f16 = VK_FORMAT_R8G8B8A8_UNORM;
    bool supports_hdr_f16 = false;
    bool supports_r8_unorm = false;
    bool supports_r8_snorm = false;
    bool supports_r8g8_unorm = false;
    bool supports_r8g8_snorm = false;
    bool supports_r8g8b8a8_unorm = false;
    bool supports_r8g8b8a8_snorm = false;
    bool supports_r16_unorm = false;
    bool supports_r16_snorm = false;
    bool supports_r16_sfloat = false;
    bool supports_r16g16_unorm = false;
    bool supports_r16g16_snorm = false;
    bool supports_r16g16_sfloat = false;
    bool supports_r16g16b16a16_unorm = false;
    bool supports_r16g16b16a16_snorm = false;
    bool supports_b10g11r11_ufloat = false;
    bool supports_r32_sfloat = false;
    bool supports_r32g32_sfloat = false;
    bool supports_r32g32b32a32_sfloat = false;
    /// Fase 25: formatos depth/stencil soportados por el dispositivo fisico.
    VkFormat depth_f32 = VK_FORMAT_UNDEFINED;
    VkFormat depth_f32_s8 = VK_FORMAT_UNDEFINED;
    VkFormat depth_u16 = VK_FORMAT_UNDEFINED;
    /// Fase 28/29: formatos BC1..BC7 muestreados nativamente en hardware.
    bool supports_bc1_rgba_unorm = false;
    bool supports_bc1_rgba_srgb = false;
    bool supports_bc2_unorm = false;
    bool supports_bc2_srgb = false;
    bool supports_bc3_unorm = false;
    bool supports_bc3_srgb = false;
    bool supports_bc4_unorm = false;
    bool supports_bc4_snorm = false;
    bool supports_bc5_unorm = false;
    bool supports_bc5_snorm = false;
    bool supports_bc6h_ufloat = false;
    bool supports_bc6h_sfloat = false;
    bool supports_bc7_unorm = false;
    bool supports_bc7_srgb = false;

    static bool check_dual(VkPhysicalDevice phys, VkFormat fmt) noexcept {
        if (phys == VK_NULL_HANDLE || fmt == VK_FORMAT_UNDEFINED) {
            return false;
        }
        VkFormatProperties props{};
        vkGetPhysicalDeviceFormatProperties(phys, fmt, &props);
        return (props.optimalTilingFeatures & kRequiredDualCbFeatures) == kRequiredDualCbFeatures;
    }

    static bool check_depth(VkPhysicalDevice phys, VkFormat fmt) noexcept {
        if (phys == VK_NULL_HANDLE || fmt == VK_FORMAT_UNDEFINED) {
            return false;
        }
        VkFormatProperties props{};
        vkGetPhysicalDeviceFormatProperties(phys, fmt, &props);
        return (props.optimalTilingFeatures & kRequiredDepthFeatures) == kRequiredDepthFeatures;
    }

    static bool check_sampled_bc(VkPhysicalDevice phys, VkFormat fmt) noexcept {
        if (phys == VK_NULL_HANDLE || fmt == VK_FORMAT_UNDEFINED) {
            return false;
        }
        VkFormatProperties props{};
        vkGetPhysicalDeviceFormatProperties(phys, fmt, &props);
        return (props.optimalTilingFeatures & kRequiredSampledBcFeatures) == kRequiredSampledBcFeatures;
    }

    static CbFormatCaps query(VkPhysicalDevice phys) noexcept {
        CbFormatCaps c{};
        c.physical_device = phys;
        c.supports_r8_unorm = check_dual(phys, VK_FORMAT_R8_UNORM);
        c.supports_r8_snorm = check_dual(phys, VK_FORMAT_R8_SNORM);
        c.supports_r8g8_unorm = check_dual(phys, VK_FORMAT_R8G8_UNORM);
        c.supports_r8g8_snorm = check_dual(phys, VK_FORMAT_R8G8_SNORM);
        c.supports_r8g8b8a8_unorm = check_dual(phys, VK_FORMAT_R8G8B8A8_UNORM);
        c.supports_r8g8b8a8_snorm = check_dual(phys, VK_FORMAT_R8G8B8A8_SNORM);
        c.supports_r16_unorm = check_dual(phys, VK_FORMAT_R16_UNORM);
        c.supports_r16_snorm = check_dual(phys, VK_FORMAT_R16_SNORM);
        c.supports_r16_sfloat = check_dual(phys, VK_FORMAT_R16_SFLOAT);
        c.supports_r16g16_unorm = check_dual(phys, VK_FORMAT_R16G16_UNORM);
        c.supports_r16g16_snorm = check_dual(phys, VK_FORMAT_R16G16_SNORM);
        c.supports_r16g16_sfloat = check_dual(phys, VK_FORMAT_R16G16_SFLOAT);
        c.supports_r16g16b16a16_unorm = check_dual(phys, VK_FORMAT_R16G16B16A16_UNORM);
        c.supports_r16g16b16a16_snorm = check_dual(phys, VK_FORMAT_R16G16B16A16_SNORM);
        c.supports_hdr_f16 = check_dual(phys, VK_FORMAT_R16G16B16A16_SFLOAT);
        c.supports_b10g11r11_ufloat = check_dual(phys, VK_FORMAT_B10G11R11_UFLOAT_PACK32);
        c.supports_r32_sfloat = check_dual(phys, VK_FORMAT_R32_SFLOAT);
        c.supports_r32g32_sfloat = check_dual(phys, VK_FORMAT_R32G32_SFLOAT);
        c.supports_r32g32b32a32_sfloat = check_dual(phys, VK_FORMAT_R32G32B32A32_SFLOAT);
        c.hdr_f16 = c.supports_hdr_f16 ? VK_FORMAT_R16G16B16A16_SFLOAT : VK_FORMAT_R8G8B8A8_UNORM;
        c.depth_f32 = check_depth(phys, VK_FORMAT_D32_SFLOAT) ? VK_FORMAT_D32_SFLOAT : VK_FORMAT_UNDEFINED;
        c.depth_f32_s8 = check_depth(phys, VK_FORMAT_D32_SFLOAT_S8_UINT) ? VK_FORMAT_D32_SFLOAT_S8_UINT : VK_FORMAT_UNDEFINED;
        c.depth_u16 = check_depth(phys, VK_FORMAT_D16_UNORM) ? VK_FORMAT_D16_UNORM : VK_FORMAT_UNDEFINED;
        if (c.depth_f32 == VK_FORMAT_UNDEFINED && c.depth_f32_s8 != VK_FORMAT_UNDEFINED) {
            c.depth_f32 = c.depth_f32_s8;
        }
        if (c.depth_u16 == VK_FORMAT_UNDEFINED) {
            c.depth_u16 = c.depth_f32;
        }
        c.supports_bc1_rgba_unorm = check_sampled_bc(phys, VK_FORMAT_BC1_RGBA_UNORM_BLOCK);
        c.supports_bc1_rgba_srgb = check_sampled_bc(phys, VK_FORMAT_BC1_RGBA_SRGB_BLOCK);
        c.supports_bc2_unorm = check_sampled_bc(phys, VK_FORMAT_BC2_UNORM_BLOCK);
        c.supports_bc2_srgb = check_sampled_bc(phys, VK_FORMAT_BC2_SRGB_BLOCK);
        c.supports_bc3_unorm = check_sampled_bc(phys, VK_FORMAT_BC3_UNORM_BLOCK);
        c.supports_bc3_srgb = check_sampled_bc(phys, VK_FORMAT_BC3_SRGB_BLOCK);
        c.supports_bc4_unorm = check_sampled_bc(phys, VK_FORMAT_BC4_UNORM_BLOCK);
        c.supports_bc4_snorm = check_sampled_bc(phys, VK_FORMAT_BC4_SNORM_BLOCK);
        c.supports_bc5_unorm = check_sampled_bc(phys, VK_FORMAT_BC5_UNORM_BLOCK);
        c.supports_bc5_snorm = check_sampled_bc(phys, VK_FORMAT_BC5_SNORM_BLOCK);
        c.supports_bc6h_ufloat = check_sampled_bc(phys, VK_FORMAT_BC6H_UFLOAT_BLOCK);
        c.supports_bc6h_sfloat = check_sampled_bc(phys, VK_FORMAT_BC6H_SFLOAT_BLOCK);
        c.supports_bc7_unorm = check_sampled_bc(phys, VK_FORMAT_BC7_UNORM_BLOCK);
        c.supports_bc7_srgb = check_sampled_bc(phys, VK_FORMAT_BC7_SRGB_BLOCK);
        return c;
    }

    bool supports(VkFormat fmt) const noexcept {
        switch (fmt) {
            case VK_FORMAT_R8_UNORM: return supports_r8_unorm;
            case VK_FORMAT_R8_SNORM: return supports_r8_snorm;
            case VK_FORMAT_R8G8_UNORM: return supports_r8g8_unorm;
            case VK_FORMAT_R8G8_SNORM: return supports_r8g8_snorm;
            case VK_FORMAT_R8G8B8A8_UNORM: return supports_r8g8b8a8_unorm;
            case VK_FORMAT_R8G8B8A8_SNORM: return supports_r8g8b8a8_snorm;
            case VK_FORMAT_R16_UNORM: return supports_r16_unorm;
            case VK_FORMAT_R16_SNORM: return supports_r16_snorm;
            case VK_FORMAT_R16_SFLOAT: return supports_r16_sfloat;
            case VK_FORMAT_R16G16_UNORM: return supports_r16g16_unorm;
            case VK_FORMAT_R16G16_SNORM: return supports_r16g16_snorm;
            case VK_FORMAT_R16G16_SFLOAT: return supports_r16g16_sfloat;
            case VK_FORMAT_R16G16B16A16_UNORM: return supports_r16g16b16a16_unorm;
            case VK_FORMAT_R16G16B16A16_SNORM: return supports_r16g16b16a16_snorm;
            case VK_FORMAT_R16G16B16A16_SFLOAT: return supports_hdr_f16;
            case VK_FORMAT_B10G11R11_UFLOAT_PACK32: return supports_b10g11r11_ufloat;
            case VK_FORMAT_R32_SFLOAT: return supports_r32_sfloat;
            case VK_FORMAT_R32G32_SFLOAT: return supports_r32g32_sfloat;
            case VK_FORMAT_R32G32B32A32_SFLOAT: return supports_r32g32b32a32_sfloat;
            default: return false;
        }
    }

    VkFormat safe_or_hdr(VkFormat candidate) const noexcept {
        return supports(candidate) ? candidate : hdr_f16;
    }
};

/// Fase 28/29: mapea formatos `T#` PS5 BC1..BC7 (`0xA9..0xB6`) a `VkFormat` nativo.
inline VkFormat map_tsharp_bcn_to_vk_format(
    std::uint16_t tsharp_fmt,
    const CbFormatCaps& caps,
    bool bc_feature_enabled) noexcept {
    if (!bc_feature_enabled) {
        return VK_FORMAT_UNDEFINED;
    }
    switch (tsharp_fmt) {
        case 0xA9u: return caps.supports_bc1_rgba_unorm ? VK_FORMAT_BC1_RGBA_UNORM_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xAAu: return caps.supports_bc1_rgba_srgb ? VK_FORMAT_BC1_RGBA_SRGB_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xABu: return caps.supports_bc2_unorm ? VK_FORMAT_BC2_UNORM_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xACu: return caps.supports_bc2_srgb ? VK_FORMAT_BC2_SRGB_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xADu: return caps.supports_bc3_unorm ? VK_FORMAT_BC3_UNORM_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xAEu: return caps.supports_bc3_srgb ? VK_FORMAT_BC3_SRGB_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xAFu: return caps.supports_bc4_unorm ? VK_FORMAT_BC4_UNORM_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xB0u: return caps.supports_bc4_snorm ? VK_FORMAT_BC4_SNORM_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xB1u: return caps.supports_bc5_unorm ? VK_FORMAT_BC5_UNORM_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xB2u: return caps.supports_bc5_snorm ? VK_FORMAT_BC5_SNORM_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xB3u: return caps.supports_bc6h_ufloat ? VK_FORMAT_BC6H_UFLOAT_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xB4u: return caps.supports_bc6h_sfloat ? VK_FORMAT_BC6H_SFLOAT_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xB5u: return caps.supports_bc7_unorm ? VK_FORMAT_BC7_UNORM_BLOCK : VK_FORMAT_UNDEFINED;
        case 0xB6u: return caps.supports_bc7_srgb ? VK_FORMAT_BC7_SRGB_BLOCK : VK_FORMAT_UNDEFINED;
        default: return VK_FORMAT_UNDEFINED;
    }
}

inline std::uint32_t vk_format_bcn_block_bytes(VkFormat fmt) noexcept {
    switch (fmt) {
        case VK_FORMAT_BC1_RGBA_UNORM_BLOCK:
        case VK_FORMAT_BC1_RGBA_SRGB_BLOCK:
        case VK_FORMAT_BC4_UNORM_BLOCK:
        case VK_FORMAT_BC4_SNORM_BLOCK:
            return 8u;
        case VK_FORMAT_BC2_UNORM_BLOCK:
        case VK_FORMAT_BC2_SRGB_BLOCK:
        case VK_FORMAT_BC3_UNORM_BLOCK:
        case VK_FORMAT_BC3_SRGB_BLOCK:
        case VK_FORMAT_BC5_UNORM_BLOCK:
        case VK_FORMAT_BC5_SNORM_BLOCK:
        case VK_FORMAT_BC6H_UFLOAT_BLOCK:
        case VK_FORMAT_BC6H_SFLOAT_BLOCK:
        case VK_FORMAT_BC7_UNORM_BLOCK:
        case VK_FORMAT_BC7_SRGB_BLOCK:
            return 16u;
        default:
            return 0u;
    }
}

inline bool vk_format_is_bcn(VkFormat fmt) noexcept {
    return vk_format_bcn_block_bytes(fmt) != 0u;
}

/// Fase 28: convierte `SQ_IMG_RSRC_WORD3[11:0]` (`dst_sel`) a `VkComponentMapping`.
inline VkComponentMapping decode_tsharp_dst_sel_to_vk_swizzle(std::uint16_t dst_sel) noexcept {
    if (dst_sel == 0u || dst_sel == 0x0FACu) {
        return {
            VK_COMPONENT_SWIZZLE_IDENTITY,
            VK_COMPONENT_SWIZZLE_IDENTITY,
            VK_COMPONENT_SWIZZLE_IDENTITY,
            VK_COMPONENT_SWIZZLE_IDENTITY,
        };
    }
    auto map_sel = [](std::uint32_t sel) noexcept -> VkComponentSwizzle {
        switch (sel & 0x7u) {
            case 0u: return VK_COMPONENT_SWIZZLE_ZERO;
            case 1u: return VK_COMPONENT_SWIZZLE_ONE;
            case 4u: return VK_COMPONENT_SWIZZLE_R;
            case 5u: return VK_COMPONENT_SWIZZLE_G;
            case 6u: return VK_COMPONENT_SWIZZLE_B;
            case 7u: return VK_COMPONENT_SWIZZLE_A;
            default: return VK_COMPONENT_SWIZZLE_IDENTITY;
        }
    };
    return {
        map_sel(dst_sel & 0x7u),
        map_sel((dst_sel >> 3u) & 0x7u),
        map_sel((dst_sel >> 6u) & 0x7u),
        map_sel((dst_sel >> 9u) & 0x7u),
    };
}

/// Mapea un `CB_COLORn_INFO` crudo RDNA2 a un `VkFormat` dual CB+UAV seguro.
/// Nunca devuelve `_SRGB` ni formatos enteros (`UINT`/`SINT`); en esos casos y en `fmt=9`
/// (`COLOR_2_10_10_10`, `0x10008024` de `libSceVideoOut`) o desconocidos promueve a `caps.hdr_f16`.
inline VkFormat map_cb_color_info_to_vk_format(std::uint32_t raw, const CbFormatCaps& caps) noexcept {
    if (raw == 0u) {
        return VK_FORMAT_UNDEFINED;
    }
    const CbColorInfoDecoded d = decode_cb_color_info(raw);
    if (d.format == 0u) {
        return caps.hdr_f16;
    }
    // UINT(4), SINT(5) y SRGB(6) se promueven a FP16 lineal para evitar vistas incompatibles con UAV/blend.
    if (d.number_type == 4u || d.number_type == 5u || d.number_type == 6u) {
        return caps.hdr_f16;
    }

    VkFormat cand = caps.hdr_f16;
    switch (d.format) {
        case 1u: // COLOR_8
            if (d.number_type == 0u) cand = VK_FORMAT_R8_UNORM;
            else if (d.number_type == 1u) cand = VK_FORMAT_R8_SNORM;
            break;
        case 2u: // COLOR_16
            if (d.number_type == 0u) cand = VK_FORMAT_R16_UNORM;
            else if (d.number_type == 1u) cand = VK_FORMAT_R16_SNORM;
            else if (d.number_type == 7u) cand = VK_FORMAT_R16_SFLOAT;
            break;
        case 3u: // COLOR_8_8
            if (d.number_type == 0u) cand = VK_FORMAT_R8G8_UNORM;
            else if (d.number_type == 1u) cand = VK_FORMAT_R8G8_SNORM;
            break;
        case 4u: // COLOR_32
            if (d.number_type == 7u) cand = VK_FORMAT_R32_SFLOAT;
            break;
        case 5u: // COLOR_16_16
            if (d.number_type == 0u) cand = VK_FORMAT_R16G16_UNORM;
            else if (d.number_type == 1u) cand = VK_FORMAT_R16G16_SNORM;
            else if (d.number_type == 7u) cand = VK_FORMAT_R16G16_SFLOAT;
            break;
        case 6u: // COLOR_10_11_11
            if (d.number_type == 7u) cand = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
            break;
        case 9u: // COLOR_2_10_10_10 (VideoOut 0x10008024: sin STORAGE_IMAGE_BIT en A2R10G10B10)
            cand = caps.hdr_f16;
            break;
        case 10u: // COLOR_8_8_8_8
            if (d.number_type == 0u && d.comp_swap == 0u) cand = VK_FORMAT_R8G8B8A8_UNORM;
            else if (d.number_type == 1u && d.comp_swap == 0u) cand = VK_FORMAT_R8G8B8A8_SNORM;
            break;
        case 11u: // COLOR_32_32
            if (d.number_type == 7u) cand = VK_FORMAT_R32G32_SFLOAT;
            break;
        case 12u: // COLOR_16_16_16_16
            if (d.number_type == 7u) cand = VK_FORMAT_R16G16B16A16_SFLOAT;
            else if (d.number_type == 0u) cand = VK_FORMAT_R16G16B16A16_UNORM;
            else if (d.number_type == 1u) cand = VK_FORMAT_R16G16B16A16_SNORM;
            break;
        case 14u: // COLOR_32_32_32_32
            if (d.number_type == 7u) cand = VK_FORMAT_R32G32B32A32_SFLOAT;
            break;
        default:
            cand = caps.hdr_f16;
            break;
    }
    return caps.safe_or_hdr(cand);
}

/// Reticulo monotono por VA: cualquier conflicto entre dos formatos concretos distintos
/// promueve al elemento absorbente `caps.hdr_f16` (evita ping-pong de recreacion por frame).
inline VkFormat join_surface_vk_format(VkFormat a, VkFormat b, const CbFormatCaps& caps) noexcept {
    if (a == VK_FORMAT_UNDEFINED) return b;
    if (b == VK_FORMAT_UNDEFINED) return a;
    if (a == b) return a;
    return caps.hdr_f16;
}

inline bool vk_format_is_depth_stencil(VkFormat fmt) noexcept {
    switch (fmt) {
        case VK_FORMAT_D16_UNORM:
        case VK_FORMAT_D32_SFLOAT:
        case VK_FORMAT_D24_UNORM_S8_UINT:
        case VK_FORMAT_D32_SFLOAT_S8_UINT:
        case VK_FORMAT_D16_UNORM_S8_UINT:
            return true;
        default:
            return false;
    }
}

inline bool vk_format_has_stencil(VkFormat fmt) noexcept {
    switch (fmt) {
        case VK_FORMAT_D24_UNORM_S8_UINT:
        case VK_FORMAT_D32_SFLOAT_S8_UINT:
        case VK_FORMAT_D16_UNORM_S8_UINT:
            return true;
        default:
            return false;
    }
}

/// Fase 25: mapea `DB_Z_INFO` + `DB_STENCIL_INFO` crudos RDNA2/GFX10.3 a un `VkFormat` depth/stencil.
/// `DB_Z_INFO[2:0]`: `1=Z_16`, `2=Z_24`, `3=Z_32_FLOAT`, `4=Z_16_FLOAT`. `DB_STENCIL_INFO[2:0]`: `1=STENCIL_8`.
inline VkFormat map_db_info_to_vk_format(
    std::uint32_t db_z_info,
    std::uint32_t db_stencil_info,
    const CbFormatCaps& caps) noexcept {
    const std::uint32_t z_fmt = db_z_info & 0x7u;
    const std::uint32_t s_fmt = db_stencil_info & 0x7u;
    if (s_fmt != 0u) {
        return (caps.depth_f32_s8 != VK_FORMAT_UNDEFINED) ? caps.depth_f32_s8 : caps.depth_f32;
    }
    switch (z_fmt) {
        case 1u: // Z_16
        case 4u: // Z_16_FLOAT
            return caps.depth_u16;
        case 2u: // Z_24
            return (caps.depth_f32_s8 != VK_FORMAT_UNDEFINED) ? caps.depth_f32_s8 : caps.depth_f32;
        case 3u: // Z_32_FLOAT
            return caps.depth_f32;
        default:
            return VK_FORMAT_UNDEFINED;
    }
}

inline std::uint32_t vk_format_bytes_per_pixel(VkFormat fmt) noexcept {
    switch (fmt) {
        case VK_FORMAT_R8_UNORM:
        case VK_FORMAT_R8_SNORM:
            return 1u;
        case VK_FORMAT_R8G8_UNORM:
        case VK_FORMAT_R8G8_SNORM:
        case VK_FORMAT_R16_UNORM:
        case VK_FORMAT_R16_SNORM:
        case VK_FORMAT_R16_SFLOAT:
            return 2u;
        case VK_FORMAT_R8G8B8A8_UNORM:
        case VK_FORMAT_R8G8B8A8_SNORM:
        case VK_FORMAT_B8G8R8A8_UNORM:
        case VK_FORMAT_B8G8R8A8_SRGB:
        case VK_FORMAT_R16G16_UNORM:
        case VK_FORMAT_R16G16_SNORM:
        case VK_FORMAT_R16G16_SFLOAT:
        case VK_FORMAT_B10G11R11_UFLOAT_PACK32:
        case VK_FORMAT_R32_SFLOAT:
            return 4u;
        case VK_FORMAT_R16G16B16A16_UNORM:
        case VK_FORMAT_R16G16B16A16_SNORM:
        case VK_FORMAT_R16G16B16A16_SFLOAT:
        case VK_FORMAT_R32G32_SFLOAT:
            return 8u;
        case VK_FORMAT_R32G32B32A32_SFLOAT:
            return 16u;
        default:
            return 4u;
    }
}

inline const char* vk_format_short_name(VkFormat fmt) noexcept {
    switch (fmt) {
        case VK_FORMAT_UNDEFINED: return "UNDEF";
        case VK_FORMAT_R8_UNORM: return "R8_UNORM";
        case VK_FORMAT_R8_SNORM: return "R8_SNORM";
        case VK_FORMAT_R8G8_UNORM: return "R8G8_UNORM";
        case VK_FORMAT_R8G8_SNORM: return "R8G8_SNORM";
        case VK_FORMAT_R8G8B8A8_UNORM: return "RGBA8_UNORM";
        case VK_FORMAT_R8G8B8A8_SNORM: return "RGBA8_SNORM";
        case VK_FORMAT_B8G8R8A8_UNORM: return "BGRA8_UNORM";
        case VK_FORMAT_B8G8R8A8_SRGB: return "BGRA8_SRGB";
        case VK_FORMAT_R16_UNORM: return "R16_UNORM";
        case VK_FORMAT_R16_SNORM: return "R16_SNORM";
        case VK_FORMAT_R16_SFLOAT: return "R16_SFLOAT";
        case VK_FORMAT_R16G16_UNORM: return "RG16_UNORM";
        case VK_FORMAT_R16G16_SNORM: return "RG16_SNORM";
        case VK_FORMAT_R16G16_SFLOAT: return "RG16_SFLOAT";
        case VK_FORMAT_R16G16B16A16_UNORM: return "RGBA16_UNORM";
        case VK_FORMAT_R16G16B16A16_SNORM: return "RGBA16_SNORM";
        case VK_FORMAT_R16G16B16A16_SFLOAT: return "RGBA16_SFLOAT";
        case VK_FORMAT_B10G11R11_UFLOAT_PACK32: return "B10G11R11_UFLOAT";
        case VK_FORMAT_R32_SFLOAT: return "R32_SFLOAT";
        case VK_FORMAT_R32G32_SFLOAT: return "RG32_SFLOAT";
        case VK_FORMAT_R32G32B32A32_SFLOAT: return "RGBA32_SFLOAT";
        default: return "UNKNOWN";
    }
}

inline float f16_to_f32(std::uint16_t h) noexcept {
    const std::uint32_t sign = static_cast<std::uint32_t>(h & 0x8000u) << 16u;
    std::uint32_t exp = (h >> 10u) & 0x1Fu;
    std::uint32_t mant = h & 0x03FFu;
    std::uint32_t bits = 0u;
    if (exp == 0u) {
        if (mant == 0u) {
            bits = sign;
        } else {
            exp = 113u;
            while ((mant & 0x0400u) == 0u) {
                mant <<= 1u;
                --exp;
            }
            mant &= 0x03FFu;
            bits = sign | (exp << 23u) | (mant << 13u);
        }
    } else if (exp == 31u) {
        bits = sign | 0x7F800000u | (mant << 13u);
    } else {
        bits = sign | ((exp + 112u) << 23u) | (mant << 13u);
    }
    float out = 0.0f;
    std::memcpy(&out, &bits, sizeof(out));
    return out;
}

inline std::uint16_t f32_to_f16(float f) noexcept {
    std::uint32_t bits = 0u;
    std::memcpy(&bits, &f, sizeof(bits));
    const std::uint16_t sign = static_cast<std::uint16_t>((bits >> 16u) & 0x8000u);
    const std::int32_t exp = static_cast<std::int32_t>((bits >> 23u) & 0xFFu) - 127 + 15;
    std::uint32_t mant = bits & 0x007FFFFFu;
    if (exp <= 0) {
        if (exp < -10) return sign;
        mant = (mant | 0x00800000u) >> static_cast<std::uint32_t>(1 - exp);
        return static_cast<std::uint16_t>(sign | ((mant + 0x00001000u) >> 13u));
    }
    if (exp >= 31) {
        if ((bits & 0x7F800000u) == 0x7F800000u && mant != 0u) {
            return static_cast<std::uint16_t>(sign | 0x7E00u);
        }
        return static_cast<std::uint16_t>(sign | 0x7C00u);
    }
    return static_cast<std::uint16_t>(sign | ((static_cast<std::uint32_t>(exp) << 10u) + ((mant + 0x00001000u) >> 13u)));
}

inline float decode_ufloat_11(std::uint32_t v) noexcept {
    const std::uint32_t exp = (v >> 6u) & 0x1Fu;
    const std::uint32_t mant = v & 0x3Fu;
    if (exp == 0u) {
        return std::ldexp(static_cast<float>(mant), -20);
    }
    if (exp == 31u) {
        return mant == 0u ? 65504.0f : 0.0f;
    }
    return std::ldexp(1.0f + static_cast<float>(mant) / 64.0f, static_cast<int>(exp) - 15);
}

inline float decode_ufloat_10(std::uint32_t v) noexcept {
    const std::uint32_t exp = (v >> 5u) & 0x1Fu;
    const std::uint32_t mant = v & 0x1Fu;
    if (exp == 0u) {
        return std::ldexp(static_cast<float>(mant), -19);
    }
    if (exp == 31u) {
        return mant == 0u ? 65504.0f : 0.0f;
    }
    return std::ldexp(1.0f + static_cast<float>(mant) / 32.0f, static_cast<int>(exp) - 15);
}

inline std::uint8_t linear_to_srgb_u8(float x) noexcept {
    if (!std::isfinite(x) || x <= 0.0f) {
        return 0u;
    }
    if (x >= 1.0f) {
        return 255u;
    }
    const float s = (x <= 0.0031308f) ? (12.92f * x) : (1.055f * std::pow(x, 1.0f / 2.4f) - 0.055f);
    const float clamped = std::clamp(s, 0.0f, 1.0f);
    return static_cast<std::uint8_t>(std::lround(clamped * 255.0f));
}

inline void decode_pixel_to_linear_rgba(
    const std::uint8_t* p,
    VkFormat fmt,
    float out[4]) noexcept {
    out[0] = out[1] = out[2] = 0.0f;
    out[3] = 1.0f;
    switch (fmt) {
        case VK_FORMAT_R8_UNORM:
            out[0] = static_cast<float>(p[0]) / 255.0f;
            break;
        case VK_FORMAT_R8_SNORM:
            out[0] = std::max(-1.0f, static_cast<float>(static_cast<std::int8_t>(p[0])) / 127.0f);
            break;
        case VK_FORMAT_R8G8_UNORM:
            out[0] = static_cast<float>(p[0]) / 255.0f;
            out[1] = static_cast<float>(p[1]) / 255.0f;
            break;
        case VK_FORMAT_R8G8_SNORM:
            out[0] = std::max(-1.0f, static_cast<float>(static_cast<std::int8_t>(p[0])) / 127.0f);
            out[1] = std::max(-1.0f, static_cast<float>(static_cast<std::int8_t>(p[1])) / 127.0f);
            break;
        case VK_FORMAT_R8G8B8A8_UNORM:
            out[0] = static_cast<float>(p[0]) / 255.0f;
            out[1] = static_cast<float>(p[1]) / 255.0f;
            out[2] = static_cast<float>(p[2]) / 255.0f;
            out[3] = static_cast<float>(p[3]) / 255.0f;
            break;
        case VK_FORMAT_R8G8B8A8_SNORM:
            out[0] = std::max(-1.0f, static_cast<float>(static_cast<std::int8_t>(p[0])) / 127.0f);
            out[1] = std::max(-1.0f, static_cast<float>(static_cast<std::int8_t>(p[1])) / 127.0f);
            out[2] = std::max(-1.0f, static_cast<float>(static_cast<std::int8_t>(p[2])) / 127.0f);
            out[3] = std::max(-1.0f, static_cast<float>(static_cast<std::int8_t>(p[3])) / 127.0f);
            break;
        case VK_FORMAT_B8G8R8A8_UNORM:
        case VK_FORMAT_B8G8R8A8_SRGB:
            out[0] = static_cast<float>(p[2]) / 255.0f;
            out[1] = static_cast<float>(p[1]) / 255.0f;
            out[2] = static_cast<float>(p[0]) / 255.0f;
            out[3] = static_cast<float>(p[3]) / 255.0f;
            break;
        case VK_FORMAT_R16_UNORM: {
            std::uint16_t u = 0u;
            std::memcpy(&u, p, 2u);
            out[0] = static_cast<float>(u) / 65535.0f;
            break;
        }
        case VK_FORMAT_R16_SNORM: {
            std::int16_t s = 0;
            std::memcpy(&s, p, 2u);
            out[0] = std::max(-1.0f, static_cast<float>(s) / 32767.0f);
            break;
        }
        case VK_FORMAT_R16_SFLOAT: {
            std::uint16_t h = 0u;
            std::memcpy(&h, p, 2u);
            out[0] = f16_to_f32(h);
            break;
        }
        case VK_FORMAT_R16G16_UNORM: {
            std::uint16_t u[2]{};
            std::memcpy(u, p, 4u);
            out[0] = static_cast<float>(u[0]) / 65535.0f;
            out[1] = static_cast<float>(u[1]) / 65535.0f;
            break;
        }
        case VK_FORMAT_R16G16_SNORM: {
            std::int16_t s[2]{};
            std::memcpy(s, p, 4u);
            out[0] = std::max(-1.0f, static_cast<float>(s[0]) / 32767.0f);
            out[1] = std::max(-1.0f, static_cast<float>(s[1]) / 32767.0f);
            break;
        }
        case VK_FORMAT_R16G16_SFLOAT: {
            std::uint16_t h[2]{};
            std::memcpy(h, p, 4u);
            out[0] = f16_to_f32(h[0]);
            out[1] = f16_to_f32(h[1]);
            break;
        }
        case VK_FORMAT_R16G16B16A16_UNORM: {
            std::uint16_t u[4]{};
            std::memcpy(u, p, 8u);
            out[0] = static_cast<float>(u[0]) / 65535.0f;
            out[1] = static_cast<float>(u[1]) / 65535.0f;
            out[2] = static_cast<float>(u[2]) / 65535.0f;
            out[3] = static_cast<float>(u[3]) / 65535.0f;
            break;
        }
        case VK_FORMAT_R16G16B16A16_SNORM: {
            std::int16_t s[4]{};
            std::memcpy(s, p, 8u);
            out[0] = std::max(-1.0f, static_cast<float>(s[0]) / 32767.0f);
            out[1] = std::max(-1.0f, static_cast<float>(s[1]) / 32767.0f);
            out[2] = std::max(-1.0f, static_cast<float>(s[2]) / 32767.0f);
            out[3] = std::max(-1.0f, static_cast<float>(s[3]) / 32767.0f);
            break;
        }
        case VK_FORMAT_R16G16B16A16_SFLOAT: {
            std::uint16_t h[4]{};
            std::memcpy(h, p, 8u);
            out[0] = f16_to_f32(h[0]);
            out[1] = f16_to_f32(h[1]);
            out[2] = f16_to_f32(h[2]);
            out[3] = f16_to_f32(h[3]);
            break;
        }
        case VK_FORMAT_B10G11R11_UFLOAT_PACK32: {
            std::uint32_t packed = 0u;
            std::memcpy(&packed, p, 4u);
            out[0] = decode_ufloat_11(packed & 0x7FFu);
            out[1] = decode_ufloat_11((packed >> 11u) & 0x7FFu);
            out[2] = decode_ufloat_10((packed >> 22u) & 0x3FFu);
            out[3] = 1.0f;
            break;
        }
        case VK_FORMAT_R32_SFLOAT:
            std::memcpy(&out[0], p, 4u);
            break;
        case VK_FORMAT_R32G32_SFLOAT:
            std::memcpy(&out[0], p, 8u);
            break;
        case VK_FORMAT_R32G32B32A32_SFLOAT:
            std::memcpy(&out[0], p, 16u);
            break;
        default:
            out[0] = static_cast<float>(p[0]) / 255.0f;
            out[1] = static_cast<float>(p[1]) / 255.0f;
            out[2] = static_cast<float>(p[2]) / 255.0f;
            out[3] = static_cast<float>(p[3]) / 255.0f;
            break;
    }
}

/// Self-check rapido en Debug `--run` para verificar el reticulo, mapeo RDNA2 y conversion FP16->sRGB.
inline bool run_cb_format_self_check(const CbFormatCaps& caps, std::string& out_error) {
    auto fail = [&](const char* msg) {
        out_error = msg;
        return false;
    };
    if (map_cb_color_info_to_vk_format(0u, caps) != VK_FORMAT_UNDEFINED) {
        return fail("cb_format self-check: raw=0 debe ser VK_FORMAT_UNDEFINED");
    }
    if (map_cb_color_info_to_vk_format(0x10008024u, caps) != caps.hdr_f16) {
        return fail("cb_format self-check: fmt=9 (VideoOut) debe promover a hdr_f16");
    }
    if (map_cb_color_info_to_vk_format(0x00050410u, caps) != caps.hdr_f16) {
        return fail("cb_format self-check: fmt=4 UINT debe promover a hdr_f16");
    }
    if (join_surface_vk_format(VK_FORMAT_R8G8B8A8_UNORM, caps.hdr_f16, caps) != caps.hdr_f16) {
        return fail("cb_format self-check: join(RGBA8, hdr_f16) debe ser hdr_f16");
    }
    if (join_surface_vk_format(VK_FORMAT_R8_UNORM, VK_FORMAT_R16_SFLOAT, caps) != caps.hdr_f16) {
        return fail("cb_format self-check: join(R8, R16F) debe absorber a hdr_f16");
    }
    // Verifica que un valor lineal chico (sRGB=1..2 -> ~0.0003035..0.000607) sobrevive en f16->linear->sRGB.
    const float lin_srgb1 = 0.000303527f;
    const float lin_srgb2 = 0.000607054f;
    const std::uint16_t h1 = f32_to_f16(lin_srgb1);
    const std::uint16_t h2 = f32_to_f16(lin_srgb2);
    if (linear_to_srgb_u8(f16_to_f32(h1)) != 1u || linear_to_srgb_u8(f16_to_f32(h2)) != 2u) {
        return fail("cb_format self-check: round-trip f32->f16->f32->sRGB fallo para {1,2}");
    }
    if (f32_to_f16(1.9999f) != 0x4000u) {
        return fail("cb_format self-check: carry de redondeo f32_to_f16(1.9999f) != 0x4000 (2.0f)");
    }
    if (vk_format_bytes_per_pixel(VK_FORMAT_R16G16B16A16_SFLOAT) != 8u ||
        vk_format_bytes_per_pixel(VK_FORMAT_B10G11R11_UFLOAT_PACK32) != 4u ||
        vk_format_bytes_per_pixel(VK_FORMAT_R8_UNORM) != 1u) {
        return fail("cb_format self-check: BPP inconsistente");
    }
    if (caps.depth_f32 != VK_FORMAT_UNDEFINED &&
        map_db_info_to_vk_format(0x80000183u, 0x20000180u, caps) != caps.depth_f32) {
        return fail("cb_format self-check: Z_32_FLOAT sin stencil no mapeo a depth_f32");
    }
    if (caps.depth_f32_s8 != VK_FORMAT_UNDEFINED &&
        map_db_info_to_vk_format(0xA0000183u, 0x20000181u, caps) != caps.depth_f32_s8) {
        return fail("cb_format self-check: Z_32_FLOAT + STENCIL_8 no mapeo a depth_f32_s8");
    }
    if (map_db_info_to_vk_format(0u, 0u, caps) != VK_FORMAT_UNDEFINED) {
        return fail("cb_format self-check: DB vacio debe ser VK_FORMAT_UNDEFINED");
    }
    return true;
}

} // namespace yotei::gpu
