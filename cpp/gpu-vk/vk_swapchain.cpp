// Implementacion del swapchain Vulkan 1.3 (Dynamic Rendering + synchronization2).

#include "gpu-vk/vk_swapchain.hpp"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <limits>
#include <map>
#include <sstream>
#include <unordered_set>

namespace yotei::gpu {

namespace {

VkSurfaceFormatKHR choose_surface_format(const std::vector<VkSurfaceFormatKHR>& formats) {
    for (const auto& f : formats) {
        if (f.format == VK_FORMAT_B8G8R8A8_SRGB && f.colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR) {
            return f;
        }
    }
    for (const auto& f : formats) {
        if (f.format == VK_FORMAT_B8G8R8A8_UNORM && f.colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR) {
            return f;
        }
    }
    return formats.front();
}

VkPresentModeKHR choose_present_mode(const std::vector<VkPresentModeKHR>& modes, bool prefer_mailbox) {
    if (prefer_mailbox) {
        for (VkPresentModeKHR m : modes) {
            if (m == VK_PRESENT_MODE_MAILBOX_KHR) {
                return m;
            }
        }
    }
    return VK_PRESENT_MODE_FIFO_KHR;
}

VkExtent2D choose_extent(const VkSurfaceCapabilitiesKHR& caps, const Win32Window& window) {
    if (caps.currentExtent.width != (std::numeric_limits<std::uint32_t>::max)()) {
        return caps.currentExtent;
    }
    VkExtent2D ext{};
    ext.width = std::clamp(window.width(), caps.minImageExtent.width, caps.maxImageExtent.width);
    ext.height = std::clamp(window.height(), caps.minImageExtent.height, caps.maxImageExtent.height);
    return ext;
}

// Fase 14: escritor PNG RGBA8 minimalista sin dependencias externas (bloques DEFLATE
// sin compresion + CRC32 + Adler32) para guardar capturas de verificacion de CB0.
std::uint32_t crc32_ieee(const std::uint8_t* data, std::size_t len) {
    std::uint32_t c = 0xFFFFFFFFu;
    for (std::size_t i = 0; i < len; ++i) {
        c ^= data[i];
        for (int k = 0; k < 8; ++k) {
            c = (c >> 1) ^ (0xEDB88320u & (0u - (c & 1u)));
        }
    }
    return ~c;
}

void append_be32(std::vector<std::uint8_t>& out, std::uint32_t v) {
    out.push_back(static_cast<std::uint8_t>((v >> 24) & 0xFFu));
    out.push_back(static_cast<std::uint8_t>((v >> 16) & 0xFFu));
    out.push_back(static_cast<std::uint8_t>((v >> 8) & 0xFFu));
    out.push_back(static_cast<std::uint8_t>(v & 0xFFu));
}

void append_png_chunk(std::vector<std::uint8_t>& out,
                      const char type[4],
                      const std::uint8_t* payload,
                      std::size_t len) {
    append_be32(out, static_cast<std::uint32_t>(len));
    const std::size_t type_pos = out.size();
    out.insert(out.end(), type, type + 4);
    if (len > 0 && payload != nullptr) {
        out.insert(out.end(), payload, payload + len);
    }
    const std::uint32_t crc = crc32_ieee(out.data() + type_pos, 4u + len);
    append_be32(out, crc);
}

bool write_rgba8_png(const std::string& path,
                     std::uint32_t width,
                     std::uint32_t height,
                     const std::vector<std::uint8_t>& rgba) {
    if (width == 0 || height == 0 || rgba.size() < static_cast<std::size_t>(width) * height * 4u) {
        return false;
    }
    const std::size_t row_bytes = static_cast<std::size_t>(width) * 4u;
    std::vector<std::uint8_t> raw;
    raw.reserve(static_cast<std::size_t>(height) * (1u + row_bytes));
    for (std::uint32_t y = 0; y < height; ++y) {
        raw.push_back(0u);
        const std::uint8_t* row = rgba.data() + static_cast<std::size_t>(y) * row_bytes;
        raw.insert(raw.end(), row, row + row_bytes);
    }
    std::vector<std::uint8_t> zlib;
    zlib.reserve(raw.size() + (raw.size() / 65535u + 1u) * 5u + 6u);
    zlib.push_back(0x78u);
    zlib.push_back(0x01u);
    std::uint32_t s1 = 1u;
    std::uint32_t s2 = 0u;
    std::size_t pos = 0;
    while (pos < raw.size()) {
        const std::size_t chunk = std::min<std::size_t>(65535u, raw.size() - pos);
        const bool is_last = (pos + chunk == raw.size());
        zlib.push_back(is_last ? 0x01u : 0x00u);
        const std::uint16_t len16 = static_cast<std::uint16_t>(chunk);
        const std::uint16_t nlen16 = static_cast<std::uint16_t>(~len16);
        zlib.push_back(static_cast<std::uint8_t>(len16 & 0xFFu));
        zlib.push_back(static_cast<std::uint8_t>((len16 >> 8) & 0xFFu));
        zlib.push_back(static_cast<std::uint8_t>(nlen16 & 0xFFu));
        zlib.push_back(static_cast<std::uint8_t>((nlen16 >> 8) & 0xFFu));
        zlib.insert(zlib.end(), raw.begin() + static_cast<std::ptrdiff_t>(pos),
                    raw.begin() + static_cast<std::ptrdiff_t>(pos + chunk));
        for (std::size_t i = 0; i < chunk; ++i) {
            s1 = (s1 + raw[pos + i]) % 65521u;
            s2 = (s2 + s1) % 65521u;
        }
        pos += chunk;
    }
    append_be32(zlib, (s2 << 16) | s1);

    std::vector<std::uint8_t> png;
    const std::uint8_t sig[8] = {137, 80, 78, 71, 13, 10, 26, 10};
    png.insert(png.end(), sig, sig + 8);
    std::vector<std::uint8_t> ihdr;
    append_be32(ihdr, width);
    append_be32(ihdr, height);
    ihdr.push_back(8u);
    ihdr.push_back(6u);
    ihdr.push_back(0u);
    ihdr.push_back(0u);
    ihdr.push_back(0u);
    append_png_chunk(png, "IHDR", ihdr.data(), ihdr.size());
    append_png_chunk(png, "IDAT", zlib.data(), zlib.size());
    append_png_chunk(png, "IEND", nullptr, 0);

    std::ofstream ofs(path, std::ios::binary | std::ios::trunc);
    if (!ofs.is_open()) {
        return false;
    }
    ofs.write(reinterpret_cast<const char*>(png.data()), static_cast<std::streamsize>(png.size()));
    return ofs.good();
}

} // namespace

VkSwapchain::~VkSwapchain() {
    shutdown();
}

bool VkSwapchain::initialize(const VkContext& ctx, const Win32Window& window, const VkSwapchainConfig& config) {
    shutdown();
    last_error_.clear();

    if (!ctx.is_initialized()) {
        last_error_ = "VkContext no esta inicializado";
        return false;
    }
    if (!ctx.surface_enabled() || !ctx.swapchain_enabled()) {
        last_error_ = "WSI/VK_KHR_swapchain no habilitados en VkContext";
        return false;
    }
    if (!window.is_valid()) {
        last_error_ = "Win32Window no es valida";
        return false;
    }

    ctx_ = &ctx;
    cb_format_caps_ = CbFormatCaps::query(ctx_->physical_device());
    rdna2_tex_format_ = cb_format_caps_.hdr_f16;
    config_ = config;
    current_frame_ = 0;
    frame_counter_ = 0;
    guest_blit_counter_ = 0;
    pm4_draw_counter_ = 0;
    pm4_indexed_draw_counter_ = 0;
    pm4_draw_indirect_vk_counter_ = 0;
    pm4_draw_indirect_multi_vk_counter_ = 0;
    pm4_draw_indirect_ssbo_counter_ = 0;
    pm4_draw_indirect_cpu_counter_ = 0;
    pm4_draw_indirect_miss_counter_ = 0;
    pm4_bcn_native_upload_counter_ = 0;
    pm4_dispatch_counter_ = 0;
    pm4_descriptor_bind_counter_ = 0;
    pm4_dispatch_cap_drop_counter_ = 0;
    pm4_draw_cap_drop_counter_ = 0;
    supports_transfer_dst_ = false;
    needs_recreate_ = false;

    VkWin32SurfaceCreateInfoKHR sci{};
    sci.sType = VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR;
    sci.hinstance = window.hinstance();
    sci.hwnd = window.hwnd();

    const VkResult sr = vkCreateWin32SurfaceKHR(ctx_->instance(), &sci, nullptr, &surface_);
    if (sr != VK_SUCCESS) {
        last_error_ = "vkCreateWin32SurfaceKHR fallo (VkResult=" + std::to_string(static_cast<int>(sr)) + ")";
        shutdown();
        return false;
    }

    const auto present_fam = ctx_->find_present_queue_family(surface_);
    if (!present_fam.has_value()) {
        last_error_ = "No existe familia de colas compatible con presentacion en la superficie Win32";
        shutdown();
        return false;
    }
    present_queue_family_ = *present_fam;
    if (present_queue_family_ == ctx_->graphics_queue_family()) {
        present_queue_ = ctx_->graphics_queue();
    } else {
        vkGetDeviceQueue(ctx_->device(), present_queue_family_, 0, &present_queue_);
    }

    if (!create_frame_sync_and_commands()) {
        shutdown();
        return false;
    }
    if (!create_swapchain_resources(window, VK_NULL_HANDLE)) {
        shutdown();
        return false;
    }
    return true;
}

bool VkSwapchain::create_frame_sync_and_commands() {
    const VkDevice dev = ctx_->device();

    VkCommandPoolCreateInfo pool_ci{};
    pool_ci.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
    pool_ci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    pool_ci.queueFamilyIndex = ctx_->graphics_queue_family();

    VkSemaphoreCreateInfo sem_ci{};
    sem_ci.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;

    VkFenceCreateInfo fence_ci{};
    fence_ci.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO;
    fence_ci.flags = VK_FENCE_CREATE_SIGNALED_BIT;

    for (std::uint32_t i = 0; i < kMaxFramesInFlight; ++i) {
        if (vkCreateCommandPool(dev, &pool_ci, nullptr, &command_pools_[i]) != VK_SUCCESS) {
            last_error_ = "vkCreateCommandPool fallo";
            return false;
        }
        VkCommandBufferAllocateInfo alloc_ci{};
        alloc_ci.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
        alloc_ci.commandPool = command_pools_[i];
        alloc_ci.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        alloc_ci.commandBufferCount = 1;
        if (vkAllocateCommandBuffers(dev, &alloc_ci, &command_buffers_[i]) != VK_SUCCESS) {
            last_error_ = "vkAllocateCommandBuffers fallo";
            return false;
        }
        if (vkCreateSemaphore(dev, &sem_ci, nullptr, &image_available_semaphores_[i]) != VK_SUCCESS) {
            last_error_ = "vkCreateSemaphore(image_available) fallo";
            return false;
        }
        if (vkCreateFence(dev, &fence_ci, nullptr, &in_flight_fences_[i]) != VK_SUCCESS) {
            last_error_ = "vkCreateFence fallo";
            return false;
        }
    }
    return true;
}

void VkSwapchain::destroy_frame_sync_and_commands() noexcept {
    if (ctx_ == nullptr || ctx_->device() == VK_NULL_HANDLE) {
        return;
    }
    const VkDevice dev = ctx_->device();
    for (std::uint32_t i = 0; i < kMaxFramesInFlight; ++i) {
        if (in_flight_fences_[i] != VK_NULL_HANDLE) {
            vkDestroyFence(dev, in_flight_fences_[i], nullptr);
            in_flight_fences_[i] = VK_NULL_HANDLE;
        }
        if (image_available_semaphores_[i] != VK_NULL_HANDLE) {
            vkDestroySemaphore(dev, image_available_semaphores_[i], nullptr);
            image_available_semaphores_[i] = VK_NULL_HANDLE;
        }
        if (command_pools_[i] != VK_NULL_HANDLE) {
            vkDestroyCommandPool(dev, command_pools_[i], nullptr);
            command_pools_[i] = VK_NULL_HANDLE;
            command_buffers_[i] = VK_NULL_HANDLE;
        }
    }
}

bool VkSwapchain::create_swapchain_resources(const Win32Window& window, VkSwapchainKHR old_swapchain) {
    const VkPhysicalDevice phys = ctx_->physical_device();
    const VkDevice dev = ctx_->device();

    VkSurfaceCapabilitiesKHR caps{};
    if (vkGetPhysicalDeviceSurfaceCapabilitiesKHR(phys, surface_, &caps) != VK_SUCCESS) {
        last_error_ = "vkGetPhysicalDeviceSurfaceCapabilitiesKHR fallo";
        return false;
    }

    std::uint32_t format_count = 0;
    vkGetPhysicalDeviceSurfaceFormatsKHR(phys, surface_, &format_count, nullptr);
    if (format_count == 0) {
        last_error_ = "La superficie no expone formatos soportados";
        return false;
    }
    std::vector<VkSurfaceFormatKHR> formats(format_count);
    vkGetPhysicalDeviceSurfaceFormatsKHR(phys, surface_, &format_count, formats.data());

    std::uint32_t mode_count = 0;
    vkGetPhysicalDeviceSurfacePresentModesKHR(phys, surface_, &mode_count, nullptr);
    std::vector<VkPresentModeKHR> modes(mode_count);
    if (mode_count > 0) {
        vkGetPhysicalDeviceSurfacePresentModesKHR(phys, surface_, &mode_count, modes.data());
    }

    const VkExtent2D chosen_extent = choose_extent(caps, window);
    if (chosen_extent.width == 0 || chosen_extent.height == 0) {
        extent_ = chosen_extent;
        return true; // Minimizada: se diferira la creacion hasta restaurar tamano.
    }

    const VkSurfaceFormatKHR chosen_fmt = choose_surface_format(formats);
    const VkPresentModeKHR chosen_mode = choose_present_mode(modes, config_.prefer_mailbox);

    std::uint32_t desired_images = caps.minImageCount + 1;
    if (caps.maxImageCount > 0 && desired_images > caps.maxImageCount) {
        desired_images = caps.maxImageCount;
    }

    VkSwapchainCreateInfoKHR ci{};
    ci.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR;
    ci.surface = surface_;
    ci.minImageCount = desired_images;
    ci.imageFormat = chosen_fmt.format;
    ci.imageColorSpace = chosen_fmt.colorSpace;
    ci.imageExtent = chosen_extent;
    ci.imageArrayLayers = 1;
    // Fase 9: solicitamos TRANSFER_DST_BIT si la superficie y los formatos soportan blit
    // para poder hacer `vkCmdBlitImage` directo del framebuffer invitado al swapchain.
    VkFormatProperties dst_fmt_props{};
    vkGetPhysicalDeviceFormatProperties(phys, chosen_fmt.format, &dst_fmt_props);
    const bool src_blit_ok = cb_format_caps_.supports_r8g8b8a8_unorm;
    const bool blit_formats_ok =
        src_blit_ok &&
        ((dst_fmt_props.optimalTilingFeatures & VK_FORMAT_FEATURE_BLIT_DST_BIT) != 0);
    supports_transfer_dst_ =
        config_.enable_transfer_dst &&
        ((caps.supportedUsageFlags & VK_IMAGE_USAGE_TRANSFER_DST_BIT) != 0) && blit_formats_ok;
    ci.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
                    (supports_transfer_dst_ ? VK_IMAGE_USAGE_TRANSFER_DST_BIT : 0u);

    const std::uint32_t queue_indices[2] = {ctx_->graphics_queue_family(), present_queue_family_};
    if (queue_indices[0] != queue_indices[1]) {
        ci.imageSharingMode = VK_SHARING_MODE_CONCURRENT;
        ci.queueFamilyIndexCount = 2;
        ci.pQueueFamilyIndices = queue_indices;
    } else {
        ci.imageSharingMode = VK_SHARING_MODE_EXCLUSIVE;
    }

    ci.preTransform = caps.currentTransform;
    ci.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
    ci.presentMode = chosen_mode;
    ci.clipped = VK_TRUE;
    ci.oldSwapchain = old_swapchain;

    VkSwapchainKHR new_swapchain = VK_NULL_HANDLE;
    const VkResult r = vkCreateSwapchainKHR(dev, &ci, nullptr, &new_swapchain);
    if (r != VK_SUCCESS) {
        last_error_ = "vkCreateSwapchainKHR fallo (VkResult=" + std::to_string(static_cast<int>(r)) + ")";
        return false;
    }

    // Destruimos views y old_swapchain tras crear el nuevo con exito.
    destroy_swapchain_resources();
    swapchain_ = new_swapchain;
    format_ = chosen_fmt.format;
    color_space_ = chosen_fmt.colorSpace;
    present_mode_ = chosen_mode;
    extent_ = chosen_extent;

    std::uint32_t count = 0;
    vkGetSwapchainImagesKHR(dev, swapchain_, &count, nullptr);
    images_.resize(count);
    vkGetSwapchainImagesKHR(dev, swapchain_, &count, images_.data());

    image_views_.resize(count, VK_NULL_HANDLE);
    render_finished_semaphores_.resize(count, VK_NULL_HANDLE);
    images_in_flight_.assign(count, VK_NULL_HANDLE);

    VkSemaphoreCreateInfo sem_ci{};
    sem_ci.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;

    for (std::uint32_t i = 0; i < count; ++i) {
        VkImageViewCreateInfo ivci{};
        ivci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        ivci.image = images_[i];
        ivci.viewType = VK_IMAGE_VIEW_TYPE_2D;
        ivci.format = format_;
        ivci.components = {
            VK_COMPONENT_SWIZZLE_IDENTITY,
            VK_COMPONENT_SWIZZLE_IDENTITY,
            VK_COMPONENT_SWIZZLE_IDENTITY,
            VK_COMPONENT_SWIZZLE_IDENTITY
        };
        ivci.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
        ivci.subresourceRange.baseMipLevel = 0;
        ivci.subresourceRange.levelCount = 1;
        ivci.subresourceRange.baseArrayLayer = 0;
        ivci.subresourceRange.layerCount = 1;

        if (vkCreateImageView(dev, &ivci, nullptr, &image_views_[i]) != VK_SUCCESS) {
            last_error_ = "vkCreateImageView fallo";
            return false;
        }
        if (vkCreateSemaphore(dev, &sem_ci, nullptr, &render_finished_semaphores_[i]) != VK_SUCCESS) {
            last_error_ = "vkCreateSemaphore(render_finished) fallo";
            return false;
        }
    }
    return true;
}

void VkSwapchain::destroy_swapchain_resources() noexcept {
    if (ctx_ == nullptr || ctx_->device() == VK_NULL_HANDLE) {
        return;
    }
    const VkDevice dev = ctx_->device();
    for (VkSemaphore sem : render_finished_semaphores_) {
        if (sem != VK_NULL_HANDLE) {
            vkDestroySemaphore(dev, sem, nullptr);
        }
    }
    render_finished_semaphores_.clear();
    images_in_flight_.clear();

    for (VkImageView iv : image_views_) {
        if (iv != VK_NULL_HANDLE) {
            vkDestroyImageView(dev, iv, nullptr);
        }
    }
    image_views_.clear();
    images_.clear();

    if (swapchain_ != VK_NULL_HANDLE) {
        vkDestroySwapchainKHR(dev, swapchain_, nullptr);
        swapchain_ = VK_NULL_HANDLE;
    }
}

bool VkSwapchain::recreate(const Win32Window& window) {
    if (ctx_ == nullptr || surface_ == VK_NULL_HANDLE) {
        return false;
    }
    if (window.width() == 0 || window.height() == 0) {
        return true;
    }
    ctx_->wait_idle();
    // Pasamos swapchain_ = VK_NULL_HANDLE como old_swapchain tras destruir el previo o
    // conservando oldSwapchain para que el driver libere recursos atomicamente.
    const VkSwapchainKHR old = swapchain_;
    // Nota: create_swapchain_resources destruye `old` dentro de destroy_swapchain_resources()
    // cuando `swapchain_` aun apunta a `old`.
    const bool ok = create_swapchain_resources(window, old);
    if (ok) {
        needs_recreate_ = false;
    }
    return ok;
}

bool VkSwapchain::render_frame(Win32Window& window, const VkLiftedPipeline* lifted_pipeline) {
    if (ctx_ == nullptr || surface_ == VK_NULL_HANDLE) {
        last_error_ = "VkSwapchain no esta inicializado";
        return false;
    }
    if (window.width() == 0 || window.height() == 0) {
        return true;
    }
    if (window.was_resized() || needs_recreate_ || swapchain_ == VK_NULL_HANDLE) {
        window.clear_resized_flag();
        if (!recreate(window)) {
            return false;
        }
        if (swapchain_ == VK_NULL_HANDLE) {
            return true;
        }
    }

    const VkDevice dev = ctx_->device();
    const VkFence frame_fence = in_flight_fences_[current_frame_];
    const VkResult wait_rc = wait_fence_pumped(dev, frame_fence, window, "render_frame:frame_fence");
    if (wait_rc != VK_SUCCESS) {
        return false;
    }
    // Resetear descriptor slots 2D/3D custom de `current_frame_` antes de liberar superficies CB0
    // retiradas cuyos command buffers en vuelo ya finalizaron.
    reset_custom_rdna2_slots();
    collect_retired_cb0_surfaces(false);
    collect_retired_hd_tex_surfaces(false);
    collect_retired_depth_surfaces(false);
    collect_retired_ssbo_buffers(false);
    ds_conv_next_slot_ = 0;
    ind_san_next_slot_ = 0;
    ind_multi_draw_next_cmd_ = 0;

    std::uint32_t image_index = 0;
    const VkResult acq = acquire_next_image_pumped(dev, window, &image_index);

    if (acq == VK_ERROR_OUT_OF_DATE_KHR) {
        needs_recreate_ = true;
        return recreate(window);
    }
    if (acq != VK_SUCCESS && acq != VK_SUBOPTIMAL_KHR) {
        if (last_error_.empty()) {
            last_error_ = "vkAcquireNextImageKHR fallo (VkResult=" + std::to_string(static_cast<int>(acq)) + ")";
        }
        return false;
    }

    // Si la imagen adquirida sigue vinculada a otro fence de frame in flight, esperamos antes de reusarla.
    if (images_in_flight_[image_index] != VK_NULL_HANDLE && images_in_flight_[image_index] != frame_fence) {
        const VkResult img_wait = wait_fence_pumped(
            dev, images_in_flight_[image_index], window, "render_frame:image_in_flight");
        if (img_wait != VK_SUCCESS) {
            return false;
        }
    }
    images_in_flight_[image_index] = frame_fence;

    if (vkResetFences(dev, 1, &frame_fence) != VK_SUCCESS) {
        last_error_ = "vkResetFences fallo";
        return false;
    }

    const VkCommandBuffer cmd = command_buffers_[current_frame_];
    if (vkResetCommandBuffer(cmd, 0) != VK_SUCCESS) {
        last_error_ = "vkResetCommandBuffer fallo";
        return false;
    }

    VkCommandBufferBeginInfo begin_ci{};
    begin_ci.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    begin_ci.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (vkBeginCommandBuffer(cmd, &begin_ci) != VK_SUCCESS) {
        last_error_ = "vkBeginCommandBuffer fallo";
        return false;
    }

    // Barrera 1 (synchronization2): UNDEFINED -> COLOR_ATTACHMENT_OPTIMAL.
    // srcStageMask coincide con el wait de image_available en COLOR_ATTACHMENT_OUTPUT_BIT.
    VkImageMemoryBarrier2 to_color{};
    to_color.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
    to_color.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
    to_color.srcAccessMask = 0;
    to_color.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
    to_color.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
    to_color.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    to_color.newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    to_color.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_color.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_color.image = images_[image_index];
    to_color.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

    VkDependencyInfo dep_to_color{};
    dep_to_color.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
    dep_to_color.imageMemoryBarrierCount = 1;
    dep_to_color.pImageMemoryBarriers = &to_color;
    vkCmdPipelineBarrier2(cmd, &dep_to_color);

    // Dynamic Rendering (Vulkan 1.3 core, sin VkRenderPass ni VkFramebuffer).
    const float pulse = 0.5f + 0.5f * std::sin(static_cast<float>(frame_counter_) * 0.08f);
    VkRenderingAttachmentInfo color_att{};
    color_att.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO;
    color_att.imageView = image_views_[image_index];
    color_att.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    color_att.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
    color_att.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    color_att.clearValue.color.float32[0] = 0.02f + 0.04f * pulse;
    color_att.clearValue.color.float32[1] = 0.05f + 0.16f * pulse;
    color_att.clearValue.color.float32[2] = 0.09f + 0.22f * pulse;
    color_att.clearValue.color.float32[3] = 1.0f;

    VkRenderingInfo rendering_info{};
    rendering_info.sType = VK_STRUCTURE_TYPE_RENDERING_INFO;
    rendering_info.renderArea = {{0, 0}, extent_};
    rendering_info.layerCount = 1;
    rendering_info.colorAttachmentCount = 1;
    rendering_info.pColorAttachments = &color_att;

    vkCmdBeginRendering(cmd, &rendering_info);
    if (lifted_pipeline != nullptr && lifted_pipeline->is_initialized()) {
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, lifted_pipeline->handle());

        VkViewport viewport{};
        viewport.x = 0.0f;
        viewport.y = 0.0f;
        viewport.width = static_cast<float>(extent_.width);
        viewport.height = static_cast<float>(extent_.height);
        viewport.minDepth = 0.0f;
        viewport.maxDepth = 1.0f;
        vkCmdSetViewport(cmd, 0, 1, &viewport);

        VkRect2D scissor{};
        scissor.offset = {0, 0};
        scissor.extent = extent_;
        vkCmdSetScissor(cmd, 0, 1, &scissor);

        const float aspect = (extent_.height > 0)
            ? (static_cast<float>(extent_.width) / static_cast<float>(extent_.height))
            : 1.0f;
        LiftedPushConstants pc{};
        pc.pulse = pulse;
        pc.scale_x = (aspect > 1.0f) ? (1.0f / aspect) : 1.0f;
        pc.offset_x = 0.06f * std::cos(static_cast<float>(frame_counter_) * 0.04f);
        pc.scale_y = 1.0f;
        vkCmdPushConstants(
            cmd,
            lifted_pipeline->layout(),
            VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT,
            0,
            sizeof(LiftedPushConstants),
            &pc);

        vkCmdDraw(cmd, 3, 1, 0, 0);
    }
    vkCmdEndRendering(cmd);

    // Barrera 2 (synchronization2): COLOR_ATTACHMENT_OPTIMAL -> PRESENT_SRC_KHR.
    VkImageMemoryBarrier2 to_present{};
    to_present.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
    to_present.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
    to_present.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
    to_present.dstStageMask = VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT;
    to_present.dstAccessMask = 0;
    to_present.oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    to_present.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
    to_present.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_present.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_present.image = images_[image_index];
    to_present.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

    VkDependencyInfo dep_to_present{};
    dep_to_present.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
    dep_to_present.imageMemoryBarrierCount = 1;
    dep_to_present.pImageMemoryBarriers = &to_present;
    vkCmdPipelineBarrier2(cmd, &dep_to_present);

    if (vkEndCommandBuffer(cmd) != VK_SUCCESS) {
        last_error_ = "vkEndCommandBuffer fallo";
        return false;
    }

    VkSemaphoreSubmitInfo wait_sem{};
    wait_sem.sType = VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO;
    wait_sem.semaphore = image_available_semaphores_[current_frame_];
    wait_sem.stageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;

    VkCommandBufferSubmitInfo cmd_info{};
    cmd_info.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO;
    cmd_info.commandBuffer = cmd;

    VkSemaphoreSubmitInfo signal_sem{};
    signal_sem.sType = VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO;
    signal_sem.semaphore = render_finished_semaphores_[image_index];
    signal_sem.stageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;

    VkSubmitInfo2 submit_info{};
    submit_info.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO_2;
    submit_info.waitSemaphoreInfoCount = 1;
    submit_info.pWaitSemaphoreInfos = &wait_sem;
    submit_info.commandBufferInfoCount = 1;
    submit_info.pCommandBufferInfos = &cmd_info;
    submit_info.signalSemaphoreInfoCount = 1;
    submit_info.pSignalSemaphoreInfos = &signal_sem;

    if (vkQueueSubmit2(ctx_->graphics_queue(), 1, &submit_info, frame_fence) != VK_SUCCESS) {
        last_error_ = "vkQueueSubmit2 fallo";
        return false;
    }

    VkSemaphore present_wait = render_finished_semaphores_[image_index];
    VkPresentInfoKHR present_info{};
    present_info.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR;
    present_info.waitSemaphoreCount = 1;
    present_info.pWaitSemaphores = &present_wait;
    present_info.swapchainCount = 1;
    present_info.pSwapchains = &swapchain_;
    present_info.pImageIndices = &image_index;

    const VkResult pres = vkQueuePresentKHR(present_queue_, &present_info);
    if (pres == VK_ERROR_OUT_OF_DATE_KHR || pres == VK_SUBOPTIMAL_KHR || window.was_resized()) {
        needs_recreate_ = true;
    } else if (pres != VK_SUCCESS) {
        last_error_ = "vkQueuePresentKHR fallo (VkResult=" + std::to_string(static_cast<int>(pres)) + ")";
        return false;
    }

    current_frame_ = (current_frame_ + 1) % kMaxFramesInFlight;
    ++frame_counter_;
    return true;
}

bool VkSwapchain::ensure_upload_slot(std::uint32_t slot_index, std::uint32_t width, std::uint32_t height) {
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr || slot_index >= kMaxFramesInFlight) {
        last_error_ = "VkContext/VMA no disponible para upload de framebuffer";
        return false;
    }
    UploadSlot& slot = upload_slots_[slot_index];
    const std::size_t bytes = static_cast<std::size_t>(width) * static_cast<std::size_t>(height) * 4u;
    if (slot.image != VK_NULL_HANDLE && slot.staging_buffer != VK_NULL_HANDLE &&
        slot.width == width && slot.height == height && slot.staging_bytes >= bytes) {
        return true;
    }

    VmaAllocator alloc = ctx_->allocator_handle();
    // El fence de `slot_index` ya fue esperado antes de entrar aqui, asi que es seguro recrear.
    if (slot.image != VK_NULL_HANDLE) {
        vmaDestroyImage(alloc, slot.image, slot.image_alloc);
        slot.image = VK_NULL_HANDLE;
        slot.image_alloc = nullptr;
    }
    if (slot.staging_buffer != VK_NULL_HANDLE) {
        vmaDestroyBuffer(alloc, slot.staging_buffer, slot.staging_alloc);
        slot.staging_buffer = VK_NULL_HANDLE;
        slot.staging_alloc = nullptr;
        slot.staging_mapped = nullptr;
        slot.staging_bytes = 0;
    }

    VkBufferCreateInfo bci{};
    bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
    bci.size = static_cast<VkDeviceSize>(bytes);
    bci.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
    bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

    VmaAllocationCreateInfo b_alloc_ci{};
    b_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO;
    b_alloc_ci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;

    VmaAllocationInfo b_info{};
    if (vmaCreateBuffer(alloc, &bci, &b_alloc_ci, &slot.staging_buffer, &slot.staging_alloc, &b_info) != VK_SUCCESS) {
        last_error_ = "vmaCreateBuffer fallo al crear staging RGBA8";
        return false;
    }
    slot.staging_mapped = b_info.pMappedData;
    slot.staging_bytes = bytes;

    VkImageCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.imageType = VK_IMAGE_TYPE_2D;
    ici.format = VK_FORMAT_R8G8B8A8_UNORM;
    ici.extent = {width, height, 1};
    ici.mipLevels = 1;
    ici.arrayLayers = 1;
    ici.samples = VK_SAMPLE_COUNT_1_BIT;
    ici.tiling = VK_IMAGE_TILING_OPTIMAL;
    ici.usage = VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;

    VmaAllocationCreateInfo i_alloc_ci{};
    i_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;

    if (vmaCreateImage(alloc, &ici, &i_alloc_ci, &slot.image, &slot.image_alloc, nullptr) != VK_SUCCESS) {
        vmaDestroyBuffer(alloc, slot.staging_buffer, slot.staging_alloc);
        slot.staging_buffer = VK_NULL_HANDLE;
        slot.staging_alloc = nullptr;
        slot.staging_mapped = nullptr;
        slot.staging_bytes = 0;
        last_error_ = "vmaCreateImage fallo al crear textura RGBA8 de origen";
        return false;
    }
    slot.width = width;
    slot.height = height;
    return true;
}

void VkSwapchain::destroy_upload_resources() noexcept {
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr) {
        return;
    }
    VmaAllocator alloc = ctx_->allocator_handle();
    for (auto& slot : upload_slots_) {
        if (slot.image != VK_NULL_HANDLE) {
            vmaDestroyImage(alloc, slot.image, slot.image_alloc);
            slot.image = VK_NULL_HANDLE;
            slot.image_alloc = nullptr;
        }
        if (slot.staging_buffer != VK_NULL_HANDLE) {
            vmaDestroyBuffer(alloc, slot.staging_buffer, slot.staging_alloc);
            slot.staging_buffer = VK_NULL_HANDLE;
            slot.staging_alloc = nullptr;
            slot.staging_mapped = nullptr;
            slot.staging_bytes = 0;
        }
        slot.width = 0;
        slot.height = 0;
    }
}

bool VkSwapchain::ensure_rdna2_descriptors(VkDescriptorSetLayout set_layout) {
    if (set_layout == VK_NULL_HANDLE || ctx_ == nullptr || ctx_->allocator_handle() == nullptr) {
        return false;
    }
    if (rdna2_desc_pool_ != VK_NULL_HANDLE && rdna2_desc_layout_cached_ == set_layout) {
        return true;
    }
    destroy_rdna2_descriptors();

    const VkDevice dev = ctx_->device();
    VmaAllocator alloc = ctx_->allocator_handle();

    // 1) Pool de descriptores para los 2 frames en vuelo x 512 slots/frame:
    //    binding 0 = V# SSBO RW legado (16 KiB), binding 1 = sampler2D[16] T#/S# multi-textura,
    //    binding 2 = SMEM/SRT SSBO (8 KiB), binding 3 = UAV storageImage RGBA8 (Compute),
    //    binding 4 = GDS SSBO RW (64 KiB, compartido globalmente),
    //    binding 5 = sampler3D[4] (LUTs 3D), binding 6 = image3D[4] RGBA16F (Compute UAV 3D),
    //    binding 7 = SSBO RAW persistente por VA (`ssbo[8]`, ABI v26).
    constexpr std::uint32_t kTotalSets = kMaxFramesInFlight * kMaxRdna2SlotsPerFrame;
    std::array<VkDescriptorPoolSize, 3> pool_sizes{};
    pool_sizes[0].type = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    pool_sizes[0].descriptorCount = kTotalSets * (3u + kMaxSsboSlots);
    pool_sizes[1].type = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    pool_sizes[1].descriptorCount = kTotalSets * (kMaxSampledTexSlots + kMaxSampledTex3DSlots);
    pool_sizes[2].type = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    pool_sizes[2].descriptorCount = kTotalSets * (kMaxUavImageSlots + kMaxUav3DImageSlots);

    VkDescriptorPoolCreateInfo pool_ci{};
    pool_ci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO;
    pool_ci.maxSets = kTotalSets;
    pool_ci.poolSizeCount = static_cast<std::uint32_t>(pool_sizes.size());
    pool_ci.pPoolSizes = pool_sizes.data();
    if (vkCreateDescriptorPool(dev, &pool_ci, nullptr, &rdna2_desc_pool_) != VK_SUCCESS) {
        last_error_ = "vkCreateDescriptorPool (RDNA2) fallo";
        destroy_rdna2_descriptors();
        return false;
    }

    std::array<VkDescriptorSetLayout, kMaxRdna2SlotsPerFrame> slot_layouts{};
    slot_layouts.fill(set_layout);
    for (std::uint32_t i = 0; i < kMaxFramesInFlight; ++i) {
        VkDescriptorSetAllocateInfo alloc_ci{};
        alloc_ci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO;
        alloc_ci.descriptorPool = rdna2_desc_pool_;
        alloc_ci.descriptorSetCount = kMaxRdna2SlotsPerFrame;
        alloc_ci.pSetLayouts = slot_layouts.data();
        if (vkAllocateDescriptorSets(dev, &alloc_ci, rdna2_desc_sets_[i].data()) != VK_SUCCESS) {
            last_error_ = "vkAllocateDescriptorSets (RDNA2) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
    }

    // 2) Fase 17/23: banco residente de 16 texturas 2D (256x256, `rdna2_tex_format_`: FP16 si soportado)
    //    para Set 0 binding 1 (`sampler2D[16]`).
    VkImageCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.imageType = VK_IMAGE_TYPE_2D;
    ici.format = rdna2_tex_format_;
    ici.extent = {kRdna2TexWidth, kRdna2TexHeight, 1};
    ici.mipLevels = 1;
    ici.arrayLayers = 1;
    ici.samples = VK_SAMPLE_COUNT_1_BIT;
    ici.tiling = VK_IMAGE_TILING_OPTIMAL;
    ici.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT |
                VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_STORAGE_BIT;
    ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;

    VmaAllocationCreateInfo tex_alloc_ci{};
    tex_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
    for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
        if (vmaCreateImage(alloc, &ici, &tex_alloc_ci, &rdna2_tex_images_[t], &rdna2_tex_allocs_[t], nullptr) != VK_SUCCESS) {
            last_error_ = "vmaCreateImage (RDNA2 T# slot) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
        VkImageViewCreateInfo iv_ci{};
        iv_ci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        iv_ci.image = rdna2_tex_images_[t];
        iv_ci.viewType = VK_IMAGE_VIEW_TYPE_2D;
        iv_ci.format = rdna2_tex_format_;
        iv_ci.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        if (vkCreateImageView(dev, &iv_ci, nullptr, &rdna2_tex_views_[t]) != VK_SUCCESS) {
            last_error_ = "vkCreateImageView (RDNA2 T# slot) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
    }

    VkSamplerCreateInfo samp_ci{};
    samp_ci.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO;
    samp_ci.magFilter = VK_FILTER_LINEAR;
    samp_ci.minFilter = VK_FILTER_LINEAR;
    samp_ci.mipmapMode = VK_SAMPLER_MIPMAP_MODE_LINEAR;
    samp_ci.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    samp_ci.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    samp_ci.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    samp_ci.maxLod = 1.0f;
    if (vkCreateSampler(dev, &samp_ci, nullptr, &rdna2_sampler_) != VK_SUCCESS) {
        last_error_ = "vkCreateSampler (RDNA2 S#) fallo";
        destroy_rdna2_descriptors();
        return false;
    }

    // 2a) Fase 16: imagen UAV de respaldo (256x256 RGBA8, STORAGE_BIT) para Set 0 binding 3.
    VkImageCreateInfo uav_ci{};
    uav_ci.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    uav_ci.imageType = VK_IMAGE_TYPE_2D;
    uav_ci.format = VK_FORMAT_R8G8B8A8_UNORM;
    uav_ci.extent = {kRdna2TexWidth, kRdna2TexHeight, 1};
    uav_ci.mipLevels = 1;
    uav_ci.arrayLayers = 1;
    uav_ci.samples = VK_SAMPLE_COUNT_1_BIT;
    uav_ci.tiling = VK_IMAGE_TILING_OPTIMAL;
    uav_ci.usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT |
                   VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
    uav_ci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    uav_ci.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    if (vmaCreateImage(alloc, &uav_ci, &tex_alloc_ci, &rdna2_uav_image_, &rdna2_uav_alloc_, nullptr) != VK_SUCCESS) {
        last_error_ = "vmaCreateImage (RDNA2 UAV) fallo";
        destroy_rdna2_descriptors();
        return false;
    }
    VkImageViewCreateInfo uav_iv{};
    uav_iv.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
    uav_iv.image = rdna2_uav_image_;
    uav_iv.viewType = VK_IMAGE_VIEW_TYPE_2D;
    uav_iv.format = VK_FORMAT_R8G8B8A8_UNORM;
    uav_iv.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(dev, &uav_iv, nullptr, &rdna2_uav_view_) != VK_SUCCESS) {
        last_error_ = "vkCreateImageView (RDNA2 UAV) fallo";
        destroy_rdna2_descriptors();
        return false;
    }

    // 2a-3D) Fase 19 (ABI v18): imagenes 3D dummy (4x4x4 RGBA16F) para Set 0 binding 5 (`sampler3D[4]`)
    //        y binding 6 (`image3D[4]` RGBA16F). Verificamos soporte de STORAGE y filtrado lineal.
    {
        VkFormatProperties fp{};
        if (ctx_->physical_device() != VK_NULL_HANDLE) {
            vkGetPhysicalDeviceFormatProperties(ctx_->physical_device(), VK_FORMAT_R16G16B16A16_SFLOAT, &fp);
        }
        rdna2_3d_format_ok_ =
            (fp.optimalTilingFeatures & VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT) != 0 &&
            (fp.optimalTilingFeatures & VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT) != 0;
        VkImageCreateInfo ici3d{};
        ici3d.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
        ici3d.imageType = VK_IMAGE_TYPE_3D;
        ici3d.format = VK_FORMAT_R16G16B16A16_SFLOAT;
        ici3d.extent = {4, 4, 4};
        ici3d.mipLevels = 1;
        ici3d.arrayLayers = 1;
        ici3d.samples = VK_SAMPLE_COUNT_1_BIT;
        ici3d.tiling = VK_IMAGE_TILING_OPTIMAL;
        ici3d.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
        ici3d.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        ici3d.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        for (std::uint32_t t = 0; t < kMaxSampledTex3DSlots; ++t) {
            if (vmaCreateImage(alloc, &ici3d, &tex_alloc_ci, &rdna2_tex3d_images_[t], &rdna2_tex3d_allocs_[t], nullptr) != VK_SUCCESS) {
                last_error_ = "vmaCreateImage (RDNA2 T#3D slot) fallo";
                destroy_rdna2_descriptors();
                return false;
            }
            VkImageViewCreateInfo iv3{};
            iv3.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
            iv3.image = rdna2_tex3d_images_[t];
            iv3.viewType = VK_IMAGE_VIEW_TYPE_3D;
            iv3.format = VK_FORMAT_R16G16B16A16_SFLOAT;
            iv3.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            if (vkCreateImageView(dev, &iv3, nullptr, &rdna2_tex3d_views_[t]) != VK_SUCCESS) {
                last_error_ = "vkCreateImageView (RDNA2 T#3D slot) fallo";
                destroy_rdna2_descriptors();
                return false;
            }
        }
        ici3d.usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT |
                      VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
        if (vmaCreateImage(alloc, &ici3d, &tex_alloc_ci, &rdna2_uav3d_image_, &rdna2_uav3d_alloc_, nullptr) != VK_SUCCESS) {
            last_error_ = "vmaCreateImage (RDNA2 UAV3D) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
        VkImageViewCreateInfo uiv3{};
        uiv3.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        uiv3.image = rdna2_uav3d_image_;
        uiv3.viewType = VK_IMAGE_VIEW_TYPE_3D;
        uiv3.format = VK_FORMAT_R16G16B16A16_SFLOAT;
        uiv3.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        if (vkCreateImageView(dev, &uiv3, nullptr, &rdna2_uav3d_view_) != VK_SUCCESS) {
            last_error_ = "vkCreateImageView (RDNA2 UAV3D) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
    }

    // 2b) Buffers staging VMA por frame en vuelo (kMaxTexUploadsPerFrame x 256x256xBPP; 8 MiB con FP16).
    const VkDeviceSize kSingleTexBytes =
        static_cast<VkDeviceSize>(kRdna2TexWidth) * kRdna2TexHeight * vk_format_bytes_per_pixel(rdna2_tex_format_);
    const VkDeviceSize kTexStagingBytes = kSingleTexBytes * kMaxTexUploadsPerFrame;
    for (std::uint32_t i = 0; i < kMaxFramesInFlight; ++i) {
        VkBufferCreateInfo sbci{};
        sbci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        sbci.size = kTexStagingBytes;
        sbci.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
        sbci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

        VmaAllocationCreateInfo s_alloc_ci{};
        s_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO;
        s_alloc_ci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;

        VmaAllocationInfo s_info{};
        if (vmaCreateBuffer(alloc, &sbci, &s_alloc_ci, &rdna2_tex_staging_buffers_[i], &rdna2_tex_staging_allocs_[i], &s_info) != VK_SUCCESS) {
            last_error_ = "vmaCreateBuffer (RDNA2 T# staging) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
        rdna2_tex_staging_mapped_[i] = s_info.pMappedData;
    }
    // 2c) Fase 19 (ABI v18): staging buffers VMA por frame en vuelo para subida CPU->GPU de texturas 3D (`RGBA16F`).
    if (rdna2_3d_format_ok_) {
        for (std::uint32_t i = 0; i < kMaxFramesInFlight; ++i) {
            VkBufferCreateInfo sb3ci{};
            sb3ci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
            sb3ci.size = kRdna2Tex3DStagingBytes;
            sb3ci.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
            sb3ci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

            VmaAllocationCreateInfo s3_alloc_ci{};
            s3_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO;
            s3_alloc_ci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;

            VmaAllocationInfo s3_info{};
            if (vmaCreateBuffer(alloc, &sb3ci, &s3_alloc_ci, &rdna2_tex3d_staging_buffers_[i], &rdna2_tex3d_staging_allocs_[i], &s3_info) != VK_SUCCESS) {
                last_error_ = "vmaCreateBuffer (RDNA2 T# 3D staging) fallo";
                destroy_rdna2_descriptors();
                return false;
            }
            rdna2_tex3d_staging_mapped_[i] = s3_info.pMappedData;
        }
    }

    // 3) SSBOs multi-slot por frame en vuelo (32 slots): binding 0 = V# (64 KiB/slot) y
    //    binding 2 = constantes SMEM/SRT (4 KiB/slot), ambos alineados a 4 KiB/64 KiB.
    //    Ademas, un unico SSBO GDS global de 64 KiB en binding 4 compartido entre dispatches.
    {
        VkBufferCreateInfo gbci{};
        gbci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        gbci.size = kRdna2GdsBytes;
        gbci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
        gbci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

        VmaAllocationCreateInfo g_alloc_ci{};
        g_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO;
        g_alloc_ci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_RANDOM_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;

        VmaAllocationInfo g_info{};
        if (vmaCreateBuffer(alloc, &gbci, &g_alloc_ci, &rdna2_gds_buffer_, &rdna2_gds_alloc_, &g_info) != VK_SUCCESS) {
            last_error_ = "vmaCreateBuffer (RDNA2 GDS SSBO) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
        rdna2_gds_mapped_ = g_info.pMappedData;
        std::memset(rdna2_gds_mapped_, 0, static_cast<std::size_t>(kRdna2GdsBytes));
        vmaFlushAllocation(alloc, rdna2_gds_alloc_, 0, VK_WHOLE_SIZE);
        rdna2_gds_synced_gen_ = 0;

        // Fase 19: buffer GPU auxiliar de argumentos indirectos (128 x 16 B) alimentado desde
        // `rdna2_gds_buffer_` via `vkCmdCopyBuffer` para ejecutar `vkCmdDispatchIndirect`.
        VkBufferCreateInfo ibci{};
        ibci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        ibci.size = kRdna2IndirectBytes;
        ibci.usage = VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT |
                     VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
        ibci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

        VmaAllocationCreateInfo i_alloc_ci{};
        i_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;

        if (vmaCreateBuffer(alloc, &ibci, &i_alloc_ci, &rdna2_indirect_buffer_, &rdna2_indirect_alloc_, nullptr) != VK_SUCCESS) {
            last_error_ = "vmaCreateBuffer (RDNA2 indirect args) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
        rdna2_indirect_va_to_off_.clear();
        rdna2_indirect_va_write_gen_.clear();
        rdna2_indirect_slot_va_.fill(0);
        rdna2_indirect_next_slot_ = 0;

        // Fase 26 (ABI v26): consultar alineacion de offset SSBO y crear buffer dummy (4 KiB en ceros)
        // y staging por frame (4 MiB) para `Set 0 binding 7[0..7]`.
        min_ssbo_offset_align_ = 256;
        if (ctx_->physical_device() != VK_NULL_HANDLE) {
            VkPhysicalDeviceProperties pdp{};
            vkGetPhysicalDeviceProperties(ctx_->physical_device(), &pdp);
            VkDeviceSize align = std::max<VkDeviceSize>(pdp.limits.minStorageBufferOffsetAlignment, 16u);
            // Asegurar potencia de 2 multiplo de 4.
            VkDeviceSize pow2 = 16u;
            while (pow2 < align && pow2 < 65536u) {
                pow2 <<= 1u;
            }
            min_ssbo_offset_align_ = pow2;
        }
        {
            VkBufferCreateInfo dbci{};
            dbci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
            dbci.size = kRdna2DummySsboBytes;
            dbci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
            dbci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

            VmaAllocationCreateInfo d_alloc_ci{};
            d_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO;
            d_alloc_ci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;

            VmaAllocationInfo d_info{};
            if (vmaCreateBuffer(alloc, &dbci, &d_alloc_ci, &rdna2_dummy_ssbo_buffer_, &rdna2_dummy_ssbo_alloc_, &d_info) != VK_SUCCESS) {
                last_error_ = "vmaCreateBuffer (RDNA2 dummy SSBO binding 7) fallo";
                destroy_rdna2_descriptors();
                return false;
            }
            if (d_info.pMappedData != nullptr) {
                std::memset(d_info.pMappedData, 0, static_cast<std::size_t>(kRdna2DummySsboBytes));
                vmaFlushAllocation(alloc, rdna2_dummy_ssbo_alloc_, 0, VK_WHOLE_SIZE);
            }
        }
        for (std::uint32_t fi = 0; fi < kMaxFramesInFlight; ++fi) {
            VkBufferCreateInfo sbci{};
            sbci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
            sbci.size = kRdna2SsboStagingBytes;
            sbci.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
            sbci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

            VmaAllocationCreateInfo s_alloc_ci{};
            s_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO;
            s_alloc_ci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;

            VmaAllocationInfo s_info{};
            if (vmaCreateBuffer(alloc, &sbci, &s_alloc_ci, &rdna2_ssbo_staging_buffers_[fi], &rdna2_ssbo_staging_allocs_[fi], &s_info) != VK_SUCCESS) {
                last_error_ = "vmaCreateBuffer (RDNA2 SSBO staging) fallo";
                destroy_rdna2_descriptors();
                return false;
            }
            rdna2_ssbo_staging_mapped_[fi] = s_info.pMappedData;
        }
    }
    constexpr VkDeviceSize kSsboTotalBytes = kRdna2SsboBytes * kMaxRdna2SlotsPerFrame;
    constexpr VkDeviceSize kSmemTotalBytes = kRdna2SmemBytes * kMaxRdna2SlotsPerFrame;
    for (std::uint32_t i = 0; i < kMaxFramesInFlight; ++i) {
        VkBufferCreateInfo bci{};
        bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        bci.size = kSsboTotalBytes;
        bci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
        bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

        VmaAllocationCreateInfo b_alloc_ci{};
        b_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO;
        b_alloc_ci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;

        VmaAllocationInfo b_info{};
        if (vmaCreateBuffer(alloc, &bci, &b_alloc_ci, &rdna2_ssbo_buffers_[i], &rdna2_ssbo_allocs_[i], &b_info) != VK_SUCCESS) {
            last_error_ = "vmaCreateBuffer (RDNA2 V# SSBO) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
        rdna2_ssbo_mapped_[i] = b_info.pMappedData;
        std::memset(rdna2_ssbo_mapped_[i], 0, static_cast<std::size_t>(kSsboTotalBytes));
        vmaFlushAllocation(alloc, rdna2_ssbo_allocs_[i], 0, VK_WHOLE_SIZE);

        VkBufferCreateInfo smci{};
        smci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        smci.size = kSmemTotalBytes;
        smci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
        smci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

        VmaAllocationInfo sm_info{};
        if (vmaCreateBuffer(alloc, &smci, &b_alloc_ci, &rdna2_smem_buffers_[i], &rdna2_smem_allocs_[i], &sm_info) != VK_SUCCESS) {
            last_error_ = "vmaCreateBuffer (RDNA2 SMEM SSBO) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
        rdna2_smem_mapped_[i] = sm_info.pMappedData;
        std::memset(rdna2_smem_mapped_[i], 0, static_cast<std::size_t>(kSmemTotalBytes));
        vmaFlushAllocation(alloc, rdna2_smem_allocs_[i], 0, VK_WHOLE_SIZE);

        VkBufferCreateInfo ibci{};
        ibci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        ibci.size = kRdna2IndexBufferBytes;
        ibci.usage = VK_BUFFER_USAGE_INDEX_BUFFER_BIT;
        ibci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

        VmaAllocationInfo ib_info{};
        if (vmaCreateBuffer(alloc, &ibci, &b_alloc_ci, &rdna2_index_buffers_[i], &rdna2_index_allocs_[i], &ib_info) != VK_SUCCESS) {
            last_error_ = "vmaCreateBuffer (RDNA2 Index Buffer) fallo";
            destroy_rdna2_descriptors();
            return false;
        }
        rdna2_index_mapped_[i] = ib_info.pMappedData;
        std::memset(rdna2_index_mapped_[i], 0, static_cast<std::size_t>(kRdna2IndexBufferBytes));
        vmaFlushAllocation(alloc, rdna2_index_allocs_[i], 0, VK_WHOLE_SIZE);

        std::array<VkDescriptorImageInfo, kMaxSampledTexSlots> img_infos{};
        for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
            img_infos[t].sampler = rdna2_sampler_;
            img_infos[t].imageView = rdna2_tex_views_[t];
            img_infos[t].imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        }

        std::array<VkDescriptorImageInfo, kMaxUavImageSlots> uav_infos{};
        for (std::uint32_t u = 0; u < kMaxUavImageSlots; ++u) {
            uav_infos[u].sampler = VK_NULL_HANDLE;
            uav_infos[u].imageView = rdna2_uav_view_;
            uav_infos[u].imageLayout = VK_IMAGE_LAYOUT_GENERAL;
        }

        std::array<VkDescriptorImageInfo, kMaxSampledTex3DSlots> img3d_infos{};
        for (std::uint32_t t = 0; t < kMaxSampledTex3DSlots; ++t) {
            img3d_infos[t].sampler = rdna2_sampler_;
            img3d_infos[t].imageView = rdna2_tex3d_views_[t];
            img3d_infos[t].imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        }

        std::array<VkDescriptorImageInfo, kMaxUav3DImageSlots> uav3d_infos{};
        for (std::uint32_t u = 0; u < kMaxUav3DImageSlots; ++u) {
            uav3d_infos[u].sampler = VK_NULL_HANDLE;
            uav3d_infos[u].imageView = rdna2_uav3d_view_;
            uav3d_infos[u].imageLayout = VK_IMAGE_LAYOUT_GENERAL;
        }

        std::array<VkDescriptorBufferInfo, kMaxSsboSlots> dummy_ssbo_infos{};
        for (std::uint32_t k = 0; k < kMaxSsboSlots; ++k) {
            dummy_ssbo_infos[k].buffer = rdna2_dummy_ssbo_buffer_;
            dummy_ssbo_infos[k].offset = 0;
            dummy_ssbo_infos[k].range = kRdna2DummySsboBytes;
        }

        rdna2_slot_has_custom_tex2d_[i].fill(false);
        rdna2_slot_has_custom_3d_[i].fill(false);
        rdna2_slot_has_custom_uav2d_[i].fill(false);
        rdna2_slot_has_custom_ssbo_[i].fill(0u);
        rdna2_used_slots_[i] = 0u;
        for (std::uint32_t s = 0; s < kMaxRdna2SlotsPerFrame; ++s) {
            VkDescriptorBufferInfo vbuf_info{};
            vbuf_info.buffer = rdna2_ssbo_buffers_[i];
            vbuf_info.offset = static_cast<VkDeviceSize>(s) * kRdna2SsboBytes;
            vbuf_info.range = kRdna2SsboBytes;

            VkDescriptorBufferInfo smem_info{};
            smem_info.buffer = rdna2_smem_buffers_[i];
            smem_info.offset = static_cast<VkDeviceSize>(s) * kRdna2SmemBytes;
            smem_info.range = kRdna2SmemBytes;

            VkDescriptorBufferInfo gds_info{};
            gds_info.buffer = rdna2_gds_buffer_;
            gds_info.offset = 0;
            gds_info.range = kRdna2GdsBytes;

            std::array<VkWriteDescriptorSet, 8> writes{};
            writes[0].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[0].dstSet = rdna2_desc_sets_[i][s];
            writes[0].dstBinding = 0;
            writes[0].descriptorCount = 1;
            writes[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            writes[0].pBufferInfo = &vbuf_info;

            writes[1].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[1].dstSet = rdna2_desc_sets_[i][s];
            writes[1].dstBinding = 1;
            writes[1].descriptorCount = kMaxSampledTexSlots;
            writes[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            writes[1].pImageInfo = img_infos.data();

            writes[2].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[2].dstSet = rdna2_desc_sets_[i][s];
            writes[2].dstBinding = 2;
            writes[2].descriptorCount = 1;
            writes[2].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            writes[2].pBufferInfo = &smem_info;

            writes[3].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[3].dstSet = rdna2_desc_sets_[i][s];
            writes[3].dstBinding = 3;
            writes[3].descriptorCount = kMaxUavImageSlots;
            writes[3].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
            writes[3].pImageInfo = uav_infos.data();

            writes[4].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[4].dstSet = rdna2_desc_sets_[i][s];
            writes[4].dstBinding = 4;
            writes[4].descriptorCount = 1;
            writes[4].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            writes[4].pBufferInfo = &gds_info;

            writes[5].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[5].dstSet = rdna2_desc_sets_[i][s];
            writes[5].dstBinding = 5;
            writes[5].descriptorCount = kMaxSampledTex3DSlots;
            writes[5].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            writes[5].pImageInfo = img3d_infos.data();

            writes[6].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[6].dstSet = rdna2_desc_sets_[i][s];
            writes[6].dstBinding = 6;
            writes[6].descriptorCount = kMaxUav3DImageSlots;
            writes[6].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
            writes[6].pImageInfo = uav3d_infos.data();

            writes[7].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[7].dstSet = rdna2_desc_sets_[i][s];
            writes[7].dstBinding = 7;
            writes[7].descriptorCount = kMaxSsboSlots;
            writes[7].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            writes[7].pBufferInfo = dummy_ssbo_infos.data();

            vkUpdateDescriptorSets(dev, static_cast<std::uint32_t>(writes.size()), writes.data(), 0, nullptr);
        }
    }

    rdna2_desc_layout_cached_ = set_layout;
    rdna2_tex_layout_ready_ = false;
    return true;
}

void VkSwapchain::destroy_rdna2_descriptors() noexcept {
    if (ctx_ == nullptr) {
        return;
    }
    const VkDevice dev = ctx_->device();
    VmaAllocator alloc = ctx_->allocator_handle();
    if (dev != VK_NULL_HANDLE) {
        if (rdna2_sampler_ != VK_NULL_HANDLE) {
            vkDestroySampler(dev, rdna2_sampler_, nullptr);
            rdna2_sampler_ = VK_NULL_HANDLE;
        }
        if (rdna2_uav_view_ != VK_NULL_HANDLE) {
            vkDestroyImageView(dev, rdna2_uav_view_, nullptr);
            rdna2_uav_view_ = VK_NULL_HANDLE;
        }
        if (rdna2_uav3d_view_ != VK_NULL_HANDLE) {
            vkDestroyImageView(dev, rdna2_uav3d_view_, nullptr);
            rdna2_uav3d_view_ = VK_NULL_HANDLE;
        }
        for (std::uint32_t t = 0; t < kMaxSampledTex3DSlots; ++t) {
            if (rdna2_tex3d_views_[t] != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, rdna2_tex3d_views_[t], nullptr);
                rdna2_tex3d_views_[t] = VK_NULL_HANDLE;
            }
        }
        for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
            if (rdna2_tex_views_[t] != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, rdna2_tex_views_[t], nullptr);
                rdna2_tex_views_[t] = VK_NULL_HANDLE;
            }
        }
        if (rdna2_desc_pool_ != VK_NULL_HANDLE) {
            vkDestroyDescriptorPool(dev, rdna2_desc_pool_, nullptr);
            rdna2_desc_pool_ = VK_NULL_HANDLE;
        }
    }
    if (alloc != nullptr) {
        if (rdna2_indirect_buffer_ != VK_NULL_HANDLE) {
            vmaDestroyBuffer(alloc, rdna2_indirect_buffer_, rdna2_indirect_alloc_);
            rdna2_indirect_buffer_ = VK_NULL_HANDLE;
            rdna2_indirect_alloc_ = nullptr;
            rdna2_indirect_va_to_off_.clear();
            rdna2_indirect_va_write_gen_.clear();
            rdna2_indirect_slot_va_.fill(0);
            rdna2_indirect_next_slot_ = 0;
        }
        if (rdna2_dummy_ssbo_buffer_ != VK_NULL_HANDLE) {
            vmaDestroyBuffer(alloc, rdna2_dummy_ssbo_buffer_, rdna2_dummy_ssbo_alloc_);
            rdna2_dummy_ssbo_buffer_ = VK_NULL_HANDLE;
            rdna2_dummy_ssbo_alloc_ = nullptr;
        }
        if (rdna2_gds_buffer_ != VK_NULL_HANDLE) {
            vmaDestroyBuffer(alloc, rdna2_gds_buffer_, rdna2_gds_alloc_);
            rdna2_gds_buffer_ = VK_NULL_HANDLE;
            rdna2_gds_alloc_ = nullptr;
            rdna2_gds_mapped_ = nullptr;
            rdna2_gds_synced_gen_ = 0;
        }
        if (rdna2_uav_image_ != VK_NULL_HANDLE) {
            vmaDestroyImage(alloc, rdna2_uav_image_, rdna2_uav_alloc_);
            rdna2_uav_image_ = VK_NULL_HANDLE;
            rdna2_uav_alloc_ = nullptr;
        }
        if (rdna2_uav3d_image_ != VK_NULL_HANDLE) {
            vmaDestroyImage(alloc, rdna2_uav3d_image_, rdna2_uav3d_alloc_);
            rdna2_uav3d_image_ = VK_NULL_HANDLE;
            rdna2_uav3d_alloc_ = nullptr;
        }
        for (std::uint32_t t = 0; t < kMaxSampledTex3DSlots; ++t) {
            if (rdna2_tex3d_images_[t] != VK_NULL_HANDLE) {
                vmaDestroyImage(alloc, rdna2_tex3d_images_[t], rdna2_tex3d_allocs_[t]);
                rdna2_tex3d_images_[t] = VK_NULL_HANDLE;
                rdna2_tex3d_allocs_[t] = nullptr;
            }
        }
        for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
            if (rdna2_tex_images_[t] != VK_NULL_HANDLE) {
                vmaDestroyImage(alloc, rdna2_tex_images_[t], rdna2_tex_allocs_[t]);
                rdna2_tex_images_[t] = VK_NULL_HANDLE;
                rdna2_tex_allocs_[t] = nullptr;
            }
        }
        for (std::uint32_t i = 0; i < kMaxFramesInFlight; ++i) {
            if (rdna2_tex_staging_buffers_[i] != VK_NULL_HANDLE) {
                vmaDestroyBuffer(alloc, rdna2_tex_staging_buffers_[i], rdna2_tex_staging_allocs_[i]);
                rdna2_tex_staging_buffers_[i] = VK_NULL_HANDLE;
                rdna2_tex_staging_allocs_[i] = nullptr;
                rdna2_tex_staging_mapped_[i] = nullptr;
            }
            if (rdna2_hd_tex_staging_buffers_[i] != VK_NULL_HANDLE) {
                vmaDestroyBuffer(alloc, rdna2_hd_tex_staging_buffers_[i], rdna2_hd_tex_staging_allocs_[i]);
                rdna2_hd_tex_staging_buffers_[i] = VK_NULL_HANDLE;
                rdna2_hd_tex_staging_allocs_[i] = nullptr;
                rdna2_hd_tex_staging_mapped_[i] = nullptr;
            }
            if (rdna2_tex3d_staging_buffers_[i] != VK_NULL_HANDLE) {
                vmaDestroyBuffer(alloc, rdna2_tex3d_staging_buffers_[i], rdna2_tex3d_staging_allocs_[i]);
                rdna2_tex3d_staging_buffers_[i] = VK_NULL_HANDLE;
                rdna2_tex3d_staging_allocs_[i] = nullptr;
                rdna2_tex3d_staging_mapped_[i] = nullptr;
            }
            if (rdna2_ssbo_buffers_[i] != VK_NULL_HANDLE) {
                vmaDestroyBuffer(alloc, rdna2_ssbo_buffers_[i], rdna2_ssbo_allocs_[i]);
                rdna2_ssbo_buffers_[i] = VK_NULL_HANDLE;
                rdna2_ssbo_allocs_[i] = nullptr;
                rdna2_ssbo_mapped_[i] = nullptr;
            }
            if (rdna2_smem_buffers_[i] != VK_NULL_HANDLE) {
                vmaDestroyBuffer(alloc, rdna2_smem_buffers_[i], rdna2_smem_allocs_[i]);
                rdna2_smem_buffers_[i] = VK_NULL_HANDLE;
                rdna2_smem_allocs_[i] = nullptr;
                rdna2_smem_mapped_[i] = nullptr;
            }
            if (rdna2_index_buffers_[i] != VK_NULL_HANDLE) {
                vmaDestroyBuffer(alloc, rdna2_index_buffers_[i], rdna2_index_allocs_[i]);
                rdna2_index_buffers_[i] = VK_NULL_HANDLE;
                rdna2_index_allocs_[i] = nullptr;
                rdna2_index_mapped_[i] = nullptr;
            }
            if (rdna2_ssbo_staging_buffers_[i] != VK_NULL_HANDLE) {
                vmaDestroyBuffer(alloc, rdna2_ssbo_staging_buffers_[i], rdna2_ssbo_staging_allocs_[i]);
                rdna2_ssbo_staging_buffers_[i] = VK_NULL_HANDLE;
                rdna2_ssbo_staging_allocs_[i] = nullptr;
                rdna2_ssbo_staging_mapped_[i] = nullptr;
            }
            rdna2_slot_has_custom_tex2d_[i].fill(false);
            rdna2_slot_has_custom_ssbo_[i].fill(0u);
            rdna2_used_slots_[i] = 0u;
        }
    }
    for (auto& arr : rdna2_desc_sets_) {
        arr.fill(VK_NULL_HANDLE);
    }
    rdna2_desc_layout_cached_ = VK_NULL_HANDLE;
    rdna2_tex_layout_ready_ = false;
    rdna2_tex_cached_addrs_.fill(0);
    rdna2_tex_cached_hashes_.fill(0);
    rdna2_tex_cached_gens_.fill(0);
    rdna2_tex_cached_src_w_.fill(0);
    rdna2_tex_cached_src_h_.fill(0);
    rdna2_tex_cached_kind_.fill(0);
    destroy_depth_conv_pipelines();
    destroy_indirect_sanitize_pipeline();
    destroy_native_scratch_pool();
}

bool VkSwapchain::render_guest_frame(Win32Window& window,
                                     const GuestFramePresentData& frame,
                                     const VkLiftedPipeline* overlay_pipeline) {
    if (ctx_ == nullptr || surface_ == VK_NULL_HANDLE) {
        last_error_ = "VkSwapchain no esta inicializado";
        return false;
    }
    if (window.width() == 0 || window.height() == 0) {
        return true;
    }
    if (window.was_resized() || needs_recreate_ || swapchain_ == VK_NULL_HANDLE) {
        window.clear_resized_flag();
        if (!recreate(window)) {
            return false;
        }
        if (swapchain_ == VK_NULL_HANDLE) {
            return true;
        }
    }

    const VkDevice dev = ctx_->device();
    const VkFence frame_fence = in_flight_fences_[current_frame_];
    const VkResult wait_rc = wait_fence_pumped(dev, frame_fence, window, "render_guest_frame:frame_fence");
    if (wait_rc != VK_SUCCESS) {
        return false;
    }
    // Resetear descriptor slots 2D/3D custom de `current_frame_` antes de liberar superficies CB0
    // retiradas cuyos command buffers en vuelo ya finalizaron.
    reset_custom_rdna2_slots();
    collect_retired_cb0_surfaces(false);
    collect_retired_hd_tex_surfaces(false);
    collect_retired_depth_surfaces(false);
    collect_retired_ssbo_buffers(false);
    ds_conv_next_slot_ = 0;
    ind_san_next_slot_ = 0;
    ind_multi_draw_next_cmd_ = 0;

    const bool can_blit = frame.rgba_pixels != nullptr && frame.width > 0 && frame.height > 0 &&
                          supports_transfer_dst_ && ensure_upload_slot(current_frame_, frame.width, frame.height);
    // Fase 27: lotes PM4 intermedios (`!frame.present_commit`) se ejecutan offscreen sin
    // adquirir ni presentar swapchain, evitando mostrar pases parciales o parpadeos.
    const bool do_present = frame.present_commit || can_blit;

    std::uint32_t image_index = 0;
    if (do_present) {
        const VkResult acq = acquire_next_image_pumped(dev, window, &image_index);

        if (acq == VK_ERROR_OUT_OF_DATE_KHR) {
            needs_recreate_ = true;
            return recreate(window);
        }
        if (acq != VK_SUCCESS && acq != VK_SUBOPTIMAL_KHR) {
            if (last_error_.empty()) {
                last_error_ = "vkAcquireNextImageKHR fallo (VkResult=" + std::to_string(static_cast<int>(acq)) + ")";
            }
            return false;
        }

        if (images_in_flight_[image_index] != VK_NULL_HANDLE && images_in_flight_[image_index] != frame_fence) {
            const VkResult img_wait = wait_fence_pumped(
                dev, images_in_flight_[image_index], window, "render_guest_frame:image_in_flight");
            if (img_wait != VK_SUCCESS) {
                return false;
            }
        }
        images_in_flight_[image_index] = frame_fence;
    }

    if (vkResetFences(dev, 1, &frame_fence) != VK_SUCCESS) {
        last_error_ = "vkResetFences fallo";
        return false;
    }

    const VkCommandBuffer cmd = command_buffers_[current_frame_];
    active_preferred_cb0_va_ = (frame.flip_fb_va != 0) ? frame.flip_fb_va : frame.preferred_cb0_va;
    auto register_vo_va = [&](std::uint64_t va) {
        if (va != 0 && !is_known_videoout_va(va) && known_videoout_va_count_ < known_videoout_vas_.size()) {
            known_videoout_vas_[known_videoout_va_count_++] = va;
        }
    };
    register_vo_va(frame.preferred_cb0_va);
    register_vo_va(frame.flip_fb_va);
    if (vkResetCommandBuffer(cmd, 0) != VK_SUCCESS) {
        last_error_ = "vkResetCommandBuffer fallo";
        return false;
    }

    VkCommandBufferBeginInfo begin_ci{};
    begin_ci.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    begin_ci.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (vkBeginCommandBuffer(cmd, &begin_ci) != VK_SUCCESS) {
        last_error_ = "vkBeginCommandBuffer fallo";
        return false;
    }

    // Mini-RenderDoc nativo (`YOTEI_TRACE_FRAME=1`): inicializacion perezosa por env vars.
    if (!trace_init_done_) {
        trace_init_done_ = true;
        auto read_env = [](const char* name) -> std::string {
#ifdef _WIN32
            char* buf = nullptr;
            std::size_t len = 0;
            std::string out;
            if (_dupenv_s(&buf, &len, name) == 0 && buf != nullptr) {
                out.assign(buf);
                std::free(buf);
            }
            return out;
#else
            const char* v = std::getenv(name);
            return (v != nullptr) ? std::string(v) : std::string();
#endif
        };
        const std::string en = read_env("YOTEI_TRACE_FRAME");
        if (!en.empty() && en[0] == '1') {
            trace_enabled_ = true;
            const std::string d = read_env("YOTEI_TRACE_DIR");
            trace_dir_ = !d.empty()
                ? d
                : std::string("H:\\PC Ports Rooms\\PS5\\Ghost of Yotei\\_yotei_vk_cache\\runtime\\frame_trace");
            const std::string a = read_env("YOTEI_TRACE_AFTER");
            if (!a.empty()) {
                trace_after_draw_ = std::strtoull(a.c_str(), nullptr, 10);
            }
            const std::string md = read_env("YOTEI_TRACE_MAX_DRAWS");
            if (!md.empty()) {
                trace_max_draws_ = std::strtoull(md.c_str(), nullptr, 10);
            }
            const std::string mc = read_env("YOTEI_TRACE_MAX_DISPS");
            if (!mc.empty()) {
                trace_max_disps_ = std::strtoull(mc.c_str(), nullptr, 10);
            }
            // Fase 22 (Bloque 1): ventana de traza de N frames contiguos. Por defecto 1 frame si se
            // uso `YOTEI_TRACE_AFTER` (draws y dispatches del MISMO frame tardio) y 0 = modo legado
            // (sin ventana: mismo gating que antes y sin metadatos extra).
            trace_max_frames_ = (trace_after_draw_ > 0) ? 1 : 0;
            const std::string mfr = read_env("YOTEI_TRACE_FRAMES");
            if (!mfr.empty()) {
                trace_max_frames_ = std::strtoull(mfr.c_str(), nullptr, 10);
            }
            // Con ventana explicita la tabla de productores se puebla en RAM desde el frame 1 (sin
            // I/O) para distinguir productores historicos de un `NONE` genuino en la ventana tardia.
            trace_producers_active_ = trace_max_frames_ > 0;
            std::error_code ec;
            std::filesystem::create_directories(trace_dir_, ec);
            std::ofstream(trace_dir_ + "\\trace.jsonl", std::ios::trunc).close();
            std::ofstream(trace_dir_ + "\\trace.txt", std::ios::trunc).close();
            std::ofstream(trace_dir_ + "\\trace_producers.txt", std::ios::trunc).close();
        }
    }

    // Fase 22 (Bloque 1): utilidades de traza sin readback/PNG (costo cero con la traza apagada:
    // solo se activan con `trace_meta_active_`/`trace_producers_active_`, es decir, ventana de
    // traza explicita).
    static const char* const kTraceMrtKinds[8] = {"CB0", "MRT1", "MRT2", "MRT3", "MRT4", "MRT5", "MRT6", "MRT7"};
    // Buffer por frame de las lineas `*_meta`: abrir/cerrar dos `ofstream` por linea frenaba el
    // drenaje del hilo de render y desbordaba `recent_dispatches` (`undrained_drops`). Se vuelcan
    // UNA vez por frame junto al resto de la traza (tras `vkQueueSubmit2`).
    std::string trace_meta_jbuf;
    std::string trace_meta_tbuf;
    // Encola una linea JSONL `{...}` y una linea TXT (mismo formato que `enqueue_trace_image`).
    auto emit_trace_meta = [&](const std::string& jmeta, const std::string& tmeta) {
        if (!trace_meta_active_) {
            return;
        }
        trace_meta_jbuf += "{";
        trace_meta_jbuf += jmeta;
        trace_meta_jbuf += "}\n";
        trace_meta_tbuf += tmeta;
        trace_meta_tbuf += "\n";
    };
    // Registra un productor (draw o dispatch) para una VA invitada. `flags`: bit0 = escritura
    // activa/despacho emitido, bit2 = bloqueado por CB0, bit3 = indirecto sin resolver,
    // bit4 = sin superficie, bit5 = UAV2D bloqueado por 3D. Acotado a `kTraceMaxProducerVas`.
    auto trace_record_producer = [&](std::uint64_t va, const char* kind, std::uint64_t shader_va,
                                     std::uint64_t seq, std::uint64_t op_seq,
                                     std::uint32_t w, std::uint32_t h,
                                     std::uint32_t fmt, std::uint32_t flags) {
        if (!trace_producers_active_ || va == 0) {
            return;
        }
        auto it = trace_va_producers_.find(va);
        if (it == trace_va_producers_.end()) {
            if (trace_va_producers_.size() >= kTraceMaxProducerVas) {
                return;  // cota de memoria: solo se actualizan las VAs ya conocidas
            }
            it = trace_va_producers_.emplace(va, TraceProducerInfo{}).first;
        }
        TraceProducerInfo& p = it->second;
        if (p.writes == 0) {
            p.kind = kind;
            p.shader_va = shader_va;
            p.seq = seq;
            p.op_seq = op_seq;
            p.frame = frame_counter_;
            p.w = w;
            p.h = h;
            p.fmt = fmt;
        } else {
            const bool same_event =
                (p.last_frame == frame_counter_) &&
                ((p.last_op_seq != 0u && op_seq != 0u) ? (p.last_op_seq == op_seq) : (p.last_seq == seq));
            if (!same_event) {
                p.prev_kind = p.last_kind;
                p.prev_shader_va = p.last_shader_va;
                p.prev_seq = p.last_seq;
                p.prev_op_seq = p.last_op_seq;
                p.prev_frame = p.last_frame;
            }
        }
        p.last_kind = kind;
        p.last_shader_va = shader_va;
        p.last_seq = seq;
        p.last_op_seq = op_seq;
        p.last_frame = frame_counter_;
        p.flags |= flags;
        ++p.writes;
    };
    // Resume los productores registrados para la VA pedida por un slot `T#`. `self_op_seq`/`self_seq`/
    // `self_frame` identifican el evento que lee el slot: si su propia escritura es la ultima
    // registrada, se describe el productor previo (`/PREV`) en vez de atribuirle a si mismo el
    // contenido (priorizando `op_seq` para evitar colisiones `draw_seq == dispatch_seq`).
    auto describe_producer = [&](std::uint64_t va, std::uint64_t self_seq,
                                 std::uint64_t self_op_seq,
                                 std::uint64_t self_frame) -> std::string {
        if (!trace_meta_active_ || va == 0) {
            return std::string("NA");
        }
        const auto it = trace_va_producers_.find(va);
        if (it == trace_va_producers_.end()) {
            return std::string("NONE");
        }
        const TraceProducerInfo& p = it->second;
        const bool is_self = (p.last_op_seq != 0 && self_op_seq != 0)
            ? (p.last_op_seq == self_op_seq && p.last_frame == self_frame)
            : (p.last_seq == self_seq && p.last_frame == self_frame);
        std::ostringstream os;
        if (is_self) {
            if (p.writes <= 1u) {
                return std::string("SELF_ONLY");
            }
            os << p.kind << "->" << p.prev_kind << "@f" << p.prev_frame << "/seq" << p.prev_seq
               << "/op" << p.prev_op_seq
               << "/sh=0x" << std::hex << p.prev_shader_va << std::dec << "/x" << (p.writes - 1u) << "/PREV";
        } else {
            os << p.kind;
            if (std::string(p.last_kind) != std::string(p.kind)) {
                os << "->" << p.last_kind;
            }
            os << "@f" << p.last_frame << "/seq" << p.last_seq << "/op" << p.last_op_seq
               << "/sh=0x" << std::hex << p.last_shader_va << std::dec << "/x" << p.writes;
        }
        os << ((p.flags & 1u) != 0u ? "/W" : "/w")
           << ((p.flags & 4u) != 0u ? "/BLK_CB0" : "")
           << ((p.flags & 8u) != 0u ? "/IND_MISS" : "")
           << ((p.flags & 16u) != 0u ? "/NO_SURF" : "");
        return os.str();
    };
    // Vuelca la tabla de productores a `trace_producers.txt` (TSV, ordenado por VA). Solo se llama
    // una vez, en el frame en que se cierra la ventana de traza; sin lectura de imagen ni `wait_idle()`.
    auto dump_trace_producers = [&]() {
        std::vector<const std::pair<const std::uint64_t, TraceProducerInfo>*> rows;
        rows.reserve(trace_va_producers_.size());
        for (const auto& kv : trace_va_producers_) {
            rows.push_back(&kv);
        }
        std::sort(rows.begin(), rows.end(),
                  [](const auto* a, const auto* b) { return a->first < b->first; });
        std::ofstream tf(trace_dir_ + "\\trace_producers.txt", std::ios::app);
        if (!tf.is_open()) {
            return;
        }
        tf << "va\tfirst_kind\tfirst_frame\tfirst_seq\tfirst_op_seq\tfirst_shader\tlast_kind\tlast_frame\tlast_seq\tlast_op_seq"
              "\tlast_shader\tprev_kind\tprev_frame\tprev_seq\tprev_op_seq\tprev_shader\twrites\tflags\tw\th\tfmt\n";
        for (const auto* r : rows) {
            const TraceProducerInfo& p = r->second;
            tf << "0x" << std::hex << r->first
               << "\t" << p.kind << "\t" << std::dec << p.frame << "\t" << p.seq << "\t" << p.op_seq << "\t0x" << std::hex << p.shader_va
               << "\t" << p.last_kind << "\t" << std::dec << p.last_frame << "\t" << p.last_seq << "\t" << p.last_op_seq << "\t0x" << std::hex << p.last_shader_va
               << "\t" << p.prev_kind << "\t" << std::dec << p.prev_frame << "\t" << p.prev_seq << "\t" << p.prev_op_seq << "\t0x" << std::hex << p.prev_shader_va
               << "\t" << std::dec << p.writes << "\t" << p.flags << "\t" << p.w << "\t" << p.h << "\t" << p.fmt << "\n";
        }
    };

    struct TraceReadbackItem {
        VkBuffer staging = VK_NULL_HANDLE;
        VmaAllocation alloc = nullptr;
        void* mapped = nullptr;
        std::uint32_t width = 0;
        std::uint32_t height = 0;
        VkFormat src_format = VK_FORMAT_R8G8B8A8_UNORM;
        bool is_bgra = false;
        std::string png_name;
        std::string json_meta;
        std::string txt_meta;
    };
    std::vector<TraceReadbackItem> trace_pending;
    std::uint32_t trace_frame_dm_idx = 0u;

    auto enqueue_trace_image = [&](VkImage img,
                                   std::uint32_t w,
                                   std::uint32_t h,
                                   VkFormat src_format,
                                   VkImageLayout cur_layout,
                                   VkPipelineStageFlags2 src_stage,
                                   VkAccessFlags2 src_access,
                                   bool is_bgra,
                                   const std::string& png_name,
                                   const std::string& json_meta,
                                   const std::string& txt_meta) {
        if (!trace_enabled_ || img == VK_NULL_HANDLE || w == 0 || h == 0 || ctx_->allocator_handle() == nullptr) {
            return;
        }
        const std::uint32_t bpp = vk_format_bytes_per_pixel(src_format);
        const VkDeviceSize bytes = static_cast<VkDeviceSize>(w) * static_cast<VkDeviceSize>(h) * bpp;
        VkBufferCreateInfo bci{};
        bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        bci.size = bytes;
        bci.usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT;
        bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        VmaAllocationCreateInfo aci{};
        aci.usage = VMA_MEMORY_USAGE_AUTO;
        aci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_RANDOM_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;
        VmaAllocationInfo ainfo{};
        TraceReadbackItem item{};
        if (vmaCreateBuffer(ctx_->allocator_handle(), &bci, &aci, &item.staging, &item.alloc, &ainfo) != VK_SUCCESS) {
            return;
        }
        item.mapped = ainfo.pMappedData;
        item.width = w;
        item.height = h;
        item.src_format = src_format;
        item.is_bgra = is_bgra;
        item.png_name = png_name;
        item.json_meta = json_meta;
        item.txt_meta = txt_meta;

        VkImageMemoryBarrier2 to_src{};
        to_src.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        to_src.srcStageMask = src_stage;
        to_src.srcAccessMask = src_access;
        to_src.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
        to_src.dstAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
        to_src.oldLayout = cur_layout;
        to_src.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
        to_src.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_src.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_src.image = img;
        to_src.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        VkDependencyInfo dep1{};
        dep1.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dep1.imageMemoryBarrierCount = 1;
        dep1.pImageMemoryBarriers = &to_src;
        vkCmdPipelineBarrier2(cmd, &dep1);

        VkBufferImageCopy region{};
        region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        region.imageExtent = {w, h, 1};
        vkCmdCopyImageToBuffer(cmd, img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, item.staging, 1, &region);

        VkImageMemoryBarrier2 back{};
        back.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        back.srcStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
        back.srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
        back.dstStageMask = src_stage;
        back.dstAccessMask = src_access;
        back.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
        back.newLayout = cur_layout;
        back.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        back.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        back.image = img;
        back.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        VkDependencyInfo dep2{};
        dep2.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dep2.imageMemoryBarrierCount = 1;
        dep2.pImageMemoryBarriers = &back;
        vkCmdPipelineBarrier2(cmd, &dep2);

        trace_pending.push_back(std::move(item));
    };


    // Fase 12: preparar y actualizar los descriptores RDNA2 (Set 0: V# SSBO + T#/S# sampler)
    // antes de ejecutar `DISPATCH_*` o `DRAW_*` en Vulkan 1.3.
    bool have_rdna2_set = false;
    if (overlay_pipeline != nullptr && overlay_pipeline->descriptor_set_layout() != VK_NULL_HANDLE) {
        have_rdna2_set = ensure_rdna2_descriptors(overlay_pipeline->descriptor_set_layout());
        if (have_rdna2_set && !rdna2_tex_layout_ready_) {
            // Fase 17/19 (ABI v18): transicion inicial de los 16 slots 2D, 4 slots 3D (SHADER_READ_ONLY)
            // y las imagenes UAV 2D/3D de respaldo (GENERAL) en una sola barrera sincronizada.
            constexpr std::size_t kInitCount = kMaxSampledTexSlots + 1u + kMaxSampledTex3DSlots + 1u;
            std::array<VkImageMemoryBarrier2, kInitCount> init_imgs{};
            std::size_t idx = 0;
            for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t, ++idx) {
                init_imgs[idx].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                init_imgs[idx].srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                init_imgs[idx].srcAccessMask = 0;
                init_imgs[idx].dstStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                init_imgs[idx].dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                init_imgs[idx].oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
                init_imgs[idx].newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                init_imgs[idx].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                init_imgs[idx].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                init_imgs[idx].image = rdna2_tex_images_[t];
                init_imgs[idx].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            }
            for (std::uint32_t t = 0; t < kMaxSampledTex3DSlots; ++t, ++idx) {
                init_imgs[idx].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                init_imgs[idx].srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                init_imgs[idx].srcAccessMask = 0;
                init_imgs[idx].dstStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                init_imgs[idx].dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                init_imgs[idx].oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
                init_imgs[idx].newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                init_imgs[idx].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                init_imgs[idx].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                init_imgs[idx].image = rdna2_tex3d_images_[t];
                init_imgs[idx].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            }
            {
                auto& uav_init = init_imgs[idx++];
                uav_init.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                uav_init.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                uav_init.srcAccessMask = 0;
                uav_init.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                uav_init.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
                uav_init.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
                uav_init.newLayout = VK_IMAGE_LAYOUT_GENERAL;
                uav_init.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                uav_init.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                uav_init.image = rdna2_uav_image_;
                uav_init.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            }
            {
                auto& uav3_init = init_imgs[idx++];
                uav3_init.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                uav3_init.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                uav3_init.srcAccessMask = 0;
                uav3_init.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                uav3_init.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
                uav3_init.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
                uav3_init.newLayout = VK_IMAGE_LAYOUT_GENERAL;
                uav3_init.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                uav3_init.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                uav3_init.image = rdna2_uav3d_image_;
                uav3_init.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            }

            VkDependencyInfo dep_tex{};
            dep_tex.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_tex.imageMemoryBarrierCount = static_cast<std::uint32_t>(init_imgs.size());
            dep_tex.pImageMemoryBarriers = init_imgs.data();
            vkCmdPipelineBarrier2(cmd, &dep_tex);

            const VkClearColorValue zero_clear{};
            const VkImageSubresourceRange tex_range{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            std::array<VkImageMemoryBarrier2, kMaxSampledTexSlots + kMaxSampledTex3DSlots> to_read_init{};
            std::size_t ridx = 0;
            for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t, ++ridx) {
                vkCmdClearColorImage(cmd, rdna2_tex_images_[t], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &zero_clear, 1, &tex_range);
                to_read_init[ridx].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                to_read_init[ridx].srcStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                to_read_init[ridx].srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                to_read_init[ridx].dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                to_read_init[ridx].dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                to_read_init[ridx].oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                to_read_init[ridx].newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                to_read_init[ridx].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_read_init[ridx].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_read_init[ridx].image = rdna2_tex_images_[t];
                to_read_init[ridx].subresourceRange = tex_range;
            }
            for (std::uint32_t t = 0; t < kMaxSampledTex3DSlots; ++t, ++ridx) {
                vkCmdClearColorImage(cmd, rdna2_tex3d_images_[t], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &zero_clear, 1, &tex_range);
                to_read_init[ridx].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                to_read_init[ridx].srcStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                to_read_init[ridx].srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                to_read_init[ridx].dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                to_read_init[ridx].dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                to_read_init[ridx].oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                to_read_init[ridx].newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                to_read_init[ridx].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_read_init[ridx].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_read_init[ridx].image = rdna2_tex3d_images_[t];
                to_read_init[ridx].subresourceRange = tex_range;
            }
            VkDependencyInfo dep_tex_read{};
            dep_tex_read.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_tex_read.imageMemoryBarrierCount = static_cast<std::uint32_t>(to_read_init.size());
            dep_tex_read.pImageMemoryBarriers = to_read_init.data();
            vkCmdPipelineBarrier2(cmd, &dep_tex_read);
            rdna2_tex_layout_ready_ = true;
        }
        // Helper local (Fase 15): escribe un slot `s` del SSBO V# (64 B cabecera + carga util
        // hasta 64 KiB) y del SSBO SMEM/SRT (hasta 4 KiB) para un draw o dispatch concreto.
        auto write_slot_buffers = [&](std::uint32_t slot_idx,
                                      const std::uint8_t* vsharp_bytes,
                                      std::size_t vsharp_len,
                                      const std::uint8_t* smem_bytes,
                                      std::size_t smem_len,
                                      const std::uint8_t* vs_smem_bytes = nullptr,
                                      std::size_t vs_smem_len = 0) {
            if (!have_rdna2_set || slot_idx >= kMaxRdna2SlotsPerFrame) {
                return;
            }
            if (rdna2_ssbo_mapped_[current_frame_] != nullptr) {
                struct Rdna2DescriptorMetadataBlock {
                    std::uint64_t vsharp_addr;
                    std::uint64_t vsharp_size;
                    std::uint64_t tsharp_addr;
                    std::uint32_t tsharp_width;
                    std::uint32_t tsharp_height;
                    std::uint32_t vsharp_count;
                    std::uint32_t tsharp_count;
                    std::uint32_t ssharp_count;
                    std::uint32_t vsharp_payload_bytes;
                    std::uint64_t tsharp_hash;
                    std::uint64_t reserved;
                };
                static_assert(sizeof(Rdna2DescriptorMetadataBlock) == 64);
                Rdna2DescriptorMetadataBlock meta{};
                meta.vsharp_addr = frame.pm4_vsharp_addr;
                meta.vsharp_size = frame.pm4_vsharp_size;
                meta.tsharp_addr = frame.pm4_tsharp_addr;
                meta.tsharp_width = frame.pm4_tsharp_width;
                meta.tsharp_height = frame.pm4_tsharp_height;
                meta.vsharp_count = frame.pm4_vsharp_count;
                meta.tsharp_count = frame.pm4_tsharp_count;
                meta.ssharp_count = frame.pm4_ssharp_count;
                const std::size_t max_payload = static_cast<std::size_t>(kRdna2SsboBytes) - sizeof(meta);
                const std::size_t copy_len = (vsharp_bytes != nullptr) ? std::min(vsharp_len, max_payload) : 0u;
                meta.vsharp_payload_bytes = static_cast<std::uint32_t>(copy_len);
                meta.tsharp_hash = frame.pm4_tsharp_hash;
                auto* dst = static_cast<std::uint8_t*>(rdna2_ssbo_mapped_[current_frame_])
                          + static_cast<std::size_t>(slot_idx) * static_cast<std::size_t>(kRdna2SsboBytes);
                std::memcpy(dst, &meta, sizeof(meta));
                if (copy_len > 0) {
                    std::memcpy(dst + sizeof(meta), vsharp_bytes, copy_len);
                }
                if (copy_len < 256u) {
                    std::memset(dst + sizeof(meta) + copy_len, 0, 256u - copy_len);
                }
            }
            if (rdna2_smem_mapped_[current_frame_] != nullptr) {
                auto* sdst = static_cast<std::uint8_t*>(rdna2_smem_mapped_[current_frame_])
                           + static_cast<std::size_t>(slot_idx) * static_cast<std::size_t>(kRdna2SmemBytes);
                const std::size_t total = static_cast<std::size_t>(kRdna2SmemBytes);
                const std::size_t slen = (smem_bytes != nullptr) ? std::min(smem_len, total) : 0u;
                if (slen > 0) {
                    std::memcpy(sdst, smem_bytes, slen);
                }
                if (slen < total) {
                    std::memset(sdst + slen, 0, total - slen);
                }
                if (vs_smem_bytes != nullptr && vs_smem_len > 0) {
                    constexpr std::size_t kVsLegacyBaseBytes = 512u * 4u;
                    const std::size_t vs_cap = (total > kVsLegacyBaseBytes)
                        ? std::min<std::size_t>(2048u, total - kVsLegacyBaseBytes)
                        : 0u;
                    const std::size_t vs_len = std::min(vs_smem_len, vs_cap);
                    if (vs_len > 0) {
                        std::memcpy(sdst + kVsLegacyBaseBytes, vs_smem_bytes, vs_len);
                    }
                }
            }
        };

        // Helper local (Fase 13/15/17): sube una textura T# decodificada al slot `tex_slot` (0..7)
        // del banco `rdna2_tex_images_` usando regiones disjuntas del buffer staging por frame.
        std::uint32_t tex_uploads_this_frame = 0;
        auto upload_tsharp_slot_if_needed = [&](std::uint32_t tex_slot,
                                                const std::uint8_t* rgba,
                                                std::uint32_t tw,
                                                std::uint32_t th,
                                                std::uint64_t taddr,
                                                std::uint64_t thash) -> bool {
            if (!have_rdna2_set || tex_slot >= kMaxSampledTexSlots || rgba == nullptr ||
                tw != kRdna2TexWidth || th != kRdna2TexHeight ||
                rdna2_tex_staging_mapped_[current_frame_] == nullptr) {
                return false;
            }
            if (taddr == rdna2_tex_cached_addrs_[tex_slot] &&
                thash == rdna2_tex_cached_hashes_[tex_slot] &&
                rdna2_tex_cached_addrs_[tex_slot] != 0) {
                ++pm4_tsharp_cache_hit_counter_;
                return true;
            }
            if (tex_uploads_this_frame >= kMaxTexUploadsPerFrame) {
                return false;
            }
            const std::uint32_t tex_bpp = vk_format_bytes_per_pixel(rdna2_tex_format_);
            const std::size_t px_count = static_cast<std::size_t>(kRdna2TexWidth) * kRdna2TexHeight;
            const std::size_t single_bytes = px_count * tex_bpp;
            const VkDeviceSize staging_off = static_cast<VkDeviceSize>(tex_uploads_this_frame) * single_bytes;
            auto* dst_ptr = static_cast<std::uint8_t*>(rdna2_tex_staging_mapped_[current_frame_]) + staging_off;
            if (rdna2_tex_format_ == VK_FORMAT_R16G16B16A16_SFLOAT) {
                static const auto kU8ToF16 = []() {
                    std::array<std::uint16_t, 256> lut{};
                    for (std::uint32_t v = 0; v < 256u; ++v) {
                        lut[v] = f32_to_f16(static_cast<float>(v) / 255.0f);
                    }
                    return lut;
                }();
                // Convertir en RAM cacheable antes de un unico memcpy secuencial hacia memoria WC.
                thread_local std::vector<std::uint16_t> tmp_f16;
                const std::size_t total_ch = px_count * 4u;
                if (tmp_f16.size() != total_ch) {
                    tmp_f16.resize(total_ch);
                }
                for (std::size_t k = 0; k < total_ch; ++k) {
                    tmp_f16[k] = kU8ToF16[rgba[k]];
                }
                std::memcpy(dst_ptr, tmp_f16.data(), single_bytes);
            } else {
                std::memcpy(dst_ptr, rgba, single_bytes);
            }
            ++tex_uploads_this_frame;
            vmaFlushAllocation(ctx_->allocator_handle(), rdna2_tex_staging_allocs_[current_frame_], staging_off, single_bytes);

            VkImage dst_img = rdna2_tex_images_[tex_slot];
            VkImageMemoryBarrier2 to_dst{};
            to_dst.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
            to_dst.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
            to_dst.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
            to_dst.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
            to_dst.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
            to_dst.oldLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            to_dst.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            to_dst.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_dst.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_dst.image = dst_img;
            to_dst.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

            VkDependencyInfo dep_dst{};
            dep_dst.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_dst.imageMemoryBarrierCount = 1;
            dep_dst.pImageMemoryBarriers = &to_dst;
            vkCmdPipelineBarrier2(cmd, &dep_dst);

            VkBufferImageCopy region{};
            region.bufferOffset = staging_off;
            region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
            region.imageExtent = {kRdna2TexWidth, kRdna2TexHeight, 1};
            vkCmdCopyBufferToImage(
                cmd,
                rdna2_tex_staging_buffers_[current_frame_],
                dst_img,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                1,
                &region);

            VkImageMemoryBarrier2 to_read{};
            to_read.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
            to_read.srcStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
            to_read.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
            to_read.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
            to_read.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
            to_read.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            to_read.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            to_read.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_read.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_read.image = dst_img;
            to_read.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

            VkDependencyInfo dep_read{};
            dep_read.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_read.imageMemoryBarrierCount = 1;
            dep_read.pImageMemoryBarriers = &to_read;
            vkCmdPipelineBarrier2(cmd, &dep_read);

            rdna2_tex_cached_addrs_[tex_slot] = taddr;
            rdna2_tex_cached_hashes_[tex_slot] = thash;
            rdna2_tex_cached_gens_[tex_slot] = 0;
            rdna2_tex_cached_src_w_[tex_slot] = 0;
            rdna2_tex_cached_src_h_[tex_slot] = 0;
            rdna2_tex_cached_kind_[tex_slot] = 0;
            ++pm4_tsharp_upload_counter_;
            return true;
        };

        auto clear_tex_slot_if_dirty = [&](std::uint32_t t) {
            if (!have_rdna2_set || t >= kMaxSampledTexSlots) {
                return;
            }
            if (rdna2_tex_cached_addrs_[t] == 0 &&
                rdna2_tex_cached_hashes_[t] == 0 &&
                rdna2_tex_cached_gens_[t] == 0) {
                return;
            }
            VkImage img = rdna2_tex_images_[t];
            if (img == VK_NULL_HANDLE) {
                return;
            }
            const VkImageSubresourceRange tex_range{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            VkImageMemoryBarrier2 to_dst{};
            to_dst.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
            to_dst.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
            to_dst.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
            to_dst.dstStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
            to_dst.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
            to_dst.oldLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            to_dst.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            to_dst.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_dst.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_dst.image = img;
            to_dst.subresourceRange = tex_range;
            VkDependencyInfo dep_dst{};
            dep_dst.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_dst.imageMemoryBarrierCount = 1;
            dep_dst.pImageMemoryBarriers = &to_dst;
            vkCmdPipelineBarrier2(cmd, &dep_dst);

            const VkClearColorValue zero_clear{};
            vkCmdClearColorImage(cmd, img, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &zero_clear, 1, &tex_range);

            VkImageMemoryBarrier2 to_read{};
            to_read.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
            to_read.srcStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
            to_read.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
            to_read.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
            to_read.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
            to_read.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            to_read.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            to_read.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_read.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_read.image = img;
            to_read.subresourceRange = tex_range;
            VkDependencyInfo dep_read{};
            dep_read.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_read.imageMemoryBarrierCount = 1;
            dep_read.pImageMemoryBarriers = &to_read;
            vkCmdPipelineBarrier2(cmd, &dep_read);

            rdna2_tex_cached_addrs_[t] = 0;
            rdna2_tex_cached_hashes_[t] = 0;
            rdna2_tex_cached_gens_[t] = 0;
            rdna2_tex_cached_src_w_[t] = 0;
            rdna2_tex_cached_src_h_[t] = 0;
            rdna2_tex_cached_kind_[t] = 0;
        };

        // Fase 26 B3: subida perezosa de atlas T# HD (`<= 2048x2048`, `RGBA8`) hacia `hd_tex_cache_`.
        VkDeviceSize hd_tex_staging_cursor = 0;
        auto upload_hd_tsharp_if_needed = [&](std::uint64_t taddr,
                                              const std::uint8_t* data,
                                              std::uint32_t tw,
                                              std::uint32_t th,
                                              std::uint64_t thash,
                                              VkFormat fmt = VK_FORMAT_R8G8B8A8_UNORM,
                                              std::uint16_t dst_sel = 0u,
                                              std::size_t raw_bytes_len = 0u) -> VkImageView {
            if (!have_rdna2_set || taddr < 0x10000ULL || data == nullptr ||
                tw == 0 || th == 0 || tw > kMaxHdTexDim || th > kMaxHdTexDim) {
                return VK_NULL_HANDLE;
            }
            const VkFormat eff_fmt = (fmt == VK_FORMAT_UNDEFINED) ? VK_FORMAT_R8G8B8A8_UNORM : fmt;
            const std::uint32_t bcn_blk_bytes = vk_format_bcn_block_bytes(eff_fmt);
            const bool is_bcn = (bcn_blk_bytes != 0u);
            if (auto it = hd_tex_cache_.find(taddr); it != hd_tex_cache_.end()) {
                if (it->second.initialized && it->second.view != VK_NULL_HANDLE &&
                    it->second.width == tw && it->second.height == th &&
                    it->second.format == eff_fmt && it->second.dst_sel == dst_sel &&
                    thash != 0 && it->second.cpu_hash == thash) {
                    it->second.last_used_frame = frame_counter_;
                    ++pm4_tsharp_cache_hit_counter_;
                    return it->second.view;
                }
            }
            const VkDeviceSize byte_len = is_bcn
                ? (static_cast<VkDeviceSize>((tw + 3u) / 4u) * static_cast<VkDeviceSize>((th + 3u) / 4u) * static_cast<VkDeviceSize>(bcn_blk_bytes))
                : (static_cast<VkDeviceSize>(tw) * th * 4ULL);
            if (is_bcn && raw_bytes_len < static_cast<std::size_t>(byte_len)) {
                return VK_NULL_HANDLE;
            }
            const VkDeviceSize aligned_off = (hd_tex_staging_cursor + 15ULL) & ~static_cast<VkDeviceSize>(15ULL);
            if (byte_len == 0 || aligned_off + byte_len > kRdna2HdTexStagingBytes) {
                return VK_NULL_HANDLE;
            }
            if (!ensure_hd_tex_staging() || rdna2_hd_tex_staging_mapped_[current_frame_] == nullptr) {
                return VK_NULL_HANDLE;
            }
            HdTexSurface* surf = ensure_hd_tex_surface(taddr, tw, th, eff_fmt, dst_sel);
            if (surf == nullptr || surf->image == VK_NULL_HANDLE || surf->view == VK_NULL_HANDLE) {
                return VK_NULL_HANDLE;
            }
            auto* dst_ptr = static_cast<std::uint8_t*>(rdna2_hd_tex_staging_mapped_[current_frame_]) + aligned_off;
            std::memcpy(dst_ptr, data, static_cast<std::size_t>(byte_len));
            hd_tex_staging_cursor = aligned_off + byte_len;
            vmaFlushAllocation(ctx_->allocator_handle(), rdna2_hd_tex_staging_allocs_[current_frame_], aligned_off, byte_len);

            VkImageMemoryBarrier2 to_dst{};
            to_dst.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
            if (surf->initialized) {
                to_dst.srcStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                      VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                      VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                to_dst.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                to_dst.oldLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            } else {
                to_dst.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                to_dst.srcAccessMask = 0;
                to_dst.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
            }
            to_dst.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
            to_dst.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
            to_dst.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            to_dst.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_dst.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_dst.image = surf->image;
            to_dst.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            VkDependencyInfo dep_dst{};
            dep_dst.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_dst.imageMemoryBarrierCount = 1;
            dep_dst.pImageMemoryBarriers = &to_dst;
            vkCmdPipelineBarrier2(cmd, &dep_dst);

            VkBufferImageCopy region{};
            region.bufferOffset = aligned_off;
            region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
            region.imageExtent = {tw, th, 1};
            vkCmdCopyBufferToImage(
                cmd,
                rdna2_hd_tex_staging_buffers_[current_frame_],
                surf->image,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                1,
                &region);

            VkImageMemoryBarrier2 to_read{};
            to_read.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
            to_read.srcStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
            to_read.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
            to_read.dstStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                   VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                   VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
            to_read.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
            to_read.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            to_read.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            to_read.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_read.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_read.image = surf->image;
            to_read.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            VkDependencyInfo dep_read{};
            dep_read.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_read.imageMemoryBarrierCount = 1;
            dep_read.pImageMemoryBarriers = &to_read;
            vkCmdPipelineBarrier2(cmd, &dep_read);

            surf->cpu_hash = thash;
            surf->last_used_frame = frame_counter_;
            surf->initialized = true;
            ++pm4_tsharp_upload_counter_;
            if (is_bcn) {
                ++pm4_bcn_native_upload_counter_;
            }
            return surf->view;
        };

        // Helper local (Fase 17/26 B3): enlaza todos los slots `T#` (`0..15`) de un draw o dispatch,
        // priorizando muestreo nativo directo de `Cb0Surface` y atlas HD persistentes (`hd_tex_cache_`),
        // cayendo a snapshot 256x256 cuando hay self-read (`excluded`), recorte parcial o textura chica.
        auto bind_sampled_tex_slots = [&](std::uint32_t op_slot,
                                          const std::array<GuestFramePresentData::TexSlotBind, kMaxSampledTexSlots>& slots,
                                          std::uint32_t slot_count,
                                          const std::uint64_t* exclude_vas,
                                          std::size_t exclude_count) {
            if (!have_rdna2_set) {
                return;
            }
            const bool allow_custom_b1 =
                (op_slot < kMaxRdna2SlotsPerFrame) &&
                (rdna2_desc_sets_[current_frame_][op_slot] != VK_NULL_HANDLE) &&
                (rdna2_sampler_ != VK_NULL_HANDLE) &&
                !(op_slot == 0u && last_cb0_rendered_va_ == 0u);
            std::array<VkImageView, kMaxSampledTexSlots> custom_tex_views{};
            bool any_custom_tex2d = false;
            std::uint32_t scratch_in_use_mask = 0u;
            auto is_excluded = [&](std::uint64_t va) -> bool {
                if (va == 0 || exclude_vas == nullptr) {
                    return false;
                }
                for (std::size_t ex = 0; ex < exclude_count; ++ex) {
                    if (exclude_vas[ex] != 0 && exclude_vas[ex] == va) {
                        return true;
                    }
                }
                return false;
            };
            const std::uint32_t n = std::min(slot_count, kMaxSampledTexSlots);
            // Fase 22: `trace_last_slots_` solo se mantiene con la traza activa (costo cero apagada).
            if (trace_enabled_) {
                for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
                    trace_last_slots_[t] = TraceSlotInfo{};
                }
            }
            for (std::uint32_t t = 0; t < n; ++t) {
                const auto& ts = slots[t];
                bool bound_from_gpu = false;
                const bool excluded = is_excluded(ts.addr);
                if (trace_enabled_) {
                    trace_last_slots_[t].addr = ts.addr;
                    if (ts.addr == 0) {
                        trace_last_slots_[t].status = "ZERO_ADDR";
                    } else if (excluded) {
                        trace_last_slots_[t].status = "EXCLUDED_SELF";
                    }
                }
                // Fase 19: permitir snapshot GPU-to-GPU de la generacion previa cuando el shader
                // lee una superficie que tambien es destino (UAV/CB0) del mismo pase. Como
                // `rdna2_tex_images_[t]` es un `VkImage` separado y el blit ocurre ANTES de
                // transicionar el destino a GENERAL/COLOR_ATTACHMENT_OPTIMAL, no hay hazard R/W.
                if (ts.addr != 0) {
                    Cb0Surface* cb_cand = nullptr;
                    auto src_it = cb0_surface_cache_.find(ts.addr);
                    if (src_it != cb0_surface_cache_.end() &&
                        !src_it->second.is_3d &&
                        (src_it->second.initialized || src_it->second.gpu_written) &&
                        src_it->second.image != VK_NULL_HANDLE &&
                        src_it->second.current_layout != VK_IMAGE_LAYOUT_UNDEFINED) {
                        src_it->second.last_used_frame = frame_counter_;
                        cb_cand = &src_it->second;
                    }
                    DepthSurface* ds_cand = nullptr;
                    bool ds_is_stencil = false;
                    auto d_it = depth_surface_cache_.find(ts.addr);
                    if (d_it != depth_surface_cache_.end() &&
                        (d_it->second.initialized || d_it->second.gpu_written) &&
                        d_it->second.image != VK_NULL_HANDLE &&
                        d_it->second.depth_view != VK_NULL_HANDLE &&
                        d_it->second.current_layout != VK_IMAGE_LAYOUT_UNDEFINED) {
                        ds_cand = &d_it->second;
                        ds_is_stencil = false;
                    } else {
                        auto s_map = stencil_va_to_depth_va_.find(ts.addr);
                        if (s_map != stencil_va_to_depth_va_.end()) {
                            auto d2_it = depth_surface_cache_.find(s_map->second);
                            if (d2_it != depth_surface_cache_.end() &&
                                d2_it->second.has_stencil &&
                                (d2_it->second.initialized || d2_it->second.gpu_written) &&
                                d2_it->second.image != VK_NULL_HANDLE &&
                                d2_it->second.stencil_view != VK_NULL_HANDLE &&
                                d2_it->second.current_layout != VK_IMAGE_LAYOUT_UNDEFINED) {
                                ds_cand = &d2_it->second;
                                ds_is_stencil = true;
                            }
                        }
                    }
                    const std::uint64_t ds_eff_gen = (ds_cand != nullptr)
                        ? (ds_is_stencil ? ds_cand->stencil_write_gen : ds_cand->write_gen)
                        : 0u;
                    // Fase 30: proteger `DepthSurface` frente al secuestro por `UAV2D` sobre la misma VA
                    // (ej. `DISP #4` en `0x5002870000`); solo un draw grafico real (`cb_written`) posterior prevalece.
                    const std::uint64_t cb_real_gen = (cb_cand != nullptr && cb_cand->cb_written)
                        ? cb_cand->cb_write_gen
                        : 0u;
                    const bool pick_ds = (ds_cand != nullptr) &&
                        (ds_is_stencil || cb_cand == nullptr ||
                         (ds_eff_gen > 0u &&
                          (ds_eff_gen > cb_cand->write_gen ||
                           (ds_cand->gpu_written && ds_eff_gen > cb_real_gen))));
                    // Fase 31: fallback acotado `<=4x4` SSBO->2D para superficies diminutas escritas
                    // por Compute en `ssbo_buffer_cache_` y muestreadas como `T#` 2D lineal (ej. 1x1
                    // auto-exposicion `0x50091c0800` RGBA8 `0x38` leida por `ps=0x80003b0a00`).
                    if (!pick_ds && !excluded && allow_custom_b1 &&
                        ts.req_w >= 1u && ts.req_w <= 4u && ts.req_h >= 1u && ts.req_h <= 4u) {
                        GpuSsboBuffer* ssbo_src = find_ssbo_containing(ts.addr);
                        if (ssbo_src != nullptr && ssbo_src->buffer != VK_NULL_HANDLE && ssbo_src->initialized &&
                            ssbo_src->gpu_written &&
                            (cb_cand == nullptr || (!cb_cand->cb_written && ssbo_src->write_gen > cb_cand->write_gen))) {
                            VkFormat s2d_fmt = VK_FORMAT_UNDEFINED;
                            switch (ts.tsharp_fmt) {
                                case 0x38u: case 0x39u: case 0x3Au: case 0x3Bu: case 0x3Cu: case 0x3Du: case 0x82u:
                                    s2d_fmt = VK_FORMAT_R8G8B8A8_UNORM;
                                    break;
                                case 0x47u:
                                    s2d_fmt = VK_FORMAT_R16G16B16A16_SFLOAT;
                                    break;
                                case 0x41u: case 0x42u: case 0x43u: case 0x44u: case 0x45u: case 0x46u:
                                    s2d_fmt = VK_FORMAT_R16G16B16A16_UNORM;
                                    break;
                                case 0x16u:
                                    s2d_fmt = VK_FORMAT_R32_SFLOAT;
                                    break;
                                case 0x1Du:
                                    s2d_fmt = VK_FORMAT_R16G16_SFLOAT;
                                    break;
                                case 0x0Du:
                                    s2d_fmt = VK_FORMAT_R16_SFLOAT;
                                    break;
                                case 0x24u:
                                    s2d_fmt = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
                                    break;
                                case 0x4Du:
                                    s2d_fmt = VK_FORMAT_R32G32B32A32_SFLOAT;
                                    break;
                                default:
                                    break;
                            }
                            if (s2d_fmt != VK_FORMAT_UNDEFINED && cb_format_caps_.supports(s2d_fmt)) {
                                const std::uint32_t bpp = vk_format_bytes_per_pixel(s2d_fmt);
                                const VkDeviceSize ssbo_rel = static_cast<VkDeviceSize>(ts.addr - ssbo_src->base_va);
                                const std::uint32_t row_elems = (ts.req_h > 1u)
                                    ? std::max<std::uint32_t>(ts.req_w, 256u / std::max<std::uint32_t>(bpp, 1u))
                                    : ts.req_w;
                                const VkDeviceSize need_bytes =
                                    static_cast<VkDeviceSize>(ts.req_h > 1u ? ((ts.req_h - 1u) * row_elems + ts.req_w) : ts.req_w) *
                                    static_cast<VkDeviceSize>(bpp);
                                const VkDeviceSize req_align = std::max<VkDeviceSize>(bpp, 4u);
                                if (bpp > 0u && (ssbo_rel % req_align) == 0u &&
                                    ssbo_rel + need_bytes <= ssbo_src->size_bytes) {
                                    Cb0Surface* dst_s = ensure_cb0_surface(ts.addr, ts.req_w, ts.req_h, s2d_fmt);
                                    if (dst_s != nullptr && !dst_s->is_3d && dst_s->image != VK_NULL_HANDLE &&
                                        dst_s->view != VK_NULL_HANDLE && dst_s->format == s2d_fmt &&
                                        dst_s->width == ts.req_w && dst_s->height == ts.req_h) {
                                        VkMemoryBarrier2 buf_bar{};
                                        buf_bar.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
                                        buf_bar.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                               VK_PIPELINE_STAGE_2_TRANSFER_BIT;
                                        buf_bar.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                                                                VK_ACCESS_2_TRANSFER_WRITE_BIT;
                                        buf_bar.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
                                        buf_bar.dstAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
                                        VkImageMemoryBarrier2 to_dst{};
                                        to_dst.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                                        if (dst_s->current_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                                            to_dst.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                                            to_dst.srcAccessMask = 0;
                                        } else if (dst_s->current_layout == VK_IMAGE_LAYOUT_GENERAL) {
                                            to_dst.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                                            to_dst.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                                                                   VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
                                        } else if (dst_s->current_layout == VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL) {
                                            to_dst.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                                            to_dst.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT |
                                                                   VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT;
                                        } else if (dst_s->current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
                                            to_dst.srcStageMask = VK_PIPELINE_STAGE_2_TRANSFER_BIT;
                                            to_dst.srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
                                        } else {
                                            to_dst.srcStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                                                  VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                                  VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                                            to_dst.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                                        }
                                        to_dst.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
                                        to_dst.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                                        to_dst.oldLayout = dst_s->current_layout;
                                        to_dst.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                                        to_dst.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                        to_dst.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                        to_dst.image = dst_s->image;
                                        to_dst.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
                                        VkDependencyInfo dep_pre{};
                                        dep_pre.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                                        dep_pre.memoryBarrierCount = 1;
                                        dep_pre.pMemoryBarriers = &buf_bar;
                                        dep_pre.imageMemoryBarrierCount = 1;
                                        dep_pre.pImageMemoryBarriers = &to_dst;
                                        vkCmdPipelineBarrier2(cmd, &dep_pre);

                                        VkBufferImageCopy copy_reg{};
                                        copy_reg.bufferOffset = ssbo_rel;
                                        copy_reg.bufferRowLength = (ts.req_h > 1u) ? row_elems : 0u;
                                        copy_reg.bufferImageHeight = 0u;
                                        copy_reg.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
                                        copy_reg.imageExtent = {ts.req_w, ts.req_h, 1u};
                                        vkCmdCopyBufferToImage(
                                            cmd,
                                            ssbo_src->buffer,
                                            dst_s->image,
                                            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                                            1,
                                            &copy_reg);

                                        VkImageMemoryBarrier2 to_sample{};
                                        to_sample.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                                        to_sample.srcStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
                                        to_sample.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                                        to_sample.dstStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                                                 VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                                 VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                                        to_sample.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                                        to_sample.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                                        to_sample.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                                        to_sample.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                        to_sample.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                        to_sample.image = dst_s->image;
                                        to_sample.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
                                        VkDependencyInfo dep_post{};
                                        dep_post.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                                        dep_post.imageMemoryBarrierCount = 1;
                                        dep_post.pImageMemoryBarriers = &to_sample;
                                        vkCmdPipelineBarrier2(cmd, &dep_post);

                                        dst_s->current_layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                                        dst_s->initialized = true;
                                        dst_s->gpu_written = true;
                                        dst_s->write_gen = ssbo_src->write_gen;
                                        dst_s->last_used_frame = frame_counter_;
                                        ssbo_src->last_used_frame = frame_counter_;
                                        custom_tex_views[t] = dst_s->view;
                                        any_custom_tex2d = true;
                                        bound_from_gpu = true;
                                        if (trace_enabled_) {
                                            trace_last_slots_[t].status = "GPU_SSBO_TO_2D";
                                            trace_last_slots_[t].actual_addr = ts.addr;
                                            trace_last_slots_[t].gen = ssbo_src->write_gen;
                                            trace_last_slots_[t].w = dst_s->width;
                                            trace_last_slots_[t].h = dst_s->height;
                                            trace_last_slots_[t].actual_image = dst_s->image;
                                            trace_last_slots_[t].actual_format = dst_s->format;
                                            trace_last_slots_[t].actual_w = dst_s->width;
                                            trace_last_slots_[t].actual_h = dst_s->height;
                                            trace_last_slots_[t].can_trace_dump = true;
                                        }
                                        ++pm4_surface_chain_hit_counter_;
                                    }
                                }
                            }
                        }
                    }
                    if (!bound_from_gpu && pick_ds) {
                        DepthSurface& src_ds = *ds_cand;
                        const std::uint32_t base_w = (src_ds.active_w > 0u) ? std::min(src_ds.active_w, src_ds.width) : src_ds.width;
                        const std::uint32_t base_h = (src_ds.active_h > 0u) ? std::min(src_ds.active_h, src_ds.height) : src_ds.height;
                        const std::uint32_t src_w = (ts.req_w > 0u) ? std::min(base_w, ts.req_w) : base_w;
                        const std::uint32_t src_h = (ts.req_h > 0u) ? std::min(base_h, ts.req_h) : base_h;
                        const std::uint8_t cache_kind = ds_is_stencil ? 2u : 1u;
                        const bool use_native_ds =
                            allow_custom_b1 && (src_w > kRdna2TexWidth || src_h > kRdna2TexHeight);
                        bool scratch_hit = false;
                        NativeScratchTex* ds_scratch = use_native_ds
                            ? acquire_native_scratch_tex(
                                  ts.addr, ds_eff_gen, src_w, src_h, cache_kind, scratch_in_use_mask, scratch_hit)
                            : nullptr;
                        if (ds_scratch != nullptr && scratch_hit && ds_eff_gen != 0u) {
                            custom_tex_views[t] = ds_scratch->view;
                            any_custom_tex2d = true;
                            bound_from_gpu = true;
                            if (trace_enabled_) {
                                trace_last_slots_[t].status = ds_is_stencil ? "GPU_HIT_STENCIL_HD" : "GPU_HIT_DEPTH_HD";
                                trace_last_slots_[t].actual_addr = ts.addr;
                                trace_last_slots_[t].gen = ds_eff_gen;
                                trace_last_slots_[t].w = ds_scratch->width;
                                trace_last_slots_[t].h = ds_scratch->height;
                                trace_last_slots_[t].actual_image = ds_scratch->image;
                                trace_last_slots_[t].actual_format = rdna2_tex_format_;
                                trace_last_slots_[t].actual_w = ds_scratch->width;
                                trace_last_slots_[t].actual_h = ds_scratch->height;
                                trace_last_slots_[t].can_trace_dump = true;
                            }
                            ++pm4_tsharp_cache_hit_counter_;
                        } else if (!use_native_ds &&
                            rdna2_tex_cached_addrs_[t] == ts.addr &&
                            rdna2_tex_cached_gens_[t] == ds_eff_gen &&
                            rdna2_tex_cached_src_w_[t] == src_w &&
                            rdna2_tex_cached_src_h_[t] == src_h &&
                            rdna2_tex_cached_kind_[t] == cache_kind &&
                            ds_eff_gen != 0) {
                            bound_from_gpu = true;
                            if (trace_enabled_) {
                                trace_last_slots_[t].status = ds_is_stencil ? "GPU_HIT_STENCIL" : "GPU_HIT_DEPTH";
                                trace_last_slots_[t].actual_addr = rdna2_tex_cached_addrs_[t];
                                trace_last_slots_[t].gen = ds_eff_gen;
                                trace_last_slots_[t].w = src_w;
                                trace_last_slots_[t].h = src_h;
                                trace_last_slots_[t].actual_image = rdna2_tex_images_[t];
                                trace_last_slots_[t].actual_format = rdna2_tex_format_;
                                trace_last_slots_[t].actual_w = kRdna2TexWidth;
                                trace_last_slots_[t].actual_h = kRdna2TexHeight;
                                trace_last_slots_[t].can_trace_dump = true;
                            }
                            ++pm4_tsharp_cache_hit_counter_;
                        } else if (ensure_depth_conv_pipelines() && ds_conv_next_slot_ < kMaxDepthConvSetsPerFrame) {
                            const VkPipeline conv_pipe = ds_is_stencil ? ds_conv_stencil_pipe_ : ds_conv_depth_pipe_;
                            const VkImageView conv_src_view = ds_is_stencil ? src_ds.stencil_view : src_ds.depth_view;
                            const VkDescriptorSet conv_dset = ds_conv_desc_sets_[current_frame_][ds_conv_next_slot_];
                            if (conv_pipe != VK_NULL_HANDLE && conv_src_view != VK_NULL_HANDLE && conv_dset != VK_NULL_HANDLE) {
                                ++ds_conv_next_slot_;
                                const bool to_scratch = (ds_scratch != nullptr);
                                const VkImage dst_img = to_scratch ? ds_scratch->image : rdna2_tex_images_[t];
                                const VkImageView dst_view = to_scratch ? ds_scratch->view : rdna2_tex_views_[t];
                                const std::uint32_t dst_w = to_scratch ? ds_scratch->width : kRdna2TexWidth;
                                const std::uint32_t dst_h = to_scratch ? ds_scratch->height : kRdna2TexHeight;
                                const VkImageLayout dst_old_layout = to_scratch
                                    ? ds_scratch->current_layout
                                    : VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;

                                VkDescriptorImageInfo src_info{};
                                src_info.sampler = ds_conv_sampler_;
                                src_info.imageView = conv_src_view;
                                src_info.imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                                VkDescriptorImageInfo dst_info{};
                                dst_info.imageView = dst_view;
                                dst_info.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
                                VkWriteDescriptorSet wds[2]{};
                                wds[0].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                                wds[0].dstSet = conv_dset;
                                wds[0].dstBinding = 0;
                                wds[0].descriptorCount = 1;
                                wds[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
                                wds[0].pImageInfo = &src_info;
                                wds[1].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                                wds[1].dstSet = conv_dset;
                                wds[1].dstBinding = 1;
                                wds[1].descriptorCount = 1;
                                wds[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
                                wds[1].pImageInfo = &dst_info;
                                vkUpdateDescriptorSets(ctx_->device(), 2, wds, 0, nullptr);

                                // Sin `separateDepthStencilLayouts`, transicionar siempre ambos aspectos si `has_stencil`.
                                const VkImageAspectFlags ds_aspect = src_ds.has_stencil
                                    ? (VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT)
                                    : VK_IMAGE_ASPECT_DEPTH_BIT;
                                VkImageMemoryBarrier2 prep_ds[2]{};
                                std::uint32_t prep_cnt = 0;
                                if (src_ds.current_layout != VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
                                    auto& b0 = prep_ds[prep_cnt++];
                                    b0.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                                    if (src_ds.current_layout == VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL) {
                                        b0.srcStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                                        b0.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                                    } else {
                                        b0.srcStageMask = VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT |
                                                           VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT;
                                        b0.srcAccessMask = VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT;
                                    }
                                    b0.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                                    b0.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                                    b0.oldLayout = src_ds.current_layout;
                                    b0.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                                    b0.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                    b0.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                    b0.image = src_ds.image;
                                    b0.subresourceRange = {ds_aspect, 0, 1, 0, 1};
                                }
                                {
                                    auto& b1 = prep_ds[prep_cnt++];
                                    b1.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                                    if (dst_old_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                                        b1.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                                        b1.srcAccessMask = 0;
                                    } else {
                                        b1.srcStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                                          VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                          VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                                        b1.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                                    }
                                    b1.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                                    b1.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
                                    b1.oldLayout = dst_old_layout;
                                    b1.newLayout = VK_IMAGE_LAYOUT_GENERAL;
                                    b1.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                    b1.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                    b1.image = dst_img;
                                    b1.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
                                }
                                VkDependencyInfo dep_ds{};
                                dep_ds.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                                dep_ds.imageMemoryBarrierCount = prep_cnt;
                                dep_ds.pImageMemoryBarriers = prep_ds;
                                vkCmdPipelineBarrier2(cmd, &dep_ds);
                                src_ds.current_layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;

                                struct DsConvPush {
                                    float scale_x;
                                    float scale_y;
                                    std::uint32_t dst_w;
                                    std::uint32_t dst_h;
                                };
                                const DsConvPush push{
                                    std::clamp(static_cast<float>(src_w) / static_cast<float>(std::max(1u, src_ds.width)), 0.001f, 1.0f),
                                    std::clamp(static_cast<float>(src_h) / static_cast<float>(std::max(1u, src_ds.height)), 0.001f, 1.0f),
                                    dst_w,
                                    dst_h,
                                };
                                vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, conv_pipe);
                                vkCmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ds_conv_layout_, 0, 1, &conv_dset, 0, nullptr);
                                vkCmdPushConstants(cmd, ds_conv_layout_, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(push), &push);
                                vkCmdDispatch(cmd, (dst_w + 7u) / 8u, (dst_h + 7u) / 8u, 1u);

                                VkImageMemoryBarrier2 tex_to_read{};
                                tex_to_read.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                                tex_to_read.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                                tex_to_read.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
                                tex_to_read.dstStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                                           VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                           VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                                tex_to_read.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                                tex_to_read.oldLayout = VK_IMAGE_LAYOUT_GENERAL;
                                tex_to_read.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                                tex_to_read.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                tex_to_read.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                tex_to_read.image = dst_img;
                                tex_to_read.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
                                VkDependencyInfo dep_read{};
                                dep_read.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                                dep_read.imageMemoryBarrierCount = 1;
                                dep_read.pImageMemoryBarriers = &tex_to_read;
                                vkCmdPipelineBarrier2(cmd, &dep_read);

                                if (to_scratch) {
                                    ds_scratch->current_layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                                    ds_scratch->cached_va = ts.addr;
                                    ds_scratch->cached_gen = ds_eff_gen;
                                    ds_scratch->cached_src_w = src_w;
                                    ds_scratch->cached_src_h = src_h;
                                    ds_scratch->cached_kind = cache_kind;
                                    custom_tex_views[t] = ds_scratch->view;
                                    any_custom_tex2d = true;
                                } else {
                                    rdna2_tex_cached_addrs_[t] = ts.addr;
                                    rdna2_tex_cached_hashes_[t] = 0;
                                    rdna2_tex_cached_gens_[t] = ds_eff_gen;
                                    rdna2_tex_cached_src_w_[t] = src_w;
                                    rdna2_tex_cached_src_h_[t] = src_h;
                                    rdna2_tex_cached_kind_[t] = cache_kind;
                                }
                                bound_from_gpu = true;
                                if (trace_enabled_) {
                                    trace_last_slots_[t].status = ds_is_stencil
                                        ? (to_scratch ? "GPU_CONV_STENCIL_HD" : "GPU_CONV_STENCIL")
                                        : (to_scratch ? "GPU_CONV_DEPTH_HD" : "GPU_CONV_DEPTH");
                                    trace_last_slots_[t].actual_addr = to_scratch ? ts.addr : rdna2_tex_cached_addrs_[t];
                                    trace_last_slots_[t].gen = ds_eff_gen;
                                    trace_last_slots_[t].w = to_scratch ? dst_w : src_w;
                                    trace_last_slots_[t].h = to_scratch ? dst_h : src_h;
                                    trace_last_slots_[t].actual_image = dst_img;
                                    trace_last_slots_[t].actual_format = rdna2_tex_format_;
                                    trace_last_slots_[t].actual_w = dst_w;
                                    trace_last_slots_[t].actual_h = dst_h;
                                    trace_last_slots_[t].can_trace_dump = true;
                                }
                                ++pm4_surface_chain_hit_counter_;
                                ++pm4_depth_sample_conv_counter_;
                            }
                        }
                    } else if (!bound_from_gpu && cb_cand != nullptr) {
                        Cb0Surface& src_cb0 = *cb_cand;
                        const std::uint32_t base_w = (src_cb0.active_w > 0u) ? std::min(src_cb0.active_w, src_cb0.width) : src_cb0.width;
                        const std::uint32_t base_h = (src_cb0.active_h > 0u) ? std::min(src_cb0.active_h, src_cb0.height) : src_cb0.height;
                        const std::uint32_t src_w = (ts.req_w > 0u) ? std::min(base_w, ts.req_w) : base_w;
                        const std::uint32_t src_h = (ts.req_h > 0u) ? std::min(base_h, ts.req_h) : base_h;
                        // Fase 26 B3: muestreo nativo directo sobre `src_cb0.view` cuando la lectura es
                        // de extension completa y no entra en conflicto R/W (`!excluded`), evitando el
                        // downscale a `256x256` que pixelaba el texto UI compuesto sobre `CB0`.
                        const bool can_sample_native = allow_custom_b1 && !excluded &&
                                                       !src_cb0.is_3d &&
                                                       src_cb0.view != VK_NULL_HANDLE &&
                                                       src_w == src_cb0.width && src_h == src_cb0.height;
                        if (can_sample_native) {
                            if (src_cb0.current_layout != VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
                                VkImageMemoryBarrier2 to_sample{};
                                to_sample.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                                if (src_cb0.current_layout == VK_IMAGE_LAYOUT_GENERAL) {
                                    to_sample.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                                    to_sample.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
                                } else if (src_cb0.current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
                                    to_sample.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                                    to_sample.srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
                                } else {
                                    to_sample.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                                    to_sample.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
                                }
                                to_sample.dstStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                                         VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                         VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                                to_sample.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                                to_sample.oldLayout = src_cb0.current_layout;
                                to_sample.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                                to_sample.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                to_sample.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                                to_sample.image = src_cb0.image;
                                to_sample.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
                                VkDependencyInfo dep_sample{};
                                dep_sample.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                                dep_sample.imageMemoryBarrierCount = 1;
                                dep_sample.pImageMemoryBarriers = &to_sample;
                                vkCmdPipelineBarrier2(cmd, &dep_sample);
                                src_cb0.current_layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                            }
                            custom_tex_views[t] = src_cb0.view;
                            any_custom_tex2d = true;
                            bound_from_gpu = true;
                            if (trace_enabled_) {
                                trace_last_slots_[t].status = src_cb0.is_storage_uav ? "GPU_NATIVE_UAV" : "GPU_NATIVE_CB0";
                                trace_last_slots_[t].actual_addr = ts.addr;
                                trace_last_slots_[t].gen = src_cb0.write_gen;
                                trace_last_slots_[t].w = src_w;
                                trace_last_slots_[t].h = src_h;
                                trace_last_slots_[t].actual_image = src_cb0.image;
                                trace_last_slots_[t].actual_format = src_cb0.format;
                                trace_last_slots_[t].actual_w = src_cb0.width;
                                trace_last_slots_[t].actual_h = src_cb0.height;
                                trace_last_slots_[t].can_trace_dump = true;
                            }
                            ++pm4_surface_chain_hit_counter_;
                        } else {
                        const bool use_native_cb =
                            allow_custom_b1 && (src_w > kRdna2TexWidth || src_h > kRdna2TexHeight);
                        bool cb_scratch_hit = false;
                        NativeScratchTex* cb_scratch = use_native_cb
                            ? acquire_native_scratch_tex(
                                  ts.addr, src_cb0.write_gen, src_w, src_h, 0u, scratch_in_use_mask, cb_scratch_hit)
                            : nullptr;
                        if (cb_scratch != nullptr && cb_scratch_hit && src_cb0.write_gen != 0u) {
                            custom_tex_views[t] = cb_scratch->view;
                            any_custom_tex2d = true;
                            bound_from_gpu = true;
                            if (trace_enabled_) {
                                trace_last_slots_[t].status = excluded
                                    ? (src_cb0.is_storage_uav ? "GPU_SNAP_HIT_UAV_HD" : "GPU_SNAP_HIT_CB0_HD")
                                    : (src_cb0.is_storage_uav ? "GPU_HIT_UAV_HD" : "GPU_HIT_CB0_HD");
                                trace_last_slots_[t].actual_addr = ts.addr;
                                trace_last_slots_[t].gen = src_cb0.write_gen;
                                trace_last_slots_[t].w = cb_scratch->width;
                                trace_last_slots_[t].h = cb_scratch->height;
                                trace_last_slots_[t].actual_image = cb_scratch->image;
                                trace_last_slots_[t].actual_format = rdna2_tex_format_;
                                trace_last_slots_[t].actual_w = cb_scratch->width;
                                trace_last_slots_[t].actual_h = cb_scratch->height;
                                trace_last_slots_[t].can_trace_dump = true;
                            }
                            ++pm4_tsharp_cache_hit_counter_;
                        } else if (!use_native_cb &&
                            rdna2_tex_cached_addrs_[t] == ts.addr &&
                            rdna2_tex_cached_gens_[t] == src_cb0.write_gen &&
                            rdna2_tex_cached_src_w_[t] == src_w &&
                            rdna2_tex_cached_src_h_[t] == src_h &&
                            rdna2_tex_cached_kind_[t] == 0u &&
                            src_cb0.write_gen != 0) {
                            bound_from_gpu = true;
                            if (trace_enabled_) {
                                trace_last_slots_[t].status = excluded
                                    ? (src_cb0.is_storage_uav ? "GPU_SNAP_HIT_UAV" : "GPU_SNAP_HIT_CB0")
                                    : (src_cb0.is_storage_uav ? "GPU_HIT_UAV" : "GPU_HIT_CB0");
                                trace_last_slots_[t].actual_addr = rdna2_tex_cached_addrs_[t];
                                trace_last_slots_[t].gen = src_cb0.write_gen;
                                trace_last_slots_[t].w = src_w;
                                trace_last_slots_[t].h = src_h;
                                trace_last_slots_[t].actual_image = rdna2_tex_images_[t];
                                trace_last_slots_[t].actual_format = rdna2_tex_format_;
                                trace_last_slots_[t].actual_w = kRdna2TexWidth;
                                trace_last_slots_[t].actual_h = kRdna2TexHeight;
                                trace_last_slots_[t].can_trace_dump = true;
                            }
                            ++pm4_tsharp_cache_hit_counter_;
                        } else {
                        const bool to_scratch = (cb_scratch != nullptr);
                        const VkImage dst_img = to_scratch ? cb_scratch->image : rdna2_tex_images_[t];
                        const std::uint32_t dst_w = to_scratch ? cb_scratch->width : kRdna2TexWidth;
                        const std::uint32_t dst_h = to_scratch ? cb_scratch->height : kRdna2TexHeight;
                        const VkImageLayout dst_old_layout = to_scratch
                            ? cb_scratch->current_layout
                            : VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;

                        VkImageMemoryBarrier2 prep_chain[2]{};
                        prep_chain[0].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                        if (src_cb0.current_layout == VK_IMAGE_LAYOUT_GENERAL) {
                            prep_chain[0].srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                            prep_chain[0].srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
                        } else if (src_cb0.current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
                            prep_chain[0].srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                            prep_chain[0].srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
                        } else if (src_cb0.current_layout == VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
                            prep_chain[0].srcStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                                         VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                         VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                            prep_chain[0].srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                        } else {
                            prep_chain[0].srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                            prep_chain[0].srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
                        }
                        prep_chain[0].dstStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                        prep_chain[0].dstAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
                        prep_chain[0].oldLayout = src_cb0.current_layout;
                        prep_chain[0].newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
                        prep_chain[0].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        prep_chain[0].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        prep_chain[0].image = src_cb0.image;
                        prep_chain[0].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

                        prep_chain[1].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                        if (dst_old_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                            prep_chain[1].srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                            prep_chain[1].srcAccessMask = 0;
                        } else {
                            prep_chain[1].srcStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                                         VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                         VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                            prep_chain[1].srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                        }
                        prep_chain[1].dstStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                        prep_chain[1].dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                        prep_chain[1].oldLayout = dst_old_layout;
                        prep_chain[1].newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                        prep_chain[1].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        prep_chain[1].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        prep_chain[1].image = dst_img;
                        prep_chain[1].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

                        VkDependencyInfo dep_chain{};
                        dep_chain.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                        dep_chain.imageMemoryBarrierCount = 2;
                        dep_chain.pImageMemoryBarriers = prep_chain;
                        vkCmdPipelineBarrier2(cmd, &dep_chain);

                        VkImageBlit2 blit_r{};
                        blit_r.sType = VK_STRUCTURE_TYPE_IMAGE_BLIT_2;
                        blit_r.srcSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
                        blit_r.srcOffsets[0] = {0, 0, 0};
                        blit_r.srcOffsets[1] = {
                            static_cast<std::int32_t>(src_w),
                            static_cast<std::int32_t>(src_h),
                            1};
                        blit_r.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
                        blit_r.dstOffsets[0] = {0, 0, 0};
                        blit_r.dstOffsets[1] = {static_cast<std::int32_t>(dst_w), static_cast<std::int32_t>(dst_h), 1};

                        VkBlitImageInfo2 blit_i{};
                        blit_i.sType = VK_STRUCTURE_TYPE_BLIT_IMAGE_INFO_2;
                        blit_i.srcImage = src_cb0.image;
                        blit_i.srcImageLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
                        blit_i.dstImage = dst_img;
                        blit_i.dstImageLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                        blit_i.regionCount = 1;
                        blit_i.pRegions = &blit_r;
                        blit_i.filter = (src_w == dst_w && src_h == dst_h) ? VK_FILTER_NEAREST : VK_FILTER_LINEAR;
                        vkCmdBlitImage2(cmd, &blit_i);
                        src_cb0.current_layout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;

                        VkImageMemoryBarrier2 tex_to_read{};
                        tex_to_read.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                        tex_to_read.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                        tex_to_read.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                        tex_to_read.dstStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                                   VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                   VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                        tex_to_read.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                        tex_to_read.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                        tex_to_read.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                        tex_to_read.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        tex_to_read.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        tex_to_read.image = dst_img;
                        tex_to_read.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

                        VkDependencyInfo dep_read{};
                        dep_read.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                        dep_read.imageMemoryBarrierCount = 1;
                        dep_read.pImageMemoryBarriers = &tex_to_read;
                        vkCmdPipelineBarrier2(cmd, &dep_read);

                        if (to_scratch) {
                            cb_scratch->current_layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                            cb_scratch->cached_va = ts.addr;
                            cb_scratch->cached_gen = src_cb0.write_gen;
                            cb_scratch->cached_src_w = src_w;
                            cb_scratch->cached_src_h = src_h;
                            cb_scratch->cached_kind = 0u;
                            custom_tex_views[t] = cb_scratch->view;
                            any_custom_tex2d = true;
                        } else {
                            rdna2_tex_cached_addrs_[t] = ts.addr;
                            rdna2_tex_cached_hashes_[t] = 0;
                            rdna2_tex_cached_gens_[t] = src_cb0.write_gen;
                            rdna2_tex_cached_src_w_[t] = src_w;
                            rdna2_tex_cached_src_h_[t] = src_h;
                            rdna2_tex_cached_kind_[t] = 0u;
                        }
                        bound_from_gpu = true;
                        if (trace_enabled_) {
                            trace_last_slots_[t].status = excluded
                                ? (src_cb0.is_storage_uav
                                       ? (to_scratch ? "GPU_SNAP_UAV_HD" : "GPU_SNAP_UAV")
                                       : (to_scratch ? "GPU_SNAP_CB0_HD" : "GPU_SNAP_CB0"))
                                : (src_cb0.is_storage_uav
                                       ? (to_scratch ? "GPU_BLIT_UAV_HD" : "GPU_BLIT_UAV")
                                       : (to_scratch ? "GPU_BLIT_CB0_HD" : "GPU_BLIT_CB0"));
                            trace_last_slots_[t].actual_addr = to_scratch ? ts.addr : rdna2_tex_cached_addrs_[t];
                            trace_last_slots_[t].gen = src_cb0.write_gen;
                            trace_last_slots_[t].w = to_scratch ? dst_w : src_w;
                            trace_last_slots_[t].h = to_scratch ? dst_h : src_h;
                            trace_last_slots_[t].actual_image = dst_img;
                            trace_last_slots_[t].actual_format = rdna2_tex_format_;
                            trace_last_slots_[t].actual_w = dst_w;
                            trace_last_slots_[t].actual_h = dst_h;
                            trace_last_slots_[t].can_trace_dump = true;
                        }
                        ++pm4_surface_chain_hit_counter_;
                        }
                        }
                    }
                }
                if (!bound_from_gpu && !excluded && allow_custom_b1 && ts.addr >= 0x10000ULL) {
                    VkImageView hd_view = VK_NULL_HANDLE;
                    std::uint32_t hd_w = 0;
                    std::uint32_t hd_h = 0;
                    const bool is_bcn_slot = vk_format_is_bcn(ts.vk_format);
                    const bool use_hd_cache_slot = is_bcn_slot ||
                                                   ts.vk_format == VK_FORMAT_R8G8B8A8_UNORM ||
                                                   ts.rgba_w > kRdna2TexWidth ||
                                                   ts.rgba_h > kRdna2TexHeight;
                    bool uploaded_hd_now = false;
                    if (ts.rgba != nullptr && use_hd_cache_slot) {
                        hd_view = upload_hd_tsharp_if_needed(
                            ts.addr,
                            ts.rgba,
                            ts.rgba_w,
                            ts.rgba_h,
                            ts.hash,
                            is_bcn_slot ? ts.vk_format : VK_FORMAT_R8G8B8A8_UNORM,
                            ts.dst_sel,
                            ts.raw_bytes_len);
                        hd_w = ts.rgba_w;
                        hd_h = ts.rgba_h;
                        uploaded_hd_now = (hd_view != VK_NULL_HANDLE);
                    }
                    if (hd_view == VK_NULL_HANDLE) {
                        auto hit = hd_tex_cache_.find(ts.addr);
                        if (hit != hd_tex_cache_.end() && hit->second.initialized && hit->second.view != VK_NULL_HANDLE &&
                            (ts.vk_format == VK_FORMAT_UNDEFINED || hit->second.format == ts.vk_format)) {
                            hit->second.last_used_frame = frame_counter_;
                            hd_view = hit->second.view;
                            hd_w = hit->second.width;
                            hd_h = hit->second.height;
                            ++pm4_tsharp_cache_hit_counter_;
                        }
                    }
                    if (hd_view != VK_NULL_HANDLE) {
                        custom_tex_views[t] = hd_view;
                        any_custom_tex2d = true;
                        bound_from_gpu = true;
                        if (trace_enabled_) {
                            trace_last_slots_[t].status = uploaded_hd_now
                                ? (is_bcn_slot ? "CPU_TSHARP_BCN" : "CPU_TSHARP_HD")
                                : "GPU_HIT_HD";
                            trace_last_slots_[t].actual_addr = ts.addr;
                            trace_last_slots_[t].gen = ts.hash;
                            trace_last_slots_[t].w = hd_w;
                            trace_last_slots_[t].h = hd_h;
                            trace_last_slots_[t].can_trace_dump = false;
                        }
                    }
                }
                if (!bound_from_gpu && !excluded && ts.rgba != nullptr) {
                    if (upload_tsharp_slot_if_needed(t, ts.rgba, ts.rgba_w, ts.rgba_h, ts.addr, ts.hash)) {
                        if (trace_enabled_) {
                            trace_last_slots_[t].status = "CPU_TSHARP";
                            trace_last_slots_[t].actual_addr = rdna2_tex_cached_addrs_[t];
                            trace_last_slots_[t].gen = ts.hash;
                            trace_last_slots_[t].w = ts.rgba_w;
                            trace_last_slots_[t].h = ts.rgba_h;
                            trace_last_slots_[t].actual_image = rdna2_tex_images_[t];
                            trace_last_slots_[t].actual_format = rdna2_tex_format_;
                            trace_last_slots_[t].actual_w = kRdna2TexWidth;
                            trace_last_slots_[t].actual_h = kRdna2TexHeight;
                            trace_last_slots_[t].can_trace_dump = true;
                        }
                    } else {
                        clear_tex_slot_if_dirty(t);
                        if (trace_enabled_) {
                            trace_last_slots_[t].status = "UPLOAD_CAP";
                            trace_last_slots_[t].actual_addr = rdna2_tex_cached_addrs_[t];
                            trace_last_slots_[t].gen = 0;
                            trace_last_slots_[t].w = kRdna2TexWidth;
                            trace_last_slots_[t].h = kRdna2TexHeight;
                            trace_last_slots_[t].actual_image = rdna2_tex_images_[t];
                            trace_last_slots_[t].actual_format = rdna2_tex_format_;
                            trace_last_slots_[t].actual_w = kRdna2TexWidth;
                            trace_last_slots_[t].actual_h = kRdna2TexHeight;
                            trace_last_slots_[t].can_trace_dump = true;
                        }
                    }
                } else if (!bound_from_gpu) {
                    clear_tex_slot_if_dirty(t);
                    if (trace_enabled_) {
                        if (ts.addr != 0 && !excluded) {
                            trace_last_slots_[t].status = "STALE_UNBOUND";
                        }
                        trace_last_slots_[t].actual_addr = rdna2_tex_cached_addrs_[t];
                        trace_last_slots_[t].gen = 0;
                        trace_last_slots_[t].w = kRdna2TexWidth;
                        trace_last_slots_[t].h = kRdna2TexHeight;
                        trace_last_slots_[t].actual_image = rdna2_tex_images_[t];
                        trace_last_slots_[t].actual_format = rdna2_tex_format_;
                        trace_last_slots_[t].actual_w = kRdna2TexWidth;
                        trace_last_slots_[t].actual_h = kRdna2TexHeight;
                        trace_last_slots_[t].can_trace_dump = true;
                    }
                }
            }
            if (any_custom_tex2d && allow_custom_b1) {
                std::array<VkDescriptorImageInfo, kMaxSampledTexSlots> t2_binds{};
                for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
                    t2_binds[t].sampler = rdna2_sampler_;
                    t2_binds[t].imageView = (custom_tex_views[t] != VK_NULL_HANDLE) ? custom_tex_views[t] : rdna2_tex_views_[t];
                    t2_binds[t].imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                }
                VkWriteDescriptorSet t2_w{};
                t2_w.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                t2_w.dstSet = rdna2_desc_sets_[current_frame_][op_slot];
                t2_w.dstBinding = 1;
                t2_w.descriptorCount = kMaxSampledTexSlots;
                t2_w.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
                t2_w.pImageInfo = t2_binds.data();
                vkUpdateDescriptorSets(dev, 1, &t2_w, 0, nullptr);
                rdna2_slot_has_custom_tex2d_[current_frame_][op_slot] = true;
                rdna2_used_slots_[current_frame_] = std::max(rdna2_used_slots_[current_frame_], op_slot + 1u);
            }
        };

        // Subida inicial de T# por frame al slot 0 (compatibilidad con compute y draws sin T# propio).
        upload_tsharp_slot_if_needed(
            0u,
            frame.pm4_tsharp_rgba,
            frame.pm4_tsharp_rgba_w,
            frame.pm4_tsharp_rgba_h,
            frame.pm4_tsharp_addr,
            frame.pm4_tsharp_hash);

        std::uint32_t next_slot = 0;
        bool wrote_any_slot = false;

        // Pre-escritura de slots para dispatches y draws del lote antes de emitirlos.
        const bool has_batch_dispatches = (frame.pm4_dispatches != nullptr && frame.pm4_dispatches_count > 0);
        const bool has_batch_draws = (frame.pm4_draws != nullptr && frame.pm4_draws_count > 0);

        // Fase 22 (Bloque 1): latch de ventana de traza evaluado UNA vez por frame, antes de
        // procesar el lote. Los dispatches corren antes que los draws y `pm4_guest_draw_counter_`
        // sube al final de cada draw, asi que sin este latch los dispatches del frame umbral se
        // perdian y los dos caminos usaban gating distinto. La ventana solo consume frames con
        // trabajo PM4 (un frame sin lote no la abre ni la cierra). Costo cero con la traza apagada.
        trace_frame_active_ = false;
        trace_meta_active_ = false;
        if (trace_enabled_) {
            if (trace_max_frames_ == 0) {
                // Modo legado: mismo gating por evento que antes de la Fase 22.
                trace_frame_active_ = true;
            } else if (!trace_window_closed_) {
                if (!trace_window_opened_ && pm4_guest_draw_counter_ > trace_after_draw_) {
                    trace_window_opened_ = true;
                    trace_frames_captured_ = 0;
                }
                if (trace_window_opened_ && (has_batch_dispatches || has_batch_draws)) {
                    trace_frame_active_ = true;
                    trace_meta_active_ = true;
                    if (++trace_frames_captured_ >= trace_max_frames_) {
                        trace_window_closed_ = true;
                        trace_dump_producers_ = true;
                    }
                }
            } else {
                // Ventana cerrada: la tabla ya se emitio con el ultimo frame; se libera y se deja
                // de registrar productores.
                trace_producers_active_ = false;
                if (!trace_va_producers_.empty()) {
                    trace_va_producers_.clear();
                }
            }
        }
        std::array<std::uint32_t, kMaxRdna2SlotsPerFrame> disp_slots{};
        std::array<std::uint32_t, kMaxRdna2SlotsPerFrame> draw_slots{};
        std::array<VkBuffer, kMaxRdna2SlotsPerFrame> draw_index_vk_bufs{};
        std::array<VkDeviceSize, kMaxRdna2SlotsPerFrame> draw_index_offsets{};
        std::array<std::uint32_t, kMaxRdna2SlotsPerFrame> draw_index_counts{};
        std::size_t index_write_cursor = 0;
        const std::size_t max_disp_slots = has_batch_draws
            ? std::max<std::size_t>(
                  static_cast<std::size_t>(kMaxRdna2SlotsPerFrame) -
                      std::min<std::size_t>(frame.pm4_draws_count, 256u),
                  768u)
            : static_cast<std::size_t>(kMaxRdna2SlotsPerFrame);
        const std::size_t n_disp = has_batch_dispatches
            ? std::min(frame.pm4_dispatches_count, max_disp_slots)
            : 0u;
        const std::size_t n_draw = has_batch_draws
            ? std::min(frame.pm4_draws_count, static_cast<std::size_t>(kMaxRdna2SlotsPerFrame) - n_disp)
            : 0u;
        // Contabiliza dispatches y draws recortados por el tope de slots por frame (768 disp / 1024 total).
        if (has_batch_dispatches && frame.pm4_dispatches_count > n_disp) {
            pm4_dispatch_cap_drop_counter_ += static_cast<std::uint64_t>(frame.pm4_dispatches_count - n_disp);
        }
        if (has_batch_draws && frame.pm4_draws_count > n_draw) {
            pm4_draw_cap_drop_counter_ += static_cast<std::uint64_t>(frame.pm4_draws_count - n_draw);
        }
        std::array<std::array<std::uint64_t, kMaxUavImageSlots>, kMaxRdna2SlotsPerFrame> disp_uav_vas{};
        for (auto& arr : disp_uav_vas) {
            arr.fill(0);
        }
        std::array<std::array<std::uint64_t, kMaxUav3DImageSlots>, kMaxRdna2SlotsPerFrame> disp_uav3d_vas{};
        for (auto& arr : disp_uav3d_vas) {
            arr.fill(0);
        }
        // Fase 26 (ABI v26): tracking de VAs de SSBOs enlazados en `binding 7[0..7]` por dispatch
        // y staging por frame para cargas lazy CPU -> GPU.
        std::array<std::array<std::uint64_t, kMaxSsboSlots>, kMaxRdna2SlotsPerFrame> disp_ssbo_vas{};
        for (auto& arr : disp_ssbo_vas) {
            arr.fill(0);
        }
        std::vector<std::array<std::uint64_t, kMaxSsboSlots>> draw_ssbo_vas(n_draw);
        for (auto& arr : draw_ssbo_vas) {
            arr.fill(0);
        }
        // Fase 30: registrar paginas de 4 KiB usadas como origen/destino de comandos indirectos
        // en este lote para preservarlas frente a filtrado `kind == 5/6`, staging RO y eviccion LRU.
        auto register_indirect_page = [&](std::uint64_t va) {
            if (va < 0x10000ULL) {
                return;
            }
            const std::uint64_t page = va >> 12u;
            if (known_indirect_pages_.size() < kMaxKnownIndirectPages || known_indirect_pages_.count(page) > 0u) {
                known_indirect_pages_.insert(page);
            }
        };
        for (std::size_t i = 0; i < n_disp; ++i) {
            if (frame.pm4_dispatches[i].is_indirect) {
                register_indirect_page(frame.pm4_dispatches[i].indirect_addr);
            }
        }
        for (std::size_t i = 0; i < n_draw; ++i) {
            if (frame.pm4_draws[i].is_indirect) {
                register_indirect_page(frame.pm4_draws[i].indirect_addr);
                if (frame.pm4_draws[i].indirect_count_indirect) {
                    register_indirect_page(frame.pm4_draws[i].indirect_count_addr);
                }
            }
        }
        // Fase 31: propagar paginas indirectas a traves de copias `GDS -> Mem` (`kind == 2`) y
        // cadenas `MEM_COPY` (`kind == 7`) antes de `apply_gds_op` para que `ensure_ssbo_buffer`
        // preserve buffers indirectos escritos en el mismo lote.
        if (frame.pm4_gds_ops != nullptr && frame.pm4_gds_ops_count > 0u) {
            for (std::size_t i = 0; i < frame.pm4_gds_ops_count; ++i) {
                const auto& gop = frame.pm4_gds_ops[i];
                if (gop.kind == 2u) {
                    register_indirect_page(gop.mem_va);
                }
            }
            for (int pass = 0; pass < 2; ++pass) {
                for (std::size_t i = 0; i < frame.pm4_gds_ops_count; ++i) {
                    const auto& gop = frame.pm4_gds_ops[i];
                    if (gop.kind == 7u && gop.src_mem_va >= 0x10000ULL && gop.mem_va >= 0x10000ULL) {
                        const bool src_ind = known_indirect_pages_.count(gop.src_mem_va >> 12u) > 0u;
                        const bool dst_ind = known_indirect_pages_.count(gop.mem_va >> 12u) > 0u;
                        if (src_ind && !dst_ind) {
                            register_indirect_page(gop.mem_va);
                        } else if (dst_ind && !src_ind) {
                            register_indirect_page(gop.src_mem_va);
                        }
                    }
                }
            }
        }
        VkDeviceSize ssbo_staging_cursor = 0;
        bool ssbo_uploaded_any = false;
        std::unordered_set<std::uint64_t> ssbo_checked_this_frame;
        std::unordered_map<std::uint64_t, std::pair<VkDeviceSize, VkDeviceSize>> staged_ro_ssbo_map;
        auto bind_ssbo_slots_for_slot = [&](std::uint32_t slot_idx,
                                            const std::array<GuestFramePresentData::SsboSlotBind, kMaxSsboSlots>& slots,
                                            std::uint32_t slot_count,
                                            std::array<std::uint64_t, kMaxSsboSlots>* out_bound_vas,
                                            bool is_draw) {
            if (!have_rdna2_set || slot_idx >= kMaxRdna2SlotsPerFrame || rdna2_dummy_ssbo_buffer_ == VK_NULL_HANDLE) {
                return;
            }
            constexpr VkDeviceSize kMaxRoStageSingleBytes = 4u * 1024u * 1024u;
            const VkDeviceSize align = std::max<VkDeviceSize>(min_ssbo_offset_align_, 16u);
            const std::uint32_t cap = std::min(slot_count, kMaxSsboSlots);
            std::array<VkDescriptorBufferInfo, kMaxSsboSlots> b_infos{};
            std::array<std::uint32_t, kMaxSsboSlots * 4u> meta_dws{};
            bool any_custom = false;
            for (std::uint32_t k = 0; k < kMaxSsboSlots; ++k) {
                b_infos[k].buffer = rdna2_dummy_ssbo_buffer_;
                b_infos[k].offset = 0;
                b_infos[k].range = kRdna2DummySsboBytes;
                if (out_bound_vas != nullptr) {
                    (*out_bound_vas)[k] = 0;
                }
                if (k >= cap || !slots[k].valid || slots[k].addr < 0x10000ULL) {
                    continue;
                }
                // Fase 26 B3 / Fase 27 / Fase 30: V# RO (draws y compute) se sirven desde
                // `rdna2_ssbo_staging_buffers_` cuando no corresponden a buffers GPU/compute residentes
                // ni paginas indirectas conocidas, evitando saturar `ssbo_buffer_cache_` y evicciones LRU.
                if (!slots[k].is_write) {
                    if (is_draw && slots[k].snap_bytes != nullptr && slots[k].snap_bytes_len > 0 &&
                        rdna2_ssbo_staging_buffers_[current_frame_] != VK_NULL_HANDLE &&
                        rdna2_ssbo_staging_mapped_[current_frame_] != nullptr) {
                        const VkDeviceSize want_snap = static_cast<VkDeviceSize>(
                            std::max<std::size_t>(slots[k].snap_bytes_len, 16u));
                        const VkDeviceSize stage_range = (want_snap + 15u) & ~static_cast<VkDeviceSize>(15u);
                        const VkDeviceSize aligned_stg = (ssbo_staging_cursor + (align - 1u)) & ~(align - 1u);
                        if (stage_range <= kMaxRoStageSingleBytes &&
                            aligned_stg + stage_range <= kRdna2SsboStagingBytes) {
                            auto* dst = static_cast<std::uint8_t*>(rdna2_ssbo_staging_mapped_[current_frame_]) + aligned_stg;
                            std::memcpy(dst, slots[k].snap_bytes, slots[k].snap_bytes_len);
                            if (slots[k].snap_bytes_len < static_cast<std::size_t>(stage_range)) {
                                std::memset(
                                    dst + slots[k].snap_bytes_len,
                                    0,
                                    static_cast<std::size_t>(stage_range) - slots[k].snap_bytes_len);
                            }
                            ssbo_staging_cursor = aligned_stg + stage_range;
                            b_infos[k].buffer = rdna2_ssbo_staging_buffers_[current_frame_];
                            b_infos[k].offset = aligned_stg;
                            b_infos[k].range = stage_range;
                            meta_dws[k * 4u + 0u] = 0u;
                            meta_dws[k * 4u + 1u] = slots[k].stride;
                            meta_dws[k * 4u + 2u] = slots[k].format_code;
                            meta_dws[k * 4u + 3u] = slots[k].attr_byte_off;
                            if (out_bound_vas != nullptr) {
                                (*out_bound_vas)[k] = slots[k].addr;
                            }
                            any_custom = true;
                            continue;
                        }
                    }
                    GpuSsboBuffer* gw = find_ssbo_containing(slots[k].addr);
                    if (gw != nullptr && gw->buffer != VK_NULL_HANDLE && (gw->gpu_written || gw->from_compute)) {
                        const VkDeviceSize raw_off = static_cast<VkDeviceSize>(slots[k].addr - gw->base_va);
                        const VkDeviceSize aligned_off = raw_off & ~(align - 1u);
                        const VkDeviceSize delta_bytes = raw_off - aligned_off;
                        const VkDeviceSize avail_range = (gw->size_bytes > aligned_off)
                            ? (gw->size_bytes - aligned_off)
                            : 0u;
                        if (avail_range >= 16u) {
                            gw->last_used_frame = frame_counter_;
                            b_infos[k].buffer = gw->buffer;
                            b_infos[k].offset = aligned_off;
                            b_infos[k].range = avail_range;
                            meta_dws[k * 4u + 0u] = static_cast<std::uint32_t>(delta_bytes >> 2u);
                            meta_dws[k * 4u + 1u] = slots[k].stride;
                            meta_dws[k * 4u + 2u] = slots[k].format_code;
                            meta_dws[k * 4u + 3u] = slots[k].attr_byte_off;
                            if (out_bound_vas != nullptr) {
                                (*out_bound_vas)[k] = gw->base_va;
                            }
                            any_custom = true;
                        }
                        continue;
                    }
                    const bool is_ind_page = known_indirect_pages_.count(slots[k].addr >> 12u) > 0u;
                    const VkDeviceSize want_raw = static_cast<VkDeviceSize>(std::max<std::uint64_t>(slots[k].size, 16ULL));
                    const VkDeviceSize stage_range = (want_raw + 15u) & ~static_cast<VkDeviceSize>(15u);
                    if (!is_ind_page && stage_range <= kMaxRoStageSingleBytes &&
                        rdna2_ssbo_staging_buffers_[current_frame_] != VK_NULL_HANDLE &&
                        rdna2_ssbo_staging_mapped_[current_frame_] != nullptr) {
                        auto sit = staged_ro_ssbo_map.find(slots[k].addr);
                        if (sit != staged_ro_ssbo_map.end() && sit->second.second >= stage_range) {
                            b_infos[k].buffer = rdna2_ssbo_staging_buffers_[current_frame_];
                            b_infos[k].offset = sit->second.first;
                            b_infos[k].range = sit->second.second;
                            meta_dws[k * 4u + 0u] = 0u;
                            meta_dws[k * 4u + 1u] = slots[k].stride;
                            meta_dws[k * 4u + 2u] = slots[k].format_code;
                            meta_dws[k * 4u + 3u] = slots[k].attr_byte_off;
                            if (out_bound_vas != nullptr) {
                                (*out_bound_vas)[k] = slots[k].addr;
                            }
                            any_custom = true;
                            continue;
                        }
                        const VkDeviceSize aligned_stg = (ssbo_staging_cursor + (align - 1u)) & ~(align - 1u);
                        if (aligned_stg + stage_range <= kRdna2SsboStagingBytes) {
                            auto* dst = static_cast<std::uint8_t*>(rdna2_ssbo_staging_mapped_[current_frame_]) + aligned_stg;
                            std::size_t copied = 0;
                            if (yotei_runtime_copy_guest_buffer_bytes(
                                    slots[k].addr,
                                    static_cast<std::uint64_t>(stage_range),
                                    dst,
                                    static_cast<std::size_t>(stage_range),
                                    &copied) != YoteiStatus::Ok) {
                                copied = 0;
                            }
                            if (copied == 0) {
                                continue;
                            }
                            if (copied < static_cast<std::size_t>(stage_range)) {
                                std::memset(dst + copied, 0, static_cast<std::size_t>(stage_range) - copied);
                            }
                            ssbo_staging_cursor = aligned_stg + stage_range;
                            staged_ro_ssbo_map[slots[k].addr] = {aligned_stg, stage_range};
                            b_infos[k].buffer = rdna2_ssbo_staging_buffers_[current_frame_];
                            b_infos[k].offset = aligned_stg;
                            b_infos[k].range = stage_range;
                            meta_dws[k * 4u + 0u] = 0u;
                            meta_dws[k * 4u + 1u] = slots[k].stride;
                            meta_dws[k * 4u + 2u] = slots[k].format_code;
                            meta_dws[k * 4u + 3u] = slots[k].attr_byte_off;
                            if (out_bound_vas != nullptr) {
                                (*out_bound_vas)[k] = slots[k].addr;
                            }
                            any_custom = true;
                            continue;
                        }
                    }
                }
                std::uint64_t raw_off = 0;
                GpuSsboBuffer* buf = ensure_ssbo_buffer(
                    cmd,
                    slots[k].addr,
                    slots[k].size,
                    slots[k].is_write,
                    ssbo_staging_cursor,
                    ssbo_uploaded_any,
                    ssbo_checked_this_frame,
                    &raw_off);
                if (buf == nullptr || buf->buffer == VK_NULL_HANDLE) {
                    continue;
                }
                if (!is_draw || slots[k].is_write) {
                    buf->from_compute = true;
                }
                const VkDeviceSize aligned_off = static_cast<VkDeviceSize>(raw_off) & ~(align - 1u);
                const VkDeviceSize delta_bytes = static_cast<VkDeviceSize>(raw_off) - aligned_off;
                const VkDeviceSize avail_range = (buf->size_bytes > aligned_off)
                    ? (buf->size_bytes - aligned_off)
                    : 0u;
                if (avail_range < 16u) {
                    continue;
                }
                b_infos[k].buffer = buf->buffer;
                b_infos[k].offset = aligned_off;
                b_infos[k].range = avail_range;
                meta_dws[k * 4u + 0u] = static_cast<std::uint32_t>(delta_bytes >> 2u);
                meta_dws[k * 4u + 1u] = slots[k].stride;
                meta_dws[k * 4u + 2u] = slots[k].format_code;
                meta_dws[k * 4u + 3u] = slots[k].attr_byte_off;
                if (out_bound_vas != nullptr) {
                    (*out_bound_vas)[k] = buf->base_va;
                }
                any_custom = true;
            }
            if (rdna2_smem_mapped_[current_frame_] != nullptr) {
                constexpr std::size_t kMetaByteOff = 1920u * 4u;
                static_assert(kMetaByteOff + kMaxSsboSlots * 16u <= kRdna2SmemBytes);
                auto* sdst = static_cast<std::uint8_t*>(rdna2_smem_mapped_[current_frame_])
                           + static_cast<std::size_t>(slot_idx) * static_cast<std::size_t>(kRdna2SmemBytes)
                           + kMetaByteOff;
                std::memcpy(sdst, meta_dws.data(), meta_dws.size() * sizeof(std::uint32_t));
            }
            if (any_custom) {
                const std::uint32_t write_count = std::min<std::uint32_t>(
                    std::max<std::uint32_t>(cap, rdna2_slot_has_custom_ssbo_[current_frame_][slot_idx]),
                    kMaxSsboSlots);
                VkWriteDescriptorSet w_ssbo{};
                w_ssbo.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                w_ssbo.dstSet = rdna2_desc_sets_[current_frame_][slot_idx];
                w_ssbo.dstBinding = 7;
                w_ssbo.descriptorCount = write_count;
                w_ssbo.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
                w_ssbo.pBufferInfo = b_infos.data();
                vkUpdateDescriptorSets(dev, 1, &w_ssbo, 0, nullptr);
                rdna2_slot_has_custom_ssbo_[current_frame_][slot_idx] = static_cast<std::uint8_t>(write_count);
                rdna2_used_slots_[current_frame_] = std::max(rdna2_used_slots_[current_frame_], slot_idx + 1u);
            }
        };
        // Helper (ABI v18): `reset_custom_rdna2_slots()` ya restauro bindings 3, 5 y 6 al inicio
        // del frame tras `collect_retired_cb0_surfaces(false)`.
        auto ensure_img3d_general = [&](Cb0Surface* s3d) {
            if (s3d == nullptr || !s3d->is_3d || s3d->image == VK_NULL_HANDLE) {
                return;
            }
            if (s3d->current_layout == VK_IMAGE_LAYOUT_GENERAL) {
                return;
            }
            const VkImageSubresourceRange rng{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            // Fase 31: solo limpiar a cero en inicializacion inicial (`!initialized || UNDEFINED`);
            // si ya fue inicializada/escrita en otro layout, transicionar directo a GENERAL sin borrar.
            if (!s3d->initialized || s3d->current_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                VkImageMemoryBarrier2 to_clr{};
                to_clr.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                to_clr.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                to_clr.srcAccessMask = 0;
                to_clr.dstStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                to_clr.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                to_clr.oldLayout = s3d->current_layout;
                to_clr.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                to_clr.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_clr.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_clr.image = s3d->image;
                to_clr.subresourceRange = rng;
                VkDependencyInfo dep_clr{};
                dep_clr.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                dep_clr.imageMemoryBarrierCount = 1;
                dep_clr.pImageMemoryBarriers = &to_clr;
                vkCmdPipelineBarrier2(cmd, &dep_clr);
                const VkClearColorValue zero{};
                vkCmdClearColorImage(cmd, s3d->image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &zero, 1, &rng);
                VkImageMemoryBarrier2 to_gen{};
                to_gen.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                to_gen.srcStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                to_gen.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                to_gen.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                to_gen.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                                       VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                to_gen.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                to_gen.newLayout = VK_IMAGE_LAYOUT_GENERAL;
                to_gen.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_gen.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_gen.image = s3d->image;
                to_gen.subresourceRange = rng;
                VkDependencyInfo dep_gen{};
                dep_gen.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                dep_gen.imageMemoryBarrierCount = 1;
                dep_gen.pImageMemoryBarriers = &to_gen;
                vkCmdPipelineBarrier2(cmd, &dep_gen);
                s3d->current_layout = VK_IMAGE_LAYOUT_GENERAL;
                s3d->initialized = true;
                return;
            }
            VkImageMemoryBarrier2 to_gen{};
            to_gen.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
            to_gen.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
            to_gen.srcAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
            to_gen.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
            to_gen.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                                   VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
            to_gen.oldLayout = s3d->current_layout;
            to_gen.newLayout = VK_IMAGE_LAYOUT_GENERAL;
            to_gen.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_gen.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_gen.image = s3d->image;
            to_gen.subresourceRange = rng;
            VkDependencyInfo dep_gen{};
            dep_gen.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_gen.imageMemoryBarrierCount = 1;
            dep_gen.pImageMemoryBarriers = &to_gen;
            vkCmdPipelineBarrier2(cmd, &dep_gen);
            s3d->current_layout = VK_IMAGE_LAYOUT_GENERAL;
        };

        if (has_batch_dispatches || has_batch_draws) {
            // Fase 19/22/23: precalcular el tamano maximo y el formato unido (reticulo monotono)
            // por VA en todo el lote para evitar recreaciones o ping-pong a mitad de frame.
            struct SurfaceReq {
                std::uint32_t w = 0;
                std::uint32_t h = 0;
                VkFormat fmt = VK_FORMAT_UNDEFINED;
            };
            std::unordered_map<std::uint64_t, SurfaceReq> uav_max_extents;
            auto allow_4k_surface = [&](std::uint64_t va) noexcept -> bool {
                return va >= 0x10000ULL &&
                       (is_known_videoout_va(va) || va == active_preferred_cb0_va_ || va == frame.flip_fb_va);
            };
            for (std::size_t i = 0; i < n_disp; ++i) {
                const auto& d = frame.pm4_dispatches[i];
                const std::uint32_t u_count = std::min(d.uav_slot_count, kMaxUavImageSlots);
                for (std::uint32_t u = 0; u < u_count; ++u) {
                    if (d.uav_addrs[u] < 0x10000ULL) {
                        continue;
                    }
                    // Fase 21/27/29: preservar dimensiones exactas de UAVs 2D pequenos (<16x16), reservar 4K
                    // para superficies VideoOut y UAVs despachados explicitamente en rejilla 4K (p. ej. `cs=0x800036ed00`).
                    const bool cs_grid_4k =
                        (static_cast<std::uint64_t>(d.groups_x) * std::max<std::uint64_t>(d.threads_x, 1u) >= 3840ULL) &&
                        (static_cast<std::uint64_t>(d.groups_y) * std::max<std::uint64_t>(d.threads_y, 1u) >= 2160ULL);
                    // Fase 30: no promover a 4K por `cs_grid_4k` VAs ya activas en `depth_surface_cache_`.
                    const bool is_depth_va =
                        (depth_surface_cache_.find(d.uav_addrs[u]) != depth_surface_cache_.end());
                    const bool is_4k = allow_4k_surface(d.uav_addrs[u]) ||
                        (!is_depth_va && cs_grid_4k && d.uav_widths[u] >= 3840u && d.uav_heights[u] >= 2160u);
                    const std::uint32_t max_w = is_4k ? 3840u : 1920u;
                    const std::uint32_t max_h = is_4k ? 2160u : 1080u;
                    const std::uint32_t raw_uw = d.uav_widths[u];
                    const std::uint32_t raw_uh = d.uav_heights[u];
                    const bool small_exact = (raw_uw > 0u && raw_uh > 0u && (raw_uw < 16u || raw_uh < 16u));
                    const std::uint32_t uw = small_exact
                        ? std::clamp(raw_uw, 1u, max_w)
                        : ((raw_uw >= 16u) ? std::clamp(raw_uw, 64u, max_w) : kRdna2TexWidth);
                    const std::uint32_t uh = small_exact
                        ? std::clamp(raw_uh, 1u, max_h)
                        : ((raw_uh >= 16u) ? std::clamp(raw_uh, 64u, max_h) : kRdna2TexHeight);
                    auto& ext = uav_max_extents[d.uav_addrs[u]];
                    ext.w = std::max(ext.w, uw);
                    ext.h = std::max(ext.h, uh);
                }
            }
            // Fase 22/23: incluir todos los MRT activos de los draws del frame y unir `CB_COLORn_INFO`.
            for (std::size_t i = 0; i < n_draw; ++i) {
                const auto& dc = frame.pm4_draws[i];
                if (dc.pipeline == VK_NULL_HANDLE || dc.cb_target_mask == 0u ||
                    dc.cb_shader_mask == 0u || ((dc.cb_color_control >> 4u) & 7u) == 0u) {
                    continue;
                }
                const std::uint32_t att_n = std::clamp<std::uint32_t>(dc.color_attachment_count, 1u, 8u);
                std::array<std::uint64_t, 8> bound_vas{};
                for (std::uint32_t t = 0; t < att_n; ++t) {
                    const bool t_on = ((dc.cb_target_mask >> (4u * t)) & 0xFu) != 0u;
                    const bool s_on = ((dc.cb_shader_mask >> (4u * t)) & 0xFu) != 0u;
                    if (!t_on || !s_on) {
                        continue;
                    }
                    const std::uint64_t va = (t == 0u)
                        ? ((dc.cb_bases[0] >= 0x10000ULL) ? dc.cb_bases[0] : dc.cb0_addr)
                        : dc.cb_bases[t];
                    if (va < 0x10000ULL) {
                        continue;
                    }
                    bool dup_va = false;
                    for (std::uint32_t prev = 0u; prev < t; ++prev) {
                        if (bound_vas[prev] == va) {
                            dup_va = true;
                            break;
                        }
                    }
                    if (dup_va) {
                        continue;
                    }
                    bound_vas[t] = va;
                    const bool is_4k = allow_4k_surface(va);
                    const std::uint32_t raw_w = (dc.cb_widths[t] >= 16u) ? dc.cb_widths[t] : dc.cb0_width;
                    const std::uint32_t raw_h = (dc.cb_heights[t] >= 16u) ? dc.cb_heights[t] : dc.cb0_height;
                    const std::uint32_t rw = (raw_w >= 16u) ? std::min(raw_w, is_4k ? 3840u : 1920u) : extent_.width;
                    const std::uint32_t rh = (raw_h >= 16u) ? std::min(raw_h, is_4k ? 2160u : 1080u) : extent_.height;
                    const VkFormat req_fmt = (dc.cb_vk_formats[t] != VK_FORMAT_UNDEFINED)
                        ? dc.cb_vk_formats[t]
                        : map_cb_color_info_to_vk_format(dc.cb_infos[t], cb_format_caps_);
                    auto& ext = uav_max_extents[va];
                    ext.w = std::max(ext.w, rw);
                    ext.h = std::max(ext.h, rh);
                    ext.fmt = join_surface_vk_format(ext.fmt, req_fmt, cb_format_caps_);
                }
            }
            for (const auto& [uva, ext] : uav_max_extents) {
                (void)ensure_uav_surface(uva, ext.w, ext.h, ext.fmt);
            }
            // Fase 19 (ABI v18): precalcular dimensiones maximas de UAVs 3D (`image3D[4]` RGBA16F).
            if (rdna2_3d_format_ok_) {
                struct Ext3D {
                    std::uint32_t w = 0;
                    std::uint32_t h = 0;
                    std::uint32_t d = 0;
                };
                std::unordered_map<std::uint64_t, Ext3D> uav3d_max_extents;
                for (std::size_t i = 0; i < n_disp; ++i) {
                    const auto& d = frame.pm4_dispatches[i];
                    const std::uint32_t u3_count = std::min(d.uav3d_slot_count, kMaxUav3DImageSlots);
                    for (std::uint32_t u = 0; u < u3_count; ++u) {
                        if (d.uav3d_addrs[u] < 0x10000ULL) {
                            continue;
                        }
                        const std::uint32_t uw = std::clamp<std::uint32_t>(d.uav3d_widths[u], 1u, 256u);
                        const std::uint32_t uh = std::clamp<std::uint32_t>(d.uav3d_heights[u], 1u, 256u);
                        const std::uint32_t ud = std::clamp<std::uint32_t>(d.uav3d_depths[u], 1u, 256u);
                        if (static_cast<std::uint64_t>(uw) * uh * ud > 4ULL * 1024ULL * 1024ULL) {
                            continue;
                        }
                        auto& ext = uav3d_max_extents[d.uav3d_addrs[u]];
                        ext.w = std::max(ext.w, uw);
                        ext.h = std::max(ext.h, uh);
                        ext.d = std::max(ext.d, ud);
                    }
                }
                for (const auto& [uva, ext] : uav3d_max_extents) {
                    (void)ensure_uav3d_surface(uva, ext.w, ext.h, ext.d);
                }
                // Fase 19 (ABI v18): subir texturas 3D decodificadas en CPU (`RGBA16F`) hacia
                // `cb0_surface_cache_` antes de actualizar los descriptor sets de `b5`/`b6`.
                if (frame.pm4_tex3d_uploads != nullptr &&
                    frame.pm4_tex3d_uploads_count > 0 &&
                    rdna2_tex3d_staging_buffers_[current_frame_] != VK_NULL_HANDLE &&
                    rdna2_tex3d_staging_mapped_[current_frame_] != nullptr) {
                    VkDeviceSize staging3d_off = 0;
                    bool uploaded_any_3d = false;
                    for (std::size_t ti = 0; ti < frame.pm4_tex3d_uploads_count; ++ti) {
                        const auto& up = frame.pm4_tex3d_uploads[ti];
                        if (up.addr < 0x10000ULL || up.rgba16f == nullptr ||
                            up.width == 0 || up.height == 0 || up.depth == 0 ||
                            up.width > 64u || up.height > 64u || up.depth > 64u) {
                            continue;
                        }
                        if (auto it_ex = cb0_surface_cache_.find(up.addr); it_ex != cb0_surface_cache_.end()) {
                            it_ex->second.last_used_frame = frame_counter_;
                            if (!it_ex->second.is_3d || it_ex->second.gpu_written) {
                                continue;
                            }
                            if (it_ex->second.initialized &&
                                it_ex->second.width == up.width &&
                                it_ex->second.height == up.height &&
                                it_ex->second.depth == up.depth &&
                                it_ex->second.cpu_hash == up.hash) {
                                continue;
                            }
                        }
                        const VkDeviceSize bytes = static_cast<VkDeviceSize>(up.width) * up.height * up.depth * 8u;
                        const VkDeviceSize aligned_off = (staging3d_off + 15u) & ~static_cast<VkDeviceSize>(15u);
                        if (bytes == 0 || aligned_off + bytes > kRdna2Tex3DStagingBytes) {
                            continue;
                        }
                        Cb0Surface* s3 = ensure_uav3d_surface(up.addr, up.width, up.height, up.depth);
                        if (s3 == nullptr || !s3->is_3d || s3->gpu_written) {
                            continue;
                        }
                        auto* dst = static_cast<std::uint8_t*>(rdna2_tex3d_staging_mapped_[current_frame_]) + aligned_off;
                        std::memcpy(dst, up.rgba16f, static_cast<std::size_t>(bytes));
                        staging3d_off = aligned_off + bytes;
                        uploaded_any_3d = true;

                        const VkImageSubresourceRange rng{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
                        VkImageMemoryBarrier2 to_dst{};
                        to_dst.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                        to_dst.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                        to_dst.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
                        to_dst.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
                        to_dst.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                        to_dst.oldLayout = s3->current_layout;
                        to_dst.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                        to_dst.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        to_dst.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        to_dst.image = s3->image;
                        to_dst.subresourceRange = rng;
                        VkDependencyInfo dep_dst{};
                        dep_dst.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                        dep_dst.imageMemoryBarrierCount = 1;
                        dep_dst.pImageMemoryBarriers = &to_dst;
                        vkCmdPipelineBarrier2(cmd, &dep_dst);

                        VkBufferImageCopy region{};
                        region.bufferOffset = aligned_off;
                        region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
                        region.imageExtent = {up.width, up.height, up.depth};
                        vkCmdCopyBufferToImage(
                            cmd,
                            rdna2_tex3d_staging_buffers_[current_frame_],
                            s3->image,
                            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                            1,
                            &region);

                        VkImageMemoryBarrier2 to_gen{};
                        to_gen.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                        to_gen.srcStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
                        to_gen.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                        to_gen.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                        to_gen.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
                        to_gen.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                        to_gen.newLayout = VK_IMAGE_LAYOUT_GENERAL;
                        to_gen.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        to_gen.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        to_gen.image = s3->image;
                        to_gen.subresourceRange = rng;
                        VkDependencyInfo dep_gen{};
                        dep_gen.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                        dep_gen.imageMemoryBarrierCount = 1;
                        dep_gen.pImageMemoryBarriers = &to_gen;
                        vkCmdPipelineBarrier2(cmd, &dep_gen);

                        s3->current_layout = VK_IMAGE_LAYOUT_GENERAL;
                        s3->initialized = true;
                        s3->cpu_hash = up.hash;
                    }
                    if (uploaded_any_3d) {
                        vmaFlushAllocation(ctx_->allocator_handle(), rdna2_tex3d_staging_allocs_[current_frame_], 0, staging3d_off);
                    }
                }
            }
            for (std::size_t i = 0; i < n_disp; ++i) {
                const std::uint32_t s = next_slot++;
                disp_slots[i] = s;
                const auto& d = frame.pm4_dispatches[i];
                write_slot_buffers(
                    s,
                    d.vsharp_bytes,
                    d.vsharp_bytes_len,
                    d.smem_bytes,
                    d.smem_bytes_len);
                // Fase 16/19 (ABI v10): enlazar en Set 0 binding 3 (`image2D[8]`) hasta 8
                // superficies UAV del GPU Surface Cache (o `rdna2_uav_view_` como respaldo).
                if (have_rdna2_set) {
                    std::array<VkDescriptorImageInfo, kMaxUavImageSlots> uav_binds{};
                    const std::uint32_t u_count = std::min(d.uav_slot_count, kMaxUavImageSlots);
                    bool any_custom_u2 = false;
                    for (std::uint32_t u = 0; u < kMaxUavImageSlots; ++u) {
                        Cb0Surface* uav = nullptr;
                        if (u < u_count && d.uav_addrs[u] >= 0x10000ULL) {
                            auto uav_it = cb0_surface_cache_.find(d.uav_addrs[u]);
                            if (uav_it != cb0_surface_cache_.end() && uav_it->second.is_storage_uav && !uav_it->second.is_3d) {
                                uav_it->second.last_used_frame = frame_counter_;
                                uav = &uav_it->second;
                                disp_uav_vas[i][u] = d.uav_addrs[u];
                                any_custom_u2 = true;
                            }
                        }
                        const VkImageView uv = (uav != nullptr)
                            ? ((uav->uav_view != VK_NULL_HANDLE) ? uav->uav_view : uav->view)
                            : VK_NULL_HANDLE;
                        uav_binds[u].sampler = VK_NULL_HANDLE;
                        uav_binds[u].imageView = (uv != VK_NULL_HANDLE) ? uv : rdna2_uav_view_;
                        uav_binds[u].imageLayout = VK_IMAGE_LAYOUT_GENERAL;
                    }
                    VkWriteDescriptorSet uav_w{};
                    uav_w.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                    uav_w.dstSet = rdna2_desc_sets_[current_frame_][s];
                    uav_w.dstBinding = 3;
                    uav_w.descriptorCount = kMaxUavImageSlots;
                    uav_w.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
                    uav_w.pImageInfo = uav_binds.data();
                    vkUpdateDescriptorSets(dev, 1, &uav_w, 0, nullptr);
                    if (any_custom_u2) {
                        rdna2_slot_has_custom_uav2d_[current_frame_][s] = true;
                        rdna2_used_slots_[current_frame_] = std::max(rdna2_used_slots_[current_frame_], s + 1u);
                    }
                    // Fase 19 (ABI v18): enlazar `binding 6` (`image3D[4]`) y `binding 5` (`sampler3D[4]`).
                    if (rdna2_3d_format_ok_) {
                        const std::uint32_t u3_count = std::min(d.uav3d_slot_count, kMaxUav3DImageSlots);
                        const std::uint32_t t3_count = std::min(d.tex3d_slot_count, kMaxSampledTex3DSlots);
                        bool any_custom_u3 = false;
                        std::array<VkDescriptorImageInfo, kMaxUav3DImageSlots> u3_binds{};
                        for (std::uint32_t u = 0; u < kMaxUav3DImageSlots; ++u) {
                            Cb0Surface* u3 = nullptr;
                            if (u < u3_count && d.uav3d_addrs[u] >= 0x10000ULL) {
                                auto it3 = cb0_surface_cache_.find(d.uav3d_addrs[u]);
                                if (it3 != cb0_surface_cache_.end() && it3->second.is_3d) {
                                    it3->second.last_used_frame = frame_counter_;
                                    u3 = &it3->second;
                                    disp_uav3d_vas[i][u] = d.uav3d_addrs[u];
                                    any_custom_u3 = true;
                                }
                            }
                            u3_binds[u].sampler = VK_NULL_HANDLE;
                            u3_binds[u].imageView = (u3 != nullptr && u3->view != VK_NULL_HANDLE) ? u3->view : rdna2_uav3d_view_;
                            u3_binds[u].imageLayout = VK_IMAGE_LAYOUT_GENERAL;
                        }
                        if (any_custom_u3) {
                            VkWriteDescriptorSet u3_w{};
                            u3_w.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                            u3_w.dstSet = rdna2_desc_sets_[current_frame_][s];
                            u3_w.dstBinding = 6;
                            u3_w.descriptorCount = kMaxUav3DImageSlots;
                            u3_w.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
                            u3_w.pImageInfo = u3_binds.data();
                            vkUpdateDescriptorSets(dev, 1, &u3_w, 0, nullptr);
                            rdna2_slot_has_custom_3d_[current_frame_][s] = true;
                            rdna2_used_slots_[current_frame_] = std::max(rdna2_used_slots_[current_frame_], s + 1u);
                        }
                        bool any_custom_t3 = false;
                        std::array<VkDescriptorImageInfo, kMaxSampledTex3DSlots> t3_binds{};
                        for (std::uint32_t t = 0; t < kMaxSampledTex3DSlots; ++t) {
                            Cb0Surface* s3 = nullptr;
                            if (t < t3_count && d.tex3d_addrs[t] >= 0x10000ULL) {
                                bool self_rw = false;
                                for (std::uint32_t u = 0; u < kMaxUav3DImageSlots; ++u) {
                                    if (disp_uav3d_vas[i][u] == d.tex3d_addrs[t]) {
                                        self_rw = true;
                                        break;
                                    }
                                }
                                if (!self_rw) {
                                    auto it3 = cb0_surface_cache_.find(d.tex3d_addrs[t]);
                                    if (it3 != cb0_surface_cache_.end() && it3->second.is_3d) {
                                        it3->second.last_used_frame = frame_counter_;
                                        s3 = &it3->second;
                                        any_custom_t3 = true;
                                    }
                                }
                            }
                            t3_binds[t].sampler = rdna2_sampler_;
                            t3_binds[t].imageView = (s3 != nullptr && s3->view != VK_NULL_HANDLE) ? s3->view : rdna2_tex3d_views_[t];
                            t3_binds[t].imageLayout = (s3 != nullptr)
                                ? VK_IMAGE_LAYOUT_GENERAL
                                : VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                        }
                        if (any_custom_t3) {
                            VkWriteDescriptorSet t3_w{};
                            t3_w.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                            t3_w.dstSet = rdna2_desc_sets_[current_frame_][s];
                            t3_w.dstBinding = 5;
                            t3_w.descriptorCount = kMaxSampledTex3DSlots;
                            t3_w.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
                            t3_w.pImageInfo = t3_binds.data();
                            vkUpdateDescriptorSets(dev, 1, &t3_w, 0, nullptr);
                            rdna2_slot_has_custom_3d_[current_frame_][s] = true;
                            rdna2_used_slots_[current_frame_] = std::max(rdna2_used_slots_[current_frame_], s + 1u);
                        }
                    }
                    if (d.ssbo_slot_count > 0) {
                        bind_ssbo_slots_for_slot(s, d.ssbo_slots, d.ssbo_slot_count, &disp_ssbo_vas[i], false);
                    }
                }
                wrote_any_slot = true;
            }
            for (std::size_t i = 0; i < n_draw; ++i) {
                const std::uint32_t s = next_slot++;
                draw_slots[i] = s;
                write_slot_buffers(
                    s,
                    frame.pm4_draws[i].vsharp_bytes,
                    frame.pm4_draws[i].vsharp_bytes_len,
                    frame.pm4_draws[i].smem_bytes,
                    frame.pm4_draws[i].smem_bytes_len,
                    frame.pm4_draws[i].vs_smem_bytes,
                    frame.pm4_draws[i].vs_smem_bytes_len);
                if (frame.pm4_draws[i].is_indexed) {
                    const auto& dc_idx = frame.pm4_draws[i];
                    const std::size_t elem_sz = (dc_idx.index_type == 1u) ? 4u : 2u;
                    const std::size_t want_bytes_from_state =
                        static_cast<std::size_t>(dc_idx.index_buffer_size > 0u ? dc_idx.index_buffer_size : dc_idx.vertex_count) *
                        elem_sz;
                    const bool use_ssbo_index = (dc_idx.index_base >= 0x10000ULL) &&
                        (dc_idx.is_indirect || dc_idx.index_bytes == nullptr || dc_idx.index_bytes_len == 0u ||
                         want_bytes_from_state > dc_idx.index_bytes_len);
                    if (use_ssbo_index) {
                        const std::uint64_t max_elems = static_cast<std::uint64_t>(kMaxSsboSingleBytes) / elem_sz;
                        const std::uint64_t req_elems = std::clamp<std::uint64_t>(
                            (dc_idx.index_buffer_size > 0u)
                                ? static_cast<std::uint64_t>(dc_idx.index_buffer_size)
                                : std::max<std::uint64_t>(dc_idx.vertex_count, 65536ULL),
                            1ULL,
                            max_elems);
                        const std::uint64_t req_idx_bytes = req_elems * elem_sz;
                        std::uint64_t idx_raw_off = 0;
                        GpuSsboBuffer* ibuf = ensure_ssbo_buffer(
                            cmd,
                            dc_idx.index_base,
                            req_idx_bytes,
                            false,
                            ssbo_staging_cursor,
                            ssbo_uploaded_any,
                            ssbo_checked_this_frame,
                            &idx_raw_off);
                        if (ibuf != nullptr && ibuf->buffer != VK_NULL_HANDLE &&
                            idx_raw_off < static_cast<std::uint64_t>(ibuf->size_bytes) &&
                            (idx_raw_off % elem_sz) == 0u) {
                            const VkDeviceSize avail_b = ibuf->size_bytes - static_cast<VkDeviceSize>(idx_raw_off);
                            const VkDeviceSize eff_b = std::min<VkDeviceSize>(avail_b, static_cast<VkDeviceSize>(req_idx_bytes));
                            const std::uint32_t eff_cnt = static_cast<std::uint32_t>(eff_b / elem_sz);
                            if (eff_cnt > 0u) {
                                draw_index_vk_bufs[i] = ibuf->buffer;
                                draw_index_offsets[i] = static_cast<VkDeviceSize>(idx_raw_off);
                                draw_index_counts[i] = eff_cnt;
                            }
                        }
                    }
                    if (draw_index_vk_bufs[i] == VK_NULL_HANDLE && dc_idx.index_bytes != nullptr &&
                        dc_idx.index_bytes_len > 0 && rdna2_index_mapped_[current_frame_] != nullptr) {
                        const std::size_t aligned_off = (index_write_cursor + 3u) & ~static_cast<std::size_t>(3u);
                        const std::size_t avail = (aligned_off < static_cast<std::size_t>(kRdna2IndexBufferBytes))
                            ? (static_cast<std::size_t>(kRdna2IndexBufferBytes) - aligned_off)
                            : 0u;
                        const std::size_t copy_bytes =
                            std::min(dc_idx.index_bytes_len, avail) & ~(elem_sz - 1u);
                        if (copy_bytes >= elem_sz) {
                            std::memcpy(
                                static_cast<std::uint8_t*>(rdna2_index_mapped_[current_frame_]) + aligned_off,
                                dc_idx.index_bytes,
                                copy_bytes);
                            draw_index_vk_bufs[i] = rdna2_index_buffers_[current_frame_];
                            draw_index_offsets[i] = static_cast<VkDeviceSize>(aligned_off);
                            draw_index_counts[i] = static_cast<std::uint32_t>(copy_bytes / elem_sz);
                            index_write_cursor = aligned_off + copy_bytes;
                        }
                    }
                }
                // Fase 19 (ABI v18): enlazar `binding 5` (`sampler3D[4]`) para Fragment Shaders con LUTs 3D.
                if (have_rdna2_set && rdna2_3d_format_ok_ && frame.pm4_draws[i].tex3d_slot_count > 0) {
                    const auto& dc = frame.pm4_draws[i];
                    const std::uint32_t t3_count = std::min(dc.tex3d_slot_count, kMaxSampledTex3DSlots);
                    bool any_custom_t3 = false;
                    std::array<VkDescriptorImageInfo, kMaxSampledTex3DSlots> t3_binds{};
                    for (std::uint32_t t = 0; t < kMaxSampledTex3DSlots; ++t) {
                        Cb0Surface* s3 = nullptr;
                        if (t < t3_count && dc.tex3d_addrs[t] >= 0x10000ULL) {
                            auto it3 = cb0_surface_cache_.find(dc.tex3d_addrs[t]);
                            if (it3 != cb0_surface_cache_.end() && it3->second.is_3d) {
                                it3->second.last_used_frame = frame_counter_;
                                s3 = &it3->second;
                                any_custom_t3 = true;
                            }
                        }
                        t3_binds[t].sampler = rdna2_sampler_;
                        t3_binds[t].imageView = (s3 != nullptr && s3->view != VK_NULL_HANDLE) ? s3->view : rdna2_tex3d_views_[t];
                        t3_binds[t].imageLayout = (s3 != nullptr)
                            ? VK_IMAGE_LAYOUT_GENERAL
                            : VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                    }
                    if (any_custom_t3) {
                        VkWriteDescriptorSet t3_w{};
                        t3_w.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                        t3_w.dstSet = rdna2_desc_sets_[current_frame_][s];
                        t3_w.dstBinding = 5;
                        t3_w.descriptorCount = kMaxSampledTex3DSlots;
                        t3_w.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
                        t3_w.pImageInfo = t3_binds.data();
                        vkUpdateDescriptorSets(dev, 1, &t3_w, 0, nullptr);
                        rdna2_slot_has_custom_3d_[current_frame_][s] = true;
                        rdna2_used_slots_[current_frame_] = std::max(rdna2_used_slots_[current_frame_], s + 1u);
                    }
                }
                if (have_rdna2_set && frame.pm4_draws[i].ssbo_slot_count > 0) {
                    bind_ssbo_slots_for_slot(
                        s, frame.pm4_draws[i].ssbo_slots, frame.pm4_draws[i].ssbo_slot_count, &draw_ssbo_vas[i], true);
                }
                wrote_any_slot = true;
            }
        } else if (frame.has_rdna2_descriptors) {
            write_slot_buffers(
                0u,
                frame.pm4_vsharp_bytes,
                frame.pm4_vsharp_bytes_len,
                frame.pm4_smem_bytes,
                frame.pm4_smem_bytes_len);
            wrote_any_slot = true;
        }
        const VkDeviceSize atom = std::max<VkDeviceSize>(ctx_->non_coherent_atom_size(), 1u);
        auto aligned_flush_size = [atom](VkDeviceSize used, VkDeviceSize cap) -> VkDeviceSize {
            if (used >= cap) {
                return VK_WHOLE_SIZE;
            }
            const VkDeviceSize rem = used % atom;
            const VkDeviceSize rounded = (rem == 0) ? used : (used + (atom - rem));
            return (rounded >= cap) ? VK_WHOLE_SIZE : rounded;
        };
        if (wrote_any_slot) {
            const VkDeviceSize slots_used = static_cast<VkDeviceSize>(std::max<std::uint32_t>(next_slot, 1u));
            const VkDeviceSize ssbo_cap = kRdna2SsboBytes * kMaxRdna2SlotsPerFrame;
            const VkDeviceSize smem_cap = kRdna2SmemBytes * kMaxRdna2SlotsPerFrame;
            vmaFlushAllocation(
                ctx_->allocator_handle(),
                rdna2_ssbo_allocs_[current_frame_],
                0,
                aligned_flush_size(slots_used * kRdna2SsboBytes, ssbo_cap));
            vmaFlushAllocation(
                ctx_->allocator_handle(),
                rdna2_smem_allocs_[current_frame_],
                0,
                aligned_flush_size(slots_used * kRdna2SmemBytes, smem_cap));
        }
        if (index_write_cursor > 0 && rdna2_index_allocs_[current_frame_] != nullptr) {
            vmaFlushAllocation(
                ctx_->allocator_handle(),
                rdna2_index_allocs_[current_frame_],
                0,
                aligned_flush_size(static_cast<VkDeviceSize>(index_write_cursor), kRdna2IndexBufferBytes));
        }
        VkDeviceSize flushed_ssbo_staging_cursor = 0;
        if (ssbo_staging_cursor > 0 && rdna2_ssbo_staging_allocs_[current_frame_] != nullptr) {
            vmaFlushAllocation(
                ctx_->allocator_handle(),
                rdna2_ssbo_staging_allocs_[current_frame_],
                0,
                aligned_flush_size(ssbo_staging_cursor, kRdna2SsboStagingBytes));
            flushed_ssbo_staging_cursor = ssbo_staging_cursor;
        }
        if (ssbo_uploaded_any) {
            VkMemoryBarrier2 ssbo_init_b{};
            ssbo_init_b.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
            ssbo_init_b.srcStageMask = VK_PIPELINE_STAGE_2_TRANSFER_BIT;
            ssbo_init_b.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
            ssbo_init_b.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                       VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                       VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT |
                                       VK_PIPELINE_STAGE_2_INDEX_INPUT_BIT |
                                       VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT;
            ssbo_init_b.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                                        VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                                        VK_ACCESS_2_INDEX_READ_BIT |
                                        VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT;
            VkDependencyInfo ssbo_init_dep{};
            ssbo_init_dep.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            ssbo_init_dep.memoryBarrierCount = 1;
            ssbo_init_dep.pMemoryBarriers = &ssbo_init_b;
            vkCmdPipelineBarrier2(cmd, &ssbo_init_dep);
        }
        // Fase 19: helper GPU para operaciones GDS (`DMA_DATA` fill/copy) y argumentos indirectos
        // sin pisar `rdna2_gds_buffer_` desde CPU ni sostener locks.
        auto resolve_indirect_slot = [&](std::uint64_t va, bool create, bool full_overwrite = false,
                                         bool* out_did_init = nullptr) -> std::uint32_t {
            if (va < 0x10000ULL || rdna2_indirect_buffer_ == VK_NULL_HANDLE) {
                return UINT32_MAX;
            }
            const std::uint64_t aligned_va = va & ~0xFULL;
            const std::uint32_t delta = static_cast<std::uint32_t>(va - aligned_va);
            auto it = rdna2_indirect_va_to_off_.find(aligned_va);
            if (it != rdna2_indirect_va_to_off_.end()) {
                return it->second + delta;
            }
            if (!create) {
                return UINT32_MAX;
            }
            const std::uint32_t slot = rdna2_indirect_next_slot_;
            rdna2_indirect_next_slot_ = (rdna2_indirect_next_slot_ + 1u) % kRdna2IndirectSlots;
            const std::uint64_t old_va = rdna2_indirect_slot_va_[slot];
            if (old_va != 0) {
                rdna2_indirect_va_to_off_.erase(old_va);
                rdna2_indirect_va_write_gen_.erase(old_va);
            }
            const std::uint32_t slot_off = slot * static_cast<std::uint32_t>(kRdna2IndirectStride);
            rdna2_indirect_slot_va_[slot] = aligned_va;
            rdna2_indirect_va_to_off_[aligned_va] = slot_off;
            // Inicializar (groups_x=0, groups_y=1, groups_z=1) solo si el copy no sobreescribe los 16 B.
            if (!full_overwrite) {
                const std::uint32_t init_xyz[4] = {0u, 1u, 1u, 0u};
                vkCmdUpdateBuffer(cmd, rdna2_indirect_buffer_, slot_off, sizeof(init_xyz), init_xyz);
                if (out_did_init != nullptr) {
                    *out_did_init = true;
                }
            }
            return slot_off + delta;
        };

        auto barrier_2 = [&](VkPipelineStageFlags2 src_s, VkAccessFlags2 src_a,
                             VkPipelineStageFlags2 dst_s, VkAccessFlags2 dst_a) {
            VkMemoryBarrier2 b{};
            b.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
            b.srcStageMask = src_s;
            b.srcAccessMask = src_a;
            b.dstStageMask = dst_s;
            b.dstAccessMask = dst_a;
            VkDependencyInfo d{};
            d.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            d.memoryBarrierCount = 1;
            d.pMemoryBarriers = &b;
            vkCmdPipelineBarrier2(cmd, &d);
        };

        bool gds_mem_pre_barrier_done = false;
        bool gds_mem_writes_pending = false;
        struct GdsMemWriteRange {
            VkBuffer buf = VK_NULL_HANDLE;
            VkDeviceSize off = 0;
            VkDeviceSize size = 0;
        };
        std::array<GdsMemWriteRange, 64> gds_mem_written_ranges{};
        std::uint32_t gds_mem_written_cnt = 0;
        auto gds_mem_range_overlaps = [&](VkBuffer b, VkDeviceSize off, VkDeviceSize sz) noexcept -> bool {
            if (b == VK_NULL_HANDLE || sz == 0) {
                return false;
            }
            const VkDeviceSize end = off + sz;
            for (std::uint32_t k = 0; k < gds_mem_written_cnt; ++k) {
                const auto& r = gds_mem_written_ranges[k];
                if (r.buf == b && off < r.off + r.size && r.off < end) {
                    return true;
                }
            }
            return false;
        };
        auto gds_mem_prepare_transfer = [&](VkBuffer src_b,
                                            VkDeviceSize src_off,
                                            VkDeviceSize src_sz,
                                            VkBuffer dst_b,
                                            VkDeviceSize dst_off,
                                            VkDeviceSize dst_sz) {
            const bool need_intra_barrier =
                (src_b != VK_NULL_HANDLE && gds_mem_range_overlaps(src_b, src_off, src_sz)) ||
                (dst_b != VK_NULL_HANDLE && gds_mem_range_overlaps(dst_b, dst_off, dst_sz)) ||
                (gds_mem_written_cnt >= gds_mem_written_ranges.size());
            if (!gds_mem_pre_barrier_done) {
                barrier_2(
                    VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                        VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_2_INDEX_INPUT_BIT |
                        VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                        VK_ACCESS_2_INDEX_READ_BIT | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT |
                        VK_ACCESS_2_TRANSFER_WRITE_BIT | VK_ACCESS_2_TRANSFER_READ_BIT,
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT);
                gds_mem_pre_barrier_done = true;
                gds_mem_written_cnt = 0;
            } else if (need_intra_barrier) {
                barrier_2(
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT);
                gds_mem_written_cnt = 0;
            }
        };
        auto gds_mem_record_write = [&](VkBuffer dst_b, VkDeviceSize dst_off, VkDeviceSize dst_sz) {
            if (dst_b != VK_NULL_HANDLE && dst_sz > 0 && gds_mem_written_cnt < gds_mem_written_ranges.size()) {
                gds_mem_written_ranges[gds_mem_written_cnt++] = GdsMemWriteRange{dst_b, dst_off, dst_sz};
            }
            gds_mem_writes_pending = true;
        };
        auto gds_mem_flush_post_barrier = [&]() {
            if (gds_mem_writes_pending) {
                barrier_2(
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                        VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_2_INDEX_INPUT_BIT |
                        VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_SHADER_STORAGE_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                        VK_ACCESS_2_INDEX_READ_BIT | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT |
                        VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT);
            }
            gds_mem_pre_barrier_done = false;
            gds_mem_writes_pending = false;
            gds_mem_written_cnt = 0;
        };

        auto emit_gds_op = [&](const GuestFramePresentData::GuestGdsOpCmd& op) {
            if (rdna2_gds_buffer_ == VK_NULL_HANDLE || op.size_bytes == 0) {
                return;
            }
            if (op.kind == 1u) {
                // Fill GDS en GPU (alineado a 4 B, acotado a 64 KiB).
                if ((op.dst_gds_off & 3u) != 0 || op.dst_gds_off >= kRdna2GdsBytes) {
                    return;
                }
                const std::uint32_t max_sz = static_cast<std::uint32_t>(kRdna2GdsBytes) - op.dst_gds_off;
                const std::uint32_t sz = std::min(op.size_bytes, max_sz) & ~3u;
                if (sz == 0) {
                    return;
                }
                barrier_2(
                    VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT);
                vkCmdFillBuffer(cmd, rdna2_gds_buffer_, op.dst_gds_off, sz, op.fill_value);
                barrier_2(
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_SHADER_STORAGE_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                        VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT);
                ++pm4_gds_fill_counter_;
            } else if (op.kind == 2u) {
                // Fase 26: Copy GDS -> indirect_args_buf en GPU soportando rangos multi-slot (<= 1024 B).
                if (op.src_gds_off >= kRdna2GdsBytes || op.size_bytes == 0 || op.size_bytes > 1024u) {
                    return;
                }
                const std::uint32_t gds_rem = static_cast<std::uint32_t>(kRdna2GdsBytes) - op.src_gds_off;
                const std::uint32_t total_sz = std::min(op.size_bytes, gds_rem);
                if (total_sz == 0) {
                    return;
                }
                std::array<VkBufferCopy, 65> regions{};
                std::uint32_t region_count = 0;
                std::uint32_t copied = 0;
                bool any_slot_init = false;
                while (copied < total_sz && region_count < regions.size()) {
                    const std::uint64_t cur_va = op.mem_va + copied;
                    const std::uint32_t cur_delta = static_cast<std::uint32_t>(cur_va & 15ULL);
                    const std::uint32_t slot_rem = static_cast<std::uint32_t>(kRdna2IndirectStride) - cur_delta;
                    const std::uint32_t chunk = std::min(total_sz - copied, slot_rem);
                    if (chunk == 0) {
                        break;
                    }
                    const bool full_slot = (cur_delta == 0u && chunk == static_cast<std::uint32_t>(kRdna2IndirectStride));
                    const std::uint32_t dst_off = resolve_indirect_slot(cur_va, true, full_slot, &any_slot_init);
                    if (dst_off == UINT32_MAX || dst_off >= kRdna2IndirectBytes) {
                        break;
                    }
                    rdna2_indirect_va_write_gen_[cur_va & ~0xFULL] = ++global_gpu_write_gen_;
                    regions[region_count].srcOffset = static_cast<VkDeviceSize>(op.src_gds_off) + copied;
                    regions[region_count].dstOffset = dst_off;
                    regions[region_count].size = chunk;
                    ++region_count;
                    copied += chunk;
                }
                if (region_count == 0) {
                    return;
                }
                // Una sola barrera consolidada cubre escrituras CS/GDS, copias previas y cualquier vkCmdUpdateBuffer de init.
                (void)any_slot_init;
                barrier_2(
                    VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT |
                        VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
                    VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT);
                vkCmdCopyBuffer(cmd, rdna2_gds_buffer_, rdna2_indirect_buffer_, region_count, regions.data());
                // Fase 26: reflejar tambien `COPY_GDS_TO_MEM` en `ssbo_buffer_cache_` si el destino esta cacheado.
                if (GpuSsboBuffer* dst_ssbo = find_ssbo_containing(op.mem_va); dst_ssbo != nullptr && dst_ssbo->buffer != VK_NULL_HANDLE) {
                    const VkDeviceSize s_rel = static_cast<VkDeviceSize>(op.mem_va - dst_ssbo->base_va);
                    if (s_rel + total_sz <= dst_ssbo->size_bytes) {
                        VkBufferCopy scopy{};
                        scopy.srcOffset = op.src_gds_off;
                        scopy.dstOffset = s_rel;
                        scopy.size = total_sz;
                        vkCmdCopyBuffer(cmd, rdna2_gds_buffer_, dst_ssbo->buffer, 1, &scopy);
                        dst_ssbo->gpu_written = true;
                        dst_ssbo->indirect_eligible = true;
                        dst_ssbo->write_gen = ++global_gpu_write_gen_;
                        dst_ssbo->last_used_frame = frame_counter_;
                    }
                }
                barrier_2(
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT | VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                        VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
                    VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                        VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT);
                ++pm4_gds_copy_counter_;
            } else if (op.kind == 3u) {
                // Copy Mem -> GDS (inline <= 64 B) en GPU via vkCmdUpdateBuffer.
                if (op.inline_len == 0 || op.inline_len > 64u || (op.inline_len & 3u) != 0 ||
                    (op.dst_gds_off & 3u) != 0 || op.dst_gds_off + op.inline_len > kRdna2GdsBytes) {
                    return;
                }
                barrier_2(
                    VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT);
                vkCmdUpdateBuffer(cmd, rdna2_gds_buffer_, op.dst_gds_off, op.inline_len, op.inline_data.data());
                barrier_2(
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_SHADER_STORAGE_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                        VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT);
                ++pm4_gds_copy_counter_;
            } else if (op.kind == 4u) {
                // Copy GDS -> GDS no solapado en GPU.
                if (op.src_gds_off >= kRdna2GdsBytes || op.dst_gds_off >= kRdna2GdsBytes) {
                    return;
                }
                const std::uint32_t max_s = static_cast<std::uint32_t>(kRdna2GdsBytes) - op.src_gds_off;
                const std::uint32_t max_d = static_cast<std::uint32_t>(kRdna2GdsBytes) - op.dst_gds_off;
                const std::uint32_t sz = std::min({op.size_bytes, max_s, max_d});
                if (sz == 0) {
                    return;
                }
                const bool overlap = (op.src_gds_off < op.dst_gds_off + sz) && (op.dst_gds_off < op.src_gds_off + sz);
                if (overlap) {
                    return;
                }
                barrier_2(
                    VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT);
                VkBufferCopy region{};
                region.srcOffset = op.src_gds_off;
                region.dstOffset = op.dst_gds_off;
                region.size = sz;
                vkCmdCopyBuffer(cmd, rdna2_gds_buffer_, rdna2_gds_buffer_, 1, &region);
                barrier_2(
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_SHADER_STORAGE_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                        VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT);
                ++pm4_gds_copy_counter_;
            } else if (op.kind == 5u) {
                // Fase 26/30: `PM4_GDS_OP_MEM_FILL` (`DMA_DATA` mem fill) sobre buffers Compute / `gpu_written`
                // residentes o paginas de comandos indirectos conocidas (evita saturar `ssbo_buffer_cache_`).
                const bool is_ind_page = known_indirect_pages_.count(op.mem_va >> 12u) > 0u;
                GpuSsboBuffer* buf = find_ssbo_containing(op.mem_va);
                bool fresh_created = false;
                if (buf == nullptr && is_ind_page && op.mem_va >= 0x10000ULL && op.size_bytes > 0u) {
                    const std::uint64_t page_base = op.mem_va & ~4095ULL;
                    const std::uint64_t need_bytes = std::min<std::uint64_t>(
                        static_cast<std::uint64_t>(kMaxSsboSingleBytes),
                        std::max<std::uint64_t>(4096ULL, (op.mem_va - page_base) + static_cast<std::uint64_t>(op.size_bytes)));
                    buf = ensure_ssbo_buffer(
                        cmd,
                        page_base,
                        need_bytes,
                        true,
                        ssbo_staging_cursor,
                        ssbo_uploaded_any,
                        ssbo_checked_this_frame,
                        nullptr);
                    fresh_created = (buf != nullptr);
                }
                if (buf == nullptr || buf->buffer == VK_NULL_HANDLE ||
                    (!buf->from_compute && !buf->gpu_written && !is_ind_page)) {
                    return;
                }
                const VkDeviceSize rel = static_cast<VkDeviceSize>(op.mem_va - buf->base_va);
                if ((rel & 3u) != 0 || rel >= buf->size_bytes) {
                    return;
                }
                const VkDeviceSize sz =
                    std::min<VkDeviceSize>(op.size_bytes, buf->size_bytes - rel) & ~static_cast<VkDeviceSize>(3u);
                if (sz == 0) {
                    return;
                }
                if (fresh_created) {
                    gds_mem_pre_barrier_done = false;
                }
                gds_mem_prepare_transfer(VK_NULL_HANDLE, 0, 0, buf->buffer, rel, sz);
                vkCmdFillBuffer(cmd, buf->buffer, rel, sz, op.fill_value);
                gds_mem_record_write(buf->buffer, rel, sz);
                buf->gpu_written = true;
                if (is_ind_page) {
                    buf->from_compute = true;
                }
                if (op.fill_value == 0u || is_ind_page) {
                    buf->indirect_eligible = true;
                }
                buf->write_gen = ++global_gpu_write_gen_;
                buf->last_used_frame = frame_counter_;
                ++pm4_ssbo_mem_ops_counter_;
            } else if (op.kind == 6u) {
                // Fase 26/30/32: `PM4_GDS_OP_MEM_WRITE` (`WRITE_DATA` <= 256 B) sobre buffers Compute / `gpu_written`
                // residentes o paginas de comandos indirectos reales (evita congelar paginas CPU de 4 KiB con `gpu_written=true`).
                const bool is_ind_page = (known_indirect_pages_.count(op.mem_va >> 12u) > 0u);
                GpuSsboBuffer* buf = find_ssbo_containing(op.mem_va);
                bool fresh_created = false;
                const std::uint32_t sz = std::min<std::uint32_t>(op.inline_len, 256u);
                if (buf == nullptr && is_ind_page && op.mem_va >= 0x10000ULL && sz > 0u) {
                    const std::uint64_t page_base = op.mem_va & ~4095ULL;
                    const std::uint64_t need_bytes = std::max<std::uint64_t>(4096ULL, (op.mem_va - page_base) + sz);
                    buf = ensure_ssbo_buffer(
                        cmd,
                        page_base,
                        need_bytes,
                        true,
                        ssbo_staging_cursor,
                        ssbo_uploaded_any,
                        ssbo_checked_this_frame,
                        nullptr);
                    fresh_created = (buf != nullptr);
                }
                if (buf == nullptr || buf->buffer == VK_NULL_HANDLE ||
                    (!buf->from_compute && !buf->gpu_written && !is_ind_page)) {
                    return;
                }
                const VkDeviceSize rel = static_cast<VkDeviceSize>(op.mem_va - buf->base_va);
                if ((rel & 3u) != 0 || (sz & 3u) != 0 || sz == 0 || rel + sz > buf->size_bytes) {
                    return;
                }
                if (fresh_created) {
                    gds_mem_pre_barrier_done = false;
                }
                gds_mem_prepare_transfer(VK_NULL_HANDLE, 0, 0, buf->buffer, rel, sz);
                vkCmdUpdateBuffer(cmd, buf->buffer, rel, sz, op.inline_data.data());
                gds_mem_record_write(buf->buffer, rel, sz);
                buf->gpu_written = true;
                if (is_ind_page) {
                    buf->from_compute = true;
                }
                buf->indirect_eligible = true;
                buf->write_gen = ++global_gpu_write_gen_;
                buf->last_used_frame = frame_counter_;
                ++pm4_ssbo_mem_ops_counter_;
            } else if (op.kind == 7u) {
                // Fase 28/30: `PM4_GDS_OP_MEM_COPY` (`DMA_DATA` MEM->MEM) entre buffers SSBO GPU-written
                // o hacia/desde paginas indirectas conocidas.
                if (op.src_mem_va < 0x10000ULL || op.mem_va < 0x10000ULL || op.size_bytes == 0u) {
                    return;
                }
                const bool is_src_ind_page = known_indirect_pages_.count(op.src_mem_va >> 12u) > 0u;
                const bool is_dst_ind_page = known_indirect_pages_.count(op.mem_va >> 12u) > 0u;
                GpuSsboBuffer* src_buf = find_ssbo_containing(op.src_mem_va);
                bool fresh_created = false;
                if (src_buf == nullptr && (is_src_ind_page || is_dst_ind_page) && op.size_bytes <= 65536u) {
                    src_buf = ensure_ssbo_buffer(
                        cmd,
                        op.src_mem_va,
                        static_cast<std::uint64_t>(op.size_bytes),
                        false,
                        ssbo_staging_cursor,
                        ssbo_uploaded_any,
                        ssbo_checked_this_frame,
                        nullptr);
                    fresh_created = (src_buf != nullptr);
                }
                if (src_buf == nullptr || src_buf->buffer == VK_NULL_HANDLE ||
                    (!src_buf->from_compute && !src_buf->gpu_written && !is_src_ind_page && !is_dst_ind_page)) {
                    return;
                }
                const VkDeviceSize src_rel = static_cast<VkDeviceSize>(op.src_mem_va - src_buf->base_va);
                if (src_rel >= src_buf->size_bytes) {
                    return;
                }
                const VkDeviceSize max_src = src_buf->size_bytes - src_rel;
                const VkDeviceSize copy_sz = std::min<VkDeviceSize>(op.size_bytes, max_src);
                if (copy_sz == 0u) {
                    return;
                }
                GpuSsboBuffer* dst_buf = find_ssbo_containing(op.mem_va);
                if (dst_buf == nullptr && copy_sz <= 65536u) {
                    const std::uint64_t dst_create_va = is_dst_ind_page ? (op.mem_va & ~4095ULL) : op.mem_va;
                    const std::uint64_t dst_create_sz = is_dst_ind_page
                        ? std::max<std::uint64_t>(4096ULL, (op.mem_va - dst_create_va) + static_cast<std::uint64_t>(copy_sz))
                        : static_cast<std::uint64_t>(copy_sz);
                    dst_buf = ensure_ssbo_buffer(
                        cmd,
                        dst_create_va,
                        dst_create_sz,
                        true,
                        ssbo_staging_cursor,
                        ssbo_uploaded_any,
                        ssbo_checked_this_frame,
                        nullptr);
                    fresh_created = fresh_created || (dst_buf != nullptr);
                    // Re-resolver `src_buf` por si `ensure_ssbo_buffer` evicto/rehasho el mapa.
                    src_buf = find_ssbo_containing(op.src_mem_va);
                    if (src_buf == nullptr || src_buf->buffer == VK_NULL_HANDLE) {
                        return;
                    }
                }
                if (dst_buf == nullptr || dst_buf->buffer == VK_NULL_HANDLE) {
                    return;
                }
                const VkDeviceSize dst_rel = static_cast<VkDeviceSize>(op.mem_va - dst_buf->base_va);
                if (dst_rel >= dst_buf->size_bytes) {
                    return;
                }
                const VkDeviceSize eff_sz = std::min<VkDeviceSize>(copy_sz, dst_buf->size_bytes - dst_rel);
                if (eff_sz == 0u) {
                    return;
                }
                if (src_buf->buffer == dst_buf->buffer) {
                    const bool overlap = (src_rel < dst_rel + eff_sz) && (dst_rel < src_rel + eff_sz);
                    if (overlap) {
                        return;
                    }
                }
                if (fresh_created) {
                    gds_mem_pre_barrier_done = false;
                }
                gds_mem_prepare_transfer(src_buf->buffer, src_rel, eff_sz, dst_buf->buffer, dst_rel, eff_sz);
                VkBufferCopy region{};
                region.srcOffset = src_rel;
                region.dstOffset = dst_rel;
                region.size = eff_sz;
                vkCmdCopyBuffer(cmd, src_buf->buffer, dst_buf->buffer, 1, &region);
                gds_mem_record_write(dst_buf->buffer, dst_rel, eff_sz);
                dst_buf->gpu_written = true;
                dst_buf->from_compute = true;
                dst_buf->indirect_eligible = dst_buf->indirect_eligible || src_buf->indirect_eligible || is_dst_ind_page;
                dst_buf->write_gen = ++global_gpu_write_gen_;
                dst_buf->last_used_frame = frame_counter_;
                src_buf->last_used_frame = frame_counter_;
                ++pm4_ssbo_mem_ops_counter_;
            }
        };

        const std::size_t n_gds_ops = (frame.pm4_gds_ops != nullptr) ? frame.pm4_gds_ops_count : 0u;
        std::size_t gds_cursor = 0u;
        auto flush_gds_until = [&](std::uint64_t limit_seq) {
            while (gds_cursor < n_gds_ops && frame.pm4_gds_ops[gds_cursor].op_seq < limit_seq) {
                emit_gds_op(frame.pm4_gds_ops[gds_cursor]);
                ++gds_cursor;
            }
            gds_mem_flush_post_barrier();
        };

        // Fase 11/12/14/15/16/19/23: lambda de ejecucion de un dispatch PM4 individual; retorna true
        // si el dispatch emitio trabajo susceptible de escribir UAVs 2D/3D o atomicos GDS.
        auto exec_disp = [&](std::size_t i) -> bool {
            const auto& d = frame.pm4_dispatches[i];
                // Fase 17/19: enlazar las texturas `T#` de entrada ANTES de transicionar los UAVs
                // destino a GENERAL para que un self-read/ping-pong tome snapshot de la generacion
                // previa a `rdna2_tex_images_[t]` y luego el UAV vuelva limpiamente a GENERAL.
                if (d.tex_slot_count > 0) {
                    bind_sampled_tex_slots(disp_slots[i], d.tex_slots, d.tex_slot_count, d.uav_addrs.data(), d.uav_slot_count);
                }
                for (std::uint32_t u = 0; u < kMaxUavImageSlots; ++u) {
                    if (disp_uav_vas[i][u] == 0) {
                        continue;
                    }
                    auto uav_it = cb0_surface_cache_.find(disp_uav_vas[i][u]);
                    Cb0Surface* uav = (uav_it != cb0_surface_cache_.end() && uav_it->second.is_storage_uav) ? &uav_it->second : nullptr;
                    if (uav != nullptr) {
                        uav->last_used_frame = frame_counter_;
                    }
                    if (uav != nullptr && uav->image != VK_NULL_HANDLE && uav->current_layout != VK_IMAGE_LAYOUT_GENERAL) {
                        VkImageMemoryBarrier2 to_uav{};
                        to_uav.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                        if (uav->current_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                            to_uav.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                            to_uav.srcAccessMask = 0;
                        } else if (uav->current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
                            to_uav.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                            to_uav.srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
                        } else if (uav->current_layout == VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
                            to_uav.srcStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                                  VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                                  VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                            to_uav.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                        } else if (uav->current_layout == VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL) {
                            to_uav.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                            to_uav.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
                        } else {
                            to_uav.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                            to_uav.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
                        }
                        to_uav.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                        to_uav.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
                        to_uav.oldLayout = uav->current_layout;
                        to_uav.newLayout = VK_IMAGE_LAYOUT_GENERAL;
                        to_uav.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        to_uav.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        to_uav.image = uav->image;
                        to_uav.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
                        VkDependencyInfo dep_uav{};
                        dep_uav.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                        dep_uav.imageMemoryBarrierCount = 1;
                        dep_uav.pImageMemoryBarriers = &to_uav;
                        vkCmdPipelineBarrier2(cmd, &dep_uav);
                        uav->current_layout = VK_IMAGE_LAYOUT_GENERAL;
                    }
                }
                // Fase 19 (ABI v18): asegurar layout GENERAL en superficies 3D usadas en b5/b6.
                for (std::uint32_t u = 0; u < kMaxUav3DImageSlots; ++u) {
                    if (disp_uav3d_vas[i][u] == 0) {
                        continue;
                    }
                    auto it3 = cb0_surface_cache_.find(disp_uav3d_vas[i][u]);
                    if (it3 != cb0_surface_cache_.end() && it3->second.is_3d) {
                        it3->second.last_used_frame = frame_counter_;
                        ensure_img3d_general(&it3->second);
                    }
                }
                for (std::uint32_t t = 0; t < std::min(d.tex3d_slot_count, kMaxSampledTex3DSlots); ++t) {
                    if (d.tex3d_addrs[t] == 0) {
                        continue;
                    }
                    auto it3 = cb0_surface_cache_.find(d.tex3d_addrs[t]);
                    if (it3 != cb0_surface_cache_.end() && it3->second.is_3d) {
                        it3->second.last_used_frame = frame_counter_;
                        ensure_img3d_general(&it3->second);
                    }
                }
                // Fase 17/19: el Compute Shader compila con `OpExecutionMode LocalSize` real desde
                // `COMPUTE_NUM_THREAD_X/Y/Z`, por lo que `vkCmdDispatch` usa `groups_x/y/z` directos
                // respetando los limites reales de `maxComputeWorkGroupCount` (con techo anti-TDR).
                static std::uint32_t s_max_wg[3] = {0, 0, 0};
                if (s_max_wg[0] == 0 && ctx_ && ctx_->physical_device() != VK_NULL_HANDLE) {
                    VkPhysicalDeviceProperties pdp{};
                    vkGetPhysicalDeviceProperties(ctx_->physical_device(), &pdp);
                    s_max_wg[0] = std::min<std::uint32_t>(pdp.limits.maxComputeWorkGroupCount[0], 65535u);
                    s_max_wg[1] = std::min<std::uint32_t>(pdp.limits.maxComputeWorkGroupCount[1], 65535u);
                    s_max_wg[2] = std::min<std::uint32_t>(pdp.limits.maxComputeWorkGroupCount[2], 64u);
                }
                const std::uint32_t max_gx = s_max_wg[0] ? s_max_wg[0] : 65535u;
                const std::uint32_t max_gy = s_max_wg[1] ? s_max_wg[1] : 65535u;
                const std::uint32_t max_gz = s_max_wg[2] ? s_max_wg[2] : 64u;
                const std::uint32_t gx = (d.groups_x > 0) ? std::min(d.groups_x, max_gx) : 1u;
                const std::uint32_t gy = (d.groups_y > 0) ? std::min(d.groups_y, max_gy) : 1u;
                const std::uint32_t gz = (d.groups_z > 0) ? std::min(d.groups_z, max_gz) : 1u;
                bool dispatched_any = false;
                std::int64_t resolved_ind_off_log = -1;
                const char* ind_src_log = d.is_indirect ? "miss" : "direct";
                bool use_sanitized_indirect = false;
                bool indirect_from_ssbo = false;
                bool disp_ind_probe_zero = false;
                VkDeviceSize san_dst_byte_off = 0;
                if (d.is_indirect) {
                    const std::uint32_t ind_off = resolve_indirect_slot(d.indirect_addr, false);
                    const bool gds_valid =
                        (ind_off != UINT32_MAX && (ind_off & 3u) == 0 && ind_off + 12u <= kRdna2IndirectBytes);
                    std::uint64_t gds_gen = 0;
                    if (gds_valid) {
                        auto git = rdna2_indirect_va_write_gen_.find(d.indirect_addr & ~0xFULL);
                        if (git != rdna2_indirect_va_write_gen_.end()) {
                            gds_gen = git->second;
                        }
                    }
                    auto probe_ssbo_disp_ind = [&](GpuSsboBuffer*& out_buf, VkDeviceSize& out_off) -> bool {
                        out_buf = find_ssbo_containing(d.indirect_addr);
                        out_off = 0;
                        if (out_buf != nullptr && out_buf->buffer != VK_NULL_HANDLE && out_buf->initialized &&
                            ((out_buf->gpu_written && out_buf->indirect_eligible) ||
                             known_indirect_pages_.count(d.indirect_addr >> 12u) > 0u)) {
                            out_off = static_cast<VkDeviceSize>(d.indirect_addr - out_buf->base_va);
                            if ((out_off & 3u) == 0 && out_off + 12u <= out_buf->size_bytes) {
                                return true;
                            }
                        }
                        return false;
                    };
                    GpuSsboBuffer* ssbo_ind = nullptr;
                    VkDeviceSize ssbo_ind_off = 0;
                    bool ssbo_valid = probe_ssbo_disp_ind(ssbo_ind, ssbo_ind_off);
                    // Fase 32 (Bloque C): fallback CPU->SSBO para DispatchIndirect no residente
                    // con cotas estrictas de cordura y sin contaminar `known_indirect_pages_`.
                    if (!ssbo_valid && !gds_valid && d.indirect_addr >= 0x10000ULL && (d.indirect_addr & 3ULL) == 0ULL) {
                        std::uint32_t probe_ind[3]{};
                        std::size_t cp = 0;
                        if (yotei_runtime_copy_guest_buffer_bytes(
                                d.indirect_addr, 12ULL, reinterpret_cast<std::uint8_t*>(probe_ind), 12u, &cp) ==
                                YoteiStatus::Ok &&
                            cp >= 12u) {
                            const std::uint64_t prod =
                                static_cast<std::uint64_t>(probe_ind[0]) *
                                static_cast<std::uint64_t>(probe_ind[1]) *
                                static_cast<std::uint64_t>(probe_ind[2]);
                            if (probe_ind[0] > 0u && probe_ind[0] <= 65535u &&
                                probe_ind[1] > 0u && probe_ind[1] <= 65535u &&
                                probe_ind[2] > 0u && probe_ind[2] <= 64u &&
                                prod > 0ULL && prod <= 262144ULL) {
                                const std::uint64_t page_base = d.indirect_addr & ~4095ULL;
                                const std::uint64_t need_bytes = std::max<std::uint64_t>(
                                    4096ULL, (d.indirect_addr - page_base) + 12ULL);
                                GpuSsboBuffer* created = ensure_ssbo_buffer(
                                    cmd,
                                    page_base,
                                    need_bytes,
                                    false,
                                    ssbo_staging_cursor,
                                    ssbo_uploaded_any,
                                    ssbo_checked_this_frame,
                                    nullptr);
                                if (created != nullptr && created->buffer != VK_NULL_HANDLE && created->initialized) {
                                    const VkDeviceSize off = static_cast<VkDeviceSize>(d.indirect_addr - created->base_va);
                                    if ((off & 3u) == 0 && off + 12u <= created->size_bytes) {
                                        ssbo_ind = created;
                                        ssbo_ind_off = off;
                                        ssbo_valid = true;
                                    }
                                }
                            } else {
                                disp_ind_probe_zero = true;
                            }
                        }
                    }
                    VkBuffer src_ind_buf = VK_NULL_HANDLE;
                    VkDeviceSize src_ind_size = 0;
                    VkDeviceSize src_ind_off = 0;
                    if (ssbo_valid && (!gds_valid || ssbo_ind->write_gen >= gds_gen)) {
                        ssbo_ind->last_used_frame = frame_counter_;
                        src_ind_buf = ssbo_ind->buffer;
                        src_ind_size = ssbo_ind->size_bytes;
                        src_ind_off = ssbo_ind_off;
                        indirect_from_ssbo = true;
                        resolved_ind_off_log = static_cast<std::int64_t>(ssbo_ind_off);
                    } else if (gds_valid) {
                        src_ind_buf = rdna2_indirect_buffer_;
                        src_ind_size = kRdna2IndirectBytes;
                        src_ind_off = static_cast<VkDeviceSize>(ind_off);
                        resolved_ind_off_log = static_cast<std::int64_t>(ind_off);
                    }
                    if (src_ind_buf != VK_NULL_HANDLE && ind_san_next_slot_ < kMaxIndSanSetsPerFrame &&
                        ensure_indirect_sanitize_pipeline()) {
                        const std::uint32_t san_slot = ind_san_next_slot_++;
                        if (ind_san_next_slot_ > ind_san_used_count_[current_frame_]) {
                            ind_san_used_count_[current_frame_] = ind_san_next_slot_;
                        }
                        const VkDescriptorSet san_dset = ind_san_desc_sets_[current_frame_][san_slot];
                        auto& san_bound = ind_san_bound_state_[current_frame_][san_slot];
                        if (san_bound.src_buf != src_ind_buf || san_bound.src_range != src_ind_size ||
                            san_bound.dst_buf != ind_san_dst_buffer_) {
                            VkDescriptorBufferInfo san_src{};
                            san_src.buffer = src_ind_buf;
                            san_src.offset = 0;
                            san_src.range = src_ind_size;
                            VkDescriptorBufferInfo san_dst{};
                            san_dst.buffer = ind_san_dst_buffer_;
                            san_dst.offset = 0;
                            san_dst.range = static_cast<VkDeviceSize>(kMaxFramesInFlight) *
                                            static_cast<VkDeviceSize>(kMaxIndSanSetsPerFrame) * 16ULL;
                            VkWriteDescriptorSet san_w[2]{};
                            san_w[0].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                            san_w[0].dstSet = san_dset;
                            san_w[0].dstBinding = 0;
                            san_w[0].descriptorCount = 1;
                            san_w[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
                            san_w[0].pBufferInfo = &san_src;
                            san_w[1].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                            san_w[1].dstSet = san_dset;
                            san_w[1].dstBinding = 1;
                            san_w[1].descriptorCount = 1;
                            san_w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
                            san_w[1].pBufferInfo = &san_dst;
                            vkUpdateDescriptorSets(dev, 2, san_w, 0, nullptr);
                            san_bound = IndSanBoundState{src_ind_buf, src_ind_size, ind_san_dst_buffer_};
                        }
                        barrier_2(
                            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                            VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
                            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                            VK_ACCESS_2_SHADER_STORAGE_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT);
                        const std::uint32_t dst_dw =
                            (static_cast<std::uint32_t>(current_frame_) * kMaxIndSanSetsPerFrame + san_slot) * 4u;
                        const std::uint32_t san_pc[5] = {
                            static_cast<std::uint32_t>(src_ind_off / 4ULL),
                            dst_dw,
                            max_gx,
                            max_gy,
                            max_gz,
                        };
                        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ind_san_pipe_);
                        vkCmdBindDescriptorSets(
                            cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ind_san_layout_, 0, 1, &san_dset, 0, nullptr);
                        vkCmdPushConstants(
                            cmd, ind_san_layout_, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(san_pc), san_pc);
                        vkCmdDispatch(cmd, 1u, 1u, 1u);
                        barrier_2(
                            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                            VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
                            VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
                            VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT);
                        san_dst_byte_off = static_cast<VkDeviceSize>(dst_dw) * 4ULL;
                        use_sanitized_indirect = true;
                    }
                }
                const bool using_guest_cs = (d.pipeline != VK_NULL_HANDLE);
                VkPipeline active_cs = using_guest_cs ? d.pipeline : overlay_pipeline->compute_handle();
                vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, active_cs);
                const VkDescriptorSet dset = rdna2_desc_sets_[current_frame_][disp_slots[i]];
                if (dset != VK_NULL_HANDLE) {
                    vkCmdBindDescriptorSets(
                        cmd, VK_PIPELINE_BIND_POINT_COMPUTE, overlay_pipeline->compute_layout(), 0, 1, &dset, 0, nullptr);
                    ++pm4_descriptor_bind_counter_;
                }
                LiftedPushConstants cs_pc{1.0f, static_cast<float>(gx), static_cast<float>(gy), static_cast<float>(gz)};
                if (using_guest_cs) {
                    std::memcpy(&cs_pc, d.user_data_head.data(), sizeof(cs_pc));
                }
                vkCmdPushConstants(
                    cmd, overlay_pipeline->compute_layout(), VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(cs_pc), &cs_pc);
                if (d.is_indirect) {
                    if (use_sanitized_indirect) {
                        vkCmdDispatchIndirect(cmd, ind_san_dst_buffer_, san_dst_byte_off);
                        ++pm4_dispatch_indirect_vk_counter_;
                        if (indirect_from_ssbo) {
                            ++pm4_dispatch_indirect_ssbo_counter_;
                        }
                        ind_src_log = indirect_from_ssbo ? "ssbo" : "gds";
                        dispatched_any = true;
                    } else if (d.groups_x > 0 && d.groups_y > 0 && d.groups_z > 0) {
                        vkCmdDispatch(cmd, gx, gy, gz);
                        ind_src_log = "cpu";
                        dispatched_any = true;
                    } else {
                        ++pm4_dispatch_indirect_miss_counter_;
                        if (disp_ind_probe_zero) {
                            ++pm4_dispatch_indirect_miss_zero_counter_;
                        } else {
                            ++pm4_dispatch_indirect_miss_buf_counter_;
                        }
                    }
                } else {
                    vkCmdDispatch(cmd, gx, gy, gz);
                    dispatched_any = true;
                }
                if (dispatched_any) {
                    ++pm4_dispatch_counter_;
                    if (using_guest_cs) {
                        ++pm4_guest_dispatch_counter_;
                    }
                }
                // Fase 22 (Bloque 1): telemetria de los productores del dispatch sobre la lista REAL
                // `d.uav_addrs`/`d.uav3d_addrs` (no sobre `disp_uav_vas`, que ya esta filtrada por
                // "superficie UAV valida" y por eso ocultaba los UAV bloqueados por CB0/3D o sin
                // superficie). Con ventana explicita la tabla se puebla en RAM desde el frame 1; las
                // lineas `*_meta` solo se emiten dentro de la ventana.
                if (trace_meta_active_ || trace_producers_active_) {
                    const bool emit = trace_meta_active_;
                    std::ostringstream jm, tm;
                    if (emit) {
                        jm << "\"kind\":\"dispatch_meta\",\"frame\":" << frame_counter_
                           << ",\"seq\":" << d.trace_seq
                           << ",\"op_seq\":" << d.op_seq
                           << ",\"cs_va\":\"0x" << std::hex << d.cs_va << "\",\"dispatched\":"
                           << (dispatched_any ? "true" : "false")
                           << ",\"indirect\":" << (d.is_indirect ? "true" : "false") << std::dec
                           << ",\"grid\":[" << gx << "," << gy << "," << gz << "],\"uav\":[";
                        tm << "DISP_META f=" << frame_counter_ << " seq=" << d.trace_seq
                           << " op=" << d.op_seq
                           << " cs=0x" << std::hex << d.cs_va << std::dec
                           << " disp=" << (dispatched_any ? 1 : 0) << " ind=" << (d.is_indirect ? 1 : 0)
                           << " grid=" << gx << "x" << gy << "x" << gz << " uav=";
                    }
                    bool first_u = true;
                    // Dedupe dentro del evento: una VA repetida no debe pisar su propio `prev_*`.
                    std::uint64_t seen[kMaxUavImageSlots + kMaxUav3DImageSlots] = {};
                    std::uint32_t seen_n = 0;
                    const std::uint32_t base_flags = dispatched_any ? 1u : 8u;
                    const std::uint32_t u_count = std::min(d.uav_slot_count, kMaxUavImageSlots);
                    for (std::uint32_t u = 0; u < u_count; ++u) {
                        const std::uint64_t uva = d.uav_addrs[u];
                        if (uva < 0x10000ULL) {
                            continue;
                        }
                        bool dup = false;
                        for (std::uint32_t k = 0; k < seen_n; ++k) {
                            if (seen[k] == uva) {
                                dup = true;
                                break;
                            }
                        }
                        if (dup || seen_n >= (kMaxUavImageSlots + kMaxUav3DImageSlots)) {
                            continue;
                        }
                        seen[seen_n++] = uva;
                        const auto sit = cb0_surface_cache_.find(uva);
                        const bool has_surf = (sit != cb0_surface_cache_.end());
                        const bool is_3d = has_surf && sit->second.is_3d;
                        // Misma condicion de enlace que el descriptor real de arriba.
                        const bool ok = has_surf && sit->second.is_storage_uav;
                        const char* kind = !dispatched_any
                            ? "UAV2D_IND_MISS"
                            : (!has_surf ? "UAV2D_NO_SURF"
                                         : (ok ? "UAV2D" : (is_3d ? "UAV2D_BLOCKED_3D" : "UAV2D_BLOCKED_CB0")));
                        const std::uint32_t blk = ok ? 0u : (!has_surf ? 16u : (is_3d ? 32u : 4u));
                        const std::uint32_t uw = ok ? sit->second.width : 0u;
                        const std::uint32_t uh = ok ? sit->second.height : 0u;
                        trace_record_producer(uva, kind, d.cs_va, d.trace_seq, d.op_seq, uw, uh, 0u,
                                              base_flags | blk);
                        if (emit) {
                            if (!first_u) {
                                jm << ",";
                                tm << ",";
                            }
                            first_u = false;
                            jm << "{\"k\":\"" << kind << "\",\"va\":\"0x" << std::hex << uva << std::dec
                               << "\",\"w\":" << uw << ",\"h\":" << uh << "}";
                            tm << kind << ":0x" << std::hex << uva << std::dec;
                        }
                    }
                    const std::uint32_t u3_count = std::min(d.uav3d_slot_count, kMaxUav3DImageSlots);
                    for (std::uint32_t u = 0; u < u3_count; ++u) {
                        const std::uint64_t uva = d.uav3d_addrs[u];
                        if (uva < 0x10000ULL) {
                            continue;
                        }
                        bool dup = false;
                        for (std::uint32_t k = 0; k < seen_n; ++k) {
                            if (seen[k] == uva) {
                                dup = true;
                                break;
                            }
                        }
                        if (dup || seen_n >= (kMaxUavImageSlots + kMaxUav3DImageSlots)) {
                            continue;
                        }
                        seen[seen_n++] = uva;
                        const auto sit = cb0_surface_cache_.find(uva);
                        const bool has_surf = (sit != cb0_surface_cache_.end());
                        const bool ok = has_surf && sit->second.is_3d;
                        const char* kind = !dispatched_any
                            ? "UAV3D_IND_MISS"
                            : (!has_surf ? "UAV3D_NO_SURF" : (ok ? "UAV3D" : "UAV3D_BLOCKED_2D"));
                        const std::uint32_t blk = ok ? 0u : (!has_surf ? 16u : 4u);
                        const std::uint32_t uw = ok ? sit->second.width : 0u;
                        const std::uint32_t uh = ok ? sit->second.height : 0u;
                        trace_record_producer(uva, kind, d.cs_va, d.trace_seq, d.op_seq, uw, uh, 0u,
                                              base_flags | blk);
                        if (emit) {
                            if (!first_u) {
                                jm << ",";
                                tm << ",";
                            }
                            first_u = false;
                            jm << "{\"k\":\"" << kind << "\",\"va\":\"0x" << std::hex << uva << std::dec
                               << "\",\"w\":" << uw << ",\"h\":" << uh << "}";
                            tm << kind << ":0x" << std::hex << uva << std::dec;
                        }
                    }
                    if (emit) {
                        jm << "]";
                        emit_trace_meta(jm.str(), tm.str());
                    }
                }
                bool any_uav_written = false;
                bool trace_this_disp = false;
                std::uint64_t didx = 0;
                for (std::uint32_t u = 0; u < kMaxUavImageSlots; ++u) {
                    const std::uint64_t uva = disp_uav_vas[i][u];
                    if (uva == 0) {
                        continue;
                    }
                    bool dup = false;
                    for (std::uint32_t p = 0; p < u; ++p) {
                        if (disp_uav_vas[i][p] == uva) {
                            dup = true;
                            break;
                        }
                    }
                    if (dup) {
                        continue;
                    }
                    auto uav_it = cb0_surface_cache_.find(uva);
                    if (uav_it == cb0_surface_cache_.end() || !uav_it->second.is_storage_uav) {
                        continue;
                    }
                    const bool uav_used_this_frame = (uav_it->second.last_used_frame == frame_counter_);
                    uav_it->second.last_used_frame = frame_counter_;
                    Cb0Surface* uav = &uav_it->second;
                    if (dispatched_any) {
                        uav->initialized = true;
                        uav->gpu_written = true;
                        // Fase 30: en dispatches indirectos (`raw_grid=[0,0,0]`), no sobreescribir `active_w/h`
                        // fijado por un draw del mismo frame para evitar ping-pong 1080p <-> 4K.
                        const bool preserve_active =
                            d.is_indirect && d.groups_x == 0u && d.groups_y == 0u &&
                            uav_used_this_frame && uav->active_w > 0u && uav->active_h > 0u;
                        if (!preserve_active) {
                            uav->active_w = (d.uav_widths[u] > 0u) ? std::min(d.uav_widths[u], uav->width) : uav->width;
                            uav->active_h = (d.uav_heights[u] > 0u) ? std::min(d.uav_heights[u], uav->height) : uav->height;
                        }
                        uav->guest_active_w = (d.uav_widths[u] > 0u) ? std::min(d.uav_widths[u], 3840u) : uav->width;
                        uav->guest_active_h = (d.uav_heights[u] > 0u) ? std::min(d.uav_heights[u], 2160u) : uav->height;
                        uav->write_gen = ++global_gpu_write_gen_;
                        uav->last_writer_role = 2u;
                        if (d.uav_guest_formats[u] != 0u) {
                            uav->last_uav_dfmt = d.uav_guest_formats[u];
                        }
                        ++pm4_uav_write_counter_;
                        any_uav_written = true;
                    }
        // Fase 22: gating unico por frame (mismo `trace_frame_active_` que los draws).
                    if (trace_frame_active_) {
                        if (!trace_this_disp && trace_disps_dumped_ < trace_max_disps_) {
                            didx = trace_disps_dumped_++;
                            trace_this_disp = true;
                        }
                        if (trace_this_disp) {
                            std::ostringstream pname, jmeta, tmeta;
                            pname << "disp_" << std::setw(3) << std::setfill('0') << didx
                                  << "_seq" << d.trace_seq
                                  << "_cs_" << std::hex << d.cs_va
                                  << "_uav_" << d.uav_addrs[u] << std::dec;
                            if (u > 0) {
                                pname << "_u" << u;
                            }
                            pname << ".png";
                            jmeta << "\"kind\":\"dispatch\",\"idx\":" << didx
                                  << ",\"uav_slot\":" << u
                                  << ",\"frame\":" << frame_counter_
                                  << ",\"seq\":" << d.trace_seq
                                  << ",\"op_seq\":" << d.op_seq
                                  << ",\"cs_va\":\"0x" << std::hex << d.cs_va << "\""
                                  << ",\"srt_va\":\"0x" << d.srt_va << "\""
                                  << ",\"uav_va\":\"0x" << d.uav_addrs[u] << "\"" << std::dec
                                  << ",\"grid\":[" << (use_sanitized_indirect ? 0u : gx) << ","
                                  << (use_sanitized_indirect ? 0u : gy) << ","
                                  << (use_sanitized_indirect ? 0u : gz) << "]"
                                  << ",\"ind_gpu\":" << (use_sanitized_indirect ? "true" : "false")
                                  << ",\"raw_grid\":[" << d.groups_x << "," << d.groups_y << "," << d.groups_z << "]"
                                  << ",\"is_indirect\":" << (d.is_indirect ? "true" : "false")
                                  << ",\"indirect_addr\":\"0x" << std::hex << d.indirect_addr << "\""
                                  << ",\"dispatched\":" << (dispatched_any ? "true" : "false")
                                  << ",\"ind_src\":\"" << ind_src_log << "\""
                                  << std::dec
                                  << ",\"ind_resolved\":" << resolved_ind_off_log
                                  << std::hex
                                  << ",\"ud_head\":[\"0x" << d.user_data_head[0] << "\",\"0x" << d.user_data_head[1]
                                  << "\",\"0x" << d.user_data_head[2] << "\",\"0x" << d.user_data_head[3] << "\"]" << std::dec
                                  << ",\"threads\":[" << d.threads_x << "," << d.threads_y << "," << d.threads_z << "]"
                                  << ",\"w\":" << uav->width << ",\"h\":" << uav->height
                                  << ",\"smem_len\":" << d.smem_bytes_len
                                  << ",\"vsh_len\":" << d.vsharp_bytes_len;
                            if (u == 0 && d.smem_bytes != nullptr && d.smem_bytes_len >= 4) {
                                const auto* sdw = reinterpret_cast<const std::uint32_t*>(d.smem_bytes);
                                const std::size_t ndw = std::min<std::size_t>(d.smem_bytes_len / 4u, 32u);
                                jmeta << ",\"smem\":[";
                                for (std::size_t k = 0; k < ndw; ++k) {
                                    if (k > 0) jmeta << ",";
                                    jmeta << "\"0x" << std::hex << sdw[k] << std::dec << "\"";
                                }
                                jmeta << "]";
                            }
                            if (u == 0 && d.vsharp_bytes != nullptr && d.vsharp_bytes_len >= 4) {
                                const auto* vdw = reinterpret_cast<const std::uint32_t*>(d.vsharp_bytes);
                                const std::size_t ndw = std::min<std::size_t>(d.vsharp_bytes_len / 4u, 16u);
                                jmeta << ",\"vsh\":[";
                                for (std::size_t k = 0; k < ndw; ++k) {
                                    if (k > 0) jmeta << ",";
                                    jmeta << "\"0x" << std::hex << vdw[k] << std::dec << "\"";
                                }
                                jmeta << "]";
                            }
                            jmeta << ",\"slots\":[";
                            tmeta << "DISP #" << didx << " u" << u << " f=" << frame_counter_ << " seq=" << d.trace_seq
                                  << " cs=0x" << std::hex << d.cs_va << " uav=0x" << d.uav_addrs[u] << std::dec
                                  << " (" << uav->width << "x" << uav->height << ") grid=" << gx << "x" << gy << "x" << gz;
                            if (u == 0 && d.tex_slot_count > 0) {
                                tmeta << " slots=[";
                            }
                            for (std::uint32_t t = 0; t < d.tex_slot_count && t < kMaxSampledTexSlots; ++t) {
                                const auto& si = trace_last_slots_[t];
                                if (t > 0) {
                                    jmeta << ",";
                                    if (u == 0) tmeta << " | ";
                                }
                                jmeta << "{\"t\":" << t << ",\"st\":\"" << si.status
                                      << "\",\"addr\":\"0x" << std::hex << si.addr << std::dec
                                      << "\",\"cached\":\"0x" << std::hex << si.actual_addr << std::dec
                                      << "\",\"gen\":" << si.gen
                                      << ",\"w\":" << si.w << ",\"h\":" << si.h
                                      << ",\"prod\":\"" << describe_producer(si.addr, d.trace_seq, d.op_seq, frame_counter_) << "\"}";
                                if (u == 0) {
                                    tmeta << "t" << t << ":" << si.status << "@0x" << std::hex << si.addr
                                          << "(" << std::dec << si.w << "x" << si.h << ",act=0x" << std::hex << si.actual_addr << std::dec << ")"
                                          << "[" << describe_producer(si.addr, d.trace_seq, d.op_seq, frame_counter_) << "]";
                                }
                            }
                            if (u == 0 && d.tex_slot_count > 0) {
                                tmeta << "]";
                            }
                            jmeta << "],\"png\":\"" << pname.str() << "\"";
                            enqueue_trace_image(
                                uav->image, uav->width, uav->height, uav->format,
                                uav->current_layout,
                                VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                                VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT,
                                false, pname.str(), jmeta.str(), tmeta.str());
                        }
                    }
                }
                // Fase 19 (ABI v18): registrar escrituras en UAVs 3D (solo si el dispatch realmente se emitio).
                if (dispatched_any) {
                    for (std::uint32_t u = 0; u < kMaxUav3DImageSlots; ++u) {
                        const std::uint64_t uva = disp_uav3d_vas[i][u];
                        if (uva == 0) {
                            continue;
                        }
                        bool dup = false;
                        for (std::uint32_t p = 0; p < u; ++p) {
                            if (disp_uav3d_vas[i][p] == uva) {
                                dup = true;
                                break;
                            }
                        }
                        if (dup) {
                            continue;
                        }
                        auto it3 = cb0_surface_cache_.find(uva);
                        if (it3 != cb0_surface_cache_.end() && it3->second.is_3d) {
                            it3->second.last_used_frame = frame_counter_;
                            it3->second.gpu_written = true;
                            it3->second.write_gen = ++global_gpu_write_gen_;
                            ++pm4_uav_write_counter_;
                            any_uav_written = true;
                        }
                    }
                }
                // Fase 26 (ABI v26): registrar escrituras GPU sobre SSBOs en `Set 0 binding 7[0..7]`.
                if (dispatched_any && d.ssbo_write_mask != 0) {
                    for (std::uint32_t k = 0; k < kMaxSsboSlots; ++k) {
                        if (((d.ssbo_write_mask >> k) & 1u) == 0 || disp_ssbo_vas[i][k] == 0) {
                            continue;
                        }
                        auto sit = ssbo_buffer_cache_.find(disp_ssbo_vas[i][k]);
                        if (sit != ssbo_buffer_cache_.end()) {
                            sit->second.gpu_written = true;
                            sit->second.indirect_eligible = true;
                            sit->second.write_gen = ++global_gpu_write_gen_;
                            sit->second.last_used_frame = frame_counter_;
                            any_uav_written = true;
                        }
                    }
                }
                // Fase 23/26: devolver si este dispatch pudo escribir UAVs 2D/3D, SSBOs `binding 7` o atomicos GDS;
                // las barreras CS->CS/INDIRECT y CS->GFX se emiten de forma perezosa en el bucle `op_seq`.
                return dispatched_any && (any_uav_written || using_guest_cs);
        };

        // Helper local (Fase 15/23): ejecuta un draw RDNA2 invitado sobre su superficie CB0,
        // acumulando sobre contenido previo con `VK_ATTACHMENT_LOAD_OP_LOAD` salvo en el primer
        // uso de la superficie o cuando el juego emitio un clear explicito (`DMA_DATA` fill).
        // Retorna true si emitio `vkCmdDraw` para activar la barrera perezosa GFX->CS.
        auto execute_guest_draw_on_cb0 = [&](const GuestFramePresentData::GuestDrawCmd& dc,
                                             std::uint32_t slot_idx,
                                             VkBuffer idx_buf,
                                             VkDeviceSize idx_off,
                                             std::uint32_t idx_cnt,
                                             const std::array<std::uint64_t, kMaxSsboSlots>* bound_ssbo_vas = nullptr,
                                             bool* out_wrote_ssbo = nullptr) -> bool {
            // Fase 22 (Bloque 1): telemetria de los productores MRT (`CB_COLOR0..7`) y depth (`DB_Z`)
            // ANTES de cualquier retorno temprano (pipeline nulo, CB0=0, filtro res-alias), para que
            // no queden invisibles los pases Z-only ni los targets MRT que hoy no se renderizan.
            // `aw=1` = escritura activa: pipeline valido, `FORMAT` (bits [6:2] de `CB_COLOR<i>_INFO`)
            // != 0 y el nibble `i` de `CB_TARGET_MASK`/`CB_SHADER_MASK` distinto de cero; en `DB_Z`
            // ademas `DB_Z_INFO.FORMAT` (bits [2:0]) != 0, porque `IT_CLEAR_STATE` no resetea el
            // contexto y un `DB_DEPTH_CONTROL` residual queda pegajoso. Con ventana explicita la
            // tabla se puebla en RAM desde el frame 1; las lineas `*_meta` solo salen en la ventana.
            const std::uint32_t cur_dm = trace_frame_dm_idx++;
            if (trace_meta_active_ || trace_producers_active_) {
                const bool emit = trace_meta_active_;
                const bool z_enable = (dc.db_depth_control & 0x2u) != 0u;
                const bool z_write = (dc.db_depth_control & 0x4u) != 0u;
                const bool z_valid = (dc.db_z_info & 0x7u) != 0u;  // `DB_Z_INFO.FORMAT` != invalido
                const bool has_pipe = (dc.pipeline != VK_NULL_HANDLE);
                std::ostringstream jm, tm;
                if (emit) {
                    jm << "\"kind\":\"draw_meta\",\"dm\":" << cur_dm
                       << ",\"frame\":" << frame_counter_
                       << ",\"seq\":" << dc.trace_seq
                       << ",\"op_seq\":" << dc.op_seq
                       << ",\"vs_va\":\"0x" << std::hex << dc.vs_va << "\",\"ps_va\":\"0x" << dc.ps_va << "\""
                       << ",\"cb0\":\"0x" << dc.cb0_addr << "\",\"pipe\":" << (has_pipe ? 1 : 0)
                       << ",\"tm\":\"0x" << dc.cb_target_mask << "\",\"sm\":\"0x" << dc.cb_shader_mask << "\""
                       << ",\"clip_cntl\":\"0x" << dc.pa_clip_cntl << "\"" << std::dec
                       << ",\"has_vp_z\":" << (dc.has_vport_z ? 1 : 0)
                       << ",\"vp_z\":[" << dc.vport_zscale << "," << dc.vport_zoffset << "]"
                       << ",\"cb\":[";
                    tm << "DRAW_META dm=" << cur_dm << " f=" << frame_counter_ << " seq=" << dc.trace_seq
                       << " op=" << dc.op_seq
                       << " vs=0x" << std::hex << dc.vs_va << " ps=0x" << dc.ps_va
                       << " cb0=0x" << dc.cb0_addr << " tm=0x" << dc.cb_target_mask
                       << " sm=0x" << dc.cb_shader_mask << " clip=0x" << dc.pa_clip_cntl << std::dec
                       << " vpz=" << (dc.has_vport_z ? 1 : 0) << "(" << dc.vport_zscale << "," << dc.vport_zoffset << ")"
                       << " pipe=" << (has_pipe ? 1 : 0)
                       << " cb=";
                }
                bool first_t = true;
                for (std::uint32_t t = 0; t < 8u; ++t) {
                    const std::uint64_t va = dc.cb_bases[t];
                    if (va == 0) {
                        continue;
                    }
                    // GFX10.3: `CB_COLOR<i>_INFO.FORMAT` ocupa los bits [6:2].
                    const std::uint32_t fmt = (dc.cb_infos[t] >> 2) & 0x1Fu;
                    const bool aw = has_pipe && fmt != 0u &&
                        (((dc.cb_color_control >> 4u) & 7u) != 0u) &&
                        (((dc.cb_target_mask >> (4u * t)) & 0xFu) != 0u) &&
                        (((dc.cb_shader_mask >> (4u * t)) & 0xFu) != 0u);
                    trace_record_producer(va, kTraceMrtKinds[t], dc.ps_va, dc.trace_seq, dc.op_seq,
                                          dc.cb_widths[t], dc.cb_heights[t], fmt, aw ? 1u : 0u);
                    if (emit) {
                        if (!first_t) {
                            jm << ",";
                            tm << ",";
                        }
                        first_t = false;
                        auto uac_it = cb0_surface_cache_.find(va);
                        const bool uac_prot =
                            is_known_videoout_va(va) || va == active_preferred_cb0_va_ || va == frame.flip_fb_va;
                        const bool uac = aw && !uac_prot && uac_it != cb0_surface_cache_.end() &&
                            uac_it->second.initialized && uac_it->second.last_writer_role == 2u &&
                            uac_it->second.last_uav_dfmt == 0x16u &&
                            (fmt == 6u || fmt == 10u || fmt == 12u || fmt == 14u);
                        jm << "{\"k\":\"" << kTraceMrtKinds[t] << "\",\"va\":\"0x" << std::hex << va << std::dec
                           << "\",\"fmt\":" << fmt << ",\"raw\":\"0x" << std::hex << dc.cb_infos[t] << std::dec
                           << "\",\"w\":" << dc.cb_widths[t]
                           << ",\"h\":" << dc.cb_heights[t] << ",\"aw\":" << (aw ? 1 : 0)
                           << ",\"uac\":" << (uac ? 1 : 0) << "}";
                        tm << kTraceMrtKinds[t] << ":0x" << std::hex << va << std::dec
                           << "/f" << fmt << "/info0x" << std::hex << dc.cb_infos[t] << std::dec
                           << "/" << dc.cb_widths[t] << "x" << dc.cb_heights[t]
                           << (aw ? "/W" : "/w") << (uac ? "/uac" : "");
                    }
                }
                // Fase 22 (Bloque 1): la VA que se renderiza de verdad (`cb0_addr`) puede llegar por
                // herencia del ultimo `CB_COLOR0_BASE` no nulo cuando el estado crudo tiene todas las
                // bases a cero (en la traza: 1 draw por frame sobre `0x505cb30000` con `CB=[]`). Ese
                // draw si escribe en la superficie, asi que se registra como `CB0_INH` (CB0 heredado):
                // sin esto la tabla de productores omitia esas escrituras. `aw` aqui solo exige
                // pipeline valido porque el estado crudo no tiene FORMAT ni mascaras para esa VA.
                bool cb0_in_raw = false;
                for (std::uint32_t t = 0; t < 8u; ++t) {
                    cb0_in_raw = cb0_in_raw || (dc.cb_bases[t] != 0u && dc.cb_bases[t] == dc.cb0_addr);
                }
                const bool cb0_inherited = (dc.cb0_addr != 0u) && !cb0_in_raw;
                if (cb0_inherited) {
                    trace_record_producer(dc.cb0_addr, "CB0_INH", dc.ps_va, dc.trace_seq, dc.op_seq,
                                          dc.cb0_width, dc.cb0_height, 0u, has_pipe ? 1u : 0u);
                    if (emit) {
                        if (!first_t) {
                            jm << ",";
                            tm << ",";
                        }
                        first_t = false;
                        jm << "{\"k\":\"CB0_INH\",\"va\":\"0x" << std::hex << dc.cb0_addr << std::dec
                           << "\",\"fmt\":0,\"raw\":\"0x0\",\"w\":" << dc.cb0_width
                           << ",\"h\":" << dc.cb0_height << ",\"aw\":" << (has_pipe ? 1 : 0) << "}";
                        tm << "CB0_INH:0x" << std::hex << dc.cb0_addr << std::dec
                           << "/f0/info0x0/" << dc.cb0_width << "x" << dc.cb0_height
                           << (has_pipe ? "/W" : "/w");
                    }
                }
                if (emit) {
                    jm << "],\"db\":{";
                    tm << " db=";
                }
                const std::uint32_t db_fmt = dc.db_z_info & 0x7u;
                if (dc.db_z_read_base != 0) {
                    trace_record_producer(dc.db_z_read_base, "DB_Z_RD", dc.ps_va, dc.trace_seq, dc.op_seq,
                                          dc.db_width, dc.db_height, db_fmt,
                                          (z_valid && z_enable) ? 1u : 0u);
                }
                if (dc.db_z_write_base != 0) {
                    trace_record_producer(dc.db_z_write_base, "DB_Z_WR", dc.ps_va, dc.trace_seq, dc.op_seq,
                                          dc.db_width, dc.db_height, db_fmt,
                                          (z_valid && z_enable && z_write) ? 1u : 0u);
                }
                if (dc.db_htile_base != 0) {
                    trace_record_producer(dc.db_htile_base, "DB_HTILE", dc.ps_va, dc.trace_seq, dc.op_seq,
                                          dc.db_width, dc.db_height, db_fmt,
                                          (z_valid && z_enable && z_write) ? 1u : 0u);
                }
                if (emit) {
                    // `info` (como `dc`) siempre en hex con prefijo y entre comillas: JSON valido.
                    jm << "\"zr\":\"0x" << std::hex << dc.db_z_read_base << "\",\"zw\":\"0x" << dc.db_z_write_base
                       << "\",\"ht\":\"0x" << dc.db_htile_base << "\",\"info\":\"0x" << dc.db_z_info
                       << "\",\"dc\":\"0x" << dc.db_depth_control << "\"" << std::dec
                       << ",\"w\":" << dc.db_width << ",\"h\":" << dc.db_height
                       << ",\"zen\":" << (z_enable ? 1 : 0) << ",\"zwr\":" << (z_write ? 1 : 0)
                       // Cierra solo `db`: el objeto de nivel superior lo abre y cierra `emit_trace_meta`.
                       // (Con `"}}"` sobraba una llave y toda linea `draw_meta` era JSON invalido.)
                       << ",\"zvalid\":" << (z_valid ? 1 : 0) << "}";
                    tm << "zr=0x" << std::hex << dc.db_z_read_base << " zw=0x" << dc.db_z_write_base
                       << " ht=0x" << dc.db_htile_base << " info=0x" << dc.db_z_info
                       << " dc=0x" << dc.db_depth_control << std::dec
                       << " " << dc.db_width << "x" << dc.db_height
                       << " zen=" << (z_enable ? 1 : 0) << " zwr=" << (z_write ? 1 : 0)
                       << " zvalid=" << (z_valid ? 1 : 0);
                    emit_trace_meta(jm.str(), tm.str());
                }
            }
            const bool z_enable_dc = (dc.db_depth_control & 0x2u) != 0u;
            const bool z_write_dc = z_enable_dc && ((dc.db_depth_control & 0x4u) != 0u);
            const bool s_enable_dc = (dc.db_depth_control & 0x1u) != 0u;
            const bool s_write_dc = s_enable_dc;
            const bool z_fmt_valid = (dc.db_z_info & 0x7u) != 0u;
            const bool s_fmt_valid = (dc.db_stencil_info & 0x7u) != 0u;
            const std::uint64_t depth_va = (dc.db_z_write_base >= 0x10000ULL) ? dc.db_z_write_base : dc.db_z_read_base;
            const std::uint64_t stencil_va = (dc.db_stencil_write_base >= 0x10000ULL) ? dc.db_stencil_write_base : dc.db_stencil_read_base;
            const VkFormat req_ds_fmt = (dc.db_vk_format != VK_FORMAT_UNDEFINED)
                ? dc.db_vk_format
                : map_db_info_to_vk_format(dc.db_z_info, dc.db_stencil_info, cb_format_caps_);
            const bool has_valid_ds = (depth_va >= 0x10000ULL) &&
                                      (req_ds_fmt != VK_FORMAT_UNDEFINED) &&
                                      ((z_fmt_valid && z_enable_dc) || (s_fmt_valid && s_enable_dc));
            const bool cb_color_enabled =
                (dc.ps_va != 0u) &&
                (dc.cb_target_mask != 0u) &&
                (dc.cb_shader_mask != 0u) &&
                (((dc.cb_color_control >> 4u) & 7u) != 0u);
            if (dc.pipeline == VK_NULL_HANDLE || (!cb_color_enabled && !has_valid_ds) ||
                overlay_pipeline == nullptr || overlay_pipeline->layout() == VK_NULL_HANDLE) {
                if (dc.db_clear_mask != 0u && depth_va >= 0x10000ULL) {
                    pending_vk_db_clear_[depth_va] |= dc.db_clear_mask;
                }
                return false;
            }
            if (!has_valid_ds && dc.db_clear_mask != 0u && depth_va >= 0x10000ULL) {
                pending_vk_db_clear_[depth_va] |= dc.db_clear_mask;
            }
            const std::uint32_t att_count = cb_color_enabled ? std::min<std::uint32_t>(dc.color_attachment_count, 8u) : 0u;
            std::array<std::uint64_t, 8> att_vas{};
            std::array<std::uint32_t, 8> att_req_w{};
            std::array<std::uint32_t, 8> att_req_h{};
            std::array<std::uint32_t, 8> att_raw_w{};
            std::array<std::uint32_t, 8> att_raw_h{};
            std::array<std::uint64_t, 10> exclude_vas{};
            std::uint32_t exclude_count = 0u;
            bool any_att_va = false;
            bool any_att_4k = false;
            for (std::uint32_t t = 0; t < att_count; ++t) {
                const bool t_on = ((dc.cb_target_mask >> (4u * t)) & 0xFu) != 0u;
                const bool s_on = ((dc.cb_shader_mask >> (4u * t)) & 0xFu) != 0u;
                if (!t_on || !s_on) {
                    continue;
                }
                const std::uint64_t va = (t == 0u)
                    ? ((dc.cb_bases[0] >= 0x10000ULL) ? dc.cb_bases[0] : dc.cb0_addr)
                    : dc.cb_bases[t];
                if (va < 0x10000ULL) {
                    continue;
                }
                att_vas[t] = va;
                const bool is_4k = (is_known_videoout_va(va) || va == active_preferred_cb0_va_ || va == frame.flip_fb_va);
                if (is_4k) {
                    any_att_4k = true;
                }
                const std::uint32_t raw_w = (dc.cb_widths[t] >= 16u) ? dc.cb_widths[t] : dc.cb0_width;
                const std::uint32_t raw_h = (dc.cb_heights[t] >= 16u) ? dc.cb_heights[t] : dc.cb0_height;
                att_raw_w[t] = (raw_w >= 16u) ? std::min(raw_w, 3840u) : extent_.width;
                att_raw_h[t] = (raw_h >= 16u) ? std::min(raw_h, 2160u) : extent_.height;
                att_req_w[t] = (raw_w >= 16u) ? std::min(raw_w, is_4k ? 3840u : 1920u) : extent_.width;
                att_req_h[t] = (raw_h >= 16u) ? std::min(raw_h, is_4k ? 2160u : 1080u) : extent_.height;
                exclude_vas[exclude_count++] = va;
                any_att_va = true;
            }
            if (!any_att_va && !has_valid_ds) {
                return false;
            }
            // Fase 30: si no hay Depth Buffer acotando la resolucion y todos los MRT activos ya estan
            // alojados en 4K (`cb0_surface_cache_` o `allow_4k`) con `att_raw >= 3840x2160`, dibujar
            // a 3840x2160 con 0 bytes de VRAM extra (evita cuadrante 1/4 y `res_changed`).
            if (any_att_va && !has_valid_ds) {
                bool all_existing_4k = true;
                for (std::uint32_t t = 0; t < att_count; ++t) {
                    if (att_vas[t] == 0) {
                        continue;
                    }
                    if (att_raw_w[t] < 3840u || att_raw_h[t] < 2160u) {
                        all_existing_4k = false;
                        break;
                    }
                    const bool allow_4k = (is_known_videoout_va(att_vas[t]) ||
                                           att_vas[t] == active_preferred_cb0_va_ ||
                                           att_vas[t] == frame.flip_fb_va);
                    auto ex_it = cb0_surface_cache_.find(att_vas[t]);
                    const bool ex_4k = (ex_it != cb0_surface_cache_.end() && !ex_it->second.is_3d &&
                                        ex_it->second.width >= 3840u && ex_it->second.height >= 2160u);
                    if (!allow_4k && !ex_4k) {
                        all_existing_4k = false;
                        break;
                    }
                }
                if (all_existing_4k) {
                    for (std::uint32_t t = 0; t < att_count; ++t) {
                        if (att_vas[t] == 0) {
                            continue;
                        }
                        att_req_w[t] = att_raw_w[t];
                        att_req_h[t] = att_raw_h[t];
                    }
                }
            }
            const bool is_depth_only = !any_att_va && has_valid_ds;
            if (has_valid_ds && exclude_count < exclude_vas.size()) {
                exclude_vas[exclude_count++] = depth_va;
            }
            if (has_valid_ds && stencil_va >= 0x10000ULL && exclude_count < exclude_vas.size()) {
                exclude_vas[exclude_count++] = stencil_va;
            }
            // Fase 15/17/22: encadenamiento multi-textura GPU Surface Cache -> `sampler2D[16]` -> VS/PS -> MRT.
            // Excluir todos los MRT activos del draw para evitar hazard read+write sobre la misma imagen.
            if (dc.tex_slot_count > 0) {
                bind_sampled_tex_slots(slot_idx, dc.tex_slots, dc.tex_slot_count, exclude_vas.data(), exclude_count);
            } else if (dc.tsharp_addr != 0 || dc.tsharp_rgba != nullptr) {
                std::array<GuestFramePresentData::TexSlotBind, kMaxSampledTexSlots> single_slot{};
                single_slot[0].addr = dc.tsharp_addr;
                single_slot[0].rgba = dc.tsharp_rgba;
                single_slot[0].rgba_w = dc.tsharp_rgba_w;
                single_slot[0].rgba_h = dc.tsharp_rgba_h;
                single_slot[0].hash = dc.tsharp_hash;
                bind_sampled_tex_slots(slot_idx, single_slot, 1u, exclude_vas.data(), exclude_count);
            }
            // Fase 19 (ABI v18): asegurar layout GENERAL en LUTs 3D muestreadas por el Fragment Shader.
            if (rdna2_3d_format_ok_ && dc.tex3d_slot_count > 0) {
                const std::uint32_t t3_count = std::min(dc.tex3d_slot_count, kMaxSampledTex3DSlots);
                for (std::uint32_t t = 0; t < t3_count; ++t) {
                    if (dc.tex3d_addrs[t] == 0) {
                        continue;
                    }
                    auto it3 = cb0_surface_cache_.find(dc.tex3d_addrs[t]);
                    if (it3 != cb0_surface_cache_.end() && it3->second.is_3d) {
                        it3->second.last_used_frame = frame_counter_;
                        ensure_img3d_general(&it3->second);
                    }
                }
            }
            // Fase 22 (Bloque 2): materializar todos los MRT activos como superficies 2D dual-uso
            // y seguir `active_w`/`active_h` sin descartar sub-pases de distinta resolucion.
            std::array<Cb0Surface*, 8> att_surfs{};
            std::array<bool, 8> att_need_clear{};
            std::array<bool, 8> att_res_changed{};
            std::array<bool, 8> att_uav_alias_clear{};
            std::array<VkImageMemoryBarrier2, 8> clear_prep_barriers{};
            std::uint32_t clear_prep_count = 0u;
            std::array<VkImageMemoryBarrier2, 8> barriers{};
            std::uint32_t barrier_count = 0u;
            std::array<VkRenderingAttachmentInfo, 8> att_infos{};
            Cb0Surface* cb0 = nullptr;
            std::uint64_t primary_va = 0;
            std::uint32_t req_w = 0;
            std::uint32_t req_h = 0;
            std::uint32_t primary_idx = 0u;
            std::uint32_t draw_w = 0;
            std::uint32_t draw_h = 0;
            for (std::uint32_t t = 0; t < att_count; ++t) {
                att_infos[t].sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO;
                att_infos[t].imageView = VK_NULL_HANDLE;
                att_infos[t].imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
                if (att_vas[t] == 0) {
                    continue;
                }
                // Evitar duplicar el mismo VkImage en dos slots MRT distintos dentro del mismo draw.
                bool dup_va = false;
                for (std::uint32_t prev = 0; prev < t; ++prev) {
                    if (att_vas[prev] == att_vas[t]) {
                        dup_va = true;
                        break;
                    }
                }
                if (dup_va) {
                    continue;
                }
                const VkFormat req_fmt = (dc.cb_vk_formats[t] != VK_FORMAT_UNDEFINED)
                    ? dc.cb_vk_formats[t]
                    : map_cb_color_info_to_vk_format(dc.cb_infos[t], cb_format_caps_);
                Cb0Surface* surf = ensure_cb0_surface(att_vas[t], att_req_w[t], att_req_h[t], req_fmt);
                if (surf == nullptr || surf->view == VK_NULL_HANDLE) {
                    return false;
                }
                att_surfs[t] = surf;
                const std::uint32_t tw = std::min(att_req_w[t], surf->width);
                const std::uint32_t th = std::min(att_req_h[t], surf->height);
                const bool explicit_va = (dc.cb_bases[t] >= 0x10000ULL);
                const bool phys_res_changed = surf->active_w > 0u && surf->active_h > 0u &&
                                              (tw != surf->active_w || th != surf->active_h);
                // Fase 30: exigir cambio real de resolucion logica del guest (`guest_active_w/h`)
                // para evitar `vkCmdClearColorImage` destructivo entre `UAV2D` 4K y `CB0` 1080p.
                const bool guest_res_changed =
                    (surf->guest_active_w > 0u && surf->guest_active_h > 0u)
                        ? (att_raw_w[t] != surf->guest_active_w || att_raw_h[t] != surf->guest_active_h)
                        : phys_res_changed;
                const bool res_changed = explicit_va && phys_res_changed && guest_res_changed;
                // Fase 33: detectar aliasing UAV `R32_FLOAT` (`0x16`) -> CB color (`6, 10, 12, 14`, ej. `0x5063c20000`)
                // y limpiar la superficie completa a `{0,0,0,0}` antes de `vkCmdBeginRendering`, protegiendo VideoOut
                // y preservando `CB -> CB` (`LOAD_OP_LOAD`).
                const std::uint8_t cb_fmt = static_cast<std::uint8_t>((dc.cb_infos[t] >> 2u) & 0x1Fu);
                const bool is_protected_vo =
                    is_known_videoout_va(att_vas[t]) ||
                    att_vas[t] == active_preferred_cb0_va_ ||
                    att_vas[t] == frame.flip_fb_va;
                const bool uav_alias_clear =
                    explicit_va && surf->initialized && !is_protected_vo &&
                    surf->last_writer_role == 2u && surf->last_uav_dfmt == 0x16u &&
                    (cb_fmt == 6u || cb_fmt == 10u || cb_fmt == 12u || cb_fmt == 14u);
                const bool full_clear_t = res_changed || uav_alias_clear;
                const bool need_clear_t = (!surf->initialized || (t == 0u && dc.clear_before) || full_clear_t);
                att_need_clear[t] = need_clear_t;
                att_res_changed[t] = res_changed;
                att_uav_alias_clear[t] = uav_alias_clear;

                if (full_clear_t) {
                    // Fase 24/33: `LOAD_OP_CLEAR` solo limpia `renderArea` (`draw_w x draw_h`),
                    // dejando contenido obsoleto fuera de la nueva resolucion o residuos del aliasing
                    // UAV `R32_FLOAT` -> CB. Limpiar la imagen completa con `vkCmdClearColorImage`
                    // antes de `vkCmdBeginRendering`.
                    VkImageMemoryBarrier2& to_clr = clear_prep_barriers[clear_prep_count++];
                    to_clr = {};
                    to_clr.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                    if (surf->current_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                        to_clr.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                        to_clr.srcAccessMask = 0;
                    } else if (surf->current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
                        to_clr.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                        to_clr.srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
                    } else if (surf->current_layout == VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
                        to_clr.srcStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                              VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                              VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                        to_clr.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                    } else if (surf->current_layout == VK_IMAGE_LAYOUT_GENERAL) {
                        to_clr.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                        to_clr.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
                    } else {
                        to_clr.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                        to_clr.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
                    }
                    to_clr.dstStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                    to_clr.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                    to_clr.oldLayout = surf->current_layout;
                    to_clr.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                    to_clr.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                    to_clr.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                    to_clr.image = surf->image;
                    to_clr.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
                }

                VkImageMemoryBarrier2& to_att = barriers[barrier_count++];
                to_att = {};
                to_att.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                if (full_clear_t) {
                    to_att.srcStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                    to_att.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                    to_att.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                } else {
                    if (surf->current_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                        to_att.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                        to_att.srcAccessMask = 0;
                    } else if (surf->current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
                        to_att.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                        to_att.srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
                    } else if (surf->current_layout == VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
                        to_att.srcStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                              VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                              VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                        to_att.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                    } else if (surf->current_layout == VK_IMAGE_LAYOUT_GENERAL) {
                        to_att.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                        to_att.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
                    } else {
                        to_att.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                        to_att.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
                    }
                    to_att.oldLayout = surf->current_layout;
                }
                to_att.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                to_att.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT;
                to_att.newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
                to_att.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_att.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                to_att.image = surf->image;
                to_att.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

                att_infos[t].imageView = surf->view;
                att_infos[t].loadOp = (need_clear_t && !full_clear_t) ? VK_ATTACHMENT_LOAD_OP_CLEAR : VK_ATTACHMENT_LOAD_OP_LOAD;
                att_infos[t].storeOp = VK_ATTACHMENT_STORE_OP_STORE;
                att_infos[t].clearValue.color.float32[0] = frame.cb0_clear_rgba[0];
                att_infos[t].clearValue.color.float32[1] = frame.cb0_clear_rgba[1];
                att_infos[t].clearValue.color.float32[2] = frame.cb0_clear_rgba[2];
                att_infos[t].clearValue.color.float32[3] = frame.cb0_clear_rgba[3];

                if (cb0 == nullptr) {
                    cb0 = surf;
                    primary_idx = t;
                    primary_va = att_vas[t];
                    req_w = att_req_w[t];
                    req_h = att_req_h[t];
                    draw_w = tw;
                    draw_h = th;
                } else {
                    draw_w = std::min(draw_w, tw);
                    draw_h = std::min(draw_h, th);
                }
            }
            if (cb0 == nullptr && !has_valid_ds) {
                return false;
            }
            const bool need_clear = (cb0 != nullptr) ? att_need_clear[primary_idx] : false;

            // Fase 25: materializar superficie Depth/Stencil en `depth_surface_cache_` (separada de CB0).
            DepthSurface* ds = nullptr;
            bool ds_need_clear = false;
            bool ds_clear_from_pm4 = false;
            VkImageAspectFlags ds_clear_aspect_sel_outer = 0;
            bool ds_res_changed = false;
            std::uint32_t ds_tw = 0u;
            std::uint32_t ds_th = 0u;
            std::uint32_t ds_raw_w = 0u;
            std::uint32_t ds_raw_h = 0u;
            std::uint8_t eff_db_clear_mask = dc.db_clear_mask;
            VkImageAspectFlags ds_aspect = VK_IMAGE_ASPECT_DEPTH_BIT;
            if (has_valid_ds) {
                const std::uint32_t raw_dw = (dc.db_width >= 16u) ? dc.db_width : ((cb0 != nullptr) ? req_w : extent_.width);
                const std::uint32_t raw_dh = (dc.db_height >= 16u) ? dc.db_height : ((cb0 != nullptr) ? req_h : extent_.height);
                ds_raw_w = raw_dw;
                ds_raw_h = raw_dh;
                const std::uint32_t ds_req_w = std::min(raw_dw, any_att_4k ? 3840u : 1920u);
                const std::uint32_t ds_req_h = std::min(raw_dh, any_att_4k ? 2160u : 1080u);
                ds = ensure_depth_surface(depth_va, ds_req_w, ds_req_h, req_ds_fmt);
                if (ds != nullptr && ds->ds_view != VK_NULL_HANDLE) {
                    if (ds->has_stencil) {
                        ds_aspect = VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT;
                        if (stencil_va >= 0x10000ULL) {
                            stencil_va_to_depth_va_[stencil_va] = depth_va;
                        }
                    }
                    ds_tw = std::min(ds_req_w, ds->width);
                    ds_th = std::min(ds_req_h, ds->height);
                    // Fase 33: exigir cambio real de resolucion logica del guest (`guest_active_w/h`)
                    // igual que `Cb0Surface`, evitando `ds_full_init` destructivo por ping-pong `any_att_4k`.
                    const bool ds_phys_res_changed = ds->active_w > 0u && ds->active_h > 0u &&
                                                     (ds_tw != ds->active_w || ds_th != ds->active_h);
                    const bool ds_guest_res_changed =
                        (ds->guest_active_w > 0u && ds->guest_active_h > 0u)
                            ? (raw_dw != ds->guest_active_w || raw_dh != ds->guest_active_h)
                            : ds_phys_res_changed;
                    ds_res_changed = ds_phys_res_changed && ds_guest_res_changed;
                    // Fase 26 B3: si la VA de depth fue escrita como CB0/UAV despues del ultimo Z-write
                    // (ej. 0x505c830000 CB0 en DRAW #0 -> DB en UI DRAW #13), re-limpiar DepthSurface
                    // al iniciar un nuevo pase con escritura Z (`z_write_dc`), evitando depth stale.
                    bool ds_cb_aliased = false;
                    if (z_write_dc) {
                        auto cb_alias_it = cb0_surface_cache_.find(depth_va);
                        if (cb_alias_it != cb0_surface_cache_.end() &&
                            cb_alias_it->second.cb_written &&
                            cb_alias_it->second.cb_write_gen > ds->write_gen) {
                            ds_cb_aliased = true;
                        }
                    }
                    const bool ds_full_init = (!ds->initialized || ds_res_changed || ds_cb_aliased);
                    if (const auto pit = pending_vk_db_clear_.find(depth_va); pit != pending_vk_db_clear_.end()) {
                        eff_db_clear_mask |= pit->second;
                        pending_vk_db_clear_.erase(pit);
                    }
                    VkImageAspectFlags ds_clear_aspect_sel = 0;
                    if (ds_full_init) {
                        ds_clear_aspect_sel = ds_aspect;
                    } else {
                        if ((eff_db_clear_mask & 1u) != 0u) {
                            ds_clear_aspect_sel |= VK_IMAGE_ASPECT_DEPTH_BIT;
                        }
                        if (ds->has_stencil && (eff_db_clear_mask & 2u) != 0u) {
                            ds_clear_aspect_sel |= VK_IMAGE_ASPECT_STENCIL_BIT;
                        }
                    }
                    ds_clear_aspect_sel_outer = ds_clear_aspect_sel;
                    ds_need_clear = (ds_clear_aspect_sel != 0);
                    ds_clear_from_pm4 = (!ds_full_init && ds_need_clear);
                    if (cb0 == nullptr) {
                        draw_w = ds_tw;
                        draw_h = ds_th;
                    } else {
                        draw_w = std::min(draw_w, ds_tw);
                        draw_h = std::min(draw_h, ds_th);
                    }
                } else {
                    ds = nullptr;
                }
            }
            if ((cb0 == nullptr && ds == nullptr) || draw_w == 0u || draw_h == 0u) {
                if (eff_db_clear_mask != 0u && depth_va >= 0x10000ULL) {
                    pending_vk_db_clear_[depth_va] |= eff_db_clear_mask;
                }
                return false;
            }
            if (is_depth_only && ds == nullptr) {
                if (eff_db_clear_mask != 0u && depth_va >= 0x10000ULL) {
                    pending_vk_db_clear_[depth_va] |= eff_db_clear_mask;
                }
                return false;
            }

            if (clear_prep_count > 0u) {
                VkDependencyInfo dep_clr{};
                dep_clr.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                dep_clr.imageMemoryBarrierCount = clear_prep_count;
                dep_clr.pImageMemoryBarriers = clear_prep_barriers.data();
                vkCmdPipelineBarrier2(cmd, &dep_clr);

                VkClearColorValue full_clear{};
                full_clear.float32[0] = frame.cb0_clear_rgba[0];
                full_clear.float32[1] = frame.cb0_clear_rgba[1];
                full_clear.float32[2] = frame.cb0_clear_rgba[2];
                full_clear.float32[3] = frame.cb0_clear_rgba[3];
                const VkClearColorValue zero_clear{{0.0f, 0.0f, 0.0f, 0.0f}};
                const VkImageSubresourceRange full_rng{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
                for (std::uint32_t t = 0; t < att_count; ++t) {
                    if ((att_res_changed[t] || att_uav_alias_clear[t]) && att_surfs[t] != nullptr) {
                        const VkClearColorValue& clr_val = att_uav_alias_clear[t] ? zero_clear : full_clear;
                        vkCmdClearColorImage(
                            cmd,
                            att_surfs[t]->image,
                            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                            &clr_val,
                            1,
                            &full_rng);
                        att_surfs[t]->current_layout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                        if (att_uav_alias_clear[t]) {
                            ++pm4_uav_alias_clears_vk_counter_;
                        }
                    }
                }
            }

            // Fase 25: limpiar Depth/Stencil completo cuando no esta inicializado o cambio resolucion,
            // respetando `db_depth_clear` (default `0.0f` para reversed-Z `ZFUNC=6` `GEQUAL`).
            if (ds != nullptr && ds_need_clear) {
                VkImageMemoryBarrier2 ds_to_clr{};
                ds_to_clr.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                if (ds->current_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                    ds_to_clr.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                    ds_to_clr.srcAccessMask = 0;
                } else if (ds->current_layout == VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
                    ds_to_clr.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                    ds_to_clr.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                } else if (ds->current_layout == VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL) {
                    ds_to_clr.srcStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                    ds_to_clr.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                } else {
                    ds_to_clr.srcStageMask = VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT |
                                             VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT;
                    ds_to_clr.srcAccessMask = VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT;
                }
                ds_to_clr.dstStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                ds_to_clr.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                ds_to_clr.oldLayout = ds->current_layout;
                ds_to_clr.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                ds_to_clr.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                ds_to_clr.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                ds_to_clr.image = ds->image;
                ds_to_clr.subresourceRange = {ds_aspect, 0, 1, 0, 1};
                VkDependencyInfo dep_ds_clr{};
                dep_ds_clr.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                dep_ds_clr.imageMemoryBarrierCount = 1;
                dep_ds_clr.pImageMemoryBarriers = &ds_to_clr;
                vkCmdPipelineBarrier2(cmd, &dep_ds_clr);

                VkClearDepthStencilValue ds_clear_val{};
                ds_clear_val.depth = std::clamp(dc.db_depth_clear, 0.0f, 1.0f);
                ds_clear_val.stencil = dc.db_stencil_clear & 0xFFu;
                const VkImageAspectFlags eff_clear_aspect =
                    (ds_clear_aspect_sel_outer != 0) ? ds_clear_aspect_sel_outer : ds_aspect;
                const VkImageSubresourceRange ds_rng{eff_clear_aspect, 0, 1, 0, 1};
                vkCmdClearDepthStencilImage(
                    cmd,
                    ds->image,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    &ds_clear_val,
                    1,
                    &ds_rng);
                ++pm4_depth_clears_vk_counter_;
                if (ds_clear_from_pm4) {
                    ++pm4_depth_clears_pm4_vk_counter_;
                } else {
                    ++pm4_depth_clears_init_vk_counter_;
                }
                ds->current_layout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                ds->initialized = true;
            }

            if (ds != nullptr) {
                VkImageMemoryBarrier2 ds_to_att{};
                ds_to_att.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                if (ds->current_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                    ds_to_att.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                    ds_to_att.srcAccessMask = 0;
                } else if (ds->current_layout == VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL) {
                    ds_to_att.srcStageMask = VK_PIPELINE_STAGE_2_CLEAR_BIT;
                    ds_to_att.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                } else if (ds->current_layout == VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
                    ds_to_att.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                    ds_to_att.srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                } else {
                    ds_to_att.srcStageMask = VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT |
                                             VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT;
                    ds_to_att.srcAccessMask = VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT;
                }
                ds_to_att.dstStageMask = VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT |
                                         VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT;
                ds_to_att.dstAccessMask = VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_READ_BIT |
                                          VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT;
                ds_to_att.oldLayout = ds->current_layout;
                ds_to_att.newLayout = VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL;
                ds_to_att.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                ds_to_att.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                ds_to_att.image = ds->image;
                ds_to_att.subresourceRange = {ds_aspect, 0, 1, 0, 1};
                VkDependencyInfo dep_ds_att{};
                dep_ds_att.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                dep_ds_att.imageMemoryBarrierCount = 1;
                dep_ds_att.pImageMemoryBarriers = &ds_to_att;
                vkCmdPipelineBarrier2(cmd, &dep_ds_att);
                ds->current_layout = VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL;
            }

            if (barrier_count > 0u) {
                VkDependencyInfo dep_cb0{};
                dep_cb0.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                dep_cb0.imageMemoryBarrierCount = barrier_count;
                dep_cb0.pImageMemoryBarriers = barriers.data();
                vkCmdPipelineBarrier2(cmd, &dep_cb0);
            }

            VkRenderingAttachmentInfo depth_att_info{};
            VkRenderingAttachmentInfo stencil_att_info{};
            if (ds != nullptr) {
                depth_att_info.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO;
                depth_att_info.imageView = ds->ds_view;
                depth_att_info.imageLayout = VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL;
                depth_att_info.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD;
                depth_att_info.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
                depth_att_info.clearValue.depthStencil.depth = std::clamp(dc.db_depth_clear, 0.0f, 1.0f);
                depth_att_info.clearValue.depthStencil.stencil = dc.db_stencil_clear & 0xFFu;
                if (ds->has_stencil) {
                    stencil_att_info = depth_att_info;
                }
            }

            // Fase 26/28/30: sanitizador GPU anti-TDR para `DRAW_INDIRECT` (0x24), `DRAW_INDEX_INDIRECT` (0x25)
            // y `DRAW_INDEX_INDIRECT_MULTI` (0x38). Se ejecuta fuera de `vkCmdBeginRendering` y fuerza
            // `firstInstance=0` (feature deshabilitada).
            bool use_sanitized_draw_indirect = false;
            bool use_sanitized_multi_draw_indirect = false;
            bool draw_ind_probe_zero = false;
            bool use_multi_draw_indirect_count = false;
            bool draw_indirect_from_ssbo = false;
            VkDeviceSize san_draw_dst_off = 0;
            VkDeviceSize san_count_dst_off = 0;
            std::uint32_t san_multi_draw_max_draws = 0;
            auto resolve_indirect_src = [&](std::uint64_t va,
                                            std::uint32_t need_bytes,
                                            VkBuffer& out_buf,
                                            VkDeviceSize& out_size,
                                            VkDeviceSize& out_off,
                                            bool& out_from_ssbo) {
                out_buf = VK_NULL_HANDLE;
                out_size = 0;
                out_off = 0;
                out_from_ssbo = false;
                if (va < 0x10000ULL) {
                    return;
                }
                const std::uint32_t ind_off = resolve_indirect_slot(va, false);
                const bool gds_valid =
                    (ind_off != UINT32_MAX && (ind_off & 3u) == 0 && ind_off + need_bytes <= kRdna2IndirectBytes);
                std::uint64_t gds_gen = 0;
                if (gds_valid) {
                    auto git = rdna2_indirect_va_write_gen_.find(va & ~0xFULL);
                    if (git != rdna2_indirect_va_write_gen_.end()) {
                        gds_gen = git->second;
                    }
                }
                GpuSsboBuffer* ssbo_ind = find_ssbo_containing(va);
                VkDeviceSize ssbo_ind_off = 0;
                bool ssbo_valid = false;
                if (ssbo_ind != nullptr && ssbo_ind->buffer != VK_NULL_HANDLE && ssbo_ind->initialized &&
                    ((ssbo_ind->gpu_written && ssbo_ind->indirect_eligible) ||
                     known_indirect_pages_.count(va >> 12u) > 0u)) {
                    ssbo_ind_off = static_cast<VkDeviceSize>(va - ssbo_ind->base_va);
                    if ((ssbo_ind_off & 3u) == 0 && ssbo_ind_off + need_bytes <= ssbo_ind->size_bytes) {
                        ssbo_valid = true;
                    }
                }
                if (ssbo_valid && (!gds_valid || ssbo_ind->write_gen >= gds_gen)) {
                    ssbo_ind->last_used_frame = frame_counter_;
                    out_buf = ssbo_ind->buffer;
                    out_size = ssbo_ind->size_bytes;
                    out_off = ssbo_ind_off;
                    out_from_ssbo = true;
                } else if (gds_valid) {
                    out_buf = rdna2_indirect_buffer_;
                    out_size = kRdna2IndirectBytes;
                    out_off = static_cast<VkDeviceSize>(ind_off);
                }
            };
            auto update_san_slot = [&](std::uint32_t san_slot,
                                       VkBuffer src_buf,
                                       VkDeviceSize src_size,
                                       VkBuffer dst_buf,
                                       VkDeviceSize dst_size) -> VkDescriptorSet {
                const VkDescriptorSet san_dset = ind_san_desc_sets_[current_frame_][san_slot];
                auto& san_bound = ind_san_bound_state_[current_frame_][san_slot];
                if (san_bound.src_buf != src_buf || san_bound.src_range != src_size ||
                    san_bound.dst_buf != dst_buf) {
                    VkDescriptorBufferInfo san_src{};
                    san_src.buffer = src_buf;
                    san_src.offset = 0;
                    san_src.range = src_size;
                    VkDescriptorBufferInfo san_dst{};
                    san_dst.buffer = dst_buf;
                    san_dst.offset = 0;
                    san_dst.range = dst_size;
                    VkWriteDescriptorSet san_w[2]{};
                    san_w[0].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                    san_w[0].dstSet = san_dset;
                    san_w[0].dstBinding = 0;
                    san_w[0].descriptorCount = 1;
                    san_w[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
                    san_w[0].pBufferInfo = &san_src;
                    san_w[1].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                    san_w[1].dstSet = san_dset;
                    san_w[1].dstBinding = 1;
                    san_w[1].descriptorCount = 1;
                    san_w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
                    san_w[1].pBufferInfo = &san_dst;
                    vkUpdateDescriptorSets(dev, 2, san_w, 0, nullptr);
                    san_bound = IndSanBoundState{src_buf, src_size, dst_buf};
                }
                return san_dset;
            };
            if (dc.is_indirect && dc.is_multi_indirect &&
                idx_cnt > 0u && idx_buf != VK_NULL_HANDLE &&
                dc.indirect_addr >= 0x10000ULL &&
                ind_multi_draw_next_cmd_ < kMaxMultiIndCmdsPerFrame) {
                const bool want_cnt = dc.indirect_count_indirect;
                const bool feats_ok =
                    (!want_cnt || (ctx_ != nullptr && ctx_->draw_indirect_count_enabled())) &&
                    ((dc.indirect_draw_count <= 1u && !want_cnt) ||
                     (ctx_ != nullptr && ctx_->multi_draw_indirect_enabled()));
                const std::uint32_t need_slots = want_cnt ? 2u : 1u;
                const std::uint32_t stride_bytes =
                    (dc.indirect_stride >= 20u && (dc.indirect_stride & 3u) == 0u) ? dc.indirect_stride : 20u;
                const std::uint32_t raw_max_draws = (dc.indirect_draw_count > 0u)
                    ? dc.indirect_draw_count
                    : (want_cnt ? kMaxMultiIndDrawsPerCmd : 0u);
                std::uint32_t eff_max_draws = std::min(raw_max_draws, kMaxMultiIndDrawsPerCmd);
                VkBuffer src_ind_buf = VK_NULL_HANDLE;
                VkDeviceSize src_ind_size = 0;
                VkDeviceSize src_ind_off = 0;
                bool ind_from_ssbo = false;
                VkBuffer src_cnt_buf = VK_NULL_HANDLE;
                VkDeviceSize src_cnt_size = 0;
                VkDeviceSize src_cnt_off = 0;
                bool cnt_from_ssbo = false;
                if (eff_max_draws == 0u) {
                    draw_ind_probe_zero = true;
                } else if (feats_ok &&
                    ind_san_next_slot_ + need_slots <= kMaxIndSanSetsPerFrame) {
                    auto pick_indirect_anchor = [&](std::uint64_t va) -> std::uint64_t {
                        const std::uint64_t page_base = va & ~4095ULL;
                        if (find_ssbo_containing(va) != nullptr) {
                            return va;
                        }
                        auto nit = ssbo_buffer_cache_.lower_bound(page_base);
                        if (nit != ssbo_buffer_cache_.end() && nit->first <= va) {
                            return va;
                        }
                        return page_base;
                    };
                    resolve_indirect_src(
                        dc.indirect_addr, 20u, src_ind_buf, src_ind_size, src_ind_off, ind_from_ssbo);
                    if (src_ind_buf == VK_NULL_HANDLE) {
                        std::uint32_t probe_ind[5]{};
                        std::size_t cp = 0;
                        if (yotei_runtime_copy_guest_buffer_bytes(
                                dc.indirect_addr, 20ULL, reinterpret_cast<std::uint8_t*>(probe_ind), 20u, &cp) ==
                                YoteiStatus::Ok &&
                            cp >= 20u) {
                            const bool sane_multi =
                                (probe_ind[0] > 0u && probe_ind[0] <= 1048576u &&
                                 probe_ind[1] > 0u && probe_ind[1] <= 4096u &&
                                 probe_ind[2] < idx_cnt);
                            if (sane_multi) {
                                const std::uint64_t anchor_va = pick_indirect_anchor(dc.indirect_addr);
                                const std::uint64_t need_bytes = std::min<std::uint64_t>(
                                    static_cast<std::uint64_t>(kMaxSsboSingleBytes),
                                    std::max<std::uint64_t>(
                                        4096ULL,
                                        (dc.indirect_addr - anchor_va) +
                                            static_cast<std::uint64_t>(eff_max_draws) * stride_bytes));
                                GpuSsboBuffer* created = ensure_ssbo_buffer(
                                    cmd,
                                    anchor_va,
                                    need_bytes,
                                    false,
                                    ssbo_staging_cursor,
                                    ssbo_uploaded_any,
                                    ssbo_checked_this_frame,
                                    nullptr);
                                if (created != nullptr && created->buffer != VK_NULL_HANDLE && created->initialized) {
                                    const VkDeviceSize off = static_cast<VkDeviceSize>(dc.indirect_addr - created->base_va);
                                    if ((off & 3u) == 0 && off + 20u <= created->size_bytes) {
                                        src_ind_buf = created->buffer;
                                        src_ind_size = created->size_bytes;
                                        src_ind_off = off;
                                        ind_from_ssbo = true;
                                    }
                                }
                            } else {
                                draw_ind_probe_zero = true;
                            }
                        }
                    }
                    if (want_cnt) {
                        resolve_indirect_src(
                            dc.indirect_count_addr, 4u, src_cnt_buf, src_cnt_size, src_cnt_off, cnt_from_ssbo);
                        if (src_cnt_buf == VK_NULL_HANDLE && dc.indirect_count_addr >= 0x10000ULL &&
                            (dc.indirect_count_addr & 3ULL) == 0ULL) {
                            std::uint32_t probe_cnt = 0;
                            std::size_t cp = 0;
                            if (yotei_runtime_copy_guest_buffer_bytes(
                                    dc.indirect_count_addr,
                                    4ULL,
                                    reinterpret_cast<std::uint8_t*>(&probe_cnt),
                                    4u,
                                    &cp) == YoteiStatus::Ok &&
                                cp >= 4u) {
                                if (probe_cnt > 0u) {
                                    const std::uint64_t anchor_va = pick_indirect_anchor(dc.indirect_count_addr);
                                    const std::uint64_t need_bytes = std::max<std::uint64_t>(
                                        4096ULL, (dc.indirect_count_addr - anchor_va) + 4ULL);
                                    GpuSsboBuffer* created = ensure_ssbo_buffer(
                                        cmd,
                                        anchor_va,
                                        need_bytes,
                                        false,
                                        ssbo_staging_cursor,
                                        ssbo_uploaded_any,
                                        ssbo_checked_this_frame,
                                        nullptr);
                                    if (created != nullptr && created->buffer != VK_NULL_HANDLE &&
                                        created->initialized) {
                                        const VkDeviceSize off =
                                            static_cast<VkDeviceSize>(dc.indirect_count_addr - created->base_va);
                                        if ((off & 3u) == 0 && off + 4u <= created->size_bytes) {
                                            src_cnt_buf = created->buffer;
                                            src_cnt_size = created->size_bytes;
                                            src_cnt_off = off;
                                            cnt_from_ssbo = true;
                                        }
                                    }
                                } else {
                                    draw_ind_probe_zero = true;
                                }
                            }
                        }
                    }
                    if (src_ind_buf != VK_NULL_HANDLE) {
                        const VkDeviceSize avail_bytes =
                            (src_ind_off < src_ind_size) ? (src_ind_size - src_ind_off) : 0ULL;
                        const std::uint32_t fit_draws = (avail_bytes >= 20ULL)
                            ? static_cast<std::uint32_t>(
                                  std::min<VkDeviceSize>(kMaxMultiIndDrawsPerCmd,
                                                         1ULL + (avail_bytes - 20ULL) / stride_bytes))
                            : 0u;
                        eff_max_draws = std::min(eff_max_draws, fit_draws);
                    }
                    if (src_ind_buf != VK_NULL_HANDLE && eff_max_draws > 0u &&
                        (!want_cnt || src_cnt_buf != VK_NULL_HANDLE) &&
                        ensure_indirect_sanitize_pipeline() &&
                        ind_multi_draw_san_pipe_ != VK_NULL_HANDLE &&
                        ind_multi_draw_san_dst_buffer_ != VK_NULL_HANDLE &&
                        (!want_cnt ||
                         (ind_count_san_pipe_ != VK_NULL_HANDLE && ind_count_san_dst_buffer_ != VK_NULL_HANDLE))) {
                        const std::uint32_t multi_cmd_slot = ind_multi_draw_next_cmd_++;
                        const std::uint32_t san_slot = ind_san_next_slot_++;
                        const VkDeviceSize multi_dst_total =
                            static_cast<VkDeviceSize>(kMaxFramesInFlight) *
                            static_cast<VkDeviceSize>(kMaxMultiIndCmdsPerFrame) *
                            static_cast<VkDeviceSize>(kMaxMultiIndDrawsPerCmd) * 20ULL;
                        const VkDescriptorSet san_dset = update_san_slot(
                            san_slot, src_ind_buf, src_ind_size, ind_multi_draw_san_dst_buffer_, multi_dst_total);
                        VkDescriptorSet cnt_dset = VK_NULL_HANDLE;
                        std::uint32_t cnt_dst_dw = 0;
                        if (want_cnt) {
                            const std::uint32_t cnt_slot = ind_san_next_slot_++;
                            const VkDeviceSize cnt_dst_total =
                                static_cast<VkDeviceSize>(kMaxFramesInFlight) *
                                static_cast<VkDeviceSize>(kMaxMultiIndCmdsPerFrame) * 16ULL;
                            cnt_dset = update_san_slot(
                                cnt_slot, src_cnt_buf, src_cnt_size, ind_count_san_dst_buffer_, cnt_dst_total);
                            cnt_dst_dw =
                                (static_cast<std::uint32_t>(current_frame_) * kMaxMultiIndCmdsPerFrame +
                                 multi_cmd_slot) * 4u;
                        }
                        if (ind_san_next_slot_ > ind_san_used_count_[current_frame_]) {
                            ind_san_used_count_[current_frame_] = ind_san_next_slot_;
                        }
                        barrier_2(
                            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                            VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
                            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                            VK_ACCESS_2_SHADER_STORAGE_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT);
                        const std::uint32_t dst_dw =
                            (static_cast<std::uint32_t>(current_frame_) * kMaxMultiIndCmdsPerFrame + multi_cmd_slot) *
                            kMaxMultiIndDrawsPerCmd * 5u;
                        const std::uint32_t stride_dw = stride_bytes / 4u;
                        const std::uint32_t san_pc[5] = {
                            static_cast<std::uint32_t>(src_ind_off / 4ULL),
                            dst_dw,
                            (stride_dw << 16u) | eff_max_draws,
                            std::min(idx_cnt, 262144u),
                            64u,
                        };
                        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ind_multi_draw_san_pipe_);
                        vkCmdBindDescriptorSets(
                            cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ind_san_layout_, 0, 1, &san_dset, 0, nullptr);
                        vkCmdPushConstants(
                            cmd, ind_san_layout_, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(san_pc), san_pc);
                        vkCmdDispatch(cmd, (eff_max_draws + 63u) / 64u, 1u, 1u);
                        if (want_cnt) {
                            const std::uint32_t cnt_pc[5] = {
                                static_cast<std::uint32_t>(src_cnt_off / 4ULL),
                                cnt_dst_dw,
                                eff_max_draws,
                                0u,
                                0u,
                            };
                            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ind_count_san_pipe_);
                            vkCmdBindDescriptorSets(
                                cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ind_san_layout_, 0, 1, &cnt_dset, 0, nullptr);
                            vkCmdPushConstants(
                                cmd, ind_san_layout_, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(cnt_pc), cnt_pc);
                            vkCmdDispatch(cmd, 1u, 1u, 1u);
                        }
                        barrier_2(
                            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                            VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
                            VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
                            VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT);
                        san_draw_dst_off = static_cast<VkDeviceSize>(dst_dw) * 4ULL;
                        san_count_dst_off = static_cast<VkDeviceSize>(cnt_dst_dw) * 4ULL;
                        san_multi_draw_max_draws = eff_max_draws;
                        use_sanitized_multi_draw_indirect = true;
                        use_multi_draw_indirect_count = want_cnt;
                        draw_indirect_from_ssbo = ind_from_ssbo || cnt_from_ssbo;
                    }
                }
            } else if (dc.is_indirect && (!dc.is_indexed || (idx_cnt > 0u && idx_buf != VK_NULL_HANDLE)) &&
                       dc.indirect_addr >= 0x10000ULL) {
                const std::uint32_t need_bytes = dc.is_indexed ? 20u : 16u;
                VkBuffer src_ind_buf = VK_NULL_HANDLE;
                VkDeviceSize src_ind_size = 0;
                VkDeviceSize src_ind_off = 0;
                resolve_indirect_src(
                    dc.indirect_addr, need_bytes, src_ind_buf, src_ind_size, src_ind_off, draw_indirect_from_ssbo);
                // Fase 32 (Bloque C): fallback CPU->SSBO para DrawIndirect / DrawIndexedIndirect (`0x24`/`0x25`)
                // con cotas estrictas de cordura y sin contaminar `known_indirect_pages_`.
                if (src_ind_buf == VK_NULL_HANDLE && (dc.indirect_addr & 3ULL) == 0ULL) {
                    std::uint32_t probe_ind[5]{};
                    std::size_t cp = 0;
                    if (yotei_runtime_copy_guest_buffer_bytes(
                            dc.indirect_addr,
                            static_cast<std::uint64_t>(need_bytes),
                            reinterpret_cast<std::uint8_t*>(probe_ind),
                            need_bytes,
                            &cp) == YoteiStatus::Ok &&
                        cp >= need_bytes) {
                        const bool sane_draw =
                            (probe_ind[0] > 0u && probe_ind[0] <= 1048576u &&
                             probe_ind[1] > 0u && probe_ind[1] <= 4096u &&
                             (!dc.is_indexed || probe_ind[2] < idx_cnt));
                        if (sane_draw) {
                            const std::uint64_t page_base = dc.indirect_addr & ~4095ULL;
                            auto nit = ssbo_buffer_cache_.lower_bound(page_base);
                            const std::uint64_t anchor_va =
                                (find_ssbo_containing(dc.indirect_addr) != nullptr ||
                                 (nit != ssbo_buffer_cache_.end() && nit->first <= dc.indirect_addr))
                                    ? dc.indirect_addr
                                    : page_base;
                            const std::uint64_t alloc_bytes = std::max<std::uint64_t>(
                                4096ULL, (dc.indirect_addr - anchor_va) + static_cast<std::uint64_t>(need_bytes));
                            GpuSsboBuffer* created = ensure_ssbo_buffer(
                                cmd,
                                anchor_va,
                                alloc_bytes,
                                false,
                                ssbo_staging_cursor,
                                ssbo_uploaded_any,
                                ssbo_checked_this_frame,
                                nullptr);
                            if (created != nullptr && created->buffer != VK_NULL_HANDLE && created->initialized) {
                                const VkDeviceSize off = static_cast<VkDeviceSize>(dc.indirect_addr - created->base_va);
                                if ((off & 3u) == 0 && off + need_bytes <= created->size_bytes) {
                                    src_ind_buf = created->buffer;
                                    src_ind_size = created->size_bytes;
                                    src_ind_off = off;
                                    draw_indirect_from_ssbo = true;
                                }
                            }
                        } else {
                            draw_ind_probe_zero = true;
                        }
                    }
                }
                if (src_ind_buf != VK_NULL_HANDLE && ind_san_next_slot_ < kMaxIndSanSetsPerFrame &&
                    ensure_indirect_sanitize_pipeline() && ind_draw_san_pipe_ != VK_NULL_HANDLE &&
                    ind_draw_san_dst_buffer_ != VK_NULL_HANDLE) {
                    const std::uint32_t san_slot = ind_san_next_slot_++;
                    if (ind_san_next_slot_ > ind_san_used_count_[current_frame_]) {
                        ind_san_used_count_[current_frame_] = ind_san_next_slot_;
                    }
                    const VkDeviceSize dst_total =
                        static_cast<VkDeviceSize>(kMaxFramesInFlight) *
                        static_cast<VkDeviceSize>(kMaxIndSanSetsPerFrame) * 32ULL;
                    const VkDescriptorSet san_dset =
                        update_san_slot(san_slot, src_ind_buf, src_ind_size, ind_draw_san_dst_buffer_, dst_total);
                    barrier_2(
                        VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                        VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
                        VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                        VK_ACCESS_2_SHADER_STORAGE_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT);
                    const std::uint32_t dst_dw =
                        (static_cast<std::uint32_t>(current_frame_) * kMaxIndSanSetsPerFrame + san_slot) * 8u;
                    const std::uint32_t san_pc[5] = {
                        static_cast<std::uint32_t>(src_ind_off / 4ULL),
                        dst_dw,
                        dc.is_indexed ? 1u : 0u,
                        dc.is_indexed ? std::min(idx_cnt, 262144u) : 65536u,
                        64u,
                    };
                    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ind_draw_san_pipe_);
                    vkCmdBindDescriptorSets(
                        cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ind_san_layout_, 0, 1, &san_dset, 0, nullptr);
                    vkCmdPushConstants(
                        cmd, ind_san_layout_, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(san_pc), san_pc);
                    vkCmdDispatch(cmd, 1u, 1u, 1u);
                    barrier_2(
                        VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                        VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
                        VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
                        VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT);
                    san_draw_dst_off = static_cast<VkDeviceSize>(dst_dw) * 4ULL;
                    use_sanitized_draw_indirect = true;
                }
            }

            VkRenderingInfo cb0_ri{};
            cb0_ri.sType = VK_STRUCTURE_TYPE_RENDERING_INFO;
            cb0_ri.renderArea = {{0, 0}, {draw_w, draw_h}};
            cb0_ri.layerCount = 1;
            cb0_ri.colorAttachmentCount = att_count;
            cb0_ri.pColorAttachments = (att_count > 0u) ? att_infos.data() : nullptr;
            cb0_ri.pDepthAttachment = (ds != nullptr) ? &depth_att_info : nullptr;
            cb0_ri.pStencilAttachment = (ds != nullptr && ds->has_stencil) ? &stencil_att_info : nullptr;

            vkCmdBeginRendering(cmd, &cb0_ri);
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, dc.pipeline);
            // Fase 25: estados dinamicos de stencil (`DB_STENCILREFMASK` / `DB_STENCILREFMASK_BF`).
            const std::uint32_t sref_f = dc.db_stencil_ref_mask & 0xFFu;
            const std::uint32_t smask_f = (dc.db_stencil_ref_mask >> 8u) & 0xFFu;
            const std::uint32_t swmask_f = (dc.db_stencil_ref_mask >> 16u) & 0xFFu;
            const std::uint32_t sref_b = dc.db_stencil_ref_mask_bf & 0xFFu;
            const std::uint32_t smask_b = (dc.db_stencil_ref_mask_bf >> 8u) & 0xFFu;
            const std::uint32_t swmask_b = (dc.db_stencil_ref_mask_bf >> 16u) & 0xFFu;
            vkCmdSetStencilReference(cmd, VK_STENCIL_FACE_FRONT_BIT, sref_f);
            vkCmdSetStencilCompareMask(cmd, VK_STENCIL_FACE_FRONT_BIT, smask_f);
            vkCmdSetStencilWriteMask(cmd, VK_STENCIL_FACE_FRONT_BIT, swmask_f);
            vkCmdSetStencilReference(cmd, VK_STENCIL_FACE_BACK_BIT, sref_b);
            vkCmdSetStencilCompareMask(cmd, VK_STENCIL_FACE_BACK_BIT, smask_b);
            vkCmdSetStencilWriteMask(cmd, VK_STENCIL_FACE_BACK_BIT, swmask_b);
            const VkDescriptorSet dset = rdna2_desc_sets_[current_frame_][slot_idx];
            if (dset != VK_NULL_HANDLE) {
                vkCmdBindDescriptorSets(
                    cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, overlay_pipeline->layout(), 0, 1, &dset, 0, nullptr);
                ++pm4_descriptor_bind_counter_;
            }
            // Fase 27: aplicar viewport 0 (`PA_CL_VPORT_*`) y scissor reales del draw cuando son
            // finitos y validos, escalando proporcionalmente si la superficie intermedia fue clampada
            // a 1920x1080 y preservando `vport_y_flip` (winding CCW + `-H` en Vulkan 1.3).
            const std::uint32_t ref_raw_w = (cb0 != nullptr && att_raw_w[primary_idx] >= 16u)
                ? att_raw_w[primary_idx]
                : ((dc.db_width >= 16u) ? std::min(dc.db_width, 3840u) : draw_w);
            const std::uint32_t ref_raw_h = (cb0 != nullptr && att_raw_h[primary_idx] >= 16u)
                ? att_raw_h[primary_idx]
                : ((dc.db_height >= 16u) ? std::min(dc.db_height, 2160u) : draw_h);
            const float vp_scale_x = (ref_raw_w > 0u && ref_raw_w != draw_w)
                ? (static_cast<float>(draw_w) / static_cast<float>(ref_raw_w))
                : 1.0f;
            const float vp_scale_y = (ref_raw_h > 0u && ref_raw_h != draw_h)
                ? (static_cast<float>(draw_h) / static_cast<float>(ref_raw_h))
                : 1.0f;
            VkViewport vp = dc.vport_y_flip
                ? VkViewport{0.0f, static_cast<float>(draw_h), static_cast<float>(draw_w), -static_cast<float>(draw_h), 0.0f, 1.0f}
                : VkViewport{0.0f, 0.0f, static_cast<float>(draw_w), static_cast<float>(draw_h), 0.0f, 1.0f};
            if (dc.has_vport) {
                const float vp_w = 2.0f * std::fabs(dc.vport_xscale) * vp_scale_x;
                const float vp_x = (dc.vport_xoffset - std::fabs(dc.vport_xscale)) * vp_scale_x;
                const float vp_h = 2.0f * dc.vport_yscale * vp_scale_y;
                const float vp_y = (dc.vport_yoffset - dc.vport_yscale) * vp_scale_y;
                if (std::isfinite(vp_x) && std::isfinite(vp_y) &&
                    std::isfinite(vp_w) && std::isfinite(vp_h) &&
                    vp_w >= 1.0f && vp_w <= 16384.0f &&
                    std::fabs(vp_h) >= 1.0f && std::fabs(vp_h) <= 16384.0f &&
                    std::fabs(vp_x) <= 16384.0f && std::fabs(vp_y) <= 16384.0f) {
                    vp = VkViewport{vp_x, vp_y, vp_w, vp_h, 0.0f, 1.0f};
                }
            }
            VkRect2D sc{{0, 0}, {draw_w, draw_h}};
            if (dc.has_scissor && dc.scissor_br_x > dc.scissor_tl_x && dc.scissor_br_y > dc.scissor_tl_y) {
                const std::uint32_t s_tl_x = static_cast<std::uint32_t>(std::floor(static_cast<float>(dc.scissor_tl_x) * vp_scale_x));
                const std::uint32_t s_tl_y = static_cast<std::uint32_t>(std::floor(static_cast<float>(dc.scissor_tl_y) * vp_scale_y));
                const std::uint32_t s_br_x = static_cast<std::uint32_t>(std::ceil(static_cast<float>(dc.scissor_br_x) * vp_scale_x));
                const std::uint32_t s_br_y = static_cast<std::uint32_t>(std::ceil(static_cast<float>(dc.scissor_br_y) * vp_scale_y));
                const std::uint32_t sx0 = std::min(s_tl_x, draw_w);
                const std::uint32_t sy0 = std::min(s_tl_y, draw_h);
                const std::uint32_t sx1 = std::min(s_br_x, draw_w);
                const std::uint32_t sy1 = std::min(s_br_y, draw_h);
                if (sx1 > sx0 && sy1 > sy0) {
                    sc = VkRect2D{{static_cast<std::int32_t>(sx0), static_cast<std::int32_t>(sy0)},
                                  {sx1 - sx0, sy1 - sy0}};
                }
            }
            vkCmdSetViewport(cmd, 0, 1, &vp);
            vkCmdSetScissor(cmd, 0, 1, &sc);
            // Fase 21: aplicar constantes dinamicas de blending (`CB_BLEND_RED..ALPHA`).
            vkCmdSetBlendConstants(cmd, dc.blend_constants);
            LiftedPushConstants draw_pc{0.0f, 0.0f, 0.0f, 1.0f};
            if (dc.smem_bytes != nullptr && dc.smem_bytes_len >= 4) {
                draw_pc = LiftedPushConstants{0.0f, 0.0f, 0.0f, 0.0f};
                std::memcpy(&draw_pc, dc.smem_bytes, std::min<std::size_t>(dc.smem_bytes_len, sizeof(draw_pc)));
            }
            vkCmdPushConstants(
                cmd,
                overlay_pipeline->layout(),
                VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT,
                0,
                sizeof(draw_pc),
                &draw_pc);
            // Fase 18: expansion de topologia PM4 `DI_PT_RECTLIST` (0x11): en RDNA2 cada
            // rectangulo se define con 3 vertices; en Vulkan (`TRIANGLE_LIST`) se expande a
            // 6 vertices (2 triangulos) por rectangulo para cubrir todo el quad sin huecos.
            std::uint32_t raw_vcnt = dc.vertex_count;
            if (dc.primitive_type == 0x11u && raw_vcnt >= 3u) {
                raw_vcnt = (raw_vcnt / 3u) * 6u;
            }
            const std::uint32_t vcnt = std::clamp(raw_vcnt, 3u, 65536u);
            const std::uint32_t icnt = std::clamp(dc.instance_count, 1u, 64u);
            const char* draw_exec_path = "direct";
            if (dc.is_indirect) {
                if (dc.is_indexed) {
                    if (idx_cnt > 0u && idx_buf != VK_NULL_HANDLE) {
                        const VkIndexType vk_itype =
                            (dc.index_type == 1u) ? VK_INDEX_TYPE_UINT32 : VK_INDEX_TYPE_UINT16;
                        vkCmdBindIndexBuffer(cmd, idx_buf, idx_off, vk_itype);
                        if (use_sanitized_multi_draw_indirect) {
                            if (use_multi_draw_indirect_count) {
                                vkCmdDrawIndexedIndirectCount(
                                    cmd,
                                    ind_multi_draw_san_dst_buffer_,
                                    san_draw_dst_off,
                                    ind_count_san_dst_buffer_,
                                    san_count_dst_off,
                                    san_multi_draw_max_draws,
                                    20u);
                                draw_exec_path = "ind_multi_cnt_vk";
                            } else {
                                vkCmdDrawIndexedIndirect(
                                    cmd,
                                    ind_multi_draw_san_dst_buffer_,
                                    san_draw_dst_off,
                                    san_multi_draw_max_draws,
                                    20u);
                                draw_exec_path = "ind_multi_vk";
                            }
                            ++pm4_indexed_draw_counter_;
                            ++pm4_draw_indirect_vk_counter_;
                            ++pm4_draw_indirect_multi_vk_counter_;
                            if (draw_indirect_from_ssbo) {
                                ++pm4_draw_indirect_ssbo_counter_;
                            }
                        } else if (use_sanitized_draw_indirect) {
                            vkCmdDrawIndexedIndirect(cmd, ind_draw_san_dst_buffer_, san_draw_dst_off, 1u, 20u);
                            draw_exec_path = "ind_vk";
                            ++pm4_indexed_draw_counter_;
                            ++pm4_draw_indirect_vk_counter_;
                            if (draw_indirect_from_ssbo) {
                                ++pm4_draw_indirect_ssbo_counter_;
                            }
                        } else if (!dc.is_multi_indirect && dc.indirect_args[0] > 0u && dc.indirect_args[2] < idx_cnt) {
                            const std::uint32_t eff_ic =
                                std::min(dc.indirect_args[0], idx_cnt - dc.indirect_args[2]);
                            const std::uint32_t eff_inst = std::clamp(dc.indirect_args[1], 1u, 64u);
                            const std::int32_t vtx_off = static_cast<std::int32_t>(dc.indirect_args[3]);
                            vkCmdDrawIndexed(cmd, eff_ic, eff_inst, dc.indirect_args[2], vtx_off, 0u);
                            draw_exec_path = "ind_cpu";
                            ++pm4_indexed_draw_counter_;
                            ++pm4_draw_indirect_cpu_counter_;
                        } else {
                            draw_exec_path = "ind_miss";
                            ++pm4_draw_indirect_miss_counter_;
                            if (draw_ind_probe_zero) {
                                ++pm4_draw_indirect_miss_zero_counter_;
                            } else {
                                ++pm4_draw_indirect_miss_buf_counter_;
                            }
                        }
                    } else {
                        draw_exec_path = "ind_miss_idx0";
                        ++pm4_draw_indirect_miss_counter_;
                        ++pm4_draw_indirect_miss_idx0_counter_;
                    }
                } else if (use_sanitized_draw_indirect) {
                    vkCmdDrawIndirect(cmd, ind_draw_san_dst_buffer_, san_draw_dst_off, 1u, 16u);
                    draw_exec_path = "ind_vk";
                    ++pm4_draw_indirect_vk_counter_;
                    if (draw_indirect_from_ssbo) {
                        ++pm4_draw_indirect_ssbo_counter_;
                    }
                } else if (dc.indirect_args[0] > 0u) {
                    const std::uint32_t eff_vc = std::clamp(dc.indirect_args[0], 1u, 65536u);
                    const std::uint32_t eff_inst = std::clamp(dc.indirect_args[1], 1u, 64u);
                    const std::uint32_t first_vtx = std::min(dc.indirect_args[2], 1048576u);
                    vkCmdDraw(cmd, eff_vc, eff_inst, first_vtx, 0u);
                    draw_exec_path = "ind_cpu";
                    ++pm4_draw_indirect_cpu_counter_;
                } else {
                    draw_exec_path = "ind_miss";
                    ++pm4_draw_indirect_miss_counter_;
                    if (draw_ind_probe_zero) {
                        ++pm4_draw_indirect_miss_zero_counter_;
                    } else {
                        ++pm4_draw_indirect_miss_buf_counter_;
                    }
                }
            } else if (dc.is_indexed && idx_cnt > 0u && idx_buf != VK_NULL_HANDLE) {
                const VkIndexType vk_itype = (dc.index_type == 1u) ? VK_INDEX_TYPE_UINT32 : VK_INDEX_TYPE_UINT16;
                const std::uint32_t eff_ic = std::min(idx_cnt, std::clamp(dc.vertex_count, 1u, 262144u));
                vkCmdBindIndexBuffer(cmd, idx_buf, idx_off, vk_itype);
                vkCmdDrawIndexed(cmd, eff_ic, icnt, 0u, 0, 0u);
                draw_exec_path = "indexed";
                ++pm4_indexed_draw_counter_;
            } else {
                vkCmdDraw(cmd, vcnt, icnt, 0, 0);
                draw_exec_path = "direct";
            }
            vkCmdEndRendering(cmd);

            for (std::uint32_t t = 0; t < att_count; ++t) {
                Cb0Surface* surf = att_surfs[t];
                if (surf == nullptr) {
                    continue;
                }
                surf->current_layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
                surf->initialized = true;
                surf->gpu_written = true;
                surf->cb_written = true;
                surf->write_gen = ++global_gpu_write_gen_;
                surf->cb_write_gen = surf->write_gen;
                surf->last_writer_role = 1u;
                surf->last_cb_fmt = static_cast<std::uint8_t>((dc.cb_infos[t] >> 2u) & 0x1Fu);
                ++surf->draw_count;
                if (dc.cb_bases[t] >= 0x10000ULL) {
                    surf->active_w = draw_w;
                    surf->active_h = draw_h;
                    surf->guest_active_w = att_raw_w[t];
                    surf->guest_active_h = att_raw_h[t];
                }
            }
            if (ds != nullptr) {
                ds->current_layout = VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL;
                ds->initialized = true;
                ds->active_w = ds_tw;
                ds->active_h = ds_th;
                if (ds_raw_w >= 16u && ds_raw_h >= 16u) {
                    ds->guest_active_w = ds_raw_w;
                    ds->guest_active_h = ds_raw_h;
                }
                // Fase 26 B3: separar write_gen de depth vs stencil para que un pase stencil-only
                // (`z_write_dc == false`, ej. seq=130872 sobre 0x5002870000) no pise `UAV2D`.
                if (ds_need_clear || z_write_dc) {
                    ds->gpu_written = true;
                    ds->write_gen = ++global_gpu_write_gen_;
                }
                if ((ds_need_clear || s_write_dc) && ds->has_stencil) {
                    ds->gpu_written = true;
                    ds->stencil_write_gen = ++global_gpu_write_gen_;
                }
                ++ds->draw_count;
            }
            if (cb0 != nullptr) {
                // Fase 15/17/19/22: priorizar el buffer presentable de `libSceVideoOut` (`preferred_cb0_va`)
                // cuando exista en draws; en caso contrario seleccionar la superficie de maxima resolucion
                // y mayor actividad de composicion (`draw_count`).
                const std::uint64_t cb0_pixels = static_cast<std::uint64_t>(cb0->width) * static_cast<std::uint64_t>(cb0->height);
                const bool is_pref = (frame.preferred_cb0_va != 0 && primary_va == frame.preferred_cb0_va) ||
                                     is_known_videoout_va(primary_va);
                const bool cur_is_pref = (frame.preferred_cb0_va != 0 && last_cb0_rendered_va_ == frame.preferred_cb0_va) ||
                                         is_known_videoout_va(last_cb0_rendered_va_);
                if (is_pref) {
                    last_cb0_rendered_va_ = primary_va;
                    primary_cb0_pixels_ = cb0_pixels;
                    primary_cb0_draws_ = cb0->draw_count;
                } else if (!cur_is_pref &&
                           (last_cb0_rendered_va_ == 0 || cb0_pixels > primary_cb0_pixels_ ||
                            (cb0_pixels == primary_cb0_pixels_ && cb0->draw_count > primary_cb0_draws_))) {
                    last_cb0_rendered_va_ = primary_va;
                    primary_cb0_pixels_ = cb0_pixels;
                    primary_cb0_draws_ = cb0->draw_count;
                } else if (primary_va == last_cb0_rendered_va_) {
                    primary_cb0_draws_ = cb0->draw_count;
                }
            } else {
                ++pm4_depth_only_draw_counter_;
            }
            ++pm4_guest_draw_counter_;
            ++pm4_draw_counter_;

            // Fase 22: mismo `trace_frame_active_` que los draws (draws y dispatches del
            // mismo frame comparten ventana); se conserva el umbral original por contador de draws.
            if (cb0 != nullptr && trace_frame_active_ && pm4_guest_draw_counter_ > trace_after_draw_ &&
                trace_draws_dumped_ < trace_max_draws_) {
                const std::uint64_t didx = trace_draws_dumped_++;
                const bool is_bgra = false;
                std::ostringstream pname, jmeta, tmeta;
                pname << "draw_" << std::setw(3) << std::setfill('0') << didx
                      << "_seq" << dc.trace_seq
                      << "_prim_" << std::hex << primary_va;
                if (primary_idx > 0u) {
                    pname << "_s" << std::dec << primary_idx << std::hex;
                }
                pname << "_ps_" << dc.ps_va << ".png";
                jmeta << "\"kind\":\"draw\",\"idx\":" << didx
                      << ",\"dm\":" << cur_dm
                      << ",\"frame\":" << frame_counter_
                      << ",\"seq\":" << dc.trace_seq
                      << ",\"op_seq\":" << dc.op_seq
                      << ",\"primary_va\":\"0x" << std::hex << primary_va << "\"" << std::dec
                      << ",\"primary_slot\":" << primary_idx
                      << ",\"cb0_va\":\"0x" << std::hex << dc.cb0_addr << "\""
                      << ",\"vs_va\":\"0x" << dc.vs_va << "\""
                      << ",\"ps_va\":\"0x" << dc.ps_va << "\""
                      << ",\"srt_va\":\"0x" << dc.srt_va << "\"" << std::dec
                      << ",\"req_w\":" << req_w << ",\"req_h\":" << req_h
                      << ",\"surf_w\":" << cb0->width << ",\"surf_h\":" << cb0->height
                      << ",\"draw_w\":" << draw_w << ",\"draw_h\":" << draw_h
                      << ",\"prim\":" << dc.primitive_type
                      << ",\"vcnt\":" << vcnt << ",\"icnt\":" << icnt
                      << ",\"is_ind\":" << (dc.is_indirect ? "true" : "false")
                      << ",\"is_multi\":" << (dc.is_multi_indirect ? "true" : "false")
                      << ",\"ind_va\":\"0x" << std::hex << dc.indirect_addr << "\""
                      << ",\"cnt_va\":\"0x" << dc.indirect_count_addr << "\"" << std::dec
                      << ",\"ind_cnt\":" << dc.indirect_draw_count
                      << ",\"ind_stride\":" << dc.indirect_stride
                      << ",\"idx_cnt\":" << idx_cnt
                      << ",\"exec_path\":\"" << draw_exec_path << "\""
                      << ",\"vp\":[" << vp.x << "," << vp.y << "," << vp.width << "," << vp.height << "]"
                      << ",\"has_vp_z\":" << (dc.has_vport_z ? "true" : "false")
                      << ",\"vp_z\":[" << dc.vport_zscale << "," << dc.vport_zoffset << "]"
                      << ",\"clip_cntl\":\"0x" << std::hex << dc.pa_clip_cntl << "\"" << std::dec
                      << ",\"uav_alias_clr\":" << (att_uav_alias_clear[primary_idx] ? "true" : "false")
                      << ",\"ds_clr\":" << (ds_need_clear ? "true" : "false")
                      << ",\"ds_val\":" << dc.db_depth_clear
                      << ",\"clear\":" << (need_clear ? "true" : "false")
                      << ",\"blend\":" << (dc.blend_enable ? "true" : "false")
                      << ",\"blend_ctrl\":\"0x" << std::hex << dc.blend_control << std::dec << "\""
                      << ",\"blend_ctrls\":[";
                for (std::size_t bi = 0; bi < dc.blend_controls.size(); ++bi) {
                    if (bi > 0) jmeta << ",";
                    jmeta << "\"0x" << std::hex << dc.blend_controls[bi] << std::dec << "\"";
                }
                jmeta << "]"
                      << ",\"blend_const\":[" << dc.blend_constants[0] << "," << dc.blend_constants[1]
                      << "," << dc.blend_constants[2] << "," << dc.blend_constants[3] << "]"
                      << ",\"cull\":" << static_cast<int>(dc.cull_mode)
                      << ",\"front_cw\":" << (dc.front_face_cw ? "true" : "false")
                      << ",\"y_flip\":" << (dc.vport_y_flip ? "true" : "false")
                      << ",\"smem_len\":" << dc.smem_bytes_len
                      << ",\"vsh_len\":" << dc.vsharp_bytes_len;
                if (dc.smem_bytes != nullptr && dc.smem_bytes_len >= 4) {
                    const auto* sdw = reinterpret_cast<const std::uint32_t*>(dc.smem_bytes);
                    const std::size_t ndw = std::min<std::size_t>(dc.smem_bytes_len / 4u, 64u);
                    jmeta << ",\"smem\":[";
                    for (std::size_t k = 0; k < ndw; ++k) {
                        if (k > 0) jmeta << ",";
                        jmeta << "\"0x" << std::hex << sdw[k] << std::dec << "\"";
                    }
                    jmeta << "]";
                }
                if (dc.vsharp_bytes != nullptr && dc.vsharp_bytes_len >= 4) {
                    const auto* vdw = reinterpret_cast<const std::uint32_t*>(dc.vsharp_bytes);
                    const std::size_t vndw = std::min<std::size_t>(dc.vsharp_bytes_len / 4u, 16u);
                    jmeta << ",\"vsh\":[";
                    for (std::size_t k = 0; k < vndw; ++k) {
                        if (k > 0) jmeta << ",";
                        jmeta << "\"0x" << std::hex << vdw[k] << std::dec << "\"";
                    }
                    jmeta << "]";
                }
                jmeta << ",\"slots\":[";
                tmeta << "DRAW #" << didx << " dm=" << cur_dm << " f=" << frame_counter_ << " seq=" << dc.trace_seq
                      << " op=" << dc.op_seq
                      << " prim=0x" << std::hex << primary_va << "(s" << std::dec << primary_idx << ")"
                      << " cb0=0x" << std::hex << dc.cb0_addr << std::dec
                      << " (" << req_w << "x" << req_h << " -> " << draw_w << "x" << draw_h << ")"
                      << " vs=0x" << std::hex << dc.vs_va << " ps=0x" << dc.ps_va << std::dec
                      << " prim_ty=" << dc.primitive_type << " v=" << vcnt << " path=" << draw_exec_path
                      << " idx=" << idx_cnt << " ind=0x" << std::hex << dc.indirect_addr << std::dec
                      << " clr=" << (need_clear ? 1 : 0)
                      << " bl=" << (dc.blend_enable ? 1 : 0) << " slots=[";
                for (std::uint32_t t = 0; t < dc.tex_slot_count && t < kMaxSampledTexSlots; ++t) {
                    const auto& si = trace_last_slots_[t];
                    if (t > 0) { jmeta << ","; tmeta << " | "; }
                    jmeta << "{\"t\":" << t << ",\"st\":\"" << si.status
                          << "\",\"addr\":\"0x" << std::hex << si.addr << std::dec
                          << "\",\"cached\":\"0x" << std::hex << si.actual_addr << std::dec
                          << "\",\"gen\":" << si.gen
                          << ",\"w\":" << si.w << ",\"h\":" << si.h
                          << ",\"prod\":\"" << describe_producer(si.addr, dc.trace_seq, dc.op_seq, frame_counter_) << "\"}";
                    tmeta << "t" << t << ":" << si.status << "@0x" << std::hex << si.addr
                          << "(act=0x" << si.actual_addr << ")"
                          << "[" << describe_producer(si.addr, dc.trace_seq, dc.op_seq, frame_counter_) << "]" << std::dec;
                }
                jmeta << "],\"png\":\"" << pname.str() << "\"";
                tmeta << "]";

                enqueue_trace_image(
                    cb0->image, cb0->width, cb0->height, cb0->format,
                    cb0->current_layout,
                    VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
                    VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT,
                    is_bgra, pname.str(), jmeta.str(), tmeta.str());

                for (std::uint32_t t = 0; t < dc.tex_slot_count && t < kMaxSampledTexSlots; ++t) {
                    const auto& si = trace_last_slots_[t];
                    if (!si.can_trace_dump || si.actual_image == VK_NULL_HANDLE ||
                        si.actual_w == 0u || si.actual_h == 0u || si.actual_format == VK_FORMAT_UNDEFINED) {
                        continue;
                    }
                    const std::uint64_t tkey = (static_cast<std::uint64_t>(t) << 56) ^ si.actual_addr ^ (si.gen * 1315423911ULL);
                    if (trace_dumped_tex_keys_.find(tkey) != trace_dumped_tex_keys_.end()) {
                        continue;
                    }
                    trace_dumped_tex_keys_[tkey] = didx;
                    std::ostringstream tpname, tjmeta, ttmeta;
                    tpname << "tex_s" << t << "_0x" << std::hex << si.actual_addr
                           << "_g" << std::dec << (si.gen & 0xFFFFULL)
                           << "_d" << didx << ".png";
                    tjmeta << "\"kind\":\"tex\",\"draw_idx\":" << didx
                           << ",\"slot\":" << t
                           << ",\"status\":\"" << si.status << "\""
                           << ",\"req_addr\":\"0x" << std::hex << si.addr << "\""
                           << ",\"actual_addr\":\"0x" << si.actual_addr << "\"" << std::dec
                           << ",\"gen\":" << si.gen
                           << ",\"w\":" << si.actual_w << ",\"h\":" << si.actual_h
                           << ",\"png\":\"" << tpname.str() << "\"";
                    ttmeta << "  TEX slot=" << t << " (" << si.status
                           << ") req=0x" << std::hex << si.addr
                           << " actual=0x" << si.actual_addr << std::dec
                           << " gen=" << si.gen;
                    enqueue_trace_image(
                        si.actual_image, si.actual_w, si.actual_h, si.actual_format,
                        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                        VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
                        VK_ACCESS_2_SHADER_SAMPLED_READ_BIT,
                        false, tpname.str(), tjmeta.str(), ttmeta.str());
                }
            }
            if (bound_ssbo_vas != nullptr && dc.ssbo_write_mask != 0u) {
                bool wrote_any_ssbo = false;
                for (std::uint32_t k = 0; k < kMaxSsboSlots; ++k) {
                    if (((dc.ssbo_write_mask >> k) & 1u) == 0u || (*bound_ssbo_vas)[k] == 0u) {
                        continue;
                    }
                    auto sit = ssbo_buffer_cache_.find((*bound_ssbo_vas)[k]);
                    if (sit != ssbo_buffer_cache_.end()) {
                        sit->second.gpu_written = true;
                        sit->second.indirect_eligible = true;
                        sit->second.write_gen = ++global_gpu_write_gen_;
                        sit->second.last_used_frame = frame_counter_;
                        wrote_any_ssbo = true;
                    }
                }
                if (wrote_any_ssbo && out_wrote_ssbo != nullptr) {
                    *out_wrote_ssbo = true;
                }
            }
            return true;
        };

        // Fase 23 (Bloque 2): mezcla cronologica `draw <-> dispatch <-> gds` por `op_seq` sin
        // asignaciones en el frame, con barreras `synchronization2` perezosas CS->CS, CS->GFX y GFX->CS.
        const bool can_exec_disp = (overlay_pipeline != nullptr && overlay_pipeline->is_compute_initialized());
        bool cs_writes_pending_cs = false;
        bool cs_writes_pending_gfx = false;
        bool gfx_reads_shared_pending = false;
        bool gfx_ssbo_writes_pending = false;

        if (!has_batch_dispatches && frame.execute_pm4_compute && can_exec_disp) {
            const std::uint32_t gx = (frame.pm4_dispatch_groups_x > 0) ? std::min(frame.pm4_dispatch_groups_x, 64u) : 1u;
            const std::uint32_t gy = (frame.pm4_dispatch_groups_y > 0) ? std::min(frame.pm4_dispatch_groups_y, 64u) : 1u;
            const std::uint32_t gz = (frame.pm4_dispatch_groups_z > 0) ? std::min(frame.pm4_dispatch_groups_z, 8u) : 1u;
            const bool using_guest_cs = (frame.pm4_guest_cs_pipeline != VK_NULL_HANDLE);
            VkPipeline active_cs = using_guest_cs ? frame.pm4_guest_cs_pipeline : overlay_pipeline->compute_handle();
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, active_cs);
            const VkDescriptorSet dset = rdna2_desc_sets_[current_frame_][0];
            if (dset != VK_NULL_HANDLE) {
                vkCmdBindDescriptorSets(
                    cmd, VK_PIPELINE_BIND_POINT_COMPUTE, overlay_pipeline->compute_layout(), 0, 1, &dset, 0, nullptr);
                ++pm4_descriptor_bind_counter_;
            }
            LiftedPushConstants cs_pc{1.0f, static_cast<float>(gx), static_cast<float>(gy), static_cast<float>(gz)};
            if (using_guest_cs && frame.pm4_smem_bytes != nullptr && frame.pm4_smem_bytes_len >= 4) {
                cs_pc = LiftedPushConstants{0.0f, 0.0f, 0.0f, 0.0f};
                std::memcpy(&cs_pc, frame.pm4_smem_bytes, std::min<std::size_t>(frame.pm4_smem_bytes_len, sizeof(cs_pc)));
            }
            vkCmdPushConstants(
                cmd, overlay_pipeline->compute_layout(), VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(cs_pc), &cs_pc);
            vkCmdDispatch(cmd, gx, gy, gz);
            ++pm4_dispatch_counter_;
            if (using_guest_cs) {
                ++pm4_guest_dispatch_counter_;
            }
            cs_writes_pending_cs = true;
            cs_writes_pending_gfx = true;
        }

        const std::size_t disp_limit = (has_batch_dispatches && can_exec_disp) ? n_disp : 0u;
        const std::size_t draw_limit = has_batch_draws ? n_draw : 0u;
        std::size_t di = 0u;
        std::size_t ri = 0u;
        while (di < disp_limit || ri < draw_limit) {
            bool take_disp = false;
            if (di < disp_limit && ri < draw_limit) {
                const std::uint64_t d_seq = frame.pm4_dispatches[di].op_seq;
                const std::uint64_t r_seq = frame.pm4_draws[ri].op_seq;
                // Si cualquiera carece de `op_seq` (llamador legado), preservar orden `disp -> draw`.
                take_disp = (d_seq == 0u || r_seq == 0u) ? true : (d_seq <= r_seq);
            } else {
                take_disp = (di < disp_limit);
            }

            if (take_disp) {
                const std::uint64_t d_op_seq = frame.pm4_dispatches[di].op_seq;
                flush_gds_until((d_op_seq == 0u) ? UINT64_MAX : d_op_seq);
                if (cs_writes_pending_cs || gfx_reads_shared_pending || gfx_ssbo_writes_pending) {
                    VkMemoryBarrier2 to_cs{};
                    to_cs.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
                    if (cs_writes_pending_cs) {
                        to_cs.srcStageMask |= VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                        to_cs.srcAccessMask |= VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
                    }
                    if (gfx_reads_shared_pending) {
                        to_cs.srcStageMask |= VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                              VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT |
                                              VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT |
                                              VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT |
                                              VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                        to_cs.srcAccessMask |= VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT |
                                               VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT;
                    }
                    if (gfx_ssbo_writes_pending) {
                        to_cs.srcStageMask |= VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                              VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                        to_cs.srcAccessMask |= VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
                    }
                    to_cs.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                         VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT;
                    to_cs.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                                          VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                                          VK_ACCESS_2_SHADER_SAMPLED_READ_BIT |
                                          VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT;
                    VkDependencyInfo dep_cs{};
                    dep_cs.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                    dep_cs.memoryBarrierCount = 1;
                    dep_cs.pMemoryBarriers = &to_cs;
                    vkCmdPipelineBarrier2(cmd, &dep_cs);
                    cs_writes_pending_cs = false;
                    gfx_reads_shared_pending = false;
                    gfx_ssbo_writes_pending = false;
                }
                if (exec_disp(di)) {
                    cs_writes_pending_cs = true;
                    cs_writes_pending_gfx = true;
                }
                ++di;
            } else {
                const std::uint64_t r_op_seq = frame.pm4_draws[ri].op_seq;
                flush_gds_until((r_op_seq == 0u) ? UINT64_MAX : r_op_seq);
                if (cs_writes_pending_gfx || gfx_ssbo_writes_pending) {
                    VkMemoryBarrier2 to_gfx{};
                    to_gfx.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
                    if (cs_writes_pending_gfx) {
                        to_gfx.srcStageMask |= VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                        to_gfx.srcAccessMask |= VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
                    }
                    if (gfx_ssbo_writes_pending) {
                        to_gfx.srcStageMask |= VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                               VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                        to_gfx.srcAccessMask |= VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
                    }
                    to_gfx.dstStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                          VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT |
                                          VK_PIPELINE_STAGE_2_INDEX_INPUT_BIT |
                                          VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT |
                                          VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                          VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                    to_gfx.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                                           VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                                           VK_ACCESS_2_SHADER_SAMPLED_READ_BIT |
                                           VK_ACCESS_2_INDEX_READ_BIT |
                                           VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT |
                                           VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT |
                                           VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
                    VkDependencyInfo dep_gfx{};
                    dep_gfx.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                    dep_gfx.memoryBarrierCount = 1;
                    dep_gfx.pMemoryBarriers = &to_gfx;
                    vkCmdPipelineBarrier2(cmd, &dep_gfx);
                    cs_writes_pending_gfx = false;
                    gfx_ssbo_writes_pending = false;
                }
                bool draw_wrote_ssbo = false;
                if (execute_guest_draw_on_cb0(
                        frame.pm4_draws[ri],
                        draw_slots[ri],
                        draw_index_vk_bufs[ri],
                        draw_index_offsets[ri],
                        draw_index_counts[ri],
                        &draw_ssbo_vas[ri],
                        &draw_wrote_ssbo)) {
                    gfx_reads_shared_pending = true;
                    if (draw_wrote_ssbo) {
                        gfx_ssbo_writes_pending = true;
                    }
                }
                ++ri;
            }
        }
        flush_gds_until(UINT64_MAX);
        if (ssbo_staging_cursor > flushed_ssbo_staging_cursor &&
            rdna2_ssbo_staging_allocs_[current_frame_] != nullptr) {
            vmaFlushAllocation(
                ctx_->allocator_handle(),
                rdna2_ssbo_staging_allocs_[current_frame_],
                0,
                aligned_flush_size(ssbo_staging_cursor, kRdna2SsboStagingBytes));
            flushed_ssbo_staging_cursor = ssbo_staging_cursor;
        }
        // Fase 23 (Bloque 2): si el ultimo evento del lote fue un dispatch, garantizar visibilidad
        // CS->GFX tanto para el fallback `single` como para Ruta 2 (`draw_lifted_overlay`).
        if (cs_writes_pending_gfx) {
            VkMemoryBarrier2 cs_to_gfx{};
            cs_to_gfx.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
            cs_to_gfx.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
            cs_to_gfx.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
            cs_to_gfx.dstStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                     VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT |
                                     VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
            cs_to_gfx.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                                      VK_ACCESS_2_SHADER_SAMPLED_READ_BIT |
                                      VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT |
                                      VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
            VkDependencyInfo dep_gfx{};
            dep_gfx.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_gfx.memoryBarrierCount = 1;
            dep_gfx.pMemoryBarriers = &cs_to_gfx;
            vkCmdPipelineBarrier2(cmd, &dep_gfx);
            cs_writes_pending_gfx = false;
        }

        if (!has_batch_draws && frame.execute_pm4_draw && frame.pm4_guest_gfx_pipeline != VK_NULL_HANDLE && frame.pm4_cb0_addr != 0) {
            GuestFramePresentData::GuestDrawCmd single{};
            single.pipeline = frame.pm4_guest_gfx_pipeline;
            single.cb0_addr = frame.pm4_cb0_addr;
            single.cb0_width = frame.pm4_cb0_width;
            single.cb0_height = frame.pm4_cb0_height;
            single.vertex_count = frame.pm4_draw_vertex_count;
            single.instance_count = frame.pm4_draw_instance_count;
            single.cb_vk_formats[0] = VK_FORMAT_R8G8B8A8_UNORM;
            single.clear_before = false;
            execute_guest_draw_on_cb0(single, 0u, VK_NULL_HANDLE, 0u, 0u);
        }
    }

    VkPipelineStageFlags2 wait_stage = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
    VkPipelineStageFlags2 signal_stage = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;

    if (!do_present) {
        // Fase 27: lote PM4 offscreen sin blit ni presentacion al swapchain.
    } else if (can_blit) {
        // Ruta 1 (Fase 9): subida de framebuffer invitado RGBA8 por staging VMA y blit lineal al swapchain.
        UploadSlot& slot = upload_slots_[current_frame_];
        const std::size_t bytes = static_cast<std::size_t>(frame.width) * static_cast<std::size_t>(frame.height) * 4u;
        std::memcpy(slot.staging_mapped, frame.rgba_pixels, bytes);
        // VK_WHOLE_SIZE evita cualquier warning de validacion por alineacion `nonCoherentAtomSize`.
        vmaFlushAllocation(ctx_->allocator_handle(), slot.staging_alloc, 0, VK_WHOLE_SIZE);

        VkImageMemoryBarrier2 upload_to_dst{};
        upload_to_dst.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        upload_to_dst.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
        upload_to_dst.srcAccessMask = 0;
        upload_to_dst.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
        upload_to_dst.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
        upload_to_dst.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        upload_to_dst.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        upload_to_dst.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        upload_to_dst.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        upload_to_dst.image = slot.image;
        upload_to_dst.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

        VkDependencyInfo dep1{};
        dep1.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dep1.imageMemoryBarrierCount = 1;
        dep1.pImageMemoryBarriers = &upload_to_dst;
        vkCmdPipelineBarrier2(cmd, &dep1);

        VkBufferImageCopy region{};
        region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        region.imageExtent = {frame.width, frame.height, 1};
        vkCmdCopyBufferToImage(cmd, slot.staging_buffer, slot.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &region);

        VkImageMemoryBarrier2 prep_blit[2]{};
        // Imagen de origen: TRANSFER_DST -> TRANSFER_SRC.
        prep_blit[0].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        prep_blit[0].srcStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
        prep_blit[0].srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
        prep_blit[0].dstStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
        prep_blit[0].dstAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
        prep_blit[0].oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        prep_blit[0].newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
        prep_blit[0].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        prep_blit[0].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        prep_blit[0].image = slot.image;
        prep_blit[0].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        // Imagen del swapchain: UNDEFINED -> TRANSFER_DST.
        prep_blit[1].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        prep_blit[1].srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
        prep_blit[1].srcAccessMask = 0;
        prep_blit[1].dstStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
        prep_blit[1].dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
        prep_blit[1].oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        prep_blit[1].newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        prep_blit[1].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        prep_blit[1].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        prep_blit[1].image = images_[image_index];
        prep_blit[1].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

        VkDependencyInfo dep2{};
        dep2.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dep2.imageMemoryBarrierCount = 2;
        dep2.pImageMemoryBarriers = prep_blit;
        vkCmdPipelineBarrier2(cmd, &dep2);

        VkImageBlit blit{};
        blit.srcSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        blit.srcOffsets[0] = {0, 0, 0};
        blit.srcOffsets[1] = {static_cast<std::int32_t>(frame.width), static_cast<std::int32_t>(frame.height), 1};
        blit.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        blit.dstOffsets[0] = {0, 0, 0};
        blit.dstOffsets[1] = {static_cast<std::int32_t>(extent_.width), static_cast<std::int32_t>(extent_.height), 1};
        vkCmdBlitImage(
            cmd,
            slot.image,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            images_[image_index],
            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            1,
            &blit,
            VK_FILTER_LINEAR);

        VkImageMemoryBarrier2 to_present{};
        to_present.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        to_present.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
        to_present.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
        to_present.dstStageMask = VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT;
        to_present.dstAccessMask = 0;
        to_present.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        to_present.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        to_present.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_present.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_present.image = images_[image_index];
        to_present.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

        VkDependencyInfo dep_present{};
        dep_present.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dep_present.imageMemoryBarrierCount = 1;
        dep_present.pImageMemoryBarriers = &to_present;
        vkCmdPipelineBarrier2(cmd, &dep_present);

        wait_stage = VK_PIPELINE_STAGE_2_BLIT_BIT;
        signal_stage = VK_PIPELINE_STAGE_2_BLIT_BIT;
        ++guest_blit_counter_;
    } else if (frame.present_cb0_surface && supports_transfer_dst_ && [&]() -> bool {
                   auto ok_surf = [&](std::uint64_t va) -> bool {
                       if (va == 0) {
                           return false;
                       }
                       auto it = cb0_surface_cache_.find(va);
                       return it != cb0_surface_cache_.end() && it->second.image != VK_NULL_HANDLE &&
                              !it->second.is_3d && (it->second.initialized || it->second.gpu_written) &&
                              it->second.current_layout != VK_IMAGE_LAYOUT_UNDEFINED;
                   };
                   return ok_surf(frame.flip_fb_va) || ok_surf(last_presented_cb0_va_) ||
                          ok_surf(frame.preferred_cb0_va) || ok_surf(last_cb0_rendered_va_);
               }()) {
        // Ruta 1B (Fase 14/19/26/27): priorizar el buffer exacto de `IT_NOP "FLIP"` / `libSceVideoOut`
        // y sostener el ultimo buffer presentado completo ante ticks sin nuevo flip.
        auto is_valid_present_cb0 = [&](std::uint64_t va) -> bool {
            if (va == 0) {
                return false;
            }
            auto it = cb0_surface_cache_.find(va);
            return it != cb0_surface_cache_.end() && it->second.image != VK_NULL_HANDLE &&
                   !it->second.is_3d && (it->second.initialized || it->second.gpu_written) &&
                   it->second.current_layout != VK_IMAGE_LAYOUT_UNDEFINED;
        };
        const std::uint64_t present_va =
            is_valid_present_cb0(frame.flip_fb_va) ? frame.flip_fb_va
            : (is_valid_present_cb0(last_presented_cb0_va_) ? last_presented_cb0_va_
               : (is_valid_present_cb0(frame.preferred_cb0_va) ? frame.preferred_cb0_va
                  : last_cb0_rendered_va_));
        last_presented_cb0_va_ = present_va;
        Cb0Surface& cb0 = cb0_surface_cache_.at(present_va);
        cb0.last_used_frame = frame_counter_;
        VkImageMemoryBarrier2 prep_cb0_blit[2]{};
        prep_cb0_blit[0].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        if (cb0.current_layout == VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL) {
            prep_cb0_blit[0].srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
            prep_cb0_blit[0].srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
        } else if (cb0.current_layout == VK_IMAGE_LAYOUT_GENERAL) {
            prep_cb0_blit[0].srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
            prep_cb0_blit[0].srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT;
        } else if (cb0.current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
            prep_cb0_blit[0].srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
            prep_cb0_blit[0].srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
        } else if (cb0.current_layout == VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
            prep_cb0_blit[0].srcStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                            VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
            prep_cb0_blit[0].srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
        } else {
            prep_cb0_blit[0].srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
            prep_cb0_blit[0].srcAccessMask = 0;
        }
        prep_cb0_blit[0].dstStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
        prep_cb0_blit[0].dstAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
        prep_cb0_blit[0].oldLayout = cb0.current_layout;
        prep_cb0_blit[0].newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
        prep_cb0_blit[0].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        prep_cb0_blit[0].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        prep_cb0_blit[0].image = cb0.image;
        prep_cb0_blit[0].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

        prep_cb0_blit[1].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        prep_cb0_blit[1].srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
        prep_cb0_blit[1].srcAccessMask = 0;
        prep_cb0_blit[1].dstStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
        prep_cb0_blit[1].dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
        prep_cb0_blit[1].oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        prep_cb0_blit[1].newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        prep_cb0_blit[1].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        prep_cb0_blit[1].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        prep_cb0_blit[1].image = images_[image_index];
        prep_cb0_blit[1].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

        VkDependencyInfo dep_cb0_blit{};
        dep_cb0_blit.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dep_cb0_blit.imageMemoryBarrierCount = 2;
        dep_cb0_blit.pImageMemoryBarriers = prep_cb0_blit;
        vkCmdPipelineBarrier2(cmd, &dep_cb0_blit);

        VkImageBlit blit{};
        blit.srcSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        blit.srcOffsets[0] = {0, 0, 0};
        const std::uint32_t pres_w = (cb0.active_w > 0u) ? std::min(cb0.active_w, cb0.width) : cb0.width;
        const std::uint32_t pres_h = (cb0.active_h > 0u) ? std::min(cb0.active_h, cb0.height) : cb0.height;
        blit.srcOffsets[1] = {static_cast<std::int32_t>(pres_w), static_cast<std::int32_t>(pres_h), 1};
        blit.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        blit.dstOffsets[0] = {0, 0, 0};
        blit.dstOffsets[1] = {static_cast<std::int32_t>(extent_.width), static_cast<std::int32_t>(extent_.height), 1};
        vkCmdBlitImage(
            cmd,
            cb0.image,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            images_[image_index],
            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            1,
            &blit,
            VK_FILTER_LINEAR);
        cb0.current_layout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;

        VkImageMemoryBarrier2 to_present{};
        to_present.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        to_present.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
        to_present.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
        to_present.dstStageMask = VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT;
        to_present.dstAccessMask = 0;
        to_present.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        to_present.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        to_present.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_present.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_present.image = images_[image_index];
        to_present.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

        VkDependencyInfo dep_present{};
        dep_present.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dep_present.imageMemoryBarrierCount = 1;
        dep_present.pImageMemoryBarriers = &to_present;
        vkCmdPipelineBarrier2(cmd, &dep_present);

        wait_stage = VK_PIPELINE_STAGE_2_BLIT_BIT;
        signal_stage = VK_PIPELINE_STAGE_2_BLIT_BIT;
        ++cb0_blit_counter_;
    } else {
        // Ruta 2: Dynamic Rendering con el color PM4 / estado vivo cuando el FB aun esta en negro/ceros.
        VkImageMemoryBarrier2 to_color{};
        to_color.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        to_color.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
        to_color.srcAccessMask = 0;
        to_color.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
        to_color.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
        to_color.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        to_color.newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
        to_color.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_color.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_color.image = images_[image_index];
        to_color.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

        VkDependencyInfo dep_to_color{};
        dep_to_color.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dep_to_color.imageMemoryBarrierCount = 1;
        dep_to_color.pImageMemoryBarriers = &to_color;
        vkCmdPipelineBarrier2(cmd, &dep_to_color);

        VkRenderingAttachmentInfo color_att{};
        color_att.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO;
        color_att.imageView = image_views_[image_index];
        color_att.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
        color_att.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
        color_att.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
        color_att.clearValue.color.float32[0] = frame.clear_rgba[0];
        color_att.clearValue.color.float32[1] = frame.clear_rgba[1];
        color_att.clearValue.color.float32[2] = frame.clear_rgba[2];
        color_att.clearValue.color.float32[3] = frame.clear_rgba[3];

        VkRenderingInfo rendering_info{};
        rendering_info.sType = VK_STRUCTURE_TYPE_RENDERING_INFO;
        rendering_info.renderArea = {{0, 0}, extent_};
        rendering_info.layerCount = 1;
        rendering_info.colorAttachmentCount = 1;
        rendering_info.pColorAttachments = &color_att;

        vkCmdBeginRendering(cmd, &rendering_info);
        if (frame.draw_lifted_overlay && overlay_pipeline != nullptr && overlay_pipeline->is_initialized()) {
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, overlay_pipeline->handle());
            if (have_rdna2_set && rdna2_desc_sets_[current_frame_][0] != VK_NULL_HANDLE) {
                vkCmdBindDescriptorSets(
                    cmd,
                    VK_PIPELINE_BIND_POINT_GRAPHICS,
                    overlay_pipeline->layout(),
                    0,
                    1,
                    &rdna2_desc_sets_[current_frame_][0],
                    0,
                    nullptr);
                if (frame.execute_pm4_draw) {
                    ++pm4_descriptor_bind_counter_;
                }
            }
            VkViewport viewport{0.0f, 0.0f, static_cast<float>(extent_.width), static_cast<float>(extent_.height), 0.0f, 1.0f};
            VkRect2D scissor{{0, 0}, extent_};
            vkCmdSetViewport(cmd, 0, 1, &viewport);
            vkCmdSetScissor(cmd, 0, 1, &scissor);
            const float pulse = 0.5f + 0.5f * std::sin(static_cast<float>(frame_counter_) * 0.08f);
            const float aspect = (extent_.height > 0)
                ? (static_cast<float>(extent_.width) / static_cast<float>(extent_.height))
                : 1.0f;
            LiftedPushConstants pc{};
            pc.pulse = pulse;
            pc.scale_x = (aspect > 1.0f) ? (1.0f / aspect) : 1.0f;
            pc.offset_x = 0.0f;
            pc.scale_y = 1.0f;
            vkCmdPushConstants(
                cmd,
                overlay_pipeline->layout(),
                VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT,
                0,
                sizeof(LiftedPushConstants),
                &pc);
            vkCmdDraw(cmd, 3, 1, 0, 0);
            if (frame.execute_pm4_draw) {
                ++pm4_draw_counter_;
            }
        }
        vkCmdEndRendering(cmd);

        VkImageMemoryBarrier2 to_present{};
        to_present.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        to_present.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
        to_present.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
        to_present.dstStageMask = VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT;
        to_present.dstAccessMask = 0;
        to_present.oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
        to_present.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        to_present.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_present.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        to_present.image = images_[image_index];
        to_present.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

        VkDependencyInfo dep_to_present{};
        dep_to_present.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dep_to_present.imageMemoryBarrierCount = 1;
        dep_to_present.pImageMemoryBarriers = &to_present;
        vkCmdPipelineBarrier2(cmd, &dep_to_present);
    }

    if (vkEndCommandBuffer(cmd) != VK_SUCCESS) {
        last_error_ = "vkEndCommandBuffer fallo";
        return false;
    }

    VkSemaphoreSubmitInfo wait_sem{};
    wait_sem.sType = VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO;
    wait_sem.semaphore = image_available_semaphores_[current_frame_];
    wait_sem.stageMask = wait_stage;

    VkCommandBufferSubmitInfo cmd_info{};
    cmd_info.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO;
    cmd_info.commandBuffer = cmd;

    VkSemaphoreSubmitInfo signal_sem{};
    signal_sem.sType = VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO;
    if (do_present) {
        signal_sem.semaphore = render_finished_semaphores_[image_index];
        signal_sem.stageMask = signal_stage;
    }

    VkSubmitInfo2 submit_info{};
    submit_info.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO_2;
    submit_info.waitSemaphoreInfoCount = do_present ? 1u : 0u;
    submit_info.pWaitSemaphoreInfos = do_present ? &wait_sem : nullptr;
    submit_info.commandBufferInfoCount = 1;
    submit_info.pCommandBufferInfos = &cmd_info;
    submit_info.signalSemaphoreInfoCount = do_present ? 1u : 0u;
    submit_info.pSignalSemaphoreInfos = do_present ? &signal_sem : nullptr;

    if (vkQueueSubmit2(ctx_->graphics_queue(), 1, &submit_info, frame_fence) != VK_SUCCESS) {
        for (auto& item : trace_pending) {
            if (item.staging != VK_NULL_HANDLE) {
                vmaDestroyBuffer(ctx_->allocator_handle(), item.staging, item.alloc);
            }
        }
        last_error_ = "vkQueueSubmit2 fallo";
        return false;
    }

    // Fase 22: volcado unico por frame de los metadatos bufferizados (1 apertura por archivo y por
    // frame, en vez de 2 por linea). En modo `meta-only` (`YOTEI_TRACE_MAX_DRAWS=0` /
    // `YOTEI_TRACE_MAX_DISPS=0`) es la unica escritura de traza: sin readbacks ni `wait_idle()`.
    if (trace_meta_active_ && !(trace_meta_jbuf.empty() && trace_meta_tbuf.empty())) {
        std::ofstream mjf(trace_dir_ + "\\trace.jsonl", std::ios::app);
        if (mjf.is_open()) {
            mjf << trace_meta_jbuf;
        }
        std::ofstream mtf(trace_dir_ + "\\trace.txt", std::ios::app);
        if (mtf.is_open()) {
            mtf << trace_meta_tbuf;
        }
    }
    trace_meta_jbuf.clear();
    trace_meta_tbuf.clear();
    // Al cerrarse la ventana de traza se vuelca UNA vez la tabla de productores (RAM, desde el
    // frame 1): permite distinguir una VA nunca escrita por draws/dispatches en la corrida de una
    // escrita antes de la ventana. Sin lectura de imagen ni `wait_idle()`.
    if (trace_dump_producers_) {
        trace_dump_producers_ = false;
        dump_trace_producers();
    }

    if (!trace_pending.empty()) {
        ctx_->wait_idle();
        std::ofstream jf(trace_dir_ + "\\trace.jsonl", std::ios::app);
        std::ofstream tf(trace_dir_ + "\\trace.txt", std::ios::app);
        for (auto& item : trace_pending) {
            if (item.staging == VK_NULL_HANDLE || item.mapped == nullptr) {
                continue;
            }
            vmaInvalidateAllocation(ctx_->allocator_handle(), item.alloc, 0, VK_WHOLE_SIZE);
            const auto* src = static_cast<const std::uint8_t*>(item.mapped);
            const std::uint32_t bpp = vk_format_bytes_per_pixel(item.src_format);
            const bool already_srgb = (item.src_format == VK_FORMAT_B8G8R8A8_SRGB);
            const std::size_t np = static_cast<std::size_t>(item.width) * item.height;
            double sr = 0, sg = 0, sb = 0, sa = 0;
            std::uint64_t nzr = 0, nzg = 0, nzb = 0, nza = 0;
            std::uint64_t lin_nz = 0;
            std::uint8_t minv[4] = {255, 255, 255, 255};
            std::uint8_t maxv[4] = {0, 0, 0, 0};
            float min_lin[3] = {std::numeric_limits<float>::max(), std::numeric_limits<float>::max(), std::numeric_limits<float>::max()};
            float max_lin[3] = {-std::numeric_limits<float>::max(), -std::numeric_limits<float>::max(), -std::numeric_limits<float>::max()};
            bool any_finite[3] = {false, false, false};
            std::unordered_map<std::uint32_t, std::uint32_t> uniq;
            const std::size_t stride = (np > 65536u) ? (np / 65536u) : 1u;
            std::uint64_t sampled = 0;
            const bool swap_rb = item.is_bgra && bpp == 4u &&
                                 item.src_format != VK_FORMAT_B8G8R8A8_UNORM &&
                                 item.src_format != VK_FORMAT_B8G8R8A8_SRGB;
            for (std::size_t i = 0; i < np; i += stride) {
                std::uint8_t r = 0, g = 0, b = 0, a = 255;
                if (already_srgb) {
                    r = src[i * bpp + 2u];
                    g = src[i * bpp + 1u];
                    b = src[i * bpp + 0u];
                    a = src[i * bpp + 3u];
                    if (r != 0u || g != 0u || b != 0u) {
                        ++lin_nz;
                    }
                } else {
                    float lin[4]{};
                    decode_pixel_to_linear_rgba(src + i * bpp, item.src_format, lin);
                    bool px_nz = false;
                    for (int c = 0; c < 3; ++c) {
                        if (std::isfinite(lin[c])) {
                            any_finite[c] = true;
                            min_lin[c] = std::min(min_lin[c], lin[c]);
                            max_lin[c] = std::max(max_lin[c], lin[c]);
                            if (lin[c] != 0.0f) {
                                px_nz = true;
                            }
                        }
                    }
                    if (px_nz) {
                        ++lin_nz;
                    }
                    r = swap_rb ? linear_to_srgb_u8(lin[2]) : linear_to_srgb_u8(lin[0]);
                    g = linear_to_srgb_u8(lin[1]);
                    b = swap_rb ? linear_to_srgb_u8(lin[0]) : linear_to_srgb_u8(lin[2]);
                    a = static_cast<std::uint8_t>(std::lround(std::clamp(std::isfinite(lin[3]) ? lin[3] : 1.0f, 0.0f, 1.0f) * 255.0f));
                }
                sr += r; sg += g; sb += b; sa += a;
                if (r > 0) ++nzr;
                if (g > 0) ++nzg;
                if (b > 0) ++nzb;
                if (a > 0) ++nza;
                minv[0] = std::min(minv[0], r); maxv[0] = std::max(maxv[0], r);
                minv[1] = std::min(minv[1], g); maxv[1] = std::max(maxv[1], g);
                minv[2] = std::min(minv[2], b); maxv[2] = std::max(maxv[2], b);
                minv[3] = std::min(minv[3], a); maxv[3] = std::max(maxv[3], a);
                if (uniq.size() < 4096u) {
                    const std::uint32_t k = (std::uint32_t(r) << 16) | (std::uint32_t(g) << 8) | std::uint32_t(b);
                    uniq[k]++;
                }
                ++sampled;
            }
            for (int c = 0; c < 3; ++c) {
                if (!any_finite[c]) {
                    min_lin[c] = 0.0f;
                    max_lin[c] = 0.0f;
                }
            }
            const std::uint32_t out_w = (item.width > 960u) ? 960u : item.width;
            const std::uint32_t out_h = (item.height > 540u) ? 540u : item.height;
            std::vector<std::uint8_t> rgba(static_cast<std::size_t>(out_w) * out_h * 4u);
            for (std::uint32_t oy = 0; oy < out_h; ++oy) {
                const std::uint32_t sy = static_cast<std::uint32_t>((static_cast<std::uint64_t>(oy) * item.height) / out_h);
                for (std::uint32_t ox = 0; ox < out_w; ++ox) {
                    const std::uint32_t sx = static_cast<std::uint32_t>((static_cast<std::uint64_t>(ox) * item.width) / out_w);
                    const std::size_t spx = static_cast<std::size_t>(sy) * item.width + sx;
                    const std::size_t si = spx * bpp;
                    const std::size_t di = (static_cast<std::size_t>(oy) * out_w + ox) * 4u;
                    if (already_srgb) {
                        rgba[di + 0u] = src[si + 2u];
                        rgba[di + 1u] = src[si + 1u];
                        rgba[di + 2u] = src[si + 0u];
                        rgba[di + 3u] = (src[si + 3u] == 0u) ? 255u : src[si + 3u];
                    } else {
                        float lin[4]{};
                        decode_pixel_to_linear_rgba(src + si, item.src_format, lin);
                        const std::uint8_t a_u8 = static_cast<std::uint8_t>(
                            std::lround(std::clamp(std::isfinite(lin[3]) ? lin[3] : 1.0f, 0.0f, 1.0f) * 255.0f));
                        rgba[di + 0u] = linear_to_srgb_u8(lin[0]);
                        rgba[di + 1u] = linear_to_srgb_u8(lin[1]);
                        rgba[di + 2u] = linear_to_srgb_u8(lin[2]);
                        rgba[di + 3u] = (a_u8 == 0u) ? 255u : a_u8;
                    }
                }
            }
            write_rgba8_png(trace_dir_ + "\\" + item.png_name, out_w, out_h, rgba);
            const double inv = (sampled > 0) ? (1.0 / static_cast<double>(sampled)) : 0.0;
            if (jf.is_open()) {
                jf << "{" << item.json_meta
                   << ",\"vk_fmt\":\"" << vk_format_short_name(item.src_format) << "\""
                   << ",\"mean\":[" << std::fixed << std::setprecision(2)
                   << (sr * inv) << "," << (sg * inv) << "," << (sb * inv) << "," << (sa * inv) << "]"
                   << ",\"min\":[" << int(minv[0]) << "," << int(minv[1]) << "," << int(minv[2]) << "," << int(minv[3]) << "]"
                   << ",\"max\":[" << int(maxv[0]) << "," << int(maxv[1]) << "," << int(maxv[2]) << "," << int(maxv[3]) << "]"
                   << ",\"min_lin\":[" << std::setprecision(6) << min_lin[0] << "," << min_lin[1] << "," << min_lin[2] << "]"
                   << ",\"max_lin\":[" << std::setprecision(6) << max_lin[0] << "," << max_lin[1] << "," << max_lin[2] << "]"
                   << ",\"lin_nz\":" << lin_nz
                   << ",\"nz\":[" << nzr << "," << nzg << "," << nzb << "," << nza << "]"
                   << ",\"sampled\":" << sampled
                   << ",\"uniq_rgb\":" << uniq.size()
                   << "}\n";
            }
            if (tf.is_open()) {
                tf << item.txt_meta
                   << " fmt=" << vk_format_short_name(item.src_format)
                   << " | mean=(" << std::fixed << std::setprecision(1)
                   << (sr * inv) << "," << (sg * inv) << "," << (sb * inv) << "," << (sa * inv) << ")"
                   << " max=(" << int(maxv[0]) << "," << int(maxv[1]) << "," << int(maxv[2]) << "," << int(maxv[3]) << ")"
                   << " lin_max=(" << std::setprecision(5) << max_lin[0] << "," << max_lin[1] << "," << max_lin[2] << ")"
                   << " lin_nz=" << lin_nz
                   << " nz=(" << nzr << "," << nzg << "," << nzb << ")/" << sampled
                   << " uniq=" << uniq.size()
                   << " -> " << item.png_name << "\n";
            }
            vmaDestroyBuffer(ctx_->allocator_handle(), item.staging, item.alloc);
        }
    }

    if (do_present) {
        VkSemaphore present_wait = render_finished_semaphores_[image_index];
        VkPresentInfoKHR present_info{};
        present_info.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR;
        present_info.waitSemaphoreCount = 1;
        present_info.pWaitSemaphores = &present_wait;
        present_info.swapchainCount = 1;
        present_info.pSwapchains = &swapchain_;
        present_info.pImageIndices = &image_index;

        const VkResult pres = vkQueuePresentKHR(present_queue_, &present_info);
        if (pres == VK_ERROR_OUT_OF_DATE_KHR || pres == VK_SUBOPTIMAL_KHR || window.was_resized()) {
            needs_recreate_ = true;
        } else if (pres != VK_SUCCESS) {
            last_error_ = "vkQueuePresentKHR fallo (VkResult=" + std::to_string(static_cast<int>(pres)) + ")";
            return false;
        }
        ++present_counter_;
    }

    current_frame_ = (current_frame_ + 1) % kMaxFramesInFlight;
    ++frame_counter_;
    return true;
}

bool VkSwapchain::evict_one_lru_cb0_surface() noexcept {
    auto victim = cb0_surface_cache_.end();
    for (auto it = cb0_surface_cache_.begin(); it != cb0_surface_cache_.end(); ++it) {
        const std::uint64_t va = it->first;
        if (va == last_cb0_rendered_va_ || va == active_preferred_cb0_va_ ||
            va == last_presented_cb0_va_ || is_known_videoout_va(va)) {
            continue;
        }
        // Nunca desalojar una superficie ya referenciada en el frame en curso.
        if (it->second.last_used_frame >= frame_counter_) {
            continue;
        }
        if (victim == cb0_surface_cache_.end() ||
            it->second.last_used_frame < victim->second.last_used_frame) {
            victim = it;
        }
    }
    if (victim == cb0_surface_cache_.end()) {
        return false;
    }
    const std::uint64_t victim_va = victim->first;
    const bool victim_is_3d = victim->second.is_3d;
    for (std::uint32_t fi = 0; fi < kMaxFramesInFlight; ++fi) {
        const std::uint32_t lim = std::min(rdna2_used_slots_[fi], kMaxRdna2SlotsPerFrame);
        for (std::uint32_t s = 0; s < lim; ++s) {
            if (victim_is_3d) {
                rdna2_slot_has_custom_3d_[fi][s] = true;
            } else {
                rdna2_slot_has_custom_uav2d_[fi][s] = true;
                rdna2_slot_has_custom_tex2d_[fi][s] = true;
            }
        }
    }
    if (!victim_is_3d) {
        invalidate_native_scratch_va(victim_va);
        for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
            if (rdna2_tex_cached_addrs_[t] == victim_va) {
                rdna2_tex_cached_addrs_[t] = 1ULL;
                rdna2_tex_cached_hashes_[t] = 0;
                rdna2_tex_cached_gens_[t] = 0;
                rdna2_tex_cached_src_w_[t] = 0;
                rdna2_tex_cached_src_h_[t] = 0;
                rdna2_tex_cached_kind_[t] = 0;
            }
        }
    }
    cb0_cache_total_bytes_ = (cb0_cache_total_bytes_ > victim->second.est_bytes)
        ? (cb0_cache_total_bytes_ - victim->second.est_bytes)
        : 0ULL;
    retired_cb0_surfaces_.push_back(RetiredCb0Surface{
        victim->second,
        frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL,
    });
    cb0_surface_cache_.erase(victim);
    return true;
}

VkSwapchain::Cb0Surface* VkSwapchain::ensure_cb0_surface(
    std::uint64_t guest_va,
    std::uint32_t width,
    std::uint32_t height,
    VkFormat requested_format) {
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr || guest_va == 0 || width == 0 || height == 0) {
        return nullptr;
    }
    const VkFormat safe_req_fmt = (requested_format == VK_FORMAT_UNDEFINED)
        ? VK_FORMAT_UNDEFINED
        : cb_format_caps_.safe_or_hdr(requested_format);
    std::uint32_t target_w = width;
    std::uint32_t target_h = height;
    VkFormat target_fmt = (safe_req_fmt != VK_FORMAT_UNDEFINED) ? safe_req_fmt : cb_format_caps_.hdr_f16;
    if (auto it = cb0_surface_cache_.find(guest_va); it != cb0_surface_cache_.end()) {
        if (it->second.is_3d) {
            return nullptr;
        }
        // Fase 22/23: todas las superficies 2D son dual-uso (RT + UAV) con promocion monotona de formato.
        const VkFormat joined_fmt = join_surface_vk_format(it->second.format, safe_req_fmt, cb_format_caps_);
        if (it->second.is_storage_uav && it->second.view != VK_NULL_HANDLE &&
            it->second.uav_view != VK_NULL_HANDLE &&
            it->second.width >= width && it->second.height >= height &&
            it->second.format == joined_fmt) {
            it->second.last_used_frame = frame_counter_;
            return &it->second;
        }
        target_w = std::max(it->second.width, width);
        target_h = std::max(it->second.height, height);
        target_fmt = (joined_fmt != VK_FORMAT_UNDEFINED) ? joined_fmt : cb_format_caps_.hdr_f16;
        // Marcar los slots usados del frame como custom para resetear vistas `uav_view`/`view` retiradas.
        for (std::uint32_t fi = 0; fi < kMaxFramesInFlight; ++fi) {
            const std::uint32_t lim = std::min(rdna2_used_slots_[fi], kMaxRdna2SlotsPerFrame);
            for (std::uint32_t s = 0; s < lim; ++s) {
                rdna2_slot_has_custom_uav2d_[fi][s] = true;
                rdna2_slot_has_custom_tex2d_[fi][s] = true;
            }
        }
        // Invalidar cualquier snapshot GPU->T# cacheado que apunte a la superficie retirada.
        // Usar centinela `1ULL` (< 0x10000) para que no haga cache-hit y `clear_tex_slot_if_dirty`
        // si limpie el slot con `vkCmdClearColorImage` si la superficie nueva aun no fue escrita.
        invalidate_native_scratch_va(guest_va);
        for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
            if (rdna2_tex_cached_addrs_[t] == guest_va) {
                rdna2_tex_cached_addrs_[t] = 1ULL;
                rdna2_tex_cached_hashes_[t] = 0;
                rdna2_tex_cached_gens_[t] = 0;
                rdna2_tex_cached_src_w_[t] = 0;
                rdna2_tex_cached_src_h_[t] = 0;
                rdna2_tex_cached_kind_[t] = 0;
            }
        }
        // Fase 15/26: nunca destruir VkImage/VkImageView durante la grabacion del VkCommandBuffer;
        // retirar la superficie anterior para liberarla tras kMaxFramesInFlight + 1 frames completados.
        cb0_cache_total_bytes_ = (cb0_cache_total_bytes_ > it->second.est_bytes)
            ? (cb0_cache_total_bytes_ - it->second.est_bytes)
            : 0ULL;
        retired_cb0_surfaces_.push_back(RetiredCb0Surface{
            it->second,
            frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL,
        });
        cb0_surface_cache_.erase(it);
    }
    const VkDeviceSize est_bytes =
        static_cast<VkDeviceSize>(target_w) * static_cast<VkDeviceSize>(target_h) *
        static_cast<VkDeviceSize>(std::max<std::uint32_t>(vk_format_bytes_per_pixel(target_fmt), 4u));
    while (cb0_surface_cache_.size() >= kMaxCb0Surfaces ||
           (cb0_cache_total_bytes_ + est_bytes > kMaxCb0CacheTotalBytes && !cb0_surface_cache_.empty())) {
        if (!evict_one_lru_cb0_surface()) {
            if (cb0_surface_cache_.size() >= kMaxCb0Surfaces) {
                return nullptr;
            }
            break;
        }
    }

    // Fase 22/23: superficie 2D dual-uso con formato real RDNA2 mapeado (o FP16 ante promocion/UAV-only):
    // - `view` (sin `STORAGE_BIT`) para render target / MRT.
    // - `uav_view` (con `STORAGE_BIT`) para compute UAV en `GENERAL` (SPIV ImageFormat Unknown).
    Cb0Surface surf{};
    surf.width = target_w;
    surf.height = target_h;
    surf.format = target_fmt;
    surf.current_layout = VK_IMAGE_LAYOUT_UNDEFINED;
    surf.initialized = false;
    surf.is_storage_uav = true;
    surf.gpu_written = false;
    surf.last_used_frame = frame_counter_;
    surf.est_bytes = est_bytes;

    VkImageCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.imageType = VK_IMAGE_TYPE_2D;
    ici.format = target_fmt;
    ici.extent = {target_w, target_h, 1};
    ici.mipLevels = 1;
    ici.arrayLayers = 1;
    ici.samples = VK_SAMPLE_COUNT_1_BIT;
    ici.tiling = VK_IMAGE_TILING_OPTIMAL;
    ici.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_STORAGE_BIT |
                VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT |
                VK_IMAGE_USAGE_SAMPLED_BIT;
    ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;

    VmaAllocationCreateInfo aci{};
    aci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
    if (vmaCreateImage(ctx_->allocator_handle(), &ici, &aci, &surf.image, &surf.alloc, nullptr) != VK_SUCCESS) {
        return nullptr;
    }

    VkImageViewUsageCreateInfo rt_usage{};
    rt_usage.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO;
    rt_usage.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT |
                     VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;

    VkImageViewCreateInfo rt_vci{};
    rt_vci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
    rt_vci.pNext = &rt_usage;
    rt_vci.image = surf.image;
    rt_vci.viewType = VK_IMAGE_VIEW_TYPE_2D;
    rt_vci.format = target_fmt;
    rt_vci.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(ctx_->device(), &rt_vci, nullptr, &surf.view) != VK_SUCCESS) {
        vmaDestroyImage(ctx_->allocator_handle(), surf.image, surf.alloc);
        return nullptr;
    }

    VkImageViewUsageCreateInfo uav_usage{};
    uav_usage.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO;
    uav_usage.usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT |
                      VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;

    VkImageViewCreateInfo uav_vci{};
    uav_vci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
    uav_vci.pNext = &uav_usage;
    uav_vci.image = surf.image;
    uav_vci.viewType = VK_IMAGE_VIEW_TYPE_2D;
    uav_vci.format = target_fmt;
    uav_vci.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(ctx_->device(), &uav_vci, nullptr, &surf.uav_view) != VK_SUCCESS) {
        vkDestroyImageView(ctx_->device(), surf.view, nullptr);
        vmaDestroyImage(ctx_->allocator_handle(), surf.image, surf.alloc);
        return nullptr;
    }

    auto [inserted_it, ok] = cb0_surface_cache_.emplace(guest_va, surf);
    if (ok) {
        cb0_cache_total_bytes_ += est_bytes;
    }
    return ok ? &inserted_it->second : nullptr;
}

VkSwapchain::Cb0Surface* VkSwapchain::ensure_uav_surface(
    std::uint64_t guest_va,
    std::uint32_t width,
    std::uint32_t height,
    VkFormat requested_format) {
    // Fase 22/23: unificado con `ensure_cb0_surface` (superficie 2D dual-uso RT+UAV).
    return ensure_cb0_surface(guest_va, width, height, requested_format);
}

VkSwapchain::Cb0Surface* VkSwapchain::ensure_uav3d_surface(
    std::uint64_t guest_va,
    std::uint32_t width,
    std::uint32_t height,
    std::uint32_t depth) {
    if (!rdna2_3d_format_ok_ || ctx_ == nullptr || ctx_->allocator_handle() == nullptr ||
        guest_va == 0 || width == 0 || height == 0 || depth == 0) {
        return nullptr;
    }
    if (auto it = cb0_surface_cache_.find(guest_va); it != cb0_surface_cache_.end()) {
        if (!it->second.is_3d) {
            return nullptr;
        }
        if (it->second.width == width && it->second.height == height && it->second.depth == depth) {
            it->second.last_used_frame = frame_counter_;
            return &it->second;
        }
        // Marcar los slots usados del frame como custom para resetear vistas 3D retiradas antes de reutilizarlos.
        for (std::uint32_t fi = 0; fi < kMaxFramesInFlight; ++fi) {
            const std::uint32_t lim = std::min(rdna2_used_slots_[fi], kMaxRdna2SlotsPerFrame);
            for (std::uint32_t s = 0; s < lim; ++s) {
                rdna2_slot_has_custom_3d_[fi][s] = true;
            }
        }
        cb0_cache_total_bytes_ = (cb0_cache_total_bytes_ > it->second.est_bytes)
            ? (cb0_cache_total_bytes_ - it->second.est_bytes)
            : 0ULL;
        retired_cb0_surfaces_.push_back(RetiredCb0Surface{
            it->second,
            frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL,
        });
        cb0_surface_cache_.erase(it);
    }
    const VkDeviceSize est_bytes =
        static_cast<VkDeviceSize>(width) * static_cast<VkDeviceSize>(height) *
        static_cast<VkDeviceSize>(depth) * 8ULL;
    while (cb0_surface_cache_.size() >= kMaxCb0Surfaces ||
           (cb0_cache_total_bytes_ + est_bytes > kMaxCb0CacheTotalBytes && !cb0_surface_cache_.empty())) {
        if (!evict_one_lru_cb0_surface()) {
            if (cb0_surface_cache_.size() >= kMaxCb0Surfaces) {
                return nullptr;
            }
            break;
        }
    }

    Cb0Surface surf{};
    surf.width = width;
    surf.height = height;
    surf.depth = depth;
    surf.current_layout = VK_IMAGE_LAYOUT_UNDEFINED;
    surf.initialized = false;
    surf.is_storage_uav = false;
    surf.is_3d = true;
    surf.gpu_written = false;
    surf.last_used_frame = frame_counter_;
    surf.est_bytes = est_bytes;

    VkImageCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.imageType = VK_IMAGE_TYPE_3D;
    ici.format = VK_FORMAT_R16G16B16A16_SFLOAT;
    ici.extent = {width, height, depth};
    ici.mipLevels = 1;
    ici.arrayLayers = 1;
    ici.samples = VK_SAMPLE_COUNT_1_BIT;
    ici.tiling = VK_IMAGE_TILING_OPTIMAL;
    ici.usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT |
                VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
    ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;

    VmaAllocationCreateInfo aci{};
    aci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
    if (vmaCreateImage(ctx_->allocator_handle(), &ici, &aci, &surf.image, &surf.alloc, nullptr) != VK_SUCCESS) {
        return nullptr;
    }

    VkImageViewCreateInfo vci{};
    vci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
    vci.image = surf.image;
    vci.viewType = VK_IMAGE_VIEW_TYPE_3D;
    vci.format = VK_FORMAT_R16G16B16A16_SFLOAT;
    vci.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(ctx_->device(), &vci, nullptr, &surf.view) != VK_SUCCESS) {
        vmaDestroyImage(ctx_->allocator_handle(), surf.image, surf.alloc);
        return nullptr;
    }

    auto [inserted_it, ok] = cb0_surface_cache_.emplace(guest_va, surf);
    if (ok) {
        cb0_cache_total_bytes_ += est_bytes;
    }
    return ok ? &inserted_it->second : nullptr;
}

void VkSwapchain::reset_custom_rdna2_slots() noexcept {
    if (ctx_ == nullptr || ctx_->device() == VK_NULL_HANDLE || current_frame_ >= kMaxFramesInFlight) {
        return;
    }
    const VkDevice dev = ctx_->device();
    const std::uint32_t slot_limit = std::min(rdna2_used_slots_[current_frame_], kMaxRdna2SlotsPerFrame);
    for (std::uint32_t s = 0; s < slot_limit; ++s) {
        const VkDescriptorSet dset = rdna2_desc_sets_[current_frame_][s];
        if (dset == VK_NULL_HANDLE) {
            continue;
        }
        if (rdna2_slot_has_custom_tex2d_[current_frame_][s] && rdna2_sampler_ != VK_NULL_HANDLE) {
            std::array<VkDescriptorImageInfo, kMaxSampledTexSlots> d_t2{};
            bool views_ok = true;
            for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
                if (rdna2_tex_views_[t] == VK_NULL_HANDLE) {
                    views_ok = false;
                    break;
                }
                d_t2[t].sampler = rdna2_sampler_;
                d_t2[t].imageView = rdna2_tex_views_[t];
                d_t2[t].imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            }
            if (views_ok) {
                VkWriteDescriptorSet w_t2{};
                w_t2.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                w_t2.dstSet = dset;
                w_t2.dstBinding = 1;
                w_t2.descriptorCount = kMaxSampledTexSlots;
                w_t2.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
                w_t2.pImageInfo = d_t2.data();
                vkUpdateDescriptorSets(dev, 1, &w_t2, 0, nullptr);
                rdna2_slot_has_custom_tex2d_[current_frame_][s] = false;
            }
        }
        if (rdna2_slot_has_custom_3d_[current_frame_][s]) {
            if (rdna2_sampler_ != VK_NULL_HANDLE && rdna2_uav3d_view_ != VK_NULL_HANDLE) {
                std::array<VkDescriptorImageInfo, kMaxSampledTex3DSlots> d_t3{};
                bool views_ok = true;
                for (std::uint32_t t = 0; t < kMaxSampledTex3DSlots; ++t) {
                    if (rdna2_tex3d_views_[t] == VK_NULL_HANDLE) {
                        views_ok = false;
                        break;
                    }
                    d_t3[t].sampler = rdna2_sampler_;
                    d_t3[t].imageView = rdna2_tex3d_views_[t];
                    d_t3[t].imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                }
                if (views_ok) {
                    std::array<VkDescriptorImageInfo, kMaxUav3DImageSlots> d_u3{};
                    for (std::uint32_t u = 0; u < kMaxUav3DImageSlots; ++u) {
                        d_u3[u].sampler = VK_NULL_HANDLE;
                        d_u3[u].imageView = rdna2_uav3d_view_;
                        d_u3[u].imageLayout = VK_IMAGE_LAYOUT_GENERAL;
                    }
                    std::array<VkWriteDescriptorSet, 2> ws{};
                    ws[0].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                    ws[0].dstSet = dset;
                    ws[0].dstBinding = 5;
                    ws[0].descriptorCount = kMaxSampledTex3DSlots;
                    ws[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
                    ws[0].pImageInfo = d_t3.data();
                    ws[1].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                    ws[1].dstSet = dset;
                    ws[1].dstBinding = 6;
                    ws[1].descriptorCount = kMaxUav3DImageSlots;
                    ws[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
                    ws[1].pImageInfo = d_u3.data();
                    vkUpdateDescriptorSets(dev, static_cast<std::uint32_t>(ws.size()), ws.data(), 0, nullptr);
                    rdna2_slot_has_custom_3d_[current_frame_][s] = false;
                }
            }
        }
        if (rdna2_slot_has_custom_uav2d_[current_frame_][s] && rdna2_uav_view_ != VK_NULL_HANDLE) {
            std::array<VkDescriptorImageInfo, kMaxUavImageSlots> d_u2{};
            for (std::uint32_t u = 0; u < kMaxUavImageSlots; ++u) {
                d_u2[u].sampler = VK_NULL_HANDLE;
                d_u2[u].imageView = rdna2_uav_view_;
                d_u2[u].imageLayout = VK_IMAGE_LAYOUT_GENERAL;
            }
            VkWriteDescriptorSet w_u2{};
            w_u2.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            w_u2.dstSet = dset;
            w_u2.dstBinding = 3;
            w_u2.descriptorCount = kMaxUavImageSlots;
            w_u2.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
            w_u2.pImageInfo = d_u2.data();
            vkUpdateDescriptorSets(dev, 1, &w_u2, 0, nullptr);
            rdna2_slot_has_custom_uav2d_[current_frame_][s] = false;
        }
        if (rdna2_slot_has_custom_ssbo_[current_frame_][s] > 0u && rdna2_dummy_ssbo_buffer_ != VK_NULL_HANDLE) {
            const std::uint32_t reset_count = std::min<std::uint32_t>(
                rdna2_slot_has_custom_ssbo_[current_frame_][s], kMaxSsboSlots);
            std::array<VkDescriptorBufferInfo, kMaxSsboSlots> d_ssbo{};
            for (std::uint32_t k = 0; k < reset_count; ++k) {
                d_ssbo[k].buffer = rdna2_dummy_ssbo_buffer_;
                d_ssbo[k].offset = 0;
                d_ssbo[k].range = kRdna2DummySsboBytes;
            }
            VkWriteDescriptorSet w_ssbo{};
            w_ssbo.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            w_ssbo.dstSet = dset;
            w_ssbo.dstBinding = 7;
            w_ssbo.descriptorCount = reset_count;
            w_ssbo.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            w_ssbo.pBufferInfo = d_ssbo.data();
            vkUpdateDescriptorSets(dev, 1, &w_ssbo, 0, nullptr);
            rdna2_slot_has_custom_ssbo_[current_frame_][s] = 0u;
        }
    }
    rdna2_used_slots_[current_frame_] = 0u;
    if (ind_san_dirty_[current_frame_] && ind_san_used_count_[current_frame_] > 0 &&
        rdna2_dummy_ssbo_buffer_ != VK_NULL_HANDLE && ind_san_dst_buffer_ != VK_NULL_HANDLE) {
        VkDescriptorBufferInfo dummy_src{};
        dummy_src.buffer = rdna2_dummy_ssbo_buffer_;
        dummy_src.offset = 0;
        dummy_src.range = kRdna2DummySsboBytes;
        const std::uint32_t cnt = std::min(ind_san_used_count_[current_frame_], kMaxIndSanSetsPerFrame);
        for (std::uint32_t s = 0; s < cnt; ++s) {
            const VkDescriptorSet sd = ind_san_desc_sets_[current_frame_][s];
            if (sd == VK_NULL_HANDLE) {
                continue;
            }
            VkWriteDescriptorSet w{};
            w.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            w.dstSet = sd;
            w.dstBinding = 0;
            w.descriptorCount = 1;
            w.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            w.pBufferInfo = &dummy_src;
            vkUpdateDescriptorSets(dev, 1, &w, 0, nullptr);
            ind_san_bound_state_[current_frame_][s] = IndSanBoundState{};
        }
        ind_san_used_count_[current_frame_] = 0;
        ind_san_dirty_[current_frame_] = false;
    }
}

void VkSwapchain::collect_retired_cb0_surfaces(bool force_all) noexcept {
    if (retired_cb0_surfaces_.empty()) {
        return;
    }
    if (ctx_ == nullptr) {
        retired_cb0_surfaces_.clear();
        return;
    }
    const VkDevice dev = ctx_->device();
    VmaAllocator alloc = ctx_->allocator_handle();
    auto it = retired_cb0_surfaces_.begin();
    while (it != retired_cb0_surfaces_.end()) {
        if (force_all || frame_counter_ >= it->retire_after_frame) {
            if (dev != VK_NULL_HANDLE && it->surface.uav_view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, it->surface.uav_view, nullptr);
            }
            if (dev != VK_NULL_HANDLE && it->surface.view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, it->surface.view, nullptr);
            }
            if (alloc != nullptr && it->surface.image != VK_NULL_HANDLE) {
                vmaDestroyImage(alloc, it->surface.image, it->surface.alloc);
            }
            it = retired_cb0_surfaces_.erase(it);
        } else {
            ++it;
        }
    }
}

void VkSwapchain::destroy_cb0_surfaces() noexcept {
    collect_retired_cb0_surfaces(true);
    if (ctx_ == nullptr) {
        cb0_surface_cache_.clear();
        last_cb0_rendered_va_ = 0;
        active_preferred_cb0_va_ = 0;
        last_presented_cb0_va_ = 0;
        cb0_cache_total_bytes_ = 0;
        known_videoout_vas_.fill(0);
        known_videoout_va_count_ = 0;
        primary_cb0_pixels_ = 0;
        primary_cb0_draws_ = 0;
        return;
    }
    const VkDevice dev = ctx_->device();
    VmaAllocator alloc = ctx_->allocator_handle();
    for (auto& [va, surf] : cb0_surface_cache_) {
        if (dev != VK_NULL_HANDLE && surf.uav_view != VK_NULL_HANDLE) {
            vkDestroyImageView(dev, surf.uav_view, nullptr);
        }
        if (dev != VK_NULL_HANDLE && surf.view != VK_NULL_HANDLE) {
            vkDestroyImageView(dev, surf.view, nullptr);
        }
        if (alloc != nullptr && surf.image != VK_NULL_HANDLE) {
            vmaDestroyImage(alloc, surf.image, surf.alloc);
        }
    }
    cb0_surface_cache_.clear();
    last_cb0_rendered_va_ = 0;
    active_preferred_cb0_va_ = 0;
    last_presented_cb0_va_ = 0;
    cb0_cache_total_bytes_ = 0;
    known_videoout_vas_.fill(0);
    known_videoout_va_count_ = 0;
    primary_cb0_pixels_ = 0;
    primary_cb0_draws_ = 0;
}

bool VkSwapchain::ensure_hd_tex_staging() noexcept {
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr || current_frame_ >= kMaxFramesInFlight) {
        return false;
    }
    if (rdna2_hd_tex_staging_buffers_[current_frame_] != VK_NULL_HANDLE &&
        rdna2_hd_tex_staging_mapped_[current_frame_] != nullptr) {
        return true;
    }
    VmaAllocator alloc = ctx_->allocator_handle();
    for (std::uint32_t i = 0; i < kMaxFramesInFlight; ++i) {
        if (rdna2_hd_tex_staging_buffers_[i] != VK_NULL_HANDLE) {
            continue;
        }
        VkBufferCreateInfo sbci{};
        sbci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        sbci.size = kRdna2HdTexStagingBytes;
        sbci.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
        sbci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        VmaAllocationCreateInfo s_alloc_ci{};
        s_alloc_ci.usage = VMA_MEMORY_USAGE_AUTO;
        s_alloc_ci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;
        VmaAllocationInfo s_info{};
        if (vmaCreateBuffer(alloc, &sbci, &s_alloc_ci,
                            &rdna2_hd_tex_staging_buffers_[i],
                            &rdna2_hd_tex_staging_allocs_[i],
                            &s_info) != VK_SUCCESS ||
            s_info.pMappedData == nullptr) {
            return false;
        }
        rdna2_hd_tex_staging_mapped_[i] = s_info.pMappedData;
    }
    return rdna2_hd_tex_staging_mapped_[current_frame_] != nullptr;
}

bool VkSwapchain::evict_one_lru_hd_tex_surface() noexcept {
    auto victim = hd_tex_cache_.end();
    for (auto it = hd_tex_cache_.begin(); it != hd_tex_cache_.end(); ++it) {
        if (it->second.last_used_frame >= frame_counter_) {
            continue;
        }
        if (victim == hd_tex_cache_.end() || it->second.last_used_frame < victim->second.last_used_frame) {
            victim = it;
        }
    }
    if (victim == hd_tex_cache_.end()) {
        return false;
    }
    const VkDeviceSize victim_bytes = (victim->second.est_bytes > 0u)
        ? victim->second.est_bytes
        : (static_cast<VkDeviceSize>(victim->second.width) * victim->second.height * 4ULL);
    hd_tex_cache_total_bytes_ = (hd_tex_cache_total_bytes_ >= victim_bytes) ? (hd_tex_cache_total_bytes_ - victim_bytes) : 0ULL;
    for (std::uint32_t fi = 0; fi < kMaxFramesInFlight; ++fi) {
        const std::uint32_t lim = std::min(rdna2_used_slots_[fi], kMaxRdna2SlotsPerFrame);
        for (std::uint32_t s = 0; s < lim; ++s) {
            rdna2_slot_has_custom_tex2d_[fi][s] = true;
        }
    }
    retired_hd_tex_surfaces_.push_back(RetiredHdTexSurface{
        victim->second,
        frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL,
    });
    hd_tex_cache_.erase(victim);
    return true;
}

VkSwapchain::HdTexSurface* VkSwapchain::ensure_hd_tex_surface(
    std::uint64_t guest_va,
    std::uint32_t width,
    std::uint32_t height,
    VkFormat format,
    std::uint16_t dst_sel) {
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr || ctx_->device() == VK_NULL_HANDLE ||
        guest_va < 0x10000ULL || width == 0 || height == 0 || width > kMaxHdTexDim || height > kMaxHdTexDim) {
        return nullptr;
    }
    const VkFormat eff_fmt = (format == VK_FORMAT_UNDEFINED) ? VK_FORMAT_R8G8B8A8_UNORM : format;
    const std::uint32_t bcn_blk_bytes = vk_format_bcn_block_bytes(eff_fmt);
    const bool is_bcn = (bcn_blk_bytes != 0u);
    const VkDeviceSize req_bytes = is_bcn
        ? (static_cast<VkDeviceSize>((width + 3u) / 4u) * static_cast<VkDeviceSize>((height + 3u) / 4u) * static_cast<VkDeviceSize>(bcn_blk_bytes))
        : (static_cast<VkDeviceSize>(width) * height * 4ULL);
    if (auto it = hd_tex_cache_.find(guest_va); it != hd_tex_cache_.end()) {
        if (it->second.width == width && it->second.height == height &&
            it->second.format == eff_fmt && it->second.dst_sel == dst_sel &&
            it->second.view != VK_NULL_HANDLE) {
            it->second.last_used_frame = frame_counter_;
            return &it->second;
        }
        const VkDeviceSize old_bytes = (it->second.est_bytes > 0u)
            ? it->second.est_bytes
            : (static_cast<VkDeviceSize>(it->second.width) * it->second.height * 4ULL);
        hd_tex_cache_total_bytes_ = (hd_tex_cache_total_bytes_ >= old_bytes) ? (hd_tex_cache_total_bytes_ - old_bytes) : 0ULL;
        for (std::uint32_t fi = 0; fi < kMaxFramesInFlight; ++fi) {
            const std::uint32_t lim = std::min(rdna2_used_slots_[fi], kMaxRdna2SlotsPerFrame);
            for (std::uint32_t s = 0; s < lim; ++s) {
                rdna2_slot_has_custom_tex2d_[fi][s] = true;
            }
        }
        retired_hd_tex_surfaces_.push_back(RetiredHdTexSurface{
            it->second,
            frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL,
        });
        hd_tex_cache_.erase(it);
    }
    while (hd_tex_cache_.size() >= kMaxHdTexSurfaces ||
           (hd_tex_cache_total_bytes_ + req_bytes > kMaxHdTexCacheTotalBytes && !hd_tex_cache_.empty())) {
        if (!evict_one_lru_hd_tex_surface()) {
            return nullptr;
        }
    }
    HdTexSurface surf{};
    surf.width = width;
    surf.height = height;
    surf.format = eff_fmt;
    surf.dst_sel = dst_sel;
    surf.est_bytes = req_bytes;
    surf.last_used_frame = frame_counter_;
    VkImageCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.imageType = VK_IMAGE_TYPE_2D;
    ici.format = eff_fmt;
    ici.extent = {width, height, 1};
    ici.mipLevels = 1;
    ici.arrayLayers = 1;
    ici.samples = VK_SAMPLE_COUNT_1_BIT;
    ici.tiling = VK_IMAGE_TILING_OPTIMAL;
    ici.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    VmaAllocationCreateInfo aci{};
    aci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
    if (vmaCreateImage(ctx_->allocator_handle(), &ici, &aci, &surf.image, &surf.alloc, nullptr) != VK_SUCCESS) {
        return nullptr;
    }
    VkImageViewCreateInfo ivci{};
    ivci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
    ivci.image = surf.image;
    ivci.viewType = VK_IMAGE_VIEW_TYPE_2D;
    ivci.format = eff_fmt;
    ivci.components = is_bcn
        ? decode_tsharp_dst_sel_to_vk_swizzle(dst_sel)
        : VkComponentMapping{
              VK_COMPONENT_SWIZZLE_IDENTITY,
              VK_COMPONENT_SWIZZLE_IDENTITY,
              VK_COMPONENT_SWIZZLE_IDENTITY,
              VK_COMPONENT_SWIZZLE_IDENTITY,
          };
    ivci.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(ctx_->device(), &ivci, nullptr, &surf.view) != VK_SUCCESS) {
        vmaDestroyImage(ctx_->allocator_handle(), surf.image, surf.alloc);
        return nullptr;
    }
    auto [ins_it, ok] = hd_tex_cache_.emplace(guest_va, surf);
    if (!ok) {
        vkDestroyImageView(ctx_->device(), surf.view, nullptr);
        vmaDestroyImage(ctx_->allocator_handle(), surf.image, surf.alloc);
        return nullptr;
    }
    hd_tex_cache_total_bytes_ += req_bytes;
    return &ins_it->second;
}

void VkSwapchain::collect_retired_hd_tex_surfaces(bool force_all) noexcept {
    if (retired_hd_tex_surfaces_.empty()) {
        return;
    }
    if (ctx_ == nullptr) {
        retired_hd_tex_surfaces_.clear();
        return;
    }
    const VkDevice dev = ctx_->device();
    VmaAllocator alloc = ctx_->allocator_handle();
    auto it = retired_hd_tex_surfaces_.begin();
    while (it != retired_hd_tex_surfaces_.end()) {
        if (force_all || frame_counter_ >= it->retire_after_frame) {
            if (dev != VK_NULL_HANDLE && it->surface.view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, it->surface.view, nullptr);
            }
            if (alloc != nullptr && it->surface.image != VK_NULL_HANDLE) {
                vmaDestroyImage(alloc, it->surface.image, it->surface.alloc);
            }
            it = retired_hd_tex_surfaces_.erase(it);
        } else {
            ++it;
        }
    }
}

void VkSwapchain::destroy_hd_tex_surfaces() noexcept {
    collect_retired_hd_tex_surfaces(true);
    if (ctx_ != nullptr) {
        const VkDevice dev = ctx_->device();
        VmaAllocator alloc = ctx_->allocator_handle();
        for (auto& [va, surf] : hd_tex_cache_) {
            if (dev != VK_NULL_HANDLE && surf.view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, surf.view, nullptr);
            }
            if (alloc != nullptr && surf.image != VK_NULL_HANDLE) {
                vmaDestroyImage(alloc, surf.image, surf.alloc);
            }
        }
    }
    hd_tex_cache_.clear();
    hd_tex_cache_total_bytes_ = 0;
}

namespace {

static constexpr std::uint32_t kDepthToRgba16fSpv[425] = {
    0x07230203u, 0x00010600u, 0x000d000bu, 0x00000060u, 0x00000000u, 0x00020011u, 0x00000001u, 0x0006000bu, 0x00000001u, 0x4c534c47u,
    0x6474732eu, 0x3035342eu, 0x00000000u, 0x0003000eu, 0x00000000u, 0x00000001u, 0x0009000fu, 0x00000005u, 0x00000004u, 0x6e69616du,
    0x00000000u, 0x0000000cu, 0x00000017u, 0x0000004bu, 0x00000054u, 0x00060010u, 0x00000004u, 0x00000011u, 0x00000008u, 0x00000008u,
    0x00000001u, 0x00040047u, 0x0000000cu, 0x0000000bu, 0x0000001cu, 0x00030047u, 0x00000015u, 0x00000002u, 0x00050048u, 0x00000015u,
    0x00000000u, 0x00000023u, 0x00000000u, 0x00050048u, 0x00000015u, 0x00000001u, 0x00000023u, 0x00000004u, 0x00050048u, 0x00000015u,
    0x00000002u, 0x00000023u, 0x00000008u, 0x00050048u, 0x00000015u, 0x00000003u, 0x00000023u, 0x0000000cu, 0x00040047u, 0x0000004bu,
    0x00000021u, 0x00000000u, 0x00040047u, 0x0000004bu, 0x00000022u, 0x00000000u, 0x00030047u, 0x00000054u, 0x00000019u, 0x00040047u,
    0x00000054u, 0x00000021u, 0x00000001u, 0x00040047u, 0x00000054u, 0x00000022u, 0x00000000u, 0x00020013u, 0x00000002u, 0x00030021u,
    0x00000003u, 0x00000002u, 0x00040015u, 0x00000006u, 0x00000020u, 0x00000000u, 0x00040017u, 0x00000007u, 0x00000006u, 0x00000002u,
    0x00040017u, 0x0000000au, 0x00000006u, 0x00000003u, 0x00040020u, 0x0000000bu, 0x00000001u, 0x0000000au, 0x0004003bu, 0x0000000bu,
    0x0000000cu, 0x00000001u, 0x00020014u, 0x0000000fu, 0x0004002bu, 0x00000006u, 0x00000010u, 0x00000000u, 0x00030016u, 0x00000014u,
    0x00000020u, 0x0006001eu, 0x00000015u, 0x00000014u, 0x00000014u, 0x00000006u, 0x00000006u, 0x00040020u, 0x00000016u, 0x00000009u,
    0x00000015u, 0x0004003bu, 0x00000016u, 0x00000017u, 0x00000009u, 0x00040015u, 0x00000018u, 0x00000020u, 0x00000001u, 0x0004002bu,
    0x00000018u, 0x00000019u, 0x00000002u, 0x00040020u, 0x0000001au, 0x00000009u, 0x00000006u, 0x0004002bu, 0x00000018u, 0x00000024u,
    0x00000003u, 0x00040017u, 0x0000002cu, 0x00000014u, 0x00000002u, 0x0004002bu, 0x00000014u, 0x00000031u, 0x3f000000u, 0x0005002cu,
    0x0000002cu, 0x00000032u, 0x00000031u, 0x00000031u, 0x0004002bu, 0x00000018u, 0x0000003cu, 0x00000000u, 0x00040020u, 0x0000003du,
    0x00000009u, 0x00000014u, 0x0004002bu, 0x00000018u, 0x00000040u, 0x00000001u, 0x00090019u, 0x00000048u, 0x00000014u, 0x00000001u,
    0x00000000u, 0x00000000u, 0x00000000u, 0x00000001u, 0x00000000u, 0x0003001bu, 0x00000049u, 0x00000048u, 0x00040020u, 0x0000004au,
    0x00000000u, 0x00000049u, 0x0004003bu, 0x0000004au, 0x0000004bu, 0x00000000u, 0x0004002bu, 0x00000014u, 0x0000004eu, 0x00000000u,
    0x00040017u, 0x0000004fu, 0x00000014u, 0x00000004u, 0x00090019u, 0x00000052u, 0x00000014u, 0x00000001u, 0x00000000u, 0x00000000u,
    0x00000000u, 0x00000002u, 0x00000002u, 0x00040020u, 0x00000053u, 0x00000000u, 0x00000052u, 0x0004003bu, 0x00000053u, 0x00000054u,
    0x00000000u, 0x00040017u, 0x00000057u, 0x00000018u, 0x00000002u, 0x0004002bu, 0x00000014u, 0x0000005au, 0x3f800000u, 0x00050036u,
    0x00000002u, 0x00000004u, 0x00000000u, 0x00000003u, 0x000200f8u, 0x00000005u, 0x000300f7u, 0x0000005eu, 0x00000000u, 0x000300fbu,
    0x00000010u, 0x0000005fu, 0x000200f8u, 0x0000005fu, 0x0004003du, 0x0000000au, 0x0000000du, 0x0000000cu, 0x0007004fu, 0x00000007u,
    0x0000000eu, 0x0000000du, 0x0000000du, 0x00000000u, 0x00000001u, 0x00050051u, 0x00000006u, 0x00000013u, 0x0000000du, 0x00000000u,
    0x00050041u, 0x0000001au, 0x0000001bu, 0x00000017u, 0x00000019u, 0x0004003du, 0x00000006u, 0x0000001cu, 0x0000001bu, 0x000500aeu,
    0x0000000fu, 0x0000001du, 0x00000013u, 0x0000001cu, 0x000400a8u, 0x0000000fu, 0x0000001eu, 0x0000001du, 0x000300f7u, 0x00000020u,
    0x00000000u, 0x000400fau, 0x0000001eu, 0x0000001fu, 0x00000020u, 0x000200f8u, 0x0000001fu, 0x00050051u, 0x00000006u, 0x00000023u,
    0x0000000du, 0x00000001u, 0x00050041u, 0x0000001au, 0x00000025u, 0x00000017u, 0x00000024u, 0x0004003du, 0x00000006u, 0x00000026u,
    0x00000025u, 0x000500aeu, 0x0000000fu, 0x00000027u, 0x00000023u, 0x00000026u, 0x000200f9u, 0x00000020u, 0x000200f8u, 0x00000020u,
    0x000700f5u, 0x0000000fu, 0x00000028u, 0x0000001du, 0x0000005fu, 0x00000027u, 0x0000001fu, 0x000300f7u, 0x0000002au, 0x00000000u,
    0x000400fau, 0x00000028u, 0x00000029u, 0x0000002au, 0x000200f8u, 0x00000029u, 0x000200f9u, 0x0000005eu, 0x000200f8u, 0x0000002au,
    0x00040070u, 0x0000002cu, 0x00000030u, 0x0000000eu, 0x00050081u, 0x0000002cu, 0x00000033u, 0x00000030u, 0x00000032u, 0x00040070u,
    0x00000014u, 0x00000036u, 0x0000001cu, 0x00050041u, 0x0000001au, 0x00000037u, 0x00000017u, 0x00000024u, 0x0004003du, 0x00000006u,
    0x00000038u, 0x00000037u, 0x00040070u, 0x00000014u, 0x00000039u, 0x00000038u, 0x00050050u, 0x0000002cu, 0x0000003au, 0x00000036u,
    0x00000039u, 0x00050088u, 0x0000002cu, 0x0000003bu, 0x00000033u, 0x0000003au, 0x00050041u, 0x0000003du, 0x0000003eu, 0x00000017u,
    0x0000003cu, 0x0004003du, 0x00000014u, 0x0000003fu, 0x0000003eu, 0x00050041u, 0x0000003du, 0x00000041u, 0x00000017u, 0x00000040u,
    0x0004003du, 0x00000014u, 0x00000042u, 0x00000041u, 0x00050050u, 0x0000002cu, 0x00000043u, 0x0000003fu, 0x00000042u, 0x00050085u,
    0x0000002cu, 0x00000045u, 0x0000003bu, 0x00000043u, 0x0004003du, 0x00000049u, 0x0000004cu, 0x0000004bu, 0x00070058u, 0x0000004fu,
    0x00000050u, 0x0000004cu, 0x00000045u, 0x00000002u, 0x0000004eu, 0x00050051u, 0x00000014u, 0x00000051u, 0x00000050u, 0x00000000u,
    0x0004003du, 0x00000052u, 0x00000055u, 0x00000054u, 0x0004007cu, 0x00000057u, 0x00000058u, 0x0000000eu, 0x00070050u, 0x0000004fu,
    0x0000005bu, 0x00000051u, 0x00000051u, 0x00000051u, 0x0000005au, 0x00040063u, 0x00000055u, 0x00000058u, 0x0000005bu, 0x000200f9u,
    0x0000005eu, 0x000200f8u, 0x0000005eu, 0x000100fdu, 0x00010038u,
};

static constexpr std::uint32_t kStencilToRgba16fSpv[442] = {
    0x07230203u, 0x00010600u, 0x000d000bu, 0x00000066u, 0x00000000u, 0x00020011u, 0x00000001u, 0x0006000bu, 0x00000001u, 0x4c534c47u,
    0x6474732eu, 0x3035342eu, 0x00000000u, 0x0003000eu, 0x00000000u, 0x00000001u, 0x0009000fu, 0x00000005u, 0x00000004u, 0x6e69616du,
    0x00000000u, 0x0000000cu, 0x00000017u, 0x0000004au, 0x00000059u, 0x00060010u, 0x00000004u, 0x00000011u, 0x00000008u, 0x00000008u,
    0x00000001u, 0x00040047u, 0x0000000cu, 0x0000000bu, 0x0000001cu, 0x00030047u, 0x00000015u, 0x00000002u, 0x00050048u, 0x00000015u,
    0x00000000u, 0x00000023u, 0x00000000u, 0x00050048u, 0x00000015u, 0x00000001u, 0x00000023u, 0x00000004u, 0x00050048u, 0x00000015u,
    0x00000002u, 0x00000023u, 0x00000008u, 0x00050048u, 0x00000015u, 0x00000003u, 0x00000023u, 0x0000000cu, 0x00040047u, 0x0000004au,
    0x00000021u, 0x00000000u, 0x00040047u, 0x0000004au, 0x00000022u, 0x00000000u, 0x00030047u, 0x00000059u, 0x00000019u, 0x00040047u,
    0x00000059u, 0x00000021u, 0x00000001u, 0x00040047u, 0x00000059u, 0x00000022u, 0x00000000u, 0x00020013u, 0x00000002u, 0x00030021u,
    0x00000003u, 0x00000002u, 0x00040015u, 0x00000006u, 0x00000020u, 0x00000000u, 0x00040017u, 0x00000007u, 0x00000006u, 0x00000002u,
    0x00040017u, 0x0000000au, 0x00000006u, 0x00000003u, 0x00040020u, 0x0000000bu, 0x00000001u, 0x0000000au, 0x0004003bu, 0x0000000bu,
    0x0000000cu, 0x00000001u, 0x00020014u, 0x0000000fu, 0x0004002bu, 0x00000006u, 0x00000010u, 0x00000000u, 0x00030016u, 0x00000014u,
    0x00000020u, 0x0006001eu, 0x00000015u, 0x00000014u, 0x00000014u, 0x00000006u, 0x00000006u, 0x00040020u, 0x00000016u, 0x00000009u,
    0x00000015u, 0x0004003bu, 0x00000016u, 0x00000017u, 0x00000009u, 0x00040015u, 0x00000018u, 0x00000020u, 0x00000001u, 0x0004002bu,
    0x00000018u, 0x00000019u, 0x00000002u, 0x00040020u, 0x0000001au, 0x00000009u, 0x00000006u, 0x0004002bu, 0x00000018u, 0x00000024u,
    0x00000003u, 0x00040017u, 0x0000002cu, 0x00000014u, 0x00000002u, 0x0004002bu, 0x00000014u, 0x00000031u, 0x3f000000u, 0x0005002cu,
    0x0000002cu, 0x00000032u, 0x00000031u, 0x00000031u, 0x0004002bu, 0x00000018u, 0x0000003cu, 0x00000000u, 0x00040020u, 0x0000003du,
    0x00000009u, 0x00000014u, 0x0004002bu, 0x00000018u, 0x00000040u, 0x00000001u, 0x00090019u, 0x00000047u, 0x00000006u, 0x00000001u,
    0x00000000u, 0x00000000u, 0x00000000u, 0x00000001u, 0x00000000u, 0x0003001bu, 0x00000048u, 0x00000047u, 0x00040020u, 0x00000049u,
    0x00000000u, 0x00000048u, 0x0004003bu, 0x00000049u, 0x0000004au, 0x00000000u, 0x0004002bu, 0x00000014u, 0x0000004du, 0x00000000u,
    0x00040017u, 0x0000004eu, 0x00000006u, 0x00000004u, 0x0004002bu, 0x00000014u, 0x00000055u, 0x3b808081u, 0x00090019u, 0x00000057u,
    0x00000014u, 0x00000001u, 0x00000000u, 0x00000000u, 0x00000000u, 0x00000002u, 0x00000002u, 0x00040020u, 0x00000058u, 0x00000000u,
    0x00000057u, 0x0004003bu, 0x00000058u, 0x00000059u, 0x00000000u, 0x00040017u, 0x0000005cu, 0x00000018u, 0x00000002u, 0x0004002bu,
    0x00000014u, 0x0000005fu, 0x3f800000u, 0x00040017u, 0x00000060u, 0x00000014u, 0x00000004u, 0x00050036u, 0x00000002u, 0x00000004u,
    0x00000000u, 0x00000003u, 0x000200f8u, 0x00000005u, 0x000300f7u, 0x00000064u, 0x00000000u, 0x000300fbu, 0x00000010u, 0x00000065u,
    0x000200f8u, 0x00000065u, 0x0004003du, 0x0000000au, 0x0000000du, 0x0000000cu, 0x0007004fu, 0x00000007u, 0x0000000eu, 0x0000000du,
    0x0000000du, 0x00000000u, 0x00000001u, 0x00050051u, 0x00000006u, 0x00000013u, 0x0000000du, 0x00000000u, 0x00050041u, 0x0000001au,
    0x0000001bu, 0x00000017u, 0x00000019u, 0x0004003du, 0x00000006u, 0x0000001cu, 0x0000001bu, 0x000500aeu, 0x0000000fu, 0x0000001du,
    0x00000013u, 0x0000001cu, 0x000400a8u, 0x0000000fu, 0x0000001eu, 0x0000001du, 0x000300f7u, 0x00000020u, 0x00000000u, 0x000400fau,
    0x0000001eu, 0x0000001fu, 0x00000020u, 0x000200f8u, 0x0000001fu, 0x00050051u, 0x00000006u, 0x00000023u, 0x0000000du, 0x00000001u,
    0x00050041u, 0x0000001au, 0x00000025u, 0x00000017u, 0x00000024u, 0x0004003du, 0x00000006u, 0x00000026u, 0x00000025u, 0x000500aeu,
    0x0000000fu, 0x00000027u, 0x00000023u, 0x00000026u, 0x000200f9u, 0x00000020u, 0x000200f8u, 0x00000020u, 0x000700f5u, 0x0000000fu,
    0x00000028u, 0x0000001du, 0x00000065u, 0x00000027u, 0x0000001fu, 0x000300f7u, 0x0000002au, 0x00000000u, 0x000400fau, 0x00000028u,
    0x00000029u, 0x0000002au, 0x000200f8u, 0x00000029u, 0x000200f9u, 0x00000064u, 0x000200f8u, 0x0000002au, 0x00040070u, 0x0000002cu,
    0x00000030u, 0x0000000eu, 0x00050081u, 0x0000002cu, 0x00000033u, 0x00000030u, 0x00000032u, 0x00040070u, 0x00000014u, 0x00000036u,
    0x0000001cu, 0x00050041u, 0x0000001au, 0x00000037u, 0x00000017u, 0x00000024u, 0x0004003du, 0x00000006u, 0x00000038u, 0x00000037u,
    0x00040070u, 0x00000014u, 0x00000039u, 0x00000038u, 0x00050050u, 0x0000002cu, 0x0000003au, 0x00000036u, 0x00000039u, 0x00050088u,
    0x0000002cu, 0x0000003bu, 0x00000033u, 0x0000003au, 0x00050041u, 0x0000003du, 0x0000003eu, 0x00000017u, 0x0000003cu, 0x0004003du,
    0x00000014u, 0x0000003fu, 0x0000003eu, 0x00050041u, 0x0000003du, 0x00000041u, 0x00000017u, 0x00000040u, 0x0004003du, 0x00000014u,
    0x00000042u, 0x00000041u, 0x00050050u, 0x0000002cu, 0x00000043u, 0x0000003fu, 0x00000042u, 0x00050085u, 0x0000002cu, 0x00000045u,
    0x0000003bu, 0x00000043u, 0x0004003du, 0x00000048u, 0x0000004bu, 0x0000004au, 0x00070058u, 0x0000004eu, 0x0000004fu, 0x0000004bu,
    0x00000045u, 0x00002002u, 0x0000004du, 0x00050051u, 0x00000006u, 0x00000050u, 0x0000004fu, 0x00000000u, 0x00040070u, 0x00000014u,
    0x00000054u, 0x00000050u, 0x00050085u, 0x00000014u, 0x00000056u, 0x00000054u, 0x00000055u, 0x0004003du, 0x00000057u, 0x0000005au,
    0x00000059u, 0x0004007cu, 0x0000005cu, 0x0000005du, 0x0000000eu, 0x00070050u, 0x00000060u, 0x00000061u, 0x00000056u, 0x00000056u,
    0x00000056u, 0x0000005fu, 0x00040063u, 0x0000005au, 0x0000005du, 0x00000061u, 0x000200f9u, 0x00000064u, 0x000200f8u, 0x00000064u,
    0x000100fdu, 0x00010038u,
};

// Fase 26 Bloque 2: micro-compute sanitizador anti-TDR para `vkCmdDispatchIndirect`
// (`LocalSize 1,1,1`, validado con `spirv-val --target-env vulkan1.3` desde `ind_san.comp`).
static constexpr std::uint32_t kIndirectSanitizeSpv[1004] = {
    0x07230203u, 0x00010600u, 0x0008000bu, 0x000000a4u, 0x00000000u, 0x00020011u, 0x00000001u, 0x0006000bu, 0x00000001u, 0x4c534c47u,
    0x6474732eu, 0x3035342eu, 0x00000000u, 0x0003000eu, 0x00000000u, 0x00000001u, 0x0008000fu, 0x00000005u, 0x00000004u, 0x6e69616du,
    0x00000000u, 0x0000000cu, 0x00000011u, 0x0000008bu, 0x00060010u, 0x00000004u, 0x00000011u, 0x00000001u, 0x00000001u, 0x00000001u,
    0x00030003u, 0x00000002u, 0x000001c2u, 0x00040005u, 0x00000004u, 0x6e69616du, 0x00000000u, 0x00030005u, 0x00000008u, 0x00000078u,
    0x00040005u, 0x0000000au, 0x42637253u, 0x00006675u, 0x00060006u, 0x0000000au, 0x00000000u, 0x5f637273u, 0x61746164u, 0x00000000u,
    0x00030005u, 0x0000000cu, 0x00000000u, 0x00030005u, 0x0000000fu, 0x00006350u, 0x00050006u, 0x0000000fu, 0x00000000u, 0x5f637273u,
    0x00007764u, 0x00050006u, 0x0000000fu, 0x00000001u, 0x5f747364u, 0x00007764u, 0x00050006u, 0x0000000fu, 0x00000002u, 0x5f78616du,
    0x00000078u, 0x00050006u, 0x0000000fu, 0x00000003u, 0x5f78616du, 0x00000079u, 0x00050006u, 0x0000000fu, 0x00000004u, 0x5f78616du,
    0x0000007au, 0x00030005u, 0x00000011u, 0x00006370u, 0x00030005u, 0x0000001au, 0x00000079u, 0x00030005u, 0x00000021u, 0x0000007au,
    0x00030005u, 0x0000002au, 0x00646162u, 0x00030005u, 0x0000003eu, 0x00007863u, 0x00030005u, 0x0000004au, 0x00007963u, 0x00030005u,
    0x00000056u, 0x00007a63u, 0x00030005u, 0x00000062u, 0x00706163u, 0x00040005u, 0x00000064u, 0x5f6f6f74u, 0x00676962u, 0x00040005u,
    0x00000089u, 0x42747344u, 0x00006675u, 0x00060006u, 0x00000089u, 0x00000000u, 0x5f747364u, 0x61746164u, 0x00000000u, 0x00030005u,
    0x0000008bu, 0x00000000u, 0x00040047u, 0x00000009u, 0x00000006u, 0x00000004u, 0x00030047u, 0x0000000au, 0x00000002u, 0x00040048u,
    0x0000000au, 0x00000000u, 0x00000018u, 0x00050048u, 0x0000000au, 0x00000000u, 0x00000023u, 0x00000000u, 0x00030047u, 0x0000000cu,
    0x00000018u, 0x00040047u, 0x0000000cu, 0x00000021u, 0x00000000u, 0x00040047u, 0x0000000cu, 0x00000022u, 0x00000000u, 0x00030047u,
    0x0000000fu, 0x00000002u, 0x00050048u, 0x0000000fu, 0x00000000u, 0x00000023u, 0x00000000u, 0x00050048u, 0x0000000fu, 0x00000001u,
    0x00000023u, 0x00000004u, 0x00050048u, 0x0000000fu, 0x00000002u, 0x00000023u, 0x00000008u, 0x00050048u, 0x0000000fu, 0x00000003u,
    0x00000023u, 0x0000000cu, 0x00050048u, 0x0000000fu, 0x00000004u, 0x00000023u, 0x00000010u, 0x00040047u, 0x00000088u, 0x00000006u,
    0x00000004u, 0x00030047u, 0x00000089u, 0x00000002u, 0x00040048u, 0x00000089u, 0x00000000u, 0x00000019u, 0x00050048u, 0x00000089u,
    0x00000000u, 0x00000023u, 0x00000000u, 0x00030047u, 0x0000008bu, 0x00000019u, 0x00040047u, 0x0000008bu, 0x00000021u, 0x00000001u,
    0x00040047u, 0x0000008bu, 0x00000022u, 0x00000000u, 0x00020013u, 0x00000002u, 0x00030021u, 0x00000003u, 0x00000002u, 0x00040015u,
    0x00000006u, 0x00000020u, 0x00000000u, 0x00040020u, 0x00000007u, 0x00000007u, 0x00000006u, 0x0003001du, 0x00000009u, 0x00000006u,
    0x0003001eu, 0x0000000au, 0x00000009u, 0x00040020u, 0x0000000bu, 0x0000000cu, 0x0000000au, 0x0004003bu, 0x0000000bu, 0x0000000cu,
    0x0000000cu, 0x00040015u, 0x0000000du, 0x00000020u, 0x00000001u, 0x0004002bu, 0x0000000du, 0x0000000eu, 0x00000000u, 0x0007001eu,
    0x0000000fu, 0x00000006u, 0x00000006u, 0x00000006u, 0x00000006u, 0x00000006u, 0x00040020u, 0x00000010u, 0x00000009u, 0x0000000fu,
    0x0004003bu, 0x00000010u, 0x00000011u, 0x00000009u, 0x00040020u, 0x00000012u, 0x00000009u, 0x00000006u, 0x0004002bu, 0x00000006u,
    0x00000015u, 0x00000000u, 0x00040020u, 0x00000017u, 0x0000000cu, 0x00000006u, 0x0004002bu, 0x00000006u, 0x0000001du, 0x00000001u,
    0x0004002bu, 0x00000006u, 0x00000024u, 0x00000002u, 0x00020014u, 0x00000028u, 0x00040020u, 0x00000029u, 0x00000007u, 0x00000028u,
    0x0004002bu, 0x00000006u, 0x00000034u, 0x00100000u, 0x0004002bu, 0x00000006u, 0x00000038u, 0x0000ffffu, 0x0004002bu, 0x0000000du,
    0x00000045u, 0x00000002u, 0x0004002bu, 0x0000000du, 0x00000051u, 0x00000003u, 0x0004002bu, 0x0000000du, 0x0000005du, 0x00000004u,
    0x0004002bu, 0x00000006u, 0x00000063u, 0x00040000u, 0x0004002bu, 0x00000006u, 0x0000006fu, 0x00000040u, 0x0003001du, 0x00000088u,
    0x00000006u, 0x0003001eu, 0x00000089u, 0x00000088u, 0x00040020u, 0x0000008au, 0x0000000cu, 0x00000089u, 0x0004003bu, 0x0000008au,
    0x0000008bu, 0x0000000cu, 0x0004002bu, 0x0000000du, 0x0000008cu, 0x00000001u, 0x00040017u, 0x000000a2u, 0x00000006u, 0x00000003u,
    0x0006002cu, 0x000000a2u, 0x000000a3u, 0x0000001du, 0x0000001du, 0x0000001du, 0x00050036u, 0x00000002u, 0x00000004u, 0x00000000u,
    0x00000003u, 0x000200f8u, 0x00000005u, 0x0004003bu, 0x00000007u, 0x00000008u, 0x00000007u, 0x0004003bu, 0x00000007u, 0x0000001au,
    0x00000007u, 0x0004003bu, 0x00000007u, 0x00000021u, 0x00000007u, 0x0004003bu, 0x00000029u, 0x0000002au, 0x00000007u, 0x0004003bu,
    0x00000007u, 0x0000003eu, 0x00000007u, 0x0004003bu, 0x00000007u, 0x00000040u, 0x00000007u, 0x0004003bu, 0x00000007u, 0x0000004au,
    0x00000007u, 0x0004003bu, 0x00000007u, 0x0000004cu, 0x00000007u, 0x0004003bu, 0x00000007u, 0x00000056u, 0x00000007u, 0x0004003bu,
    0x00000007u, 0x00000058u, 0x00000007u, 0x0004003bu, 0x00000007u, 0x00000062u, 0x00000007u, 0x0004003bu, 0x00000029u, 0x00000064u,
    0x00000007u, 0x00050041u, 0x00000012u, 0x00000013u, 0x00000011u, 0x0000000eu, 0x0004003du, 0x00000006u, 0x00000014u, 0x00000013u,
    0x00050080u, 0x00000006u, 0x00000016u, 0x00000014u, 0x00000015u, 0x00060041u, 0x00000017u, 0x00000018u, 0x0000000cu, 0x0000000eu,
    0x00000016u, 0x0004003du, 0x00000006u, 0x00000019u, 0x00000018u, 0x0003003eu, 0x00000008u, 0x00000019u, 0x00050041u, 0x00000012u,
    0x0000001bu, 0x00000011u, 0x0000000eu, 0x0004003du, 0x00000006u, 0x0000001cu, 0x0000001bu, 0x00050080u, 0x00000006u, 0x0000001eu,
    0x0000001cu, 0x0000001du, 0x00060041u, 0x00000017u, 0x0000001fu, 0x0000000cu, 0x0000000eu, 0x0000001eu, 0x0004003du, 0x00000006u,
    0x00000020u, 0x0000001fu, 0x0003003eu, 0x0000001au, 0x00000020u, 0x00050041u, 0x00000012u, 0x00000022u, 0x00000011u, 0x0000000eu,
    0x0004003du, 0x00000006u, 0x00000023u, 0x00000022u, 0x00050080u, 0x00000006u, 0x00000025u, 0x00000023u, 0x00000024u, 0x00060041u,
    0x00000017u, 0x00000026u, 0x0000000cu, 0x0000000eu, 0x00000025u, 0x0004003du, 0x00000006u, 0x00000027u, 0x00000026u, 0x0003003eu,
    0x00000021u, 0x00000027u, 0x0004003du, 0x00000006u, 0x0000002bu, 0x00000008u, 0x000500aau, 0x00000028u, 0x0000002cu, 0x0000002bu,
    0x00000015u, 0x0004003du, 0x00000006u, 0x0000002du, 0x0000001au, 0x000500aau, 0x00000028u, 0x0000002eu, 0x0000002du, 0x00000015u,
    0x000500a6u, 0x00000028u, 0x0000002fu, 0x0000002cu, 0x0000002eu, 0x0004003du, 0x00000006u, 0x00000030u, 0x00000021u, 0x000500aau,
    0x00000028u, 0x00000031u, 0x00000030u, 0x00000015u, 0x000500a6u, 0x00000028u, 0x00000032u, 0x0000002fu, 0x00000031u, 0x0004003du,
    0x00000006u, 0x00000033u, 0x00000008u, 0x000500acu, 0x00000028u, 0x00000035u, 0x00000033u, 0x00000034u, 0x000500a6u, 0x00000028u,
    0x00000036u, 0x00000032u, 0x00000035u, 0x0004003du, 0x00000006u, 0x00000037u, 0x0000001au, 0x000500acu, 0x00000028u, 0x00000039u,
    0x00000037u, 0x00000038u, 0x000500a6u, 0x00000028u, 0x0000003au, 0x00000036u, 0x00000039u, 0x0004003du, 0x00000006u, 0x0000003bu,
    0x00000021u, 0x000500acu, 0x00000028u, 0x0000003cu, 0x0000003bu, 0x00000038u, 0x000500a6u, 0x00000028u, 0x0000003du, 0x0000003au,
    0x0000003cu, 0x0003003eu, 0x0000002au, 0x0000003du, 0x0004003du, 0x00000028u, 0x0000003fu, 0x0000002au, 0x000300f7u, 0x00000042u,
    0x00000000u, 0x000400fau, 0x0000003fu, 0x00000041u, 0x00000043u, 0x000200f8u, 0x00000041u, 0x0003003eu, 0x00000040u, 0x00000015u,
    0x000200f9u, 0x00000042u, 0x000200f8u, 0x00000043u, 0x0004003du, 0x00000006u, 0x00000044u, 0x00000008u, 0x00050041u, 0x00000012u,
    0x00000046u, 0x00000011u, 0x00000045u, 0x0004003du, 0x00000006u, 0x00000047u, 0x00000046u, 0x0007000cu, 0x00000006u, 0x00000048u,
    0x00000001u, 0x00000026u, 0x00000044u, 0x00000047u, 0x0003003eu, 0x00000040u, 0x00000048u, 0x000200f9u, 0x00000042u, 0x000200f8u,
    0x00000042u, 0x0004003du, 0x00000006u, 0x00000049u, 0x00000040u, 0x0003003eu, 0x0000003eu, 0x00000049u, 0x0004003du, 0x00000028u,
    0x0000004bu, 0x0000002au, 0x000300f7u, 0x0000004eu, 0x00000000u, 0x000400fau, 0x0000004bu, 0x0000004du, 0x0000004fu, 0x000200f8u,
    0x0000004du, 0x0003003eu, 0x0000004cu, 0x00000015u, 0x000200f9u, 0x0000004eu, 0x000200f8u, 0x0000004fu, 0x0004003du, 0x00000006u,
    0x00000050u, 0x0000001au, 0x00050041u, 0x00000012u, 0x00000052u, 0x00000011u, 0x00000051u, 0x0004003du, 0x00000006u, 0x00000053u,
    0x00000052u, 0x0007000cu, 0x00000006u, 0x00000054u, 0x00000001u, 0x00000026u, 0x00000050u, 0x00000053u, 0x0003003eu, 0x0000004cu,
    0x00000054u, 0x000200f9u, 0x0000004eu, 0x000200f8u, 0x0000004eu, 0x0004003du, 0x00000006u, 0x00000055u, 0x0000004cu, 0x0003003eu,
    0x0000004au, 0x00000055u, 0x0004003du, 0x00000028u, 0x00000057u, 0x0000002au, 0x000300f7u, 0x0000005au, 0x00000000u, 0x000400fau,
    0x00000057u, 0x00000059u, 0x0000005bu, 0x000200f8u, 0x00000059u, 0x0003003eu, 0x00000058u, 0x00000015u, 0x000200f9u, 0x0000005au,
    0x000200f8u, 0x0000005bu, 0x0004003du, 0x00000006u, 0x0000005cu, 0x00000021u, 0x00050041u, 0x00000012u, 0x0000005eu, 0x00000011u,
    0x0000005du, 0x0004003du, 0x00000006u, 0x0000005fu, 0x0000005eu, 0x0007000cu, 0x00000006u, 0x00000060u, 0x00000001u, 0x00000026u,
    0x0000005cu, 0x0000005fu, 0x0003003eu, 0x00000058u, 0x00000060u, 0x000200f9u, 0x0000005au, 0x000200f8u, 0x0000005au, 0x0004003du,
    0x00000006u, 0x00000061u, 0x00000058u, 0x0003003eu, 0x00000056u, 0x00000061u, 0x0003003eu, 0x00000062u, 0x00000063u, 0x0004003du,
    0x00000028u, 0x00000065u, 0x0000002au, 0x0004003du, 0x00000006u, 0x00000066u, 0x0000003eu, 0x0004003du, 0x00000006u, 0x00000067u,
    0x00000062u, 0x000500acu, 0x00000028u, 0x00000068u, 0x00000066u, 0x00000067u, 0x000500a6u, 0x00000028u, 0x00000069u, 0x00000065u,
    0x00000068u, 0x0004003du, 0x00000006u, 0x0000006au, 0x0000004au, 0x0004003du, 0x00000006u, 0x0000006bu, 0x00000062u, 0x000500acu,
    0x00000028u, 0x0000006cu, 0x0000006au, 0x0000006bu, 0x000500a6u, 0x00000028u, 0x0000006du, 0x00000069u, 0x0000006cu, 0x0004003du,
    0x00000006u, 0x0000006eu, 0x00000056u, 0x000500acu, 0x00000028u, 0x00000070u, 0x0000006eu, 0x0000006fu, 0x000500a6u, 0x00000028u,
    0x00000071u, 0x0000006du, 0x00000070u, 0x000400a8u, 0x00000028u, 0x00000072u, 0x00000071u, 0x000300f7u, 0x00000074u, 0x00000000u,
    0x000400fau, 0x00000072u, 0x00000073u, 0x00000074u, 0x000200f8u, 0x00000073u, 0x0004003du, 0x00000006u, 0x00000075u, 0x0000003eu,
    0x0004003du, 0x00000006u, 0x00000076u, 0x00000062u, 0x0004003du, 0x00000006u, 0x00000077u, 0x0000004au, 0x0007000cu, 0x00000006u,
    0x00000078u, 0x00000001u, 0x00000029u, 0x00000077u, 0x0000001du, 0x00050086u, 0x00000006u, 0x00000079u, 0x00000076u, 0x00000078u,
    0x000500acu, 0x00000028u, 0x0000007au, 0x00000075u, 0x00000079u, 0x000200f9u, 0x00000074u, 0x000200f8u, 0x00000074u, 0x000700f5u,
    0x00000028u, 0x0000007bu, 0x00000071u, 0x0000005au, 0x0000007au, 0x00000073u, 0x000400a8u, 0x00000028u, 0x0000007cu, 0x0000007bu,
    0x000300f7u, 0x0000007eu, 0x00000000u, 0x000400fau, 0x0000007cu, 0x0000007du, 0x0000007eu, 0x000200f8u, 0x0000007du, 0x0004003du,
    0x00000006u, 0x0000007fu, 0x0000003eu, 0x0004003du, 0x00000006u, 0x00000080u, 0x0000004au, 0x00050084u, 0x00000006u, 0x00000081u,
    0x0000007fu, 0x00000080u, 0x0004003du, 0x00000006u, 0x00000082u, 0x00000062u, 0x0004003du, 0x00000006u, 0x00000083u, 0x00000056u,
    0x0007000cu, 0x00000006u, 0x00000084u, 0x00000001u, 0x00000029u, 0x00000083u, 0x0000001du, 0x00050086u, 0x00000006u, 0x00000085u,
    0x00000082u, 0x00000084u, 0x000500acu, 0x00000028u, 0x00000086u, 0x00000081u, 0x00000085u, 0x000200f9u, 0x0000007eu, 0x000200f8u,
    0x0000007eu, 0x000700f5u, 0x00000028u, 0x00000087u, 0x0000007bu, 0x00000074u, 0x00000086u, 0x0000007du, 0x0003003eu, 0x00000064u,
    0x00000087u, 0x00050041u, 0x00000012u, 0x0000008du, 0x00000011u, 0x0000008cu, 0x0004003du, 0x00000006u, 0x0000008eu, 0x0000008du,
    0x00050080u, 0x00000006u, 0x0000008fu, 0x0000008eu, 0x00000015u, 0x0004003du, 0x00000028u, 0x00000090u, 0x00000064u, 0x0004003du,
    0x00000006u, 0x00000091u, 0x0000003eu, 0x000600a9u, 0x00000006u, 0x00000092u, 0x00000090u, 0x00000015u, 0x00000091u, 0x00060041u,
    0x00000017u, 0x00000093u, 0x0000008bu, 0x0000000eu, 0x0000008fu, 0x0003003eu, 0x00000093u, 0x00000092u, 0x00050041u, 0x00000012u,
    0x00000094u, 0x00000011u, 0x0000008cu, 0x0004003du, 0x00000006u, 0x00000095u, 0x00000094u, 0x00050080u, 0x00000006u, 0x00000096u,
    0x00000095u, 0x0000001du, 0x0004003du, 0x00000028u, 0x00000097u, 0x00000064u, 0x0004003du, 0x00000006u, 0x00000098u, 0x0000004au,
    0x000600a9u, 0x00000006u, 0x00000099u, 0x00000097u, 0x00000015u, 0x00000098u, 0x00060041u, 0x00000017u, 0x0000009au, 0x0000008bu,
    0x0000000eu, 0x00000096u, 0x0003003eu, 0x0000009au, 0x00000099u, 0x00050041u, 0x00000012u, 0x0000009bu, 0x00000011u, 0x0000008cu,
    0x0004003du, 0x00000006u, 0x0000009cu, 0x0000009bu, 0x00050080u, 0x00000006u, 0x0000009du, 0x0000009cu, 0x00000024u, 0x0004003du,
    0x00000028u, 0x0000009eu, 0x00000064u, 0x0004003du, 0x00000006u, 0x0000009fu, 0x00000056u, 0x000600a9u, 0x00000006u, 0x000000a0u,
    0x0000009eu, 0x00000015u, 0x0000009fu, 0x00060041u, 0x00000017u, 0x000000a1u, 0x0000008bu, 0x0000000eu, 0x0000009du, 0x0003003eu,
    0x000000a1u, 0x000000a0u, 0x000100fdu, 0x00010038u,
};

// Fase 26 Bloque 3: micro-compute sanitizador anti-TDR para `DRAW_INDIRECT` / `DRAW_INDEX_INDIRECT`.
// Compilado con `glslangValidator -V --target-env vulkan1.3` y validado con `spirv-val --target-env vulkan1.3`.
static constexpr std::uint32_t kIndirectDrawSanitizeSpv[974] = {
    0x07230203u, 0x00010600u, 0x0008000bu, 0x0000009bu, 0x00000000u, 0x00020011u, 0x00000001u, 0x0006000bu,
    0x00000001u, 0x4c534c47u, 0x6474732eu, 0x3035342eu, 0x00000000u, 0x0003000eu, 0x00000000u, 0x00000001u,
    0x0008000fu, 0x00000005u, 0x00000004u, 0x6e69616du, 0x00000000u, 0x0000000cu, 0x00000011u, 0x00000055u,
    0x00060010u, 0x00000004u, 0x00000011u, 0x00000001u, 0x00000001u, 0x00000001u, 0x00030003u, 0x00000002u,
    0x000001c2u, 0x00040005u, 0x00000004u, 0x6e69616du, 0x00000000u, 0x00030005u, 0x00000008u, 0x00746e63u,
    0x00040005u, 0x0000000au, 0x42637253u, 0x00006675u, 0x00060006u, 0x0000000au, 0x00000000u, 0x5f637273u,
    0x61746164u, 0x00000000u, 0x00030005u, 0x0000000cu, 0x00000000u, 0x00030005u, 0x0000000fu, 0x00006350u,
    0x00050006u, 0x0000000fu, 0x00000000u, 0x5f637273u, 0x00007764u, 0x00050006u, 0x0000000fu, 0x00000001u,
    0x5f747364u, 0x00007764u, 0x00060006u, 0x0000000fu, 0x00000002u, 0x695f7369u, 0x7865646eu, 0x00006465u,
    0x00060006u, 0x0000000fu, 0x00000003u, 0x5f78616du, 0x6e756f63u, 0x00000074u, 0x00070006u, 0x0000000fu,
    0x00000004u, 0x5f78616du, 0x74736e69u, 0x65636e61u, 0x00000073u, 0x00030005u, 0x00000011u, 0x00006370u,
    0x00040005u, 0x0000001au, 0x74736e69u, 0x00000000u, 0x00040005u, 0x00000021u, 0x73726966u, 0x00000074u,
    0x00040005u, 0x0000002fu, 0x5f787476u, 0x0066666fu, 0x00030005u, 0x0000003eu, 0x006d6572u, 0x00040005u,
    0x00000053u, 0x42747344u, 0x00006675u, 0x00060006u, 0x00000053u, 0x00000000u, 0x5f747364u, 0x61746164u,
    0x00000000u, 0x00030005u, 0x00000055u, 0x00000000u, 0x00040047u, 0x00000009u, 0x00000006u, 0x00000004u,
    0x00030047u, 0x0000000au, 0x00000002u, 0x00040048u, 0x0000000au, 0x00000000u, 0x00000018u, 0x00050048u,
    0x0000000au, 0x00000000u, 0x00000023u, 0x00000000u, 0x00030047u, 0x0000000cu, 0x00000018u, 0x00040047u,
    0x0000000cu, 0x00000021u, 0x00000000u, 0x00040047u, 0x0000000cu, 0x00000022u, 0x00000000u, 0x00030047u,
    0x0000000fu, 0x00000002u, 0x00050048u, 0x0000000fu, 0x00000000u, 0x00000023u, 0x00000000u, 0x00050048u,
    0x0000000fu, 0x00000001u, 0x00000023u, 0x00000004u, 0x00050048u, 0x0000000fu, 0x00000002u, 0x00000023u,
    0x00000008u, 0x00050048u, 0x0000000fu, 0x00000003u, 0x00000023u, 0x0000000cu, 0x00050048u, 0x0000000fu,
    0x00000004u, 0x00000023u, 0x00000010u, 0x00040047u, 0x00000052u, 0x00000006u, 0x00000004u, 0x00030047u,
    0x00000053u, 0x00000002u, 0x00040048u, 0x00000053u, 0x00000000u, 0x00000019u, 0x00050048u, 0x00000053u,
    0x00000000u, 0x00000023u, 0x00000000u, 0x00030047u, 0x00000055u, 0x00000019u, 0x00040047u, 0x00000055u,
    0x00000021u, 0x00000001u, 0x00040047u, 0x00000055u, 0x00000022u, 0x00000000u, 0x00020013u, 0x00000002u,
    0x00030021u, 0x00000003u, 0x00000002u, 0x00040015u, 0x00000006u, 0x00000020u, 0x00000000u, 0x00040020u,
    0x00000007u, 0x00000007u, 0x00000006u, 0x0003001du, 0x00000009u, 0x00000006u, 0x0003001eu, 0x0000000au,
    0x00000009u, 0x00040020u, 0x0000000bu, 0x0000000cu, 0x0000000au, 0x0004003bu, 0x0000000bu, 0x0000000cu,
    0x0000000cu, 0x00040015u, 0x0000000du, 0x00000020u, 0x00000001u, 0x0004002bu, 0x0000000du, 0x0000000eu,
    0x00000000u, 0x0007001eu, 0x0000000fu, 0x00000006u, 0x00000006u, 0x00000006u, 0x00000006u, 0x00000006u,
    0x00040020u, 0x00000010u, 0x00000009u, 0x0000000fu, 0x0004003bu, 0x00000010u, 0x00000011u, 0x00000009u,
    0x00040020u, 0x00000012u, 0x00000009u, 0x00000006u, 0x0004002bu, 0x00000006u, 0x00000015u, 0x00000000u,
    0x00040020u, 0x00000017u, 0x0000000cu, 0x00000006u, 0x0004002bu, 0x00000006u, 0x0000001du, 0x00000001u,
    0x0004002bu, 0x00000006u, 0x00000024u, 0x00000002u, 0x0004002bu, 0x0000000du, 0x00000028u, 0x00000002u,
    0x00020014u, 0x0000002bu, 0x0004002bu, 0x00000006u, 0x00000032u, 0x00000003u, 0x0004002bu, 0x0000000du,
    0x00000037u, 0x00000003u, 0x0004002bu, 0x0000000du, 0x0000004au, 0x00000004u, 0x0003001du, 0x00000052u,
    0x00000006u, 0x0003001eu, 0x00000053u, 0x00000052u, 0x00040020u, 0x00000054u, 0x0000000cu, 0x00000053u,
    0x0004003bu, 0x00000054u, 0x00000055u, 0x0000000cu, 0x0004002bu, 0x0000000du, 0x00000056u, 0x00000001u,
    0x0004002bu, 0x00000006u, 0x0000006du, 0x00000004u, 0x0004002bu, 0x00000006u, 0x00000082u, 0x00100000u,
    0x00040017u, 0x00000099u, 0x00000006u, 0x00000003u, 0x0006002cu, 0x00000099u, 0x0000009au, 0x0000001du,
    0x0000001du, 0x0000001du, 0x00050036u, 0x00000002u, 0x00000004u, 0x00000000u, 0x00000003u, 0x000200f8u,
    0x00000005u, 0x0004003bu, 0x00000007u, 0x00000008u, 0x00000007u, 0x0004003bu, 0x00000007u, 0x0000001au,
    0x00000007u, 0x0004003bu, 0x00000007u, 0x00000021u, 0x00000007u, 0x0004003bu, 0x00000007u, 0x0000002fu,
    0x00000007u, 0x0004003bu, 0x00000007u, 0x0000003eu, 0x00000007u, 0x00050041u, 0x00000012u, 0x00000013u,
    0x00000011u, 0x0000000eu, 0x0004003du, 0x00000006u, 0x00000014u, 0x00000013u, 0x00050080u, 0x00000006u,
    0x00000016u, 0x00000014u, 0x00000015u, 0x00060041u, 0x00000017u, 0x00000018u, 0x0000000cu, 0x0000000eu,
    0x00000016u, 0x0004003du, 0x00000006u, 0x00000019u, 0x00000018u, 0x0003003eu, 0x00000008u, 0x00000019u,
    0x00050041u, 0x00000012u, 0x0000001bu, 0x00000011u, 0x0000000eu, 0x0004003du, 0x00000006u, 0x0000001cu,
    0x0000001bu, 0x00050080u, 0x00000006u, 0x0000001eu, 0x0000001cu, 0x0000001du, 0x00060041u, 0x00000017u,
    0x0000001fu, 0x0000000cu, 0x0000000eu, 0x0000001eu, 0x0004003du, 0x00000006u, 0x00000020u, 0x0000001fu,
    0x0003003eu, 0x0000001au, 0x00000020u, 0x00050041u, 0x00000012u, 0x00000022u, 0x00000011u, 0x0000000eu,
    0x0004003du, 0x00000006u, 0x00000023u, 0x00000022u, 0x00050080u, 0x00000006u, 0x00000025u, 0x00000023u,
    0x00000024u, 0x00060041u, 0x00000017u, 0x00000026u, 0x0000000cu, 0x0000000eu, 0x00000025u, 0x0004003du,
    0x00000006u, 0x00000027u, 0x00000026u, 0x0003003eu, 0x00000021u, 0x00000027u, 0x00050041u, 0x00000012u,
    0x00000029u, 0x00000011u, 0x00000028u, 0x0004003du, 0x00000006u, 0x0000002au, 0x00000029u, 0x000500abu,
    0x0000002bu, 0x0000002cu, 0x0000002au, 0x00000015u, 0x000300f7u, 0x0000002eu, 0x00000000u, 0x000400fau,
    0x0000002cu, 0x0000002du, 0x00000070u, 0x000200f8u, 0x0000002du, 0x00050041u, 0x00000012u, 0x00000030u,
    0x00000011u, 0x0000000eu, 0x0004003du, 0x00000006u, 0x00000031u, 0x00000030u, 0x00050080u, 0x00000006u,
    0x00000033u, 0x00000031u, 0x00000032u, 0x00060041u, 0x00000017u, 0x00000034u, 0x0000000cu, 0x0000000eu,
    0x00000033u, 0x0004003du, 0x00000006u, 0x00000035u, 0x00000034u, 0x0003003eu, 0x0000002fu, 0x00000035u,
    0x0004003du, 0x00000006u, 0x00000036u, 0x00000021u, 0x00050041u, 0x00000012u, 0x00000038u, 0x00000011u,
    0x00000037u, 0x0004003du, 0x00000006u, 0x00000039u, 0x00000038u, 0x000500aeu, 0x0000002bu, 0x0000003au,
    0x00000036u, 0x00000039u, 0x000300f7u, 0x0000003cu, 0x00000000u, 0x000400fau, 0x0000003au, 0x0000003bu,
    0x0000003du, 0x000200f8u, 0x0000003bu, 0x0003003eu, 0x00000008u, 0x00000015u, 0x0003003eu, 0x00000021u,
    0x00000015u, 0x000200f9u, 0x0000003cu, 0x000200f8u, 0x0000003du, 0x00050041u, 0x00000012u, 0x0000003fu,
    0x00000011u, 0x00000037u, 0x0004003du, 0x00000006u, 0x00000040u, 0x0000003fu, 0x0004003du, 0x00000006u,
    0x00000041u, 0x00000021u, 0x00050082u, 0x00000006u, 0x00000042u, 0x00000040u, 0x00000041u, 0x0003003eu,
    0x0000003eu, 0x00000042u, 0x0004003du, 0x00000006u, 0x00000043u, 0x00000008u, 0x0004003du, 0x00000006u,
    0x00000044u, 0x0000003eu, 0x000500acu, 0x0000002bu, 0x00000045u, 0x00000043u, 0x00000044u, 0x000300f7u,
    0x00000047u, 0x00000000u, 0x000400fau, 0x00000045u, 0x00000046u, 0x00000047u, 0x000200f8u, 0x00000046u,
    0x0004003du, 0x00000006u, 0x00000048u, 0x0000003eu, 0x0003003eu, 0x00000008u, 0x00000048u, 0x000200f9u,
    0x00000047u, 0x000200f8u, 0x00000047u, 0x000200f9u, 0x0000003cu, 0x000200f8u, 0x0000003cu, 0x0004003du,
    0x00000006u, 0x00000049u, 0x0000001au, 0x00050041u, 0x00000012u, 0x0000004bu, 0x00000011u, 0x0000004au,
    0x0004003du, 0x00000006u, 0x0000004cu, 0x0000004bu, 0x000500acu, 0x0000002bu, 0x0000004du, 0x00000049u,
    0x0000004cu, 0x000300f7u, 0x0000004fu, 0x00000000u, 0x000400fau, 0x0000004du, 0x0000004eu, 0x0000004fu,
    0x000200f8u, 0x0000004eu, 0x00050041u, 0x00000012u, 0x00000050u, 0x00000011u, 0x0000004au, 0x0004003du,
    0x00000006u, 0x00000051u, 0x00000050u, 0x0003003eu, 0x0000001au, 0x00000051u, 0x000200f9u, 0x0000004fu,
    0x000200f8u, 0x0000004fu, 0x00050041u, 0x00000012u, 0x00000057u, 0x00000011u, 0x00000056u, 0x0004003du,
    0x00000006u, 0x00000058u, 0x00000057u, 0x00050080u, 0x00000006u, 0x00000059u, 0x00000058u, 0x00000015u,
    0x0004003du, 0x00000006u, 0x0000005au, 0x00000008u, 0x00060041u, 0x00000017u, 0x0000005bu, 0x00000055u,
    0x0000000eu, 0x00000059u, 0x0003003eu, 0x0000005bu, 0x0000005au, 0x00050041u, 0x00000012u, 0x0000005cu,
    0x00000011u, 0x00000056u, 0x0004003du, 0x00000006u, 0x0000005du, 0x0000005cu, 0x00050080u, 0x00000006u,
    0x0000005eu, 0x0000005du, 0x0000001du, 0x0004003du, 0x00000006u, 0x0000005fu, 0x0000001au, 0x00060041u,
    0x00000017u, 0x00000060u, 0x00000055u, 0x0000000eu, 0x0000005eu, 0x0003003eu, 0x00000060u, 0x0000005fu,
    0x00050041u, 0x00000012u, 0x00000061u, 0x00000011u, 0x00000056u, 0x0004003du, 0x00000006u, 0x00000062u,
    0x00000061u, 0x00050080u, 0x00000006u, 0x00000063u, 0x00000062u, 0x00000024u, 0x0004003du, 0x00000006u,
    0x00000064u, 0x00000021u, 0x00060041u, 0x00000017u, 0x00000065u, 0x00000055u, 0x0000000eu, 0x00000063u,
    0x0003003eu, 0x00000065u, 0x00000064u, 0x00050041u, 0x00000012u, 0x00000066u, 0x00000011u, 0x00000056u,
    0x0004003du, 0x00000006u, 0x00000067u, 0x00000066u, 0x00050080u, 0x00000006u, 0x00000068u, 0x00000067u,
    0x00000032u, 0x0004003du, 0x00000006u, 0x00000069u, 0x0000002fu, 0x00060041u, 0x00000017u, 0x0000006au,
    0x00000055u, 0x0000000eu, 0x00000068u, 0x0003003eu, 0x0000006au, 0x00000069u, 0x00050041u, 0x00000012u,
    0x0000006bu, 0x00000011u, 0x00000056u, 0x0004003du, 0x00000006u, 0x0000006cu, 0x0000006bu, 0x00050080u,
    0x00000006u, 0x0000006eu, 0x0000006cu, 0x0000006du, 0x00060041u, 0x00000017u, 0x0000006fu, 0x00000055u,
    0x0000000eu, 0x0000006eu, 0x0003003eu, 0x0000006fu, 0x00000015u, 0x000200f9u, 0x0000002eu, 0x000200f8u,
    0x00000070u, 0x0004003du, 0x00000006u, 0x00000071u, 0x00000008u, 0x00050041u, 0x00000012u, 0x00000072u,
    0x00000011u, 0x00000037u, 0x0004003du, 0x00000006u, 0x00000073u, 0x00000072u, 0x000500acu, 0x0000002bu,
    0x00000074u, 0x00000071u, 0x00000073u, 0x000300f7u, 0x00000076u, 0x00000000u, 0x000400fau, 0x00000074u,
    0x00000075u, 0x00000076u, 0x000200f8u, 0x00000075u, 0x00050041u, 0x00000012u, 0x00000077u, 0x00000011u,
    0x00000037u, 0x0004003du, 0x00000006u, 0x00000078u, 0x00000077u, 0x0003003eu, 0x00000008u, 0x00000078u,
    0x000200f9u, 0x00000076u, 0x000200f8u, 0x00000076u, 0x0004003du, 0x00000006u, 0x00000079u, 0x0000001au,
    0x00050041u, 0x00000012u, 0x0000007au, 0x00000011u, 0x0000004au, 0x0004003du, 0x00000006u, 0x0000007bu,
    0x0000007au, 0x000500acu, 0x0000002bu, 0x0000007cu, 0x00000079u, 0x0000007bu, 0x000300f7u, 0x0000007eu,
    0x00000000u, 0x000400fau, 0x0000007cu, 0x0000007du, 0x0000007eu, 0x000200f8u, 0x0000007du, 0x00050041u,
    0x00000012u, 0x0000007fu, 0x00000011u, 0x0000004au, 0x0004003du, 0x00000006u, 0x00000080u, 0x0000007fu,
    0x0003003eu, 0x0000001au, 0x00000080u, 0x000200f9u, 0x0000007eu, 0x000200f8u, 0x0000007eu, 0x0004003du,
    0x00000006u, 0x00000081u, 0x00000021u, 0x000500acu, 0x0000002bu, 0x00000083u, 0x00000081u, 0x00000082u,
    0x000300f7u, 0x00000085u, 0x00000000u, 0x000400fau, 0x00000083u, 0x00000084u, 0x00000085u, 0x000200f8u,
    0x00000084u, 0x0003003eu, 0x00000021u, 0x00000015u, 0x000200f9u, 0x00000085u, 0x000200f8u, 0x00000085u,
    0x00050041u, 0x00000012u, 0x00000086u, 0x00000011u, 0x00000056u, 0x0004003du, 0x00000006u, 0x00000087u,
    0x00000086u, 0x00050080u, 0x00000006u, 0x00000088u, 0x00000087u, 0x00000015u, 0x0004003du, 0x00000006u,
    0x00000089u, 0x00000008u, 0x00060041u, 0x00000017u, 0x0000008au, 0x00000055u, 0x0000000eu, 0x00000088u,
    0x0003003eu, 0x0000008au, 0x00000089u, 0x00050041u, 0x00000012u, 0x0000008bu, 0x00000011u, 0x00000056u,
    0x0004003du, 0x00000006u, 0x0000008cu, 0x0000008bu, 0x00050080u, 0x00000006u, 0x0000008du, 0x0000008cu,
    0x0000001du, 0x0004003du, 0x00000006u, 0x0000008eu, 0x0000001au, 0x00060041u, 0x00000017u, 0x0000008fu,
    0x00000055u, 0x0000000eu, 0x0000008du, 0x0003003eu, 0x0000008fu, 0x0000008eu, 0x00050041u, 0x00000012u,
    0x00000090u, 0x00000011u, 0x00000056u, 0x0004003du, 0x00000006u, 0x00000091u, 0x00000090u, 0x00050080u,
    0x00000006u, 0x00000092u, 0x00000091u, 0x00000024u, 0x0004003du, 0x00000006u, 0x00000093u, 0x00000021u,
    0x00060041u, 0x00000017u, 0x00000094u, 0x00000055u, 0x0000000eu, 0x00000092u, 0x0003003eu, 0x00000094u,
    0x00000093u, 0x00050041u, 0x00000012u, 0x00000095u, 0x00000011u, 0x00000056u, 0x0004003du, 0x00000006u,
    0x00000096u, 0x00000095u, 0x00050080u, 0x00000006u, 0x00000097u, 0x00000096u, 0x00000032u, 0x00060041u,
    0x00000017u, 0x00000098u, 0x00000055u, 0x0000000eu, 0x00000097u, 0x0003003eu, 0x00000098u, 0x00000015u,
    0x000200f9u, 0x0000002eu, 0x000200f8u, 0x0000002eu, 0x000100fdu, 0x00010038u,
};

// Fase 30: micro-compute sanitizador anti-TDR para `IT_DRAW_INDEX_INDIRECT_MULTI` (0x38).
static constexpr std::uint32_t kIndirectMultiDrawSanitizeSpv[1014] = {
    0x07230203u, 0x00010600u, 0x0008000bu, 0x000000a1u, 0x00000000u, 0x00020011u, 0x00000001u, 0x0006000bu, 0x00000001u, 0x4c534c47u,
    0x6474732eu, 0x3035342eu, 0x00000000u, 0x0003000eu, 0x00000000u, 0x00000001u, 0x0009000fu, 0x00000005u, 0x00000004u, 0x6e69616du,
    0x00000000u, 0x0000000bu, 0x00000013u, 0x0000003bu, 0x00000066u, 0x00060010u, 0x00000004u, 0x00000011u, 0x00000040u, 0x00000001u,
    0x00000001u, 0x00030003u, 0x00000002u, 0x000001c2u, 0x00040005u, 0x00000004u, 0x6e69616du, 0x00000000u, 0x00030005u, 0x00000008u,
    0x00646974u, 0x00080005u, 0x0000000bu, 0x475f6c67u, 0x61626f6cu, 0x766e496cu, 0x7461636fu, 0x496e6f69u, 0x00000044u, 0x00050005u,
    0x00000010u, 0x77617264u, 0x756f635fu, 0x0000746eu, 0x00030005u, 0x00000011u, 0x00006350u, 0x00050006u, 0x00000011u, 0x00000000u,
    0x5f637273u, 0x00007764u, 0x00050006u, 0x00000011u, 0x00000001u, 0x5f747364u, 0x00007764u, 0x00080006u, 0x00000011u, 0x00000002u,
    0x6e756f63u, 0x6e615f74u, 0x74735f64u, 0x65646972u, 0x0077645fu, 0x00060006u, 0x00000011u, 0x00000003u, 0x5f78616du, 0x6e756f63u,
    0x00000074u, 0x00070006u, 0x00000011u, 0x00000004u, 0x5f78616du, 0x74736e69u, 0x65636e61u, 0x00000073u, 0x00030005u, 0x00000013u,
    0x00006370u, 0x00050005u, 0x0000001bu, 0x69727473u, 0x645f6564u, 0x00000077u, 0x00030005u, 0x00000027u, 0x00000073u, 0x00030005u,
    0x0000002fu, 0x00000064u, 0x00030005u, 0x00000037u, 0x00746e63u, 0x00040005u, 0x00000039u, 0x42637253u, 0x00006675u, 0x00060006u,
    0x00000039u, 0x00000000u, 0x5f637273u, 0x61746164u, 0x00000000u, 0x00030005u, 0x0000003bu, 0x00000000u, 0x00040005u, 0x00000041u,
    0x74736e69u, 0x00000000u, 0x00040005u, 0x00000047u, 0x73726966u, 0x00000074u, 0x00040005u, 0x0000004du, 0x5f787476u, 0x0066666fu,
    0x00040005u, 0x00000064u, 0x42747344u, 0x00006675u, 0x00060006u, 0x00000064u, 0x00000000u, 0x5f747364u, 0x61746164u, 0x00000000u,
    0x00030005u, 0x00000066u, 0x00000000u, 0x00030005u, 0x00000078u, 0x006d6572u, 0x00040047u, 0x0000000bu, 0x0000000bu, 0x0000001cu,
    0x00030047u, 0x00000011u, 0x00000002u, 0x00050048u, 0x00000011u, 0x00000000u, 0x00000023u, 0x00000000u, 0x00050048u, 0x00000011u,
    0x00000001u, 0x00000023u, 0x00000004u, 0x00050048u, 0x00000011u, 0x00000002u, 0x00000023u, 0x00000008u, 0x00050048u, 0x00000011u,
    0x00000003u, 0x00000023u, 0x0000000cu, 0x00050048u, 0x00000011u, 0x00000004u, 0x00000023u, 0x00000010u, 0x00040047u, 0x00000038u,
    0x00000006u, 0x00000004u, 0x00030047u, 0x00000039u, 0x00000002u, 0x00040048u, 0x00000039u, 0x00000000u, 0x00000018u, 0x00050048u,
    0x00000039u, 0x00000000u, 0x00000023u, 0x00000000u, 0x00030047u, 0x0000003bu, 0x00000018u, 0x00040047u, 0x0000003bu, 0x00000021u,
    0x00000000u, 0x00040047u, 0x0000003bu, 0x00000022u, 0x00000000u, 0x00040047u, 0x00000063u, 0x00000006u, 0x00000004u, 0x00030047u,
    0x00000064u, 0x00000002u, 0x00040048u, 0x00000064u, 0x00000000u, 0x00000019u, 0x00050048u, 0x00000064u, 0x00000000u, 0x00000023u,
    0x00000000u, 0x00030047u, 0x00000066u, 0x00000019u, 0x00040047u, 0x00000066u, 0x00000021u, 0x00000001u, 0x00040047u, 0x00000066u,
    0x00000022u, 0x00000000u, 0x00020013u, 0x00000002u, 0x00030021u, 0x00000003u, 0x00000002u, 0x00040015u, 0x00000006u, 0x00000020u,
    0x00000000u, 0x00040020u, 0x00000007u, 0x00000007u, 0x00000006u, 0x00040017u, 0x00000009u, 0x00000006u, 0x00000003u, 0x00040020u,
    0x0000000au, 0x00000001u, 0x00000009u, 0x0004003bu, 0x0000000au, 0x0000000bu, 0x00000001u, 0x0004002bu, 0x00000006u, 0x0000000cu,
    0x00000000u, 0x00040020u, 0x0000000du, 0x00000001u, 0x00000006u, 0x0007001eu, 0x00000011u, 0x00000006u, 0x00000006u, 0x00000006u,
    0x00000006u, 0x00000006u, 0x00040020u, 0x00000012u, 0x00000009u, 0x00000011u, 0x0004003bu, 0x00000012u, 0x00000013u, 0x00000009u,
    0x00040015u, 0x00000014u, 0x00000020u, 0x00000001u, 0x0004002bu, 0x00000014u, 0x00000015u, 0x00000002u, 0x00040020u, 0x00000016u,
    0x00000009u, 0x00000006u, 0x0004002bu, 0x00000006u, 0x00000019u, 0x0000ffffu, 0x0004002bu, 0x00000006u, 0x0000001eu, 0x00000010u,
    0x00020014u, 0x00000022u, 0x0004002bu, 0x00000014u, 0x00000028u, 0x00000000u, 0x0004002bu, 0x00000014u, 0x00000030u, 0x00000001u,
    0x0004002bu, 0x00000006u, 0x00000034u, 0x00000005u, 0x0003001du, 0x00000038u, 0x00000006u, 0x0003001eu, 0x00000039u, 0x00000038u,
    0x00040020u, 0x0000003au, 0x0000000cu, 0x00000039u, 0x0004003bu, 0x0000003au, 0x0000003bu, 0x0000000cu, 0x00040020u, 0x0000003eu,
    0x0000000cu, 0x00000006u, 0x0004002bu, 0x00000006u, 0x00000043u, 0x00000001u, 0x0004002bu, 0x00000006u, 0x00000049u, 0x00000002u,
    0x0004002bu, 0x00000006u, 0x0000004fu, 0x00000003u, 0x0004002bu, 0x00000014u, 0x0000005cu, 0x00000003u, 0x0003001du, 0x00000063u,
    0x00000006u, 0x0003001eu, 0x00000064u, 0x00000063u, 0x00040020u, 0x00000065u, 0x0000000cu, 0x00000064u, 0x0004003bu, 0x00000065u,
    0x00000066u, 0x0000000cu, 0x0004002bu, 0x00000006u, 0x00000074u, 0x00000004u, 0x0004002bu, 0x00000014u, 0x00000084u, 0x00000004u,
    0x0004002bu, 0x00000006u, 0x0000009fu, 0x00000040u, 0x0006002cu, 0x00000009u, 0x000000a0u, 0x0000009fu, 0x00000043u, 0x00000043u,
    0x00050036u, 0x00000002u, 0x00000004u, 0x00000000u, 0x00000003u, 0x000200f8u, 0x00000005u, 0x0004003bu, 0x00000007u, 0x00000008u,
    0x00000007u, 0x0004003bu, 0x00000007u, 0x00000010u, 0x00000007u, 0x0004003bu, 0x00000007u, 0x0000001bu, 0x00000007u, 0x0004003bu,
    0x00000007u, 0x00000027u, 0x00000007u, 0x0004003bu, 0x00000007u, 0x0000002fu, 0x00000007u, 0x0004003bu, 0x00000007u, 0x00000037u,
    0x00000007u, 0x0004003bu, 0x00000007u, 0x00000041u, 0x00000007u, 0x0004003bu, 0x00000007u, 0x00000047u, 0x00000007u, 0x0004003bu,
    0x00000007u, 0x0000004du, 0x00000007u, 0x0004003bu, 0x00000007u, 0x00000078u, 0x00000007u, 0x00050041u, 0x0000000du, 0x0000000eu,
    0x0000000bu, 0x0000000cu, 0x0004003du, 0x00000006u, 0x0000000fu, 0x0000000eu, 0x0003003eu, 0x00000008u, 0x0000000fu, 0x00050041u,
    0x00000016u, 0x00000017u, 0x00000013u, 0x00000015u, 0x0004003du, 0x00000006u, 0x00000018u, 0x00000017u, 0x000500c7u, 0x00000006u,
    0x0000001au, 0x00000018u, 0x00000019u, 0x0003003eu, 0x00000010u, 0x0000001au, 0x00050041u, 0x00000016u, 0x0000001cu, 0x00000013u,
    0x00000015u, 0x0004003du, 0x00000006u, 0x0000001du, 0x0000001cu, 0x000500c2u, 0x00000006u, 0x0000001fu, 0x0000001du, 0x0000001eu,
    0x0003003eu, 0x0000001bu, 0x0000001fu, 0x0004003du, 0x00000006u, 0x00000020u, 0x00000008u, 0x0004003du, 0x00000006u, 0x00000021u,
    0x00000010u, 0x000500aeu, 0x00000022u, 0x00000023u, 0x00000020u, 0x00000021u, 0x000300f7u, 0x00000025u, 0x00000000u, 0x000400fau,
    0x00000023u, 0x00000024u, 0x00000025u, 0x000200f8u, 0x00000024u, 0x000100fdu, 0x000200f8u, 0x00000025u, 0x00050041u, 0x00000016u,
    0x00000029u, 0x00000013u, 0x00000028u, 0x0004003du, 0x00000006u, 0x0000002au, 0x00000029u, 0x0004003du, 0x00000006u, 0x0000002bu,
    0x00000008u, 0x0004003du, 0x00000006u, 0x0000002cu, 0x0000001bu, 0x00050084u, 0x00000006u, 0x0000002du, 0x0000002bu, 0x0000002cu,
    0x00050080u, 0x00000006u, 0x0000002eu, 0x0000002au, 0x0000002du, 0x0003003eu, 0x00000027u, 0x0000002eu, 0x00050041u, 0x00000016u,
    0x00000031u, 0x00000013u, 0x00000030u, 0x0004003du, 0x00000006u, 0x00000032u, 0x00000031u, 0x0004003du, 0x00000006u, 0x00000033u,
    0x00000008u, 0x00050084u, 0x00000006u, 0x00000035u, 0x00000033u, 0x00000034u, 0x00050080u, 0x00000006u, 0x00000036u, 0x00000032u,
    0x00000035u, 0x0003003eu, 0x0000002fu, 0x00000036u, 0x0004003du, 0x00000006u, 0x0000003cu, 0x00000027u, 0x00050080u, 0x00000006u,
    0x0000003du, 0x0000003cu, 0x0000000cu, 0x00060041u, 0x0000003eu, 0x0000003fu, 0x0000003bu, 0x00000028u, 0x0000003du, 0x0004003du,
    0x00000006u, 0x00000040u, 0x0000003fu, 0x0003003eu, 0x00000037u, 0x00000040u, 0x0004003du, 0x00000006u, 0x00000042u, 0x00000027u,
    0x00050080u, 0x00000006u, 0x00000044u, 0x00000042u, 0x00000043u, 0x00060041u, 0x0000003eu, 0x00000045u, 0x0000003bu, 0x00000028u,
    0x00000044u, 0x0004003du, 0x00000006u, 0x00000046u, 0x00000045u, 0x0003003eu, 0x00000041u, 0x00000046u, 0x0004003du, 0x00000006u,
    0x00000048u, 0x00000027u, 0x00050080u, 0x00000006u, 0x0000004au, 0x00000048u, 0x00000049u, 0x00060041u, 0x0000003eu, 0x0000004bu,
    0x0000003bu, 0x00000028u, 0x0000004au, 0x0004003du, 0x00000006u, 0x0000004cu, 0x0000004bu, 0x0003003eu, 0x00000047u, 0x0000004cu,
    0x0004003du, 0x00000006u, 0x0000004eu, 0x00000027u, 0x00050080u, 0x00000006u, 0x00000050u, 0x0000004eu, 0x0000004fu, 0x00060041u,
    0x0000003eu, 0x00000051u, 0x0000003bu, 0x00000028u, 0x00000050u, 0x0004003du, 0x00000006u, 0x00000052u, 0x00000051u, 0x0003003eu,
    0x0000004du, 0x00000052u, 0x0004003du, 0x00000006u, 0x00000053u, 0x00000037u, 0x000500aau, 0x00000022u, 0x00000054u, 0x00000053u,
    0x0000000cu, 0x0004003du, 0x00000006u, 0x00000055u, 0x00000041u, 0x000500aau, 0x00000022u, 0x00000056u, 0x00000055u, 0x0000000cu,
    0x000500a6u, 0x00000022u, 0x00000057u, 0x00000054u, 0x00000056u, 0x000400a8u, 0x00000022u, 0x00000058u, 0x00000057u, 0x000300f7u,
    0x0000005au, 0x00000000u, 0x000400fau, 0x00000058u, 0x00000059u, 0x0000005au, 0x000200f8u, 0x00000059u, 0x0004003du, 0x00000006u,
    0x0000005bu, 0x00000047u, 0x00050041u, 0x00000016u, 0x0000005du, 0x00000013u, 0x0000005cu, 0x0004003du, 0x00000006u, 0x0000005eu,
    0x0000005du, 0x000500aeu, 0x00000022u, 0x0000005fu, 0x0000005bu, 0x0000005eu, 0x000200f9u, 0x0000005au, 0x000200f8u, 0x0000005au,
    0x000700f5u, 0x00000022u, 0x00000060u, 0x00000057u, 0x00000025u, 0x0000005fu, 0x00000059u, 0x000300f7u, 0x00000062u, 0x00000000u,
    0x000400fau, 0x00000060u, 0x00000061u, 0x00000062u, 0x000200f8u, 0x00000061u, 0x0004003du, 0x00000006u, 0x00000067u, 0x0000002fu,
    0x00050080u, 0x00000006u, 0x00000068u, 0x00000067u, 0x0000000cu, 0x00060041u, 0x0000003eu, 0x00000069u, 0x00000066u, 0x00000028u,
    0x00000068u, 0x0003003eu, 0x00000069u, 0x0000000cu, 0x0004003du, 0x00000006u, 0x0000006au, 0x0000002fu, 0x00050080u, 0x00000006u,
    0x0000006bu, 0x0000006au, 0x00000043u, 0x00060041u, 0x0000003eu, 0x0000006cu, 0x00000066u, 0x00000028u, 0x0000006bu, 0x0003003eu,
    0x0000006cu, 0x0000000cu, 0x0004003du, 0x00000006u, 0x0000006du, 0x0000002fu, 0x00050080u, 0x00000006u, 0x0000006eu, 0x0000006du,
    0x00000049u, 0x00060041u, 0x0000003eu, 0x0000006fu, 0x00000066u, 0x00000028u, 0x0000006eu, 0x0003003eu, 0x0000006fu, 0x0000000cu,
    0x0004003du, 0x00000006u, 0x00000070u, 0x0000002fu, 0x00050080u, 0x00000006u, 0x00000071u, 0x00000070u, 0x0000004fu, 0x00060041u,
    0x0000003eu, 0x00000072u, 0x00000066u, 0x00000028u, 0x00000071u, 0x0003003eu, 0x00000072u, 0x0000000cu, 0x0004003du, 0x00000006u,
    0x00000073u, 0x0000002fu, 0x00050080u, 0x00000006u, 0x00000075u, 0x00000073u, 0x00000074u, 0x00060041u, 0x0000003eu, 0x00000076u,
    0x00000066u, 0x00000028u, 0x00000075u, 0x0003003eu, 0x00000076u, 0x0000000cu, 0x000100fdu, 0x000200f8u, 0x00000062u, 0x00050041u,
    0x00000016u, 0x00000079u, 0x00000013u, 0x0000005cu, 0x0004003du, 0x00000006u, 0x0000007au, 0x00000079u, 0x0004003du, 0x00000006u,
    0x0000007bu, 0x00000047u, 0x00050082u, 0x00000006u, 0x0000007cu, 0x0000007au, 0x0000007bu, 0x0003003eu, 0x00000078u, 0x0000007cu,
    0x0004003du, 0x00000006u, 0x0000007du, 0x00000037u, 0x0004003du, 0x00000006u, 0x0000007eu, 0x00000078u, 0x000500acu, 0x00000022u,
    0x0000007fu, 0x0000007du, 0x0000007eu, 0x000300f7u, 0x00000081u, 0x00000000u, 0x000400fau, 0x0000007fu, 0x00000080u, 0x00000081u,
    0x000200f8u, 0x00000080u, 0x0004003du, 0x00000006u, 0x00000082u, 0x00000078u, 0x0003003eu, 0x00000037u, 0x00000082u, 0x000200f9u,
    0x00000081u, 0x000200f8u, 0x00000081u, 0x0004003du, 0x00000006u, 0x00000083u, 0x00000041u, 0x00050041u, 0x00000016u, 0x00000085u,
    0x00000013u, 0x00000084u, 0x0004003du, 0x00000006u, 0x00000086u, 0x00000085u, 0x000500acu, 0x00000022u, 0x00000087u, 0x00000083u,
    0x00000086u, 0x000300f7u, 0x00000089u, 0x00000000u, 0x000400fau, 0x00000087u, 0x00000088u, 0x00000089u, 0x000200f8u, 0x00000088u,
    0x00050041u, 0x00000016u, 0x0000008au, 0x00000013u, 0x00000084u, 0x0004003du, 0x00000006u, 0x0000008bu, 0x0000008au, 0x0003003eu,
    0x00000041u, 0x0000008bu, 0x000200f9u, 0x00000089u, 0x000200f8u, 0x00000089u, 0x0004003du, 0x00000006u, 0x0000008cu, 0x0000002fu,
    0x00050080u, 0x00000006u, 0x0000008du, 0x0000008cu, 0x0000000cu, 0x0004003du, 0x00000006u, 0x0000008eu, 0x00000037u, 0x00060041u,
    0x0000003eu, 0x0000008fu, 0x00000066u, 0x00000028u, 0x0000008du, 0x0003003eu, 0x0000008fu, 0x0000008eu, 0x0004003du, 0x00000006u,
    0x00000090u, 0x0000002fu, 0x00050080u, 0x00000006u, 0x00000091u, 0x00000090u, 0x00000043u, 0x0004003du, 0x00000006u, 0x00000092u,
    0x00000041u, 0x00060041u, 0x0000003eu, 0x00000093u, 0x00000066u, 0x00000028u, 0x00000091u, 0x0003003eu, 0x00000093u, 0x00000092u,
    0x0004003du, 0x00000006u, 0x00000094u, 0x0000002fu, 0x00050080u, 0x00000006u, 0x00000095u, 0x00000094u, 0x00000049u, 0x0004003du,
    0x00000006u, 0x00000096u, 0x00000047u, 0x00060041u, 0x0000003eu, 0x00000097u, 0x00000066u, 0x00000028u, 0x00000095u, 0x0003003eu,
    0x00000097u, 0x00000096u, 0x0004003du, 0x00000006u, 0x00000098u, 0x0000002fu, 0x00050080u, 0x00000006u, 0x00000099u, 0x00000098u,
    0x0000004fu, 0x0004003du, 0x00000006u, 0x0000009au, 0x0000004du, 0x00060041u, 0x0000003eu, 0x0000009bu, 0x00000066u, 0x00000028u,
    0x00000099u, 0x0003003eu, 0x0000009bu, 0x0000009au, 0x0004003du, 0x00000006u, 0x0000009cu, 0x0000002fu, 0x00050080u, 0x00000006u,
    0x0000009du, 0x0000009cu, 0x00000074u, 0x00060041u, 0x0000003eu, 0x0000009eu, 0x00000066u, 0x00000028u, 0x0000009du, 0x0003003eu,
    0x0000009eu, 0x0000000cu, 0x000100fdu, 0x00010038u,
};

// Fase 30: micro-compute sanitizador anti-TDR para `countBuffer` de `vkCmdDrawIndexedIndirectCount`.
static constexpr std::uint32_t kIndirectCountSanitizeSpv[377] = {
    0x07230203u, 0x00010600u, 0x0008000bu, 0x0000002eu, 0x00000000u, 0x00020011u, 0x00000001u, 0x0006000bu, 0x00000001u, 0x4c534c47u,
    0x6474732eu, 0x3035342eu, 0x00000000u, 0x0003000eu, 0x00000000u, 0x00000001u, 0x0008000fu, 0x00000005u, 0x00000004u, 0x6e69616du,
    0x00000000u, 0x0000000cu, 0x00000011u, 0x00000025u, 0x00060010u, 0x00000004u, 0x00000011u, 0x00000001u, 0x00000001u, 0x00000001u,
    0x00030003u, 0x00000002u, 0x000001c2u, 0x00040005u, 0x00000004u, 0x6e69616du, 0x00000000u, 0x00040005u, 0x00000008u, 0x5f776172u,
    0x00000063u, 0x00040005u, 0x0000000au, 0x42637253u, 0x00006675u, 0x00060006u, 0x0000000au, 0x00000000u, 0x5f637273u, 0x61746164u,
    0x00000000u, 0x00030005u, 0x0000000cu, 0x00000000u, 0x00030005u, 0x0000000fu, 0x00006350u, 0x00050006u, 0x0000000fu, 0x00000000u,
    0x5f637273u, 0x00007764u, 0x00050006u, 0x0000000fu, 0x00000001u, 0x5f747364u, 0x00007764u, 0x00060006u, 0x0000000fu, 0x00000002u,
    0x5f78616du, 0x77617264u, 0x00000073u, 0x00050006u, 0x0000000fu, 0x00000003u, 0x30646170u, 0x00000000u, 0x00050006u, 0x0000000fu,
    0x00000004u, 0x31646170u, 0x00000000u, 0x00030005u, 0x00000011u, 0x00006370u, 0x00040005u, 0x00000023u, 0x42747344u, 0x00006675u,
    0x00060006u, 0x00000023u, 0x00000000u, 0x5f747364u, 0x61746164u, 0x00000000u, 0x00030005u, 0x00000025u, 0x00000000u, 0x00040047u,
    0x00000009u, 0x00000006u, 0x00000004u, 0x00030047u, 0x0000000au, 0x00000002u, 0x00040048u, 0x0000000au, 0x00000000u, 0x00000018u,
    0x00050048u, 0x0000000au, 0x00000000u, 0x00000023u, 0x00000000u, 0x00030047u, 0x0000000cu, 0x00000018u, 0x00040047u, 0x0000000cu,
    0x00000021u, 0x00000000u, 0x00040047u, 0x0000000cu, 0x00000022u, 0x00000000u, 0x00030047u, 0x0000000fu, 0x00000002u, 0x00050048u,
    0x0000000fu, 0x00000000u, 0x00000023u, 0x00000000u, 0x00050048u, 0x0000000fu, 0x00000001u, 0x00000023u, 0x00000004u, 0x00050048u,
    0x0000000fu, 0x00000002u, 0x00000023u, 0x00000008u, 0x00050048u, 0x0000000fu, 0x00000003u, 0x00000023u, 0x0000000cu, 0x00050048u,
    0x0000000fu, 0x00000004u, 0x00000023u, 0x00000010u, 0x00040047u, 0x00000022u, 0x00000006u, 0x00000004u, 0x00030047u, 0x00000023u,
    0x00000002u, 0x00040048u, 0x00000023u, 0x00000000u, 0x00000019u, 0x00050048u, 0x00000023u, 0x00000000u, 0x00000023u, 0x00000000u,
    0x00030047u, 0x00000025u, 0x00000019u, 0x00040047u, 0x00000025u, 0x00000021u, 0x00000001u, 0x00040047u, 0x00000025u, 0x00000022u,
    0x00000000u, 0x00020013u, 0x00000002u, 0x00030021u, 0x00000003u, 0x00000002u, 0x00040015u, 0x00000006u, 0x00000020u, 0x00000000u,
    0x00040020u, 0x00000007u, 0x00000007u, 0x00000006u, 0x0003001du, 0x00000009u, 0x00000006u, 0x0003001eu, 0x0000000au, 0x00000009u,
    0x00040020u, 0x0000000bu, 0x0000000cu, 0x0000000au, 0x0004003bu, 0x0000000bu, 0x0000000cu, 0x0000000cu, 0x00040015u, 0x0000000du,
    0x00000020u, 0x00000001u, 0x0004002bu, 0x0000000du, 0x0000000eu, 0x00000000u, 0x0007001eu, 0x0000000fu, 0x00000006u, 0x00000006u,
    0x00000006u, 0x00000006u, 0x00000006u, 0x00040020u, 0x00000010u, 0x00000009u, 0x0000000fu, 0x0004003bu, 0x00000010u, 0x00000011u,
    0x00000009u, 0x00040020u, 0x00000012u, 0x00000009u, 0x00000006u, 0x00040020u, 0x00000015u, 0x0000000cu, 0x00000006u, 0x0004002bu,
    0x0000000du, 0x00000019u, 0x00000002u, 0x00020014u, 0x0000001cu, 0x0003001du, 0x00000022u, 0x00000006u, 0x0003001eu, 0x00000023u,
    0x00000022u, 0x00040020u, 0x00000024u, 0x0000000cu, 0x00000023u, 0x0004003bu, 0x00000024u, 0x00000025u, 0x0000000cu, 0x0004002bu,
    0x0000000du, 0x00000026u, 0x00000001u, 0x00040017u, 0x0000002bu, 0x00000006u, 0x00000003u, 0x0004002bu, 0x00000006u, 0x0000002cu,
    0x00000001u, 0x0006002cu, 0x0000002bu, 0x0000002du, 0x0000002cu, 0x0000002cu, 0x0000002cu, 0x00050036u, 0x00000002u, 0x00000004u,
    0x00000000u, 0x00000003u, 0x000200f8u, 0x00000005u, 0x0004003bu, 0x00000007u, 0x00000008u, 0x00000007u, 0x00050041u, 0x00000012u,
    0x00000013u, 0x00000011u, 0x0000000eu, 0x0004003du, 0x00000006u, 0x00000014u, 0x00000013u, 0x00060041u, 0x00000015u, 0x00000016u,
    0x0000000cu, 0x0000000eu, 0x00000014u, 0x0004003du, 0x00000006u, 0x00000017u, 0x00000016u, 0x0003003eu, 0x00000008u, 0x00000017u,
    0x0004003du, 0x00000006u, 0x00000018u, 0x00000008u, 0x00050041u, 0x00000012u, 0x0000001au, 0x00000011u, 0x00000019u, 0x0004003du,
    0x00000006u, 0x0000001bu, 0x0000001au, 0x000500acu, 0x0000001cu, 0x0000001du, 0x00000018u, 0x0000001bu, 0x000300f7u, 0x0000001fu,
    0x00000000u, 0x000400fau, 0x0000001du, 0x0000001eu, 0x0000001fu, 0x000200f8u, 0x0000001eu, 0x00050041u, 0x00000012u, 0x00000020u,
    0x00000011u, 0x00000019u, 0x0004003du, 0x00000006u, 0x00000021u, 0x00000020u, 0x0003003eu, 0x00000008u, 0x00000021u, 0x000200f9u,
    0x0000001fu, 0x000200f8u, 0x0000001fu, 0x00050041u, 0x00000012u, 0x00000027u, 0x00000011u, 0x00000026u, 0x0004003du, 0x00000006u,
    0x00000028u, 0x00000027u, 0x0004003du, 0x00000006u, 0x00000029u, 0x00000008u, 0x00060041u, 0x00000015u, 0x0000002au, 0x00000025u,
    0x0000000eu, 0x00000028u, 0x0003003eu, 0x0000002au, 0x00000029u, 0x000100fdu, 0x00010038u,
};

} // namespace

bool VkSwapchain::evict_one_lru_depth_surface(std::uint64_t protected_va) noexcept {
    auto victim = depth_surface_cache_.end();
    for (auto it = depth_surface_cache_.begin(); it != depth_surface_cache_.end(); ++it) {
        if (it->first == protected_va || it->second.last_used_frame >= frame_counter_) {
            continue;
        }
        if (victim == depth_surface_cache_.end() ||
            it->second.last_used_frame < victim->second.last_used_frame) {
            victim = it;
        }
    }
    if (victim == depth_surface_cache_.end()) {
        return false;
    }
    const std::uint64_t victim_va = victim->first;
    for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
        if (rdna2_tex_cached_addrs_[t] == victim_va) {
            rdna2_tex_cached_addrs_[t] = 1ULL;
            rdna2_tex_cached_hashes_[t] = 0;
            rdna2_tex_cached_gens_[t] = 0;
            rdna2_tex_cached_src_w_[t] = 0;
            rdna2_tex_cached_src_h_[t] = 0;
            rdna2_tex_cached_kind_[t] = 0;
        }
    }
    invalidate_native_scratch_va(victim_va);
    for (auto sit = stencil_va_to_depth_va_.begin(); sit != stencil_va_to_depth_va_.end();) {
        if (sit->second == victim_va) {
            invalidate_native_scratch_va(sit->first);
            for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
                if (rdna2_tex_cached_addrs_[t] == sit->first) {
                    rdna2_tex_cached_addrs_[t] = 1ULL;
                    rdna2_tex_cached_hashes_[t] = 0;
                    rdna2_tex_cached_gens_[t] = 0;
                    rdna2_tex_cached_src_w_[t] = 0;
                    rdna2_tex_cached_src_h_[t] = 0;
                    rdna2_tex_cached_kind_[t] = 0;
                }
            }
            sit = stencil_va_to_depth_va_.erase(sit);
        } else {
            ++sit;
        }
    }
    depth_cache_total_bytes_ = (depth_cache_total_bytes_ > victim->second.est_bytes)
        ? (depth_cache_total_bytes_ - victim->second.est_bytes)
        : 0ULL;
    retired_depth_surfaces_.push_back(RetiredDepthSurface{
        victim->second,
        frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL,
    });
    depth_surface_cache_.erase(victim);
    return true;
}

VkSwapchain::DepthSurface* VkSwapchain::ensure_depth_surface(
    std::uint64_t depth_va,
    std::uint32_t width,
    std::uint32_t height,
    VkFormat requested_format) {
    if (ctx_ == nullptr || depth_va < 0x10000ULL || width == 0u || height == 0u ||
        requested_format == VK_FORMAT_UNDEFINED || !vk_format_is_depth_stencil(requested_format)) {
        return nullptr;
    }
    const bool req_has_stencil = vk_format_has_stencil(requested_format);
    auto it = depth_surface_cache_.find(depth_va);
    if (it != depth_surface_cache_.end()) {
        const bool same_fmt = (it->second.format == requested_format) ||
                              (it->second.has_stencil && !req_has_stencil);
        if (same_fmt && it->second.width >= width && it->second.height >= height) {
            it->second.last_used_frame = frame_counter_;
            return &it->second;
        }
        const std::uint32_t next_w = std::max(width, it->second.width);
        const std::uint32_t next_h = std::max(height, it->second.height);
        const VkFormat next_fmt = (it->second.has_stencil && !req_has_stencil)
            ? it->second.format
            : requested_format;
        for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
            if (rdna2_tex_cached_addrs_[t] == depth_va) {
                rdna2_tex_cached_addrs_[t] = 1ULL;
                rdna2_tex_cached_hashes_[t] = 0;
                rdna2_tex_cached_gens_[t] = 0;
                rdna2_tex_cached_src_w_[t] = 0;
                rdna2_tex_cached_src_h_[t] = 0;
                rdna2_tex_cached_kind_[t] = 0;
            }
        }
        for (auto sit = stencil_va_to_depth_va_.begin(); sit != stencil_va_to_depth_va_.end();) {
            if (sit->second == depth_va) {
                for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
                    if (rdna2_tex_cached_addrs_[t] == sit->first) {
                        rdna2_tex_cached_addrs_[t] = 1ULL;
                        rdna2_tex_cached_hashes_[t] = 0;
                        rdna2_tex_cached_gens_[t] = 0;
                        rdna2_tex_cached_src_w_[t] = 0;
                        rdna2_tex_cached_src_h_[t] = 0;
                        rdna2_tex_cached_kind_[t] = 0;
                    }
                }
                sit = stencil_va_to_depth_va_.erase(sit);
            } else {
                ++sit;
            }
        }
        depth_cache_total_bytes_ = (depth_cache_total_bytes_ > it->second.est_bytes)
            ? (depth_cache_total_bytes_ - it->second.est_bytes)
            : 0ULL;
        retired_depth_surfaces_.push_back(RetiredDepthSurface{
            it->second,
            frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL,
        });
        depth_surface_cache_.erase(it);
        width = next_w;
        height = next_h;
        requested_format = next_fmt;
    }

    DepthSurface surf{};
    surf.width = std::clamp(width, 16u, 3840u);
    surf.height = std::clamp(height, 16u, 2160u);
    surf.active_w = surf.width;
    surf.active_h = surf.height;
    surf.format = requested_format;
    surf.has_stencil = vk_format_has_stencil(requested_format);
    surf.current_layout = VK_IMAGE_LAYOUT_UNDEFINED;
    surf.last_used_frame = frame_counter_;
    const VkDeviceSize est_bytes =
        static_cast<VkDeviceSize>(surf.width) * static_cast<VkDeviceSize>(surf.height) *
        static_cast<VkDeviceSize>(surf.has_stencil ? 8u : 4u);
    surf.est_bytes = est_bytes;
    while (depth_surface_cache_.size() >= kMaxDepthSurfaces ||
           (depth_cache_total_bytes_ + est_bytes > kMaxDepthCacheTotalBytes && !depth_surface_cache_.empty())) {
        if (!evict_one_lru_depth_surface(depth_va)) {
            if (depth_surface_cache_.size() >= kMaxDepthSurfaces) {
                return nullptr;
            }
            break;
        }
    }

    VkImageCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.imageType = VK_IMAGE_TYPE_2D;
    ici.format = surf.format;
    ici.extent = {surf.width, surf.height, 1};
    ici.mipLevels = 1;
    ici.arrayLayers = 1;
    ici.samples = VK_SAMPLE_COUNT_1_BIT;
    ici.tiling = VK_IMAGE_TILING_OPTIMAL;
    ici.usage = VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT |
                VK_IMAGE_USAGE_SAMPLED_BIT |
                VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;

    VmaAllocationCreateInfo aci{};
    aci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
    if (vmaCreateImage(ctx_->allocator_handle(), &ici, &aci, &surf.image, &surf.alloc, nullptr) != VK_SUCCESS) {
        return nullptr;
    }

    const VkDevice dev = ctx_->device();
    auto fail_cleanup = [&]() -> DepthSurface* {
        if (surf.stencil_view != VK_NULL_HANDLE) vkDestroyImageView(dev, surf.stencil_view, nullptr);
        if (surf.depth_view != VK_NULL_HANDLE) vkDestroyImageView(dev, surf.depth_view, nullptr);
        if (surf.ds_view != VK_NULL_HANDLE) vkDestroyImageView(dev, surf.ds_view, nullptr);
        if (surf.image != VK_NULL_HANDLE) vmaDestroyImage(ctx_->allocator_handle(), surf.image, surf.alloc);
        return nullptr;
    };

    VkImageViewCreateInfo ds_vci{};
    ds_vci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
    ds_vci.image = surf.image;
    ds_vci.viewType = VK_IMAGE_VIEW_TYPE_2D;
    ds_vci.format = surf.format;
    ds_vci.subresourceRange = {
        static_cast<VkImageAspectFlags>(
            surf.has_stencil ? (VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT)
                             : VK_IMAGE_ASPECT_DEPTH_BIT),
        0, 1, 0, 1};
    if (vkCreateImageView(dev, &ds_vci, nullptr, &surf.ds_view) != VK_SUCCESS) {
        return fail_cleanup();
    }

    VkImageViewCreateInfo d_vci = ds_vci;
    d_vci.subresourceRange.aspectMask = VK_IMAGE_ASPECT_DEPTH_BIT;
    if (vkCreateImageView(dev, &d_vci, nullptr, &surf.depth_view) != VK_SUCCESS) {
        return fail_cleanup();
    }

    if (surf.has_stencil) {
        VkImageViewCreateInfo s_vci = ds_vci;
        s_vci.subresourceRange.aspectMask = VK_IMAGE_ASPECT_STENCIL_BIT;
        if (vkCreateImageView(dev, &s_vci, nullptr, &surf.stencil_view) != VK_SUCCESS) {
            return fail_cleanup();
        }
    }

    auto [inserted_it, ok] = depth_surface_cache_.emplace(depth_va, surf);
    if (ok) {
        depth_cache_total_bytes_ += est_bytes;
    }
    return ok ? &inserted_it->second : fail_cleanup();
}

bool VkSwapchain::ensure_depth_conv_pipelines() {
    if (ds_conv_depth_pipe_ != VK_NULL_HANDLE && ds_conv_stencil_pipe_ != VK_NULL_HANDLE) {
        return true;
    }
    if (ds_conv_init_attempted_ || ctx_ == nullptr || ctx_->device() == VK_NULL_HANDLE) {
        return false;
    }
    ds_conv_init_attempted_ = true;
    if (rdna2_tex_format_ != VK_FORMAT_R16G16B16A16_SFLOAT) {
        return false;
    }
    const VkDevice dev = ctx_->device();
    auto fail_init = [this]() noexcept -> bool {
        destroy_depth_conv_pipelines();
        ds_conv_init_attempted_ = true;
        return false;
    };

    VkDescriptorSetLayoutBinding bindings[2]{};
    bindings[0].binding = 0;
    bindings[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    bindings[0].descriptorCount = 1;
    bindings[0].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    bindings[1].binding = 1;
    bindings[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    bindings[1].descriptorCount = 1;
    bindings[1].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;

    VkDescriptorSetLayoutCreateInfo dsl_ci{};
    dsl_ci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO;
    dsl_ci.bindingCount = 2;
    dsl_ci.pBindings = bindings;
    if (vkCreateDescriptorSetLayout(dev, &dsl_ci, nullptr, &ds_conv_desc_layout_) != VK_SUCCESS) {
        return fail_init();
    }

    VkPushConstantRange pc{};
    pc.stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    pc.offset = 0;
    pc.size = 16;

    VkPipelineLayoutCreateInfo pl_ci{};
    pl_ci.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    pl_ci.setLayoutCount = 1;
    pl_ci.pSetLayouts = &ds_conv_desc_layout_;
    pl_ci.pushConstantRangeCount = 1;
    pl_ci.pPushConstantRanges = &pc;
    if (vkCreatePipelineLayout(dev, &pl_ci, nullptr, &ds_conv_layout_) != VK_SUCCESS) {
        return fail_init();
    }

    VkSamplerCreateInfo samp_ci{};
    samp_ci.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO;
    samp_ci.magFilter = VK_FILTER_NEAREST;
    samp_ci.minFilter = VK_FILTER_NEAREST;
    samp_ci.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST;
    samp_ci.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    samp_ci.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    samp_ci.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    if (vkCreateSampler(dev, &samp_ci, nullptr, &ds_conv_sampler_) != VK_SUCCESS) {
        return fail_init();
    }

    auto make_pipe = [&](const std::uint32_t* words, std::size_t count, VkPipeline* out_pipe) -> bool {
        VkShaderModuleCreateInfo sm_ci{};
        sm_ci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
        sm_ci.codeSize = count * sizeof(std::uint32_t);
        sm_ci.pCode = words;
        VkShaderModule mod = VK_NULL_HANDLE;
        if (vkCreateShaderModule(dev, &sm_ci, nullptr, &mod) != VK_SUCCESS) {
            return false;
        }
        VkComputePipelineCreateInfo cp_ci{};
        cp_ci.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
        cp_ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        cp_ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
        cp_ci.stage.module = mod;
        cp_ci.stage.pName = "main";
        cp_ci.layout = ds_conv_layout_;
        const VkResult cr = vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &cp_ci, nullptr, out_pipe);
        vkDestroyShaderModule(dev, mod, nullptr);
        return cr == VK_SUCCESS;
    };

    if (!make_pipe(kDepthToRgba16fSpv, sizeof(kDepthToRgba16fSpv) / sizeof(std::uint32_t), &ds_conv_depth_pipe_) ||
        !make_pipe(kStencilToRgba16fSpv, sizeof(kStencilToRgba16fSpv) / sizeof(std::uint32_t), &ds_conv_stencil_pipe_)) {
        return fail_init();
    }

    const std::uint32_t total_sets = kMaxDepthConvSetsPerFrame * static_cast<std::uint32_t>(kMaxFramesInFlight);
    VkDescriptorPoolSize pool_sizes[2]{};
    pool_sizes[0].type = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    pool_sizes[0].descriptorCount = total_sets;
    pool_sizes[1].type = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    pool_sizes[1].descriptorCount = total_sets;
    VkDescriptorPoolCreateInfo dp_ci{};
    dp_ci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO;
    dp_ci.maxSets = total_sets;
    dp_ci.poolSizeCount = 2;
    dp_ci.pPoolSizes = pool_sizes;
    if (vkCreateDescriptorPool(dev, &dp_ci, nullptr, &ds_conv_desc_pool_) != VK_SUCCESS) {
        return fail_init();
    }

    for (std::size_t f = 0; f < kMaxFramesInFlight; ++f) {
        std::array<VkDescriptorSetLayout, kMaxDepthConvSetsPerFrame> layouts{};
        layouts.fill(ds_conv_desc_layout_);
        VkDescriptorSetAllocateInfo ai{};
        ai.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO;
        ai.descriptorPool = ds_conv_desc_pool_;
        ai.descriptorSetCount = kMaxDepthConvSetsPerFrame;
        ai.pSetLayouts = layouts.data();
        if (vkAllocateDescriptorSets(dev, &ai, ds_conv_desc_sets_[f].data()) != VK_SUCCESS) {
            return fail_init();
        }
    }
    return true;
}

void VkSwapchain::destroy_depth_conv_pipelines() noexcept {
    if (ctx_ != nullptr && ctx_->device() != VK_NULL_HANDLE) {
        const VkDevice dev = ctx_->device();
        if (ds_conv_desc_pool_ != VK_NULL_HANDLE) vkDestroyDescriptorPool(dev, ds_conv_desc_pool_, nullptr);
        if (ds_conv_stencil_pipe_ != VK_NULL_HANDLE) vkDestroyPipeline(dev, ds_conv_stencil_pipe_, nullptr);
        if (ds_conv_depth_pipe_ != VK_NULL_HANDLE) vkDestroyPipeline(dev, ds_conv_depth_pipe_, nullptr);
        if (ds_conv_sampler_ != VK_NULL_HANDLE) vkDestroySampler(dev, ds_conv_sampler_, nullptr);
        if (ds_conv_layout_ != VK_NULL_HANDLE) vkDestroyPipelineLayout(dev, ds_conv_layout_, nullptr);
        if (ds_conv_desc_layout_ != VK_NULL_HANDLE) vkDestroyDescriptorSetLayout(dev, ds_conv_desc_layout_, nullptr);
    }
    ds_conv_desc_pool_ = VK_NULL_HANDLE;
    ds_conv_stencil_pipe_ = VK_NULL_HANDLE;
    ds_conv_depth_pipe_ = VK_NULL_HANDLE;
    ds_conv_sampler_ = VK_NULL_HANDLE;
    ds_conv_layout_ = VK_NULL_HANDLE;
    ds_conv_desc_layout_ = VK_NULL_HANDLE;
    for (auto& arr : ds_conv_desc_sets_) {
        arr.fill(VK_NULL_HANDLE);
    }
    ds_conv_next_slot_ = 0;
    ds_conv_init_attempted_ = false;
}

bool VkSwapchain::ensure_indirect_sanitize_pipeline() {
    if (ind_san_pipe_ != VK_NULL_HANDLE && ind_draw_san_pipe_ != VK_NULL_HANDLE &&
        ind_multi_draw_san_pipe_ != VK_NULL_HANDLE && ind_count_san_pipe_ != VK_NULL_HANDLE &&
        ind_san_dst_buffer_ != VK_NULL_HANDLE && ind_draw_san_dst_buffer_ != VK_NULL_HANDLE &&
        ind_multi_draw_san_dst_buffer_ != VK_NULL_HANDLE && ind_count_san_dst_buffer_ != VK_NULL_HANDLE) {
        return true;
    }
    if (ind_san_init_attempted_ || ctx_ == nullptr || ctx_->device() == VK_NULL_HANDLE ||
        ctx_->allocator_handle() == nullptr) {
        return false;
    }
    ind_san_init_attempted_ = true;
    const VkDevice dev = ctx_->device();
    auto fail_init = [this]() noexcept -> bool {
        destroy_indirect_sanitize_pipeline();
        ind_san_init_attempted_ = true;
        return false;
    };

    VkDescriptorSetLayoutBinding bindings[2]{};
    bindings[0].binding = 0;
    bindings[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    bindings[0].descriptorCount = 1;
    bindings[0].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    bindings[1].binding = 1;
    bindings[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    bindings[1].descriptorCount = 1;
    bindings[1].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;

    VkDescriptorSetLayoutCreateInfo dsl_ci{};
    dsl_ci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO;
    dsl_ci.bindingCount = 2;
    dsl_ci.pBindings = bindings;
    if (vkCreateDescriptorSetLayout(dev, &dsl_ci, nullptr, &ind_san_desc_layout_) != VK_SUCCESS) {
        return fail_init();
    }

    VkPushConstantRange pc{};
    pc.stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    pc.offset = 0;
    pc.size = 5u * sizeof(std::uint32_t);

    VkPipelineLayoutCreateInfo pl_ci{};
    pl_ci.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    pl_ci.setLayoutCount = 1;
    pl_ci.pSetLayouts = &ind_san_desc_layout_;
    pl_ci.pushConstantRangeCount = 1;
    pl_ci.pPushConstantRanges = &pc;
    if (vkCreatePipelineLayout(dev, &pl_ci, nullptr, &ind_san_layout_) != VK_SUCCESS) {
        return fail_init();
    }

    VkShaderModuleCreateInfo sm_ci{};
    sm_ci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    sm_ci.codeSize = sizeof(kIndirectSanitizeSpv);
    sm_ci.pCode = kIndirectSanitizeSpv;
    VkShaderModule mod = VK_NULL_HANDLE;
    if (vkCreateShaderModule(dev, &sm_ci, nullptr, &mod) != VK_SUCCESS) {
        return fail_init();
    }

    VkComputePipelineCreateInfo cp_ci{};
    cp_ci.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
    cp_ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    cp_ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
    cp_ci.stage.module = mod;
    cp_ci.stage.pName = "main";
    cp_ci.layout = ind_san_layout_;
    const VkResult cr = vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &cp_ci, nullptr, &ind_san_pipe_);
    vkDestroyShaderModule(dev, mod, nullptr);
    if (cr != VK_SUCCESS) {
        return fail_init();
    }

    VkShaderModuleCreateInfo dsm_ci{};
    dsm_ci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    dsm_ci.codeSize = sizeof(kIndirectDrawSanitizeSpv);
    dsm_ci.pCode = kIndirectDrawSanitizeSpv;
    VkShaderModule dmod = VK_NULL_HANDLE;
    if (vkCreateShaderModule(dev, &dsm_ci, nullptr, &dmod) != VK_SUCCESS) {
        return fail_init();
    }
    cp_ci.stage.module = dmod;
    const VkResult dcr = vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &cp_ci, nullptr, &ind_draw_san_pipe_);
    vkDestroyShaderModule(dev, dmod, nullptr);
    if (dcr != VK_SUCCESS) {
        return fail_init();
    }

    VkShaderModuleCreateInfo mdsm_ci{};
    mdsm_ci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    mdsm_ci.codeSize = sizeof(kIndirectMultiDrawSanitizeSpv);
    mdsm_ci.pCode = kIndirectMultiDrawSanitizeSpv;
    VkShaderModule mdmod = VK_NULL_HANDLE;
    if (vkCreateShaderModule(dev, &mdsm_ci, nullptr, &mdmod) != VK_SUCCESS) {
        return fail_init();
    }
    cp_ci.stage.module = mdmod;
    const VkResult mdcr = vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &cp_ci, nullptr, &ind_multi_draw_san_pipe_);
    vkDestroyShaderModule(dev, mdmod, nullptr);
    if (mdcr != VK_SUCCESS) {
        return fail_init();
    }

    VkShaderModuleCreateInfo csm_ci{};
    csm_ci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    csm_ci.codeSize = sizeof(kIndirectCountSanitizeSpv);
    csm_ci.pCode = kIndirectCountSanitizeSpv;
    VkShaderModule cmod = VK_NULL_HANDLE;
    if (vkCreateShaderModule(dev, &csm_ci, nullptr, &cmod) != VK_SUCCESS) {
        return fail_init();
    }
    cp_ci.stage.module = cmod;
    const VkResult ccr = vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &cp_ci, nullptr, &ind_count_san_pipe_);
    vkDestroyShaderModule(dev, cmod, nullptr);
    if (ccr != VK_SUCCESS) {
        return fail_init();
    }

    VkBufferCreateInfo bci{};
    bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
    bci.size = static_cast<VkDeviceSize>(kMaxFramesInFlight) *
               static_cast<VkDeviceSize>(kMaxIndSanSetsPerFrame) * 16ULL;
    bci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT |
                VK_BUFFER_USAGE_TRANSFER_DST_BIT;
    bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    VmaAllocationCreateInfo aci{};
    aci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
    if (vmaCreateBuffer(ctx_->allocator_handle(), &bci, &aci, &ind_san_dst_buffer_, &ind_san_dst_alloc_, nullptr) !=
        VK_SUCCESS) {
        return fail_init();
    }
    bci.size = static_cast<VkDeviceSize>(kMaxFramesInFlight) *
               static_cast<VkDeviceSize>(kMaxIndSanSetsPerFrame) * 32ULL;
    if (vmaCreateBuffer(
            ctx_->allocator_handle(), &bci, &aci, &ind_draw_san_dst_buffer_, &ind_draw_san_dst_alloc_, nullptr) !=
        VK_SUCCESS) {
        return fail_init();
    }
    bci.size = static_cast<VkDeviceSize>(kMaxFramesInFlight) *
               static_cast<VkDeviceSize>(kMaxMultiIndCmdsPerFrame) *
               static_cast<VkDeviceSize>(kMaxMultiIndDrawsPerCmd) * 20ULL;
    if (vmaCreateBuffer(
            ctx_->allocator_handle(),
            &bci,
            &aci,
            &ind_multi_draw_san_dst_buffer_,
            &ind_multi_draw_san_dst_alloc_,
            nullptr) != VK_SUCCESS) {
        return fail_init();
    }
    bci.size = static_cast<VkDeviceSize>(kMaxFramesInFlight) *
               static_cast<VkDeviceSize>(kMaxMultiIndCmdsPerFrame) * 16ULL;
    if (vmaCreateBuffer(
            ctx_->allocator_handle(),
            &bci,
            &aci,
            &ind_count_san_dst_buffer_,
            &ind_count_san_dst_alloc_,
            nullptr) != VK_SUCCESS) {
        return fail_init();
    }

    const std::uint32_t total_sets = kMaxIndSanSetsPerFrame * static_cast<std::uint32_t>(kMaxFramesInFlight);
    VkDescriptorPoolSize pool_size{};
    pool_size.type = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    pool_size.descriptorCount = total_sets * 2u;
    VkDescriptorPoolCreateInfo dp_ci{};
    dp_ci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO;
    dp_ci.maxSets = total_sets;
    dp_ci.poolSizeCount = 1;
    dp_ci.pPoolSizes = &pool_size;
    if (vkCreateDescriptorPool(dev, &dp_ci, nullptr, &ind_san_desc_pool_) != VK_SUCCESS) {
        return fail_init();
    }

    for (std::size_t f = 0; f < kMaxFramesInFlight; ++f) {
        std::array<VkDescriptorSetLayout, kMaxIndSanSetsPerFrame> layouts{};
        layouts.fill(ind_san_desc_layout_);
        VkDescriptorSetAllocateInfo ai{};
        ai.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO;
        ai.descriptorPool = ind_san_desc_pool_;
        ai.descriptorSetCount = kMaxIndSanSetsPerFrame;
        ai.pSetLayouts = layouts.data();
        if (vkAllocateDescriptorSets(dev, &ai, ind_san_desc_sets_[f].data()) != VK_SUCCESS) {
            return fail_init();
        }
    }
    ind_san_used_count_.fill(0);
    for (auto& arr : ind_san_bound_state_) {
        arr.fill(IndSanBoundState{});
    }
    ind_san_dirty_.fill(false);
    ind_san_next_slot_ = 0;
    ind_multi_draw_next_cmd_ = 0;
    return true;
}

void VkSwapchain::destroy_indirect_sanitize_pipeline() noexcept {
    if (ctx_ != nullptr && ctx_->device() != VK_NULL_HANDLE) {
        const VkDevice dev = ctx_->device();
        if (ind_san_desc_pool_ != VK_NULL_HANDLE) vkDestroyDescriptorPool(dev, ind_san_desc_pool_, nullptr);
        if (ind_count_san_pipe_ != VK_NULL_HANDLE) vkDestroyPipeline(dev, ind_count_san_pipe_, nullptr);
        if (ind_multi_draw_san_pipe_ != VK_NULL_HANDLE) vkDestroyPipeline(dev, ind_multi_draw_san_pipe_, nullptr);
        if (ind_draw_san_pipe_ != VK_NULL_HANDLE) vkDestroyPipeline(dev, ind_draw_san_pipe_, nullptr);
        if (ind_san_pipe_ != VK_NULL_HANDLE) vkDestroyPipeline(dev, ind_san_pipe_, nullptr);
        if (ind_san_layout_ != VK_NULL_HANDLE) vkDestroyPipelineLayout(dev, ind_san_layout_, nullptr);
        if (ind_san_desc_layout_ != VK_NULL_HANDLE) vkDestroyDescriptorSetLayout(dev, ind_san_desc_layout_, nullptr);
    }
    if (ctx_ != nullptr && ctx_->allocator_handle() != nullptr && ind_count_san_dst_buffer_ != VK_NULL_HANDLE) {
        vmaDestroyBuffer(ctx_->allocator_handle(), ind_count_san_dst_buffer_, ind_count_san_dst_alloc_);
    }
    if (ctx_ != nullptr && ctx_->allocator_handle() != nullptr && ind_multi_draw_san_dst_buffer_ != VK_NULL_HANDLE) {
        vmaDestroyBuffer(ctx_->allocator_handle(), ind_multi_draw_san_dst_buffer_, ind_multi_draw_san_dst_alloc_);
    }
    if (ctx_ != nullptr && ctx_->allocator_handle() != nullptr && ind_draw_san_dst_buffer_ != VK_NULL_HANDLE) {
        vmaDestroyBuffer(ctx_->allocator_handle(), ind_draw_san_dst_buffer_, ind_draw_san_dst_alloc_);
    }
    if (ctx_ != nullptr && ctx_->allocator_handle() != nullptr && ind_san_dst_buffer_ != VK_NULL_HANDLE) {
        vmaDestroyBuffer(ctx_->allocator_handle(), ind_san_dst_buffer_, ind_san_dst_alloc_);
    }
    ind_count_san_dst_buffer_ = VK_NULL_HANDLE;
    ind_count_san_dst_alloc_ = nullptr;
    ind_multi_draw_san_dst_buffer_ = VK_NULL_HANDLE;
    ind_multi_draw_san_dst_alloc_ = nullptr;
    ind_draw_san_dst_buffer_ = VK_NULL_HANDLE;
    ind_draw_san_dst_alloc_ = nullptr;
    ind_san_dst_buffer_ = VK_NULL_HANDLE;
    ind_san_dst_alloc_ = nullptr;
    ind_san_desc_pool_ = VK_NULL_HANDLE;
    ind_count_san_pipe_ = VK_NULL_HANDLE;
    ind_multi_draw_san_pipe_ = VK_NULL_HANDLE;
    ind_draw_san_pipe_ = VK_NULL_HANDLE;
    ind_san_pipe_ = VK_NULL_HANDLE;
    ind_san_layout_ = VK_NULL_HANDLE;
    ind_san_desc_layout_ = VK_NULL_HANDLE;
    for (auto& arr : ind_san_desc_sets_) {
        arr.fill(VK_NULL_HANDLE);
    }
    ind_san_used_count_.fill(0);
    for (auto& arr : ind_san_bound_state_) {
        arr.fill(IndSanBoundState{});
    }
    ind_san_dirty_.fill(false);
    ind_san_next_slot_ = 0;
    ind_multi_draw_next_cmd_ = 0;
    ind_san_init_attempted_ = false;
}

VkSwapchain::NativeScratchTex* VkSwapchain::acquire_native_scratch_tex(
    std::uint64_t guest_va,
    std::uint64_t gen,
    std::uint32_t src_w,
    std::uint32_t src_h,
    std::uint8_t kind,
    std::uint32_t& io_in_use_mask,
    bool& out_cache_hit) noexcept {
    out_cache_hit = false;
    if (ctx_ == nullptr || ctx_->device() == VK_NULL_HANDLE || ctx_->allocator_handle() == nullptr ||
        src_w == 0u || src_h == 0u) {
        return nullptr;
    }
    const std::uint32_t dst_w = std::clamp(src_w, 1u, kMaxNativeScratchW);
    const std::uint32_t dst_h = std::clamp(src_h, 1u, kMaxNativeScratchH);
    if (gen != 0u && guest_va >= 0x10000ULL) {
        for (std::size_t i = 0; i < kMaxNativeScratchTex; ++i) {
            auto& s = native_scratch_pool_[i];
            if (s.image != VK_NULL_HANDLE && s.view != VK_NULL_HANDLE &&
                s.width == dst_w && s.height == dst_h &&
                s.cached_va == guest_va && s.cached_gen == gen &&
                s.cached_src_w == src_w && s.cached_src_h == src_h &&
                s.cached_kind == kind) {
                io_in_use_mask |= (1u << i);
                s.last_used_seq = ++native_scratch_use_seq_;
                out_cache_hit = true;
                return &s;
            }
        }
    }
    std::size_t chosen = kMaxNativeScratchTex;
    std::uint64_t best_seq = UINT64_MAX;
    for (std::size_t i = 0; i < kMaxNativeScratchTex; ++i) {
        if ((io_in_use_mask & (1u << i)) != 0u) {
            continue;
        }
        const auto& s = native_scratch_pool_[i];
        if (s.image != VK_NULL_HANDLE && s.width == dst_w && s.height == dst_h && s.last_used_seq < best_seq) {
            best_seq = s.last_used_seq;
            chosen = i;
        }
    }
    if (chosen == kMaxNativeScratchTex) {
        for (std::size_t i = 0; i < kMaxNativeScratchTex; ++i) {
            if ((io_in_use_mask & (1u << i)) == 0u && native_scratch_pool_[i].image == VK_NULL_HANDLE) {
                chosen = i;
                break;
            }
        }
    }
    if (chosen == kMaxNativeScratchTex) {
        best_seq = UINT64_MAX;
        for (std::size_t i = 0; i < kMaxNativeScratchTex; ++i) {
            if ((io_in_use_mask & (1u << i)) != 0u) {
                continue;
            }
            if (native_scratch_pool_[i].last_used_seq < best_seq) {
                best_seq = native_scratch_pool_[i].last_used_seq;
                chosen = i;
            }
        }
    }
    if (chosen == kMaxNativeScratchTex) {
        return nullptr;
    }
    auto& slot = native_scratch_pool_[chosen];
    if (slot.image != VK_NULL_HANDLE && (slot.width != dst_w || slot.height != dst_h)) {
        // Todo descriptor set que enlazo `slot.view` ya marco `rdna2_slot_has_custom_tex2d_[fi][s] = true`.
        // Evitar `fill(true)` sobre los 1024 slots elimina tormentas de `vkUpdateDescriptorSets`.
        Cb0Surface retired_wrap{};
        retired_wrap.image = slot.image;
        retired_wrap.alloc = slot.alloc;
        retired_wrap.view = slot.view;
        retired_cb0_surfaces_.push_back(RetiredCb0Surface{
            retired_wrap,
            frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL,
        });
        slot = NativeScratchTex{};
    }
    if (slot.image == VK_NULL_HANDLE) {
        VkImageCreateInfo ici{};
        ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
        ici.imageType = VK_IMAGE_TYPE_2D;
        ici.format = rdna2_tex_format_;
        ici.extent = {dst_w, dst_h, 1};
        ici.mipLevels = 1;
        ici.arrayLayers = 1;
        ici.samples = VK_SAMPLE_COUNT_1_BIT;
        ici.tiling = VK_IMAGE_TILING_OPTIMAL;
        ici.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT |
                    VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_STORAGE_BIT;
        ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        VmaAllocationCreateInfo aci{};
        aci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
        if (vmaCreateImage(ctx_->allocator_handle(), &ici, &aci, &slot.image, &slot.alloc, nullptr) != VK_SUCCESS) {
            slot = NativeScratchTex{};
            return nullptr;
        }
        VkImageViewCreateInfo vci{};
        vci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        vci.image = slot.image;
        vci.viewType = VK_IMAGE_VIEW_TYPE_2D;
        vci.format = rdna2_tex_format_;
        vci.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        if (vkCreateImageView(ctx_->device(), &vci, nullptr, &slot.view) != VK_SUCCESS) {
            vmaDestroyImage(ctx_->allocator_handle(), slot.image, slot.alloc);
            slot = NativeScratchTex{};
            return nullptr;
        }
        slot.width = dst_w;
        slot.height = dst_h;
        slot.current_layout = VK_IMAGE_LAYOUT_UNDEFINED;
    }
    io_in_use_mask |= (1u << chosen);
    slot.last_used_seq = ++native_scratch_use_seq_;
    return &slot;
}

void VkSwapchain::invalidate_native_scratch_va(std::uint64_t guest_va) noexcept {
    if (guest_va == 0u) {
        return;
    }
    for (auto& s : native_scratch_pool_) {
        if (s.cached_va == guest_va) {
            s.cached_va = 0;
            s.cached_gen = 0;
            s.cached_src_w = 0;
            s.cached_src_h = 0;
            s.cached_kind = 0;
        }
    }
}

void VkSwapchain::destroy_native_scratch_pool() noexcept {
    const VkDevice dev = (ctx_ != nullptr) ? ctx_->device() : VK_NULL_HANDLE;
    VmaAllocator alloc = (ctx_ != nullptr) ? ctx_->allocator_handle() : nullptr;
    for (auto& s : native_scratch_pool_) {
        if (dev != VK_NULL_HANDLE && s.view != VK_NULL_HANDLE) {
            vkDestroyImageView(dev, s.view, nullptr);
        }
        if (alloc != nullptr && s.image != VK_NULL_HANDLE) {
            vmaDestroyImage(alloc, s.image, s.alloc);
        }
        s = NativeScratchTex{};
    }
    native_scratch_use_seq_ = 0;
}

VkResult VkSwapchain::wait_fence_pumped(
    VkDevice dev,
    VkFence fence,
    Win32Window& window,
    const char* stage_label) noexcept {
    constexpr std::uint64_t kSliceNs = 100'000'000ULL;
    constexpr auto kMaxWait = std::chrono::milliseconds(15000);
    const auto t0 = std::chrono::steady_clock::now();
    for (;;) {
        const VkResult rc = vkWaitForFences(dev, 1, &fence, VK_TRUE, kSliceNs);
        if (rc == VK_SUCCESS) {
            return VK_SUCCESS;
        }
        if (rc != VK_TIMEOUT) {
            last_error_ = std::string("vkWaitForFences fallo en ") +
                          (stage_label ? stage_label : "?") +
                          " (VkResult=" + std::to_string(static_cast<int>(rc)) +
                          ", frame=" + std::to_string(frame_counter_) +
                          ", slot=" + std::to_string(current_frame_) + ")";
            return rc;
        }
        window.poll_events();
        const auto elapsed = std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - t0);
        if (window.should_close()) {
            last_error_ = std::string("Ventana cerrada esperando fence en ") +
                          (stage_label ? stage_label : "?") +
                          " (elapsed_ms=" + std::to_string(elapsed.count()) +
                          ", frame=" + std::to_string(frame_counter_) +
                          ", slot=" + std::to_string(current_frame_) + ")";
            return VK_TIMEOUT;
        }
        if (elapsed >= kMaxWait) {
            last_error_ = std::string("Timeout esperando vkWaitForFences en ") +
                          (stage_label ? stage_label : "?") +
                          " (elapsed_ms=" + std::to_string(elapsed.count()) +
                          ", frame=" + std::to_string(frame_counter_) +
                          ", slot=" + std::to_string(current_frame_) + ")";
            return VK_TIMEOUT;
        }
    }
}

VkResult VkSwapchain::acquire_next_image_pumped(
    VkDevice dev,
    Win32Window& window,
    std::uint32_t* out_image_index) noexcept {
    constexpr std::uint64_t kSliceNs = 100'000'000ULL;
    constexpr auto kMaxWait = std::chrono::milliseconds(5000);
    const auto t0 = std::chrono::steady_clock::now();
    for (;;) {
        const VkResult rc = vkAcquireNextImageKHR(
            dev,
            swapchain_,
            kSliceNs,
            image_available_semaphores_[current_frame_],
            VK_NULL_HANDLE,
            out_image_index);
        if (rc != VK_TIMEOUT && rc != VK_NOT_READY) {
            return rc;
        }
        window.poll_events();
        const auto elapsed = std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - t0);
        if (window.should_close()) {
            last_error_ = "Ventana cerrada esperando vkAcquireNextImageKHR (elapsed_ms=" +
                          std::to_string(elapsed.count()) +
                          ", frame=" + std::to_string(frame_counter_) +
                          ", slot=" + std::to_string(current_frame_) + ")";
            return VK_TIMEOUT;
        }
        if (elapsed >= kMaxWait) {
            last_error_ = "Timeout esperando vkAcquireNextImageKHR (elapsed_ms=" +
                          std::to_string(elapsed.count()) +
                          ", frame=" + std::to_string(frame_counter_) +
                          ", slot=" + std::to_string(current_frame_) +
                          ", ind_vk=" + std::to_string(pm4_dispatch_indirect_vk_counter_) +
                          ", ind_ssbo=" + std::to_string(pm4_dispatch_indirect_ssbo_counter_) +
                          ", ssbo_bufs=" + std::to_string(ssbo_buffer_cache_.size()) + ")";
            return VK_TIMEOUT;
        }
    }
}

void VkSwapchain::collect_retired_depth_surfaces(bool force_all) noexcept {
    if (retired_depth_surfaces_.empty()) {
        return;
    }
    if (ctx_ == nullptr) {
        retired_depth_surfaces_.clear();
        return;
    }
    const VkDevice dev = ctx_->device();
    VmaAllocator alloc = ctx_->allocator_handle();
    auto it = retired_depth_surfaces_.begin();
    while (it != retired_depth_surfaces_.end()) {
        if (force_all || frame_counter_ >= it->retire_after_frame) {
            if (dev != VK_NULL_HANDLE && it->surface.stencil_view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, it->surface.stencil_view, nullptr);
            }
            if (dev != VK_NULL_HANDLE && it->surface.depth_view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, it->surface.depth_view, nullptr);
            }
            if (dev != VK_NULL_HANDLE && it->surface.ds_view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, it->surface.ds_view, nullptr);
            }
            if (alloc != nullptr && it->surface.image != VK_NULL_HANDLE) {
                vmaDestroyImage(alloc, it->surface.image, it->surface.alloc);
            }
            it = retired_depth_surfaces_.erase(it);
        } else {
            ++it;
        }
    }
}

VkSwapchain::GpuSsboBuffer* VkSwapchain::find_ssbo_containing(std::uint64_t guest_va) noexcept {
    if (guest_va < 0x10000ULL || ssbo_buffer_cache_.empty()) {
        return nullptr;
    }
    auto it = ssbo_buffer_cache_.upper_bound(guest_va);
    if (it == ssbo_buffer_cache_.begin()) {
        return nullptr;
    }
    --it;
    if (guest_va >= it->second.base_va &&
        guest_va < it->second.base_va + static_cast<std::uint64_t>(it->second.size_bytes)) {
        return &it->second;
    }
    return nullptr;
}

bool VkSwapchain::evict_one_lru_ssbo_buffer(std::uint64_t protected_va) noexcept {
    auto victim = ssbo_buffer_cache_.end();
    std::uint64_t oldest_frame = UINT64_MAX;
    auto has_known_indirect_page = [&](const GpuSsboBuffer& b) noexcept -> bool {
        if (known_indirect_pages_.empty() || b.size_bytes == 0) {
            return false;
        }
        const std::uint64_t p0 = b.base_va >> 12u;
        const std::uint64_t p1 = (b.base_va + static_cast<std::uint64_t>(b.size_bytes) - 1ULL) >> 12u;
        if (p1 - p0 <= 32ULL) {
            for (std::uint64_t p = p0; p <= p1; ++p) {
                if (known_indirect_pages_.count(p) > 0u) {
                    return true;
                }
            }
            return false;
        }
        for (const std::uint64_t kp : known_indirect_pages_) {
            if (kp >= p0 && kp <= p1) {
                return true;
            }
        }
        return false;
    };
    // Prioridad 1: expulsar buffers que NO son `gpu_written`, `indirect_eligible` ni paginas indirectas conocidas.
    for (auto it = ssbo_buffer_cache_.begin(); it != ssbo_buffer_cache_.end(); ++it) {
        if (it->first == protected_va || it->second.last_used_frame >= frame_counter_ ||
            it->second.gpu_written || it->second.indirect_eligible || has_known_indirect_page(it->second)) {
            continue;
        }
        if (it->second.last_used_frame < oldest_frame) {
            oldest_frame = it->second.last_used_frame;
            victim = it;
        }
    }
    // Prioridad 2a: expulsar buffers `gpu_written` que NO pertenecen a paginas indirectas conocidas.
    if (victim == ssbo_buffer_cache_.end()) {
        for (auto it = ssbo_buffer_cache_.begin(); it != ssbo_buffer_cache_.end(); ++it) {
            if (it->first == protected_va || it->second.last_used_frame >= frame_counter_ ||
                has_known_indirect_page(it->second)) {
                continue;
            }
            if (it->second.last_used_frame < oldest_frame) {
                oldest_frame = it->second.last_used_frame;
                victim = it;
            }
        }
    }
    // Prioridad 2b: ultimo recurso LRU si todos los candidatos contienen paginas indirectas.
    if (victim == ssbo_buffer_cache_.end()) {
        for (auto it = ssbo_buffer_cache_.begin(); it != ssbo_buffer_cache_.end(); ++it) {
            if (it->first == protected_va || it->second.last_used_frame >= frame_counter_) {
                continue;
            }
            if (it->second.last_used_frame < oldest_frame) {
                oldest_frame = it->second.last_used_frame;
                victim = it;
            }
        }
    }
    if (victim == ssbo_buffer_cache_.end()) {
        return false;
    }
    if (victim->second.buffer != VK_NULL_HANDLE) {
        RetiredSsboBuffer r{};
        r.buffer = victim->second.buffer;
        r.alloc = victim->second.alloc;
        r.retire_after_frame = frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL;
        retired_ssbo_buffers_.push_back(r);
        ind_san_dirty_.fill(true);
    }
    if (ssbo_cache_total_bytes_ >= victim->second.size_bytes) {
        ssbo_cache_total_bytes_ -= victim->second.size_bytes;
    } else {
        ssbo_cache_total_bytes_ = 0;
    }
    ssbo_buffer_cache_.erase(victim);
    return true;
}

VkSwapchain::GpuSsboBuffer* VkSwapchain::ensure_ssbo_buffer(
    VkCommandBuffer cmd,
    std::uint64_t guest_va,
    std::uint64_t requested_bytes,
    bool is_write,
    VkDeviceSize& io_staging_cursor,
    bool& io_uploaded_any,
    std::unordered_set<std::uint64_t>& checked_this_frame,
    std::uint64_t* out_raw_offset) {
    if (out_raw_offset != nullptr) {
        *out_raw_offset = 0;
    }
    if (guest_va < 0x10000ULL || ctx_ == nullptr || ctx_->allocator_handle() == nullptr) {
        return nullptr;
    }
    VkDeviceSize req_size = static_cast<VkDeviceSize>(std::clamp<std::uint64_t>(
        requested_bytes, static_cast<std::uint64_t>(kMinSsboSingleBytes), static_cast<std::uint64_t>(kMaxSsboSingleBytes)));
    req_size = (req_size + 255u) & ~static_cast<VkDeviceSize>(255u);
    if (req_size < kMinSsboSingleBytes) {
        req_size = kMinSsboSingleBytes;
    }
    if (req_size > kMaxSsboSingleBytes) {
        req_size = kMaxSsboSingleBytes;
    }

    GpuSsboBuffer* buf = find_ssbo_containing(guest_va);
    if (buf != nullptr) {
        const std::uint64_t grow_va = buf->base_va;
        const std::uint64_t rel_off = guest_va - grow_va;
        const std::uint64_t raw_needed_end = (rel_off <= static_cast<std::uint64_t>(kMaxSsboSingleBytes) &&
                                              static_cast<std::uint64_t>(req_size) <= static_cast<std::uint64_t>(kMaxSsboSingleBytes) - rel_off)
            ? (rel_off + static_cast<std::uint64_t>(req_size))
            : static_cast<std::uint64_t>(kMaxSsboSingleBytes);
        VkDeviceSize needed_size = (static_cast<VkDeviceSize>(raw_needed_end) + 255u) & ~static_cast<VkDeviceSize>(255u);
        if (needed_size > kMaxSsboSingleBytes) {
            needed_size = kMaxSsboSingleBytes;
        }
        const bool need_grow = (needed_size > buf->size_bytes);
        if (!need_grow) {
            buf->last_used_frame = frame_counter_;
            if (out_raw_offset != nullptr) {
                *out_raw_offset = rel_off;
            }
        } else {
            // Crecer el buffer anclado a `base_va` preservando contenido GPU si ya fue escrito por GPU.
            const bool was_gpu_written = buf->gpu_written;
            const bool was_from_compute = buf->from_compute;
            const bool was_indirect_eligible = buf->indirect_eligible;
            const std::uint64_t old_gen = buf->write_gen;
            const VkBuffer old_vk = buf->buffer;
            const VmaAllocation old_alloc = buf->alloc;
            const VkDeviceSize old_sz = buf->size_bytes;
            VkDeviceSize grow_size = needed_size;
            auto next_it = ssbo_buffer_cache_.upper_bound(grow_va);
            if (next_it != ssbo_buffer_cache_.end() && next_it->first > grow_va) {
                const VkDeviceSize max_no_overlap = static_cast<VkDeviceSize>(next_it->first - grow_va) & ~static_cast<VkDeviceSize>(3u);
                if (max_no_overlap < grow_size) {
                    grow_size = std::max(old_sz, max_no_overlap);
                }
            }
            if (grow_size <= old_sz) {
                buf->last_used_frame = frame_counter_;
                if (out_raw_offset != nullptr) {
                    *out_raw_offset = rel_off;
                }
            } else {
                ssbo_buffer_cache_.erase(grow_va);
                if (ssbo_cache_total_bytes_ >= old_sz) {
                    ssbo_cache_total_bytes_ -= old_sz;
                } else {
                    ssbo_cache_total_bytes_ = 0;
                }
                while (ssbo_buffer_cache_.size() >= kMaxSsboCacheBuffers ||
                       ssbo_cache_total_bytes_ + grow_size > kMaxSsboCacheTotalBytes) {
                    if (!evict_one_lru_ssbo_buffer(grow_va)) {
                        break;
                    }
                }
                VkBufferCreateInfo bci{};
                bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
                bci.size = grow_size;
                bci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT |
                            VK_BUFFER_USAGE_INDEX_BUFFER_BIT |
                            VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
                bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
                VmaAllocationCreateInfo aci{};
                aci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
                VkBuffer new_vk = VK_NULL_HANDLE;
                VmaAllocation new_alloc = nullptr;
                if (vmaCreateBuffer(ctx_->allocator_handle(), &bci, &aci, &new_vk, &new_alloc, nullptr) != VK_SUCCESS) {
                    // Restaurar la entrada antigua si la asignacion falla.
                    GpuSsboBuffer restored{};
                    restored.buffer = old_vk;
                    restored.alloc = old_alloc;
                    restored.base_va = grow_va;
                    restored.size_bytes = old_sz;
                    restored.gpu_written = was_gpu_written;
                    restored.from_compute = was_from_compute;
                    restored.indirect_eligible = was_indirect_eligible;
                    restored.write_gen = old_gen;
                    restored.last_used_frame = frame_counter_;
                    restored.initialized = true;
                    auto [it_r, _] = ssbo_buffer_cache_.emplace(grow_va, restored);
                    ssbo_cache_total_bytes_ += old_sz;
                    if (out_raw_offset != nullptr) {
                        *out_raw_offset = rel_off;
                    }
                    return &it_r->second;
                }
                RetiredSsboBuffer r{};
                r.buffer = old_vk;
                r.alloc = old_alloc;
                r.retire_after_frame = frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight) + 1ULL;
                retired_ssbo_buffers_.push_back(r);
                ind_san_dirty_.fill(true);
                GpuSsboBuffer nb{};
                nb.buffer = new_vk;
                nb.alloc = new_alloc;
                nb.base_va = grow_va;
                nb.size_bytes = grow_size;
                nb.gpu_written = was_gpu_written;
                nb.from_compute = was_from_compute;
                nb.indirect_eligible = was_indirect_eligible;
                nb.write_gen = old_gen;
                nb.last_used_frame = frame_counter_;
                nb.initialized = was_gpu_written;
                if (was_gpu_written) {
                    VkMemoryBarrier2 pre_c{};
                    pre_c.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
                    pre_c.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT;
                    pre_c.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT;
                    pre_c.dstStageMask = VK_PIPELINE_STAGE_2_TRANSFER_BIT;
                    pre_c.dstAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT;
                    VkDependencyInfo dep_c{};
                    dep_c.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                    dep_c.memoryBarrierCount = 1;
                    dep_c.pMemoryBarriers = &pre_c;
                    vkCmdPipelineBarrier2(cmd, &dep_c);
                    VkBufferCopy cp{};
                    cp.srcOffset = 0;
                    cp.dstOffset = 0;
                    cp.size = old_sz;
                    vkCmdCopyBuffer(cmd, old_vk, new_vk, 1, &cp);
                    if (grow_size > old_sz) {
                        vkCmdFillBuffer(cmd, new_vk, old_sz, (grow_size - old_sz) & ~static_cast<VkDeviceSize>(3u), 0u);
                    }
                    io_uploaded_any = true;
                }
                auto [it_n, _] = ssbo_buffer_cache_.emplace(grow_va, nb);
                ssbo_cache_total_bytes_ += grow_size;
                buf = &it_n->second;
                if (out_raw_offset != nullptr) {
                    *out_raw_offset = rel_off;
                }
            }
        }
    }

    if (buf == nullptr) {
        // Evitar solapamiento con el bloque inmediato siguiente en `ssbo_buffer_cache_`.
        auto next_it = ssbo_buffer_cache_.lower_bound(guest_va);
        if (next_it != ssbo_buffer_cache_.end() && next_it->first > guest_va) {
            const VkDeviceSize gap = static_cast<VkDeviceSize>(next_it->first - guest_va) & ~static_cast<VkDeviceSize>(3u);
            if (gap < req_size) {
                if (gap >= 16u) {
                    req_size = gap;
                } else {
                    return nullptr;
                }
            }
        }
        while (ssbo_buffer_cache_.size() >= kMaxSsboCacheBuffers ||
               ssbo_cache_total_bytes_ + req_size > kMaxSsboCacheTotalBytes) {
            if (!evict_one_lru_ssbo_buffer(guest_va)) {
                return nullptr;
            }
        }
        VkBufferCreateInfo bci{};
        bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        bci.size = req_size;
        bci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT |
                    VK_BUFFER_USAGE_INDEX_BUFFER_BIT |
                    VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
        bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        VmaAllocationCreateInfo aci{};
        aci.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
        VkBuffer new_vk = VK_NULL_HANDLE;
        VmaAllocation new_alloc = nullptr;
        if (vmaCreateBuffer(ctx_->allocator_handle(), &bci, &aci, &new_vk, &new_alloc, nullptr) != VK_SUCCESS) {
            return nullptr;
        }
        GpuSsboBuffer nb{};
        nb.buffer = new_vk;
        nb.alloc = new_alloc;
        nb.base_va = guest_va;
        nb.size_bytes = req_size;
        nb.gpu_written = false;
        nb.write_gen = 0;
        nb.cpu_hash = 0;
        nb.last_used_frame = frame_counter_;
        nb.initialized = false;
        auto [it_n, _] = ssbo_buffer_cache_.emplace(guest_va, nb);
        ssbo_cache_total_bytes_ += req_size;
        buf = &it_n->second;
        if (out_raw_offset != nullptr) {
            *out_raw_offset = 0;
        }
    }

    // Carga inicial o re-sync CPU -> GPU para buffers que NO son propiedad exclusiva de GPU.
    const bool need_init = !buf->initialized;
    bool need_upload = need_init;
    std::uint64_t sampled_hash = buf->cpu_hash;
    if (!need_init && !buf->gpu_written && checked_this_frame.insert(buf->base_va).second) {
        std::uint64_t h = 0;
        if (yotei_runtime_hash_guest_buffer_sample(buf->base_va, static_cast<std::uint64_t>(buf->size_bytes), &h) == YoteiStatus::Ok) {
            if (h != buf->cpu_hash) {
                sampled_hash = h;
                need_upload = true;
            }
        }
    }
    if (need_upload) {
        checked_this_frame.insert(buf->base_va);
        const VkDeviceSize aligned_stg = (io_staging_cursor + 15u) & ~static_cast<VkDeviceSize>(15u);
        const bool can_stage = (rdna2_ssbo_staging_buffers_[current_frame_] != VK_NULL_HANDLE &&
                                rdna2_ssbo_staging_mapped_[current_frame_] != nullptr &&
                                aligned_stg + buf->size_bytes <= kRdna2SsboStagingBytes);
        std::size_t copied = 0;
        if (can_stage) {
            auto* dst = static_cast<std::uint8_t*>(rdna2_ssbo_staging_mapped_[current_frame_]) + aligned_stg;
            if (yotei_runtime_copy_guest_buffer_bytes(
                    buf->base_va,
                    static_cast<std::uint64_t>(buf->size_bytes),
                    dst,
                    static_cast<std::size_t>(buf->size_bytes),
                    &copied) != YoteiStatus::Ok) {
                copied = 0;
            }
            if (copied > 0 && copied < static_cast<std::size_t>(buf->size_bytes)) {
                std::memset(dst + copied, 0, static_cast<std::size_t>(buf->size_bytes) - copied);
            }
        }
        if (copied > 0) {
            if (!need_init) {
                VkMemoryBarrier2 pre_up{};
                pre_up.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
                pre_up.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                      VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                                      VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT |
                                      VK_PIPELINE_STAGE_2_INDEX_INPUT_BIT |
                                      VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT |
                                      VK_PIPELINE_STAGE_2_TRANSFER_BIT;
                pre_up.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                                       VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT |
                                       VK_ACCESS_2_INDEX_READ_BIT |
                                       VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT |
                                       VK_ACCESS_2_TRANSFER_READ_BIT |
                                       VK_ACCESS_2_TRANSFER_WRITE_BIT;
                pre_up.dstStageMask = VK_PIPELINE_STAGE_2_TRANSFER_BIT;
                pre_up.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                VkDependencyInfo dep_up{};
                dep_up.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                dep_up.memoryBarrierCount = 1;
                dep_up.pMemoryBarriers = &pre_up;
                vkCmdPipelineBarrier2(cmd, &dep_up);
            }
            VkBufferCopy cp{};
            cp.srcOffset = aligned_stg;
            cp.dstOffset = 0;
            cp.size = buf->size_bytes;
            vkCmdCopyBuffer(cmd, rdna2_ssbo_staging_buffers_[current_frame_], buf->buffer, 1, &cp);
            io_staging_cursor = aligned_stg + buf->size_bytes;
            io_uploaded_any = true;
            std::uint64_t h = sampled_hash;
            if (need_init) {
                (void)yotei_runtime_hash_guest_buffer_sample(buf->base_va, static_cast<std::uint64_t>(buf->size_bytes), &h);
            }
            buf->cpu_hash = h;
            buf->initialized = true;
        } else if (need_init) {
            vkCmdFillBuffer(cmd, buf->buffer, 0, buf->size_bytes & ~static_cast<VkDeviceSize>(3u), 0u);
            io_uploaded_any = true;
            buf->cpu_hash = 0;
            if (can_stage) {
                buf->initialized = true;
            }
        }
    }
    (void)is_write;
    return buf;
}

void VkSwapchain::collect_retired_ssbo_buffers(bool force_all) noexcept {
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr) {
        retired_ssbo_buffers_.clear();
        return;
    }
    VmaAllocator alloc = ctx_->allocator_handle();
    for (auto it = retired_ssbo_buffers_.begin(); it != retired_ssbo_buffers_.end();) {
        if (force_all || frame_counter_ >= it->retire_after_frame) {
            if (it->buffer != VK_NULL_HANDLE) {
                vmaDestroyBuffer(alloc, it->buffer, it->alloc);
            }
            it = retired_ssbo_buffers_.erase(it);
        } else {
            ++it;
        }
    }
}

void VkSwapchain::destroy_ssbo_buffers() noexcept {
    collect_retired_ssbo_buffers(true);
    if (ctx_ != nullptr && ctx_->allocator_handle() != nullptr) {
        VmaAllocator alloc = ctx_->allocator_handle();
        for (auto& [va, buf] : ssbo_buffer_cache_) {
            if (buf.buffer != VK_NULL_HANDLE) {
                vmaDestroyBuffer(alloc, buf.buffer, buf.alloc);
            }
        }
    }
    ssbo_buffer_cache_.clear();
    ssbo_cache_total_bytes_ = 0;
    known_indirect_pages_.clear();
}

void VkSwapchain::destroy_depth_surfaces() noexcept {
    collect_retired_depth_surfaces(true);
    if (ctx_ != nullptr) {
        const VkDevice dev = ctx_->device();
        VmaAllocator alloc = ctx_->allocator_handle();
        for (auto& [va, surf] : depth_surface_cache_) {
            if (dev != VK_NULL_HANDLE && surf.stencil_view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, surf.stencil_view, nullptr);
            }
            if (dev != VK_NULL_HANDLE && surf.depth_view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, surf.depth_view, nullptr);
            }
            if (dev != VK_NULL_HANDLE && surf.ds_view != VK_NULL_HANDLE) {
                vkDestroyImageView(dev, surf.ds_view, nullptr);
            }
            if (alloc != nullptr && surf.image != VK_NULL_HANDLE) {
                vmaDestroyImage(alloc, surf.image, surf.alloc);
            }
        }
    }
    depth_surface_cache_.clear();
    stencil_va_to_depth_va_.clear();
    pending_vk_db_clear_.clear();
    depth_cache_total_bytes_ = 0;
}

bool VkSwapchain::capture_last_cb0_to_png(const std::string& png_path,
                                          std::uint64_t* out_nonzero_pixels,
                                          std::uint64_t* out_total_pixels,
                                          Cb0CaptureMetrics* out_metrics) {
    if (out_nonzero_pixels != nullptr) {
        *out_nonzero_pixels = 0;
    }
    if (out_total_pixels != nullptr) {
        *out_total_pixels = 0;
    }
    if (out_metrics != nullptr) {
        *out_metrics = Cb0CaptureMetrics{};
    }
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr) {
        return false;
    }
    // Fase 26: alinear la VA capturada con Ruta 1B (priorizar `active_preferred_cb0_va_` si es 2D valido y escrito).
    auto is_capturable_cb0 = [&](std::uint64_t va) -> bool {
        if (va == 0) {
            return false;
        }
        auto cit = cb0_surface_cache_.find(va);
        return cit != cb0_surface_cache_.end() && cit->second.image != VK_NULL_HANDLE &&
               !cit->second.is_3d && (cit->second.initialized || cit->second.gpu_written) &&
               cit->second.current_layout != VK_IMAGE_LAYOUT_UNDEFINED;
    };
    std::uint64_t capture_va = 0;
    if (is_capturable_cb0(last_presented_cb0_va_)) {
        capture_va = last_presented_cb0_va_;
    } else if (is_capturable_cb0(active_preferred_cb0_va_)) {
        capture_va = active_preferred_cb0_va_;
    } else if (is_capturable_cb0(last_cb0_rendered_va_)) {
        capture_va = last_cb0_rendered_va_;
    }
    if (capture_va == 0) {
        return false;
    }
    auto it = cb0_surface_cache_.find(capture_va);
    ctx_->wait_idle();
    Cb0Surface& cb0 = it->second;
    const std::size_t total_px = static_cast<std::size_t>(cb0.width) * static_cast<std::size_t>(cb0.height);
    const std::uint32_t bpp = vk_format_bytes_per_pixel(cb0.format);
    const VkDeviceSize byte_size = static_cast<VkDeviceSize>(total_px * bpp);

    VkBuffer staging = VK_NULL_HANDLE;
    VmaAllocation staging_alloc = nullptr;
    VmaAllocationInfo staging_info{};
    VkBufferCreateInfo bci{};
    bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
    bci.size = byte_size;
    bci.usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT;
    bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    VmaAllocationCreateInfo baci{};
    baci.usage = VMA_MEMORY_USAGE_AUTO;
    baci.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_RANDOM_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;
    if (vmaCreateBuffer(ctx_->allocator_handle(), &bci, &baci, &staging, &staging_alloc, &staging_info) != VK_SUCCESS ||
        staging_info.pMappedData == nullptr) {
        return false;
    }

    VkCommandBuffer cmd = command_buffers_[0];
    vkResetCommandBuffer(cmd, 0);
    VkCommandBufferBeginInfo bi{};
    bi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    vkBeginCommandBuffer(cmd, &bi);

    VkImageMemoryBarrier2 to_src{};
    to_src.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
    to_src.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    to_src.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT;
    to_src.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
    to_src.dstAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
    to_src.oldLayout = cb0.current_layout;
    to_src.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
    to_src.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_src.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_src.image = cb0.image;
    to_src.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    VkDependencyInfo dep{};
    dep.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
    dep.imageMemoryBarrierCount = 1;
    dep.pImageMemoryBarriers = &to_src;
    vkCmdPipelineBarrier2(cmd, &dep);

    VkBufferImageCopy region{};
    region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    region.imageExtent = {cb0.width, cb0.height, 1};
    vkCmdCopyImageToBuffer(cmd, cb0.image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, staging, 1, &region);
    vkEndCommandBuffer(cmd);
    cb0.current_layout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;

    VkCommandBufferSubmitInfo csi{};
    csi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO;
    csi.commandBuffer = cmd;
    VkSubmitInfo2 si{};
    si.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO_2;
    si.commandBufferInfoCount = 1;
    si.pCommandBufferInfos = &csi;
    const VkResult sr = vkQueueSubmit2(ctx_->graphics_queue(), 1, &si, VK_NULL_HANDLE);
    ctx_->wait_idle();
    if (sr != VK_SUCCESS) {
        vmaDestroyBuffer(ctx_->allocator_handle(), staging, staging_alloc);
        return false;
    }
    vmaInvalidateAllocation(ctx_->allocator_handle(), staging_alloc, 0, VK_WHOLE_SIZE);

    const auto* src_bytes = static_cast<const std::uint8_t*>(staging_info.pMappedData);
    const bool already_srgb = (cb0.format == VK_FORMAT_B8G8R8A8_SRGB);
    std::vector<std::uint8_t> rgba(total_px * 4u);
    std::uint64_t nonzero = 0;
    std::uint64_t lin_nonzero = 0;
    Cb0CaptureMetrics metrics{};
    metrics.total_pixels = static_cast<std::uint64_t>(total_px);
    metrics.surface_format = cb0.format;
    metrics.surface_va = capture_va;
    metrics.min_linear_rgb[0] = metrics.min_linear_rgb[1] = metrics.min_linear_rgb[2] =
        std::numeric_limits<float>::max();
    metrics.max_linear_rgb[0] = metrics.max_linear_rgb[1] = metrics.max_linear_rgb[2] =
        -std::numeric_limits<float>::max();
    bool any_finite[3] = {false, false, false};
    std::unordered_map<std::uint32_t, std::uint64_t> rgb_hist;
    rgb_hist.reserve(1024);
    for (std::size_t i = 0; i < total_px; ++i) {
        std::uint8_t r = 0, g = 0, b = 0, a = 255;
        if (already_srgb) {
            r = src_bytes[i * bpp + 2u];
            g = src_bytes[i * bpp + 1u];
            b = src_bytes[i * bpp + 0u];
            const std::uint8_t c3 = src_bytes[i * bpp + 3u];
            a = (c3 == 0u) ? 255u : c3;
            if (r != 0u || g != 0u || b != 0u) {
                ++lin_nonzero;
            }
        } else {
            float lin[4]{};
            decode_pixel_to_linear_rgba(src_bytes + i * bpp, cb0.format, lin);
            bool px_nz = false;
            for (int c = 0; c < 3; ++c) {
                if (std::isfinite(lin[c])) {
                    any_finite[c] = true;
                    metrics.min_linear_rgb[c] = std::min(metrics.min_linear_rgb[c], lin[c]);
                    metrics.max_linear_rgb[c] = std::max(metrics.max_linear_rgb[c], lin[c]);
                    if (lin[c] != 0.0f) {
                        px_nz = true;
                    }
                }
            }
            if (px_nz) {
                ++lin_nonzero;
            }
            r = linear_to_srgb_u8(lin[0]);
            g = linear_to_srgb_u8(lin[1]);
            b = linear_to_srgb_u8(lin[2]);
            const std::uint8_t a_u8 = static_cast<std::uint8_t>(
                std::lround(std::clamp(std::isfinite(lin[3]) ? lin[3] : 1.0f, 0.0f, 1.0f) * 255.0f));
            a = (a_u8 == 0u) ? 255u : a_u8;
        }
        rgba[i * 4u + 0u] = r;
        rgba[i * 4u + 1u] = g;
        rgba[i * 4u + 2u] = b;
        rgba[i * 4u + 3u] = a;
        if (r != 0u || g != 0u || b != 0u) {
            ++nonzero;
        }
        metrics.min_rgba[0] = std::min(metrics.min_rgba[0], r);
        metrics.min_rgba[1] = std::min(metrics.min_rgba[1], g);
        metrics.min_rgba[2] = std::min(metrics.min_rgba[2], b);
        metrics.min_rgba[3] = std::min(metrics.min_rgba[3], a);
        metrics.max_rgba[0] = std::max(metrics.max_rgba[0], r);
        metrics.max_rgba[1] = std::max(metrics.max_rgba[1], g);
        metrics.max_rgba[2] = std::max(metrics.max_rgba[2], b);
        metrics.max_rgba[3] = std::max(metrics.max_rgba[3], a);
        const std::uint32_t key = (static_cast<std::uint32_t>(r) << 16)
                                | (static_cast<std::uint32_t>(g) << 8)
                                | static_cast<std::uint32_t>(b);
        ++rgb_hist[key];
    }
    for (int c = 0; c < 3; ++c) {
        if (!any_finite[c]) {
            metrics.min_linear_rgb[c] = 0.0f;
            metrics.max_linear_rgb[c] = 0.0f;
        }
    }
    metrics.linear_nonzero_pixels = lin_nonzero;
    vmaDestroyBuffer(ctx_->allocator_handle(), staging, staging_alloc);

    std::uint32_t dom_key = 0;
    std::uint64_t dom_count = 0;
    for (const auto& [k, cnt] : rgb_hist) {
        if (cnt > dom_count) {
            dom_count = cnt;
            dom_key = k;
        }
    }
    metrics.nonzero_pixels = nonzero;
    metrics.unique_rgb_count = static_cast<std::uint64_t>(rgb_hist.size());
    metrics.dominant_rgb[0] = static_cast<std::uint8_t>((dom_key >> 16) & 0xFFu);
    metrics.dominant_rgb[1] = static_cast<std::uint8_t>((dom_key >> 8) & 0xFFu);
    metrics.dominant_rgb[2] = static_cast<std::uint8_t>(dom_key & 0xFFu);

    std::uint32_t min_x = cb0.width;
    std::uint32_t min_y = cb0.height;
    std::uint32_t max_x = 0;
    std::uint32_t max_y = 0;
    std::uint64_t non_dom = 0;
    for (std::uint32_t y = 0; y < cb0.height; ++y) {
        for (std::uint32_t x = 0; x < cb0.width; ++x) {
            const std::size_t idx = (static_cast<std::size_t>(y) * cb0.width + x) * 4u;
            const std::uint32_t key = (static_cast<std::uint32_t>(rgba[idx]) << 16)
                                    | (static_cast<std::uint32_t>(rgba[idx + 1u]) << 8)
                                    | static_cast<std::uint32_t>(rgba[idx + 2u]);
            if (key != dom_key) {
                ++non_dom;
                min_x = std::min(min_x, x);
                min_y = std::min(min_y, y);
                max_x = std::max(max_x, x);
                max_y = std::max(max_y, y);
            }
        }
    }
    metrics.non_clear_pixels = non_dom;
    if (non_dom > 0) {
        metrics.bbox_min_x = min_x;
        metrics.bbox_min_y = min_y;
        metrics.bbox_max_x = max_x;
        metrics.bbox_max_y = max_y;
    }
    if (out_nonzero_pixels != nullptr) {
        *out_nonzero_pixels = nonzero;
    }
    if (out_total_pixels != nullptr) {
        *out_total_pixels = static_cast<std::uint64_t>(total_px);
    }
    if (out_metrics != nullptr) {
        *out_metrics = metrics;
    }
    return write_rgba8_png(png_path, cb0.width, cb0.height, rgba);
}

void VkSwapchain::shutdown() noexcept {
    if (ctx_ == nullptr) {
        return;
    }
    ctx_->wait_idle();
    destroy_depth_surfaces();
    destroy_ssbo_buffers();
    destroy_hd_tex_surfaces();
    destroy_cb0_surfaces();
    destroy_rdna2_descriptors();
    destroy_upload_resources();
    destroy_swapchain_resources();
    destroy_frame_sync_and_commands();
    // Fase 22: la tabla de productores de traza solo vive mientras la ventana de traza esta abierta.
    trace_va_producers_.clear();
    trace_producers_active_ = false;

    if (surface_ != VK_NULL_HANDLE && ctx_->instance() != VK_NULL_HANDLE) {
        vkDestroySurfaceKHR(ctx_->instance(), surface_, nullptr);
        surface_ = VK_NULL_HANDLE;
    }
    present_queue_ = VK_NULL_HANDLE;
    present_queue_family_ = 0;
    supports_transfer_dst_ = false;
    needs_recreate_ = false;
    ctx_ = nullptr;
}

} // namespace yotei::gpu
