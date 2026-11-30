#include "rt_config.h"

#include "config.h"
#include "protocol.h"

void rtcfg_defaults(rtcfg_t *c)
{
    c->min_gap_ms = PROCON_CFG_MIN_GAP_MS;
    c->send_mode = PROCON_CFG_SEND_MODE;
    c->gyro_mode = PROCON_CFG_GYRO_MODE;
    c->allow_sniff = PROCON_CFG_ALLOW_SNIFF;
}

bool rtcfg_valid(uint8_t key, uint16_t value)
{
    switch (key) {
    case PROTO_CFG_MIN_GAP:
        return value >= RTCFG_MIN_GAP_MIN && value <= RTCFG_MIN_GAP_MAX;
    case PROTO_CFG_SEND_MODE:
        return value <= RTCFG_SEND_MODE_MAX;
    case PROTO_CFG_GYRO_MODE:
        return value <= RTCFG_GYRO_MODE_MAX;
    case PROTO_CFG_ALLOW_SNIFF:
        return value <= RTCFG_ALLOW_SNIFF_MAX;
    default:
        return false;
    }
}

rtcfg_result_t rtcfg_apply(rtcfg_t *c, uint8_t key, uint16_t value)
{
    if (key == PROTO_CFG_RESET) {
        rtcfg_defaults(c);
        return RTCFG_RESET;
    }
    if (!rtcfg_valid(key, value)) {
        return RTCFG_REJECTED;
    }
    switch (key) {
    case PROTO_CFG_MIN_GAP:
        c->min_gap_ms = value;
        break;
    case PROTO_CFG_SEND_MODE:
        c->send_mode = (uint8_t)value;
        break;
    case PROTO_CFG_GYRO_MODE:
        c->gyro_mode = (uint8_t)value;
        break;
    case PROTO_CFG_ALLOW_SNIFF:
        c->allow_sniff = (uint8_t)value;
        break;
    }
    return RTCFG_SET;
}

bool rtcfg_get(const rtcfg_t *c, uint8_t key, uint16_t *value)
{
    switch (key) {
    case PROTO_CFG_MIN_GAP:
        *value = c->min_gap_ms;
        return true;
    case PROTO_CFG_SEND_MODE:
        *value = c->send_mode;
        return true;
    case PROTO_CFG_GYRO_MODE:
        *value = c->gyro_mode;
        return true;
    case PROTO_CFG_ALLOW_SNIFF:
        *value = c->allow_sniff;
        return true;
    default:
        return false;
    }
}

void rtcfg_sanitize(rtcfg_t *c)
{
    rtcfg_t d;
    rtcfg_defaults(&d);
    if (!rtcfg_valid(PROTO_CFG_MIN_GAP, c->min_gap_ms)) {
        c->min_gap_ms = d.min_gap_ms;
    }
    if (!rtcfg_valid(PROTO_CFG_SEND_MODE, c->send_mode)) {
        c->send_mode = d.send_mode;
    }
    if (!rtcfg_valid(PROTO_CFG_GYRO_MODE, c->gyro_mode)) {
        c->gyro_mode = d.gyro_mode;
    }
    if (!rtcfg_valid(PROTO_CFG_ALLOW_SNIFF, c->allow_sniff)) {
        c->allow_sniff = d.allow_sniff;
    }
}
