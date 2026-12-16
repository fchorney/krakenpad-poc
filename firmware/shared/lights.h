// The pad's light settings: the block the master stores and USB carries
// (docs/USB_PROTOCOL.md → Get lights), its validity rule, its defaults and the
// colour correction math. Master only; panels never see it: the master
// corrects every colour before sending it. test/ checks it on the host.
#ifndef KRAKENPAD_LIGHTS_H
#define KRAKENPAD_LIGHTS_H

#include <math.h>
#include <stdbool.h>
#include <stdint.h>

#define KP_LIGHTS_VERSION   1

// One colour correction, 5 bytes: white balance as a gain per channel
// (255 = as sent), colour balance as a saturation in percent (100 = as sent,
// 0 = grey), then gamma in tenths (10 = 1.0 = as sent).
#define KP_CORR_LEN         5
#define KP_CORR_GAIN        0       // r, g, b
#define KP_CORR_SAT         3
#define KP_CORR_GAMMA       4
#define KP_SAT_MAX          200
#define KP_GAMMA_MIN        10
#define KP_GAMMA_MAX        40

// The block: the panels' correction, the underglow's, the underglow's stored
// colour (before correction), then the byte order its strips take.
#define KP_LIGHTS_PANEL     0
#define KP_LIGHTS_UG        KP_CORR_LEN
#define KP_LIGHTS_COLOR     (2 * KP_CORR_LEN)       // r, g, b
#define KP_LIGHTS_ORDER     (KP_LIGHTS_COLOR + 3)
#define KP_LIGHTS_LEN       (KP_LIGHTS_ORDER + 1)   // 14

// Which colour each of the three bytes on the wire is. BRG was measured on the
// first pad's strips (2026-10-05).
enum { KP_ORDER_RGB, KP_ORDER_RBG, KP_ORDER_GRB, KP_ORDER_GBR, KP_ORDER_BRG,
       KP_ORDER_BGR, KP_ORDER_COUNT };

static inline bool kp_corr_valid(const uint8_t *c) {
    return c[KP_CORR_SAT] <= KP_SAT_MAX && c[KP_CORR_GAMMA] >= KP_GAMMA_MIN &&
           c[KP_CORR_GAMMA] <= KP_GAMMA_MAX;
}

static inline bool kp_lights_valid(const uint8_t *b) {
    return kp_corr_valid(b + KP_LIGHTS_PANEL) && kp_corr_valid(b + KP_LIGHTS_UG) &&
           b[KP_LIGHTS_ORDER] < KP_ORDER_COUNT;
}

// No correction, and the underglow off.
static inline void kp_lights_default(uint8_t *b) {
    for (int i = 0; i < 2 * KP_CORR_LEN; i += KP_CORR_LEN) {
        b[i + 0] = b[i + 1] = b[i + 2] = 255;
        b[i + KP_CORR_SAT] = 100;
        b[i + KP_CORR_GAMMA] = 10;
    }
    b[KP_LIGHTS_COLOR] = b[KP_LIGHTS_COLOR + 1] = b[KP_LIGHTS_COLOR + 2] = 0;
    b[KP_LIGHTS_ORDER] = KP_ORDER_BRG;
}

// A correction made ready to apply: the gamma and gain curve per channel.
typedef struct {
    uint8_t sat;
    uint8_t lut[3][256];
} kp_corr_t;

static inline void kp_corr_build(kp_corr_t *t, const uint8_t *c) {
    t->sat = c[KP_CORR_SAT];
    const float gamma = c[KP_CORR_GAMMA] / 10.0f;
    for (int v = 0; v < 256; v++) {
        const float x = powf(v / 255.0f, gamma);
        for (int ch = 0; ch < 3; ch++)
            t->lut[ch][v] = (uint8_t)(x * c[KP_CORR_GAIN + ch] + 0.5f);
    }
}

// Corrects `n` RGB pixels in place: saturation about each pixel's own
// brightness (Rec. 601 weights), then gamma and gain per channel.
static inline void kp_corr_apply(const kp_corr_t *t, uint8_t *rgb, int n) {
    for (int i = 0; i < n; i++, rgb += 3) {
        const int y = (77 * rgb[0] + 150 * rgb[1] + 29 * rgb[2]) >> 8;
        for (int ch = 0; ch < 3; ch++) {
            int v = y + (rgb[ch] - y) * t->sat / 100;
            v = v < 0 ? 0 : v > 255 ? 255 : v;
            rgb[ch] = t->lut[ch][v];
        }
    }
}

// An RGB pixel as the three bytes to send, in the strip's order.
static inline void kp_order_apply(uint8_t order, const uint8_t *rgb, uint8_t *wire) {
    static const uint8_t from[KP_ORDER_COUNT][3] = {
        {0, 1, 2}, {0, 2, 1}, {1, 0, 2}, {1, 2, 0}, {2, 0, 1}, {2, 1, 0},
    };
    for (int i = 0; i < 3; i++) wire[i] = rgb[from[order][i]];
}

#endif
