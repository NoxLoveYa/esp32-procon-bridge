/*
 * Pro Controller report logic: builds 0x30 / 0x21 input reports and answers the Switch's
 * output report 0x01 subcommands. Pure C, no ESP-IDF dependency (unit tested on the host).
 *
 * Reports are handled WITHOUT their report-ID byte. Bluedroid strips it on receive and adds it
 * on send (report_id argument), so every buffer here starts at the byte after the ID:
 *
 *   input report body (48 bytes)
 *     [0]      timer
 *     [1]      battery / connection
 *     [2..4]   buttons (right, shared, left)
 *     [5..7]   left stick,  [8..10] right stick
 *     [11]     vibrator input byte
 *     0x30:    [12..47] IMU, 3 samples x (accel XYZ, gyro XYZ) int16 LE
 *     0x21:    [12] ack, [13] subcommand id, [14..47] reply data
 *
 *   output report 0x01 body:  [0] packet number, [1..8] rumble, [9] subcommand id, [10..] arguments
 *   output report 0x10 body:  [0] packet number, [1..8] rumble
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define PRO_REPORT_LEN 48 /* body length of every input report we send */

/* Same layout as the INPUT frame payload of PROTOCOL.md. */
typedef struct {
    uint8_t buttons[3];
    uint8_t lstick[3];
    uint8_t rstick[3];
    uint8_t imu[36];
} pro_input_t;

typedef struct {
    uint8_t bd_addr[6];
    uint8_t mode;          /* input report mode from subcommand 0x03; 0 = none yet */
    uint32_t mode_set_ms;
    uint8_t player_lights; /* last argument of subcommand 0x30 */
    bool lights_set;       /* a non-zero player-light value has arrived */
    bool imu_enabled;
    bool vibration_enabled;
    bool rumble_valid;
    uint8_t rumble[8];     /* last rumble bytes reported */
} pro_t;

typedef struct {
    bool has_reply;
    uint8_t reply_id;                 /* 0x21 */
    uint8_t reply[PRO_REPORT_LEN];
    bool rumble_changed;
    uint8_t rumble[8];
    bool lights_changed;
    bool request_disconnect;          /* subcommand 0x06 arg 0 */
    int subcommand;                   /* subcommand id handled, -1 if none */
} pro_result_t;

void pro_init(pro_t *p, const uint8_t bd_addr[6]);

/* A new connection starts: forget everything the previous Switch session set. */
void pro_session_reset(pro_t *p);

/* No buttons, sticks centered, IMU at rest: gyro 0, accel (-688, 0, 4038) in all 3 samples. */
void pro_input_neutral(pro_input_t *in);

/* Gyro scaling modes (PROTOCOL.md CONFIG key 0x03). */
#define PRO_GYRO_NONE 0   /* gyro as received */
#define PRO_GYRO_OVER 1   /* x elapsed/15 only when elapsed is above 15 ms */
#define PRO_GYRO_ALWAYS 2 /* x elapsed/15 always: below 15 ms it scales down */

/*
 * Standard full report 0x30 body. elapsed_us is the time this report stands for, i.e. since the
 * previous one really sent (see pro_elapsed_us). The gyro of each sample is multiplied by
 * elapsed_us / 15000 (rounded, saturated to int16, accel untouched) according to gyro_mode,
 * because the Switch assumes 15 ms of motion per report. The IMU samples are written newest first
 * when PROCON_IMU_NEWEST_FIRST is 1 (INPUT frames: oldest first). The stored INPUT frame is never
 * changed.
 */
void pro_build_full(const pro_t *p, const pro_input_t *in, uint8_t timer, uint32_t elapsed_us,
                    uint8_t gyro_mode, uint8_t out[PRO_REPORT_LEN]);

/*
 * Real time a report built at now_us stands for: now_us - last_sent_us, capped at
 * PROCON_IMU_ELAPSED_MAX_MS. nominal_us is returned when nothing was sent yet (last_sent_us 0).
 * Times are esp_timer microseconds truncated to 32 bits.
 */
uint32_t pro_elapsed_us(uint32_t now_us, uint32_t last_sent_us, uint32_t nominal_us);

/*
 * Handle an output report from the Switch. report_id is 0x01 or 0x10; anything else is ignored.
 * Fills res: an optional 0x21 reply, a rumble change, player-light change.
 */
void pro_handle_output(pro_t *p, uint8_t report_id, const uint8_t *data, size_t len,
                       const pro_input_t *in, uint8_t timer, uint32_t now_ms, pro_result_t *res);

/* True once the handshake is done and the fast 0x30 stream may start. */
bool pro_streaming_ready(const pro_t *p, uint32_t now_ms);
