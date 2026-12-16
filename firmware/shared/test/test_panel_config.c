// Host check of ../panel_config.h: the CRC against zlib's, the defaults' CRC
// that both firmwares and the SDK must agree on, and the 'W' validity rule.
// Built as C and as C++, because the panel compiles the header as one and the
// master as the other.
//
//   firmware/shared/test/run.sh
#include <stdio.h>
#include <string.h>
#include "panel_config.h"

#define DEFAULT_W_CRC 0xCC968956u

static int failures = 0;

static void check(bool ok, const char *what) {
    printf("  %s  %s\n", ok ? "ok  " : "FAIL", what);
    if (!ok) failures++;
}

int main(void) {
    // zlib.crc32(b"123456789"), the standard check value
    const uint8_t check_str[] = "123456789";
    check(kp_crc32_from(0, check_str, 9) == 0xCBF43926u, "CRC-32 check value 0xCBF43926");

    // Split across calls, as kp_w_crc does
    check(kp_crc32_from(kp_crc32_from(0, check_str, 4), check_str + 4, 5) == 0xCBF43926u,
          "CRC-32 continued across two calls");

    // Defaults: 930/905/960, populated + enabled, on every channel. The values
    // are checked against zlib.crc32 of the same bytes (see below).
    uint8_t cfg[KP_PANEL_CFG_LEN];
    kp_panel_cfg_default(cfg);
    // 930 | 905 << 10 | 960 << 20 | 3 << 30 = 0xFC0E27A2
    const uint8_t ch_default[KP_CH_LEN] = {0xA2, 0x27, 0x0E, 0xFC};
    const uint8_t set_default[KP_SET_LEN] = {0, 2, 10, 1, 20, 40, 0x2C, 0x01};
    bool layout = memcmp(cfg + KP_CHANNELS_LEN, set_default, KP_SET_LEN) == 0;
    for (int i = 0; i < KP_NUM_FSR; i++)
        layout = layout && memcmp(cfg + i * KP_CH_LEN, ch_default, KP_CH_LEN) == 0;
    check(layout, "default bytes: channels, then settings");
    check(kp_w_crc(cfg) == DEFAULT_W_CRC, "default 'W' CRC");
    check(kp_panel_cfg_bad_channel(cfg) == -1, "defaults are valid");
    check(kp_settings_valid(cfg + KP_CHANNELS_LEN), "default settings are valid");

    // The rule: release < press <= re-press <= 1000.
    uint8_t ch[KP_CH_LEN];
    const struct { kp_channel_t c; bool ok; const char *what; } rules[] = {
        {{999, 998, 1000, 0}, true,  "release < press < re-press <= 1000: valid"},
        {{1000, 999, 1000, 3}, true, "all at the top: valid"},
        {{1, 0, 1, 3}, true,         "press 1, release 0: valid"},
        {{1001, 400, 1001, 3}, false, "press 1001: invalid"},
        {{500, 400, 1001, 3}, false, "re-press 1001: invalid"},
        {{500, 400, 499, 3}, false,  "re-press below press: invalid"},
        {{500, 500, 600, 3}, false,  "release == press: invalid"},
        {{500, 600, 700, 3}, false,  "release > press: invalid"},
    };
    for (unsigned i = 0; i < sizeof(rules) / sizeof(rules[0]); i++) {
        kp_channel_put(ch, rules[i].c);
        kp_channel_t back = kp_channel_get(ch);
        check(kp_channel_valid(ch) == rules[i].ok && back.press == rules[i].c.press &&
              back.release == rules[i].c.release && back.repress == rules[i].c.repress &&
              back.flags == rules[i].c.flags, rules[i].what);
    }

    kp_panel_cfg_default(cfg);
    kp_channel_put(cfg + 2 * KP_CH_LEN, (kp_channel_t){5, 5, 5, 3});
    check(kp_panel_cfg_bad_channel(cfg) == 2, "first bad channel reported (2)");

    uint8_t set[KP_SET_LEN];
    kp_settings_default(set); set[KP_SET_FLAGS] = 2;
    check(!kp_settings_valid(set), "reserved settings flag: invalid");
    kp_settings_default(set); set[KP_SET_PULSE_MS] = 0;
    check(!kp_settings_valid(set), "pulse 0: invalid");
    kp_settings_default(set); kp_put_u16(set + KP_SET_REST, 1001);
    check(!kp_settings_valid(set), "rest level 1001: invalid");

    // Calibrated <-> raw. 0 is the tare, 1000 is full scale.
    check(kp_cal_to_raw(0, 100) == 100, "cal 0 at tare 100 -> raw 100");
    check(kp_cal_to_raw(1000, 100) == 4095, "cal 1000 at tare 100 -> raw 4095");
    check(kp_cal_to_raw(930, 100) == 3816, "cal 930 at tare 100 -> raw 3816");
    check(kp_cal_to_raw(905, 100) == 3716, "cal 905 at tare 100 -> raw 3716");
    // A high threshold barely moves with the tare: 50 counts of tare -> 5 raw.
    check(kp_cal_to_raw(900, 100) - kp_cal_to_raw(900, 50) == 5,
          "cal 900: tares 100 and 50 give raw 5 apart");
    check(kp_raw_to_cal(100, 100) == 0, "raw at the tare -> cal 0");
    check(kp_raw_to_cal(4095, 100) == 1000, "raw 4095 -> cal 1000");
    check(kp_raw_to_cal(90, 100) == -2, "below the tare -> negative");
    // The panel's raw comparison and a host's calibrated one agree exactly.
    bool agree = true;
    for (uint16_t tare = 0; tare <= 1000 && agree; tare += 7)
        for (uint16_t cal = 0; cal <= KP_CAL_MAX && agree; cal += 13) {
            uint16_t thr = kp_cal_to_raw(cal, tare);
            agree = kp_raw_to_cal(thr, tare) >= (int16_t)cal &&
                    (thr == tare || kp_raw_to_cal((uint16_t)(thr - 1), tare) < (int16_t)cal);
        }
    check(agree, "raw >= cal_to_raw(c) exactly when raw_to_cal(raw) >= c");

    printf("%s\n", failures ? "FAILED" : "all passed");
    return failures != 0;
}
