// Implementacion aislada de VMA_IMPLEMENTATION.
//
// Se compila como unidad de traduccion propia para silenciar los warnings de
// terceros (VMA no es codigo nuestro) sin relajar /W4 en el resto del proyecto.

#if defined(_MSC_VER)
#pragma warning(push, 0)
#endif

#define VMA_IMPLEMENTATION
#define VMA_STATIC_VULKAN_FUNCTIONS 1
#define VMA_DYNAMIC_VULKAN_FUNCTIONS 0

#include <vk_mem_alloc.h>

#if defined(_MSC_VER)
#pragma warning(pop)
#endif
