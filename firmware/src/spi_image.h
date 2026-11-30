/*
 * Virtual SPI flash of a Pro Controller, as served to subcommand 0x10 (SPI flash read).
 * Layout follows dekuNukem/Nintendo_Switch_Reverse_Engineering spi_flash_notes.md.
 * Pure C, no ESP-IDF dependency.
 */
#pragma once

#include <stdint.h>

#define SPI_READ_MAX 0x1D /* subcommand 0x10 returns at most 29 bytes */

/* Build the image. bd_addr (6 bytes, display order) seeds the serial number. */
void spi_image_init(const uint8_t bd_addr[6]);

/* Read len (<= SPI_READ_MAX) bytes at addr. Unmapped addresses read as 0xFF (erased flash). */
void spi_image_read(uint32_t addr, uint8_t len, uint8_t *out);
