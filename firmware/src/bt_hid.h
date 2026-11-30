/*
 * Bluetooth Classic HID device that presents itself as a Nintendo Switch Pro Controller.
 */
#pragma once

#include <stdint.h>

#include "esp_err.h"

/* Bring up the controller, Bluedroid and the HID device, then pair or reconnect. */
esp_err_t bt_hid_start(void);

/* INPUT frame payload (45 bytes) from the PC: stores and time-stamps it. Does not wake the send
 * task: call bt_hid_on_input_end() once after the frames of one serial read are handled. */
void bt_hid_on_input(const uint8_t payload[45]);

/* Wake the send task after bt_hid_on_input() stored one or more frames. */
void bt_hid_on_input_end(void);

/* COMMAND frame value from the PC. */
void bt_hid_on_command(uint8_t command);

/* CONFIG frame from the PC: validate, apply, answer with a LOG line, persist. */
void bt_hid_on_config(uint8_t key, uint16_t value);

/* Send a STATUS frame with the current state. */
void bt_hid_status_push(void);
