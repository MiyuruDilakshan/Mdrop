// Gives one process, the Mdrop service, access to the Wi-Fi card's registers.
// It knows nothing about Wi-Fi. Its one safety job is to run a stop list when
// that process goes away, so the card never writes to memory it no longer owns.

#include <windows.h>
#include <winioctl.h>
#include <wdf.h>
#include "mdrop_card.h"

#define MAX_WAIT_US 1000000

typedef struct _CARD {
    PUCHAR Registers;
    ULONG RegisterBytes;
    WDFFILEOBJECT Owner;
    MDROP_OP Stop[MDROP_MAX_OPS];
    ULONG StopCount;
} CARD;
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(CARD, GetCard)

DRIVER_INITIALIZE DriverEntry;
static EVT_WDF_DRIVER_DEVICE_ADD DeviceAdd;
static EVT_WDF_DEVICE_PREPARE_HARDWARE PrepareHardware;
static EVT_WDF_DEVICE_RELEASE_HARDWARE ReleaseHardware;
static EVT_WDF_DEVICE_D0_EXIT D0Exit;
static EVT_WDF_DEVICE_FILE_CREATE FileCreate;
static EVT_WDF_FILE_CLEANUP FileCleanup;
static EVT_WDF_IO_QUEUE_IO_DEVICE_CONTROL DeviceControl;

NTSTATUS DriverEntry(PDRIVER_OBJECT driver, PUNICODE_STRING path)
{
    WDF_DRIVER_CONFIG config;
    WDF_DRIVER_CONFIG_INIT(&config, DeviceAdd);
    return WdfDriverCreate(driver, path, WDF_NO_OBJECT_ATTRIBUTES, &config, WDF_NO_HANDLE);
}

static NTSTATUS DeviceAdd(WDFDRIVER driver, PWDFDEVICE_INIT init)
{
    UNREFERENCED_PARAMETER(driver);

    WDF_PNPPOWER_EVENT_CALLBACKS power;
    WDF_PNPPOWER_EVENT_CALLBACKS_INIT(&power);
    power.EvtDevicePrepareHardware = PrepareHardware;
    power.EvtDeviceReleaseHardware = ReleaseHardware;
    power.EvtDeviceD0Exit = D0Exit;
    WdfDeviceInitSetPnpPowerEventCallbacks(init, &power);

    WDF_FILEOBJECT_CONFIG file;
    WDF_FILEOBJECT_CONFIG_INIT(&file, FileCreate, WDF_NO_EVENT_CALLBACK, FileCleanup);
    WdfDeviceInitSetFileObjectConfig(init, &file, WDF_NO_OBJECT_ATTRIBUTES);

    // One callback at a time, so `Owner` and the stop list need no lock.
    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, CARD);
    attributes.SynchronizationScope = WdfSynchronizationScopeDevice;
    attributes.ExecutionLevel = WdfExecutionLevelPassive;

    WDFDEVICE device;
    NTSTATUS status = WdfDeviceCreate(&init, &attributes, &device);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    WDF_IO_QUEUE_CONFIG queue;
    WDF_IO_QUEUE_CONFIG_INIT_DEFAULT_QUEUE(&queue, WdfIoQueueDispatchSequential);
    queue.EvtIoDeviceControl = DeviceControl;
    status = WdfIoQueueCreate(device, &queue, WDF_NO_OBJECT_ATTRIBUTES, WDF_NO_HANDLE);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    return WdfDeviceCreateDeviceInterface(device, &GUID_DEVINTERFACE_MDROP_CARD, NULL);
}

static NTSTATUS PrepareHardware(WDFDEVICE device, WDFCMRESLIST raw, WDFCMRESLIST translated)
{
    UNREFERENCED_PARAMETER(raw);
    CARD *card = GetCard(device);
    PHYSICAL_ADDRESS address = { 0 };
    ULONG bytes = 0;
    for (ULONG i = 0; i < WdfCmResourceListGetCount(translated); i++) {
        PCM_PARTIAL_RESOURCE_DESCRIPTOR resource = WdfCmResourceListGetDescriptor(translated, i);
        if (resource->Type == CmResourceTypeMemory && resource->u.Memory.Length > bytes) {
            address = resource->u.Memory.Start;
            bytes = resource->u.Memory.Length;
        }
    }
    if (bytes == 0) {
        return STATUS_DEVICE_CONFIGURATION_ERROR;
    }
    PVOID registers;
    NTSTATUS status = WdfDeviceMapIoSpace(device, address, bytes, MmNonCached, &registers);
    if (NT_SUCCESS(status)) {
        card->Registers = registers;
        card->RegisterBytes = bytes;
    }
    return status;
}

static BOOLEAN IsValid(const CARD *card, const MDROP_OP *op)
{
    switch (op->Kind) {
    case MDROP_DELAY:
        return op->Value <= MAX_WAIT_US;
    case MDROP_WRITE8:
        return op->Offset < card->RegisterBytes;
    case MDROP_POLL:
        if (op->TimeoutUs > MAX_WAIT_US) {
            return FALSE;
        }
        break;
    case MDROP_READ32:
    case MDROP_WRITE32:
    case MDROP_SET_BITS:
    case MDROP_CLEAR_BITS:
        break;
    default:
        return FALSE;
    }
    return op->Offset % 4 == 0 && op->Offset < card->RegisterBytes && card->RegisterBytes - op->Offset >= 4;
}

static BOOLEAN AreValid(const CARD *card, const MDROP_OP *ops, ULONG count)
{
    for (ULONG i = 0; i < count; i++) {
        if (!IsValid(card, &ops[i])) {
            return FALSE;
        }
    }
    return TRUE;
}

static LONGLONG NowUs(void)
{
    LARGE_INTEGER count, frequency;
    QueryPerformanceCounter(&count);
    QueryPerformanceFrequency(&frequency);
    return count.QuadPart / frequency.QuadPart * 1000000
        + count.QuadPart % frequency.QuadPart * 1000000 / frequency.QuadPart;
}

static void WaitUs(ULONG us)
{
    if (us >= 2000) {
        Sleep(us / 1000);
        return;
    }
    for (LONGLONG end = NowUs() + us; NowUs() < end;) {
        YieldProcessor();
    }
}

// Every op was checked by AreValid.
static NTSTATUS Run(WDFDEVICE device, MDROP_OP *ops, ULONG count)
{
    CARD *card = GetCard(device);
    for (ULONG i = 0; i < count; i++) {
        MDROP_OP *op = &ops[i];
        PULONG address = (PULONG)(card->Registers + op->Offset);
        switch (op->Kind) {
        case MDROP_READ32:
            op->Value = WDF_READ_REGISTER_ULONG(device, address);
            break;
        case MDROP_WRITE32:
            WDF_WRITE_REGISTER_ULONG(device, address, op->Value);
            break;
        case MDROP_WRITE8:
            WDF_WRITE_REGISTER_UCHAR(device, card->Registers + op->Offset, (UCHAR)op->Value);
            break;
        case MDROP_SET_BITS:
            WDF_WRITE_REGISTER_ULONG(device, address, WDF_READ_REGISTER_ULONG(device, address) | op->Value);
            break;
        case MDROP_CLEAR_BITS:
            WDF_WRITE_REGISTER_ULONG(device, address, WDF_READ_REGISTER_ULONG(device, address) & ~op->Value);
            break;
        case MDROP_POLL: {
            LONGLONG end = NowUs() + op->TimeoutUs;
            for (;;) {
                // Read the clock first, so the last look is after the deadline.
                BOOLEAN late = NowUs() >= end;
                if ((WDF_READ_REGISTER_ULONG(device, address) & op->Mask) == op->Value) {
                    break;
                }
                if (late) {
                    return STATUS_IO_TIMEOUT;
                }
                WaitUs(10);
            }
            break;
        }
        case MDROP_DELAY:
            WaitUs(op->Value);
            break;
        }
    }
    return STATUS_SUCCESS;
}

// Runs the whole stop list even if one wait fails.
static void StopCard(WDFDEVICE device)
{
    CARD *card = GetCard(device);
    if (card->Registers != NULL) {
        for (ULONG i = 0; i < card->StopCount; i++) {
            (void)Run(device, &card->Stop[i], 1);
        }
    }
    card->StopCount = 0;
}

static NTSTATUS D0Exit(WDFDEVICE device, WDF_POWER_DEVICE_STATE target)
{
    UNREFERENCED_PARAMETER(target);
    StopCard(device);
    return STATUS_SUCCESS;
}

static NTSTATUS ReleaseHardware(WDFDEVICE device, WDFCMRESLIST translated)
{
    UNREFERENCED_PARAMETER(translated);
    CARD *card = GetCard(device);
    if (card->Registers != NULL) {
        WdfDeviceUnmapIoSpace(device, card->Registers, card->RegisterBytes);
        card->Registers = NULL;
        card->RegisterBytes = 0;
    }
    return STATUS_SUCCESS;
}

static void FileCreate(WDFDEVICE device, WDFREQUEST request, WDFFILEOBJECT file)
{
    CARD *card = GetCard(device);
    NTSTATUS status = STATUS_SHARING_VIOLATION;
    if (card->Owner == NULL) {
        card->Owner = file;
        status = STATUS_SUCCESS;
    }
    WdfRequestComplete(request, status);
}

static void FileCleanup(WDFFILEOBJECT file)
{
    WDFDEVICE device = WdfFileObjectGetDevice(file);
    CARD *card = GetCard(device);
    if (card->Owner == file) {
        StopCard(device);
        card->Owner = NULL;
    }
}

static void DeviceControl(WDFQUEUE queue, WDFREQUEST request, size_t outBytes, size_t inBytes, ULONG code)
{
    WDFDEVICE device = WdfIoQueueGetDevice(queue);
    CARD *card = GetCard(device);
    NTSTATUS status;
    size_t written = 0;

    if (code == IOCTL_MDROP_INFO) {
        MDROP_INFO *info;
        status = WdfRequestRetrieveOutputBuffer(request, sizeof(*info), (PVOID *)&info, NULL);
        if (NT_SUCCESS(status)) {
            info->Version = MDROP_CARD_VERSION;
            info->BarBytes = card->RegisterBytes;
            written = sizeof(*info);
        }
    } else if (code == IOCTL_MDROP_RUN || code == IOCTL_MDROP_SET_STOP) {
        // In UMDF the input and output buffers are separate copies.
        MDROP_OP *ops;
        ULONG count = (ULONG)(inBytes / sizeof(*ops));
        status = WdfRequestRetrieveInputBuffer(request, sizeof(*ops), (PVOID *)&ops, NULL);
        if (!NT_SUCCESS(status)) {
            // Nothing to do.
        } else if (inBytes % sizeof(*ops) != 0 || inBytes > sizeof(card->Stop)
            || card->Registers == NULL || !AreValid(card, ops, count)) {
            status = STATUS_INVALID_PARAMETER;
        } else if (code == IOCTL_MDROP_SET_STOP) {
            CopyMemory(card->Stop, ops, inBytes);
            card->StopCount = count;
        } else {
            MDROP_OP *results = NULL;
            if (outBytes != 0) {
                status = WdfRequestRetrieveOutputBuffer(request, inBytes, (PVOID *)&results, NULL);
            }
            if (NT_SUCCESS(status)) {
                status = Run(device, ops, count);
            }
            if (NT_SUCCESS(status) && results != NULL) {
                MoveMemory(results, ops, inBytes);
                written = inBytes;
            }
        }
    } else {
        status = STATUS_INVALID_DEVICE_REQUEST;
    }
    WdfRequestCompleteWithInformation(request, status, written);
}
