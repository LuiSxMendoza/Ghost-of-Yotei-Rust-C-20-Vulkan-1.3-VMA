#include "gpu-vk/vk_lifted_pipeline.hpp"

#include <array>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <sstream>

namespace yotei::gpu {

namespace {

bool lift_sample_module(
    VkDevice device,
    YoteiShaderStage stage,
    VkShaderModule& out_module,
    YoteiLiftStats& out_stats,
    std::size_t& out_word_count,
    std::string& out_error) {
    out_module = VK_NULL_HANDLE;
    out_word_count = 0;

    const std::uint8_t* isa_ptr = nullptr;
    std::size_t isa_len = 0;
    if (yotei_sample_rdna2_shader(stage, &isa_ptr, &isa_len) != YoteiStatus::Ok ||
        isa_ptr == nullptr || isa_len == 0) {
        out_error = "yotei_sample_rdna2_shader fallo";
        return false;
    }

    YoteiSpirvBlob blob{};
    const YoteiStatus st = yotei_lift_shader_stage(stage, isa_ptr, isa_len, &blob, &out_stats);
    if (st != YoteiStatus::Ok || blob.words == nullptr || blob.word_count <= 5) {
        yotei_free_spirv_blob(&blob);
        out_error = "yotei_lift_shader_stage fallo con codigo " + std::to_string(static_cast<int>(st));
        return false;
    }

    out_word_count = blob.word_count;

    VkShaderModuleCreateInfo sm_ci{};
    sm_ci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    sm_ci.codeSize = blob.word_count * sizeof(std::uint32_t);
    sm_ci.pCode = blob.words;

    const VkResult r = vkCreateShaderModule(device, &sm_ci, nullptr, &out_module);
    yotei_free_spirv_blob(&blob);
    if (r != VK_SUCCESS) {
        out_error = "vkCreateShaderModule fallo con codigo " + std::to_string(static_cast<int>(r));
        out_module = VK_NULL_HANDLE;
        return false;
    }
    return true;
}

} // namespace

VkLiftedPipeline::~VkLiftedPipeline() {
    shutdown();
}

bool VkLiftedPipeline::ensure_descriptor_set_layout() {
    if (descriptor_set_layout_ != VK_NULL_HANDLE) {
        return true;
    }
    if (device_ == VK_NULL_HANDLE) {
        last_error_ = "VkDevice nulo al crear VkDescriptorSetLayout";
        return false;
    }
    // Fase 12/15/16/17/26 (ABI v26): Set 0 estandar para recursos RDNA2 decodificados desde SPI_SHADER_USER_DATA_*:
    // - binding 0: Storage Buffer RW legado (V# — 16 KiB)
    // - binding 1: Arreglo de 16 Combined Image Samplers (`sampler2D[16]`, slots T# ordenados por SRT)
    // - binding 2: Storage Buffer (SMEM/SRT — 8 KiB: PS/CS SRT + 16 indirect + 4 VS CBV + 2 VS SRT + b7 meta)
    // - binding 3: Storage Image UAV (`image2D[8]`, MIMG store / OpImageWrite en Compute Shaders)
    // - binding 4: Storage Buffer RW (GDS 64 KiB — DS_APPEND/DS_CONSUME atomicos en Compute Shaders)
    // - binding 5: Arreglo de 4 Combined Image Samplers 3D (`sampler3D[4]`, ABI v18)
    // - binding 6: Arreglo de 4 Storage Images 3D (`image3D[4]` RGBA16F, ABI v18)
    // - binding 7: Arreglo de 8 Storage Buffers RAW persistentes por VA (`ssbo[8]`, ABI v26)
    std::array<VkDescriptorSetLayoutBinding, 8> bindings{};
    bindings[0].binding = 0;
    bindings[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    bindings[0].descriptorCount = 1;
    bindings[0].stageFlags =
        VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT | VK_SHADER_STAGE_COMPUTE_BIT;

    bindings[1].binding = 1;
    bindings[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    bindings[1].descriptorCount = 16;
    bindings[1].stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT | VK_SHADER_STAGE_COMPUTE_BIT;

    bindings[2].binding = 2;
    bindings[2].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    bindings[2].descriptorCount = 1;
    bindings[2].stageFlags =
        VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT | VK_SHADER_STAGE_COMPUTE_BIT;

    bindings[3].binding = 3;
    bindings[3].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    bindings[3].descriptorCount = 8;
    bindings[3].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;

    bindings[4].binding = 4;
    bindings[4].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    bindings[4].descriptorCount = 1;
    bindings[4].stageFlags =
        VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT | VK_SHADER_STAGE_COMPUTE_BIT;

    bindings[5].binding = 5;
    bindings[5].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    bindings[5].descriptorCount = 4;
    bindings[5].stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT | VK_SHADER_STAGE_COMPUTE_BIT;

    bindings[6].binding = 6;
    bindings[6].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    bindings[6].descriptorCount = 4;
    bindings[6].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;

    bindings[7].binding = 7;
    bindings[7].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    bindings[7].descriptorCount = 32;
    bindings[7].stageFlags =
        VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT | VK_SHADER_STAGE_COMPUTE_BIT;

    VkDescriptorSetLayoutCreateInfo dsl_ci{};
    dsl_ci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO;
    dsl_ci.bindingCount = static_cast<std::uint32_t>(bindings.size());
    dsl_ci.pBindings = bindings.data();

    if (vkCreateDescriptorSetLayout(device_, &dsl_ci, nullptr, &descriptor_set_layout_) != VK_SUCCESS) {
        descriptor_set_layout_ = VK_NULL_HANDLE;
        last_error_ = "vkCreateDescriptorSetLayout (RDNA2 V#/T#/S#) fallo";
        return false;
    }
    return true;
}

bool VkLiftedPipeline::initialize_triangle_from_rdna2(
    VkDevice device,
    VkFormat color_format,
    VkPipelineCache cache,
    YoteiLiftStats* out_vs_stats,
    YoteiLiftStats* out_fs_stats) {
    shutdown();
    last_error_.clear();

    if (device == VK_NULL_HANDLE) {
        last_error_ = "VkDevice nulo al crear VkLiftedPipeline";
        return false;
    }
    device_ = device;
    color_format_ = color_format;

    VkShaderModule vs_mod = VK_NULL_HANDLE;
    VkShaderModule fs_mod = VK_NULL_HANDLE;

    if (!lift_sample_module(device_, YoteiShaderStage::Vertex, vs_mod, vs_stats_, vs_spirv_words_, last_error_)) {
        shutdown();
        return false;
    }
    if (!lift_sample_module(device_, YoteiShaderStage::Fragment, fs_mod, fs_stats_, fs_spirv_words_, last_error_)) {
        vkDestroyShaderModule(device_, vs_mod, nullptr);
        shutdown();
        return false;
    }

    if (out_vs_stats != nullptr) {
        *out_vs_stats = vs_stats_;
    }
    if (out_fs_stats != nullptr) {
        *out_fs_stats = fs_stats_;
    }

    if (!ensure_descriptor_set_layout()) {
        vkDestroyShaderModule(device_, fs_mod, nullptr);
        vkDestroyShaderModule(device_, vs_mod, nullptr);
        shutdown();
        return false;
    }

    // PushConstants de 16 bytes visibles tanto en Vertex como en Fragment + Set 0 RDNA2 (V#/T#/S#).
    VkPushConstantRange pc_range{};
    pc_range.stageFlags = VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT;
    pc_range.offset = 0;
    pc_range.size = sizeof(LiftedPushConstants);

    VkPipelineLayoutCreateInfo layout_ci{};
    layout_ci.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    layout_ci.setLayoutCount = 1;
    layout_ci.pSetLayouts = &descriptor_set_layout_;
    layout_ci.pushConstantRangeCount = 1;
    layout_ci.pPushConstantRanges = &pc_range;

    if (vkCreatePipelineLayout(device_, &layout_ci, nullptr, &layout_) != VK_SUCCESS) {
        last_error_ = "vkCreatePipelineLayout fallo";
        vkDestroyShaderModule(device_, fs_mod, nullptr);
        vkDestroyShaderModule(device_, vs_mod, nullptr);
        shutdown();
        return false;
    }

    std::array<VkPipelineShaderStageCreateInfo, 2> stages{};
    stages[0].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[0].stage = VK_SHADER_STAGE_VERTEX_BIT;
    stages[0].module = vs_mod;
    stages[0].pName = "main";

    stages[1].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[1].stage = VK_SHADER_STAGE_FRAGMENT_BIT;
    stages[1].module = fs_mod;
    stages[1].pName = "main";

    // Entrada de vertices vacia: el Vertex Shader genera la geometria desde VertexIndex (v0).
    VkPipelineVertexInputStateCreateInfo vertex_input{};
    vertex_input.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO;

    VkPipelineInputAssemblyStateCreateInfo input_assembly{};
    input_assembly.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO;
    input_assembly.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    input_assembly.primitiveRestartEnable = VK_FALSE;

    VkPipelineViewportStateCreateInfo viewport_state{};
    viewport_state.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO;
    viewport_state.viewportCount = 1;
    viewport_state.scissorCount = 1;

    VkPipelineRasterizationStateCreateInfo raster{};
    raster.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO;
    raster.depthClampEnable = VK_FALSE;
    raster.rasterizerDiscardEnable = VK_FALSE;
    raster.polygonMode = VK_POLYGON_MODE_FILL;
    raster.cullMode = VK_CULL_MODE_NONE;
    raster.frontFace = VK_FRONT_FACE_COUNTER_CLOCKWISE;
    raster.depthBiasEnable = VK_FALSE;
    raster.lineWidth = 1.0f;

    VkPipelineMultisampleStateCreateInfo msaa{};
    msaa.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO;
    msaa.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;

    VkPipelineColorBlendAttachmentState blend_att{};
    blend_att.blendEnable = VK_FALSE;
    blend_att.colorWriteMask =
        VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT |
        VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT;

    VkPipelineColorBlendStateCreateInfo blend{};
    blend.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO;
    blend.attachmentCount = 1;
    blend.pAttachments = &blend_att;

    const std::array<VkDynamicState, 2> dyn_states = {
        VK_DYNAMIC_STATE_VIEWPORT,
        VK_DYNAMIC_STATE_SCISSOR,
    };
    VkPipelineDynamicStateCreateInfo dyn_ci{};
    dyn_ci.sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO;
    dyn_ci.dynamicStateCount = static_cast<std::uint32_t>(dyn_states.size());
    dyn_ci.pDynamicStates = dyn_states.data();

    // Dynamic Rendering Vulkan 1.3: sin VkRenderPass legacy.
    VkPipelineRenderingCreateInfo rendering_ci{};
    rendering_ci.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO;
    rendering_ci.colorAttachmentCount = 1;
    rendering_ci.pColorAttachmentFormats = &color_format;

    VkGraphicsPipelineCreateInfo gp_ci{};
    gp_ci.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO;
    gp_ci.pNext = &rendering_ci;
    gp_ci.stageCount = static_cast<std::uint32_t>(stages.size());
    gp_ci.pStages = stages.data();
    gp_ci.pVertexInputState = &vertex_input;
    gp_ci.pInputAssemblyState = &input_assembly;
    gp_ci.pViewportState = &viewport_state;
    gp_ci.pRasterizationState = &raster;
    gp_ci.pMultisampleState = &msaa;
    gp_ci.pColorBlendState = &blend;
    gp_ci.pDynamicState = &dyn_ci;
    gp_ci.layout = layout_;
    gp_ci.renderPass = VK_NULL_HANDLE;
    gp_ci.subpass = 0;

    const VkResult pr = vkCreateGraphicsPipelines(device_, cache, 1, &gp_ci, nullptr, &pipeline_);
    vkDestroyShaderModule(device_, fs_mod, nullptr);
    vkDestroyShaderModule(device_, vs_mod, nullptr);

    if (pr != VK_SUCCESS) {
        last_error_ = "vkCreateGraphicsPipelines fallo con codigo " + std::to_string(static_cast<int>(pr));
        pipeline_ = VK_NULL_HANDLE;
        shutdown();
        return false;
    }
    return true;
}

bool VkLiftedPipeline::precompile_sample_compute(
    VkDevice device,
    VkPipelineCache cache,
    YoteiLiftStats* out_stats,
    std::string& out_error) {
    if (device == VK_NULL_HANDLE) {
        out_error = "VkDevice nulo en precompile_sample_compute";
        return false;
    }

    VkShaderModule cs_mod = VK_NULL_HANDLE;
    YoteiLiftStats stats{};
    std::size_t words = 0;
    if (!lift_sample_module(device, YoteiShaderStage::Compute, cs_mod, stats, words, out_error)) {
        return false;
    }
    if (out_stats != nullptr) {
        *out_stats = stats;
    }

    VkPipelineLayoutCreateInfo layout_ci{};
    layout_ci.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    if (vkCreatePipelineLayout(device, &layout_ci, nullptr, &layout) != VK_SUCCESS) {
        vkDestroyShaderModule(device, cs_mod, nullptr);
        out_error = "vkCreatePipelineLayout (compute) fallo";
        return false;
    }

    VkComputePipelineCreateInfo cp_ci{};
    cp_ci.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
    cp_ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    cp_ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
    cp_ci.stage.module = cs_mod;
    cp_ci.stage.pName = "main";
    cp_ci.layout = layout;

    VkPipeline pipe = VK_NULL_HANDLE;
    const VkResult r = vkCreateComputePipelines(device, cache, 1, &cp_ci, nullptr, &pipe);

    if (pipe != VK_NULL_HANDLE) {
        vkDestroyPipeline(device, pipe, nullptr);
    }
    vkDestroyPipelineLayout(device, layout, nullptr);
    vkDestroyShaderModule(device, cs_mod, nullptr);

    if (r != VK_SUCCESS) {
        out_error = "vkCreateComputePipelines fallo con codigo " + std::to_string(static_cast<int>(r));
        return false;
    }
    return true;
}

bool VkLiftedPipeline::initialize_compute_from_rdna2(
    VkDevice device,
    VkPipelineCache cache,
    YoteiLiftStats* out_cs_stats) {
    last_error_.clear();
    if (device == VK_NULL_HANDLE) {
        last_error_ = "VkDevice nulo en initialize_compute_from_rdna2";
        return false;
    }
    if (device_ == VK_NULL_HANDLE) {
        device_ = device;
    }
    if (compute_pipeline_ != VK_NULL_HANDLE) {
        vkDestroyPipeline(device_, compute_pipeline_, nullptr);
        compute_pipeline_ = VK_NULL_HANDLE;
    }
    if (compute_layout_ != VK_NULL_HANDLE) {
        vkDestroyPipelineLayout(device_, compute_layout_, nullptr);
        compute_layout_ = VK_NULL_HANDLE;
    }

    VkShaderModule cs_mod = VK_NULL_HANDLE;
    if (!lift_sample_module(device_, YoteiShaderStage::Compute, cs_mod, cs_stats_, cs_spirv_words_, last_error_)) {
        return false;
    }
    if (out_cs_stats != nullptr) {
        *out_cs_stats = cs_stats_;
    }

    if (!ensure_descriptor_set_layout()) {
        vkDestroyShaderModule(device_, cs_mod, nullptr);
        return false;
    }

    VkPushConstantRange cs_pc_range{};
    cs_pc_range.stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    cs_pc_range.offset = 0;
    cs_pc_range.size = sizeof(LiftedPushConstants);

    VkPipelineLayoutCreateInfo layout_ci{};
    layout_ci.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    layout_ci.setLayoutCount = 1;
    layout_ci.pSetLayouts = &descriptor_set_layout_;
    layout_ci.pushConstantRangeCount = 1;
    layout_ci.pPushConstantRanges = &cs_pc_range;
    if (vkCreatePipelineLayout(device_, &layout_ci, nullptr, &compute_layout_) != VK_SUCCESS) {
        vkDestroyShaderModule(device_, cs_mod, nullptr);
        last_error_ = "vkCreatePipelineLayout (compute) fallo";
        return false;
    }

    VkComputePipelineCreateInfo cp_ci{};
    cp_ci.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
    cp_ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    cp_ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
    cp_ci.stage.module = cs_mod;
    cp_ci.stage.pName = "main";
    cp_ci.layout = compute_layout_;

    const VkResult r = vkCreateComputePipelines(device_, cache, 1, &cp_ci, nullptr, &compute_pipeline_);
    vkDestroyShaderModule(device_, cs_mod, nullptr);
    if (r != VK_SUCCESS) {
        vkDestroyPipelineLayout(device_, compute_layout_, nullptr);
        compute_layout_ = VK_NULL_HANDLE;
        compute_pipeline_ = VK_NULL_HANDLE;
        last_error_ = "vkCreateComputePipelines fallo con codigo " + std::to_string(static_cast<int>(r));
        return false;
    }
    return true;
}

VkPipeline VkLiftedPipeline::get_or_compile_guest_graphics(
    YoteiRuntime* runtime,
    std::uint64_t vs_addr,
    std::uint64_t ps_addr,
    bool blend_enable,
    std::uint8_t cull_mode,
    std::uint32_t primitive_type,
    std::uint8_t* out_sampled_tex_slots,
    std::int32_t* out_sampled_tex_srt_dwords,
    bool front_face_cw,
    std::uint32_t blend_control,
    std::uint8_t color_write_mask,
    std::int8_t* out_vs_mubuf_srsrc,
    std::int8_t* out_vs_smem_sbase,
    std::int32_t* out_ind_smem_srt_dwords,
    std::int32_t* out_ind_smem_byte_offsets,
    std::uint8_t* out_sampled_tex3d_slots,
    std::int32_t* out_sampled_tex3d_srt_dwords,
    std::uint32_t full_cb_target_mask,
    std::uint8_t color_attachment_count,
    std::uint8_t bound_mrt_mask,
    std::uint8_t* out_render_att_count,
    const VkFormat* mrt_formats,
    const std::uint32_t* mrt_blend_controls,
    VkFormat depth_format,
    std::uint32_t db_depth_control,
    std::uint32_t db_stencil_control,
    LiftedSsboMeta* out_ssbo_meta,
    std::int32_t* out_sampled_tex_parent_srt_dwords,
    std::uint8_t* out_sampled_tex_parent_is_ud) {
    if (out_ssbo_meta != nullptr) {
        *out_ssbo_meta = LiftedSsboMeta{};
    }
    if (out_sampled_tex_parent_srt_dwords != nullptr) {
        for (int i = 0; i < 16; ++i) {
            out_sampled_tex_parent_srt_dwords[i] = -1;
        }
    }
    if (out_sampled_tex_parent_is_ud != nullptr) {
        std::memset(out_sampled_tex_parent_is_ud, 0, 16);
    }
    const bool has_depth_att = (depth_format != VK_FORMAT_UNDEFINED);
    const bool has_stencil_att =
        (depth_format == VK_FORMAT_D32_SFLOAT_S8_UINT ||
         depth_format == VK_FORMAT_D24_UNORM_S8_UINT ||
         depth_format == VK_FORMAT_D16_UNORM_S8_UINT);
    if (out_render_att_count != nullptr) {
        *out_render_att_count = has_depth_att
            ? std::min<std::uint8_t>(color_attachment_count, 8u)
            : std::clamp<std::uint8_t>(color_attachment_count, 1u, 8u);
    }
    if (out_sampled_tex_slots != nullptr) {
        *out_sampled_tex_slots = 0;
    }
    if (out_sampled_tex_srt_dwords != nullptr) {
        for (int i = 0; i < 16; ++i) {
            out_sampled_tex_srt_dwords[i] = -1;
        }
    }
    if (out_sampled_tex3d_slots != nullptr) {
        *out_sampled_tex3d_slots = 0;
    }
    if (out_sampled_tex3d_srt_dwords != nullptr) {
        for (int i = 0; i < 4; ++i) {
            out_sampled_tex3d_srt_dwords[i] = -1;
        }
    }
    if (out_vs_mubuf_srsrc != nullptr) {
        *out_vs_mubuf_srsrc = -1;
    }
    if (out_vs_smem_sbase != nullptr) {
        *out_vs_smem_sbase = -1;
    }
    if (out_ind_smem_srt_dwords != nullptr) {
        for (int i = 0; i < 16; ++i) {
            out_ind_smem_srt_dwords[i] = -1;
        }
    }
    if (out_ind_smem_byte_offsets != nullptr) {
        for (int i = 0; i < 16; ++i) {
            out_ind_smem_byte_offsets[i] = 0;
        }
    }
    if (runtime == nullptr || device_ == VK_NULL_HANDLE || layout_ == VK_NULL_HANDLE ||
        vs_addr < 0x10000ULL || (ps_addr != 0u && ps_addr < 0x10000ULL) ||
        (ps_addr == 0u && !has_depth_att)) {
        return VK_NULL_HANDLE;
    }
    // Mapeo PM4 VGT_PRIMITIVE_TYPE (0xC242 / 0xC003) -> topologia Vulkan 1.3.
    // Fase 18: DI_PT_RECTLIST (0x11) se expande a 2 triangulos (6 vertices) en vk_swapchain.cpp
    // y fuerza VK_CULL_MODE_NONE para evitar descarte por orientacion en quads 2D/UI.
    VkPrimitiveTopology vk_topo = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    std::uint8_t topo_key = 0;
    std::uint8_t effective_cull = cull_mode;
    if (primitive_type == 6u) {
        vk_topo = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_STRIP;
        topo_key = 1;
    } else if (primitive_type == 2u) {
        vk_topo = VK_PRIMITIVE_TOPOLOGY_LINE_LIST;
        topo_key = 2;
    } else if (primitive_type == 1u) {
        vk_topo = VK_PRIMITIVE_TOPOLOGY_POINT_LIST;
        topo_key = 3;
    } else if (primitive_type == 0x11u) {
        vk_topo = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
        topo_key = 4;
        effective_cull = 0u;
    }
    (void)color_write_mask;
    const std::uint8_t att_count = has_depth_att
        ? std::min<std::uint8_t>(color_attachment_count, 8u)
        : std::clamp<std::uint8_t>(color_attachment_count, 1u, 8u);
    const std::uint32_t att_mask_bits =
        (att_count == 0u) ? 0u : ((att_count >= 8u) ? 0xFFFFFFFFu : ((1u << (4u * att_count)) - 1u));
    const std::uint32_t effective_target_mask = full_cb_target_mask & att_mask_bits;
    const std::uint8_t att_mrt_bits =
        (att_count == 0u) ? 0u : ((att_count >= 8u) ? 0xFFu : static_cast<std::uint8_t>((1u << att_count) - 1u));
    const std::uint8_t effective_bound_mrt_mask = static_cast<std::uint8_t>(bound_mrt_mask & att_mrt_bits);
    const bool z_enable = has_depth_att && ((db_depth_control & 0x2u) != 0u);
    const bool z_write = z_enable && ((db_depth_control & 0x4u) != 0u);
    const bool s_enable = has_stencil_att && ((db_depth_control & 0x1u) != 0u);
    const bool s_backface = s_enable && ((db_depth_control & 0x80u) != 0u);
    std::uint32_t norm_depth_ctrl = 0u;
    std::uint32_t norm_stencil_ctrl = 0u;
    if (z_enable) {
        norm_depth_ctrl |= (db_depth_control & 0x76u); // Z_ENABLE | Z_WRITE_ENABLE | ZFUNC
    }
    if (s_enable) {
        norm_depth_ctrl |= 0x1u | (db_depth_control & 0x0700u); // STENCIL_ENABLE | STENCILFUNC
        norm_stencil_ctrl |= (db_stencil_control & 0x000FFFu);
        if (s_backface) {
            norm_depth_ctrl |= 0x80u | (db_depth_control & 0x00700000u); // BACKFACE | STENCILFUNC_BF
            norm_stencil_ctrl |= (db_stencil_control & 0x00FFF000u);
        }
    }
    std::array<VkFormat, 8> key_color_formats{};
    key_color_formats.fill(VK_FORMAT_UNDEFINED);
    auto normalize_pm4_blend_control = [](std::uint32_t ctrl) -> std::uint32_t {
        if ((ctrl & 0x40000000u) == 0u) {
            return 0u;
        }
        // Limpiar bit 31 y bits [15:13] reservados/sin uso.
        ctrl &= ~0x8000E000u;
        const std::uint32_t color_bits = ctrl & 0x1FFFu;
        const std::uint32_t alpha_bits = (ctrl >> 16u) & 0x1FFFu;
        // Sin SEPARATE_ALPHA_BLEND o con alfa identico a color, colapsar bit 29 y [28:16].
        if ((ctrl & 0x20000000u) == 0u || alpha_bits == color_bits) {
            ctrl &= ~0x3FFF0000u;
        }
        return ctrl;
    };
    std::array<std::uint32_t, 8> key_blend_controls{};
    for (std::uint8_t i = 0u; i < att_count; ++i) {
        if ((effective_bound_mrt_mask & (1u << i)) == 0u) {
            continue;
        }
        const VkFormat f = (mrt_formats != nullptr) ? mrt_formats[i] : offscreen_color_format_;
        key_color_formats[i] = (f != VK_FORMAT_UNDEFINED) ? f : offscreen_color_format_;
        if (((effective_target_mask >> (4u * i)) & 0xFu) != 0u) {
            // Preservar contrato legado: si `mrt_blend_controls == nullptr`, `blend_enable == true`
            // y `blend_control == 0`, usar (SRC_ALPHA, ONE_MINUS_SRC_ALPHA, ADD; ONE, ONE_MINUS_SRC_ALPHA, ADD).
            const std::uint32_t raw_bc = (mrt_blend_controls != nullptr)
                ? mrt_blend_controls[i]
                : (blend_enable ? ((blend_control != 0u) ? blend_control : 0x65010504u) : 0u);
            key_blend_controls[i] = normalize_pm4_blend_control(raw_bc);
        }
    }
    const GfxKey key{
        vs_addr,
        ps_addr,
        key_blend_controls,
        effective_target_mask,
        att_count,
        effective_bound_mrt_mask,
        key_color_formats,
        effective_cull,
        topo_key,
        front_face_cw,
        depth_format,
        norm_depth_ctrl,
        norm_stencil_ctrl,
    };
    if (const auto it = guest_gfx_cache_.find(key); it != guest_gfx_cache_.end()) {
        ++guest_cache_hits_;
        if (out_render_att_count != nullptr) {
            *out_render_att_count = it->second.render_att_count;
        }
        if (out_sampled_tex_slots != nullptr) {
            *out_sampled_tex_slots = it->second.sampled_tex_slots;
        }
        if (out_sampled_tex_srt_dwords != nullptr) {
            std::memcpy(out_sampled_tex_srt_dwords, it->second.sampled_tex_srt_dwords.data(), 16 * sizeof(std::int32_t));
        }
        if (out_sampled_tex_parent_srt_dwords != nullptr) {
            std::memcpy(out_sampled_tex_parent_srt_dwords, it->second.sampled_tex_parent_srt_dwords.data(), 16 * sizeof(std::int32_t));
        }
        if (out_sampled_tex_parent_is_ud != nullptr) {
            std::memcpy(out_sampled_tex_parent_is_ud, it->second.sampled_tex_parent_is_ud.data(), 16);
        }
        if (out_vs_mubuf_srsrc != nullptr) {
            *out_vs_mubuf_srsrc = it->second.vs_mubuf_srsrc;
        }
        if (out_vs_smem_sbase != nullptr) {
            *out_vs_smem_sbase = it->second.vs_smem_sbase;
        }
        if (out_ind_smem_srt_dwords != nullptr) {
            std::memcpy(out_ind_smem_srt_dwords, it->second.ind_smem_srt_dwords.data(), 16 * sizeof(std::int32_t));
        }
        if (out_ind_smem_byte_offsets != nullptr) {
            std::memcpy(out_ind_smem_byte_offsets, it->second.ind_smem_byte_offsets.data(), 16 * sizeof(std::int32_t));
        }
        if (out_sampled_tex3d_slots != nullptr) {
            *out_sampled_tex3d_slots = it->second.sampled_tex3d_slots;
        }
        if (out_sampled_tex3d_srt_dwords != nullptr) {
            std::memcpy(out_sampled_tex3d_srt_dwords, it->second.sampled_tex3d_srt_dwords.data(), 4 * sizeof(std::int32_t));
        }
        if (out_ssbo_meta != nullptr) {
            *out_ssbo_meta = it->second.ssbo_meta;
        }
        return it->second.pipeline;
    }
    const bool null_ps = (ps_addr == 0u);
    if (null_ps && !has_depth_att) {
        return VK_NULL_HANDLE;
    }
    // Acotar cache en memoria para evitar crecimiento indefinido en sesiones largas.
    if (guest_gfx_cache_.size() >= 2048u) {
        ++guest_gfx_cap_hits_;
        return VK_NULL_HANDLE;
    }

    auto lift_guest_mod = [&](std::uint64_t addr, YoteiShaderStage stage, YoteiLiftStats* out_stats) -> VkShaderModule {
        YoteiSpirvBlob blob{};
        YoteiLiftStats st_info{};
        const YoteiStatus st = (stage == YoteiShaderStage::Fragment)
            ? yotei_runtime_lift_guest_shader_with_mrt(runtime, addr, stage, bound_mrt_mask, &blob, &st_info)
            : yotei_runtime_lift_guest_shader(runtime, addr, stage, &blob, &st_info);
        if (out_stats != nullptr) {
            *out_stats = st_info;
        }
        if (st != YoteiStatus::Ok || blob.words == nullptr || blob.word_count <= 5) {
            yotei_free_spirv_blob(&blob);
            return VK_NULL_HANDLE;
        }
        VkShaderModuleCreateInfo sm_ci{};
        sm_ci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
        sm_ci.codeSize = blob.word_count * sizeof(std::uint32_t);
        sm_ci.pCode = blob.words;
        VkShaderModule mod = VK_NULL_HANDLE;
        const VkResult r = vkCreateShaderModule(device_, &sm_ci, nullptr, &mod);
        yotei_free_spirv_blob(&blob);
        return (r == VK_SUCCESS) ? mod : VK_NULL_HANDLE;
    };

    YoteiLiftStats vs_st{};
    YoteiLiftStats fs_st{};
    VkShaderModule vs_mod = lift_guest_mod(vs_addr, YoteiShaderStage::Vertex, &vs_st);
    VkShaderModule fs_mod = (!null_ps && vs_mod != VK_NULL_HANDLE)
        ? lift_guest_mod(ps_addr, YoteiShaderStage::Fragment, &fs_st)
        : VK_NULL_HANDLE;
    if (vs_mod == VK_NULL_HANDLE || (!null_ps && fs_mod == VK_NULL_HANDLE)) {
        if (fs_mod != VK_NULL_HANDLE) {
            vkDestroyShaderModule(device_, fs_mod, nullptr);
        }
        if (vs_mod != VK_NULL_HANDLE) {
            vkDestroyShaderModule(device_, vs_mod, nullptr);
        }
        guest_gfx_cache_.emplace(key, CachedGfxEntry{});
        return VK_NULL_HANDLE;
    }

    std::array<VkPipelineShaderStageCreateInfo, 2> stages{};
    stages[0].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[0].stage = VK_SHADER_STAGE_VERTEX_BIT;
    stages[0].module = vs_mod;
    stages[0].pName = "main";
    const std::uint32_t stage_count = null_ps ? 1u : 2u;
    if (!null_ps) {
        stages[1].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        stages[1].stage = VK_SHADER_STAGE_FRAGMENT_BIT;
        stages[1].module = fs_mod;
        stages[1].pName = "main";
    }

    VkPipelineVertexInputStateCreateInfo vertex_input{};
    vertex_input.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO;

    VkPipelineInputAssemblyStateCreateInfo input_assembly{};
    input_assembly.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO;
    input_assembly.topology = vk_topo;
    input_assembly.primitiveRestartEnable = VK_FALSE;

    VkPipelineViewportStateCreateInfo viewport_state{};
    viewport_state.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO;
    viewport_state.viewportCount = 1;
    viewport_state.scissorCount = 1;

    VkPipelineRasterizationStateCreateInfo raster{};
    raster.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO;
    raster.polygonMode = VK_POLYGON_MODE_FILL;
    raster.cullMode = (effective_cull == 1u)
        ? VK_CULL_MODE_FRONT_BIT
        : ((effective_cull == 2u)
               ? VK_CULL_MODE_BACK_BIT
               : ((effective_cull == 3u) ? VK_CULL_MODE_FRONT_AND_BACK : VK_CULL_MODE_NONE));
    raster.frontFace = front_face_cw ? VK_FRONT_FACE_CLOCKWISE : VK_FRONT_FACE_COUNTER_CLOCKWISE;
    raster.lineWidth = 1.0f;

    VkPipelineMultisampleStateCreateInfo msaa{};
    msaa.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO;
    msaa.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;

    auto decode_pm4_blend_factor = [](std::uint32_t value) -> VkBlendFactor {
        switch (value & 0x1Fu) {
            case 0u: return VK_BLEND_FACTOR_ZERO;
            case 1u: return VK_BLEND_FACTOR_ONE;
            case 2u: return VK_BLEND_FACTOR_SRC_COLOR;
            case 3u: return VK_BLEND_FACTOR_ONE_MINUS_SRC_COLOR;
            case 4u: return VK_BLEND_FACTOR_SRC_ALPHA;
            case 5u: return VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA;
            case 6u: return VK_BLEND_FACTOR_DST_ALPHA;
            case 7u: return VK_BLEND_FACTOR_ONE_MINUS_DST_ALPHA;
            case 8u: return VK_BLEND_FACTOR_DST_COLOR;
            case 9u: return VK_BLEND_FACTOR_ONE_MINUS_DST_COLOR;
            case 10u: return VK_BLEND_FACTOR_SRC_ALPHA_SATURATE;
            case 13u: return VK_BLEND_FACTOR_CONSTANT_COLOR;
            case 14u: return VK_BLEND_FACTOR_ONE_MINUS_CONSTANT_COLOR;
            case 15u: return VK_BLEND_FACTOR_SRC1_COLOR;
            case 16u: return VK_BLEND_FACTOR_ONE_MINUS_SRC1_COLOR;
            case 17u: return VK_BLEND_FACTOR_SRC1_ALPHA;
            case 18u: return VK_BLEND_FACTOR_ONE_MINUS_SRC1_ALPHA;
            case 19u: return VK_BLEND_FACTOR_CONSTANT_ALPHA;
            case 20u: return VK_BLEND_FACTOR_ONE_MINUS_CONSTANT_ALPHA;
            default: return VK_BLEND_FACTOR_ONE;
        }
    };
    auto decode_pm4_blend_op = [](std::uint32_t value) -> VkBlendOp {
        switch (value & 0x7u) {
            case 0u: return VK_BLEND_OP_ADD;
            case 1u: return VK_BLEND_OP_SUBTRACT;
            case 2u: return VK_BLEND_OP_MIN;
            case 3u: return VK_BLEND_OP_MAX;
            case 4u: return VK_BLEND_OP_REVERSE_SUBTRACT;
            default: return VK_BLEND_OP_ADD;
        }
    };
    // Fase 16/19/22/23: configurar blend/mascara por MRT (0..render_att_count-1) respetando
    // `CB_BLEND0..7_CONTROL`, `CB_TARGET_MASK`, `bound_mrt_mask` y `fs_st.color_export_mask`
    // (solo los `exp mrt*` emitidos). Si el PS exporta `Location k` sin render target enlazado,
    // declarar el slot con `VK_FORMAT_UNDEFINED`, `blendEnable = VK_FALSE` y `colorWriteMask = 0`
    // para empatar con `VkRenderingAttachmentInfo::imageView = VK_NULL_HANDLE` sin alocar
    // superficies fantasma.
    std::array<VkPipelineColorBlendAttachmentState, 8> blend_atts{};
    std::array<VkFormat, 8> color_formats{};
    const std::uint8_t ps_color_mask =
        (fs_st.color_export_mask != 0u) ? fs_st.color_export_mask : ((!fs_st.exports_depth && fs_st.export_count > 0u) ? 0x01u : 0x00u);
    const std::uint8_t active_ps_color_mask = static_cast<std::uint8_t>(ps_color_mask & effective_bound_mrt_mask);
    std::uint8_t render_att_count = null_ps ? 0u : att_count;
    if (!null_ps) {
        for (std::uint8_t i = 0u; i < 8u; ++i) {
            if ((active_ps_color_mask & (1u << i)) != 0u) {
                render_att_count = std::max<std::uint8_t>(render_att_count, static_cast<std::uint8_t>(i + 1u));
            }
        }
        render_att_count = has_depth_att
            ? std::min<std::uint8_t>(render_att_count, 8u)
            : std::clamp<std::uint8_t>(render_att_count, 1u, 8u);
    }
    for (std::uint8_t i = 0u; i < render_att_count; ++i) {
        const bool bound_i = (effective_bound_mrt_mask & (1u << i)) != 0u;
        if (!bound_i) {
            blend_atts[i] = {};
            blend_atts[i].blendEnable = VK_FALSE;
            blend_atts[i].colorWriteMask = 0u;
            color_formats[i] = VK_FORMAT_UNDEFINED;
            continue;
        }
        const std::uint32_t nibble = (effective_target_mask >> (4u * i)) & 0xFu;
        const bool ps_writes_i = (ps_color_mask & (1u << i)) != 0u;
        const std::uint32_t bc_i = (i < 8u) ? key_blend_controls[i] : 0u;
        const bool blend_on_i = ps_writes_i && (nibble != 0u) && ((bc_i & 0x40000000u) != 0u);
        blend_atts[i] = {};
        blend_atts[i].blendEnable = blend_on_i ? VK_TRUE : VK_FALSE;
        if (blend_on_i) {
            blend_atts[i].srcColorBlendFactor = decode_pm4_blend_factor(bc_i & 0x1Fu);
            blend_atts[i].colorBlendOp = decode_pm4_blend_op((bc_i >> 5u) & 0x7u);
            blend_atts[i].dstColorBlendFactor = decode_pm4_blend_factor((bc_i >> 8u) & 0x1Fu);
            const std::uint32_t alpha_bits =
                ((bc_i & 0x20000000u) != 0u) ? (bc_i >> 16u) : bc_i;
            blend_atts[i].srcAlphaBlendFactor = decode_pm4_blend_factor(alpha_bits & 0x1Fu);
            blend_atts[i].alphaBlendOp = decode_pm4_blend_op((alpha_bits >> 5u) & 0x7u);
            blend_atts[i].dstAlphaBlendFactor = decode_pm4_blend_factor((alpha_bits >> 8u) & 0x1Fu);
        } else {
            blend_atts[i].srcColorBlendFactor = VK_BLEND_FACTOR_SRC_ALPHA;
            blend_atts[i].dstColorBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA;
            blend_atts[i].colorBlendOp = VK_BLEND_OP_ADD;
            blend_atts[i].srcAlphaBlendFactor = VK_BLEND_FACTOR_ONE;
            blend_atts[i].dstAlphaBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA;
            blend_atts[i].alphaBlendOp = VK_BLEND_OP_ADD;
        }
        blend_atts[i].colorWriteMask = ps_writes_i
            ? static_cast<VkColorComponentFlags>(nibble)
            : 0u;
        const VkFormat f = (mrt_formats != nullptr) ? mrt_formats[i] : offscreen_color_format_;
        color_formats[i] = (f != VK_FORMAT_UNDEFINED) ? f : offscreen_color_format_;
    }

    VkPipelineColorBlendStateCreateInfo blend{};
    blend.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO;
    blend.attachmentCount = render_att_count;
    blend.pAttachments = (render_att_count > 0u) ? blend_atts.data() : nullptr;

    auto decode_pm4_compare_op = [](std::uint32_t value) -> VkCompareOp {
        switch (value & 0x7u) {
            case 0u: return VK_COMPARE_OP_NEVER;
            case 1u: return VK_COMPARE_OP_LESS;
            case 2u: return VK_COMPARE_OP_EQUAL;
            case 3u: return VK_COMPARE_OP_LESS_OR_EQUAL;
            case 4u: return VK_COMPARE_OP_GREATER;
            case 5u: return VK_COMPARE_OP_NOT_EQUAL;
            case 6u: return VK_COMPARE_OP_GREATER_OR_EQUAL;
            case 7u: return VK_COMPARE_OP_ALWAYS;
            default: return VK_COMPARE_OP_ALWAYS;
        }
    };
    auto decode_pm4_stencil_op = [](std::uint32_t value) -> VkStencilOp {
        switch (value & 0xFu) {
            case 0u: return VK_STENCIL_OP_KEEP;
            case 1u: return VK_STENCIL_OP_ZERO;
            case 2u:
            case 3u:
            case 4u: return VK_STENCIL_OP_REPLACE;
            case 5u: return VK_STENCIL_OP_INCREMENT_AND_CLAMP;
            case 6u: return VK_STENCIL_OP_DECREMENT_AND_CLAMP;
            case 7u: return VK_STENCIL_OP_INVERT;
            case 8u: return VK_STENCIL_OP_INCREMENT_AND_WRAP;
            case 9u: return VK_STENCIL_OP_DECREMENT_AND_WRAP;
            default: return VK_STENCIL_OP_KEEP;
        }
    };
    VkPipelineDepthStencilStateCreateInfo depth_stencil{};
    depth_stencil.sType = VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO;
    depth_stencil.depthTestEnable = z_enable ? VK_TRUE : VK_FALSE;
    depth_stencil.depthWriteEnable = z_write ? VK_TRUE : VK_FALSE;
    depth_stencil.depthCompareOp = decode_pm4_compare_op((norm_depth_ctrl >> 4u) & 0x7u);
    depth_stencil.depthBoundsTestEnable = VK_FALSE;
    depth_stencil.stencilTestEnable = s_enable ? VK_TRUE : VK_FALSE;
    depth_stencil.front.failOp = decode_pm4_stencil_op(norm_stencil_ctrl & 0xFu);
    depth_stencil.front.passOp = decode_pm4_stencil_op((norm_stencil_ctrl >> 4u) & 0xFu);
    depth_stencil.front.depthFailOp = decode_pm4_stencil_op((norm_stencil_ctrl >> 8u) & 0xFu);
    depth_stencil.front.compareOp = decode_pm4_compare_op((norm_depth_ctrl >> 8u) & 0x7u);
    depth_stencil.front.compareMask = 0xFFu;
    depth_stencil.front.writeMask = 0xFFu;
    depth_stencil.front.reference = 0u;
    if (s_backface) {
        depth_stencil.back.failOp = decode_pm4_stencil_op((norm_stencil_ctrl >> 12u) & 0xFu);
        depth_stencil.back.passOp = decode_pm4_stencil_op((norm_stencil_ctrl >> 16u) & 0xFu);
        depth_stencil.back.depthFailOp = decode_pm4_stencil_op((norm_stencil_ctrl >> 20u) & 0xFu);
        depth_stencil.back.compareOp = decode_pm4_compare_op((norm_depth_ctrl >> 20u) & 0x7u);
        depth_stencil.back.compareMask = 0xFFu;
        depth_stencil.back.writeMask = 0xFFu;
        depth_stencil.back.reference = 0u;
    } else {
        depth_stencil.back = depth_stencil.front;
    }

    // Fase 21/25: habilitar blendConstants y mascaras/referencia dinamicas de Stencil.
    const std::array<VkDynamicState, 6> dyn_states = {
        VK_DYNAMIC_STATE_VIEWPORT,
        VK_DYNAMIC_STATE_SCISSOR,
        VK_DYNAMIC_STATE_BLEND_CONSTANTS,
        VK_DYNAMIC_STATE_STENCIL_COMPARE_MASK,
        VK_DYNAMIC_STATE_STENCIL_WRITE_MASK,
        VK_DYNAMIC_STATE_STENCIL_REFERENCE,
    };
    VkPipelineDynamicStateCreateInfo dyn_ci{};
    dyn_ci.sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO;
    dyn_ci.dynamicStateCount = static_cast<std::uint32_t>(dyn_states.size());
    dyn_ci.pDynamicStates = dyn_states.data();

    VkPipelineRenderingCreateInfo rendering_ci{};
    rendering_ci.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO;
    rendering_ci.colorAttachmentCount = render_att_count;
    rendering_ci.pColorAttachmentFormats = (render_att_count > 0u) ? color_formats.data() : nullptr;
    rendering_ci.depthAttachmentFormat = depth_format;
    rendering_ci.stencilAttachmentFormat = has_stencil_att ? depth_format : VK_FORMAT_UNDEFINED;

    VkGraphicsPipelineCreateInfo gp_ci{};
    gp_ci.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO;
    gp_ci.pNext = &rendering_ci;
    gp_ci.stageCount = stage_count;
    gp_ci.pStages = stages.data();
    gp_ci.pVertexInputState = &vertex_input;
    gp_ci.pInputAssemblyState = &input_assembly;
    gp_ci.pViewportState = &viewport_state;
    gp_ci.pRasterizationState = &raster;
    gp_ci.pMultisampleState = &msaa;
    gp_ci.pDepthStencilState = &depth_stencil;
    gp_ci.pColorBlendState = &blend;
    gp_ci.pDynamicState = &dyn_ci;
    gp_ci.layout = layout_;

    VkPipeline compiled = VK_NULL_HANDLE;
    const VkResult pr = vkCreateGraphicsPipelines(device_, pipeline_cache_, 1, &gp_ci, nullptr, &compiled);
    if (fs_mod != VK_NULL_HANDLE) {
        vkDestroyShaderModule(device_, fs_mod, nullptr);
    }
    vkDestroyShaderModule(device_, vs_mod, nullptr);

    if (pr != VK_SUCCESS) {
        compiled = VK_NULL_HANDLE;
    } else {
        ++guest_gfx_compiled_;
    }
    const std::uint8_t sampled_slots = (compiled != VK_NULL_HANDLE)
        ? (fs_st.sampled_tex_slots > vs_st.sampled_tex_slots ? fs_st.sampled_tex_slots : vs_st.sampled_tex_slots)
        : 0u;
    CachedGfxEntry entry{};
    entry.pipeline = compiled;
    entry.sampled_tex_slots = sampled_slots;
    entry.render_att_count = (compiled != VK_NULL_HANDLE) ? render_att_count : att_count;
    if (compiled != VK_NULL_HANDLE) {
        const bool fs_primary_2d = (fs_st.sampled_tex_slots >= vs_st.sampled_tex_slots);
        const auto& src_dwords = fs_primary_2d ? fs_st.sampled_tex_srt_dwords : vs_st.sampled_tex_srt_dwords;
        const auto& alt_dwords = fs_primary_2d ? vs_st.sampled_tex_srt_dwords : fs_st.sampled_tex_srt_dwords;
        const auto& src_parent_dw = fs_primary_2d ? fs_st.sampled_tex_parent_srt_dwords : vs_st.sampled_tex_parent_srt_dwords;
        const auto& alt_parent_dw = fs_primary_2d ? vs_st.sampled_tex_parent_srt_dwords : fs_st.sampled_tex_parent_srt_dwords;
        const auto& src_parent_ud = fs_primary_2d ? fs_st.sampled_tex_parent_is_ud : vs_st.sampled_tex_parent_is_ud;
        const auto& alt_parent_ud = fs_primary_2d ? vs_st.sampled_tex_parent_is_ud : fs_st.sampled_tex_parent_is_ud;
        for (int i = 0; i < 16; ++i) {
            const bool use_src = (src_dwords[i] >= 0);
            const bool slot_from_vs = use_src ? !fs_primary_2d : fs_primary_2d;
            entry.sampled_tex_srt_dwords[static_cast<std::size_t>(i)] =
                use_src ? src_dwords[i] : alt_dwords[i];
            entry.sampled_tex_parent_srt_dwords[static_cast<std::size_t>(i)] =
                use_src ? src_parent_dw[i] : alt_parent_dw[i];
            const std::uint8_t base_ud = use_src ? src_parent_ud[i] : alt_parent_ud[i];
            entry.sampled_tex_parent_is_ud[static_cast<std::size_t>(i)] =
                static_cast<std::uint8_t>((base_ud & 0x7Fu) | (slot_from_vs ? 0x80u : 0x00u));
        }
        entry.vs_mubuf_srsrc = vs_st.vs_mubuf_srsrc;
        entry.vs_smem_sbase = vs_st.vs_smem_sbase;
        for (int i = 0; i < 16; ++i) {
            entry.ind_smem_srt_dwords[static_cast<std::size_t>(i)] = fs_st.ind_smem_srt_dwords[i];
            entry.ind_smem_byte_offsets[static_cast<std::size_t>(i)] = fs_st.ind_smem_byte_offsets[i];
        }
        const std::uint8_t tex3d_slots = (fs_st.sampled_tex3d_slots > vs_st.sampled_tex3d_slots)
            ? fs_st.sampled_tex3d_slots
            : vs_st.sampled_tex3d_slots;
        entry.sampled_tex3d_slots = tex3d_slots;
        const bool fs_primary_3d = (fs_st.sampled_tex3d_slots >= vs_st.sampled_tex3d_slots);
        const auto& src3d_dwords = fs_primary_3d ? fs_st.sampled_tex3d_srt_dwords : vs_st.sampled_tex3d_srt_dwords;
        const auto& alt3d_dwords = fs_primary_3d ? vs_st.sampled_tex3d_srt_dwords : fs_st.sampled_tex3d_srt_dwords;
        for (int i = 0; i < 4; ++i) {
            entry.sampled_tex3d_srt_dwords[static_cast<std::size_t>(i)] =
                (src3d_dwords[i] >= 0) ? src3d_dwords[i] : alt3d_dwords[i];
        }
        // Fase 31/33 (ABI v35): fusion disjunta de slots SSBO binding 7 (VS 0..19, FS 20..31, siempre RO en GFX).
        std::uint8_t merged_ssbo_count = 0u;
        entry.ssbo_meta.ssbo_write_mask = 0u;
        for (int i = 0; i < 32; ++i) {
            const auto& src = (i < 20) ? vs_st : fs_st;
            const std::uint8_t kind = src.ssbo_slot_kind[i];
            entry.ssbo_meta.ssbo_slot_kind[static_cast<std::size_t>(i)] = kind;
            entry.ssbo_meta.ssbo_slot_arg0[static_cast<std::size_t>(i)] = src.ssbo_slot_arg0[i];
            entry.ssbo_meta.ssbo_slot_arg1[static_cast<std::size_t>(i)] = src.ssbo_slot_arg1[i];
            if (kind != 0u) {
                merged_ssbo_count = static_cast<std::uint8_t>(i + 1);
            }
        }
        entry.ssbo_meta.ssbo_slot_count = merged_ssbo_count;
        for (int i = 0; i < 4; ++i) {
            entry.ssbo_meta.vs_cbv_sbases[static_cast<std::size_t>(i)] = vs_st.vs_cbv_sbases[i];
        }
        for (int i = 0; i < 2; ++i) {
            entry.ssbo_meta.vs_srt_sbases[static_cast<std::size_t>(i)] = vs_st.vs_srt_sbases[i];
        }
    }
    guest_gfx_cache_.emplace(key, entry);
    if (out_sampled_tex_slots != nullptr) {
        *out_sampled_tex_slots = sampled_slots;
    }
    if (out_sampled_tex_srt_dwords != nullptr) {
        std::memcpy(out_sampled_tex_srt_dwords, entry.sampled_tex_srt_dwords.data(), 16 * sizeof(std::int32_t));
    }
    if (out_sampled_tex_parent_srt_dwords != nullptr) {
        std::memcpy(out_sampled_tex_parent_srt_dwords, entry.sampled_tex_parent_srt_dwords.data(), 16 * sizeof(std::int32_t));
    }
    if (out_sampled_tex_parent_is_ud != nullptr) {
        std::memcpy(out_sampled_tex_parent_is_ud, entry.sampled_tex_parent_is_ud.data(), 16);
    }
    if (out_vs_mubuf_srsrc != nullptr) {
        *out_vs_mubuf_srsrc = entry.vs_mubuf_srsrc;
    }
    if (out_vs_smem_sbase != nullptr) {
        *out_vs_smem_sbase = entry.vs_smem_sbase;
    }
    if (out_ind_smem_srt_dwords != nullptr) {
        std::memcpy(out_ind_smem_srt_dwords, entry.ind_smem_srt_dwords.data(), 16 * sizeof(std::int32_t));
    }
    if (out_ind_smem_byte_offsets != nullptr) {
        std::memcpy(out_ind_smem_byte_offsets, entry.ind_smem_byte_offsets.data(), 16 * sizeof(std::int32_t));
    }
    if (out_sampled_tex3d_slots != nullptr) {
        *out_sampled_tex3d_slots = entry.sampled_tex3d_slots;
    }
    if (out_sampled_tex3d_srt_dwords != nullptr) {
        std::memcpy(out_sampled_tex3d_srt_dwords, entry.sampled_tex3d_srt_dwords.data(), 4 * sizeof(std::int32_t));
    }
    if (out_render_att_count != nullptr) {
        *out_render_att_count = entry.render_att_count;
    }
    if (out_ssbo_meta != nullptr) {
        *out_ssbo_meta = entry.ssbo_meta;
    }
    return compiled;
}

VkPipeline VkLiftedPipeline::get_or_compile_guest_compute(
    YoteiRuntime* runtime,
    std::uint64_t cs_addr,
    std::uint32_t threads_x,
    std::uint32_t threads_y,
    std::uint32_t threads_z,
    std::uint32_t compute_pgm_rsrc2,
    bool* out_writes_uav,
    std::uint8_t* out_sampled_tex_slots,
    std::int32_t* out_sampled_tex_srt_dwords,
    std::uint8_t* out_uav_image_slots,
    std::int32_t* out_uav_srt_dwords,
    std::uint8_t* out_sampled_tex3d_slots,
    std::int32_t* out_sampled_tex3d_srt_dwords,
    bool* out_writes_uav3d,
    std::uint8_t* out_uav3d_image_slots,
    std::int32_t* out_uav3d_srt_dwords,
    LiftedSsboMeta* out_ssbo_meta,
    std::int32_t* out_ind_smem_srt_dwords,
    std::int32_t* out_ind_smem_byte_offsets,
    std::int32_t* out_sampled_tex_parent_srt_dwords,
    std::uint8_t* out_sampled_tex_parent_is_ud) {
    if (out_ssbo_meta != nullptr) {
        *out_ssbo_meta = LiftedSsboMeta{};
    }
    if (out_sampled_tex_parent_srt_dwords != nullptr) {
        for (int i = 0; i < 16; ++i) {
            out_sampled_tex_parent_srt_dwords[i] = -1;
        }
    }
    if (out_sampled_tex_parent_is_ud != nullptr) {
        std::memset(out_sampled_tex_parent_is_ud, 0, 16);
    }
    if (out_ind_smem_srt_dwords != nullptr) {
        for (int i = 0; i < 16; ++i) {
            out_ind_smem_srt_dwords[i] = -1;
        }
    }
    if (out_ind_smem_byte_offsets != nullptr) {
        for (int i = 0; i < 16; ++i) {
            out_ind_smem_byte_offsets[i] = 0;
        }
    }
    if (out_writes_uav != nullptr) {
        *out_writes_uav = false;
    }
    if (out_sampled_tex_slots != nullptr) {
        *out_sampled_tex_slots = 0;
    }
    if (out_sampled_tex_srt_dwords != nullptr) {
        for (int i = 0; i < 16; ++i) {
            out_sampled_tex_srt_dwords[i] = -1;
        }
    }
    if (out_uav_image_slots != nullptr) {
        *out_uav_image_slots = 0;
    }
    if (out_uav_srt_dwords != nullptr) {
        for (int i = 0; i < 8; ++i) {
            out_uav_srt_dwords[i] = -1;
        }
    }
    if (out_sampled_tex3d_slots != nullptr) {
        *out_sampled_tex3d_slots = 0;
    }
    if (out_sampled_tex3d_srt_dwords != nullptr) {
        for (int i = 0; i < 4; ++i) {
            out_sampled_tex3d_srt_dwords[i] = -1;
        }
    }
    if (out_writes_uav3d != nullptr) {
        *out_writes_uav3d = false;
    }
    if (out_uav3d_image_slots != nullptr) {
        *out_uav3d_image_slots = 0;
    }
    if (out_uav3d_srt_dwords != nullptr) {
        for (int i = 0; i < 4; ++i) {
            out_uav3d_srt_dwords[i] = -1;
        }
    }
    if (runtime == nullptr || device_ == VK_NULL_HANDLE || compute_layout_ == VK_NULL_HANDLE ||
        cs_addr < 0x10000ULL) {
        return VK_NULL_HANDLE;
    }
    // Acotar `LocalSize` con la misma regla portable de `LiftOptions::clamped_workgroup_size`
    // para maximizar los aciertos de cache de pipelines Compute.
    std::uint32_t wx = (threads_x < 1u) ? 1u : (threads_x > 256u ? 256u : threads_x);
    std::uint32_t wy = (threads_y < 1u) ? 1u : (threads_y > 256u ? 256u : threads_y);
    std::uint32_t wz = (threads_z < 1u) ? 1u : (threads_z > 64u ? 64u : threads_z);
    while (static_cast<std::uint64_t>(wx) * wy * wz > 256ULL) {
        if (wz > 1u) {
            wz = (wz / 2u > 1u) ? (wz / 2u) : 1u;
        } else if (wy > 1u) {
            wy = (wy / 2u > 1u) ? (wy / 2u) : 1u;
        } else {
            wx = (wx / 2u > 1u) ? (wx / 2u) : 1u;
        }
    }
    const CsKey key{cs_addr, wx, wy, wz, compute_pgm_rsrc2};
    if (const auto it = guest_cs_cache_.find(key); it != guest_cs_cache_.end()) {
        ++guest_cache_hits_;
        if (out_writes_uav != nullptr) {
            *out_writes_uav = it->second.writes_storage_image;
        }
        if (out_sampled_tex_slots != nullptr) {
            *out_sampled_tex_slots = it->second.sampled_tex_slots;
        }
        if (out_sampled_tex_srt_dwords != nullptr) {
            std::memcpy(out_sampled_tex_srt_dwords, it->second.sampled_tex_srt_dwords.data(), 16 * sizeof(std::int32_t));
        }
        if (out_sampled_tex_parent_srt_dwords != nullptr) {
            std::memcpy(out_sampled_tex_parent_srt_dwords, it->second.sampled_tex_parent_srt_dwords.data(), 16 * sizeof(std::int32_t));
        }
        if (out_sampled_tex_parent_is_ud != nullptr) {
            std::memcpy(out_sampled_tex_parent_is_ud, it->second.sampled_tex_parent_is_ud.data(), 16);
        }
        if (out_uav_image_slots != nullptr) {
            *out_uav_image_slots = it->second.uav_image_slots;
        }
        if (out_uav_srt_dwords != nullptr) {
            std::memcpy(out_uav_srt_dwords, it->second.uav_srt_dwords.data(), 8 * sizeof(std::int32_t));
        }
        if (out_sampled_tex3d_slots != nullptr) {
            *out_sampled_tex3d_slots = it->second.sampled_tex3d_slots;
        }
        if (out_sampled_tex3d_srt_dwords != nullptr) {
            std::memcpy(out_sampled_tex3d_srt_dwords, it->second.sampled_tex3d_srt_dwords.data(), 4 * sizeof(std::int32_t));
        }
        if (out_writes_uav3d != nullptr) {
            *out_writes_uav3d = it->second.writes_storage_image_3d;
        }
        if (out_uav3d_image_slots != nullptr) {
            *out_uav3d_image_slots = it->second.uav3d_image_slots;
        }
        if (out_uav3d_srt_dwords != nullptr) {
            std::memcpy(out_uav3d_srt_dwords, it->second.uav3d_srt_dwords.data(), 4 * sizeof(std::int32_t));
        }
        if (out_ssbo_meta != nullptr) {
            *out_ssbo_meta = it->second.ssbo_meta;
        }
        if (out_ind_smem_srt_dwords != nullptr) {
            std::memcpy(out_ind_smem_srt_dwords, it->second.ind_smem_srt_dwords.data(), 16 * sizeof(std::int32_t));
        }
        if (out_ind_smem_byte_offsets != nullptr) {
            std::memcpy(out_ind_smem_byte_offsets, it->second.ind_smem_byte_offsets.data(), 16 * sizeof(std::int32_t));
        }
        return it->second.pipeline;
    }
    if (guest_cs_cache_.size() >= 1024u) {
        ++guest_cs_cap_hits_;
        return VK_NULL_HANDLE;
    }

    YoteiSpirvBlob blob{};
    YoteiLiftStats st_info{};
    const YoteiStatus st = yotei_runtime_lift_guest_compute_shader(
        runtime, cs_addr, wx, wy, wz, compute_pgm_rsrc2, &blob, &st_info);
    if (st != YoteiStatus::Ok || blob.words == nullptr || blob.word_count <= 5) {
        yotei_free_spirv_blob(&blob);
        guest_cs_cache_.emplace(key, CachedCsEntry{VK_NULL_HANDLE, false, 0});
        return VK_NULL_HANDLE;
    }

    VkShaderModuleCreateInfo sm_ci{};
    sm_ci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    sm_ci.codeSize = blob.word_count * sizeof(std::uint32_t);
    sm_ci.pCode = blob.words;
    VkShaderModule cs_mod = VK_NULL_HANDLE;
    const VkResult mr = vkCreateShaderModule(device_, &sm_ci, nullptr, &cs_mod);
    yotei_free_spirv_blob(&blob);
    if (mr != VK_SUCCESS || cs_mod == VK_NULL_HANDLE) {
        guest_cs_cache_.emplace(key, CachedCsEntry{VK_NULL_HANDLE, false, 0});
        return VK_NULL_HANDLE;
    }

    VkComputePipelineCreateInfo cp_ci{};
    cp_ci.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
    cp_ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    cp_ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
    cp_ci.stage.module = cs_mod;
    cp_ci.stage.pName = "main";
    cp_ci.layout = compute_layout_;

    VkPipeline compiled = VK_NULL_HANDLE;
    const VkResult pr = vkCreateComputePipelines(device_, pipeline_cache_, 1, &cp_ci, nullptr, &compiled);
    vkDestroyShaderModule(device_, cs_mod, nullptr);
    if (pr != VK_SUCCESS) {
        compiled = VK_NULL_HANDLE;
    } else {
        ++guest_cs_compiled_;
    }
    const bool writes_uav = (compiled != VK_NULL_HANDLE) && st_info.uses_storage_image;
    const std::uint8_t sampled_slots = (compiled != VK_NULL_HANDLE) ? st_info.sampled_tex_slots : 0u;
    const std::uint8_t uav_slots = (compiled != VK_NULL_HANDLE) ? st_info.uav_image_slots : 0u;
    CachedCsEntry entry{};
    entry.pipeline = compiled;
    entry.writes_storage_image = writes_uav;
    entry.sampled_tex_slots = sampled_slots;
    entry.uav_image_slots = uav_slots;
    if (compiled != VK_NULL_HANDLE) {
        for (int i = 0; i < 16; ++i) {
            entry.sampled_tex_srt_dwords[static_cast<std::size_t>(i)] = st_info.sampled_tex_srt_dwords[i];
            entry.sampled_tex_parent_srt_dwords[static_cast<std::size_t>(i)] = st_info.sampled_tex_parent_srt_dwords[i];
            entry.sampled_tex_parent_is_ud[static_cast<std::size_t>(i)] = st_info.sampled_tex_parent_is_ud[i];
        }
        for (int i = 0; i < 8; ++i) {
            entry.uav_srt_dwords[static_cast<std::size_t>(i)] = st_info.uav_srt_dwords[i];
        }
        entry.sampled_tex3d_slots = st_info.sampled_tex3d_slots;
        for (int i = 0; i < 4; ++i) {
            entry.sampled_tex3d_srt_dwords[static_cast<std::size_t>(i)] = st_info.sampled_tex3d_srt_dwords[i];
        }
        entry.writes_storage_image_3d = st_info.uses_storage_image_3d;
        entry.uav3d_image_slots = st_info.uav3d_image_slots;
        for (int i = 0; i < 4; ++i) {
            entry.uav3d_srt_dwords[static_cast<std::size_t>(i)] = st_info.uav3d_srt_dwords[i];
        }
        entry.ssbo_meta.ssbo_slot_count = st_info.ssbo_slot_count;
        entry.ssbo_meta.ssbo_write_mask = st_info.ssbo_write_mask;
        for (int i = 0; i < 32; ++i) {
            entry.ssbo_meta.ssbo_slot_kind[static_cast<std::size_t>(i)] = st_info.ssbo_slot_kind[i];
            entry.ssbo_meta.ssbo_slot_arg0[static_cast<std::size_t>(i)] = st_info.ssbo_slot_arg0[i];
            entry.ssbo_meta.ssbo_slot_arg1[static_cast<std::size_t>(i)] = st_info.ssbo_slot_arg1[i];
        }
        for (int i = 0; i < 16; ++i) {
            entry.ind_smem_srt_dwords[static_cast<std::size_t>(i)] = st_info.ind_smem_srt_dwords[i];
            entry.ind_smem_byte_offsets[static_cast<std::size_t>(i)] = st_info.ind_smem_byte_offsets[i];
        }
    }
    guest_cs_cache_.emplace(key, entry);
    if (out_writes_uav != nullptr) {
        *out_writes_uav = writes_uav;
    }
    if (out_sampled_tex_slots != nullptr) {
        *out_sampled_tex_slots = sampled_slots;
    }
    if (out_sampled_tex_srt_dwords != nullptr) {
        std::memcpy(out_sampled_tex_srt_dwords, entry.sampled_tex_srt_dwords.data(), 16 * sizeof(std::int32_t));
    }
    if (out_sampled_tex_parent_srt_dwords != nullptr) {
        std::memcpy(out_sampled_tex_parent_srt_dwords, entry.sampled_tex_parent_srt_dwords.data(), 16 * sizeof(std::int32_t));
    }
    if (out_sampled_tex_parent_is_ud != nullptr) {
        std::memcpy(out_sampled_tex_parent_is_ud, entry.sampled_tex_parent_is_ud.data(), 16);
    }
    if (out_uav_image_slots != nullptr) {
        *out_uav_image_slots = uav_slots;
    }
    if (out_uav_srt_dwords != nullptr) {
        std::memcpy(out_uav_srt_dwords, entry.uav_srt_dwords.data(), 8 * sizeof(std::int32_t));
    }
    if (out_sampled_tex3d_slots != nullptr) {
        *out_sampled_tex3d_slots = entry.sampled_tex3d_slots;
    }
    if (out_sampled_tex3d_srt_dwords != nullptr) {
        std::memcpy(out_sampled_tex3d_srt_dwords, entry.sampled_tex3d_srt_dwords.data(), 4 * sizeof(std::int32_t));
    }
    if (out_writes_uav3d != nullptr) {
        *out_writes_uav3d = entry.writes_storage_image_3d;
    }
    if (out_uav3d_image_slots != nullptr) {
        *out_uav3d_image_slots = entry.uav3d_image_slots;
    }
    if (out_uav3d_srt_dwords != nullptr) {
        std::memcpy(out_uav3d_srt_dwords, entry.uav3d_srt_dwords.data(), 4 * sizeof(std::int32_t));
    }
    if (out_ssbo_meta != nullptr) {
        *out_ssbo_meta = entry.ssbo_meta;
    }
    if (out_ind_smem_srt_dwords != nullptr) {
        std::memcpy(out_ind_smem_srt_dwords, entry.ind_smem_srt_dwords.data(), 16 * sizeof(std::int32_t));
    }
    if (out_ind_smem_byte_offsets != nullptr) {
        std::memcpy(out_ind_smem_byte_offsets, entry.ind_smem_byte_offsets.data(), 16 * sizeof(std::int32_t));
    }
    return compiled;
}

void VkLiftedPipeline::shutdown() noexcept {
    if (device_ != VK_NULL_HANDLE) {
        for (auto& [k, entry] : guest_gfx_cache_) {
            if (entry.pipeline != VK_NULL_HANDLE) {
                vkDestroyPipeline(device_, entry.pipeline, nullptr);
            }
        }
        for (auto& [k, entry] : guest_cs_cache_) {
            if (entry.pipeline != VK_NULL_HANDLE) {
                vkDestroyPipeline(device_, entry.pipeline, nullptr);
            }
        }
        if (compute_pipeline_ != VK_NULL_HANDLE) {
            vkDestroyPipeline(device_, compute_pipeline_, nullptr);
        }
        if (compute_layout_ != VK_NULL_HANDLE) {
            vkDestroyPipelineLayout(device_, compute_layout_, nullptr);
        }
        if (pipeline_ != VK_NULL_HANDLE) {
            vkDestroyPipeline(device_, pipeline_, nullptr);
        }
        if (layout_ != VK_NULL_HANDLE) {
            vkDestroyPipelineLayout(device_, layout_, nullptr);
        }
        if (descriptor_set_layout_ != VK_NULL_HANDLE) {
            vkDestroyDescriptorSetLayout(device_, descriptor_set_layout_, nullptr);
        }
    }
    guest_gfx_cache_.clear();
    guest_cs_cache_.clear();
    compute_pipeline_ = VK_NULL_HANDLE;
    compute_layout_ = VK_NULL_HANDLE;
    pipeline_ = VK_NULL_HANDLE;
    layout_ = VK_NULL_HANDLE;
    descriptor_set_layout_ = VK_NULL_HANDLE;
    pipeline_cache_ = VK_NULL_HANDLE;
    device_ = VK_NULL_HANDLE;
}

} // namespace yotei::gpu
