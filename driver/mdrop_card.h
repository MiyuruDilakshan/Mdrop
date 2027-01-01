// The interface between the Mdrop service and the card driver.
#pragma once

#include <initguid.h>

// {B1B0C2B4-6C0E-4E0B-8E52-3F7A54A9D1C6}
DEFINE_GUID(GUID_DEVINTERFACE_MDROP_CARD,
    0xb1b0c2b4, 0x6c0e, 0x4e0b, 0x8e, 0x52, 0x3f, 0x7a, 0x54, 0xa9, 0xd1, 0xc6);

#define MDROP_CARD_VERSION 1
#define MDROP_MAX_OPS 1024

// Output: MDROP_INFO.
#define IOCTL_MDROP_INFO CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800, METHOD_BUFFERED, FILE_READ_ACCESS | FILE_WRITE_ACCESS)
// Input and output: an array of MDROP_OP, done in order. The output holds what
// was read. Stops at the first poll that times out and fails with
// ERROR_SEM_TIMEOUT.
#define IOCTL_MDROP_RUN CTL_CODE(FILE_DEVICE_UNKNOWN, 0x801, METHOD_BUFFERED, FILE_READ_ACCESS | FILE_WRITE_ACCESS)
// Input: an array of MDROP_OP to run when the handle closes for any reason,
// including a crash. It must stop the card from using memory.
#define IOCTL_MDROP_SET_STOP CTL_CODE(FILE_DEVICE_UNKNOWN, 0x802, METHOD_BUFFERED, FILE_READ_ACCESS | FILE_WRITE_ACCESS)

enum MDROP_OP_KIND {
    MDROP_READ32 = 0,
    MDROP_WRITE32 = 1,
    MDROP_WRITE8 = 2,
    MDROP_SET_BITS = 3,   // register |= value
    MDROP_CLEAR_BITS = 4, // register &= ~value
    MDROP_POLL = 5,       // wait until (register & mask) == value
    MDROP_DELAY = 6,      // wait `value` microseconds
};

typedef struct _MDROP_OP {
    ULONG Kind;
    ULONG Offset;
    ULONG Value;
    ULONG Mask;
    ULONG TimeoutUs; // at most one second
} MDROP_OP;

typedef struct _MDROP_INFO {
    ULONG Version;
    ULONG BarBytes;
} MDROP_INFO;
