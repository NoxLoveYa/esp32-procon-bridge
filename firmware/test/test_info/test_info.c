#include <stdint.h>
#include <string.h>
#include <unity.h>

#include "crc8.h"
#include "frame_parser.h"
#include "info.h"
#include "protocol.h"

/* The example frames of docs/PROTOCOL.md (V2-DESIGN 4.4), checked against the Rust encoder
 * (app/crates/procon-protocol/src/info.rs, `info::tests`). */
static const uint8_t RUST_FRAME[44] = {
    0xA5, 0x5A, 0x25, 0x27, 0x01, 0x02, 0x00, 0x04, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00, 0x2D,
    0x01, 0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21, 0x0C, 0x65, 0x73, 0x70, 0x33, 0x32, 0x2D, 0x64,
    0x65, 0x76, 0x6B, 0x69, 0x74, 0x07, 0x38, 0x39, 0x35, 0x30, 0x62, 0x38, 0x34, 0x7A,
};
static const uint8_t C_FRAME[37] = {
    0xA5, 0x5A, 0x25, 0x20, 0x01, 0x01, 0x00, 0x03, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00, 0x2D,
    0x01, 0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21, 0x0C, 0x65, 0x73, 0x70, 0x33, 0x32, 0x2D, 0x64,
    0x65, 0x76, 0x6B, 0x69, 0x74, 0x00, 0xC6,
};
static const uint8_t ADDR[6] = {0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21};

typedef struct {
    int count;
    uint8_t type;
    uint8_t len;
    uint8_t payload[FRAME_MAX_PAYLOAD];
} sink_t;

static sink_t sink;

static void on_frame(uint8_t type, const uint8_t *payload, uint8_t len, void *user)
{
    sink_t *s = user;
    s->count++;
    s->type = type;
    s->len = len;
    memcpy(s->payload, payload, len);
}

void setUp(void)
{
    memset(&sink, 0, sizeof(sink));
}

void tearDown(void) {}

static info_t c_info(void)
{
    info_t i;
    memset(&i, 0, sizeof(i));
    i.implementation = PROTO_INFO_IMPL_C;
    i.version[0] = 0;
    i.version[1] = 3;
    i.version[2] = 0;
    i.capabilities = PROTO_INFO_CAP_CLASSIC_HID;
    i.chip = PROTO_INFO_CHIP_ESP32;
    i.chip_revision = 301;
    memcpy(i.bd_addr, ADDR, 6);
    i.board_id = "esp32-devkit";
    i.build_tag = "";
    return i;
}

/* info_pack + frame_encode, the way link_send_info sends it. Returns the frame length. */
static size_t encode(const info_t *info, uint8_t *frame)
{
    uint8_t payload[PROTO_INFO_MAX_LEN];
    size_t n = info_pack(info, payload);
    if (n == 0) {
        return 0;
    }
    return frame_encode(PROTO_TYPE_INFO, payload, (uint8_t)n, frame);
}

void test_c_example_frame_is_byte_exact(void)
{
    info_t i = c_info();
    uint8_t frame[FRAME_MAX_LEN];
    size_t n = encode(&i, frame);
    TEST_ASSERT_EQUAL(sizeof(C_FRAME), n);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(C_FRAME, frame, sizeof(C_FRAME));
}

void test_rust_example_frame_is_byte_exact(void)
{
    /* The encoder is shared by both implementations: the Rust frame differs in the fields only. */
    info_t i = c_info();
    i.implementation = 2;
    i.version[1] = 4;
    i.build_tag = "8950b84";
    uint8_t frame[FRAME_MAX_LEN];
    size_t n = encode(&i, frame);
    TEST_ASSERT_EQUAL(sizeof(RUST_FRAME), n);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(RUST_FRAME, frame, sizeof(RUST_FRAME));
}

void test_a_null_build_tag_is_an_empty_one(void)
{
    info_t i = c_info();
    i.build_tag = NULL;
    uint8_t frame[FRAME_MAX_LEN];
    size_t n = encode(&i, frame);
    TEST_ASSERT_EQUAL(sizeof(C_FRAME), n);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(C_FRAME, frame, sizeof(C_FRAME));
}

void test_payload_fields_sit_at_the_documented_offsets(void)
{
    info_t i = c_info();
    i.build_flags = PROTO_INFO_BUILD_DEBUG | PROTO_INFO_BUILD_DIRTY;
    i.capabilities = PROTO_INFO_CAP_CLASSIC_HID | PROTO_INFO_CAP_DEBUG_CMDS | PROTO_INFO_CAP_STATUS_LED;
    i.chip_revision = 0x0102;
    i.build_tag = "abc1234-dirty";
    uint8_t p[PROTO_INFO_MAX_LEN];
    size_t n = info_pack(&i, p);
    TEST_ASSERT_EQUAL(20 + 12 + 13, n);
    TEST_ASSERT_EQUAL_HEX8(PROTO_INFO_LAYOUT, p[0]);
    TEST_ASSERT_EQUAL_HEX8(PROTO_INFO_IMPL_C, p[1]);
    TEST_ASSERT_EQUAL_HEX8(0, p[2]);
    TEST_ASSERT_EQUAL_HEX8(3, p[3]);
    TEST_ASSERT_EQUAL_HEX8(0, p[4]);
    TEST_ASSERT_EQUAL_HEX8(0x03, p[5]);
    TEST_ASSERT_EQUAL_HEX8(0x07, p[6]); /* capabilities, little endian */
    TEST_ASSERT_EQUAL_HEX8(0x00, p[7]);
    TEST_ASSERT_EQUAL_HEX8(PROTO_REVISION, p[8]);
    TEST_ASSERT_EQUAL_HEX8(PROTO_INFO_CHIP_ESP32, p[9]);
    TEST_ASSERT_EQUAL_HEX8(0x02, p[10]); /* chip revision, little endian */
    TEST_ASSERT_EQUAL_HEX8(0x01, p[11]);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(ADDR, &p[12], 6);
    TEST_ASSERT_EQUAL(12, p[18]);
    TEST_ASSERT_EQUAL_MEMORY("esp32-devkit", &p[19], 12);
    TEST_ASSERT_EQUAL(13, p[19 + 12]);
    TEST_ASSERT_EQUAL_MEMORY("abc1234-dirty", &p[20 + 12], 13);
}

void test_the_protocol_revision_is_two(void)
{
    TEST_ASSERT_EQUAL(2, PROTO_REVISION);
    TEST_ASSERT_EQUAL_HEX8(0x25, PROTO_TYPE_INFO);
    TEST_ASSERT_EQUAL_HEX8(0x03, PROTO_CMD_REQUEST_INFO);
}

void test_the_frame_crc_covers_type_len_and_payload(void)
{
    info_t i = c_info();
    i.build_tag = "8950b84";
    uint8_t frame[FRAME_MAX_LEN];
    size_t n = encode(&i, frame);
    TEST_ASSERT_TRUE(n > 5);
    TEST_ASSERT_EQUAL_HEX8(crc8_update(0, &frame[2], n - 3), frame[n - 1]);
    TEST_ASSERT_EQUAL(n - 5, frame[3]);
}

void test_a_board_id_of_32_bytes_and_a_tag_of_32_bytes_fit(void)
{
    info_t i = c_info();
    i.board_id = "a1-b2-c3-d4-e5-f6-g7-h8-i9-j0-k1";
    i.build_tag = "0123456789abcdef0123456789abcdef";
    TEST_ASSERT_EQUAL(32, strlen(i.board_id));
    TEST_ASSERT_EQUAL(32, strlen(i.build_tag));
    uint8_t frame[FRAME_MAX_LEN];
    size_t n = encode(&i, frame);
    TEST_ASSERT_EQUAL(4 + PROTO_INFO_MAX_LEN + 1, n);
    TEST_ASSERT_EQUAL(84, frame[3]);
}

void test_bad_board_ids_are_refused(void)
{
    uint8_t p[PROTO_INFO_MAX_LEN];
    memset(p, 0xEE, sizeof(p));
    const char *bad[] = {
        "",                                   /* empty */
        "Esp32",                              /* upper case */
        "esp_32",                             /* underscore */
        "esp 32",                             /* space */
        "esp32-devkit-with-a-much-too-long-name", /* 38 bytes */
        "a1-b2-c3-d4-e5-f6-g7-h8-i9-j0-k1x",  /* 33 bytes */
        "esp\xC3\xA9",                        /* not ASCII */
    };
    for (size_t k = 0; k < sizeof(bad) / sizeof(bad[0]); k++) {
        info_t i = c_info();
        i.board_id = bad[k];
        TEST_ASSERT_EQUAL_MESSAGE(0, info_pack(&i, p), bad[k]);
    }
    info_t i = c_info();
    i.board_id = NULL;
    TEST_ASSERT_EQUAL(0, info_pack(&i, p));
    TEST_ASSERT_EQUAL_HEX8(0xEE, p[0]); /* nothing written on a refusal */
}

void test_bad_build_tags_are_refused(void)
{
    uint8_t p[PROTO_INFO_MAX_LEN];
    const char *bad[] = {
        "tab\there",                              /* control character */
        "caf\xC3\xA9",                            /* not ASCII */
        "0123456789abcdef0123456789abcdef0",      /* 33 bytes */
        "\x7F",                                   /* DEL */
    };
    for (size_t k = 0; k < sizeof(bad) / sizeof(bad[0]); k++) {
        info_t i = c_info();
        i.build_tag = bad[k];
        TEST_ASSERT_EQUAL(0, info_pack(&i, p));
    }
    info_t ok = c_info();
    ok.build_tag = " ~"; /* the printable range ends are fine */
    TEST_ASSERT_EQUAL(20 + 12 + 2, info_pack(&ok, p));
}

void test_reserved_flag_and_capability_bits_are_refused(void)
{
    uint8_t p[PROTO_INFO_MAX_LEN];
    info_t i = c_info();
    i.build_flags = 0x04;
    TEST_ASSERT_EQUAL(0, info_pack(&i, p));
    i = c_info();
    i.capabilities = 0x0008;
    TEST_ASSERT_EQUAL(0, info_pack(&i, p));
    TEST_ASSERT_EQUAL(0, info_pack(NULL, p));
    i = c_info();
    TEST_ASSERT_EQUAL(0, info_pack(&i, NULL));
}

void test_the_build_identity_packs_into_a_valid_info(void)
{
    /* What link_send_info reports (info.h defaults): the build must produce a frame the app accepts. */
    info_t i = c_info();
    i.version[0] = INFO_FW_MAJOR;
    i.version[1] = INFO_FW_MINOR;
    i.version[2] = INFO_FW_PATCH;
    i.board_id = PROCON_BOARD_ID;
    i.build_tag = PROCON_BUILD_TAG;
    i.build_flags = PROCON_BUILD_DIRTY ? PROTO_INFO_BUILD_DIRTY : 0;
    uint8_t p[PROTO_INFO_MAX_LEN];
    TEST_ASSERT_TRUE(info_pack(&i, p) >= 21);
    TEST_ASSERT_EQUAL_STRING("esp32-devkit", PROCON_BOARD_ID);
    TEST_ASSERT_EQUAL(0, INFO_FW_MAJOR);
    TEST_ASSERT_EQUAL(3, INFO_FW_MINOR);
    TEST_ASSERT_EQUAL(0, INFO_FW_PATCH);
}

void test_command_info_frame_is_the_documented_six_bytes(void)
{
    static const uint8_t expected[6] = {0xA5, 0x5A, 0x11, 0x01, 0x03, 0xD5};
    uint8_t cmd = PROTO_CMD_REQUEST_INFO;
    uint8_t frame[FRAME_MAX_LEN];
    size_t n = frame_encode(PROTO_TYPE_COMMAND, &cmd, 1, frame);
    TEST_ASSERT_EQUAL(sizeof(expected), n);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, frame, sizeof(expected));
}

void test_the_firmware_parser_delivers_command_info(void)
{
    /* COMMAND 0x03 reaches bt_hid_on_command through the same parser as every other command. */
    frame_parser_t parser;
    frame_parser_init(&parser, on_frame, &sink);
    static const uint8_t frame[6] = {0xA5, 0x5A, 0x11, 0x01, 0x03, 0xD5};
    frame_parser_feed(&parser, frame, sizeof(frame), 0);
    TEST_ASSERT_EQUAL(1, sink.count);
    TEST_ASSERT_EQUAL_HEX8(PROTO_TYPE_COMMAND, sink.type);
    TEST_ASSERT_EQUAL(1, sink.len);
    TEST_ASSERT_EQUAL_HEX8(PROTO_CMD_REQUEST_INFO, sink.payload[0]);
    TEST_ASSERT_EQUAL(0, parser.stats.bad_crc + parser.stats.bad_header);
}

int main(void)
{
    UNITY_BEGIN();
    RUN_TEST(test_c_example_frame_is_byte_exact);
    RUN_TEST(test_rust_example_frame_is_byte_exact);
    RUN_TEST(test_a_null_build_tag_is_an_empty_one);
    RUN_TEST(test_payload_fields_sit_at_the_documented_offsets);
    RUN_TEST(test_the_protocol_revision_is_two);
    RUN_TEST(test_the_frame_crc_covers_type_len_and_payload);
    RUN_TEST(test_a_board_id_of_32_bytes_and_a_tag_of_32_bytes_fit);
    RUN_TEST(test_bad_board_ids_are_refused);
    RUN_TEST(test_bad_build_tags_are_refused);
    RUN_TEST(test_reserved_flag_and_capability_bits_are_refused);
    RUN_TEST(test_the_build_identity_packs_into_a_valid_info);
    RUN_TEST(test_command_info_frame_is_the_documented_six_bytes);
    RUN_TEST(test_the_firmware_parser_delivers_command_info);
    return UNITY_END();
}
