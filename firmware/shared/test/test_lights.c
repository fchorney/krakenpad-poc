// Host checks of lights.h: run.sh.
#include <assert.h>
#include <stdio.h>
#include <string.h>

#include "lights.h"

int main(void) {
    uint8_t b[KP_LIGHTS_LEN];
    kp_lights_default(b);
    assert(sizeof(b) == 14 && kp_lights_valid(b));

    // The default correction changes nothing, at every level.
    static kp_corr_t t;
    kp_corr_build(&t, b + KP_LIGHTS_PANEL);
    for (int v = 0; v < 256; v++) {
        uint8_t px[6] = {(uint8_t)v, (uint8_t)(255 - v), 7, (uint8_t)v, (uint8_t)v, (uint8_t)v};
        uint8_t want[6];
        memcpy(want, px, 6);
        kp_corr_apply(&t, px, 2);
        assert(memcmp(px, want, 6) == 0);
    }

    // Gain scales one channel; gamma keeps the ends and darkens the middle.
    uint8_t c[KP_CORR_LEN] = {255, 128, 0, 100, 22};
    kp_corr_build(&t, c);
    uint8_t white[3] = {255, 255, 255};
    kp_corr_apply(&t, white, 1);
    assert(white[0] == 255 && white[1] == 128 && white[2] == 0);
    uint8_t mid[3] = {128, 128, 128};
    kp_corr_apply(&t, mid, 1);
    assert(mid[0] == 56 && mid[1] == 28 && mid[2] == 0);

    // Saturation 0 is the pixel's brightness; 200 clamps.
    uint8_t grey[KP_CORR_LEN] = {255, 255, 255, 0, 10};
    kp_corr_build(&t, grey);
    uint8_t red[3] = {255, 0, 0};
    kp_corr_apply(&t, red, 1);
    assert(red[0] == 76 && red[1] == 76 && red[2] == 76);
    grey[KP_CORR_SAT] = 200;
    kp_corr_build(&t, grey);
    uint8_t pink[3] = {250, 100, 100};
    kp_corr_apply(&t, pink, 1);
    assert(pink[0] == 255 && pink[1] == 55 && pink[2] == 55);

    // BRG: blue goes first.
    uint8_t rgb[3] = {1, 2, 3}, wire[3];
    kp_order_apply(KP_ORDER_BRG, rgb, wire);
    assert(wire[0] == 3 && wire[1] == 1 && wire[2] == 2);

    b[KP_LIGHTS_ORDER] = KP_ORDER_COUNT;
    assert(!kp_lights_valid(b));
    kp_lights_default(b);
    b[KP_LIGHTS_UG + KP_CORR_GAMMA] = 9;
    assert(!kp_lights_valid(b));
    b[KP_LIGHTS_UG + KP_CORR_GAMMA] = 10;
    b[KP_CORR_SAT] = 201;
    assert(!kp_lights_valid(b));

    puts("lights: ok");
    return 0;
}
