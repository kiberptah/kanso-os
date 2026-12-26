// GPU capture, low-latency H.264 and one-second segments. The raw-video
// diagnostic mode in capture.c remains independent of this path.
#define _GNU_SOURCE
#include "video.h"
#include "transfer.h"
#include "linux-dmabuf-v1.h"
#include <dirent.h>
#include <dlfcn.h>
#include <sys/stat.h>
#include <epoxy/egl.h>
#include <epoxy/gl.h>
#include <err.h>
#include <fcntl.h>
#include <ffnvcodec/nvEncodeAPI.h>
#include <gbm.h>
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/opt.h>
#include <libswscale/swscale.h>
#include <string.h>
#include <unistd.h>
#include <xf86drm.h>
#include <drm_fourcc.h>
#include <amdgpu.h>
#include <amdgpu_drm.h>
#include <libavutil/hwcontext_vaapi.h>
#include <va/va_drmcommon.h>
#include <va/va_vpp.h>

static int width, height, rate, fd = -1;
static struct gbm_device *gbm;
static struct capture_slot {
    struct gbm_bo *bo;
    EGLImageKHR image;
    GLuint input;
    struct wl_buffer *buffer;
    int64_t tick;
} slots[TRANSFER_SLOTS];
static unsigned next, oldest, queued;
static bool staged;
static char encoder_node[128];
static void choose_device(dev_t source_device, bool server_has_dma);
static void consume(bool wait);

struct wl_buffer *video_current_buffer(void) {
    return slots[next].buffer;
}
static EGLDisplay display;
static EGLContext context;
static GLuint output, source_fb, target_fb;
static dev_t device;
static NV_ENCODE_API_FUNCTION_LIST api;
static void *encoder;
static NV_ENC_REGISTERED_PTR registered;
static NV_ENC_OUTPUT_PTR bitstream;
static AVFormatContext *mux;
static AVCodecContext *codec;
static AVFrame *frame;
static SwsContext *scale;
static AVBufferRef *va;
static bool attempted, prepared, region;

static bool nv_init(void) {
    void *lib = dlopen("libnvidia-encode.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!lib) return false;
    NVENCSTATUS (*init)(NV_ENCODE_API_FUNCTION_LIST *) = dlsym(lib, "NvEncodeAPICreateInstance");
    api.version = NV_ENCODE_API_FUNCTION_LIST_VER;
    if (!init || init(&api)) return false;
    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS open = {.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER,
                                                 .deviceType = NV_ENC_DEVICE_TYPE_OPENGL,
                                                 .apiVersion = NVENCAPI_VERSION};
    if (api.nvEncOpenEncodeSessionEx(&open, &encoder)) return false;
    NV_ENC_PRESET_CONFIG preset = {.version = NV_ENC_PRESET_CONFIG_VER};
    preset.presetCfg.version = NV_ENC_CONFIG_VER;
    if (api.nvEncGetEncodePresetConfigEx(encoder, NV_ENC_CODEC_H264_GUID, NV_ENC_PRESET_P1_GUID,
                                         NV_ENC_TUNING_INFO_LOW_LATENCY, &preset))
        return false;
    NV_ENC_CONFIG *cfg = &preset.presetCfg;
    cfg->gopLength = NVENC_INFINITE_GOPLENGTH;
    cfg->frameIntervalP = 1;
    cfg->rcParams.rateControlMode = NV_ENC_PARAMS_RC_VBR;
    cfg->rcParams.averageBitRate = width >= 1920 ? 12000000 : 6000000;
    cfg->rcParams.maxBitRate = 18000000;
    cfg->rcParams.vbvBufferSize = 24000000;
    cfg->rcParams.targetQuality = 21;
    cfg->rcParams.enableLookahead = 0;
    cfg->rcParams.multiPass = NV_ENC_MULTI_PASS_DISABLED;
    cfg->rcParams.enableAQ = cfg->rcParams.enableTemporalAQ = 0;
    cfg->encodeCodecConfig.h264Config.repeatSPSPPS = 1;
    NV_ENC_CONFIG_H264_VUI_PARAMETERS *vui = &cfg->encodeCodecConfig.h264Config.h264VUIParameters;
    vui->videoSignalTypePresentFlag = vui->colourDescriptionPresentFlag = 1;
    vui->colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
    vui->transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
    vui->colourMatrix = NV_ENC_VUI_MATRIX_COEFFS_BT709;
    NV_ENC_INITIALIZE_PARAMS params = {.version = NV_ENC_INITIALIZE_PARAMS_VER,
                                       .encodeGUID = NV_ENC_CODEC_H264_GUID,
                                       .presetGUID = NV_ENC_PRESET_P1_GUID,
                                       .tuningInfo = NV_ENC_TUNING_INFO_LOW_LATENCY,
                                       .encodeWidth = width,
                                       .encodeHeight = height,
                                       .darWidth = width,
                                       .darHeight = height,
                                       .frameRateNum = rate,
                                       .frameRateDen = 1,
                                       .enablePTD = 1,
                                       .encodeConfig = cfg};
    if (api.nvEncInitializeEncoder(encoder, &params)) return false;
    NV_ENC_INPUT_RESOURCE_OPENGL_TEX tex = {output, GL_TEXTURE_2D};
    NV_ENC_REGISTER_RESOURCE reg = {.version = NV_ENC_REGISTER_RESOURCE_VER,
                                    .resourceType = NV_ENC_INPUT_RESOURCE_TYPE_OPENGL_TEX,
                                    .width = width,
                                    .height = height,
                                    .pitch = width * 4,
                                    .resourceToRegister = &tex,
                                    .bufferFormat = NV_ENC_BUFFER_FORMAT_ABGR};
    if (api.nvEncRegisterResource(encoder, &reg)) return false;
    registered = reg.registeredResource;
    NV_ENC_CREATE_BITSTREAM_BUFFER buf = {.version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER};
    if (api.nvEncCreateBitstreamBuffer(encoder, &buf)) return false;
    bitstream = buf.bitstreamBuffer;
    return true;
}

static bool start_codec(const char *name, const char *node);
static VADisplay va_display;
static VAConfigID config = VA_INVALID_ID;
static VAContextID vpp = VA_INVALID_ID;
static VASurfaceID source = VA_INVALID_SURFACE;
static AVFrame *converted;

static bool va_init(const char *node) {
    if (!start_codec("h264_vaapi", node)) return false;
    AVHWDeviceContext *hw = (AVHWDeviceContext *)va->data;
    va_display = ((AVVAAPIDeviceContext *)hw->hwctx)->display;
    return !vaCreateConfig(va_display, VAProfileNone, VAEntrypointVideoProc, NULL, 0, &config) &&
           !vaCreateContext(va_display, config, width, height, VA_PROGRESSIVE, NULL, 0, &vpp);
}

static bool va_import(int dma, int w, int h, uint32_t format, uint64_t modifier, int offset,
                      int stride) {
    off_t size = lseek(dma, 0, SEEK_END);
    if (size <= 0 || size > UINT32_MAX) return false;
    VADRMPRIMESurfaceDescriptor desc = {
        .fourcc = format == DRM_FORMAT_ARGB8888 ? VA_FOURCC_BGRA : VA_FOURCC_BGRX,
        .width = w,
        .height = h,
        .num_objects = 1,
        .num_layers = 1,
        .objects = {{.fd = dma, .size = size, .drm_format_modifier = modifier}},
        .layers = {{.drm_format = format, .num_planes = 1, .offset = {offset}, .pitch = {stride}}}};
    VASurfaceAttrib attrs[] = {{.type = VASurfaceAttribMemoryType,
                                .flags = VA_SURFACE_ATTRIB_SETTABLE,
                                .value = {.type = VAGenericValueTypeInteger,
                                          .value.i = VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2}},
                               {.type = VASurfaceAttribExternalBufferDescriptor,
                                .flags = VA_SURFACE_ATTRIB_SETTABLE,
                                .value = {.type = VAGenericValueTypePointer, .value.p = &desc}}};
    return !vaCreateSurfaces(va_display, VA_RT_FORMAT_RGB32, w, h, &source, 1, attrs, 2);
}

static bool va_convert(int x, int y, int w, int h) {
    AVFrame *out = av_frame_alloc();
    if (!out || av_hwframe_get_buffer(codec->hw_frames_ctx, out, 0) < 0) {
        av_frame_free(&out);
        return false;
    }
    VASurfaceID dst = (uintptr_t)out->data[3];
    VARectangle rect = {x, y, w, h};
    VAProcPipelineParameterBuffer params = {.surface = source,
                                            .output_region = &rect,
                                            .output_background_color = 0xff000000,
                                            .output_color_standard = VAProcColorStandardBT709};
    VABufferID buf = VA_INVALID_ID;
    bool ok = false;
    if (!vaCreateBuffer(va_display, vpp, VAProcPipelineParameterBufferType, sizeof(params), 1, &params,
                        &buf) &&
        !vaBeginPicture(va_display, vpp, dst)) {
        VAStatus rc = vaRenderPicture(va_display, vpp, &buf, 1);
        ok = !vaEndPicture(va_display, vpp) && !rc && !vaSyncSurface(va_display, dst);
    }
    if (buf != VA_INVALID_ID) vaDestroyBuffer(va_display, buf);
    if (!ok) {
        warnx("VAAPI processing unsupported");
        av_frame_free(&out);
        return false;
    }
    av_frame_free(&converted);
    converted = out;
    return true;
}

static bool gpu_init(dev_t dev) {
    drmDevicePtr drm = NULL;
    if (drmGetDeviceFromDevId(dev, 0, &drm)) return false;
    if (drm->available_nodes & (1 << DRM_NODE_RENDER)) {
        fd = open(drm->nodes[DRM_NODE_RENDER], O_RDWR | O_CLOEXEC);
        if (!staged) snprintf(encoder_node, sizeof(encoder_node), "%s", drm->nodes[DRM_NODE_RENDER]);
    }
    bool nvidia =
        drm->bustype == DRM_BUS_PCI && drm->deviceinfo.pci && drm->deviceinfo.pci->vendor_id == 0x10de;
    bool use_va = !region && fd >= 0 && !nvidia && !staged && va_init(drm->nodes[DRM_NODE_RENDER]);
    drmFreeDevice(&drm);
    if (staged && !nvidia) return false;
    if (fd < 0 || !(gbm = gbm_create_device(fd))) return false;
    if (!nvidia && !region) {
        if (!use_va) warnx("no VA VPP support");
        return use_va;
    }
    display = eglGetPlatformDisplayEXT(EGL_PLATFORM_GBM_KHR, gbm, NULL);
    if (!display || !eglInitialize(display, NULL, NULL) || !eglBindAPI(EGL_OPENGL_API) ||
        !epoxy_has_egl_extension(display, "EGL_EXT_image_dma_buf_import_modifiers"))
        return false;
    context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, NULL);
    if (!context || !eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context)) return false;
    if (staged) return transfer_init(width, height);
    glGenTextures(1, &output);
    glBindTexture(GL_TEXTURE_2D, output);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, width, height);
    glGenFramebuffers(1, &target_fb);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, target_fb);
    glFramebufferTexture2D(GL_DRAW_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, output, 0);
    glGenFramebuffers(1, &source_fb);
    if (glCheckFramebufferStatus(GL_DRAW_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE || glGetError())
        return false;
    return region || nv_init();
}

void video_release_buffer(void) {
    if (source != VA_INVALID_SURFACE) {
        vaDestroySurfaces(va_display, &source, 1);
        source = VA_INVALID_SURFACE;
    }
    while (queued) consume(true);
    for (unsigned i = 0; i < TRANSFER_SLOTS; i++) {
        struct capture_slot *s = &slots[i];
        if (s->buffer) wl_buffer_destroy(s->buffer);
        if (s->input) glDeleteTextures(1, &s->input);
        if (s->image) eglDestroyImageKHR(display, s->image);
        if (s->bo) gbm_bo_destroy(s->bo);
        *s = (struct capture_slot){0};
    }
    next = oldest = 0;
}

struct buffer_result {
    struct wl_buffer *buffer;
};
static void created(void *data, struct zwp_linux_buffer_params_v1 *p, struct wl_buffer *buffer) {
    ((struct buffer_result *)data)->buffer = buffer;
}
static void rejected(void *data, struct zwp_linux_buffer_params_v1 *p) {}
static const struct zwp_linux_buffer_params_v1_listener listener = {created, rejected};

static bool allocate_slot(struct capture_slot *slot, struct connection *s, const struct dma_caps *caps,
                          int w, int h) {
    const uint64_t *mods = caps->modifiers;
    unsigned count = caps->count;
    // Prefer a portable layout over vendor compression metadata planes.
    if (va && !staged && !region)
        for (unsigned i = 0; i < count; i++) {
            if (mods[i] == DRM_FORMAT_MOD_LINEAR) {
                mods += i;
                count = 1;
                break;
            }
        }
    struct gbm_bo *bo =
        gbm_bo_create_with_modifiers2(gbm, w, h, caps->format, mods, count, GBM_BO_USE_RENDERING);
    slot->bo = bo;
    if (!bo || gbm_bo_get_plane_count(bo) != 1) {
        warnx("no single plane modifier");
        return false;
    }
    int dma = gbm_bo_get_fd(bo);
    if (dma < 0) return false;
    uint64_t mod = gbm_bo_get_modifier(bo);
    int stride = gbm_bo_get_stride(bo), offset = gbm_bo_get_offset(bo, 0);
    if (va && !staged && !region) {
        if (!va_import(dma, w, h, caps->format, mod, offset, stride)) {
            warnx("VAAPI import unsupported");
            close(dma);
            return false;
        }
    } else {
        EGLint attrs[] = {EGL_WIDTH,
                          w,
                          EGL_HEIGHT,
                          h,
                          EGL_LINUX_DRM_FOURCC_EXT,
                          caps->format,
                          EGL_DMA_BUF_PLANE0_FD_EXT,
                          dma,
                          EGL_DMA_BUF_PLANE0_OFFSET_EXT,
                          offset,
                          EGL_DMA_BUF_PLANE0_PITCH_EXT,
                          stride,
                          EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                          (uint32_t)mod,
                          EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
                          mod >> 32,
                          EGL_NONE};
        EGLImageKHR image = eglCreateImageKHR(display, EGL_NO_CONTEXT, EGL_LINUX_DMA_BUF_EXT, NULL, attrs);
        slot->image = image;
        if (!image) {
            close(dma);
            return false;
        }
        GLuint input;
        glGenTextures(1, &input);
        slot->input = input;
        glBindTexture(GL_TEXTURE_2D, input);
        glEGLImageTargetTexture2DOES(GL_TEXTURE_2D, image);
        if (staged) {
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        } else {
            glBindFramebuffer(GL_READ_FRAMEBUFFER, source_fb);
            glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, input, 0);
        }
        if ((!staged && glCheckFramebufferStatus(GL_READ_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) ||
            glGetError()) {
            close(dma);
            return false;
        }
    }
    // Async create lets the compositor reject a modifier without a protocol error.
    struct zwp_linux_buffer_params_v1 *params = zwp_linux_dmabuf_v1_create_params(s->dmabuf);
    struct buffer_result result = {0};
    zwp_linux_buffer_params_v1_add_listener(params, &listener, &result);
    zwp_linux_buffer_params_v1_add(params, dma, 0, offset, stride, mod >> 32, (uint32_t)mod);
    close(dma);
    zwp_linux_buffer_params_v1_create(params, w, h, caps->format, 0);
    if (wl_display_roundtrip(s->display) < 0) errx(1, "import capture buffer");
    zwp_linux_buffer_params_v1_destroy(params);
    slot->buffer = result.buffer;
    return result.buffer != NULL;
}

struct wl_buffer *video_buffer(struct connection *s, const struct dma_caps *caps, int w, int h) {
    if (!attempted && !codec && !getenv("KANSO_MEDIA_SOFTWARE")) choose_device(caps->device, s->dmabuf && caps->count);
    if (!s->dmabuf || !caps->count || !caps->device ||
        (!region && ((codec && !device && !staged) || getenv("KANSO_MEDIA_SOFTWARE"))))
        return NULL;
    if (!attempted) {
        attempted = true;
        if (!gpu_init(caps->device)) return NULL;
        device = caps->device;
    }
    if (device != caps->device) return NULL;
    for (unsigned i = 0; i < (staged ? TRANSFER_SLOTS : 1); i++) {
        if (!allocate_slot(&slots[i], s, caps, w, h)) {
            video_release_buffer();
            return NULL;
        }
    }
    return video_current_buffer();
}

// Read only the selected rectangle. Clean scene captures on some drivers
// offer shared-memory formats that cannot be copied from the render target.
bool video_crop(unsigned x, unsigned y, unsigned w, unsigned h, uint32_t *canvas) {
    glBindFramebuffer(GL_READ_FRAMEBUFFER, source_fb);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, target_fb);
    glBlitFramebuffer(x, y, x + w, y + h, 0, 0, width, height, GL_COLOR_BUFFER_BIT,
                      w == (unsigned)width && h == (unsigned)height ? GL_NEAREST : GL_LINEAR);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, target_fb);
    glReadPixels(0, 0, width, height, GL_BGRA, GL_UNSIGNED_BYTE, canvas);
    return !glGetError();
}

bool video_import(void) {
    struct gbm_bo *bo = slots[next].bo;
    int w = gbm_bo_get_width(bo), h = gbm_bo_get_height(bo);
    int dw = width, dh = height;
    if (width * h > height * w)
        dw = (height * w + h / 2) / h;
    else
        dh = (width * h + w / 2) / w;
    int x = (width - dw) / 2, y = (height - dh) / 2;
    if (staged) return transfer_start(next, slots[next].input, x, y, dw, dh);
    if (va) return va_convert(x, y, dw, dh);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, source_fb);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, target_fb);
    if (dw != width || dh != height) {
        glClearColor(0, 0, 0, 1);
        glClear(GL_COLOR_BUFFER_BIT);
    }
    glBlitFramebuffer(0, 0, w, h, x, y, x + dw, y + dh, GL_COLOR_BUFFER_BIT,
                      w == dw && h == dh ? GL_NEAREST : GL_LINEAR);
    // The texture is mapped and the bitstream locked synchronously before
    // requesting another Wayland frame. Avoid a CPU stall on the blit.
    glFlush();
    return !glGetError();
}

static void finish_segments(void);
static void start_segments(const uint8_t *bytes, int len) {
    int fps = rate;
    if (avformat_alloc_output_context2(&mux, NULL, "segment", "%09d.mkv") < 0)
        errx(1, "create capture muxer");
    AVStream *stream = avformat_new_stream(mux, NULL);
    if (!stream) errx(1, "create video stream");
    stream->time_base = (AVRational){1, fps};
    stream->avg_frame_rate = (AVRational){fps, 1};
    stream->codecpar->codec_type = AVMEDIA_TYPE_VIDEO;
    stream->codecpar->codec_id = AV_CODEC_ID_H264;
    stream->codecpar->width = width;
    stream->codecpar->height = height;
    // All encoders emit Annex B with SPS and PPS on the initial IDR.
    // Matroska needs the parameter sets before opening its first cluster.
    int header = 0;
    for (int i = 0; i + 3 < len; i++) {
        if (!bytes[i] && !bytes[i + 1] && bytes[i + 2] == 1 && (bytes[i + 3] & 31) == 5) {
            header = i;
            break;
        }
    }
    if (header > 0 && !bytes[header-1]) header--;
    if (!header) errx(1, "missing H.264 keyframe header");
    stream->codecpar->extradata = av_mallocz(header + AV_INPUT_BUFFER_PADDING_SIZE);
    if (!stream->codecpar->extradata) errx(1, "allocate H.264 header");
    memcpy(stream->codecpar->extradata, bytes, header);
    stream->codecpar->extradata_size = header;
    AVDictionary *opts = NULL;
    av_dict_set(&opts, "segment_time", "1", 0);
    av_dict_set(&opts, "reset_timestamps", "1", 0);
    av_dict_set(&opts, "segment_list", "segments.csv", 0);
    if (!strcmp(getenv("KANSO_MEDIA_ENCODE"), "replay")) {
        av_dict_set(&opts, "segment_wrap", "64", 0);
        av_dict_set(&opts, "segment_list_size", "63", 0);
    }
    if (avformat_write_header(mux, &opts) < 0) errx(1, "initialize capture segments");
    av_dict_free(&opts);
    atexit(finish_segments);
}

static void packet(uint8_t *bytes, int len, int64_t tick, bool key) {
    if (!mux) start_segments(bytes, len);
    AVPacket *pkt = av_packet_alloc();
    if (!pkt) errx(1, "allocate packet");
    pkt->data = bytes;
    pkt->size = len;
    pkt->pts = pkt->dts = tick;
    pkt->duration = 1;
    pkt->flags = key ? AV_PKT_FLAG_KEY : 0;
    av_packet_rescale_ts(pkt, (AVRational){1, rate}, mux->streams[0]->time_base);
    if (av_write_frame(mux, pkt) < 0) errx(1, "write encoded frame");
    av_packet_free(&pkt);
}

static bool nv_submit(int64_t tick) {
    NV_ENC_MAP_INPUT_RESOURCE map = {.version = NV_ENC_MAP_INPUT_RESOURCE_VER,
                                     .registeredResource = registered};
    if (api.nvEncMapInputResource(encoder, &map)) return false;
    bool key = tick % rate == 0;
    NV_ENC_PIC_PARAMS pic = {.version = NV_ENC_PIC_PARAMS_VER,
                             .inputWidth = width,
                             .inputHeight = height,
                             .inputPitch = width * 4,
                             .inputBuffer = map.mappedResource,
                             .outputBitstream = bitstream,
                             .bufferFmt = map.mappedBufferFmt,
                             .pictureStruct = NV_ENC_PIC_STRUCT_FRAME,
                             .inputTimeStamp = tick,
                             .encodePicFlags = key ? NV_ENC_PIC_FLAG_FORCEIDR : 0};
    NV_ENC_LOCK_BITSTREAM lock = {.version = NV_ENC_LOCK_BITSTREAM_VER, .outputBitstream = bitstream};
    bool ok = !api.nvEncEncodePicture(encoder, &pic) && !api.nvEncLockBitstream(encoder, &lock);
    if (ok) {
        packet(lock.bitstreamBufferPtr, lock.bitstreamSizeInBytes, tick, key);
        api.nvEncUnlockBitstream(encoder, bitstream);
    }
    api.nvEncUnmapInputResource(encoder, map.mappedResource);
    return ok;
}

static bool start_codec(const char *name, const char *node) {
    const AVCodec *enc = avcodec_find_encoder_by_name(name);
    if (!enc) return false;
    codec = avcodec_alloc_context3(enc);
    if (!codec) errx(1, "allocate encoder");
    codec->width = width;
    codec->height = height;
    codec->time_base = (AVRational){1, rate};
    codec->framerate = (AVRational){rate, 1};
    codec->max_b_frames = 0;
    codec->gop_size = rate;
    codec->thread_count = 4;
    codec->rc_max_rate = 18000000;
    codec->rc_buffer_size = 24000000;
    bool rgb = !strcmp(name, "libx264rgb");
    codec->pix_fmt = rgb ? AV_PIX_FMT_BGR0 : AV_PIX_FMT_YUV420P;
    if (node) {
        if (av_hwdevice_ctx_create(&va, AV_HWDEVICE_TYPE_VAAPI, node, NULL, 0) < 0) goto fail;
        codec->pix_fmt = AV_PIX_FMT_VAAPI;
        codec->colorspace = AVCOL_SPC_BT709;
        codec->color_primaries = AVCOL_PRI_BT709;
        codec->color_trc = AVCOL_TRC_BT709;
        codec->hw_frames_ctx = av_hwframe_ctx_alloc(va);
        if (!codec->hw_frames_ctx) goto fail;
        AVHWFramesContext *frames = (AVHWFramesContext *)codec->hw_frames_ctx->data;
        frames->format = AV_PIX_FMT_VAAPI;
        frames->sw_format = AV_PIX_FMT_NV12;
        frames->width = width;
        frames->height = height;
        frames->initial_pool_size = 6;
        if (av_hwframe_ctx_init(codec->hw_frames_ctx) < 0) goto fail;
        codec->bit_rate = width >= 1920 ? 12000000 : 6000000;
        av_opt_set(codec->priv_data, "async_depth", "1", 0);
    } else if (!strcmp(name, "h264_nvenc")) {
        codec->pix_fmt = AV_PIX_FMT_BGRA;
        codec->bit_rate = width >= 1920 ? 12000000 : 6000000;
        av_opt_set(codec->priv_data, "preset", "p3", 0);
        av_opt_set(codec->priv_data, "tune", "ll", 0);
        av_opt_set(codec->priv_data, "delay", "0", 0);
        av_opt_set(codec->priv_data, "forced-idr", "1", 0);
    } else {
        av_opt_set(codec->priv_data, "preset", "ultrafast", 0);
        av_opt_set(codec->priv_data, "tune", "zerolatency", 0);
        av_opt_set(codec->priv_data, "crf", rgb ? "0" : "21", 0);
        av_opt_set(codec->priv_data, "x264-params", "scenecut=0", 0);
    }
    if (avcodec_open2(codec, enc, NULL) < 0) goto fail;
    frame = av_frame_alloc();
    if (!frame) errx(1, "allocate encoder frame");
    frame->width = width;
    frame->height = height;
    frame->format = node ? AV_PIX_FMT_NV12 : codec->pix_fmt;
    if (av_frame_get_buffer(frame, 32) < 0) errx(1, "allocate encoder pixels");

    return true;
fail:
    avcodec_free_context(&codec);
    av_buffer_unref(&va);
    return false;
}

// Decide before the first shared-memory frame is composed. Both the canvas
// dimensions and the capture clock must follow a software fallback.
void video_prepare_shm(int *w, int *h, int *fps) {
    if (device || codec) return;
    if (getenv("KANSO_MEDIA_RGB")) {
        if (!start_codec("libx264rgb", NULL)) errx(1, "no lossless RGB encoder");
        return;
    }
    if (!getenv("KANSO_MEDIA_SOFTWARE") && !getenv("KANSO_MEDIA_POWER_SAVE")) {
        if (!access("/dev/nvidiactl", F_OK) && start_codec("h264_nvenc", NULL)) {
            encoder_node[0] = 0;
            return;
        }
        for (int i = 128; i < 144; i++) {
            snprintf(encoder_node, sizeof(encoder_node), "/dev/dri/renderD%d", i);
            if (!access(encoder_node, R_OK | W_OK) && start_codec("h264_vaapi", encoder_node)) return;
        }
    }
    encoder_node[0] = 0;
    if (getenv("KANSO_MEDIA_CROP")) {
        if (width > 1280 || height > 720) {
            double factor = width * 720 > height * 1280 ? 1280.0 / width : 720.0 / height;
            width = *w = ((int)(width * factor) & ~1) ?: 2;
            height = *h = ((int)(height * factor) & ~1) ?: 2;
        }
    } else {
        if (width > 1280) width = *w = 1280;
        if (height > 720) height = *h = 720;
    }
    if (rate > 30) rate = *fps = 30;
    if (!start_codec("libx264", NULL)) errx(1, "no usable H.264 encoder");
}

static void drain(void) {
    AVPacket *pkt = av_packet_alloc();
    if (!pkt) errx(1, "allocate packet");
    int rc;
    while ((rc = avcodec_receive_packet(codec, pkt)) >= 0) {
        packet(pkt->data, pkt->size, pkt->pts, pkt->flags & AV_PKT_FLAG_KEY);
        av_packet_unref(pkt);
    }
    if (rc != AVERROR(EAGAIN) && rc != AVERROR_EOF) errx(1, "receive H.264 packet");
    av_packet_free(&pkt);
}

// Convert shared memory straight to the encoder's NV12 upload buffer when
// no padding or rotation is needed. Avoid the full BGRA canvas round trip.
static void convert_pixels(const uint8_t *pixels, int w, int h, int stride, enum AVPixelFormat format) {
    av_frame_free(&converted);
    if (av_frame_make_writable(frame) < 0) errx(1, "prepare frame");
    const uint8_t *in[4] = {pixels};
    int strides[4] = {stride};
    scale = sws_getCachedContext(scale, w, h, format, width, height, frame->format,
                                 SWS_FAST_BILINEAR, NULL, NULL, NULL);
    if (va && scale) {
        const int *matrix = sws_getCoefficients(SWS_CS_ITU709);
        sws_setColorspaceDetails(scale, matrix, 1, matrix, 0, 0, 1<<16, 1<<16);
    }
    if (!scale || sws_scale(scale, in, strides, 0, h, frame->data, frame->linesize) != height)
        errx(1, "convert capture pixels");
}

bool video_convert(const uint8_t *pixels, int w, int h, int stride, enum AVPixelFormat format) {
    if (!va || width * h != height * w) return false;
    convert_pixels(pixels, w, h, stride, format);
    prepared = true;
    return true;
}

static void encode(AVFrame *pixels, int64_t tick) {
    if (va && !converted) {
        converted = av_frame_alloc();
        if (!converted || av_hwframe_get_buffer(codec->hw_frames_ctx, converted, 0) < 0 ||
            av_hwframe_transfer_data(converted, pixels, 0) < 0)
            errx(1, "upload VAAPI frame");
    }
    AVFrame *src = converted ? converted : frame;
    src->pts = tick;
    src->pict_type = tick % rate ? AV_PICTURE_TYPE_NONE : AV_PICTURE_TYPE_I;
    if (avcodec_send_frame(codec, src) < 0) errx(1, "submit H.264 frame");
    drain();
}

// Only recycle a capture buffer after the corresponding GPU read and
// NV12 transfer have finished. Upload copies into a separate VA surface.
static void consume(bool wait) {
    AVFrame view;
    if (!transfer_read(oldest, &view, wait)) return;
    av_frame_free(&converted);
    encode(&view, slots[oldest].tick);
    oldest = (oldest + 1) % TRANSFER_SLOTS;
    queued--;
}

void video_progress(void) {
    if (queued) consume(false);
}

void video_submit(uint32_t *pixels, int64_t tick, bool changed) {
    bool dma = !region && video_current_buffer() != NULL;
    if (!tick) {
        const char *name = !codec || !strcmp(codec->codec->name, "h264_nvenc") ? "NVENC"
                           : va ? "VA-API" : "CPU";
        FILE *info = fopen("encoder.json", "wx");
        if (info) {
            fprintf(info, "{\"format\":[%d,%d,%d],\"encoder\":\"%s%s%s%s\"}\n",
                    width, height, rate, name, *encoder_node ? " " : "",
                    *encoder_node ? strrchr(encoder_node, '/') + 1 : "",
                    staged && dma ? " · GPU conversion" : "");
            fclose(info);
        }
    }
    if (staged && dma) {
        if (!tick) fprintf(stderr, "Kanso Media: DMA-BUF / triple-buffered OpenGL NV12 / VA-API\n");
        if (changed) {
            slots[next].tick = tick;
            next = (next + 1) % TRANSFER_SLOTS;
            if (++queued == TRANSFER_SLOTS) consume(true);
            return;
        }
        while (queued) consume(true);
    }
    if (device && !codec) {
        if (!tick) fprintf(stderr, "Kanso Media: %s / OpenGL NVENC\n", dma ? "DMA-BUF" : "shared memory");
        if (changed && !dma) {
            glBindTexture(GL_TEXTURE_2D, output);
            glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, width, height, GL_BGRA, GL_UNSIGNED_BYTE, pixels);
        }
        if (nv_submit(tick)) return;
        errx(1, "NVENC frame submission failed");
    }
    if (!codec) errx(1, "no encoder initialized");
    if (!tick && !dma) fprintf(stderr, "Kanso Media: %s / %s\n",
                              region ? "region" : "shared memory", codec->codec->name);
    if (!tick && dma) fprintf(stderr, "Kanso Media: DMA-BUF / VAAPI VPP\n");
    if (changed && !dma && !prepared)
        convert_pixels((uint8_t *)pixels, width, height, width * 4, AV_PIX_FMT_BGRA);
    prepared = false;
    encode(frame, tick);
}

// Preserve the current segment even if a Wayland source closes between ticks.
static void finish_segments(void) {
    if (mux) {
        av_write_trailer(mux);
        avformat_free_context(mux);
        mux = NULL;
    }
}

// A different GPU cannot necessarily import the compositor's tiled buffers.
// By default use wl_shm for overrides. GPU staging still imports on the source device.
// Resolve aliases (e.g. /dev/dri/by-path) to a DRM render node before passing
// the name to FFmpeg, which also accepts non-DRM display names.
static drmDevicePtr render_device(const char *path, dev_t *id) {
    struct stat st, render;
    drmDevicePtr drm = NULL;
    if (stat(path, &st) || !S_ISCHR(st.st_mode) || drmGetDeviceFromDevId(st.st_rdev, 0, &drm))
        return NULL;
    if (!(drm->available_nodes & (1 << DRM_NODE_RENDER)) ||
        stat(drm->nodes[DRM_NODE_RENDER], &render) || st.st_rdev != render.st_rdev) {
        drmFreeDevice(&drm);
        return NULL;
    }
    *id = st.st_rdev;
    return drm;
}

static bool select_encoder(const char *path) {
    dev_t id;
    drmDevicePtr drm = render_device(path, &id);
    if (!drm) return false;
    const char *node = drm->nodes[DRM_NODE_RENDER];
    bool ok = start_codec("h264_vaapi", node);
    if (ok) {
        const char *transfer = getenv("KANSO_MEDIA_GPU_TRANSFER");
        staged = !region && transfer && !strcmp(transfer, "1");
        snprintf(encoder_node, sizeof(encoder_node), "%s", node);
        fprintf(stderr, "Kanso Media: VA-API encoder on %s\n", node);
    }
    drmFreeDevice(&drm);
    return ok;
}

static int vendor(drmDevicePtr drm) {
    return drm && drm->bustype == DRM_BUS_PCI && drm->deviceinfo.pci
               ? drm->deviceinfo.pci->vendor_id : 0;
}

// Run in a short-lived child so a driver failure cannot take down the UI.
// Opening an actual encoder also rules out decode-only VA-API devices.
bool video_probe(const char *node) {
    dev_t id;
    drmDevicePtr drm = render_device(node, &id);
    if (!drm) return false;
    width = 1280;
    height = 720;
    rate = 30;
    av_log_set_level(AV_LOG_ERROR);
    int pci = vendor(drm);
    bool ok = gpu_init(id) || codec;
    if (ok) {
        const char *label = "VA-API GPU";
        if (pci == 0x10de) label = "NVIDIA dedicated";
        if (pci == 0x8086)
            label = drm->businfo.pci->bus == 0 && drm->businfo.pci->dev == 2
                        ? "Intel integrated" : "Intel GPU";
        if (pci == 0x1002) {
            label = "AMD GPU";
            amdgpu_device_handle gpu;
            uint32_t major, minor;
            if (!amdgpu_device_initialize(fd, &major, &minor, &gpu)) {
                struct amdgpu_gpu_info info;
                if (!amdgpu_query_gpu_info(gpu, &info))
                    label = info.ids_flags & AMDGPU_IDS_FLAGS_FUSION ? "AMD integrated" : "AMD dedicated";
                amdgpu_device_deinitialize(gpu);
            }
        }
        puts(label);
    }
    drmFreeDevice(&drm);
    video_close();
    return ok;
}

// The compositor may advertise a primary node instead of its render node.
// Compare physical devices before choosing a cross-device path.
static void choose_device(dev_t src, bool server_has_dma) {
    const char *path = getenv("KANSO_MEDIA_RENDER_DEVICE");
    if (!path || !*path) return;
    dev_t id;
    drmDevicePtr target = render_device(path, &id), origin = NULL;
    if (!target) {
        warnx("requested GPU unavailable, using automatic selection");
        return;
    }
    if (src) drmGetDeviceFromDevId(src, 0, &origin);
    bool same = origin && drmDevicesEqual(origin, target);
    bool nvidia = vendor(target) == 0x10de;
    bool gpu_transfer = vendor(origin) == 0x10de && vendor(target) == 0x1002;
    if (origin) drmFreeDevice(&origin);
    drmFreeDevice(&target);
    if (same && server_has_dma) return;
    if (nvidia) {
        attempted = true;
        if (gpu_init(id)) {
            device = id;
            return;
        }
    } else if (select_encoder(path)) {
        staged = gpu_transfer;
        return;
    }
    warnx("requested encoder failed, using fallback");
}

void video_init(int w, int h, int fps) {
    // The segment muxer reuses numbered names. Accept only a fresh private
    // working directory from Pipe::start, never an existing media folder.
    struct stat st;
    DIR *dir = opendir(".");
    if (!dir || fstat(dirfd(dir), &st) || st.st_uid != geteuid() || (st.st_mode & 077))
        errx(1, "expected a private segment directory");
    errno = 0;
    struct dirent *entry;
    while ((entry = readdir(dir))) {
        if (strcmp(entry->d_name, ".") && strcmp(entry->d_name, ".."))
            errx(1, "segment directory is not empty");
    }
    if (errno) err(1, "enumerate segment directory");
    closedir(dir);
    width = w;
    height = h;
    rate = fps;
    av_log_set_level(AV_LOG_ERROR);
    region = getenv("KANSO_MEDIA_CROP") != NULL;
    const char *node = getenv("KANSO_MEDIA_VAAPI_DEVICE");
    if (node && *node && !getenv("KANSO_MEDIA_RGB") && !getenv("KANSO_MEDIA_SOFTWARE") && !select_encoder(node))
        warnx("VA-API device unavailable, using automatic encoder selection");
}

void video_close(void) {
    video_release_buffer();
    av_frame_free(&converted);
    if (vpp != VA_INVALID_ID) vaDestroyContext(va_display, vpp);
    if (config != VA_INVALID_ID) vaDestroyConfig(va_display, config);
    if (codec) {
        avcodec_send_frame(codec, NULL);
        drain();
        avcodec_free_context(&codec);
        av_frame_free(&frame);
        av_buffer_unref(&va);
        sws_freeContext(scale);
    }
    finish_segments();
    if (encoder) {
        if (registered) api.nvEncUnregisterResource(encoder, registered);
        if (bitstream) api.nvEncDestroyBitstreamBuffer(encoder, bitstream);
        api.nvEncDestroyEncoder(encoder);
    }
    transfer_close();
    if (context) {
        eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
        eglDestroyContext(display, context);
    }
    if (display) eglTerminate(display);
    if (gbm) gbm_device_destroy(gbm);
    if (fd >= 0) close(fd);
}
