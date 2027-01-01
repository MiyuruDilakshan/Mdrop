//! The "Share with Mdrop" entry in File Explorer.
//!
//! This code runs inside Explorer, so it does as little as possible: it stores
//! the selection in a file and starts Mdrop, which does the rest.

// The linker suggests marking the two COM exports PRIVATE, which Rust can't express.
#![allow(linker_messages)]

use mdrop_core::{args, share};
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::panic::catch_unwind;
use std::path::PathBuf;
use std::process::Command;
use windows::core::{implement, w, Error, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_NOTIMPL, E_POINTER, HMODULE, S_FALSE,
};
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx, IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::UI::Shell::{
    IEnumExplorerCommand, IExplorerCommand, IExplorerCommand_Impl, IShellItemArray, SHStrDupW,
    ECF_DEFAULT, ECS_ENABLED, SIGDN_FILESYSPATH,
};

/// Also written in scripts/dev-register-shell.ps1.
const CLSID_SHARE: GUID = GUID::from_u128(0x6F0E7C1B_2B5D_4B0A_9D3C_5A1C7E84D2F6);

#[implement(IExplorerCommand)]
struct ShareCommand;

impl IExplorerCommand_Impl for ShareCommand_Impl {
    fn GetTitle(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        unsafe { SHStrDupW(w!("Share with Mdrop")) }
    }

    fn GetIcon(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        let icon: Vec<u16> = app_path()?.to_string_lossy().encode_utf16().chain([0]).collect();
        unsafe { SHStrDupW(PCWSTR(icon.as_ptr())) }
    }

    fn GetToolTip(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(CLSID_SHARE)
    }

    fn GetState(&self, _items: Ref<IShellItemArray>, _may_be_slow: BOOL) -> Result<u32> {
        Ok(ECS_ENABLED.0 as u32)
    }

    fn Invoke(&self, items: Ref<IShellItemArray>, _context: Ref<IBindCtx>) -> Result<()> {
        let items = items.ok()?.clone();
        // A panic must never reach Explorer.
        catch_unwind(std::panic::AssertUnwindSafe(|| start_share(&items)))
            .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

fn start_share(items: &IShellItemArray) -> Result<()> {
    let paths = selected_paths(items)?;
    if paths.is_empty() {
        return Ok(());
    }
    let data = std::env::var_os("LOCALAPPDATA").ok_or_else(|| Error::from(E_FAIL))?;
    let dir = PathBuf::from(data).join("Mdrop").join("share");
    let list = share::write_list(&dir, &paths)?;
    Command::new(app_path()?).arg(args::SHARE_LIST).arg(list).spawn()?;
    Ok(())
}

/// Items without a real path, such as Control Panel pages, are left out.
fn selected_paths(items: &IShellItemArray) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    unsafe {
        for index in 0..items.GetCount()? {
            let Ok(name) = items.GetItemAt(index)?.GetDisplayName(SIGDN_FILESYSPATH) else {
                continue;
            };
            paths.push(OsString::from_wide(name.as_wide()).into());
            CoTaskMemFree(Some(name.0.cast()));
        }
    }
    Ok(paths)
}

/// mdrop.exe sits beside this DLL.
fn app_path() -> Result<PathBuf> {
    let mut module = HMODULE::default();
    let mut buffer = vec![0u16; 32768];
    let length = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(app_path as *const u16),
            &mut module,
        )?;
        GetModuleFileNameW(Some(module), &mut buffer) as usize
    };
    if length == 0 {
        return Err(Error::from_win32());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..length])).with_file_name("mdrop.exe"))
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        object: *mut *mut c_void,
    ) -> Result<()> {
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let command: IExplorerCommand = ShareCommand.into();
        unsafe { command.query(iid, object).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

/// # Safety
/// Called by COM with valid pointers.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    iid: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if class.is_null() || iid.is_null() || object.is_null() {
        return E_POINTER;
    }
    *object = std::ptr::null_mut();
    if *class != CLSID_SHARE {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    factory.query(iid, object)
}

/// Explorer keeps this small DLL loaded until it restarts.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{CoInitialize, CoTaskMemFree, IClassFactory};
    use windows::Win32::UI::Shell::{
        IExplorerCommand, ILCreateFromPathW, ILFree, IShellItemArray,
        SHCreateShellItemArrayFromIDLists,
    };

    fn create_command() -> IExplorerCommand {
        unsafe {
            let _ = CoInitialize(None);
            let mut factory = std::ptr::null_mut();
            DllGetClassObject(&CLSID_SHARE, &IClassFactory::IID, &mut factory).ok().unwrap();
            IClassFactory::from_raw(factory).CreateInstance(None).unwrap()
        }
    }

    fn selection(paths: &[PathBuf]) -> IShellItemArray {
        unsafe {
            let ids: Vec<_> = paths
                .iter()
                .map(|path| {
                    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
                    ILCreateFromPathW(PCWSTR(wide.as_ptr())).cast_const()
                })
                .collect();
            let array = SHCreateShellItemArrayFromIDLists(&ids).unwrap();
            ids.iter().for_each(|id| ILFree(Some(*id)));
            array
        }
    }

    #[test]
    fn title_is_share_with_mdrop() {
        unsafe {
            let title = create_command().GetTitle(None).unwrap();
            assert_eq!(title.to_string().unwrap(), "Share with Mdrop");
            CoTaskMemFree(Some(title.0.cast()));
        }
    }

    #[test]
    fn refuses_other_class_ids() {
        let mut object = std::ptr::null_mut();
        let result = unsafe {
            DllGetClassObject(&IExplorerCommand::IID, &IClassFactory::IID, &mut object)
        };
        assert!(result.is_err() && object.is_null());
    }

    #[test]
    fn collects_files_and_folders_together() {
        unsafe { CoInitialize(None).ok().unwrap() };
        let dir = tempfile::tempdir().unwrap();
        let root: &Path = dir.path();
        let paths = vec![root.join("a b.txt"), root.join("ඡායාරූප 📷.jpg"), root.join("Folder")];
        std::fs::write(&paths[0], "").unwrap();
        std::fs::write(&paths[1], "").unwrap();
        std::fs::create_dir(&paths[2]).unwrap();
        let mut got = selected_paths(&selection(&paths)).unwrap();
        got.sort();
        let mut expected: Vec<_> = paths.iter().map(|p| long_path(p)).collect();
        expected.sort();
        assert_eq!(got, expected);
    }

    /// Explorer reports long names even when TEMP uses short 8.3 ones.
    fn long_path(path: &Path) -> PathBuf {
        let full = path.canonicalize().unwrap();
        full.to_str().unwrap().trim_start_matches(r"\\?\").into()
    }
}
