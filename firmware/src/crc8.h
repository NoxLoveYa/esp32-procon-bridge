#pragma once

#include <stddef.h>
#include <stdint.h>

/* CRC-8, polynomial 0x07, no reflection, no final XOR. Start with crc = 0. */
uint8_t crc8_update(uint8_t crc, const uint8_t *data, size_t len);
