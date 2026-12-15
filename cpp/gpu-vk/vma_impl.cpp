// Implementacion aislada de VMA_IMPLEMENTATION.
//
// Se compila como unidad de traduccion propia para silenciar los warnings de
// terceros (VMA no es codigo nuestro) sin relajar /W4 en el resto del proyecto.

#if defined(_MSC_VER)
#pragma warning(push, 0)
#endif

#define VMA_IMPLEMENTATION
// Con volk y VK_NO_PROTOTYPES, VMA resuelve funciones Vulkan dinamicamente via VmaVulkanFunctions.
#define VMA_STATIC_VULKAN_FUNCTIONS 0
#define VMA_DYNAMIC_VULKAN_FUNCTIONS 1

#include <volk.h>
#include <vk_mem_alloc.h>

#if defined(_MSC_VER)
#pragma warning(pop)
#endif
