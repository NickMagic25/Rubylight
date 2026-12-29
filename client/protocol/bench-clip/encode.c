// Nightjar's one-picture interface to the pinned software encoders.
// No encoder retains a pointer into the caller's output buffer.
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <x264.h>
#include <x265.h>
#include <aom/aomcx.h>

typedef struct {
    x264_t *avc;
    const x265_api *api;
    x265_encoder *hevc;
    x265_picture pic;
    aom_codec_ctx_t av1;
    int w, h, hdr;
} Encoder;

void nj_clip_close(Encoder *e) {
    if (!e) return;
    if (e->avc) x264_encoder_close(e->avc);
    if (e->hevc) e->api->encoder_close(e->hevc);
    if (e->av1.iface) aom_codec_destroy(&e->av1);
    free(e);
}

Encoder *nj_clip_open(int codec, int w, int h, int fps, int hdr) {
    Encoder *e = calloc(1, sizeof(*e));
    if (!e) return NULL;
    e->w = w;
    e->h = h;
    e->hdr = hdr;
    if (codec == 0) {
        x264_param_t p;
        if (x264_param_default_preset(&p, "ultrafast", "zerolatency")) goto fail;
        p.i_width = w;
        p.i_height = h;
        p.i_fps_num = fps;
        p.i_fps_den = 1000;
        p.i_threads = 1;
        p.i_lookahead_threads = 1;
        p.b_cpu_independent = 1;
        p.b_repeat_headers = 1;
        p.b_annexb = 1;
        p.i_log_level = X264_LOG_ERROR;
        // Every picture forces its quantizer. CQP would clip it to a few steps around 28.
        p.rc.i_rc_method = X264_RC_CRF;
        p.rc.i_aq_mode = 0;
        p.rc.b_mb_tree = 0;
        p.b_cabac = 1;
        p.vui.i_colorprim = p.vui.i_transfer = p.vui.i_colmatrix = 1;
        e->avc = x264_encoder_open(&p);
        if (!e->avc) goto fail;
    } else if (codec == 1) {
        e->api = x265_api_get(hdr ? 10 : 8);
        x265_param p;
        if (!e->api || e->api->param_default_preset(&p, "ultrafast", "zerolatency")) goto fail;
        p.sourceWidth = w;
        p.sourceHeight = h;
        p.fpsNum = fps;
        p.fpsDenom = 1000;
        p.frameNumThreads = 1;
        strcpy(p.numaPools, "none");
        p.bEnableWavefront = 0;
        p.bRepeatHeaders = 1;
        p.bAnnexB = 1;
        p.bEmitInfoSEI = 0;
        p.logLevel = X265_LOG_ERROR;
        p.rc.rateControlMode = X265_RC_CQP;
        p.rc.qp = 28;
        p.vui.bEnableVideoSignalTypePresentFlag = 1;
        p.vui.bEnableColorDescriptionPresentFlag = 1;
        p.vui.colorPrimaries = p.vui.matrixCoeffs = hdr ? 9 : 1;
        p.vui.transferCharacteristics = hdr ? 16 : 1;
        if (hdr) {
            p.bEmitHDR10SEI = p.bEmitCLL = 1;
            p.maxCLL = 1000;
            p.maxFALL = 400;
            strcpy(p.masteringDisplayColorVolume,
                   "G(8500,39850)B(6550,2300)R(35400,14600)WP(15635,16450)L(10000000,50)");
        }
        e->api->picture_init(&p, &e->pic);
        e->hevc = e->api->encoder_open(&p);
        if (!e->hevc) goto fail;
    } else {
        aom_codec_enc_cfg_t c;
        aom_codec_iface_t *iface = aom_codec_av1_cx();
        if (aom_codec_enc_config_default(iface, &c, AOM_USAGE_REALTIME)) goto fail;
        c.g_w = w;
        c.g_h = h;
        c.g_timebase = (aom_rational_t){1000, fps};
        c.g_threads = 1;
        c.g_lag_in_frames = 0;
        c.kf_mode = AOM_KF_DISABLED;
        c.rc_end_usage = AOM_Q;
        c.rc_min_quantizer = 0;
        c.rc_max_quantizer = 63;
        c.g_input_bit_depth = hdr ? 10 : 8;
        c.g_bit_depth = hdr ? AOM_BITS_10 : AOM_BITS_8;
        if (aom_codec_enc_init(&e->av1, iface, &c, hdr ? AOM_CODEC_USE_HIGHBITDEPTH : 0)
            || aom_codec_control(&e->av1, AOME_SET_CPUUSED, 10)
            || aom_codec_control(&e->av1, AV1E_SET_ROW_MT, 0)
            || aom_codec_control(&e->av1, AV1E_SET_COLOR_PRIMARIES, hdr ? 9 : 1)
            || aom_codec_control(&e->av1, AV1E_SET_TRANSFER_CHARACTERISTICS, hdr ? 16 : 1)
            || aom_codec_control(&e->av1, AV1E_SET_MATRIX_COEFFICIENTS, hdr ? 9 : 1)) goto fail;
    }
    return e;
fail:
    nj_clip_close(e);
    return NULL;
}

// BT.2020 RGB and D65 in 0.16, luminance in 24.8 (max) and 18.14 (min).
static int add_hdr(aom_image_t *image) {
#define BE16(n) ((n) >> 8), ((n) & 255)
    const uint8_t cll[] = {BE16(1000), BE16(400)};
    const uint8_t mdcv[] = {BE16(46400), BE16(19137), BE16(11141), BE16(52232),
                            BE16(8585), BE16(3015), BE16(20493), BE16(21561),
                            0, 3, 232, 0, 0, 0, 0, 82};
#undef BE16
    return aom_img_add_metadata(image, 1, cll, sizeof(cll), AOM_MIF_KEY_FRAME)
        || aom_img_add_metadata(image, 2, mdcv, sizeof(mdcv), AOM_MIF_KEY_FRAME);
}

size_t nj_clip_frame(Encoder *e, uint8_t *y, int pts, int qp, const uint8_t **out) {
    int stride = e->w * (1 + e->hdr);
    uint8_t *u = y + stride * e->h;
    uint8_t *v = u + stride * e->h / 4;
    if (e->avc) {
        x264_picture_t in, result;
        x264_picture_init(&in);
        in.img.i_csp = X264_CSP_I420;
        in.img.i_plane = 3;
        in.img.plane[0] = y;
        in.img.plane[1] = u;
        in.img.plane[2] = v;
        in.img.i_stride[0] = stride;
        in.img.i_stride[1] = in.img.i_stride[2] = stride / 2;
        in.i_pts = pts;
        in.i_qpplus1 = qp + 1;
        x264_nal_t *nals;
        int count;
        int bytes = x264_encoder_encode(e->avc, &nals, &count, &in, &result);
        if (bytes <= 0 || !count) return 0;
        *out = nals[0].p_payload;
        return bytes;
    }
    if (e->hevc) {
        e->pic.planes[0] = y;
        e->pic.planes[1] = u;
        e->pic.planes[2] = v;
        e->pic.stride[0] = stride;
        e->pic.stride[1] = e->pic.stride[2] = stride / 2;
        e->pic.pts = pts;
        e->pic.forceqp = qp + 1;
        x265_nal *nals;
        uint32_t count;
        if (e->api->encoder_encode(e->hevc, &nals, &count, &e->pic, NULL) != 1 || !count)
            return 0;
        *out = nals[0].payload;
        size_t size = 0;
        for (uint32_t i = 0; i < count; ++i) size += nals[i].sizeBytes;
        return size;
    }
    aom_image_t image;
    if (!aom_img_wrap(&image, e->hdr ? AOM_IMG_FMT_I42016 : AOM_IMG_FMT_I420,
                      e->w, e->h, 1, y)) return 0;
    image.bit_depth = e->hdr ? 10 : 8;
    int failed = (e->hdr && !pts && add_hdr(&image))
        || aom_codec_control(&e->av1, AOME_SET_CQ_LEVEL, (unsigned)(qp * 63 / 51))
        || aom_codec_encode(&e->av1, &image, pts, 1, 0);
    aom_img_free(&image);
    if (failed) return 0;
    aom_codec_iter_t iter = NULL;
    const aom_codec_cx_pkt_t *pkt;
    while ((pkt = aom_codec_get_cx_data(&e->av1, &iter))) {
        if (pkt->kind == AOM_CODEC_CX_FRAME_PKT) {
            *out = pkt->data.frame.buf;
            return pkt->data.frame.sz;
        }
    }
    return 0;
}
