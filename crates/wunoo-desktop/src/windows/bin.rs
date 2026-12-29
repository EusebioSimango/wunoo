//! The bin of Windows, for what other devices delete here.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

use anyhow::{Context, Result, anyhow};
use windows::{
    Win32::{
        Foundation::E_ABORT,
        System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        UI::Shell::{
            FOF_ALLOWUNDO, FOF_NO_UI, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
            IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
        },
    },
    core::{HRESULT, PCWSTR, Ref, implement},
};

use super::wide;

/// Puts a file or folder into it, and says where it is now. Nothing is deleted if it cannot come back.
pub fn put(file: &Path) -> Result<PathBuf> {
    // The shell knows only its own kind of names.
    let name = file.to_str().context("a strange name")?.replace('/', "\\");
    let name = name.strip_prefix(r"\\?\").unwrap_or(&name).to_owned();
    // It wants a thread of its own kind.
    thread::spawn(move || {
        // SAFETY: only for this thread, which gives it back.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let r = put_here(&name);
            CoUninitialize();
            r
        }
    })
    .join()
    .map_err(|_| anyhow!("the bin broke"))?
}

/// # Safety
/// In a thread that uses COM.
unsafe fn put_here(name: &str) -> Result<PathBuf> {
    let (to, said) = mpsc::channel();
    // SAFETY: as the shell wants it, and all is gone at the end.
    unsafe {
        let what: IShellItem = SHCreateItemFromParsingName(&wide(name), None).context("it is not there")?;
        let all: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        all.SetOperationFlags(FOF_NO_UI | FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOFX_EARLYFAILURE)?;
        let sees: IFileOperationProgressSink = Sees { to }.into();
        all.DeleteItem(&what, &sees)?;
        all.PerformOperations().context("it cannot go to the bin")?;
    }
    said.try_iter().last().context("it cannot go to the bin")
}

/// Takes it out again, to this place, where nothing is.
pub fn take_back(binned: &Path, to: &Path) -> Result<()> {
    fs::rename(binned, to)?;
    // Beside it lies where it was, under nearly the same name.
    if let Some(name) = binned.file_name().and_then(|n| n.to_str()?.strip_prefix("$R")) {
        let _ = fs::remove_file(binned.with_file_name(format!("$I{name}")));
    }
    Ok(())
}

#[implement(IFileOperationProgressSink)]
struct Sees {
    to: mpsc::Sender<PathBuf>,
}

type Done = windows::core::Result<()>;

impl IFileOperationProgressSink_Impl for Sees_Impl {
    /// Without a bin on that disk, or if there is no room in it, it would be gone for good.
    fn PreDeleteItem(&self, how: u32, _: Ref<IShellItem>) -> Done {
        if how & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 { Err(E_ABORT.into()) } else { Ok(()) }
    }

    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, done: HRESULT, now: Ref<IShellItem>) -> Done {
        if done.is_ok()
            && let Some(now) = now.as_ref()
        {
            // SAFETY: the name is given back once it is read.
            let at = unsafe {
                let p = now.GetDisplayName(SIGDN_FILESYSPATH)?;
                let at = p.to_string();
                CoTaskMemFree(Some(p.0 as _));
                at
            };
            if let Ok(at) = at {
                let _ = self.to.send(at.into());
            }
        }
        Ok(())
    }

    fn StartOperations(&self) -> Done {
        Ok(())
    }

    fn FinishOperations(&self, _: HRESULT) -> Done {
        Ok(())
    }

    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }

    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Done {
        Ok(())
    }

    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }

    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Done {
        Ok(())
    }

    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }

    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Done {
        Ok(())
    }

    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }

    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> Done {
        Ok(())
    }

    fn UpdateProgress(&self, _: u32, _: u32) -> Done {
        Ok(())
    }

    fn ResetTimer(&self) -> Done {
        Ok(())
    }

    fn PauseTimer(&self) -> Done {
        Ok(())
    }

    fn ResumeTimer(&self) -> Done {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_into_the_bin_can_be_taken_out_again() {
        let t = std::env::temp_dir().join(format!("wunoo-bin-{}", std::process::id()));
        let (file, folder) = (t.join("Olá 1.txt"), t.join("Meus documentos"));
        fs::create_dir_all(folder.join("in")).unwrap();
        fs::write(&file, "one").unwrap();
        fs::write(folder.join("in/b.txt"), "two").unwrap();
        // As the core gives them: whole, and with what Windows puts in front of such names.
        let binned = put(&file.canonicalize().unwrap()).unwrap();
        assert!(!file.exists() && binned.exists(), "{binned:?}");
        let about = binned.with_file_name(binned.file_name().unwrap().to_str().unwrap().replacen("$R", "$I", 1));
        assert!(about.exists() && about != binned, "{about:?}");
        take_back(&binned, &file).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "one");
        assert!(!binned.exists() && !about.exists());

        let binned = put(Path::new(&folder.to_str().unwrap().replace('\\', "/"))).unwrap();
        assert!(!folder.exists());
        take_back(&binned, &folder).unwrap();
        assert_eq!(fs::read_to_string(folder.join("in/b.txt")).unwrap(), "two");
        assert!(put(&t.join("not there")).is_err());
        fs::remove_dir_all(t).unwrap();
    }
}
