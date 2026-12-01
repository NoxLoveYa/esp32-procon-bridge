//! CRC-8: polynomial 0x07, init 0x00, no reflection, no final XOR.

/// One table lookup per byte instead of 8 shifts. Built at compile time.
pub const CRC_TABLE: [u8; 256] = make_crc_table();

const fn make_crc_table() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u8;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

/// Continue a CRC from `crc` over `data` (`crc8_update(0, d)` is the plain CRC).
pub const fn crc8_update(mut crc: u8, data: &[u8]) -> u8 {
    let mut i = 0;
    while i < data.len() {
        crc = CRC_TABLE[(crc ^ data[i]) as usize];
        i += 1;
    }
    crc
}

/// CRC-8 of `data` starting from 0.
pub const fn crc8(data: &[u8]) -> u8 {
    crc8_update(0, data)
}
