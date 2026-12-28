/* Bounded IDCT / native window JPEG decode. All libjpeg longjmps stay in this C frame. */
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <setjmp.h>
#include <string.h>
#include "jpeglib.h"

typedef int (*oxy_jpeg_cancel)(void *);
typedef struct {
    struct jpeg_error_mgr base;
    jmp_buf jump;
    char *message;
    size_t message_size;
    struct jpeg_progress_mgr progress;
    void *context;
    oxy_jpeg_cancel cancelled;
    int limit_scans;
    int status;
} oxy_jpeg_error;

static void decode_error(j_common_ptr jpeg) {
    oxy_jpeg_error *error = (oxy_jpeg_error *)jpeg->err;
    char message[JMSG_LENGTH_MAX];
    (*jpeg->err->format_message)(jpeg, message);
    snprintf(error->message, error->message_size, "%s", message);
    longjmp(error->jump, 1);
}

static void decode_warning(j_common_ptr jpeg, int level) {
    if (level < 0) decode_error(jpeg);
}

static void decode_progress(j_common_ptr jpeg) {
    oxy_jpeg_error *error = (oxy_jpeg_error *)jpeg->err;
    if (error->cancelled(error->context)) {
        error->status = 2;
        longjmp(error->jump, 1);
    }
    /* Budgeted thumbnail decodes must also stop pathological streams that
       repeatedly visit the same coefficient buffer. */
    if (error->limit_scans && ((j_decompress_ptr)jpeg)->input_scan_number > 100) {
        snprintf(error->message, error->message_size, "JPEG scan limit exceeded");
        longjmp(error->jump, 1);
    }
}

/* Match jdcoefct's whole-image arrays. jpeg_read_header has validated the
   sampling factors and populated the block counts. Round each plane up
   independently to a complete MCU, including its row pointer table. */
static uint64_t coefficient_storage(j_decompress_ptr jpeg) {
    if (!jpeg_has_multiple_scans(jpeg)) return 0;
    uint64_t bytes = 0;
    for (int i = 0; i < jpeg->num_components; ++i) {
        const jpeg_component_info *plane = &jpeg->comp_info[i];
        uint64_t h = (uint64_t)plane->h_samp_factor;
        uint64_t v = (uint64_t)plane->v_samp_factor;
        uint64_t columns = (plane->width_in_blocks + h - 1) / h * h;
        uint64_t rows = (plane->height_in_blocks + v - 1) / v * v;
        bytes += rows * (columns * sizeof(JBLOCK) + sizeof(JBLOCKROW));
    }
    return bytes;
}

/* Mirror RestartRows::parse using libjpeg's actual component layout.
   Each MCU row must start with reset predictors, with no vertical filtering. */
static int restart_rows_supported(j_decompress_ptr jpeg) {
    if (jpeg->num_components != 3 || jpeg->comps_in_scan != 3 ||
        jpeg_has_multiple_scans(jpeg) || jpeg->arith_code ||
        jpeg->Ss != 0 || jpeg->Se != 63 || jpeg->Ah != 0 || jpeg->Al != 0 ||
        jpeg->max_v_samp_factor != 1 || !jpeg->restart_interval ||
        jpeg->comp_info[1].h_samp_factor != 1 ||
        jpeg->comp_info[2].h_samp_factor != 1) return 0;

    int h = jpeg->comp_info[0].h_samp_factor;
    if (h != 1 && h != 2) return 0;
    unsigned int mcu_width = DCTSIZE * (unsigned int)h;
    unsigned int columns = (jpeg->image_width + mcu_width - 1) / mcu_width;
    return h == 1 ? columns == jpeg->restart_interval
                  : columns % jpeg->restart_interval == 0;
}

int oxy_libjpeg_decode_scaled(const unsigned char *input, unsigned long length,
                       const unsigned char *entropy, size_t entropy_length,
                       unsigned char *output, size_t capacity,
                       uint32_t expected_width, uint32_t expected_height,
                       uint32_t denominator, uint64_t coefficient_limit,
                       uint64_t *coefficient_bytes,
                       uint32_t x, uint32_t y, uint32_t width, uint32_t height,
                       void *context, oxy_jpeg_cancel cancelled,
                       char *message, size_t message_size) {
    /* Heap state remains defined after longjmp even when libjpeg changed it. */
    struct jpeg_decompress_struct *jpeg = calloc(1, sizeof(*jpeg));
    oxy_jpeg_error *error = calloc(1, sizeof(*error));
    if (!jpeg || !error) { free(jpeg); free(error); return 3; }
    jpeg->err = jpeg_std_error(&error->base);
    error->base.error_exit = decode_error;
    error->base.emit_message = decode_warning;
    error->message = message;
    error->message_size = message_size;
    error->status = 1;
    error->context = context;
    error->cancelled = cancelled;
    error->progress.progress_monitor = decode_progress;
    int status;
    if (setjmp(error->jump)) goto cleanup;
    jpeg_create_decompress(jpeg);
    jpeg->progress = &error->progress;
    decode_progress((j_common_ptr)jpeg);
    jpeg_mem_src(jpeg, input, length);
    jpeg_read_header(jpeg, TRUE);
    if (jpeg->image_width != expected_width || jpeg->image_height != expected_height ||
        jpeg->num_components > 3 || jpeg->data_precision != 8) {
        snprintf(message, message_size, "Unsupported JPEG dimensions, components or precision");
        goto cleanup;
    }
    /* Progressive and non-interleaved sequential scans both require a
       full coefficient buffer, even when IDCT output is downscaled. */
    *coefficient_bytes = coefficient_storage(jpeg);
    if (*coefficient_bytes > coefficient_limit) {
        snprintf(message, message_size, "Multiple JPEG scans exceed decode budget");
        goto cleanup;
    }
    error->limit_scans = coefficient_limit != UINT64_MAX;
    if (!output) { /* Header validation only. */
        error->status = 0;
        goto cleanup;
    }
    if (entropy_length) {
        /* A strip header ends immediately after SOS. Begin at a complete
           restart cycle, preserving the bitstream and initial DC predictors. */
        if (jpeg->src->bytes_in_buffer != 0 ||
            (denominator != 1 && denominator != 2) ||
            !restart_rows_supported(jpeg)) {
            snprintf(message, message_size, "Invalid JPEG restart strip");
            goto cleanup;
        }
        jpeg->src->next_input_byte = entropy;
        jpeg->src->bytes_in_buffer = entropy_length;
    }
    jpeg->scale_num = 1;
    jpeg->scale_denom = denominator;
    jpeg->out_color_space = JCS_RGB;
    jpeg_calc_output_dimensions(jpeg);
    if (!width || !height ||
        x >= jpeg->output_width || width > jpeg->output_width - x ||
        y >= jpeg->output_height || height > jpeg->output_height - y ||
        (uint64_t)width * height * 3 > capacity) {
        snprintf(message, message_size, "Invalid JPEG window or reserved output");
        goto cleanup;
    }
    decode_progress((j_common_ptr)jpeg);
    jpeg_start_decompress(jpeg);
    if (entropy_length && width < jpeg->output_width) {
        /* For 4:2:2 include one neighboring chroma sample on each side.
           libjpeg rounds the left edge down to an iMCU boundary, preserving
           the even/odd phase of the horizontal interpolation. */
        JDIMENSION guard = jpeg->max_h_samp_factor == 2 ? 2 : 0;
        JDIMENSION left = x > guard ? x - guard : 0;
        JDIMENSION right = x + width + guard;
        if (right > jpeg->output_width) right = jpeg->output_width;
        JDIMENSION span = right - left;
        jpeg_crop_scanline(jpeg, &left, &span);
        if (left > x || span != jpeg->output_width ||
            (uint64_t)left + span != right) {
            snprintf(message, message_size, "Invalid JPEG crop alignment");
            goto cleanup;
        }
        x -= left;
    }
    /* jpeg_skip_scanlines entropy-decodes skipped MCUs without invoking the
       progress monitor. Bound each skip to keep cancellation responsive. */
    while (jpeg->output_scanline < y) {
        decode_progress((j_common_ptr)jpeg);
        JDIMENSION count = y - jpeg->output_scanline;
        if (count > 128) count = 128;
        if (jpeg_skip_scanlines(jpeg, count) != count) {
            snprintf(message, message_size, "Incomplete JPEG scanline skip");
            goto cleanup;
        }
    }
    /* Discard alignment and chroma context at the edges. Allocate the
       one scratch row in the libjpeg pool so longjmp cleanup frees it too. */
    JSAMPROW scratch = NULL;
    if (width != jpeg->output_width) {
        scratch = (*jpeg->mem->alloc_sarray)((j_common_ptr)jpeg, JPOOL_IMAGE,
                                            jpeg->output_width * 3, 1)[0];
    }
    while (jpeg->output_scanline < y + height) {
        decode_progress((j_common_ptr)jpeg);
        unsigned char *dest = output + (size_t)(jpeg->output_scanline - y) * width * 3;
        JSAMPROW row = scratch ? scratch : dest;
        if (jpeg_read_scanlines(jpeg, &row, 1) != 1) {
            snprintf(message, message_size, "Incomplete JPEG scanline");
            goto cleanup;
        }
        if (scratch) memcpy(dest, scratch + (size_t)x * 3, (size_t)width * 3);
    }
    if (jpeg->output_scanline == jpeg->output_height) jpeg_finish_decompress(jpeg);
    error->status = 0;

cleanup:
    status = error->status;
    jpeg_destroy_decompress(jpeg);
    free(error);
    free(jpeg);
    return status;
}
