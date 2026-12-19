cmake_minimum_required(VERSION 3.24)

project(yotei_vk VERSION 0.1.0 LANGUAGES C CXX)

# ---------------------------------------------------------------------------
# C++20 estricto
# ---------------------------------------------------------------------------
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

# ---------------------------------------------------------------------------
# Alineacion CRT con Rust std: Rust (x86_64-pc-windows-msvc) enlaza siempre la
# CRT dinamica release (/MD). Forzamos MultiThreadedDLL tambien en Debug para
# evitar LNK2038 al enlazar yotei_core.lib (Rust std) en la configuracion Debug.
# ---------------------------------------------------------------------------
if(POLICY CMP0091)
  cmake_policy(SET CMP0091 NEW)
endif()
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreadedDLL")

# ---------------------------------------------------------------------------
# Simbolos unificados (/Zi + /DEBUG:FULL) para un PDB navegable C++ <-> Rust
# ---------------------------------------------------------------------------
if(MSVC)
  add_compile_options(/Zi /utf-8)
  add_link_options(/DEBUG:FULL)
endif()

add_compile_definitions(NOMINMAX WIN32_LEAN_AND_MEAN)

# ---------------------------------------------------------------------------
# Dependencias: headers de Vulkan 1.3 + volk + VulkanMemoryAllocator (FetchContent)
# No enlazamos Vulkan::Vulkan: volk carga vulkan-1.dll dinamicamente.
# ---------------------------------------------------------------------------
find_package(Vulkan REQUIRED)
find_package(Git REQUIRED)

include(FetchContent)
set(VOLK_STATIC_DEFINES VK_USE_PLATFORM_WIN32_KHR CACHE STRING "" FORCE)
FetchContent_Declare(
  volk
  GIT_REPOSITORY https://github.com/zeux/volk.git
  GIT_TAG vulkan-sdk-1.4.363.0
  GIT_SHALLOW TRUE
  GIT_PROGRESS TRUE
)
FetchContent_Declare(
  vulkan_memory_allocator
  GIT_REPOSITORY https://github.com/GPUOpen-LibrariesAndSDKs/VulkanMemoryAllocator.git
  GIT_TAG v3.1.0
  GIT_SHALLOW TRUE
  GIT_PROGRESS TRUE
)
FetchContent_Declare(
  libatrac9
  GIT_REPOSITORY https://github.com/Thealexbarney/LibAtrac9.git
  GIT_TAG efca2e3af35562a09a9bb6deed90e45b4b824dc4
  GIT_SHALLOW TRUE
  GIT_PROGRESS TRUE
)
FetchContent_MakeAvailable(volk vulkan_memory_allocator)
FetchContent_GetProperties(libatrac9)
if(NOT libatrac9_POPULATED)
  FetchContent_Populate(libatrac9)
endif()

# Libreria estatica C de LibAtrac9 (MIT) para decodificacion ATRAC9 exacta bit a bit.
add_library(libatrac9_static STATIC
  "${libatrac9_SOURCE_DIR}/C/src/band_extension.c"
  "${libatrac9_SOURCE_DIR}/C/src/bit_allocation.c"
  "${libatrac9_SOURCE_DIR}/C/src/bit_reader.c"
  "${libatrac9_SOURCE_DIR}/C/src/decinit.c"
  "${libatrac9_SOURCE_DIR}/C/src/decoder.c"
  "${libatrac9_SOURCE_DIR}/C/src/huffCodes.c"
  "${libatrac9_SOURCE_DIR}/C/src/imdct.c"
  "${libatrac9_SOURCE_DIR}/C/src/libatrac9.c"
  "${libatrac9_SOURCE_DIR}/C/src/quantization.c"
  "${libatrac9_SOURCE_DIR}/C/src/scale_factors.c"
  "${libatrac9_SOURCE_DIR}/C/src/tables.c"
  "${libatrac9_SOURCE_DIR}/C/src/unpack.c"
  "${libatrac9_SOURCE_DIR}/C/src/utility.c"
)
target_include_directories(libatrac9_static PUBLIC "${libatrac9_SOURCE_DIR}/C/src")
target_compile_definitions(libatrac9_static PRIVATE _USE_MATH_DEFINES _CRT_SECURE_NO_WARNINGS COMPILING_DLL)
if(MSVC)
  target_compile_options(libatrac9_static PRIVATE /w)
endif()

# ---------------------------------------------------------------------------
# Integracion Cargo -> CMake (workspace Rust en la raiz)
# ---------------------------------------------------------------------------
find_program(CARGO_EXECUTABLE cargo
  REQUIRED
  HINTS "$ENV{USERPROFILE}/.cargo/bin" "$ENV{CARGO_HOME}/bin")

# Redireccion de CARGO_TARGET_DIR: si existe la variable de entorno
# CARGO_TARGET_DIR (por ejemplo en H:\...\_yotei_vk_cache\cargo_target),
# enlazamos yotei_core.lib desde alli para evitar llenar el disco C:.
if(DEFINED ENV{CARGO_TARGET_DIR} AND NOT "$ENV{CARGO_TARGET_DIR}" STREQUAL "")
  file(TO_CMAKE_PATH "$ENV{CARGO_TARGET_DIR}" YOTEI_CARGO_TARGET_DIR)
else()
  set(YOTEI_CARGO_TARGET_DIR "${CMAKE_SOURCE_DIR}/target")
endif()
message(STATUS "yotei-vk CARGO_TARGET_DIR: ${YOTEI_CARGO_TARGET_DIR}")

set(YOTEI_RUST_LIB
  "$<IF:$<CONFIG:Debug>,${YOTEI_CARGO_TARGET_DIR}/debug/yotei_core.lib,${YOTEI_CARGO_TARGET_DIR}/release/yotei_core.lib>")
set(YOTEI_RUST_HEADER "${CMAKE_SOURCE_DIR}/cpp/include/yotei_core.h")

file(GLOB_RECURSE YOTEI_RUST_SOURCES CONFIGURE_DEPENDS
  "${CMAKE_SOURCE_DIR}/rust/*/src/*.rs"
  "${CMAKE_SOURCE_DIR}/rust/ffi/build.rs"
  "${CMAKE_SOURCE_DIR}/rust/ffi/cbindgen.toml"
  "${CMAKE_SOURCE_DIR}/Cargo.toml")

# Genera la staticlib yotei_core.lib y el header cpp/include/yotei_core.h (cbindgen).
add_custom_command(
  OUTPUT "${YOTEI_RUST_LIB}" "${YOTEI_RUST_HEADER}"
  COMMAND "${CARGO_EXECUTABLE}" build -p yotei-ffi --profile $<IF:$<CONFIG:Debug>,dev,release>
  WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}"
  DEPENDS ${YOTEI_RUST_SOURCES}
  COMMENT "Cargo: compilando yotei-ffi (staticlib yotei_core + cbindgen)"
  VERBATIM
  USES_TERMINAL
)

add_custom_target(yotei_rust_core ALL
  DEPENDS "${YOTEI_RUST_LIB}" "${YOTEI_RUST_HEADER}")

# ---------------------------------------------------------------------------
# Ejecutable yotei_vk
# ---------------------------------------------------------------------------
add_executable(yotei_vk
  cpp/main.cpp
  cpp/abi-sys/abi_trampoline.cpp
  cpp/abi-sys/guest_threads.cpp
  cpp/abi-sys/phase4_probes.cpp
  cpp/abi-sys/sysvec.cpp
  cpp/abi-sys/tls_context.cpp
  cpp/abi-sys/veh_guard.cpp
  cpp/audio/atrac9_host_decoder.cpp
  cpp/audio/wasapi_audio_out.cpp
  cpp/gpu-vk/vk_context.cpp
  cpp/gpu-vk/vk_lifted_pipeline.cpp
  cpp/gpu-vk/vk_swapchain.cpp
  cpp/gpu-vk/win32_window.cpp
  cpp/gpu-vk/vma_impl.cpp
  cpp/input/pad_input.cpp
  cpp/media/mft_video_decoder.cpp
  cpp/vk-cache/pipeline_cache.cpp
  cpp/futex_shim.cpp
)

add_dependencies(yotei_vk yotei_rust_core)

target_compile_definitions(yotei_vk PRIVATE
  VK_NO_PROTOTYPES
  VK_USE_PLATFORM_WIN32_KHR
)

target_include_directories(yotei_vk PRIVATE
  "${CMAKE_SOURCE_DIR}/cpp"
  "${CMAKE_SOURCE_DIR}/cpp/include"
  "${vulkan_memory_allocator_SOURCE_DIR}/include"
)

target_compile_options(yotei_vk PRIVATE
  $<$<CXX_COMPILER_ID:MSVC>:/W4 /permissive->)

target_link_libraries(yotei_vk PRIVATE
  volk::volk
  VulkanMemoryAllocator
  libatrac9_static
  "${YOTEI_RUST_LIB}"
  # Librerias de Windows requeridas por Win32 WSI y Rust std (staticlib)
  user32
  kernel32
  ole32
  ws2_32
  userenv
  bcrypt
  advapi32
  # ntdll al final: Rust std referencia WaitOnAddress/WakeByAddressSingle/
  # WakeByAddressAll, que en el Windows SDK 10.0.26100 no estan en kernel32.lib.
  $<$<CXX_COMPILER_ID:MSVC>:ntdll>
)

if(MSVC)
  set_target_properties(yotei_vk PROPERTIES
    VS_DEBUGGER_WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}")
endif()
