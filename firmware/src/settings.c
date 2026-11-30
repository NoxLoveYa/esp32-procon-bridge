#include "settings.h"

#include <stdatomic.h>

#include "config.h"
#include "nvs.h"
#include "protocol.h"

#define NVS_NS "procon"

static const char *const k_nvs_key[RTCFG_KEY_COUNT] = {"c_gap", "c_mode", "c_gyro", "c_sniff"};
static const uint8_t k_key_id[RTCFG_KEY_COUNT] = {PROTO_CFG_MIN_GAP, PROTO_CFG_SEND_MODE, PROTO_CFG_GYRO_MODE,
                                                  PROTO_CFG_ALLOW_SNIFF};

static atomic_uint s_min_gap = PROCON_CFG_MIN_GAP_MS;
static atomic_uint s_send_mode = PROCON_CFG_SEND_MODE;
static atomic_uint s_gyro_mode = PROCON_CFG_GYRO_MODE;
static atomic_uint s_allow_sniff = PROCON_CFG_ALLOW_SNIFF;

/* Bit i: key k_key_id[i] was set explicitly and lives in NVS. Keys never set (or reset) follow the
 * config.h defaults of the running build. */
static atomic_uint s_saved_mask;
static atomic_bool s_dirty;

uint32_t settings_min_gap_ms(void)
{
    return atomic_load_explicit(&s_min_gap, memory_order_relaxed);
}

uint32_t settings_send_mode(void)
{
    return atomic_load_explicit(&s_send_mode, memory_order_relaxed);
}

uint32_t settings_gyro_mode(void)
{
    return atomic_load_explicit(&s_gyro_mode, memory_order_relaxed);
}

uint32_t settings_allow_sniff(void)
{
    return atomic_load_explicit(&s_allow_sniff, memory_order_relaxed);
}

void settings_get(rtcfg_t *out)
{
    out->min_gap_ms = (uint16_t)settings_min_gap_ms();
    out->send_mode = (uint8_t)settings_send_mode();
    out->gyro_mode = (uint8_t)settings_gyro_mode();
    out->allow_sniff = (uint8_t)settings_allow_sniff();
}

static void store(const rtcfg_t *c)
{
    atomic_store_explicit(&s_min_gap, c->min_gap_ms, memory_order_relaxed);
    atomic_store_explicit(&s_send_mode, c->send_mode, memory_order_relaxed);
    atomic_store_explicit(&s_gyro_mode, c->gyro_mode, memory_order_relaxed);
    atomic_store_explicit(&s_allow_sniff, c->allow_sniff, memory_order_relaxed);
}

void settings_load(void)
{
    rtcfg_t c;
    rtcfg_defaults(&c);

    nvs_handle_t h;
    if (nvs_open(NVS_NS, NVS_READONLY, &h) != ESP_OK) {
        return;
    }
    unsigned mask = 0;
    for (int i = 0; i < RTCFG_KEY_COUNT; i++) {
        uint16_t v;
        if (nvs_get_u16(h, k_nvs_key[i], &v) != ESP_OK || !rtcfg_valid(k_key_id[i], v)) {
            continue; /* absent, or out of range: keep the default */
        }
        rtcfg_apply(&c, k_key_id[i], v);
        mask |= 1u << i;
    }
    nvs_close(h);
    store(&c);
    atomic_store(&s_saved_mask, mask);
}

rtcfg_result_t settings_apply(uint8_t key, uint16_t value)
{
    rtcfg_t c;
    settings_get(&c);
    rtcfg_result_t r = rtcfg_apply(&c, key, value);
    if (r == RTCFG_REJECTED) {
        return r;
    }
    store(&c);
    if (r == RTCFG_RESET) {
        atomic_store(&s_saved_mask, 0);
    } else {
        for (int i = 0; i < RTCFG_KEY_COUNT; i++) {
            if (k_key_id[i] == key) {
                atomic_fetch_or(&s_saved_mask, 1u << i);
            }
        }
    }
    atomic_store(&s_dirty, true);
    return r;
}

void settings_persist(void)
{
    if (!atomic_exchange(&s_dirty, false)) {
        return;
    }
    nvs_handle_t h;
    if (nvs_open(NVS_NS, NVS_READWRITE, &h) != ESP_OK) {
        return;
    }
    rtcfg_t c;
    settings_get(&c);
    unsigned mask = atomic_load(&s_saved_mask);
    for (int i = 0; i < RTCFG_KEY_COUNT; i++) {
        if (mask & (1u << i)) {
            uint16_t v = 0;
            rtcfg_get(&c, k_key_id[i], &v);
            nvs_set_u16(h, k_nvs_key[i], v);
        } else {
            nvs_erase_key(h, k_nvs_key[i]); /* not found is fine */
        }
    }
    nvs_commit(h);
    nvs_close(h);
}
