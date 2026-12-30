// Implementacion del backend Vulkan 1.3 + VMA + volk para yotei-vk.
//
// Todos los puntos de entrada Vulkan se resuelven dinamicamente mediante volk
// (VK_NO_PROTOTYPES): volkInitialize() carga vulkan-1.dll, volkLoadInstance()
// carga las funciones de instancia/WSI y volkLoadDevice() enlaza las funciones
// de dispositivo sin pasar por el trampoline del loader en el hot path.

#include "gpu-vk/vk_context.hpp"

#include <vk_mem_alloc.h>

#include <algorithm>
#include <cstring>
#include <iostream>
#include <limits>

namespace yotei::gpu {

namespace {

std::string vk_result_name(VkResult r) {
    switch (r) {
        case VK_SUCCESS: return "VK_SUCCESS";
        case VK_NOT_READY: return "VK_NOT_READY";
        case VK_TIMEOUT: return "VK_TIMEOUT";
        case VK_EVENT_SET: return "VK_EVENT_SET";
        case VK_EVENT_RESET: return "VK_EVENT_RESET";
        case VK_INCOMPLETE: return "VK_INCOMPLETE";
        case VK_SUBOPTIMAL_KHR: return "VK_SUBOPTIMAL_KHR";
        case VK_ERROR_OUT_OF_HOST_MEMORY: return "VK_ERROR_OUT_OF_HOST_MEMORY";
        case VK_ERROR_OUT_OF_DEVICE_MEMORY: return "VK_ERROR_OUT_OF_DEVICE_MEMORY";
        case VK_ERROR_INITIALIZATION_FAILED: return "VK_ERROR_INITIALIZATION_FAILED";
        case VK_ERROR_DEVICE_LOST: return "VK_ERROR_DEVICE_LOST";
        case VK_ERROR_MEMORY_MAP_FAILED: return "VK_ERROR_MEMORY_MAP_FAILED";
        case VK_ERROR_LAYER_NOT_PRESENT: return "VK_ERROR_LAYER_NOT_PRESENT";
        case VK_ERROR_EXTENSION_NOT_PRESENT: return "VK_ERROR_EXTENSION_NOT_PRESENT";
        case VK_ERROR_FEATURE_NOT_PRESENT: return "VK_ERROR_FEATURE_NOT_PRESENT";
        case VK_ERROR_INCOMPATIBLE_DRIVER: return "VK_ERROR_INCOMPATIBLE_DRIVER";
        case VK_ERROR_OUT_OF_DATE_KHR: return "VK_ERROR_OUT_OF_DATE_KHR";
        case VK_ERROR_SURFACE_LOST_KHR: return "VK_ERROR_SURFACE_LOST_KHR";
        case VK_ERROR_NATIVE_WINDOW_IN_USE_KHR: return "VK_ERROR_NATIVE_WINDOW_IN_USE_KHR";
        default: return "VK_RESULT(" + std::to_string(static_cast<int>(r)) + ")";
    }
}

bool has_instance_layer(const char* name) {
    std::uint32_t count = 0;
    if (vkEnumerateInstanceLayerProperties(&count, nullptr) != VK_SUCCESS) return false;
    std::vector<VkLayerProperties> props(count);
    if (vkEnumerateInstanceLayerProperties(&count, props.data()) != VK_SUCCESS) return false;
    for (const auto& p : props) {
        if (std::strcmp(p.layerName, name) == 0) return true;
    }
    return false;
}

bool has_instance_extension(const char* name) {
    std::uint32_t count = 0;
    if (vkEnumerateInstanceExtensionProperties(nullptr, &count, nullptr) != VK_SUCCESS) return false;
    std::vector<VkExtensionProperties> props(count);
    if (vkEnumerateInstanceExtensionProperties(nullptr, &count, props.data()) != VK_SUCCESS) return false;
    for (const auto& p : props) {
        if (std::strcmp(p.extensionName, name) == 0) return true;
    }
    return false;
}

bool has_device_extension(VkPhysicalDevice dev, const char* name) {
    std::uint32_t count = 0;
    if (vkEnumerateDeviceExtensionProperties(dev, nullptr, &count, nullptr) != VK_SUCCESS) return false;
    std::vector<VkExtensionProperties> props(count);
    if (vkEnumerateDeviceExtensionProperties(dev, nullptr, &count, props.data()) != VK_SUCCESS) return false;
    for (const auto& p : props) {
        if (std::strcmp(p.extensionName, name) == 0) return true;
    }
    return false;
}

} // namespace

VkContext::~VkContext() {
    shutdown();
}

bool VkContext::initialize(const VkContextConfig& config) {
    shutdown();
    last_error_.clear();
    validation_message_count_ = 0;

    // volkInitialize() carga vulkan-1.dll dinamicamente sin enlazar vulkan-1.lib.
    const VkResult vr = volkInitialize();
    if (vr != VK_SUCCESS) {
        last_error_ = "volkInitialize fallo (vulkan-1.dll no disponible): " + vk_result_name(vr);
        return false;
    }

    if (!create_instance(config)) return false;
    if (!pick_physical_device()) return false;
    if (!create_device_and_queues()) return false;
    if (!create_allocator()) return false;
    if (!query_memory_budget()) return false;
    return true;
}

bool VkContext::create_instance(const VkContextConfig& config) {
    // Capa de validacion: solo si se solicita Y existe en el sistema.
    const bool want_validation = config.enable_validation && has_instance_layer("VK_LAYER_KHRONOS_validation");
    validation_enabled_ = want_validation;

    std::vector<const char*> layers;
    std::vector<const char*> base_extensions;

    // Extensiones WSI Win32 para crear VkSurfaceKHR cuando enable_surface esta activo.
    surface_enabled_ = false;
    if (config.enable_surface &&
        has_instance_extension(VK_KHR_SURFACE_EXTENSION_NAME) &&
        has_instance_extension(VK_KHR_WIN32_SURFACE_EXTENSION_NAME)) {
        base_extensions.push_back(VK_KHR_SURFACE_EXTENSION_NAME);
        base_extensions.push_back(VK_KHR_WIN32_SURFACE_EXTENSION_NAME);
        surface_enabled_ = true;
    }

    std::vector<const char*> extensions = base_extensions;
    if (want_validation) {
        layers.push_back("VK_LAYER_KHRONOS_validation");
        if (has_instance_extension(VK_EXT_DEBUG_UTILS_EXTENSION_NAME)) {
            extensions.push_back(VK_EXT_DEBUG_UTILS_EXTENSION_NAME);
        }
    }

    VkApplicationInfo app{};
    app.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    app.pApplicationName = config.application_name != nullptr ? config.application_name : "yotei_vk";
    app.applicationVersion = config.application_version;
    app.pEngineName = "yotei-vk";
    app.engineVersion = 1;
    // Vulkan 1.3 obligatorio.
    app.apiVersion = VK_API_VERSION_1_3;

    VkInstanceCreateInfo ci{};
    ci.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    ci.pApplicationInfo = &app;
    ci.enabledLayerCount = static_cast<std::uint32_t>(layers.size());
    ci.ppEnabledLayerNames = layers.empty() ? nullptr : layers.data();
    ci.enabledExtensionCount = static_cast<std::uint32_t>(extensions.size());
    ci.ppEnabledExtensionNames = extensions.empty() ? nullptr : extensions.data();

    VkResult r = vkCreateInstance(&ci, nullptr, &instance_);
    if (r != VK_SUCCESS) {
        // Si la capa de validacion falla, reintenta conservando las extensiones WSI.
        if (want_validation) {
            validation_enabled_ = false;
            ci.enabledLayerCount = 0;
            ci.ppEnabledLayerNames = nullptr;
            ci.enabledExtensionCount = static_cast<std::uint32_t>(base_extensions.size());
            ci.ppEnabledExtensionNames = base_extensions.empty() ? nullptr : base_extensions.data();
            r = vkCreateInstance(&ci, nullptr, &instance_);
        }
        if (r != VK_SUCCESS) {
            last_error_ = "vkCreateInstance fallo: " + vk_result_name(r);
            return false;
        }
    }

    // volkLoadInstance() resuelve todos los punteros de instancia y extensiones (KHR_surface, debug_utils...).
    volkLoadInstance(instance_);

    if (validation_enabled_) {
        setup_debug_messenger();
    }
    return true;
}

void VkContext::setup_debug_messenger() {
    if (instance_ == VK_NULL_HANDLE || !has_instance_extension(VK_EXT_DEBUG_UTILS_EXTENSION_NAME)) return;

    auto create_fn = reinterpret_cast<PFN_vkCreateDebugUtilsMessengerEXT>(
        vkGetInstanceProcAddr(instance_, "vkCreateDebugUtilsMessengerEXT"));
    if (create_fn == nullptr) return;

    VkDebugUtilsMessengerCreateInfoEXT ci{};
    ci.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT;
    ci.messageSeverity = VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT |
                         VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT;
    ci.messageType = VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT |
                     VK_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT |
                     VK_DEBUG_UTILS_MESSAGE_TYPE_PERFORMANCE_BIT_EXT;
    ci.pfnUserCallback = &VkContext::debug_callback;
    ci.pUserData = this;

    const VkResult r = create_fn(instance_, &ci, nullptr, &debug_messenger_);
    if (r != VK_SUCCESS) {
        debug_messenger_ = VK_NULL_HANDLE;
    }
}

void VkContext::destroy_debug_messenger() noexcept {
    if (instance_ != VK_NULL_HANDLE && debug_messenger_ != VK_NULL_HANDLE) {
        auto destroy_fn = reinterpret_cast<PFN_vkDestroyDebugUtilsMessengerEXT>(
            vkGetInstanceProcAddr(instance_, "vkDestroyDebugUtilsMessengerEXT"));
        if (destroy_fn != nullptr) {
            destroy_fn(instance_, debug_messenger_, nullptr);
        }
        debug_messenger_ = VK_NULL_HANDLE;
    }
}

VKAPI_ATTR VkBool32 VKAPI_CALL VkContext::debug_callback(
    VkDebugUtilsMessageSeverityFlagBitsEXT severity,
    VkDebugUtilsMessageTypeFlagsEXT /*type*/,
    const VkDebugUtilsMessengerCallbackDataEXT* data,
    void* user_data) {
    auto* self = static_cast<VkContext*>(user_data);
    const char* label = "INFO";
    if (severity & VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT) {
        label = "ERROR";
        if (self != nullptr) ++self->validation_message_count_;
    } else if (severity & VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT) {
        label = "WARNING";
        if (self != nullptr) ++self->validation_message_count_;
    }
    std::cerr << "[Vulkan validation " << label << "] "
              << (data != nullptr && data->pMessage != nullptr ? data->pMessage : "(sin mensaje)")
              << "\n";
    return VK_FALSE;
}

bool VkContext::pick_physical_device() {
    std::uint32_t count = 0;
    VkResult r = vkEnumeratePhysicalDevices(instance_, &count, nullptr);
    if (r != VK_SUCCESS || count == 0) {
        last_error_ = "No se encontraron GPUs Vulkan: " + vk_result_name(r);
        return false;
    }
    std::vector<VkPhysicalDevice> devices(count);
    r = vkEnumeratePhysicalDevices(instance_, &count, devices.data());
    if (r != VK_SUCCESS || count == 0) {
        last_error_ = "vkEnumeratePhysicalDevices fallo: " + vk_result_name(r);
        return false;
    }

    struct Candidate {
        VkPhysicalDevice device = VK_NULL_HANDLE;
        VkPhysicalDeviceProperties props{};
        int score = std::numeric_limits<int>::min();
        bool discrete = false;
        bool supports_swapchain = false;
        bool supports_descriptor_buffer = false;
        bool supports_memory_budget = false;
        bool supports_texture_compression_bc = false;
        bool supports_multi_draw_indirect = false;
        bool supports_draw_indirect_count = false;
    };

    std::vector<Candidate> candidates;
    candidates.reserve(devices.size());

    for (VkPhysicalDevice dev : devices) {
        Candidate c{};
        c.device = dev;
        vkGetPhysicalDeviceProperties(dev, &c.props);

        const std::uint32_t major = VK_API_VERSION_MAJOR(c.props.apiVersion);
        const std::uint32_t minor = VK_API_VERSION_MINOR(c.props.apiVersion);

        VkPhysicalDeviceVulkan13Features f13{};
        f13.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES;
        VkPhysicalDeviceVulkan12Features f12{};
        f12.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES;
        f12.pNext = &f13;
        VkPhysicalDeviceFeatures2 f2{};
        f2.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2;
        f2.pNext = &f12;
        vkGetPhysicalDeviceFeatures2(dev, &f2);

        // dynamicRendering y synchronization2 viven en Vulkan13Features;
        // bufferDeviceAddress, descriptorIndexing y timelineSemaphore son de
        // Vulkan 1.2 core (VkPhysicalDeviceVulkan12Features), promovidas a 1.3.
        const bool v13 = (major > 1) || (major == 1 && minor >= 3);
        const bool ok = v13 &&
                        f2.features.independentBlend == VK_TRUE &&
                        f2.features.shaderStorageImageWriteWithoutFormat == VK_TRUE &&
                        f13.dynamicRendering == VK_TRUE &&
                        f13.synchronization2 == VK_TRUE &&
                        f12.bufferDeviceAddress == VK_TRUE &&
                        f12.descriptorIndexing == VK_TRUE &&
                        f12.timelineSemaphore == VK_TRUE;
        if (!ok) {
            continue;
        }

        c.discrete = (c.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU);
        c.supports_swapchain = has_device_extension(dev, VK_KHR_SWAPCHAIN_EXTENSION_NAME);
        c.supports_descriptor_buffer = has_device_extension(dev, VK_EXT_DESCRIPTOR_BUFFER_EXTENSION_NAME);
        c.supports_memory_budget = has_device_extension(dev, VK_EXT_MEMORY_BUDGET_EXTENSION_NAME);
        c.supports_texture_compression_bc = (f2.features.textureCompressionBC == VK_TRUE);
        c.supports_multi_draw_indirect = (f2.features.multiDrawIndirect == VK_TRUE);
        c.supports_draw_indirect_count = (f12.drawIndirectCount == VK_TRUE);

        int score = 0;
        if (c.discrete) score += 1000;
        else if (c.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU) score += 500;
        else score += 100;
        if (surface_enabled_ && c.supports_swapchain) score += 200;
        if (c.supports_descriptor_buffer) score += 100;
        if (c.supports_memory_budget) score += 50;
        score += static_cast<int>(std::min<std::uint32_t>(c.props.deviceID % 100, 99));
        c.score = score;
        candidates.push_back(c);
    }

    if (candidates.empty()) {
        last_error_ = "Ninguna GPU cumple los requisitos obligatorios de Vulkan 1.3 "
                      "(dynamicRendering, synchronization2, bufferDeviceAddress, descriptorIndexing, timelineSemaphore)";
        return false;
    }

    const auto best = std::max_element(candidates.begin(), candidates.end(),
        [](const Candidate& a, const Candidate& b) { return a.score < b.score; });

    physical_device_ = best->device;
    gpu_name_ = best->props.deviceName;
    discrete_gpu_ = best->discrete;
    api_major_ = VK_API_VERSION_MAJOR(best->props.apiVersion);
    api_minor_ = VK_API_VERSION_MINOR(best->props.apiVersion);
    non_coherent_atom_size_ = std::max<VkDeviceSize>(best->props.limits.nonCoherentAtomSize, 1u);
    swapchain_enabled_ = surface_enabled_ && best->supports_swapchain;
    descriptor_buffer_enabled_ = best->supports_descriptor_buffer;
    memory_budget_enabled_ = best->supports_memory_budget;
    texture_compression_bc_enabled_ = best->supports_texture_compression_bc;
    multi_draw_indirect_enabled_ = best->supports_multi_draw_indirect;
    draw_indirect_count_enabled_ = best->supports_draw_indirect_count;

    return true;
}

bool VkContext::create_device_and_queues() {
    std::uint32_t family_count = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(physical_device_, &family_count, nullptr);
    if (family_count == 0) {
        last_error_ = "La GPU no expone familias de cola";
        return false;
    }
    std::vector<VkQueueFamilyProperties> props(family_count);
    vkGetPhysicalDeviceQueueFamilyProperties(physical_device_, &family_count, props.data());

    // 1) Graphics: primera familia con GRAPHICS.
    int graphics_idx = -1;
    for (std::uint32_t i = 0; i < family_count; ++i) {
        if (props[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) {
            graphics_idx = static_cast<int>(i);
            break;
        }
    }
    if (graphics_idx < 0) {
        last_error_ = "No hay familia de colas con soporte Graphics";
        return false;
    }

    // 2) Async Compute: familia con COMPUTE sin GRAPHICS; fallback a graphics.
    int compute_idx = -1;
    for (std::uint32_t i = 0; i < family_count; ++i) {
        const bool is_compute = (props[i].queueFlags & VK_QUEUE_COMPUTE_BIT) != 0;
        const bool is_graphics = (props[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) != 0;
        if (is_compute && !is_graphics) {
            compute_idx = static_cast<int>(i);
            break;
        }
    }
    const bool dedicated_compute = compute_idx >= 0;
    if (compute_idx < 0) {
        compute_idx = graphics_idx;
    }

    // 3) Transfer DMA: familia con TRANSFER sin GRAPHICS ni COMPUTE; fallback a graphics.
    int transfer_idx = -1;
    for (std::uint32_t i = 0; i < family_count; ++i) {
        const bool is_transfer = (props[i].queueFlags & VK_QUEUE_TRANSFER_BIT) != 0;
        const bool is_graphics = (props[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) != 0;
        const bool is_compute = (props[i].queueFlags & VK_QUEUE_COMPUTE_BIT) != 0;
        if (is_transfer && !is_graphics && !is_compute) {
            transfer_idx = static_cast<int>(i);
            break;
        }
    }
    const bool dedicated_transfer = transfer_idx >= 0;
    if (transfer_idx < 0) {
        transfer_idx = graphics_idx;
    }

    families_.graphics = static_cast<std::uint32_t>(graphics_idx);
    families_.async_compute = static_cast<std::uint32_t>(compute_idx);
    families_.transfer = static_cast<std::uint32_t>(transfer_idx);
    families_.has_dedicated_compute = dedicated_compute;
    families_.has_dedicated_transfer = dedicated_transfer;
    families_.graphics_and_compute_shared = (graphics_idx == compute_idx);
    families_.graphics_family_count = family_count;
    families_.compute_family_count = family_count;
    families_.transfer_family_count = family_count;

    // Familias unicas a crear.
    std::vector<std::uint32_t> unique_families;
    unique_families.push_back(families_.graphics);
    if (families_.async_compute != families_.graphics) unique_families.push_back(families_.async_compute);
    if (families_.transfer != families_.graphics && families_.transfer != families_.async_compute) {
        unique_families.push_back(families_.transfer);
    }

    const float priority = 1.0f;
    std::vector<VkDeviceQueueCreateInfo> queue_cis;
    queue_cis.reserve(unique_families.size());
    for (std::uint32_t fam : unique_families) {
        VkDeviceQueueCreateInfo qci{};
        qci.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
        qci.queueFamilyIndex = fam;
        qci.queueCount = 1;
        qci.pQueuePriorities = &priority;
        queue_cis.push_back(qci);
    }

    // Extensiones de dispositivo: habilitadas dinamicamente segun soporte.
    std::vector<const char*> device_extensions;
    if (swapchain_enabled_) {
        device_extensions.push_back(VK_KHR_SWAPCHAIN_EXTENSION_NAME);
    }
    if (descriptor_buffer_enabled_) {
        device_extensions.push_back(VK_EXT_DESCRIPTOR_BUFFER_EXTENSION_NAME);
    }
    if (memory_budget_enabled_) {
        device_extensions.push_back(VK_EXT_MEMORY_BUDGET_EXTENSION_NAME);
    }

    VkPhysicalDeviceVulkan13Features f13{};
    f13.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES;
    f13.dynamicRendering = VK_TRUE;
    f13.synchronization2 = VK_TRUE;

    VkPhysicalDeviceVulkan12Features f12{};
    f12.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES;
    f12.bufferDeviceAddress = VK_TRUE;
    f12.descriptorIndexing = VK_TRUE;
    f12.timelineSemaphore = VK_TRUE;
    if (draw_indirect_count_enabled_) {
        f12.drawIndirectCount = VK_TRUE;
    }
    f12.pNext = &f13;

    VkPhysicalDeviceFeatures2 f2{};
    f2.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2;
    f2.features.independentBlend = VK_TRUE;
    f2.features.shaderStorageImageWriteWithoutFormat = VK_TRUE;
    if (texture_compression_bc_enabled_) {
        f2.features.textureCompressionBC = VK_TRUE;
    }
    if (multi_draw_indirect_enabled_) {
        f2.features.multiDrawIndirect = VK_TRUE;
    }
    f2.pNext = &f12;

    VkPhysicalDeviceDescriptorBufferFeaturesEXT db_features{};
    db_features.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_BUFFER_FEATURES_EXT;
    db_features.descriptorBuffer = VK_TRUE;
    if (descriptor_buffer_enabled_) {
        db_features.pNext = f2.pNext;
        f2.pNext = &db_features;
    }

    VkDeviceCreateInfo dci{};
    dci.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
    dci.pNext = &f2;
    dci.queueCreateInfoCount = static_cast<std::uint32_t>(queue_cis.size());
    dci.pQueueCreateInfos = queue_cis.data();
    dci.enabledExtensionCount = static_cast<std::uint32_t>(device_extensions.size());
    dci.ppEnabledExtensionNames = device_extensions.empty() ? nullptr : device_extensions.data();

    const VkResult r = vkCreateDevice(physical_device_, &dci, nullptr, &device_);
    if (r != VK_SUCCESS) {
        last_error_ = "vkCreateDevice fallo: " + vk_result_name(r);
        return false;
    }

    // volkLoadDevice() enlaza los punteros de funcion directamente sobre el VkDevice.
    volkLoadDevice(device_);

    dynamic_rendering_enabled_ = true;
    synchronization2_enabled_ = true;
    buffer_device_address_enabled_ = true;
    timeline_semaphore_enabled_ = true;
    descriptor_indexing_enabled_ = true;

    vkGetDeviceQueue(device_, families_.graphics, 0, &graphics_queue_);
    vkGetDeviceQueue(device_, families_.async_compute, 0, &compute_queue_);
    vkGetDeviceQueue(device_, families_.transfer, 0, &transfer_queue_);

    set_debug_name_ = reinterpret_cast<PFN_vkSetDebugUtilsObjectNameEXT>(
        vkGetDeviceProcAddr(device_, "vkSetDebugUtilsObjectNameEXT"));
    get_memory_properties2_ = reinterpret_cast<PFN_vkGetPhysicalDeviceMemoryProperties2>(
        vkGetInstanceProcAddr(instance_, "vkGetPhysicalDeviceMemoryProperties2"));

    return true;
}

bool VkContext::create_allocator() {
    // VMA con VMA_STATIC_VULKAN_FUNCTIONS=0 y VMA_DYNAMIC_VULKAN_FUNCTIONS=1:
    // recibe los resolutores dinamicos cargados por volk.
    VmaVulkanFunctions vma_funcs{};
    vma_funcs.vkGetInstanceProcAddr = vkGetInstanceProcAddr;
    vma_funcs.vkGetDeviceProcAddr = vkGetDeviceProcAddr;

    VmaAllocatorCreateInfo aci{};
    aci.vulkanApiVersion = VK_API_VERSION_1_3;
    aci.physicalDevice = physical_device_;
    aci.device = device_;
    aci.instance = instance_;
    aci.pVulkanFunctions = &vma_funcs;
    aci.flags = VMA_ALLOCATOR_CREATE_BUFFER_DEVICE_ADDRESS_BIT;
    if (memory_budget_enabled_) {
        aci.flags |= VMA_ALLOCATOR_CREATE_EXT_MEMORY_BUDGET_BIT;
    }

    const VkResult r = vmaCreateAllocator(&aci, &vma_allocator_);
    if (r != VK_SUCCESS) {
        last_error_ = "vmaCreateAllocator fallo: " + vk_result_name(r);
        vma_allocator_ = nullptr;
        return false;
    }
    return true;
}

bool VkContext::query_memory_budget() {
    VkPhysicalDeviceMemoryProperties mem_props{};
    vkGetPhysicalDeviceMemoryProperties(physical_device_, &mem_props);

    std::uint64_t local_total_bytes = 0;
    for (std::uint32_t i = 0; i < mem_props.memoryHeapCount; ++i) {
        const auto& heap = mem_props.memoryHeaps[i];
        if (heap.flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) {
            local_total_bytes += heap.size;
        }
    }
    vram_total_mb_ = local_total_bytes / (1024ULL * 1024ULL);

    bool got_budget = false;
    if (memory_budget_enabled_ && get_memory_properties2_ != nullptr) {
        VkPhysicalDeviceMemoryBudgetPropertiesEXT budget{};
        budget.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_BUDGET_PROPERTIES_EXT;
        VkPhysicalDeviceMemoryProperties2 props2{};
        props2.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2;
        props2.pNext = &budget;
        get_memory_properties2_(physical_device_, &props2);

        std::uint64_t budget_bytes = 0;
        std::uint64_t usage_bytes = 0;
        for (std::uint32_t i = 0; i < props2.memoryProperties.memoryHeapCount; ++i) {
            const auto& heap = props2.memoryProperties.memoryHeaps[i];
            if (heap.flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) {
                budget_bytes += budget.heapBudget[i];
                usage_bytes += budget.heapUsage[i];
            }
        }
        if (budget_bytes > 0) {
            vram_budget_mb_ = budget_bytes / (1024ULL * 1024ULL);
            vram_usage_mb_ = usage_bytes / (1024ULL * 1024ULL);
            got_budget = true;
        }
    }

    if (!got_budget) {
        vram_budget_mb_ = (vram_total_mb_ * 85ULL) / 100ULL;
        vram_usage_mb_ = 0;
    }
    return true;
}

void VkContext::wait_idle() const noexcept {
    if (device_ != VK_NULL_HANDLE) {
        vkDeviceWaitIdle(device_);
    }
}

std::optional<std::uint32_t> VkContext::find_present_queue_family(VkSurfaceKHR surface) const noexcept {
    if (physical_device_ == VK_NULL_HANDLE || surface == VK_NULL_HANDLE || !surface_enabled_) {
        return std::nullopt;
    }

    // Prioriza la cola Graphics si ya soporta presentacion sobre la superficie.
    VkBool32 supported = VK_FALSE;
    if (vkGetPhysicalDeviceSurfaceSupportKHR(physical_device_, families_.graphics, surface, &supported) == VK_SUCCESS &&
        supported == VK_TRUE) {
        return families_.graphics;
    }

    std::uint32_t family_count = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(physical_device_, &family_count, nullptr);
    for (std::uint32_t i = 0; i < family_count; ++i) {
        if (i == families_.graphics) continue;
        supported = VK_FALSE;
        if (vkGetPhysicalDeviceSurfaceSupportKHR(physical_device_, i, surface, &supported) == VK_SUCCESS &&
            supported == VK_TRUE) {
            return i;
        }
    }
    return std::nullopt;
}

void VkContext::shutdown() noexcept {
    // Orden estricto: VMA -> VkDevice -> debug messenger -> VkInstance.
    if (vma_allocator_ != nullptr) {
        vmaDestroyAllocator(vma_allocator_);
        vma_allocator_ = nullptr;
    }
    if (device_ != VK_NULL_HANDLE) {
        vkDestroyDevice(device_, nullptr);
        device_ = VK_NULL_HANDLE;
    }
    destroy_debug_messenger();
    if (instance_ != VK_NULL_HANDLE) {
        vkDestroyInstance(instance_, nullptr);
        instance_ = VK_NULL_HANDLE;
    }
    physical_device_ = VK_NULL_HANDLE;
    graphics_queue_ = VK_NULL_HANDLE;
    compute_queue_ = VK_NULL_HANDLE;
    transfer_queue_ = VK_NULL_HANDLE;
    set_debug_name_ = nullptr;
    get_memory_properties2_ = nullptr;
    families_ = {};
    gpu_name_.clear();
    discrete_gpu_ = false;
    api_major_ = 1;
    api_minor_ = 0;
    validation_enabled_ = false;
    surface_enabled_ = false;
    swapchain_enabled_ = false;
    descriptor_buffer_enabled_ = false;
    memory_budget_enabled_ = false;
    dynamic_rendering_enabled_ = false;
    synchronization2_enabled_ = false;
    buffer_device_address_enabled_ = false;
    timeline_semaphore_enabled_ = false;
    descriptor_indexing_enabled_ = false;
    vram_total_mb_ = 0;
    vram_budget_mb_ = 0;
    vram_usage_mb_ = 0;
}

} // namespace yotei::gpu
