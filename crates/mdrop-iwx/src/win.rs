//! Mdrop's driver, and memory locked for the card.

use crate::dma::{choose, contiguous, Pool, Run};
use crate::regs::{Op, Registers};
use std::collections::HashSet;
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
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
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
/// How much memory to look through at a time.
const STEP: usize = 64 << 20;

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
///
/// The card needs unbroken pieces, but Windows gives out scattered pages. So
/// this looks through more and more memory, then gives the rest back.
pub fn lock_memory() -> io::Result<Pool> {
    allow_locking()?;
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut status)? };
    let free = status.ullAvailPhys as usize;
    // What Windows keeps, whatever happens.
    let limit = free.saturating_sub((free / 4).max(1 << 30)) / PAGE;

    let mut pages = Vec::new();
    let mut failure = None;
    let chosen = loop {
        match more_pages(STEP / PAGE) {
            Ok(new) if !new.is_empty() => pages.extend(new),
            Ok(_) => break None,
            Err(e) => {
                failure = Some(e);
                break None;
            }
        }
        if let Some(chosen) = choose(contiguous(&mut pages)) {
            break Some(chosen);
        }
        if pages.len() + STEP / PAGE > limit {
            break None;
        }
    };
    let looked = (pages.len() * PAGE) >> 20;
    let kept: HashSet<usize> = chosen.iter().flatten().flat_map(|(first, length)| *first..first + length).collect();
    pages.retain(|page| !kept.contains(page));
    give_back(&pages)?;
    let Some(runs) = chosen else {
        return Err(failure.unwrap_or_else(|| {
            io::Error::other(format!("no unbroken memory for the card in {looked} MB; closing programs may help"))
        }));
    };
    map(&runs)
}

fn more_pages(count: usize) -> io::Result<Vec<usize>> {
    let mut given = count;
    let mut pages = vec![0; count];
    unsafe { AllocateUserPhysicalPages(GetCurrentProcess(), &mut given, pages.as_mut_ptr())? };
    pages.truncate(given);
    Ok(pages)
}

fn give_back(pages: &[usize]) -> io::Result<()> {
    if !pages.is_empty() {
        let mut count = pages.len();
        unsafe { FreeUserPhysicalPages(GetCurrentProcess(), &mut count, pages.as_ptr())? };
    }
    Ok(())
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

fn map(runs: &[(usize, usize)]) -> io::Result<Pool> {
    let pages: Vec<usize> = runs.iter().flat_map(|(first, length)| *first..first + length).collect();
    let window = unsafe { VirtualAlloc(None, pages.len() * PAGE, MEM_RESERVE | MEM_PHYSICAL, PAGE_READWRITE) };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    unsafe { MapUserPhysicalPages(window, Some(&pages))? };
    let mut at = window.cast::<u8>();
    let pieces = runs
        .iter()
        .map(|(first, length)| {
            let piece = Run { at, physical: (*first * PAGE) as u64, bytes: length * PAGE };
            at = at.wrapping_add(piece.bytes);
            piece
        })
        .collect();
    Ok(unsafe { Pool::new(pieces) })
}
