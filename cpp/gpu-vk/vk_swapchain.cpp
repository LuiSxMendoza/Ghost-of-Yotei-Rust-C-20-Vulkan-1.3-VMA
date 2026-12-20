// Implementacion del swapchain Vulkan 1.3 (Dynamic Rendering + synchronization2).

#include "gpu-vk/vk_swapchain.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <fstream>
#include <limits>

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
    config_ = config;
    current_frame_ = 0;
    frame_counter_ = 0;
    guest_blit_counter_ = 0;
    pm4_draw_counter_ = 0;
    pm4_dispatch_counter_ = 0;
    pm4_descriptor_bind_counter_ = 0;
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
    VkFormatProperties src_fmt_props{};
    VkFormatProperties dst_fmt_props{};
    vkGetPhysicalDeviceFormatProperties(phys, VK_FORMAT_R8G8B8A8_UNORM, &src_fmt_props);
    vkGetPhysicalDeviceFormatProperties(phys, chosen_fmt.format, &dst_fmt_props);
    const bool blit_formats_ok =
        ((src_fmt_props.optimalTilingFeatures & VK_FORMAT_FEATURE_BLIT_SRC_BIT) != 0) &&
        ((src_fmt_props.optimalTilingFeatures & VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT) != 0) &&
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
    if (vkWaitForFences(dev, 1, &frame_fence, VK_TRUE, (std::numeric_limits<std::uint64_t>::max)()) != VK_SUCCESS) {
        last_error_ = "vkWaitForFences fallo";
        return false;
    }
    // Liberar superficies CB0 retiradas cuyos command buffers en vuelo ya finalizaron.
    collect_retired_cb0_surfaces(false);

    std::uint32_t image_index = 0;
    const VkResult acq = vkAcquireNextImageKHR(
        dev,
        swapchain_,
        (std::numeric_limits<std::uint64_t>::max)(),
        image_available_semaphores_[current_frame_],
        VK_NULL_HANDLE,
        &image_index);

    if (acq == VK_ERROR_OUT_OF_DATE_KHR) {
        needs_recreate_ = true;
        return recreate(window);
    }
    if (acq != VK_SUCCESS && acq != VK_SUBOPTIMAL_KHR) {
        last_error_ = "vkAcquireNextImageKHR fallo (VkResult=" + std::to_string(static_cast<int>(acq)) + ")";
        return false;
    }

    // Si la imagen adquirida sigue vinculada a otro fence de frame in flight, esperamos antes de reusarla.
    if (images_in_flight_[image_index] != VK_NULL_HANDLE && images_in_flight_[image_index] != frame_fence) {
        vkWaitForFences(dev, 1, &images_in_flight_[image_index], VK_TRUE, (std::numeric_limits<std::uint64_t>::max)());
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

    // 1) Pool de descriptores para los 2 frames en vuelo x 64 slots/frame:
    //    binding 0 = V# SSBO RW (64 KiB), binding 1 = sampler2D[8] T#/S# multi-textura,
    //    binding 2 = SMEM/SRT SSBO (4 KiB), binding 3 = UAV storageImage RGBA8 (Compute).
    constexpr std::uint32_t kTotalSets = kMaxFramesInFlight * kMaxRdna2SlotsPerFrame;
    std::array<VkDescriptorPoolSize, 3> pool_sizes{};
    pool_sizes[0].type = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    pool_sizes[0].descriptorCount = kTotalSets * 2u;
    pool_sizes[1].type = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    pool_sizes[1].descriptorCount = kTotalSets * kMaxSampledTexSlots;
    pool_sizes[2].type = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    pool_sizes[2].descriptorCount = kTotalSets;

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

    // 2) Fase 17: banco residente de 8 texturas 2D (256x256 RGBA8) para Set 0 binding 1 (`sampler2D[8]`).
    VkImageCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.imageType = VK_IMAGE_TYPE_2D;
    ici.format = VK_FORMAT_R8G8B8A8_UNORM;
    ici.extent = {kRdna2TexWidth, kRdna2TexHeight, 1};
    ici.mipLevels = 1;
    ici.arrayLayers = 1;
    ici.samples = VK_SAMPLE_COUNT_1_BIT;
    ici.tiling = VK_IMAGE_TILING_OPTIMAL;
    ici.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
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
        iv_ci.format = VK_FORMAT_R8G8B8A8_UNORM;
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

    // 2b) Buffers staging VMA por frame en vuelo (hasta kMaxTexUploadsPerFrame x 256x256x4 = 1 MiB)
    //     para permitir multiples subidas de T# en un mismo command buffer sin carreras CPU/GPU.
    const VkDeviceSize kSingleTexBytes = static_cast<VkDeviceSize>(kRdna2TexWidth) * kRdna2TexHeight * 4u;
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

    // 3) SSBOs multi-slot por frame en vuelo (32 slots): binding 0 = V# (64 KiB/slot) y
    //    binding 2 = constantes SMEM/SRT (4 KiB/slot), ambos alineados a 4 KiB/64 KiB.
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

        std::array<VkDescriptorImageInfo, kMaxSampledTexSlots> img_infos{};
        for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
            img_infos[t].sampler = rdna2_sampler_;
            img_infos[t].imageView = rdna2_tex_views_[t];
            img_infos[t].imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        }

        VkDescriptorImageInfo uav_info{};
        uav_info.sampler = VK_NULL_HANDLE;
        uav_info.imageView = rdna2_uav_view_;
        uav_info.imageLayout = VK_IMAGE_LAYOUT_GENERAL;

        for (std::uint32_t s = 0; s < kMaxRdna2SlotsPerFrame; ++s) {
            VkDescriptorBufferInfo vbuf_info{};
            vbuf_info.buffer = rdna2_ssbo_buffers_[i];
            vbuf_info.offset = static_cast<VkDeviceSize>(s) * kRdna2SsboBytes;
            vbuf_info.range = kRdna2SsboBytes;

            VkDescriptorBufferInfo smem_info{};
            smem_info.buffer = rdna2_smem_buffers_[i];
            smem_info.offset = static_cast<VkDeviceSize>(s) * kRdna2SmemBytes;
            smem_info.range = kRdna2SmemBytes;

            std::array<VkWriteDescriptorSet, 4> writes{};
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
            writes[3].descriptorCount = 1;
            writes[3].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
            writes[3].pImageInfo = &uav_info;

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
        if (rdna2_uav_image_ != VK_NULL_HANDLE) {
            vmaDestroyImage(alloc, rdna2_uav_image_, rdna2_uav_alloc_);
            rdna2_uav_image_ = VK_NULL_HANDLE;
            rdna2_uav_alloc_ = nullptr;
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
    if (vkWaitForFences(dev, 1, &frame_fence, VK_TRUE, (std::numeric_limits<std::uint64_t>::max)()) != VK_SUCCESS) {
        last_error_ = "vkWaitForFences fallo";
        return false;
    }
    // Liberar superficies CB0 retiradas cuyos command buffers en vuelo ya finalizaron.
    collect_retired_cb0_surfaces(false);

    std::uint32_t image_index = 0;
    const VkResult acq = vkAcquireNextImageKHR(
        dev,
        swapchain_,
        (std::numeric_limits<std::uint64_t>::max)(),
        image_available_semaphores_[current_frame_],
        VK_NULL_HANDLE,
        &image_index);

    if (acq == VK_ERROR_OUT_OF_DATE_KHR) {
        needs_recreate_ = true;
        return recreate(window);
    }
    if (acq != VK_SUCCESS && acq != VK_SUBOPTIMAL_KHR) {
        last_error_ = "vkAcquireNextImageKHR fallo (VkResult=" + std::to_string(static_cast<int>(acq)) + ")";
        return false;
    }

    if (images_in_flight_[image_index] != VK_NULL_HANDLE && images_in_flight_[image_index] != frame_fence) {
        vkWaitForFences(dev, 1, &images_in_flight_[image_index], VK_TRUE, (std::numeric_limits<std::uint64_t>::max)());
    }
    images_in_flight_[image_index] = frame_fence;

    if (vkResetFences(dev, 1, &frame_fence) != VK_SUCCESS) {
        last_error_ = "vkResetFences fallo";
        return false;
    }

    const bool can_blit = frame.rgba_pixels != nullptr && frame.width > 0 && frame.height > 0 &&
                          supports_transfer_dst_ && ensure_upload_slot(current_frame_, frame.width, frame.height);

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

    // Fase 12: preparar y actualizar los descriptores RDNA2 (Set 0: V# SSBO + T#/S# sampler)
    // antes de ejecutar `DISPATCH_*` o `DRAW_*` en Vulkan 1.3.
    bool have_rdna2_set = false;
    if (overlay_pipeline != nullptr && overlay_pipeline->descriptor_set_layout() != VK_NULL_HANDLE) {
        have_rdna2_set = ensure_rdna2_descriptors(overlay_pipeline->descriptor_set_layout());
        if (have_rdna2_set && !rdna2_tex_layout_ready_) {
            // Fase 17: transicion inicial de los 8 slots de textura T# (SHADER_READ_ONLY) y la
            // imagen UAV de respaldo (GENERAL) en una sola barrera sincronizada.
            std::array<VkImageMemoryBarrier2, kMaxSampledTexSlots + 1> init_imgs{};
            for (std::uint32_t t = 0; t < kMaxSampledTexSlots; ++t) {
                init_imgs[t].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                init_imgs[t].srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                init_imgs[t].srcAccessMask = 0;
                init_imgs[t].dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                init_imgs[t].dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                init_imgs[t].oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
                init_imgs[t].newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                init_imgs[t].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                init_imgs[t].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                init_imgs[t].image = rdna2_tex_images_[t];
                init_imgs[t].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            }
            auto& uav_init = init_imgs[kMaxSampledTexSlots];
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

            VkDependencyInfo dep_tex{};
            dep_tex.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_tex.imageMemoryBarrierCount = static_cast<std::uint32_t>(init_imgs.size());
            dep_tex.pImageMemoryBarriers = init_imgs.data();
            vkCmdPipelineBarrier2(cmd, &dep_tex);
            rdna2_tex_layout_ready_ = true;
        }
        // Helper local (Fase 15): escribe un slot `s` del SSBO V# (64 B cabecera + carga util
        // hasta 64 KiB) y del SSBO SMEM/SRT (hasta 4 KiB) para un draw o dispatch concreto.
        auto write_slot_buffers = [&](std::uint32_t slot_idx,
                                      const std::uint8_t* vsharp_bytes,
                                      std::size_t vsharp_len,
                                      const std::uint8_t* smem_bytes,
                                      std::size_t smem_len) {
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
                const std::size_t slen = (smem_bytes != nullptr)
                    ? std::min(smem_len, static_cast<std::size_t>(kRdna2SmemBytes))
                    : 0u;
                if (slen > 0) {
                    std::memcpy(sdst, smem_bytes, slen);
                }
                if (slen < static_cast<std::size_t>(kRdna2SmemBytes)) {
                    std::memset(sdst + slen, 0, static_cast<std::size_t>(kRdna2SmemBytes) - slen);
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
                                                std::uint64_t thash) {
            if (!have_rdna2_set || tex_slot >= kMaxSampledTexSlots || rgba == nullptr ||
                tw != kRdna2TexWidth || th != kRdna2TexHeight ||
                rdna2_tex_staging_mapped_[current_frame_] == nullptr) {
                return;
            }
            if (taddr == rdna2_tex_cached_addrs_[tex_slot] &&
                thash == rdna2_tex_cached_hashes_[tex_slot] &&
                rdna2_tex_cached_addrs_[tex_slot] != 0) {
                ++pm4_tsharp_cache_hit_counter_;
                return;
            }
            if (tex_uploads_this_frame >= kMaxTexUploadsPerFrame) {
                return;
            }
            const std::size_t single_bytes = static_cast<std::size_t>(kRdna2TexWidth) * kRdna2TexHeight * 4u;
            const VkDeviceSize staging_off = static_cast<VkDeviceSize>(tex_uploads_this_frame) * single_bytes;
            auto* dst_ptr = static_cast<std::uint8_t*>(rdna2_tex_staging_mapped_[current_frame_]) + staging_off;
            std::memcpy(dst_ptr, rgba, single_bytes);
            ++tex_uploads_this_frame;
            vmaFlushAllocation(ctx_->allocator_handle(), rdna2_tex_staging_allocs_[current_frame_], 0, VK_WHOLE_SIZE);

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
            ++pm4_tsharp_upload_counter_;
        };

        // Helper local (Fase 17): enlaza todos los slots `T#` (`0..7`) de un draw o dispatch,
        // priorizando encadenado GPU-to-GPU desde `cb0_surface_cache_` (CB0 o UAV) con barrera
        // `vkCmdPipelineBarrier2` por superficie y cayendo a subida CPU solo si no esta en GPU.
        auto bind_sampled_tex_slots = [&](const std::array<GuestFramePresentData::TexSlotBind, kMaxSampledTexSlots>& slots,
                                          std::uint32_t slot_count,
                                          std::uint64_t exclude_va) {
            if (!have_rdna2_set) {
                return;
            }
            const std::uint32_t n = std::min(slot_count, kMaxSampledTexSlots);
            for (std::uint32_t t = 0; t < n; ++t) {
                const auto& ts = slots[t];
                bool bound_from_gpu = false;
                if (ts.addr != 0 && ts.addr != exclude_va) {
                    auto src_it = cb0_surface_cache_.find(ts.addr);
                    if (src_it != cb0_surface_cache_.end() &&
                        (src_it->second.initialized || src_it->second.gpu_written) &&
                        src_it->second.image != VK_NULL_HANDLE) {
                        Cb0Surface& src_cb0 = src_it->second;
                        // Fase 17: si el slot `t` ya contiene la misma superficie GPU en la misma
                        // generacion de escritura, omitir blit y barreras redundantes.
                        if (rdna2_tex_cached_addrs_[t] == ts.addr &&
                            rdna2_tex_cached_gens_[t] == src_cb0.write_gen &&
                            src_cb0.write_gen != 0) {
                            bound_from_gpu = true;
                            ++pm4_tsharp_cache_hit_counter_;
                        } else {
                        VkImageMemoryBarrier2 prep_chain[2]{};
                        prep_chain[0].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                        if (src_cb0.current_layout == VK_IMAGE_LAYOUT_GENERAL) {
                            prep_chain[0].srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                            prep_chain[0].srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
                        } else if (src_cb0.current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
                            prep_chain[0].srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                            prep_chain[0].srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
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
                        prep_chain[1].srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                        prep_chain[1].srcAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                        prep_chain[1].dstStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                        prep_chain[1].dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                        prep_chain[1].oldLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                        prep_chain[1].newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                        prep_chain[1].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        prep_chain[1].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        prep_chain[1].image = rdna2_tex_images_[t];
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
                        blit_r.srcOffsets[1] = {static_cast<std::int32_t>(src_cb0.width), static_cast<std::int32_t>(src_cb0.height), 1};
                        blit_r.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
                        blit_r.dstOffsets[0] = {0, 0, 0};
                        blit_r.dstOffsets[1] = {static_cast<std::int32_t>(kRdna2TexWidth), static_cast<std::int32_t>(kRdna2TexHeight), 1};

                        VkBlitImageInfo2 blit_i{};
                        blit_i.sType = VK_STRUCTURE_TYPE_BLIT_IMAGE_INFO_2;
                        blit_i.srcImage = src_cb0.image;
                        blit_i.srcImageLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
                        blit_i.dstImage = rdna2_tex_images_[t];
                        blit_i.dstImageLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                        blit_i.regionCount = 1;
                        blit_i.pRegions = &blit_r;
                        blit_i.filter = VK_FILTER_LINEAR;
                        vkCmdBlitImage2(cmd, &blit_i);
                        src_cb0.current_layout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;

                        VkImageMemoryBarrier2 tex_to_read{};
                        tex_to_read.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                        tex_to_read.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                        tex_to_read.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                        tex_to_read.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
                        tex_to_read.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
                        tex_to_read.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                        tex_to_read.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
                        tex_to_read.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        tex_to_read.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        tex_to_read.image = rdna2_tex_images_[t];
                        tex_to_read.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

                        VkDependencyInfo dep_read{};
                        dep_read.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
                        dep_read.imageMemoryBarrierCount = 1;
                        dep_read.pImageMemoryBarriers = &tex_to_read;
                        vkCmdPipelineBarrier2(cmd, &dep_read);

                        rdna2_tex_cached_addrs_[t] = ts.addr;
                        rdna2_tex_cached_hashes_[t] = 0;
                        rdna2_tex_cached_gens_[t] = src_cb0.write_gen;
                        bound_from_gpu = true;
                        ++pm4_surface_chain_hit_counter_;
                        }
                    }
                }
                if (!bound_from_gpu && ts.rgba != nullptr) {
                    upload_tsharp_slot_if_needed(t, ts.rgba, ts.rgba_w, ts.rgba_h, ts.addr, ts.hash);
                }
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
        std::array<std::uint32_t, kMaxRdna2SlotsPerFrame> disp_slots{};
        std::array<std::uint32_t, kMaxRdna2SlotsPerFrame> draw_slots{};
        const std::size_t n_disp = has_batch_dispatches
            ? std::min(frame.pm4_dispatches_count, static_cast<std::size_t>(32u))
            : 0u;
        const std::size_t n_draw = has_batch_draws
            ? std::min(frame.pm4_draws_count, static_cast<std::size_t>(kMaxRdna2SlotsPerFrame) - n_disp)
            : 0u;
        std::array<Cb0Surface*, kMaxRdna2SlotsPerFrame> disp_uav_surfs{};
        disp_uav_surfs.fill(nullptr);

        if (has_batch_dispatches || has_batch_draws) {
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
                // Fase 16: enlazar en Set 0 binding 3 la superficie UAV del GPU Surface Cache
                // correspondiente a `d.uav_addr` (o la imagen de respaldo `rdna2_uav_view_`).
                if (have_rdna2_set) {
                    Cb0Surface* uav = nullptr;
                    if (d.uav_addr >= 0x10000ULL) {
                        const std::uint32_t uw = (d.uav_width >= 16u) ? std::clamp(d.uav_width, 64u, 1920u) : kRdna2TexWidth;
                        const std::uint32_t uh = (d.uav_height >= 16u) ? std::clamp(d.uav_height, 64u, 1080u) : kRdna2TexHeight;
                        uav = ensure_uav_surface(d.uav_addr, uw, uh);
                    }
                    disp_uav_surfs[i] = uav;
                    VkDescriptorImageInfo uav_bind{};
                    uav_bind.sampler = VK_NULL_HANDLE;
                    uav_bind.imageView = (uav != nullptr && uav->view != VK_NULL_HANDLE) ? uav->view : rdna2_uav_view_;
                    uav_bind.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
                    VkWriteDescriptorSet uav_w{};
                    uav_w.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                    uav_w.dstSet = rdna2_desc_sets_[current_frame_][s];
                    uav_w.dstBinding = 3;
                    uav_w.descriptorCount = 1;
                    uav_w.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
                    uav_w.pImageInfo = &uav_bind;
                    vkUpdateDescriptorSets(dev, 1, &uav_w, 0, nullptr);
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
                    frame.pm4_draws[i].smem_bytes_len);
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
        if (wrote_any_slot) {
            vmaFlushAllocation(ctx_->allocator_handle(), rdna2_ssbo_allocs_[current_frame_], 0, VK_WHOLE_SIZE);
            vmaFlushAllocation(ctx_->allocator_handle(), rdna2_smem_allocs_[current_frame_], 0, VK_WHOLE_SIZE);
        }

        // Fase 11/12/14/15/16: ejecutar en orden todos los DISPATCH_* drenados de la cola PM4,
        // transicionando sus superficies UAV a GENERAL para habilitar `OpImageWrite` (binding 3).
        if (has_batch_dispatches && overlay_pipeline != nullptr && overlay_pipeline->is_compute_initialized()) {
            for (std::size_t i = 0; i < n_disp; ++i) {
                const auto& d = frame.pm4_dispatches[i];
                Cb0Surface* uav = disp_uav_surfs[i];
                if (uav != nullptr && uav->image != VK_NULL_HANDLE && uav->current_layout != VK_IMAGE_LAYOUT_GENERAL) {
                    VkImageMemoryBarrier2 to_uav{};
                    to_uav.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
                    if (uav->current_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                        to_uav.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                        to_uav.srcAccessMask = 0;
                    } else if (uav->current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
                        to_uav.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                        to_uav.srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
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
                // Fase 17: enlazar las texturas `T#` de entrada del Compute Shader en sus slots
                // `0..7` (excluyendo la propia superficie UAV destino para evitar conflictos de layout).
                if (d.tex_slot_count > 0) {
                    bind_sampled_tex_slots(d.tex_slots, d.tex_slot_count, d.uav_addr);
                }
                // Fase 17: el Compute Shader ya compila con `OpExecutionMode LocalSize` real desde
                // `COMPUTE_NUM_THREAD_X/Y/Z`, por lo que `vkCmdDispatch` usa `groups_x/y/z` directos
                // sin multiplicar por `threads_x/y` (cubriendo hasta 256x256 workgroups por pase).
                const std::uint32_t gx = (d.groups_x > 0) ? std::min(d.groups_x, 256u) : 1u;
                const std::uint32_t gy = (d.groups_y > 0) ? std::min(d.groups_y, 256u) : 1u;
                const std::uint32_t gz = (d.groups_z > 0) ? std::min(d.groups_z, 8u) : 1u;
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
                vkCmdPushConstants(
                    cmd, overlay_pipeline->compute_layout(), VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(cs_pc), &cs_pc);
                vkCmdDispatch(cmd, gx, gy, gz);
                ++pm4_dispatch_counter_;
                if (using_guest_cs) {
                    ++pm4_guest_dispatch_counter_;
                }
                if (uav != nullptr) {
                    uav->gpu_written = true;
                    ++uav->write_gen;
                    ++pm4_uav_write_counter_;
                }
            }
            // Barrera de memoria CS -> graficos para garantizar visibilidad de escrituras compute.
            VkMemoryBarrier2 cs_to_gfx{};
            cs_to_gfx.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
            cs_to_gfx.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
            cs_to_gfx.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT;
            cs_to_gfx.dstStageMask = VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
            cs_to_gfx.dstAccessMask = VK_ACCESS_2_SHADER_STORAGE_READ_BIT | VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
            VkDependencyInfo dep_cs{};
            dep_cs.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_cs.memoryBarrierCount = 1;
            dep_cs.pMemoryBarriers = &cs_to_gfx;
            vkCmdPipelineBarrier2(cmd, &dep_cs);
        } else if (frame.execute_pm4_compute && overlay_pipeline != nullptr && overlay_pipeline->is_compute_initialized()) {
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
            vkCmdPushConstants(
                cmd, overlay_pipeline->compute_layout(), VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(cs_pc), &cs_pc);
            vkCmdDispatch(cmd, gx, gy, gz);
            ++pm4_dispatch_counter_;
            if (using_guest_cs) {
                ++pm4_guest_dispatch_counter_;
            }
        }

        // Helper local (Fase 15): ejecuta un draw RDNA2 invitado sobre su superficie CB0,
        // acumulando sobre contenido previo con `VK_ATTACHMENT_LOAD_OP_LOAD` salvo en el primer
        // uso de la superficie o cuando el juego emitio un clear explicito (`DMA_DATA` fill).
        auto execute_guest_draw_on_cb0 = [&](const GuestFramePresentData::GuestDrawCmd& dc,
                                             std::uint32_t slot_idx) {
            if (dc.pipeline == VK_NULL_HANDLE || dc.cb0_addr == 0 ||
                overlay_pipeline == nullptr || overlay_pipeline->layout() == VK_NULL_HANDLE) {
                return;
            }
            // Fase 15/17: encadenamiento multi-textura GPU Surface Cache -> `sampler2D[8]` -> VS/PS -> CB0.
            // Enlaza cada slot `T#` (`0..7`) del draw en su propia textura residente para separar la
            // escena/UI del blue-noise `0x9000020000`, con fallback al slot 0 para comandos simples.
            if (dc.tex_slot_count > 0) {
                bind_sampled_tex_slots(dc.tex_slots, dc.tex_slot_count, dc.cb0_addr);
            } else if (dc.tsharp_addr != 0 || dc.tsharp_rgba != nullptr) {
                std::array<GuestFramePresentData::TexSlotBind, kMaxSampledTexSlots> single_slot{};
                single_slot[0].addr = dc.tsharp_addr;
                single_slot[0].rgba = dc.tsharp_rgba;
                single_slot[0].rgba_w = dc.tsharp_rgba_w;
                single_slot[0].rgba_h = dc.tsharp_rgba_h;
                single_slot[0].hash = dc.tsharp_hash;
                bind_sampled_tex_slots(single_slot, 1u, dc.cb0_addr);
            }
            const std::uint32_t req_w = (dc.cb0_width >= 16u) ? std::min(dc.cb0_width, 1920u) : extent_.width;
            const std::uint32_t req_h = (dc.cb0_height >= 16u) ? std::min(dc.cb0_height, 1080u) : extent_.height;
            Cb0Surface* cb0 = ensure_cb0_surface(dc.cb0_addr, req_w, req_h);
            if (cb0 == nullptr) {
                return;
            }

            const bool need_clear = (!cb0->initialized || dc.clear_before);
            VkImageMemoryBarrier2 to_att{};
            to_att.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
            if (cb0->current_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
                to_att.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT;
                to_att.srcAccessMask = 0;
            } else if (cb0->current_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL) {
                to_att.srcStageMask = VK_PIPELINE_STAGE_2_BLIT_BIT;
                to_att.srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
            } else {
                to_att.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
                to_att.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
            }
            to_att.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
            to_att.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT;
            to_att.oldLayout = cb0->current_layout;
            to_att.newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
            to_att.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_att.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            to_att.image = cb0->image;
            to_att.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

            VkDependencyInfo dep_cb0{};
            dep_cb0.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            dep_cb0.imageMemoryBarrierCount = 1;
            dep_cb0.pImageMemoryBarriers = &to_att;
            vkCmdPipelineBarrier2(cmd, &dep_cb0);

            VkRenderingAttachmentInfo cb0_att{};
            cb0_att.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO;
            cb0_att.imageView = cb0->view;
            cb0_att.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
            cb0_att.loadOp = need_clear ? VK_ATTACHMENT_LOAD_OP_CLEAR : VK_ATTACHMENT_LOAD_OP_LOAD;
            cb0_att.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
            cb0_att.clearValue.color.float32[0] = frame.clear_rgba[0];
            cb0_att.clearValue.color.float32[1] = frame.clear_rgba[1];
            cb0_att.clearValue.color.float32[2] = frame.clear_rgba[2];
            cb0_att.clearValue.color.float32[3] = frame.clear_rgba[3];

            const std::uint32_t draw_w = std::min(req_w, cb0->width);
            const std::uint32_t draw_h = std::min(req_h, cb0->height);
            VkRenderingInfo cb0_ri{};
            cb0_ri.sType = VK_STRUCTURE_TYPE_RENDERING_INFO;
            cb0_ri.renderArea = {{0, 0}, {draw_w, draw_h}};
            cb0_ri.layerCount = 1;
            cb0_ri.colorAttachmentCount = 1;
            cb0_ri.pColorAttachments = &cb0_att;

            vkCmdBeginRendering(cmd, &cb0_ri);
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, dc.pipeline);
            const VkDescriptorSet dset = rdna2_desc_sets_[current_frame_][slot_idx];
            if (dset != VK_NULL_HANDLE) {
                vkCmdBindDescriptorSets(
                    cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, overlay_pipeline->layout(), 0, 1, &dset, 0, nullptr);
                ++pm4_descriptor_bind_counter_;
            }
            VkViewport vp{0.0f, 0.0f, static_cast<float>(draw_w), static_cast<float>(draw_h), 0.0f, 1.0f};
            VkRect2D sc{{0, 0}, {draw_w, draw_h}};
            vkCmdSetViewport(cmd, 0, 1, &vp);
            vkCmdSetScissor(cmd, 0, 1, &sc);
            LiftedPushConstants draw_pc{1.0f, 1.0f, 0.0f, 1.0f};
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
            vkCmdDraw(cmd, vcnt, icnt, 0, 0);
            vkCmdEndRendering(cmd);

            cb0->current_layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
            cb0->initialized = true;
            cb0->gpu_written = true;
            ++cb0->write_gen;
            ++cb0->draw_count;
            // Fase 15/17: seleccionar como CB0 presentable la superficie de maxima resolucion y
            // mayor actividad de composicion (`draw_count`), evitando que pases auxiliares del
            // mismo tamano (p. ej. 0x5067be0000 con 1 draw/frame) secuestren 0x5056b90000.
            const std::uint64_t cb0_pixels = static_cast<std::uint64_t>(cb0->width) * static_cast<std::uint64_t>(cb0->height);
            if (last_cb0_rendered_va_ == 0 || cb0_pixels > primary_cb0_pixels_ ||
                (cb0_pixels == primary_cb0_pixels_ && cb0->draw_count > primary_cb0_draws_)) {
                last_cb0_rendered_va_ = dc.cb0_addr;
                primary_cb0_pixels_ = cb0_pixels;
                primary_cb0_draws_ = cb0->draw_count;
            } else if (dc.cb0_addr == last_cb0_rendered_va_) {
                primary_cb0_draws_ = cb0->draw_count;
            }
            ++pm4_guest_draw_counter_;
            ++pm4_draw_counter_;
        };

        if (has_batch_draws) {
            for (std::size_t i = 0; i < n_draw; ++i) {
                execute_guest_draw_on_cb0(frame.pm4_draws[i], draw_slots[i]);
            }
        } else if (frame.execute_pm4_draw && frame.pm4_guest_gfx_pipeline != VK_NULL_HANDLE && frame.pm4_cb0_addr != 0) {
            GuestFramePresentData::GuestDrawCmd single{};
            single.pipeline = frame.pm4_guest_gfx_pipeline;
            single.cb0_addr = frame.pm4_cb0_addr;
            single.cb0_width = frame.pm4_cb0_width;
            single.cb0_height = frame.pm4_cb0_height;
            single.vertex_count = frame.pm4_draw_vertex_count;
            single.instance_count = frame.pm4_draw_instance_count;
            single.clear_before = false;
            execute_guest_draw_on_cb0(single, 0u);
        }
    }

    VkPipelineStageFlags2 wait_stage = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
    VkPipelineStageFlags2 signal_stage = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;

    if (can_blit) {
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
    } else if (frame.present_cb0_surface && supports_transfer_dst_ && last_cb0_rendered_va_ != 0 &&
               cb0_surface_cache_.find(last_cb0_rendered_va_) != cb0_surface_cache_.end()) {
        // Ruta 1B (Fase 14): blit directo de la ultima superficie CB0 renderizada por shaders RDNA2.
        Cb0Surface& cb0 = cb0_surface_cache_.at(last_cb0_rendered_va_);
        VkImageMemoryBarrier2 prep_cb0_blit[2]{};
        prep_cb0_blit[0].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        prep_cb0_blit[0].srcStageMask = (cb0.current_layout == VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL)
            ? VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT
            : VK_PIPELINE_STAGE_2_BLIT_BIT;
        prep_cb0_blit[0].srcAccessMask = (cb0.current_layout == VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL)
            ? VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT
            : VK_ACCESS_2_TRANSFER_READ_BIT;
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
        blit.srcOffsets[1] = {static_cast<std::int32_t>(cb0.width), static_cast<std::int32_t>(cb0.height), 1};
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
    signal_sem.semaphore = render_finished_semaphores_[image_index];
    signal_sem.stageMask = signal_stage;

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

VkSwapchain::Cb0Surface* VkSwapchain::ensure_cb0_surface(
    std::uint64_t guest_va,
    std::uint32_t width,
    std::uint32_t height) {
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr || guest_va == 0 || width == 0 || height == 0) {
        return nullptr;
    }
    if (auto it = cb0_surface_cache_.find(guest_va); it != cb0_surface_cache_.end()) {
        // Fase 16: preservar el render target CB0 si ya tiene tamano suficiente para el pase
        // actual (p. ej. draws auxiliares 256x256 o 960x540 sobre el target principal 1920x1080),
        // evitando retirarlo y reiniciarlo con LOAD_OP_CLEAR entre pases del mismo frame.
        if (!it->second.is_storage_uav && it->second.width >= width && it->second.height >= height) {
            return &it->second;
        }
        // Fase 15: nunca destruir VkImage/VkImageView durante la grabacion del VkCommandBuffer;
        // retirar la superficie anterior para liberarla tras kMaxFramesInFlight frames completados.
        retired_cb0_surfaces_.push_back(RetiredCb0Surface{
            it->second,
            frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight),
        });
        cb0_surface_cache_.erase(it);
    }
    if (cb0_surface_cache_.size() >= 64u) {
        return nullptr;
    }

    Cb0Surface surf{};
    surf.width = width;
    surf.height = height;
    surf.current_layout = VK_IMAGE_LAYOUT_UNDEFINED;

    VkImageCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.imageType = VK_IMAGE_TYPE_2D;
    ici.format = format_;
    ici.extent = {width, height, 1};
    ici.mipLevels = 1;
    ici.arrayLayers = 1;
    ici.samples = VK_SAMPLE_COUNT_1_BIT;
    ici.tiling = VK_IMAGE_TILING_OPTIMAL;
    ici.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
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
    vci.viewType = VK_IMAGE_VIEW_TYPE_2D;
    vci.format = format_;
    vci.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(ctx_->device(), &vci, nullptr, &surf.view) != VK_SUCCESS) {
        vmaDestroyImage(ctx_->allocator_handle(), surf.image, surf.alloc);
        return nullptr;
    }

    auto [inserted_it, ok] = cb0_surface_cache_.emplace(guest_va, surf);
    return ok ? &inserted_it->second : nullptr;
}

VkSwapchain::Cb0Surface* VkSwapchain::ensure_uav_surface(
    std::uint64_t guest_va,
    std::uint32_t width,
    std::uint32_t height) {
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr || guest_va == 0 || width == 0 || height == 0) {
        return nullptr;
    }
    if (auto it = cb0_surface_cache_.find(guest_va); it != cb0_surface_cache_.end()) {
        // Si ya existe como render target CB0 (`B8G8R8A8_SRGB`), preservarlo sin destruirlo;
        // el Compute Shader usara la imagen UAV de respaldo para evitar desajuste de formato.
        if (!it->second.is_storage_uav) {
            return nullptr;
        }
        if (it->second.width == width && it->second.height == height) {
            return &it->second;
        }
        retired_cb0_surfaces_.push_back(RetiredCb0Surface{
            it->second,
            frame_counter_ + static_cast<std::uint64_t>(kMaxFramesInFlight),
        });
        cb0_surface_cache_.erase(it);
    }
    if (cb0_surface_cache_.size() >= 64u) {
        return nullptr;
    }

    // Superficie UAV en GPU Surface Cache (`R8G8B8A8_UNORM` con `STORAGE_BIT`) para `OpImageWrite`
    // de Compute Shaders y posterior encadenamiento GPU-to-GPU hacia `rdna2_tex_image_`.
    Cb0Surface surf{};
    surf.width = width;
    surf.height = height;
    surf.current_layout = VK_IMAGE_LAYOUT_UNDEFINED;
    surf.initialized = false;
    surf.is_storage_uav = true;
    surf.gpu_written = false;

    VkImageCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.imageType = VK_IMAGE_TYPE_2D;
    ici.format = VK_FORMAT_R8G8B8A8_UNORM;
    ici.extent = {width, height, 1};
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
    vci.viewType = VK_IMAGE_VIEW_TYPE_2D;
    vci.format = VK_FORMAT_R8G8B8A8_UNORM;
    vci.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(ctx_->device(), &vci, nullptr, &surf.view) != VK_SUCCESS) {
        vmaDestroyImage(ctx_->allocator_handle(), surf.image, surf.alloc);
        return nullptr;
    }

    auto [inserted_it, ok] = cb0_surface_cache_.emplace(guest_va, surf);
    return ok ? &inserted_it->second : nullptr;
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
        primary_cb0_pixels_ = 0;
        primary_cb0_draws_ = 0;
        return;
    }
    const VkDevice dev = ctx_->device();
    VmaAllocator alloc = ctx_->allocator_handle();
    for (auto& [va, surf] : cb0_surface_cache_) {
        if (dev != VK_NULL_HANDLE && surf.view != VK_NULL_HANDLE) {
            vkDestroyImageView(dev, surf.view, nullptr);
        }
        if (alloc != nullptr && surf.image != VK_NULL_HANDLE) {
            vmaDestroyImage(alloc, surf.image, surf.alloc);
        }
    }
    cb0_surface_cache_.clear();
    last_cb0_rendered_va_ = 0;
    primary_cb0_pixels_ = 0;
    primary_cb0_draws_ = 0;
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
    if (ctx_ == nullptr || ctx_->allocator_handle() == nullptr || last_cb0_rendered_va_ == 0) {
        return false;
    }
    auto it = cb0_surface_cache_.find(last_cb0_rendered_va_);
    if (it == cb0_surface_cache_.end() || it->second.image == VK_NULL_HANDLE) {
        return false;
    }
    ctx_->wait_idle();
    Cb0Surface& cb0 = it->second;
    const std::size_t total_px = static_cast<std::size_t>(cb0.width) * static_cast<std::size_t>(cb0.height);
    const VkDeviceSize byte_size = static_cast<VkDeviceSize>(total_px * 4u);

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
    const bool is_bgra = (format_ == VK_FORMAT_B8G8R8A8_SRGB || format_ == VK_FORMAT_B8G8R8A8_UNORM);
    std::vector<std::uint8_t> rgba(total_px * 4u);
    std::uint64_t nonzero = 0;
    Cb0CaptureMetrics metrics{};
    metrics.total_pixels = static_cast<std::uint64_t>(total_px);
    std::unordered_map<std::uint32_t, std::uint64_t> rgb_hist;
    rgb_hist.reserve(1024);
    for (std::size_t i = 0; i < total_px; ++i) {
        const std::uint8_t c0 = src_bytes[i * 4u + 0u];
        const std::uint8_t c1 = src_bytes[i * 4u + 1u];
        const std::uint8_t c2 = src_bytes[i * 4u + 2u];
        const std::uint8_t c3 = src_bytes[i * 4u + 3u];
        const std::uint8_t r = is_bgra ? c2 : c0;
        const std::uint8_t g = c1;
        const std::uint8_t b = is_bgra ? c0 : c2;
        const std::uint8_t a = (c3 == 0u) ? 255u : c3;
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
    destroy_cb0_surfaces();
    destroy_rdna2_descriptors();
    destroy_upload_resources();
    destroy_swapchain_resources();
    destroy_frame_sync_and_commands();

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
