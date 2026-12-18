// Implementacion del decodificador nativo H.264/HEVC sobre Windows Media Foundation MFT.
//
// Flujo tecnico:
// 1. Carga dinamica de `ole32.dll` y `mfplat.dll` (sin enlazar `mfplat.lib` ni `mfuuid.lib`).
// 2. Instanciacion de `CLSID_CMSH264DecoderMFT` para AVC o enumeracion via `MFTEnumEx` para HEVC/fallback.
// 3. Entrada: Access Units H.264/HEVC en formato Annex-B (`00 00 00 01` / `00 00 01`).
// 4. Salida: `MFVideoFormat_NV12` (plano Y + plano UV intercalado), compactado respetando la altura
//    codificada (`MF_MT_FRAME_SIZE`, ej. 1088 en 1080p) para localizar el plano UV y la apertura
//    visible (`MF_MT_MINIMUM_DISPLAY_APERTURE`, ej. 1920x1080) para evitar desfase UV vertical.

#include "media/mft_video_decoder.hpp"

#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <combaseapi.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mftransform.h>

#include <algorithm>
#include <cmath>
#include <cstring>
#include <deque>
#include <vector>

namespace yotei::media {

namespace {

// GUIDs estaticos de Media Foundation (verificados contra Windows SDK 10.0.26100 `mfapi.h` / `wmcodecdsp.h`).
// Al definirlos aqui evitamos enlazar `mfuuid.lib` / `mfuuid.dll`.
constexpr GUID kClsidMsH264DecoderMft = {
    0x62CE7E72, 0x4C71, 0x4D20, {0xB1, 0x5D, 0x45, 0x28, 0x31, 0xA8, 0x7D, 0x9D}
};
constexpr GUID kMftCategoryVideoDecoder = {
    0xD6C02D4B, 0x6833, 0x45B4, {0x97, 0x1A, 0x05, 0xA4, 0xB0, 0x4B, 0xAB, 0x91}
};
constexpr GUID kMfMtMajorType = {
    0x48EBA18E, 0xF8C9, 0x4687, {0xBF, 0x11, 0x0A, 0x74, 0xC9, 0xF9, 0x6A, 0x8F}
};
constexpr GUID kMfMtSubtype = {
    0xF7E34C9A, 0x42E8, 0x4714, {0xB7, 0x4B, 0xCB, 0x29, 0xD7, 0x2C, 0x35, 0xE5}
};
constexpr GUID kMfMtFrameSize = {
    0x1652C33D, 0xD6B2, 0x4012, {0xB8, 0x34, 0x72, 0x03, 0x08, 0x49, 0xA3, 0x7D}
};
constexpr GUID kMfMtInterlaceMode = {
    0xE2724BB8, 0xE676, 0x4806, {0xB4, 0xB2, 0xA8, 0xD6, 0xEF, 0xB4, 0x4C, 0xCD}
};
constexpr GUID kMfMtGeometricAperture = {
    0x66758743, 0x7E5F, 0x400D, {0x98, 0x0A, 0xAA, 0x85, 0x96, 0xC8, 0x56, 0x96}
};
constexpr GUID kMfMtMinimumDisplayAperture = {
    0xD7388766, 0x18FE, 0x48C6, {0xA1, 0x77, 0xEE, 0x89, 0x48, 0x67, 0xC8, 0xC4}
};
constexpr GUID kMfMtDefaultStride = {
    0x644B4E48, 0x1E02, 0x4516, {0xB0, 0xEB, 0xC0, 0x1C, 0xA9, 0xD4, 0x9A, 0xC6}
};
// `CODECAPI_AVLowLatencyMode` / `MF_LOW_LATENCY`: reduce el buffering DPB interno del MFT
// de ~35-38 cuadros a 1-4 cuadros para que `MovieDecoder` reciba cuadros desde el inicio.
constexpr GUID kCodecApiAvLowLatencyMode = {
    0x9C27891A, 0xED7A, 0x40E1, {0x88, 0xE8, 0xB2, 0x27, 0x27, 0xA0, 0x24, 0xEE}
};
constexpr GUID kMfMediaTypeVideo = {
    0x73646976, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71}
};

constexpr GUID make_video_format_guid(std::uint32_t fourcc) {
    return GUID{fourcc, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71}};
}

constexpr GUID kMfVideoFormatNv12 = make_video_format_guid(0x3231564Eu); // 'NV12'
constexpr GUID kMfVideoFormatH264 = make_video_format_guid(0x34363248u); // 'H264'
constexpr GUID kMfVideoFormatHevc = make_video_format_guid(0x43564548u); // 'HEVC'
constexpr GUID kMfVideoFormatHevs = make_video_format_guid(0x53564548u); // 'HEVS'

// Firmas de funciones cargadas dinamicamente desde `ole32.dll` y `mfplat.dll`.
using FnCoInitializeEx = HRESULT(WINAPI*)(LPVOID, DWORD);
using FnCoUninitialize = void(WINAPI*)();
using FnCoCreateInstance = HRESULT(WINAPI*)(REFCLSID, LPUNKNOWN, DWORD, REFIID, LPVOID*);
using FnCoTaskMemFree = void(WINAPI*)(LPVOID);

using FnMFStartup = HRESULT(STDAPICALLTYPE*)(ULONG, DWORD);
using FnMFShutdown = HRESULT(STDAPICALLTYPE*)();
using FnMFCreateMediaType = HRESULT(STDAPICALLTYPE*)(IMFMediaType**);
using FnMFCreateSample = HRESULT(STDAPICALLTYPE*)(IMFSample**);
using FnMFCreateMemoryBuffer = HRESULT(STDAPICALLTYPE*)(DWORD, IMFMediaBuffer**);
using FnMFTEnumEx = HRESULT(STDAPICALLTYPE*)(GUID,
                                             UINT32,
                                             const MFT_REGISTER_TYPE_INFO*,
                                             const MFT_REGISTER_TYPE_INFO*,
                                             IMFActivate***,
                                             UINT32*);

constexpr std::uint32_t kCodecHevc = 1;

} // namespace

struct MftVideoDecoderManager::Impl {
    HMODULE ole32 = nullptr;
    HMODULE mfplat = nullptr;

    FnCoInitializeEx pCoInitializeEx = nullptr;
    FnCoUninitialize pCoUninitialize = nullptr;
    FnCoCreateInstance pCoCreateInstance = nullptr;
    FnCoTaskMemFree pCoTaskMemFree = nullptr;

    FnMFStartup pMFStartup = nullptr;
    FnMFShutdown pMFShutdown = nullptr;
    FnMFCreateMediaType pMFCreateMediaType = nullptr;
    FnMFCreateSample pMFCreateSample = nullptr;
    FnMFCreateMemoryBuffer pMFCreateMemoryBuffer = nullptr;
    FnMFTEnumEx pMFTEnumEx = nullptr;

    bool mf_started = false;

    void ensure_thread_com() const noexcept {
        thread_local bool tls_com_attempted = false;
        if (!tls_com_attempted && pCoInitializeEx != nullptr) {
            tls_com_attempted = true;
            // COINIT_MULTITHREADED es seguro para los hilos trabajadores (`MovieDecoder`);
            // si el hilo ya estaba en STA (`RPC_E_CHANGED_MODE`), continuamos sin error.
            (void)pCoInitializeEx(nullptr, COINIT_MULTITHREADED);
        }
    }
};

namespace {

/// Cuadro NV12 compactado encolado en FIFO interna tras drenar `IMFTransform::ProcessOutput`.
struct CachedNv12Frame {
    std::uint32_t width = 0;
    std::uint32_t height = 0;
    std::uint32_t stride = 0;
    std::vector<std::uint8_t> nv12;
};

/// Instancia activa de un decodificador MFT (un hilo a la vez, serializado por `Mutex` en Rust).
struct MftDecoderInstance {
    static constexpr std::size_t kMaxQueuedFrames = 32;

    MftVideoDecoderManager::Impl* api = nullptr;
    IMFTransform* mft = nullptr;
    std::uint32_t codec_type = 0;
    std::uint32_t coded_w = 1920;
    std::uint32_t coded_h = 1080;
    std::uint32_t display_w = 1920;
    std::uint32_t display_h = 1080;
    std::uint32_t crop_x = 0;
    std::uint32_t crop_y = 0;
    std::int32_t default_stride = 1920;
    std::uint64_t synthetic_sample_idx = 0;
    bool drained = false;
    /// Cola FIFO de cuadros NV12 ya drenados del MFT para evitar perdida ante rafagas de B-frames
    /// o respuestas `MF_E_NOTACCEPTING` en `ProcessInput`.
    std::deque<CachedNv12Frame> output_queue;

    ~MftDecoderInstance() {
        if (mft != nullptr) {
            (void)mft->ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            (void)mft->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            mft->Release();
            mft = nullptr;
        }
    }

    bool configure_input_type(const GUID& subtype, std::uint32_t w, std::uint32_t h) {
        IMFMediaType* in_mt = nullptr;
        if (FAILED(api->pMFCreateMediaType(&in_mt)) || in_mt == nullptr) {
            return false;
        }
        HRESULT hr = in_mt->SetGUID(kMfMtMajorType, kMfMediaTypeVideo);
        if (SUCCEEDED(hr)) {
            hr = in_mt->SetGUID(kMfMtSubtype, subtype);
        }
        if (SUCCEEDED(hr)) {
            hr = in_mt->SetUINT32(kMfMtInterlaceMode, MFVideoInterlace_Progressive);
        }
        if (SUCCEEDED(hr) && w >= 16 && h >= 16) {
            const UINT64 frame_size = (static_cast<UINT64>(w) << 32) | static_cast<UINT64>(h);
            hr = in_mt->SetUINT64(kMfMtFrameSize, frame_size);
        }
        if (SUCCEEDED(hr)) {
            hr = mft->SetInputType(0, in_mt, 0);
        }
        in_mt->Release();
        return SUCCEEDED(hr);
    }

    void update_output_geometry(IMFMediaType* mt) {
        if (mt == nullptr) {
            return;
        }
        UINT64 frame_size = 0;
        if (SUCCEEDED(mt->GetUINT64(kMfMtFrameSize, &frame_size))) {
            const std::uint32_t fw = static_cast<std::uint32_t>(frame_size >> 32);
            const std::uint32_t fh = static_cast<std::uint32_t>(frame_size & 0xFFFFFFFFu);
            if (fw >= 16 && fh >= 16) {
                coded_w = fw;
                coded_h = fh;
            }
        }

        UINT32 stride_u32 = 0;
        if (SUCCEEDED(mt->GetUINT32(kMfMtDefaultStride, &stride_u32))) {
            default_stride = static_cast<std::int32_t>(stride_u32);
        } else {
            default_stride = static_cast<std::int32_t>(coded_w);
        }

        // Lee `MF_MT_MINIMUM_DISPLAY_APERTURE` (o `MF_MT_GEOMETRIC_APERTURE`) para obtener
        // la resolucion visible real (ej. 1920x1080 dentro de un buffer codificado 1920x1088).
        MFVideoArea area{};
        UINT32 blob_len = 0;
        HRESULT hr_ap = mt->GetBlob(kMfMtMinimumDisplayAperture,
                                    reinterpret_cast<UINT8*>(&area),
                                    sizeof(area),
                                    &blob_len);
        if (FAILED(hr_ap) || blob_len < sizeof(area)) {
            hr_ap = mt->GetBlob(kMfMtGeometricAperture,
                                reinterpret_cast<UINT8*>(&area),
                                sizeof(area),
                                &blob_len);
        }
        if (SUCCEEDED(hr_ap) && blob_len >= sizeof(area) &&
            area.Area.cx >= 16 && area.Area.cy >= 16 &&
            area.OffsetX.value >= 0 && area.OffsetY.value >= 0) {
            crop_x = static_cast<std::uint32_t>(area.OffsetX.value);
            crop_y = static_cast<std::uint32_t>(area.OffsetY.value);
            display_w = static_cast<std::uint32_t>(area.Area.cx);
            display_h = static_cast<std::uint32_t>(area.Area.cy);
            if (crop_x + display_w > coded_w) {
                crop_x = 0;
                display_w = coded_w;
            }
            if (crop_y + display_h > coded_h) {
                crop_y = 0;
                display_h = coded_h;
            }
        } else {
            crop_x = 0;
            crop_y = 0;
            display_w = coded_w;
            display_h = coded_h;
        }
    }

    bool configure_output_nv12() {
        for (DWORD idx = 0; idx < 32; ++idx) {
            IMFMediaType* out_mt = nullptr;
            const HRESULT hr = mft->GetOutputAvailableType(0, idx, &out_mt);
            if (hr == MF_E_NO_MORE_TYPES || FAILED(hr) || out_mt == nullptr) {
                break;
            }
            GUID subtype{};
            const bool is_nv12 =
                SUCCEEDED(out_mt->GetGUID(kMfMtSubtype, &subtype)) &&
                std::memcmp(&subtype, &kMfVideoFormatNv12, sizeof(GUID)) == 0;
            if (is_nv12) {
                const HRESULT set_hr = mft->SetOutputType(0, out_mt, 0);
                if (SUCCEEDED(set_hr)) {
                    // Leemos el tipo real activo tras `SetOutputType` porque el MFT puede rellenar
                    // la apertura visible y el stride definitivo al aceptar NV12.
                    IMFMediaType* cur_mt = nullptr;
                    if (SUCCEEDED(mft->GetOutputCurrentType(0, &cur_mt)) && cur_mt != nullptr) {
                        update_output_geometry(cur_mt);
                        cur_mt->Release();
                    } else {
                        update_output_geometry(out_mt);
                    }
                    out_mt->Release();
                    return true;
                }
            }
            out_mt->Release();
        }
        return false;
    }

    bool create_mft(std::uint32_t max_w, std::uint32_t max_h) {
        api->ensure_thread_com();
        const GUID primary_subtype = (codec_type == kCodecHevc) ? kMfVideoFormatHevc : kMfVideoFormatH264;

        // 1) Para H.264, instanciar directamente el decodificador nativo de Microsoft (`msmpeg2vdec.dll`).
        if (codec_type != kCodecHevc) {
            IMFTransform* direct = nullptr;
            const HRESULT hr = api->pCoCreateInstance(
                kClsidMsH264DecoderMft,
                nullptr,
                CLSCTX_INPROC_SERVER,
                __uuidof(IMFTransform),
                reinterpret_cast<void**>(&direct));
            if (SUCCEEDED(hr) && direct != nullptr) {
                mft = direct;
            }
        }

        // 2) Para HEVC o si CoCreateInstance fallo, enumerar MFTs sincronos con `MFTEnumEx`.
        if (mft == nullptr && api->pMFTEnumEx != nullptr) {
            const GUID candidates[2] = {
                primary_subtype,
                (codec_type == kCodecHevc) ? kMfVideoFormatHevs : kMfVideoFormatH264
            };
            const int num_candidates = (codec_type == kCodecHevc) ? 2 : 1;
            for (int c = 0; c < num_candidates && mft == nullptr; ++c) {
                MFT_REGISTER_TYPE_INFO in_info{kMfMediaTypeVideo, candidates[c]};
                MFT_REGISTER_TYPE_INFO out_info{kMfMediaTypeVideo, kMfVideoFormatNv12};
                IMFActivate** activates = nullptr;
                UINT32 count = 0;
                const UINT32 flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER;
                const HRESULT hr = api->pMFTEnumEx(
                    kMftCategoryVideoDecoder, flags, &in_info, &out_info, &activates, &count);
                if (SUCCEEDED(hr) && activates != nullptr) {
                    for (UINT32 i = 0; i < count; ++i) {
                        if (mft == nullptr && activates[i] != nullptr) {
                            IMFTransform* candidate = nullptr;
                            if (SUCCEEDED(activates[i]->ActivateObject(
                                    __uuidof(IMFTransform), reinterpret_cast<void**>(&candidate))) &&
                                candidate != nullptr) {
                                mft = candidate;
                            }
                        }
                        if (activates[i] != nullptr) {
                            activates[i]->Release();
                        }
                    }
                    api->pCoTaskMemFree(activates);
                }
            }
        }

        if (mft == nullptr) {
            return false;
        }

        // Activa baja latencia (`CODECAPI_AVLowLatencyMode`) antes de fijar tipos para que
        // `CMSH264DecoderMFT` entregue cuadros tras 1-4 Access Units en vez de acumular ~38.
        IMFAttributes* mft_attrs = nullptr;
        if (SUCCEEDED(mft->GetAttributes(&mft_attrs)) && mft_attrs != nullptr) {
            (void)mft_attrs->SetUINT32(kCodecApiAvLowLatencyMode, TRUE);
            mft_attrs->Release();
        }

        const std::uint32_t init_w = (max_w >= 16) ? max_w : 1920u;
        const std::uint32_t init_h = (max_h >= 16) ? max_h : 1080u;
        coded_w = init_w;
        coded_h = init_h;
        display_w = init_w;
        display_h = init_h;
        default_stride = static_cast<std::int32_t>(init_w);

        if (!configure_input_type(primary_subtype, init_w, init_h)) {
            if (codec_type == kCodecHevc) {
                if (!configure_input_type(kMfVideoFormatHevs, init_w, init_h)) {
                    return false;
                }
            } else {
                return false;
            }
        }
        // En algunos MFT de Windows el tipo de salida solo queda listo tras el primer SPS,
        // asi que intentamos configurarlo aqui y tambien al recibir MF_E_TRANSFORM_STREAM_CHANGE.
        (void)configure_output_nv12();
        (void)mft->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
        (void)mft->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        return true;
    }

    void reset() {
        output_queue.clear();
        if (mft == nullptr) {
            return;
        }
        api->ensure_thread_com();
        (void)mft->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        (void)mft->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        drained = false;
        synthetic_sample_idx = 0;
    }

    /// Extrae el cuadro NV12 del `IMFSample` y lo compacta en `nv12_out` (`stride == width`),
    /// usando `coded_h` para localizar el plano UV y `display_w x display_h` para el recorte.
    bool extract_nv12_compact(IMFSample* sample,
                              std::uint8_t* nv12_out,
                              std::size_t nv12_capacity,
                              std::uint32_t* out_width,
                              std::uint32_t* out_height,
                              std::uint32_t* out_stride,
                              std::size_t* out_written_bytes) {
        if (sample == nullptr || nv12_out == nullptr) {
            return false;
        }
        IMFMediaBuffer* buf = nullptr;
        if (FAILED(sample->ConvertToContiguousBuffer(&buf)) || buf == nullptr) {
            return false;
        }

        BYTE* src_ptr = nullptr;
        LONG src_pitch = 0;
        DWORD cur_len = 0;
        IMF2DBuffer* buf2d = nullptr;
        bool locked_2d = false;
        bool locked_1d = false;

        if (SUCCEEDED(buf->QueryInterface(__uuidof(IMF2DBuffer), reinterpret_cast<void**>(&buf2d))) &&
            buf2d != nullptr) {
            if (SUCCEEDED(buf2d->Lock2D(&src_ptr, &src_pitch)) && src_ptr != nullptr) {
                locked_2d = true;
                DWORD len2d = 0;
                if (SUCCEEDED(buf2d->GetContiguousLength(&len2d))) {
                    cur_len = len2d;
                }
            }
        }
        if (!locked_2d) {
            if (buf2d != nullptr) {
                buf2d->Release();
                buf2d = nullptr;
            }
            DWORD max_len = 0;
            if (SUCCEEDED(buf->Lock(&src_ptr, &max_len, &cur_len)) && src_ptr != nullptr) {
                locked_1d = true;
                src_pitch = (default_stride != 0) ? default_stride : static_cast<LONG>(coded_w);
            }
        }

        bool ok = false;
        if ((locked_2d || locked_1d) && src_ptr != nullptr) {
            const std::size_t abs_stride = static_cast<std::size_t>(src_pitch >= 0 ? src_pitch : -src_pitch);
            const std::uint32_t dst_w = (display_w >= 16 ? display_w : coded_w) & ~1u;
            const std::uint32_t dst_h = (display_h >= 16 ? display_h : coded_h) & ~1u;
            const std::uint32_t cx = crop_x & ~1u;
            const std::uint32_t cy = crop_y & ~1u;
            const std::size_t y_plane_dst = static_cast<std::size_t>(dst_w) * static_cast<std::size_t>(dst_h);
            const std::size_t uv_plane_dst = static_cast<std::size_t>(dst_w) * static_cast<std::size_t>(dst_h / 2u);
            const std::size_t total_dst = y_plane_dst + uv_plane_dst;

            if (abs_stride >= dst_w + cx && dst_w >= 16 && dst_h >= 16 && total_dst <= nv12_capacity) {
                // Determina la altura codificada efectiva del plano Y antes del plano UV.
                std::size_t uv_plane_rows = static_cast<std::size_t>(coded_h);
                if (cur_len > 0) {
                    const std::size_t min_uv_end = (uv_plane_rows + (dst_h / 2u)) * abs_stride;
                    if (min_uv_end > static_cast<std::size_t>(cur_len)) {
                        // Respaldo si el MFT reporto buffer ajustado a `dst_h` sin padding de 8 lineas.
                        uv_plane_rows = static_cast<std::size_t>(dst_h);
                    }
                }
                const bool within_buf =
                    (cur_len == 0) ||
                    ((uv_plane_rows + (cy / 2u) + (dst_h / 2u)) * abs_stride <= static_cast<std::size_t>(cur_len));

                if (within_buf && src_pitch > 0) {
                    // Copia el plano Y recortado a `(cx, cy, dst_w, dst_h)`.
                    std::uint8_t* dst_y = nv12_out;
                    for (std::uint32_t row = 0; row < dst_h; ++row) {
                        const BYTE* src_row = src_ptr + (static_cast<std::size_t>(cy + row) * abs_stride) + cx;
                        std::memcpy(dst_y + static_cast<std::size_t>(row) * dst_w, src_row, dst_w);
                    }
                    // Copia el plano UV intercalado partiendo exactamente tras `uv_plane_rows` filas de Y.
                    std::uint8_t* dst_uv = nv12_out + y_plane_dst;
                    const BYTE* src_uv_base = src_ptr + uv_plane_rows * abs_stride;
                    const std::uint32_t uv_h = dst_h / 2u;
                    for (std::uint32_t row = 0; row < uv_h; ++row) {
                        const BYTE* src_row = src_uv_base + (static_cast<std::size_t>((cy / 2u) + row) * abs_stride) + cx;
                        std::memcpy(dst_uv + static_cast<std::size_t>(row) * dst_w, src_row, dst_w);
                    }

                    if (out_width != nullptr) *out_width = dst_w;
                    if (out_height != nullptr) *out_height = dst_h;
                    if (out_stride != nullptr) *out_stride = dst_w;
                    if (out_written_bytes != nullptr) *out_written_bytes = total_dst;
                    ok = true;
                }
            }
        }

        if (locked_2d && buf2d != nullptr) {
            (void)buf2d->Unlock2D();
        }
        if (buf2d != nullptr) {
            buf2d->Release();
        }
        if (locked_1d) {
            (void)buf->Unlock();
        }
        buf->Release();
        return ok;
    }

    /// Entrega el primer cuadro disponible de `output_queue` al buffer destino del llamador.
    std::int32_t pop_queued_frame(std::uint8_t* nv12_out,
                                  std::size_t nv12_capacity,
                                  std::uint32_t* out_width,
                                  std::uint32_t* out_height,
                                  std::uint32_t* out_stride,
                                  std::size_t* out_written_bytes) {
        if (output_queue.empty() || nv12_out == nullptr) {
            return 0;
        }
        CachedNv12Frame front = std::move(output_queue.front());
        output_queue.pop_front();
        if (front.nv12.empty() || front.nv12.size() > nv12_capacity) {
            return 0;
        }
        std::memcpy(nv12_out, front.nv12.data(), front.nv12.size());
        if (out_width != nullptr) *out_width = front.width;
        if (out_height != nullptr) *out_height = front.height;
        if (out_stride != nullptr) *out_stride = front.stride;
        if (out_written_bytes != nullptr) *out_written_bytes = front.nv12.size();
        return 1;
    }

    /// Drena todos los cuadros NV12 listos en `IMFTransform::ProcessOutput` hasta recibir
    /// `MF_E_TRANSFORM_NEED_MORE_INPUT`, renegociando el formato en `MF_E_TRANSFORM_STREAM_CHANGE`.
    /// Cada cuadro decodificado se encola en `output_queue` en estricto orden FIFO.
    void drain_available_outputs() {
        for (int iter = 0; iter < 32; ++iter) {
            if (output_queue.size() >= kMaxQueuedFrames) {
                break;
            }
            MFT_OUTPUT_STREAM_INFO stream_info{};
            const HRESULT hr_info = mft->GetOutputStreamInfo(0, &stream_info);
            if (FAILED(hr_info)) {
                break;
            }
            const bool mft_provides =
                (stream_info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES)) != 0;

            IMFSample* allocated_sample = nullptr;
            if (!mft_provides) {
                if (FAILED(api->pMFCreateSample(&allocated_sample)) || allocated_sample == nullptr) {
                    break;
                }
                const DWORD buf_sz = std::max<DWORD>(stream_info.cbSize, coded_w * coded_h * 2u);
                IMFMediaBuffer* mem_buf = nullptr;
                if (FAILED(api->pMFCreateMemoryBuffer(buf_sz, &mem_buf)) || mem_buf == nullptr) {
                    allocated_sample->Release();
                    break;
                }
                (void)allocated_sample->AddBuffer(mem_buf);
                mem_buf->Release();
            }

            MFT_OUTPUT_DATA_BUFFER out_data{};
            out_data.dwStreamID = 0;
            out_data.pSample = allocated_sample;
            out_data.dwStatus = 0;
            out_data.pEvents = nullptr;

            DWORD status = 0;
            const HRESULT hr = mft->ProcessOutput(0, 1, &out_data, &status);
            if (out_data.pEvents != nullptr) {
                out_data.pEvents->Release();
                out_data.pEvents = nullptr;
            }

            if (hr == MF_E_TRANSFORM_STREAM_CHANGE) {
                // El MFT actualizo dimensiones/apertura tras parsear SPS/PPS: renegociamos NV12 y seguimos drenando.
                if (out_data.pSample != nullptr) {
                    out_data.pSample->Release();
                } else if (allocated_sample != nullptr) {
                    allocated_sample->Release();
                }
                if (!configure_output_nv12()) {
                    break;
                }
                continue;
            }

            if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT) {
                if (out_data.pSample != nullptr) {
                    out_data.pSample->Release();
                } else if (allocated_sample != nullptr) {
                    allocated_sample->Release();
                }
                break;
            }

            if (SUCCEEDED(hr) && out_data.pSample != nullptr) {
                const std::uint32_t est_w = std::max<std::uint32_t>(display_w, coded_w);
                const std::uint32_t est_h = std::max<std::uint32_t>(display_h, coded_h);
                const std::size_t cap = std::max<std::size_t>(static_cast<std::size_t>(est_w) * est_h * 2u, 65536u);
                CachedNv12Frame frame{};
                frame.nv12.resize(cap);
                std::size_t written = 0;
                const bool copied = extract_nv12_compact(
                    out_data.pSample,
                    frame.nv12.data(),
                    frame.nv12.size(),
                    &frame.width,
                    &frame.height,
                    &frame.stride,
                    &written);
                out_data.pSample->Release();
                if (copied && written > 0) {
                    frame.nv12.resize(written);
                    output_queue.push_back(std::move(frame));
                    continue;
                }
                break;
            }

            if (out_data.pSample != nullptr) {
                out_data.pSample->Release();
            } else if (allocated_sample != nullptr) {
                allocated_sample->Release();
            }
            break;
        }
    }

    std::int32_t decode(const std::uint8_t* au_ptr,
                        std::size_t au_size,
                        std::uint64_t pts,
                        std::uint8_t* nv12_out,
                        std::size_t nv12_capacity,
                        std::uint32_t* out_width,
                        std::uint32_t* out_height,
                        std::uint32_t* out_stride,
                        std::size_t* out_written_bytes) {
        if (mft == nullptr) {
            return -1;
        }
        api->ensure_thread_com();

        if (au_ptr == nullptr || au_size == 0) {
            // Modo flush: primero entregamos cualquier cuadro ya drenado en la FIFO interna;
            // cuando se vacia, pedimos `MFT_MESSAGE_COMMAND_DRAIN` para vaciar los B-frames restantes.
            if (!output_queue.empty()) {
                return pop_queued_frame(nv12_out, nv12_capacity, out_width, out_height, out_stride, out_written_bytes);
            }
            if (!drained) {
                (void)mft->ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
                drained = true;
            }
            drain_available_outputs();
            return pop_queued_frame(nv12_out, nv12_capacity, out_width, out_height, out_stride, out_written_bytes);
        }

        if (drained) {
            reset();
        }

        IMFSample* in_sample = nullptr;
        if (FAILED(api->pMFCreateSample(&in_sample)) || in_sample == nullptr) {
            return -10;
        }
        IMFMediaBuffer* in_buf = nullptr;
        if (FAILED(api->pMFCreateMemoryBuffer(static_cast<DWORD>(au_size), &in_buf)) || in_buf == nullptr) {
            in_sample->Release();
            return -11;
        }
        BYTE* dst = nullptr;
        if (SUCCEEDED(in_buf->Lock(&dst, nullptr, nullptr)) && dst != nullptr) {
            std::memcpy(dst, au_ptr, au_size);
            (void)in_buf->Unlock();
            (void)in_buf->SetCurrentLength(static_cast<DWORD>(au_size));
        }
        (void)in_sample->AddBuffer(in_buf);
        in_buf->Release();

        // Convierte PTS (90 kHz tipico en PS5) a unidades de 100 ns.
        // En `libSceVideodec2`, `SCE_VIDEODEC2_NO_PTS` puede llegar como `0`, `0xFFFFFFFF`
        // (truncado a 32 bits) o `u64::MAX`: en todos esos casos usamos reloj monotono a 30 fps
        // para evitar timestamps repetidos que bloquean el reordenamiento interno del MFT.
        const bool has_valid_pts =
            (pts > 0) && (pts != 0xFFFFFFFFULL) && (pts != 0xFFFFFFFFFFFFFFFFULL);
        const LONGLONG sample_time_100ns = has_valid_pts
            ? static_cast<LONGLONG>((pts * 1000ULL) / 9ULL)
            : static_cast<LONGLONG>(synthetic_sample_idx * 333333LL);
        ++synthetic_sample_idx;
        (void)in_sample->SetSampleTime(sample_time_100ns);
        (void)in_sample->SetSampleDuration(333333LL);

        // Drenaje completo ante `MF_E_NOTACCEPTING`: vacia la cola interna del MFT hacia `output_queue`
        // y reintenta `ProcessInput` para no descartar ningun Access Unit del bitstream.
        HRESULT hr_in = mft->ProcessInput(0, in_sample, 0);
        for (int retry = 0; retry < 2 && hr_in == MF_E_NOTACCEPTING; ++retry) {
            drain_available_outputs();
            hr_in = mft->ProcessInput(0, in_sample, 0);
        }
        in_sample->Release();

        // Extrae inmediatamente cualquier cuadro producido por este Access Unit.
        if (SUCCEEDED(hr_in) || hr_in == MF_E_NOTACCEPTING) {
            drain_available_outputs();
        }
        return pop_queued_frame(nv12_out, nv12_capacity, out_width, out_height, out_stride, out_written_bytes);
    }
};

} // namespace

MftVideoDecoderManager::~MftVideoDecoderManager() {
    shutdown();
}

bool MftVideoDecoderManager::ensure_initialized() {
    std::lock_guard<std::mutex> lock(init_mutex_);
    if (initialized_) {
        return true;
    }
    if (init_failed_) {
        return false;
    }

    auto* impl = new Impl{};
    impl->ole32 = LoadLibraryW(L"ole32.dll");
    impl->mfplat = LoadLibraryW(L"mfplat.dll");
    if (impl->ole32 == nullptr || impl->mfplat == nullptr) {
        if (impl->mfplat != nullptr) FreeLibrary(impl->mfplat);
        if (impl->ole32 != nullptr) FreeLibrary(impl->ole32);
        delete impl;
        init_failed_ = true;
        return false;
    }

    impl->pCoInitializeEx = reinterpret_cast<FnCoInitializeEx>(GetProcAddress(impl->ole32, "CoInitializeEx"));
    impl->pCoUninitialize = reinterpret_cast<FnCoUninitialize>(GetProcAddress(impl->ole32, "CoUninitialize"));
    impl->pCoCreateInstance = reinterpret_cast<FnCoCreateInstance>(GetProcAddress(impl->ole32, "CoCreateInstance"));
    impl->pCoTaskMemFree = reinterpret_cast<FnCoTaskMemFree>(GetProcAddress(impl->ole32, "CoTaskMemFree"));

    impl->pMFStartup = reinterpret_cast<FnMFStartup>(GetProcAddress(impl->mfplat, "MFStartup"));
    impl->pMFShutdown = reinterpret_cast<FnMFShutdown>(GetProcAddress(impl->mfplat, "MFShutdown"));
    impl->pMFCreateMediaType = reinterpret_cast<FnMFCreateMediaType>(GetProcAddress(impl->mfplat, "MFCreateMediaType"));
    impl->pMFCreateSample = reinterpret_cast<FnMFCreateSample>(GetProcAddress(impl->mfplat, "MFCreateSample"));
    impl->pMFCreateMemoryBuffer =
        reinterpret_cast<FnMFCreateMemoryBuffer>(GetProcAddress(impl->mfplat, "MFCreateMemoryBuffer"));
    impl->pMFTEnumEx = reinterpret_cast<FnMFTEnumEx>(GetProcAddress(impl->mfplat, "MFTEnumEx"));

    if (impl->pCoInitializeEx == nullptr || impl->pCoCreateInstance == nullptr ||
        impl->pCoTaskMemFree == nullptr || impl->pMFStartup == nullptr ||
        impl->pMFShutdown == nullptr || impl->pMFCreateMediaType == nullptr ||
        impl->pMFCreateSample == nullptr || impl->pMFCreateMemoryBuffer == nullptr) {
        FreeLibrary(impl->mfplat);
        FreeLibrary(impl->ole32);
        delete impl;
        init_failed_ = true;
        return false;
    }

    impl->ensure_thread_com();
    const HRESULT hr = impl->pMFStartup(MF_VERSION, MFSTARTUP_LITE);
    if (FAILED(hr)) {
        FreeLibrary(impl->mfplat);
        FreeLibrary(impl->ole32);
        delete impl;
        init_failed_ = true;
        return false;
    }
    impl->mf_started = true;
    impl_ = impl;
    initialized_ = true;
    return true;
}

void MftVideoDecoderManager::shutdown() noexcept {
    std::lock_guard<std::mutex> lock(init_mutex_);
    if (impl_ != nullptr) {
        if (impl_->mf_started && impl_->pMFShutdown != nullptr) {
            (void)impl_->pMFShutdown();
            impl_->mf_started = false;
        }
        if (impl_->mfplat != nullptr) {
            FreeLibrary(impl_->mfplat);
        }
        if (impl_->ole32 != nullptr) {
            FreeLibrary(impl_->ole32);
        }
        delete impl_;
        impl_ = nullptr;
    }
    initialized_ = false;
}

void* MftVideoDecoderManager::ffi_create(std::uint32_t codec_type,
                                         std::uint32_t max_width,
                                         std::uint32_t max_height,
                                         void* user_ctx) {
    auto* mgr = static_cast<MftVideoDecoderManager*>(user_ctx);
    if (mgr == nullptr || !mgr->ensure_initialized() || mgr->impl_ == nullptr) {
        return nullptr;
    }
    auto* inst = new MftDecoderInstance{};
    inst->api = mgr->impl_;
    inst->codec_type = codec_type;
    if (!inst->create_mft(max_width, max_height)) {
        delete inst;
        return nullptr;
    }
    return inst;
}

void MftVideoDecoderManager::ffi_destroy(void* instance, void* /*user_ctx*/) {
    auto* inst = static_cast<MftDecoderInstance*>(instance);
    delete inst;
}

void MftVideoDecoderManager::ffi_reset(void* instance, void* /*user_ctx*/) {
    auto* inst = static_cast<MftDecoderInstance*>(instance);
    if (inst != nullptr) {
        inst->reset();
    }
}

std::int32_t MftVideoDecoderManager::ffi_decode(void* instance,
                                                const std::uint8_t* au_ptr,
                                                std::size_t au_size,
                                                std::uint64_t pts,
                                                std::uint8_t* nv12_out,
                                                std::size_t nv12_capacity,
                                                std::uint32_t* out_width,
                                                std::uint32_t* out_height,
                                                std::uint32_t* out_stride,
                                                std::size_t* out_written_bytes,
                                                void* /*user_ctx*/) {
    auto* inst = static_cast<MftDecoderInstance*>(instance);
    if (inst == nullptr) {
        return -1;
    }
    return inst->decode(
        au_ptr, au_size, pts, nv12_out, nv12_capacity, out_width, out_height, out_stride, out_written_bytes);
}

} // namespace yotei::media
