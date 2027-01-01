//! Mdrop's driver, and memory locked for the card.

use crate::dma::{contiguous, Pool, Run};
use crate::regs::{Op, Registers};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CR_SUCCESS,
};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_LOCK_MEMORY_NAME, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING};
use windows::Win32::System::Memory::{
    AllocateUserPhysicalPages, FreeUserPhysicalPages, MapUserPhysicalPages, VirtualAlloc, MEM_RESERVE, PAGE_READWRITE,
    VIRTUAL_ALLOCATION_TYPE,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::IO::DeviceIoControl;

// These match driver/mdrop_card.h.
const INTERFACE: GUID = GUID::from_u128(0xb1b0c2b4_6c0e_4e0b_8e52_3f7a54a9d1c6);
const fn control_code(function: u32) -> u32 {
    const UNKNOWN_DEVICE: u32 = 0x22;
    const READ_AND_WRITE: u32 = 3;
    UNKNOWN_DEVICE << 16 | READ_AND_WRITE << 14 | function << 2
}
const INFO: u32 = control_code(0x800);
const RUN: u32 = control_code(0x801);
const SET_STOP: u32 = control_code(0x802);
const VERSION: u32 = 1;

const PAGE: usize = 4096;
const MEM_PHYSICAL: VIRTUAL_ALLOCATION_TYPE = VIRTUAL_ALLOCATION_TYPE(0x0040_0000);
/// Enough for every ring, buffer and firmware image.
const NEEDED: usize = 8 << 20;
/// The longest piece that must be contiguous: one ring of descriptors.
const LONGEST: usize = 64 << 10;

pub struct Card(OwnedHandle);

impl Card {
    pub fn open() -> io::Result<Self> {
        let path = interface_path()?;
        let access = (GENERIC_READ | GENERIC_WRITE).0;
        let none = FILE_FLAGS_AND_ATTRIBUTES(0);
        let path = PCWSTR(path.as_ptr());
        let handle = unsafe { CreateFileW(path, access, FILE_SHARE_NONE, None, OPEN_EXISTING, none, None)? };
        let card = Self(unsafe { OwnedHandle::from_raw_handle(handle.0) });
        let mut info = [0u32; 2];
        let bytes = size_of_val(&info) as u32;
        unsafe { DeviceIoControl(card.handle(), INFO, None, 0, Some(info.as_mut_ptr().cast()), bytes, Some(&mut 0), None)? };
        if info[0] != VERSION {
            return Err(io::Error::other("the card driver belongs to another version of Mdrop"));
        }
        Ok(card)
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
}

fn interface_path() -> io::Result<Vec<u16>> {
    let missing = || io::Error::new(io::ErrorKind::NotFound, "Mdrop's card driver is not in use");
    let present = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    let mut length = 0;
    if unsafe { CM_Get_Device_Interface_List_SizeW(&mut length, &INTERFACE, None, present) } != CR_SUCCESS {
        return Err(missing());
    }
    let mut paths = vec![0u16; length as usize];
    let found = unsafe { CM_Get_Device_Interface_ListW(&INTERFACE, None, &mut paths, present) } == CR_SUCCESS;
    if !found || paths.first().is_none_or(|c| *c == 0) {
        return Err(missing());
    }
    Ok(paths)
}

impl Registers for Card {
    fn run(&mut self, ops: &mut [Op]) -> io::Result<()> {
        let (at, bytes) = (ops.as_mut_ptr(), size_of_val(ops) as u32);
        // The driver copies the list before it writes any answer.
        unsafe { DeviceIoControl(self.handle(), RUN, Some(at.cast()), bytes, Some(at.cast()), bytes, Some(&mut 0), None)? };
        Ok(())
    }

    fn set_stop(&mut self, ops: &[Op]) -> io::Result<()> {
        let bytes = size_of_val(ops) as u32;
        unsafe { DeviceIoControl(self.handle(), SET_STOP, Some(ops.as_ptr().cast()), bytes, None, 0, Some(&mut 0), None)? };
        Ok(())
    }
}

/// Locks memory for the card. It stays locked until the program ends, and by
/// then the driver has already stopped the card.
pub fn lock_memory() -> io::Result<Pool> {
    allow_locking()?;
    // Memory is often in small pieces, so ask for more until enough is usable.
    let mut last = io::Error::from(io::ErrorKind::OutOfMemory);
    for megabytes in [16, 32, 64, 128] {
        match lock(megabytes << 20) {
            Ok(Some(pool)) => return Ok(pool),
            Ok(None) => {}
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn allow_locking() -> io::Result<()> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token)?;
        let token = OwnedHandle::from_raw_handle(token.0);
        let mut change = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES { Attributes: SE_PRIVILEGE_ENABLED, ..Default::default() }],
        };
        LookupPrivilegeValueW(None, SE_LOCK_MEMORY_NAME, &mut change.Privileges[0].Luid)?;
        // Succeeds even when the privilege is missing; allocating then fails.
        AdjustTokenPrivileges(HANDLE(token.as_raw_handle()), false, Some(&change), 0, None, None)?;
    }
    Ok(())
}

fn lock(bytes: usize) -> io::Result<Option<Pool>> {
    let process = unsafe { GetCurrentProcess() };
    let mut count = bytes / PAGE;
    let mut pages = vec![0usize; count];
    unsafe { AllocateUserPhysicalPages(process, &mut count, pages.as_mut_ptr())? };
    pages.truncate(count);

    let mut runs = contiguous(&mut pages);
    runs.sort_by_key(|(_, length)| std::cmp::Reverse(*length));
    let mut kept = 0;
    runs.retain(|(_, length)| {
        let keep = kept < NEEDED / PAGE;
        if keep {
            kept += length;
        }
        keep
    });
    // Two rings, and the firmware's 32 KiB images.
    let long = |bytes: usize| runs.iter().map(|(_, length)| length / (bytes / PAGE)).sum::<usize>();
    let enough = kept >= NEEDED / PAGE && long(LONGEST) >= 4 && long(32 << 10) >= 72;
    let mut wanted: Vec<usize> = Vec::new();
    if enough {
        wanted.extend(runs.iter().flat_map(|(first, length)| *first..first + length));
    }
    let unused: Vec<usize> = pages.iter().copied().filter(|p| !in_runs(&runs, *p) || !enough).collect();
    let mut unused_count = unused.len();
    if unused_count > 0 {
        unsafe { FreeUserPhysicalPages(process, &mut unused_count, unused.as_ptr())? };
    }
    if !enough {
        return Ok(None);
    }

    let window = unsafe { VirtualAlloc(None, wanted.len() * PAGE, MEM_RESERVE | MEM_PHYSICAL, PAGE_READWRITE) };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    unsafe { MapUserPhysicalPages(window, Some(&wanted))? };
    let mut at = window.cast::<u8>();
    let pieces = runs
        .iter()
        .map(|(first, length)| {
            let piece = Run { at, physical: (*first * PAGE) as u64, bytes: length * PAGE };
            at = at.wrapping_add(piece.bytes);
            piece
        })
        .collect();
    Ok(Some(unsafe { Pool::new(pieces) }))
}

fn in_runs(runs: &[(usize, usize)], page: usize) -> bool {
    runs.iter().any(|(first, length)| (*first..first + length).contains(&page))
}
