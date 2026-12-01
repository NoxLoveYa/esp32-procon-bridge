/*
 * Debug build only (env `esp32debug`, -DPROCON_DEBUG_LOG=1): routes the ESP-IDF log output, which
 * carries the Bluedroid trace of every layer, into LOG frames (PROTOCOL.md 0x22) so the PC bridge
 * prints it. The normal build compiles this file to nothing.
 */
#pragma once

#ifndef PROCON_DEBUG_LOG
#define PROCON_DEBUG_LOG 0
#endif

#include <stdbool.h>

#if PROCON_DEBUG_LOG
/* Install the esp_log vprintf hook and start the drain task. Call after link_init(). */
void debug_log_start(void);
/* The stack's trace on (DEBUG, the connection set-up) or off (WARN, while streaming). */
void debug_log_trace(bool on);
#else
static inline void debug_log_start(void) {}
static inline void debug_log_trace(bool on) { (void)on; }
#endif
