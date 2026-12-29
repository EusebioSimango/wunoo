//! The folders of another device in the Explorer, so every program can open what is there. Windows
//! has a way for that which came with OneDrive (Cloud Files): a file is there with its name and
//! size, and what is in it comes only once somebody reads it, but then all of it. It takes no driver
//! and no administrator.
//!
//! What is changed here goes over, if that device allows it. What a program makes anew is an
//! ordinary file at first. As soon as nobody writes into it any more it goes over, and is one of
//! that device from then on.
//!
//! What Wunoo itself does here never counts as something that the user did. Above all, when all of it is
//! taken away nothing goes on the other device. And what is not over there yet stays here.

use std::{
    collections::HashMap,
    fs::{self, File},
    os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::{
        Arc, Once,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use windows::{
    Security::Cryptography::{BinaryStringEncoding, CryptographicBuffer},
    Storage::{
        Provider::{
            StorageProviderHardlinkPolicy, StorageProviderHydrationPolicy, StorageProviderHydrationPolicyModifier, StorageProviderInSyncPolicy,
            StorageProviderPopulationPolicy, StorageProviderSyncRootInfo, StorageProviderSyncRootManager,
        },
        IStorageItem, StorageFolder,
    },
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, HANDLE, HLOCAL, LocalFree, NTSTATUS, STATUS_CLOUD_FILE_ACCESS_DENIED,
            STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE, STATUS_CLOUD_FILE_UNSUCCESSFUL, STATUS_SUCCESS,
        },
        Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
        Storage::{
            CloudFilters::*,
            FileSystem::{
                FILE_ACTION_MODIFIED, FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_REMOVED, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
                FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FileAttributeTagInfo,
                GetFileInformationByHandleEx, ReadDirectoryChangesW,
            },
        },
        System::{
            IO::CancelIoEx,
            Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken},
        },
    },
    core::{GUID, HSTRING, Interface, PCWSTR, PWSTR},
};
use wunoo_core::{Entry, FarFile, Node, Unread, Why};

use super::wide;

/// For so long it is still true what is in a folder. Then it is asked again, which costs little if
/// it is.
const FRESH: Duration = Duration::from_secs(2);
/// Whoever looks into a folder may go on looking at it. So it is asked again after these, too.
const LOOKS: [Duration; 5] = [Duration::from_secs(3), Duration::from_secs(5), Duration::from_secs(12), Duration::from_secs(30), Duration::from_secs(60)];
/// So long a program waits for a device that gives no sign of life. If it gives any, only the link
/// is slow, and all will come.
const PATIENCE: Duration = Duration::from_secs(10);
/// Windows takes pieces that begin and end at so many bytes, other than the last one of a file.
const PAGE: u64 = 4096;
const PIECE: u64 = 1024 * 1024;
/// So long after somebody has closed a file, what came of it no longer takes room here.
const KEEPS: Duration = Duration::from_secs(10 * 60);
/// Programs write a file in many steps. It is looked at after so long, and so often if somebody still
/// has it open.
const SOON: Duration = Duration::from_millis(400);
const TRIES: u32 = 40;
/// By which Windows knows who does this.
const PROVIDER: GUID = GUID::from_u128(0x7a8f_1c52_5e0b_4b6c_9d13_3f57_554e_4f4f);

/// Whose folders they are.
pub struct Device {
    pub id: String,
    pub name: String,
    /// Only file managers on Linux know what to do with it.
    #[allow(dead_code, reason = "the sign of Wunoo is on all of them")]
    pub sign: &'static str,
    /// Its files can be changed from here.
    pub changes: bool,
    pub top: String,
}

/// It is there as long as this is.
pub struct Mount {
    at: PathBuf,
    name: HSTRING,
    number: u64,
    key: CF_CONNECTION_KEY,
    shelf: Arc<Shelf>,
    watch: Option<(isize, JoinHandle<()>)>,
}

/// Those that are there, by a number that Windows gives back with each question.
static SHELVES: Mutex<Vec<(u64, Arc<Shelf>)>> = Mutex::new(Vec::new());
static NUMBER: AtomicU64 = AtomicU64::new(1);

impl Mount {
    /// The folders of that device in the folder `within`. `gone` is never called: nobody else takes
    /// them away here.
    pub fn new(node: Arc<Node>, d: Device, within: &Path, gone: impl FnOnce() + Send + 'static) -> Result<Self> {
        drop(gone);
        // Windows takes no other strokes.
        let within = &std::path::absolute(within)?;
        let name = name_for(within, &d.id)?;
        // Those from another time, if this program was ended in the middle of it.
        static FIRST: Once = Once::new();
        FIRST.call_once(|| {
            if let Err(e) = sweep(within) {
                tracing::debug!("nobody knows what is left from another time: {e:#}");
            }
        });
        let at = place(within, &d.name)?;
        register(&at, &name, &d.name)?;
        let number = NUMBER.fetch_add(1, Relaxed);
        let shelf = Arc::new(Shelf {
            node,
            peer: d.id,
            top: d.top,
            changes: d.changes,
            // Windows gives places without the letter of the disk.
            skips: at.to_string_lossy().chars().skip(2).map(char::len_utf16).sum(),
            at: at.clone(),
            folders: Mutex::default(),
            reads: Mutex::default(),
            looks: Mutex::default(),
            open: AtomicI64::new(0),
            used: Mutex::new(Instant::now()),
            over: AtomicBool::new(false),
        });
        SHELVES.lock().push((number, shelf.clone()));
        let on = |t, f: unsafe extern "system" fn(*const CF_CALLBACK_INFO, *const CF_CALLBACK_PARAMETERS)| CF_CALLBACK_REGISTRATION { Type: t, Callback: Some(f) };
        let table = [
            on(CF_CALLBACK_TYPE_FETCH_PLACEHOLDERS, on_list),
            on(CF_CALLBACK_TYPE_FETCH_DATA, on_read),
            on(CF_CALLBACK_TYPE_NOTIFY_FILE_OPEN_COMPLETION, on_open),
            on(CF_CALLBACK_TYPE_NOTIFY_FILE_CLOSE_COMPLETION, on_close),
            on(CF_CALLBACK_TYPE_NOTIFY_DELETE, on_delete),
            on(CF_CALLBACK_TYPE_NOTIFY_RENAME, on_rename),
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_NONE, Callback: None },
        ];
        let how = CF_CONNECT_FLAG_REQUIRE_PROCESS_INFO | CF_CONNECT_FLAG_REQUIRE_FULL_FILE_PATH;
        // SAFETY: the table is copied, and the number is no address.
        let key = unsafe { CfConnectSyncRoot(&wide(&at), table.as_ptr(), Some(number as *const _), how) };
        let key = key.context("Windows does not take the folder").inspect_err(|_| {
            SHELVES.lock().retain(|s| s.0 != number);
            let _ = StorageProviderSyncRootManager::Unregister(&name);
            tidy(&at);
        })?;
        let watch = shelf.changes.then(|| watch(shelf.clone())).transpose().inspect_err(|e| tracing::warn!("nobody tells what is new in there: {e:#}")).ok().flatten();
        tracing::debug!("its folders are at {}", at.display());
        Ok(Self { at, name, number, key, shelf, watch })
    }

    pub fn path(&self) -> &Path {
        &self.at
    }

    /// Where it is here, by its place on the other device.
    pub fn file(&self, place: &str) -> PathBuf {
        place.split('/').filter(|p| !p.is_empty()).fold(self.at.clone(), |at, p| at.join(name_here(p)))
    }

    /// For how long nobody has had a file of it open.
    pub fn unused(&self) -> Duration {
        if self.shelf.open.load(Relaxed) > 0 { Duration::ZERO } else { self.shelf.used.lock().elapsed() }
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        // From here on nothing that goes here goes there.
        self.shelf.over.store(true, Relaxed);
        if let Some((h, t)) = self.watch.take() {
            // SAFETY: it is open until that thread is over. It may just be between two questions.
            while !t.is_finished() {
                let _ = unsafe { CancelIoEx(HANDLE(h as _), None) };
                thread::sleep(Duration::from_millis(5));
            }
            let _ = t.join();
        }
        self.shelf.clear();
        // SAFETY: what `CfConnectSyncRoot` gave, once.
        if let Err(e) = unsafe { CfDisconnectSyncRoot(self.key) } {
            tracing::debug!("Windows does not let go of the folder: {e}");
        }
        SHELVES.lock().retain(|s| s.0 != self.number);
        if StorageProviderSyncRootManager::Unregister(&self.name).is_err() {
            // SAFETY: only a name.
            let _ = unsafe { CfUnregisterSyncRoot(&wide(&self.at)) };
        }
        tidy(&self.at);
    }
}

/// An empty folder with that name, or the one that is left from another time. If there is something
/// else, it gets a number.
fn place(within: &Path, name: &str) -> Result<PathBuf> {
    fs::create_dir_all(within).with_context(|| format!("{} cannot be made", within.display()))?;
    let name = name_here(name.trim_start_matches(|c: char| c == '.' || c.is_whitespace()));
    let name = if name.is_empty() { "Device".into() } else { name };
    for i in 1..20 {
        let at = within.join(if i == 1 { name.clone() } else { format!("{name} {i}") });
        match fs::create_dir(&at) {
            Ok(()) => return Ok(at),
            Err(_) if at.is_dir() && (is_ours(&at) || fs::read_dir(&at).is_ok_and(|mut d| d.next().is_none())) => return Ok(at),
            Err(_) if at.exists() => {}
            Err(e) => return Err(e).with_context(|| format!("{} cannot be made", at.display())),
        }
    }
    bail!("there is no place for it in {}", within.display())
}

/// Whether Windows takes it for such a folder still.
fn is_ours(at: &Path) -> bool {
    let mut b = [0u64; 256];
    // SAFETY: there is so much room, at an even place.
    unsafe { CfGetSyncRootInfoByPath(&wide(at), CF_SYNC_ROOT_INFO_PROVIDER, b.as_mut_ptr().cast(), size_of_val(&b) as u32, None) }.is_ok()
}

/// Takes away the folder, and the one it is in if that was the last. Never one with something in it.
fn tidy(at: &Path) {
    if fs::remove_dir(at).is_ok() && let Some(p) = at.parent() {
        let _ = fs::remove_dir(p);
    }
}

/// The Explorer goes on showing those that nobody has taken away.
fn sweep(within: &Path) -> Result<()> {
    let ours = format!("Wunoo!{}!", user()?);
    for i in StorageProviderSyncRootManager::GetCurrentSyncRoots()? {
        let name = i.Id()?;
        // A second instance may have some of its own.
        let at = i.Path().and_then(|p| p.cast::<IStorageItem>()?.Path());
        if name.to_string_lossy().starts_with(&ours) && at.map_or(true, |p| Path::new(&p.to_string_lossy()).starts_with(within)) {
            StorageProviderSyncRootManager::Unregister(&name)?;
        }
    }
    Ok(())
}

/// How Windows wants to have it called: who does it, for which user, and which of them it is.
fn name_for(within: &Path, id: &str) -> Result<HSTRING> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    // A second instance has folders of its own.
    let mut h = DefaultHasher::new();
    (within, id).hash(&mut h);
    Ok(format!("Wunoo!{}!{:x}", user()?, h.finish()).into())
}

pub(super) fn user() -> Result<String> {
    // SAFETY: as Windows has it, and what it gives is given back.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let (mut b, mut n) = ([0u64; 32], 0);
        let r = GetTokenInformation(token, TokenUser, Some(b.as_mut_ptr().cast()), size_of_val(&b) as u32, &mut n);
        let _ = CloseHandle(token);
        r?;
        let mut s = PWSTR::null();
        ConvertSidToStringSidW((*b.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut s)?;
        let text = s.to_string();
        LocalFree(Some(HLOCAL(s.0.cast())));
        Ok(text?)
    }
}

/// It is among the folders at the left of the Explorer from then on.
fn register(at: &Path, name: &HSTRING, shown: &str) -> Result<()> {
    let shell = || -> Result<()> {
        let i = StorageProviderSyncRootInfo::new()?;
        i.SetId(name)?;
        i.SetPath(&StorageFolder::GetFolderFromPathAsync(&wide(at))?.join()?)?;
        i.SetDisplayNameResource(&shown.into())?;
        let exe = std::env::current_exe()?;
        i.SetIconResource(&format!("{},0", exe.display()).into())?;
        i.SetVersion(&env!("CARGO_PKG_VERSION").into())?;
        i.SetProviderId(PROVIDER)?;
        // Windows could also fetch only the part that is read. But of files of more than 3 MiB that were
        // copied that way, one in 200 ended in zeros, see docs/RESEARCH.md. This way none did.
        i.SetHydrationPolicy(StorageProviderHydrationPolicy::Full)?;
        i.SetHydrationPolicyModifier(StorageProviderHydrationPolicyModifier::AutoDehydrationAllowed)?;
        i.SetPopulationPolicy(StorageProviderPopulationPolicy::Full)?;
        i.SetInSyncPolicy(StorageProviderInSyncPolicy::Default)?;
        i.SetHardlinkPolicy(StorageProviderHardlinkPolicy::None)?;
        i.SetShowSiblingsAsGroup(false)?;
        i.SetAllowPinning(false)?;
        i.SetContext(&CryptographicBuffer::ConvertStringToBinary(&"Wunoo".into(), BinaryStringEncoding::Utf8)?)?;
        Ok(StorageProviderSyncRootManager::Register(&i)?)
    };
    let Err(e) = shell() else { return Ok(()) };
    // Then it is only a folder like others, and does the same.
    tracing::info!("the Explorer does not show the folder at its left: {e:#}");
    let (who, version) = (HSTRING::from("Wunoo"), HSTRING::from(env!("CARGO_PKG_VERSION")));
    let r = CF_SYNC_REGISTRATION {
        StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
        ProviderName: PCWSTR(who.as_ptr()),
        ProviderVersion: PCWSTR(version.as_ptr()),
        ProviderId: PROVIDER,
        ..Default::default()
    };
    let how = CF_SYNC_POLICIES {
        StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
        Hydration: CF_HYDRATION_POLICY { Primary: CF_HYDRATION_POLICY_FULL.into(), Modifier: CF_HYDRATION_POLICY_MODIFIER_AUTO_DEHYDRATION_ALLOWED.into() },
        Population: CF_POPULATION_POLICY { Primary: CF_POPULATION_POLICY_FULL.into(), Modifier: CF_POPULATION_POLICY_MODIFIER_NONE.into() },
        InSync: CF_INSYNC_POLICY_NONE,
        HardLink: CF_HARDLINK_POLICY_NONE,
        ..Default::default()
    };
    // SAFETY: all of it stays until this is done.
    unsafe { CfRegisterSyncRoot(&wide(at), &r, &how, CF_REGISTER_FLAG_UPDATE) }.context("Windows does not take the folder")
}

/// Windows has no such names, but others do.
fn name_here(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| match c {
            ':' => '꞉',
            '?' => '？',
            '*' => '＊',
            '"' => '＂',
            '<' => '＜',
            '>' => '＞',
            '|' => '｜',
            '\\' => '＼',
            '/' => '／',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    while let Some(c) = s.chars().last().filter(|c| matches!(c, '.' | ' ')) {
        s.pop();
        s.push(if c == '.' { '．' } else { '\u{a0}' });
    }
    s
}

/// What programs and Windows put next to files for themselves.
fn is_aside(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("~$") || n.starts_with(".~") || [".tmp", ".crdownload", ".part", ".partial"].iter().any(|e| n.ends_with(e)) || n == "desktop.ini" || n == "thumbs.db"
}

/// The folder it is in, and its name there.
fn split(place: &str) -> (&str, &str) {
    place.rsplit_once('/').unwrap_or(("", place))
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.into() } else { format!("{folder}/{name}") }
}

/// Windows counts in steps of 100 ns, from the year 1601.
fn time(ms: u64) -> i64 {
    (ms as i64).saturating_mul(10_000).saturating_add(116_444_736_000_000_000)
}

fn status(e: &Unread) -> NTSTATUS {
    match e {
        Unread::Away => STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE,
        Unread::Refused => STATUS_CLOUD_FILE_ACCESS_DENIED,
        Unread::No(..) => STATUS_CLOUD_FILE_UNSUCCESSFUL,
    }
}

/// What Windows wants to have answered.
#[derive(Clone, Copy)]
struct Ask {
    key: CF_CONNECTION_KEY,
    transfer: i64,
    request: i64,
}

impl Ask {
    fn answer(self, what: CF_OPERATION_TYPE, size: usize, with: CF_OPERATION_PARAMETERS_0) -> windows::core::Result<CF_OPERATION_PARAMETERS> {
        let i = CF_OPERATION_INFO {
            StructSize: size_of::<CF_OPERATION_INFO>() as u32,
            Type: what,
            ConnectionKey: self.key,
            TransferKey: self.transfer,
            RequestKey: self.request,
            ..Default::default()
        };
        let whole = std::mem::offset_of!(CF_OPERATION_PARAMETERS, Anonymous) + size;
        let mut p = CF_OPERATION_PARAMETERS { ParamSize: whole as u32, Anonymous: with };
        // SAFETY: as Windows describes them. What `with` points to stays until this is done.
        unsafe { CfExecute(&i, &mut p) }?;
        Ok(p)
    }

    fn data(self, is: NTSTATUS, bytes: &[u8], at: u64, much: u64) -> windows::core::Result<()> {
        let d = CF_OPERATION_PARAMETERS_0_0 {
            Flags: CF_OPERATION_TRANSFER_DATA_FLAG_NONE,
            CompletionStatus: is,
            Buffer: if bytes.is_empty() { std::ptr::null() } else { bytes.as_ptr().cast() },
            Offset: at as i64,
            Length: much as i64,
        };
        self.answer(CF_OPERATION_TYPE_TRANSFER_DATA, size_of_val(&d), CF_OPERATION_PARAMETERS_0 { TransferData: d }).map(drop)
    }

    fn deleted(self, is: NTSTATUS) {
        let d = CF_OPERATION_PARAMETERS_0_7 { Flags: CF_OPERATION_ACK_DELETE_FLAG_NONE, CompletionStatus: is };
        let r = self.answer(CF_OPERATION_TYPE_ACK_DELETE, size_of_val(&d), CF_OPERATION_PARAMETERS_0 { AckDelete: d });
        told(r.map(drop));
    }

    fn renamed(self, is: NTSTATUS) {
        let d = CF_OPERATION_PARAMETERS_0_6 { Flags: CF_OPERATION_ACK_RENAME_FLAG_NONE, CompletionStatus: is };
        let r = self.answer(CF_OPERATION_TYPE_ACK_RENAME, size_of_val(&d), CF_OPERATION_PARAMETERS_0 { AckRename: d });
        told(r.map(drop));
    }
}

fn told(r: windows::core::Result<()>) {
    if let Err(e) = r {
        tracing::debug!("Windows does not want the answer any more: {e}");
    }
}

/// Where that is, who asks, and what for.
///
/// # Safety
/// Only with what Windows gives, while it gives it.
unsafe fn asked(i: *const CF_CALLBACK_INFO) -> Option<(Arc<Shelf>, Ask, String, bool)> {
    // SAFETY: as said above.
    unsafe {
        let i = i.as_ref()?;
        let number = i.CallbackContext as u64;
        let shelf = SHELVES.lock().iter().find(|s| s.0 == number)?.1.clone();
        let place = shelf.place(&i.NormalizedPath)?;
        let own = i.ProcessInfo.as_ref().is_some_and(|p| p.ProcessId == GetCurrentProcessId());
        Some((shelf, Ask { key: i.ConnectionKey, transfer: i.TransferKey, request: i.RequestKey }, place, own))
    }
}

unsafe extern "system" fn on_list(i: *const CF_CALLBACK_INFO, _: *const CF_CALLBACK_PARAMETERS) {
    // SAFETY: from Windows.
    let Some((s, ask, place, own)) = (unsafe { asked(i) }) else { return };
    if own || s.over.load(Relaxed) {
        // Only what is here already.
        return told(s.list_them(ask, &place, STATUS_SUCCESS, vec![]));
    }
    s.clone().spawn(async move { s.list(ask, place).await });
}

unsafe extern "system" fn on_read(i: *const CF_CALLBACK_INFO, p: *const CF_CALLBACK_PARAMETERS) {
    // SAFETY: from Windows, which says what it is.
    let Some((s, ask, place, _)) = (unsafe { asked(i) }) else { return };
    // SAFETY: as before.
    let (d, size) = unsafe { ((*p).Anonymous.FetchData, (*i).FileSize as u64) };
    s.clone().spawn(async move { s.read(ask, place, d.RequiredFileOffset as u64, d.RequiredLength as u64, size).await });
}

unsafe extern "system" fn on_open(i: *const CF_CALLBACK_INFO, _: *const CF_CALLBACK_PARAMETERS) {
    // SAFETY: from Windows.
    if let Some((s, _, place, false)) = unsafe { asked(i) } {
        s.open.fetch_add(1, Relaxed);
        // The top one may have no other way to be asked again.
        let old = |f: &Folder| f.at.is_none_or(|t| t.elapsed() > *LOOKS.last().unwrap_or(&FRESH));
        if !place.contains('/') && s.folders.lock().get("").is_some_and(old) {
            s.goes_on(String::new());
        }
    }
}

unsafe extern "system" fn on_close(i: *const CF_CALLBACK_INFO, p: *const CF_CALLBACK_PARAMETERS) {
    // SAFETY: from Windows.
    let Some((s, _, place, false)) = (unsafe { asked(i) }) else { return };
    // SAFETY: as before.
    let gone = unsafe { (*p).Anonymous.CloseCompletion.Flags }.0 & CF_CALLBACK_CLOSE_COMPLETION_FLAG_DELETED.0 != 0;
    s.open.fetch_sub(1, Relaxed);
    *s.used.lock() = Instant::now();
    if !gone {
        s.look_at(place);
    }
}

unsafe extern "system" fn on_delete(i: *const CF_CALLBACK_INFO, p: *const CF_CALLBACK_PARAMETERS) {
    // SAFETY: from Windows.
    let Some((s, ask, place, own)) = (unsafe { asked(i) }) else { return };
    // SAFETY: as before.
    let back = unsafe { (*p).Anonymous.Delete.Flags }.0 & CF_CALLBACK_DELETE_FLAG_IS_UNDELETE.0 != 0;
    tracing::debug!(own, back, known = s.known(&place).is_some(), "something is about to be deleted");
    if own || back || s.over.load(Relaxed) {
        return ask.deleted(STATUS_SUCCESS);
    }
    if !s.changes || place.is_empty() {
        return ask.deleted(STATUS_CLOUD_FILE_ACCESS_DENIED);
    }
    s.clone().spawn(async move { ask.deleted(s.bin(&place).await) });
}

unsafe extern "system" fn on_rename(i: *const CF_CALLBACK_INFO, p: *const CF_CALLBACK_PARAMETERS) {
    // SAFETY: from Windows.
    let Some((s, ask, place, own)) = (unsafe { asked(i) }) else { return };
    // SAFETY: as before.
    let (how, to) = unsafe {
        let r = (*p).Anonymous.Rename;
        (r.Flags.0, s.place(&r.TargetPath))
    };
    let (from_here, to_here) = (how & CF_CALLBACK_RENAME_FLAG_SOURCE_IN_SCOPE.0 != 0, how & CF_CALLBACK_RENAME_FLAG_TARGET_IN_SCOPE.0 != 0);
    if own || !from_here || s.over.load(Relaxed) {
        return ask.renamed(STATUS_SUCCESS);
    }
    if !s.changes || place.is_empty() {
        return ask.renamed(STATUS_CLOUD_FILE_ACCESS_DENIED);
    }
    match to.filter(|_| to_here) {
        Some(to) => s.clone().spawn(async move { ask.renamed(s.moves(&place, &to).await) }),
        // Into the bin of Windows, or elsewhere on this computer. There it goes into the bin, so
        // nothing is lost if it does not come through here.
        None => {
            ask.renamed(STATUS_SUCCESS);
            s.clone().spawn(async move {
                tokio::time::sleep(SOON).await;
                if !s.path(&place).exists() {
                    let _ = s.bin(&place).await;
                }
            });
        }
    }
}

struct Shelf {
    node: Arc<Node>,
    peer: String,
    top: String,
    changes: bool,
    at: PathBuf,
    /// So long is the way to it, as Windows gives it.
    skips: usize,
    /// What Windows was told of each folder, by the names here.
    folders: Mutex<HashMap<String, Folder>>,
    /// Those that are being read, and until when they are kept in mind.
    reads: Mutex<HashMap<String, (Arc<FarFile>, Instant)>>,
    /// What is to be looked at, and when the last word on it came.
    looks: Mutex<HashMap<String, Instant>>,
    open: AtomicI64,
    /// When a file was closed last.
    used: Mutex<Instant>,
    /// It is being taken away.
    over: AtomicBool,
}

struct News {
    new: Vec<(String, Entry)>,
    gone: Vec<String>,
    /// Other in size or time.
    other: Vec<(String, Entry)>,
}

#[derive(Default)]
struct Folder {
    /// Counts how often somebody looked into it.
    looks: u64,
    /// Two who look at the same time are told one after the other, or the second would be told that
    /// all is there before the first one has it.
    turn: Arc<tokio::sync::Mutex<()>>,
    /// None: something may be new in it.
    at: Option<Instant>,
    mark: u64,
    entries: HashMap<String, Entry>,
}

/// What Windows has at some place here.
struct Is {
    /// It stands for something on the other device.
    placeholder: bool,
    /// And nothing has been changed in it here.
    same: bool,
}

impl Shelf {
    fn spawn(&self, f: impl Future<Output = ()> + Send + 'static) {
        self.node.runtime().spawn(f);
    }

    /// A way as Windows gives it, seen from the top of these folders.
    ///
    /// # Safety
    /// It has to be a text with an end.
    unsafe fn place(&self, way: &PCWSTR) -> Option<String> {
        // SAFETY: as said above.
        let all = unsafe { way.as_wide() };
        // It may have the letter of the disk after all.
        let all = if all.get(1) == Some(&u16::from(b':')) { &all[2..] } else { all };
        let rest = String::from_utf16(all.get(self.skips..)?).ok()?;
        Some(rest.trim_matches('\\').replace('\\', "/"))
    }

    fn path(&self, place: &str) -> PathBuf {
        place.split('/').filter(|p| !p.is_empty()).fold(self.at.clone(), |at, p| at.join(p))
    }

    /// Where that is on the other device, by the names it has there.
    fn there(&self, place: &str) -> String {
        let folders = self.folders.lock();
        let (mut here, mut there) = (String::new(), self.top.clone());
        for name in place.split('/').filter(|p| !p.is_empty()) {
            let known = folders.get(&here).and_then(|f| f.entries.get(name));
            there = join(&there, known.map_or(name, |e| &e.name));
            here = join(&here, name);
        }
        there
    }

    fn known(&self, place: &str) -> Option<Entry> {
        let (folder, name) = split(place);
        self.folders.lock().get(folder)?.entries.get(name).cloned()
    }

    /// How it is there now, or that it is gone.
    fn note(&self, place: &str, now: Option<Entry>) {
        let (folder, name) = split(place);
        let mut all = self.folders.lock();
        let f = all.entry(folder.into()).or_default();
        f.at = None;
        match now {
            Some(e) => drop(f.entries.insert(name.into(), e)),
            None => {
                f.entries.remove(name);
                let below = format!("{place}/");
                all.retain(|p, _| p != place && !p.starts_with(&below));
            }
        }
        self.reads.lock().remove(place);
    }

    /// Tells what is in a folder.
    async fn list(self: Arc<Self>, ask: Ask, place: String) {
        let turn = self.folders.lock().entry(place.clone()).or_default().turn.clone();
        let _turn = turn.lock().await;
        let news = match self.news(&place).await {
            Ok(n) => n,
            Err(e) => {
                tracing::debug!("nothing to be seen there: {e}");
                return told(self.list_them(ask, &place, status(&e), vec![]));
            }
        };
        let Some(News { new, gone, other }) = news else {
            told(self.list_them(ask, &place, STATUS_SUCCESS, vec![]));
            return self.goes_on(place);
        };
        tracing::debug!("{} of them are told, {} folders down", new.len(), place.split('/').filter(|p| !p.is_empty()).count());
        told(self.list_them(ask, &place, STATUS_SUCCESS, new));
        self.clone().here_too(place.clone(), News { new: vec![], gone, other }).await;
        self.goes_on(place);
    }

    /// Looks into it a few more times, as somebody may still have it before them. And it is to be asked
    /// again when the next one does. Until then Windows takes it that all is known which is in there:
    /// it lets nobody make something new in a folder where that is not so.
    fn goes_on(self: &Arc<Self>, place: String) {
        let n = {
            let mut all = self.folders.lock();
            let f = all.entry(place.clone()).or_default();
            f.looks += 1;
            f.looks
        };
        let me = self.clone();
        self.spawn(async move {
            let goes = |me: &Self| !me.over.load(Relaxed) && me.folders.lock().get(&place).is_some_and(|f| f.looks == n);
            for (i, after) in LOOKS.iter().enumerate() {
                tokio::time::sleep(*after).await;
                if !goes(&me) {
                    return;
                }
                if i == 0 {
                    let (own, at) = (me.clone(), place.clone());
                    let _ = tokio::task::spawn_blocking(move || {
                        // Before that, or Windows would ask what is in there, and all this began anew.
                        own.missed(&at);
                        own.ask_again(&at);
                    })
                    .await;
                }
                match me.news(&place).await {
                    Ok(Some(n)) => me.clone().here_too(place.clone(), n).await,
                    Ok(None) => {}
                    Err(_) => return,
                }
            }
        });
    }

    /// Whether it is as it was told to Windows, or gone.
    fn same(&self, place: &str) -> bool {
        is(&self.path(place)).map_or(true, |i| i.placeholder && i.same)
    }

    /// Looks at what is in that folder which nobody has told of.
    fn missed(self: &Arc<Self>, place: &str) {
        if !self.changes {
            return;
        }
        let names = fs::read_dir(self.path(place)).into_iter().flatten().filter_map(|e| e.ok()?.file_name().into_string().ok());
        for p in names.map(|n| join(place, &n)).filter(|p| !self.same(p) && !self.looks.lock().contains_key(p)) {
            // A folder that is no longer the same has only got something new in it, which is told by itself.
            if self.known(&p).is_none_or(|e| !e.folder) {
                tracing::debug!("something is there that nobody has told of");
                self.look_at(p);
            }
        }
    }

    /// The next one who looks into that folder makes Windows ask what is in it.
    fn ask_again(&self, place: &str) {
        let at = self.path(place);
        let r = Held::open(&at, false).and_then(|h| {
            let how = CF_UPDATE_FLAG_ENABLE_ON_DEMAND_POPULATION | CF_UPDATE_FLAG_MARK_IN_SYNC;
            // SAFETY: open until this is done.
            Ok(unsafe { CfUpdatePlaceholder(h.handle(), None, None, 0, None, how, None, None) }?)
        });
        if let Err(e) = r {
            // Then it is seen when somebody opens anything in it, see `on_open`.
            tracing::debug!("a folder is not asked again{}: {e:#}", if place.is_empty() { ", the top one" } else { "" });
        }
    }

    /// Puts here what is new there, and takes away what is gone there.
    async fn here_too(self: Arc<Self>, place: String, n: News) {
        if n.new.is_empty() && n.gone.is_empty() && n.other.is_empty() {
            return;
        }
        // It waits for the disk.
        let _ = tokio::task::spawn_blocking(move || {
            if self.over.load(Relaxed) {
                return;
            }
            for n in n.gone {
                self.take_away(&join(&place, &n));
            }
            for (n, e) in n.other {
                let p = join(&place, &n);
                self.reads.lock().remove(&p);
                if let Err(why) = self.update(&p, &e) {
                    tracing::debug!("something is not as it is there: {why:#}");
                    // Somebody has it open. The next look finds it new once more.
                    if let Some(f) = self.folders.lock().get_mut(&place) {
                        (f.at, f.mark) = (None, 0);
                        f.entries.insert(n, Entry { modified_ms: 1, ..e });
                    }
                }
            }
            if !n.new.is_empty() {
                let r = self.these(&place, &n.new, |all| {
                    // SAFETY: what they point to stays until this is done.
                    unsafe { CfCreatePlaceholders(&wide(self.path(&place)), all, CF_CREATE_FLAG_NONE, None) }
                });
                told(r);
            }
        })
        .await;
    }

    /// What has changed in a folder since the last time, or None if nothing has.
    async fn news(&self, place: &str) -> Result<Option<News>, Unread> {
        let (mark, fresh) = {
            let all = self.folders.lock();
            all.get(place).map_or((0, false), |f| (f.mark, f.at.is_some_and(|t| t.elapsed() < FRESH)))
        };
        if fresh {
            return Ok(None);
        }
        let Some(seen) = self.node.look_there(&self.peer, &self.there(place), mark, PATIENCE).await? else {
            if let Some(f) = self.folders.lock().get_mut(place) {
                f.at = Some(Instant::now());
            }
            return Ok(None);
        };
        let now: HashMap<String, Entry> = seen.entries.into_iter().filter(|e| !matches!(e.name.as_str(), "" | "." | "..")).map(|e| (name_here(&e.name), e)).collect();
        let was = {
            let mut all = self.folders.lock();
            let f = all.entry(place.into()).or_default();
            (f.at, f.mark) = (Some(Instant::now()), seen.mark);
            std::mem::replace(&mut f.entries, now.clone())
        };
        let new = now.iter().filter(|(n, _)| !was.contains_key(*n)).map(|(n, e)| (n.clone(), e.clone())).collect();
        let gone = was.keys().filter(|n| !now.contains_key(*n)).cloned().collect();
        let other = now.into_iter().filter(|(n, e)| was.get(n).is_some_and(|w| !e.folder && w != e)).collect();
        Ok(Some(News { new, gone, other }))
    }

    fn about(&self, e: &Entry) -> CF_FS_METADATA {
        let t = time(e.modified_ms);
        let kind = if e.folder {
            FILE_ATTRIBUTE_DIRECTORY
        } else if self.changes {
            FILE_ATTRIBUTE_NORMAL
        } else {
            FILE_ATTRIBUTE_READONLY
        };
        CF_FS_METADATA {
            BasicInfo: FILE_BASIC_INFO { CreationTime: t, LastAccessTime: t, LastWriteTime: t, ChangeTime: t, FileAttributes: kind.0 },
            FileSize: if e.folder { 0 } else { e.size as i64 },
        }
    }

    /// Those are new in that folder.
    fn list_them(&self, ask: Ask, place: &str, is: NTSTATUS, new: Vec<(String, Entry)>) -> windows::core::Result<()> {
        self.these(place, &new, |all| {
            let d = CF_OPERATION_PARAMETERS_0_4 {
                // With them all is known that is in it, see `goes_on`.
                Flags: if is == STATUS_SUCCESS { CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_DISABLE_ON_DEMAND_POPULATION } else { CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_NONE },
                CompletionStatus: is,
                PlaceholderTotalCount: all.len() as i64,
                PlaceholderArray: if all.is_empty() { std::ptr::null_mut() } else { all.as_mut_ptr() },
                PlaceholderCount: all.len() as u32,
                EntriesProcessed: 0,
            };
            ask.answer(CF_OPERATION_TYPE_TRANSFER_PLACEHOLDERS, size_of_val(&d), CF_OPERATION_PARAMETERS_0 { TransferPlaceholders: d }).map(drop)
        })
    }

    /// Has Windows put them there, in one way or the other.
    fn these(&self, place: &str, new: &[(String, Entry)], put: impl FnOnce(&mut [CF_PLACEHOLDER_CREATE_INFO]) -> windows::core::Result<()>) -> windows::core::Result<()> {
        let names: Vec<HSTRING> = new.iter().map(|(n, _)| HSTRING::from(n)).collect();
        let mut all: Vec<CF_PLACEHOLDER_CREATE_INFO> = (new.iter().zip(&names))
            .map(|((_, e), n)| CF_PLACEHOLDER_CREATE_INFO {
                RelativeFileName: PCWSTR(n.as_ptr()),
                FsMetadata: self.about(e),
                // It has to have one. What it is goes by its place.
                FileIdentity: b"w".as_ptr().cast(),
                FileIdentityLength: 1,
                Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
                ..Default::default()
            })
            .collect();
        let r = put(&mut all);
        let there = |c: &CF_PLACEHOLDER_CREATE_INFO| [ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS].iter().any(|e| c.Result == e.to_hresult());
        for (c, (n, e)) in all.iter().zip(new).filter(|(c, _)| c.Result.is_err()) {
            if !there(c) {
                tracing::debug!("one of them cannot be shown: {}", c.Result);
            } else if !e.folder {
                // From another time.
                let _ = self.update(&join(place, n), e);
            }
        }
        r
    }

    /// Gives a file here the size and time that it has there, and forgets what was in it.
    fn update(&self, place: &str, e: &Entry) -> Result<()> {
        let at = self.path(place);
        may_change(&at);
        let h = Held::open(&at, true)?;
        // SAFETY: open until this is done.
        unsafe {
            if !h.is()?.same {
                bail!("it was changed here");
            }
            Ok(CfUpdatePlaceholder(h.handle(), Some(&self.about(e)), None, 0, None, CF_UPDATE_FLAG_MARK_IN_SYNC | CF_UPDATE_FLAG_DEHYDRATE, None, None)?)
        }
    }

    /// It is as it is there. A new name alone is a change for Windows, too.
    fn equal(&self, place: &str, m: &fs::Metadata) -> bool {
        let ms = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
        m.is_file() && self.known(place).is_some_and(|e| !e.folder && e.size == m.len() && Some(e.modified_ms) == ms)
    }

    /// The other device no longer has it. What was changed here stays.
    fn take_away(&self, place: &str) {
        let at = self.path(place);
        let Ok(m) = fs::symlink_metadata(&at) else { return };
        if m.is_dir() {
            let mut names: Vec<String> = self.folders.lock().get(place).map(|f| f.entries.keys().cloned().collect()).unwrap_or_default();
            // Whatever else is left from another time.
            names.extend(fs::read_dir(&at).into_iter().flatten().filter_map(|e| e.ok()?.file_name().into_string().ok()));
            names.sort();
            names.dedup();
            for n in names {
                self.take_away(&join(place, &n));
            }
            let _ = fs::remove_dir(&at);
            return;
        }
        let i = is(&at).unwrap_or(Is { placeholder: false, same: false });
        if i.placeholder && (i.same || self.equal(place, &m)) {
            may_change(&at);
            let _ = fs::remove_file(&at);
        } else {
            let place = if cfg!(test) { place } else { "" };
            tracing::warn!(place, placeholder = i.placeholder, "a file stays, as it is only here");
        }
    }

    /// All of it.
    fn clear(&self) {
        let mut names: Vec<String> = self.folders.lock().get("").map(|f| f.entries.keys().cloned().collect()).unwrap_or_default();
        names.extend(fs::read_dir(&self.at).into_iter().flatten().filter_map(|e| e.ok()?.file_name().into_string().ok()));
        names.sort();
        names.dedup();
        names.iter().for_each(|n| self.take_away(n));
    }

    async fn read(&self, ask: Ask, place: String, from: u64, much: u64, size: u64) {
        let f = {
            let mut all = self.reads.lock();
            all.retain(|_, r| r.1.elapsed() < Duration::from_secs(60));
            let r = all.entry(place.clone()).or_insert_with(|| (Arc::new(self.node.open_there(&self.peer, &self.there(&place))), Instant::now()));
            r.1 = Instant::now();
            r.0.clone()
        };
        let end = (from + much).min(size);
        let (mut at, start) = (from, Instant::now());
        while at < end && !self.over.load(Relaxed) {
            let want = (end - at).min(PIECE);
            let mut b = Vec::with_capacity(want as usize);
            while (b.len() as u64) < want {
                match f.read_within(at + b.len() as u64, (want - b.len() as u64) as usize, PATIENCE).await {
                    Ok(more) if more.is_empty() => {
                        tracing::debug!("a file has become shorter there");
                        self.note_old(&place);
                        return told(ask.data(STATUS_CLOUD_FILE_UNSUCCESSFUL, &[], at, end - at));
                    }
                    Ok(more) => b.extend(more),
                    Err(e) => {
                        tracing::debug!("nothing read there: {e}");
                        return told(ask.data(status(&e), &[], at, end - at));
                    }
                }
            }
            debug_assert!(at % PAGE == 0);
            if let Err(e) = ask.data(STATUS_SUCCESS, &b, at, want) {
                // Whoever read it has enough.
                return tracing::debug!("nobody wants the rest: {e}");
            }
            at += want;
        }
        tracing::debug!("{much} bytes read there in {:?}", start.elapsed());
    }

    fn note_old(&self, place: &str) {
        if let Some(f) = self.folders.lock().get_mut(split(place).0) {
            (f.at, f.mark) = (None, 0);
        }
        self.reads.lock().remove(place);
    }

    /// It goes into the bin of the other device.
    async fn bin(&self, place: &str) -> NTSTATUS {
        if self.known(place).is_none() {
            return STATUS_SUCCESS;
        }
        match self.node.bin_there(&self.peer, &self.there(place), PATIENCE).await {
            Ok(_) | Err(Unread::No(Why::Gone, _)) => {
                self.note(place, None);
                STATUS_SUCCESS
            }
            Err(e) => {
                tracing::warn!("something cannot be deleted there: {e}");
                status(&e)
            }
        }
    }

    async fn moves(&self, from: &str, to: &str) -> NTSTATUS {
        if self.known(from).is_none() {
            return STATUS_SUCCESS;
        }
        let there = join(&self.there(split(to).0), split(to).1);
        match self.node.move_there(&self.peer, &self.there(from), &there, true, PATIENCE).await {
            Ok(e) => {
                let Some(e) = e.or_else(|| self.known(from).map(|e| Entry { name: split(to).1.into(), ..e })) else { return STATUS_SUCCESS };
                let below = format!("{from}/");
                let mut all = self.folders.lock();
                let taken: Vec<(String, Folder)> = all.extract_if(|p, _| p == from || p.starts_with(&below)).collect();
                drop(all);
                self.note(from, None);
                self.note(to, Some(e));
                self.folders.lock().extend(taken.into_iter().map(|(p, f)| (format!("{to}{}", &p[from.len()..]), f)));
                STATUS_SUCCESS
            }
            Err(e) => {
                tracing::warn!("something cannot be moved there: {e}");
                status(&e)
            }
        }
    }

    /// Something was done here with what is there, or is new there. It is looked at once that has
    /// settled.
    fn look_at(self: &Arc<Self>, place: String) {
        if self.over.load(Relaxed) || place.is_empty() || place.split('/').any(is_aside) {
            return;
        }
        if self.looks.lock().insert(place.clone(), Instant::now()).is_some() {
            // Somebody already waits for it.
            return;
        }
        tracing::debug!("something is new in there, or other than it was");
        let me = self.clone();
        self.spawn(async move {
            for _ in 0..TRIES {
                let last = me.settled_since(&place).await;
                if me.over.load(Relaxed) {
                    break;
                }
                if me.look(&place).await {
                    let mut looks = me.looks.lock();
                    if looks.get(&place) == Some(&last) {
                        looks.remove(&place);
                        return;
                    }
                    // Something came meanwhile.
                    continue;
                }
                // Somebody still has it.
                tracing::debug!("it is too early for that");
                tokio::time::sleep(SOON * 3).await;
            }
            tracing::warn!("nobody could look at what is new in there");
            me.looks.lock().remove(&place);
        });
    }

    /// Waits until nothing new was told of it for a moment. That was when.
    async fn settled_since(&self, place: &str) -> Instant {
        loop {
            let last = self.looks.lock().get(place).copied().unwrap_or_else(Instant::now);
            match SOON.checked_sub(last.elapsed()) {
                Some(rest) if !rest.is_zero() => tokio::time::sleep(rest).await,
                _ => return last,
            }
        }
    }

    /// False if it is too early for that.
    async fn look(self: &Arc<Self>, place: &str) -> bool {
        let at = self.path(place);
        let (own, path) = (self.clone(), at.clone());
        let known = self.known(place).is_some();
        let found = tokio::task::spawn_blocking(move || -> Option<(fs::Metadata, Is, Option<File>)> {
            let m = fs::symlink_metadata(&path).ok()?;
            let i = is(&path).ok()?;
            // Others may read it meanwhile, but nobody write.
            let file = (own.changes && m.is_file() && !(i.placeholder && i.same)).then(|| fs::OpenOptions::new().read(true).share_mode(1).open(&path));
            match file {
                Some(Err(_)) => Some((m, i, None)),
                f => Some((m, i, f.and_then(Result::ok))),
            }
        });
        let Some((m, i, file)) = found.await.ok().flatten() else {
            tracing::debug!("it is gone again");
            return true;
        };
        if !(i.placeholder && i.same) && known {
            tracing::debug!(placeholder = i.placeholder, "something has changed here");
        }
        if i.placeholder && i.same {
            if m.is_file() {
                self.rest(place.into());
            }
            return true;
        }
        if i.placeholder && self.equal(place, &m) {
            drop(file);
            let r = tokio::task::spawn_blocking(move || settled(&at, true)).await;
            if let Ok(Err(e)) = r {
                tracing::debug!("Windows still takes it for changed: {e:#}");
            }
            return true;
        }
        if !self.changes {
            return true;
        }
        let there = join(&self.there(split(place).0), &self.known(place).map_or(split(place).1.into(), |e| e.name));
        let now = if m.is_dir() {
            if i.placeholder {
                return true;
            }
            match self.node.make_there(&self.peer, &there, true, PATIENCE).await {
                Err(Unread::No(Why::Exists, _)) => Ok(None),
                r => r,
            }
        } else {
            let Some(f) = file else { return false };
            let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
            self.node.put_there(&self.peer, &there, Arc::new(f), modified, known, PATIENCE).await
        };
        match now {
            Ok(e) => {
                let e = e.unwrap_or_else(|| Entry { name: split(place).1.into(), folder: m.is_dir(), size: m.len(), modified_ms: 0 });
                tracing::debug!("something new went over");
                self.note(place, Some(e));
                let (at, folder) = (at.clone(), m.is_dir());
                let r = tokio::task::spawn_blocking(move || settled(&at, i.placeholder)).await;
                if let Ok(Err(e)) = r {
                    tracing::debug!("it is not one of that device yet: {e:#}");
                }
                if folder {
                    // Whoever moves a folder there is not told of what is in it.
                    let inside = fs::read_dir(self.path(place)).into_iter().flatten().filter_map(|e| e.ok()?.file_name().into_string().ok());
                    inside.for_each(|n| self.look_at(join(place, &n)));
                }
                true
            }
            // The folder it is in has not yet got there.
            Err(Unread::No(Why::Gone, _)) if !known => false,
            Err(e) => {
                tracing::warn!("something cannot go over, and stays here: {e}");
                // There is another one of that name. Nobody has said that it may go.
                !matches!(e, Unread::Away)
            }
        }
    }

    /// What came of a file goes again once nobody has needed it for a while.
    fn rest(self: &Arc<Self>, place: String) {
        let me = self.clone();
        self.spawn(async move {
            tokio::time::sleep(KEEPS).await;
            if me.over.load(Relaxed) || me.used.lock().elapsed() < KEEPS {
                return;
            }
            let at = me.path(&place);
            let _ = tokio::task::spawn_blocking(move || {
                let h = Held::open(&at, true).ok()?;
                // SAFETY: open until this is done.
                unsafe { CfDehydratePlaceholder(h.handle(), 0, -1, CF_DEHYDRATE_FLAG_BACKGROUND, None) }.ok()
            })
            .await;
        });
    }
}

/// Not even Wunoo may change one that is only for reading. It gets that sign again later.
fn may_change(at: &Path) {
    if let Ok(m) = fs::symlink_metadata(at) && m.file_attributes() & FILE_ATTRIBUTE_READONLY.0 != 0 {
        let mut p = m.permissions();
        #[allow(clippy::permissions_set_readonly_false, reason = "Windows has no others")]
        p.set_readonly(false);
        let _ = fs::set_permissions(at, p);
    }
}

/// From now on it stands for the one on the other device.
fn settled(at: &Path, placeholder: bool) -> Result<()> {
    let h = Held::open(at, false)?;
    // SAFETY: open until this is done.
    unsafe {
        if placeholder {
            CfSetInSyncState(h.handle(), CF_IN_SYNC_STATE_IN_SYNC, CF_SET_IN_SYNC_FLAG_NONE, None)?;
        } else {
            let how = if at.is_dir() { CF_CONVERT_FLAG_MARK_IN_SYNC | CF_CONVERT_FLAG_ENABLE_ON_DEMAND_POPULATION } else { CF_CONVERT_FLAG_MARK_IN_SYNC };
            CfConvertToPlaceholder(h.handle(), Some(b"w".as_ptr().cast()), 1, how, None, None)?;
        }
    }
    Ok(())
}

/// A file or folder that is open as it is here, so nothing comes over because of that.
struct Held(File);

impl Held {
    /// `alone`: nobody else has it open, nor can before this is over.
    fn open(at: &Path, alone: bool) -> Result<Self> {
        let how = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS;
        let may = FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | FILE_WRITE_DATA;
        Ok(Self(fs::OpenOptions::new().access_mode(may.0).share_mode(if alone { 0 } else { 7 }).custom_flags(how.0).open(at)?))
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    fn is(&self) -> Result<Is> {
        // SAFETY: it is open.
        unsafe { state(self.handle()) }
    }
}

/// # Safety
/// It has to be open.
unsafe fn state(h: HANDLE) -> Result<Is> {
    let mut t = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: as said above, and with room for what it gives.
    let s = unsafe {
        GetFileInformationByHandleEx(h, FileAttributeTagInfo, (&raw mut t).cast(), size_of_val(&t) as u32)?;
        CfGetPlaceholderStateFromAttributeTag(t.FileAttributes, t.ReparseTag)
    };
    let has = |f: CF_PLACEHOLDER_STATE| s != CF_PLACEHOLDER_STATE_INVALID && s.0 & f.0 != 0;
    Ok(Is { placeholder: has(CF_PLACEHOLDER_STATE_PLACEHOLDER), same: has(CF_PLACEHOLDER_STATE_IN_SYNC) })
}

fn is(at: &Path) -> Result<Is> {
    let how = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS;
    let f = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES.0).custom_flags(how.0).open(at)?;
    // SAFETY: open until this is done.
    unsafe { state(HANDLE(f.as_raw_handle())) }
}

/// Looks for what is new here, in a thread of its own. The handle is there for as long as that is.
fn watch(shelf: Arc<Shelf>) -> Result<(isize, JoinHandle<()>)> {
    let dir = fs::OpenOptions::new().access_mode(FILE_LIST_DIRECTORY.0).share_mode(7).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(&shelf.at)?;
    let h = dir.as_raw_handle() as isize;
    let thread = thread::Builder::new().name("folders".into()).spawn(move || {
        let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
        let mut b = vec![0u64; 8192];
        let all_missed = || {
            let known: Vec<_> = shelf.folders.lock().keys().cloned().collect();
            for f in known {
                shelf.missed(&f);
                // Windows takes it now that all is known which is in there.
                shelf.ask_again(&f);
            }
        };
        let mut wrong = 0;
        while !shelf.over.load(Relaxed) {
            let mut n = 0;
            // SAFETY: there is so much room, at an even place.
            let r = unsafe { ReadDirectoryChangesW(HANDLE(dir.as_raw_handle()), b.as_mut_ptr().cast(), (b.len() * 8) as u32, true, what, Some(&mut n), None, None) };
            if shelf.over.load(Relaxed) {
                break;
            }
            // Nothing at all: it was more than there is room for.
            if r.is_err() || n == 0 {
                tracing::debug!("Windows did not tell what has changed: {r:?}");
                wrong = if r.is_err() { wrong + 1 } else { 0 };
                if wrong > 30 {
                    tracing::warn!("nobody tells any more what is new in there");
                    break;
                }
                // It may go on for a while.
                thread::sleep(Duration::from_secs(1));
                all_missed();
                continue;
            }
            wrong = 0;
            let mut at = 0;
            loop {
                // SAFETY: Windows has put them there one after the other, each with the way to the next.
                let (i, name) = unsafe {
                    let i = &*b.as_ptr().cast::<u8>().add(at).cast::<FILE_NOTIFY_INFORMATION>();
                    (i, std::slice::from_raw_parts(i.FileName.as_ptr(), i.FileNameLength as usize / 2))
                };
                if i.Action != FILE_ACTION_REMOVED && let Ok(place) = String::from_utf16(name) {
                    let place = place.replace('\\', "/");
                    // What was told to Windows is not new. If it is written into, its end is told, but not
                    // if somebody put another file in its place, as many programs do to save one.
                    let known = shelf.known(&place).is_some();
                    tracing::trace!(action = i.Action.0, known, "something happens in there");
                    if !known || [FILE_ACTION_MODIFIED, FILE_ACTION_RENAMED_NEW_NAME].contains(&i.Action) && !shelf.same(&place) {
                        shelf.look_at(place);
                    }
                }
                if i.NextEntryOffset == 0 {
                    break;
                }
                at += i.NextEntryOffset as usize;
            }
        }
    })?;
    Ok((h, thread))
}

#[cfg(test)]
mod tests {
    use std::{os::windows::process::CommandExt, process::Command};

    use super::*;
    use crate::pair::two;

    /// What another program says to that. This one is not told anything new, as it is the one that
    /// tells.
    fn other(script: &str) -> String {
        // Without a window, which would take the keys away from other tests.
        let o = Command::new("powershell").creation_flags(0x0800_0000).args(["-NoProfile", "-NonInteractive", "-Command", script]).output().unwrap();
        let (said, wrong) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(o.status.success() && wrong.trim().is_empty(), "{script}: {said} {wrong}");
        said.trim().replace("\r\n", "\n")
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
            thread::sleep(Duration::from_millis(100));
        }
        println!("{what} after {:?}", start.elapsed());
    }

    fn phone(b: &Node, changes: bool) -> Device {
        Device { id: b.id(), name: "Ana's phone".into(), sign: "phone", changes, top: String::new() }
    }

    fn film() -> Vec<u8> {
        (0..20_000_003u64).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect()
    }

    fn begin(name: &str) -> (PathBuf, PathBuf) {
        let _ = tracing_subscriber::fmt().with_env_filter("warn,wunoo=debug").with_test_writer().try_init();
        let t = std::env::temp_dir().canonicalize().unwrap().join(format!("wunoo-{name}-{}", std::process::id()));
        let t = PathBuf::from(t.to_str().unwrap().trim_start_matches(r"\\?\"));
        let shared = t.join("shared");
        fs::create_dir_all(shared.join("DCIM")).unwrap();
        (t, shared)
    }

    #[test]
    fn any_program_can_open_what_is_there() {
        let (t, shared) = begin("folders");
        let film = film();
        fs::write(shared.join("DCIM/film.mp4"), &film).unwrap();
        fs::write(shared.join("DCIM/note.txt"), "hello").unwrap();
        for i in 0..1000 {
            fs::create_dir_all(shared.join("many")).unwrap();
            fs::write(shared.join(format!("many/IMG_{i:04}.jpg")), format!("{i}")).unwrap();
        }
        fs::create_dir(shared.join("films")).unwrap();
        for i in 0..8 {
            fs::write(shared.join(format!("films/{i}.mp4")), &film[i * 1000..i * 1000 + 5_000_003 + i * 70_001]).unwrap();
        }
        let (a, b) = two(&t, false);
        let within = t.join("home/Wunoo");
        let m = Mount::new(a.clone(), phone(&b, false), &within, || {}).unwrap();
        let at = m.path().to_path_buf();
        assert_eq!(at, within.join("Ana's phone"));
        let q = |p: &str| format!("'{}'", at.join(p).display().to_string().replace('\'', "''"));
        let names = |p: &str| other(&format!("(Get-ChildItem -LiteralPath {} | Sort-Object Name).Name", q(p)));
        assert_eq!(names(""), "DCIM\nfilms\nmany");
        assert_eq!(names("DCIM"), "film.mp4\nnote.txt");
        let start = Instant::now();
        assert_eq!(names("many").lines().count(), 1000);
        println!("1000 of them after {:?}", start.elapsed());
        assert_eq!(other(&format!("(Get-Item -LiteralPath {}).Length", q("DCIM/film.mp4"))), film.len().to_string());
        assert_eq!(other(&format!("Get-Content -Raw -LiteralPath {}", q("DCIM/note.txt"))), "hello");

        // Something in the middle of it.
        let part = other(&format!(
            "$f = [IO.File]::OpenRead({}); $null = $f.Seek(9000001, 0); $b = New-Object byte[] 5; $null = $f.Read($b, 0, 5); $f.Close(); $b -join ','",
            q("DCIM/film.mp4")
        ));
        assert_eq!(part, film[9_000_001..9_000_006].iter().map(u8::to_string).collect::<Vec<_>>().join(","));
        let start = Instant::now();
        other(&format!("Copy-Item -LiteralPath {} -Destination '{}'", q("DCIM/film.mp4"), t.join("copy.mp4").display()));
        println!("20 MB after {:?}", start.elapsed());
        let differ = |copy: &[u8], film: &[u8]| {
            let wrong: Vec<_> = copy.iter().zip(film).enumerate().filter(|(_, (a, b))| a != b).map(|(i, (a, _))| (i, *a)).collect();
            format!("{} of {} bytes are there, wrong from {:?} to {:?}, {} in all, {} of them 0", copy.len(), film.len(), wrong.first(), wrong.last(), wrong.len(), wrong.iter().filter(|w| w.1 == 0).count())
        };
        let copy = fs::read(t.join("copy.mp4")).unwrap();
        if copy != film {
            // Whether it came so, or was copied so.
            let here = fs::read(at.join("DCIM/film.mp4")).unwrap();
            panic!("the copy: {}; what is here: {}", differ(&copy, &film), differ(&here, &film));
        }
        // Several at once, and each ends elsewhere. Wait-Process loses count when some end at the same moment.
        let film_there = |i: usize| &film[i * 1000..i * 1000 + 5_000_003 + i * 70_001];
        let from = q("films");
        other(&format!(
            "$all = 0..7 | %{{ Start-Process -PassThru -WindowStyle Hidden cmd -ArgumentList ('/c copy /b \"' + {from} + '\\' + $_ + '.mp4\" \"{0}\\' + $_ + '.mp4\"') }}; $all | %{{ $_.WaitForExit() }}",
            t.display()
        ));
        let wrong: Vec<_> = (0..8)
            .filter_map(|i| {
                let copy = fs::read(t.join(format!("{i}.mp4"))).unwrap_or_default();
                let here = || fs::read(at.join(format!("films/{i}.mp4"))).unwrap_or_default();
                (copy != film_there(i)).then(|| format!("{i}: the copy: {}; what is here: {}", differ(&copy, film_there(i)), differ(&here(), film_there(i))))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));

        // What is new there is seen here, and what is gone is not.
        fs::write(shared.join("DCIM/new.txt"), "new").unwrap();
        fs::write(shared.join("DCIM/note.txt"), "hello again").unwrap();
        thread::sleep(FRESH);
        names("DCIM");
        until("what has changed there is read", || other(&format!("Get-Content -Raw -LiteralPath {}", q("DCIM/note.txt"))) == "hello again");
        assert_eq!(other(&format!("Get-Content -Raw -LiteralPath {}", q("DCIM/new.txt"))), "new");
        fs::remove_file(shared.join("DCIM/new.txt")).unwrap();
        until("what is gone there is gone here", || {
            thread::sleep(FRESH);
            names("DCIM") == "film.mp4\nnote.txt"
        });

        // Nothing goes there because it goes here.
        drop(m);
        assert!(!at.exists() && !within.exists());
        assert!(fs::read(shared.join("DCIM/film.mp4")).unwrap() == film);
        assert_eq!(fs::read_dir(shared.join("many")).unwrap().count(), 1000);
        a.shutdown();
        b.shutdown();
        fs::remove_dir_all(&t).unwrap();
    }

    /// Takes a minute. Of so few, one would have been wrong in most runs before, see docs/RESEARCH.md.
    #[test]
    #[ignore]
    fn copies_are_whole() {
        let (t, shared) = begin("copies");
        let film = film();
        let many = 240usize;
        let part = |i: usize| &film[i * 1000..i * 1000 + (3 + i % 4) * 1024 * 1024 + 1 + i * 331];
        for i in 0..many {
            fs::write(shared.join(format!("DCIM/{i}.bin")), part(i)).unwrap();
        }
        let (a, b) = two(&t, false);
        let m = Mount::new(a.clone(), phone(&b, false), &t.join("home/Wunoo"), || {}).unwrap();
        let at = m.path().join("DCIM");
        // As the Explorer does, as many programs at once, and every second one is looked into before.
        thread::scope(|s| {
            for w in 0..4usize {
                let (at, t) = (at.display().to_string().replace('\'', "''"), t.display().to_string());
                s.spawn(move || {
                    other(&format!(
                        "for ($i = {w}; $i -lt {many}; $i += 4) {{ $p = '{at}\\' + $i + '.bin'; if ($i % 8 -ge 4) {{ $f = [IO.File]::OpenRead($p); $null = $f.Seek(500001, 0); $b = New-Object byte[] 5; $null = $f.Read($b, 0, 5); $f.Close() }}; Copy-Item -LiteralPath $p -Destination ('{t}\\' + $i + '.bin') }}"
                    ))
                });
            }
        });
        let bad: Vec<usize> = (0..many).filter(|i| fs::read(t.join(format!("{i}.bin"))).unwrap_or_default() != part(*i)).collect();
        assert!(bad.is_empty(), "{} of {many} are not like the file: {bad:?}", bad.len());
        drop(m);
        a.shutdown();
        b.shutdown();
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn what_is_changed_here_is_changed_there() {
        let (t, shared) = begin("changes");
        fs::write(shared.join("DCIM/note.txt"), "hello").unwrap();
        fs::write(shared.join("old.txt"), "old").unwrap();
        let (a, b) = two(&t, true);
        let m = Mount::new(a.clone(), phone(&b, true), &t.join("home/Wunoo"), || {}).unwrap();
        let at = m.path().to_path_buf();
        let q = |p: &str| format!("'{}'", at.join(p).display().to_string().replace('\'', "''"));
        let has = |p: &str, what: &str| fs::read_to_string(shared.join(p)).is_ok_and(|s| s == what);
        // Nobody has looked into these folders yet.
        assert_eq!(other(&format!("Get-Content -Raw -LiteralPath {}", q("DCIM/note.txt"))), "hello");
        other(&format!("Get-ChildItem -Recurse -LiteralPath {}", q("")));

        other(&format!("[IO.File]::WriteAllText({}, 'new one')", q("new.txt")));
        until("a new file is there", || has("new.txt", "new one"));
        // So many at once that Windows does not tell of all of them.
        other(&format!("$null = New-Item -ItemType Directory {0}; 1..1500 | %{{ [IO.File]::WriteAllText({0} + '/a file with a rather long name ' + $_ + '.txt', 'one of them') }}", q("Many")));
        until("many new ones are there", || fs::read_dir(shared.join("Many")).is_ok_and(|d| d.count() == 1500));
        // The same right after somebody has looked into that folder.
        other(&format!("Get-ChildItem {}; Set-Content -NoNewline -LiteralPath {} 'new too'", q("DCIM"), q("DCIM/new.txt")));
        until("a new file in a folder is there", || has("DCIM/new.txt", "new too"));
        other(&format!("[IO.File]::WriteAllText({}, 'hello to you')", q("DCIM/note.txt")));
        until("a changed file is there", || has("DCIM/note.txt", "hello to you"));
        other(&format!("$null = New-Item -ItemType Directory {0}; [IO.File]::WriteAllText({1}, 'in it')", q("Trip"), q("Trip/a.txt")));
        until("a new folder is there with what is in it", || has("Trip/a.txt", "in it"));
        other(&format!("Rename-Item -LiteralPath {} 'newer.txt'", q("new.txt")));
        until("it has another name there", || has("newer.txt", "new one") && !shared.join("new.txt").exists());
        other(&format!("Move-Item -LiteralPath {} -Destination {}", q("newer.txt"), q("Trip/newer.txt")));
        until("it is in the other folder there", || has("Trip/newer.txt", "new one") && !shared.join("newer.txt").exists());
        other(&format!("Remove-Item -LiteralPath {}", q("old.txt")));
        until("what was deleted here is no longer there", || !shared.join("old.txt").exists());
        assert!(fs::read_dir(t.join("bin")).unwrap().count() > 0, "it is not in the bin there");

        drop(m);
        assert!(has("DCIM/note.txt", "hello to you") && has("Trip/a.txt", "in it") && has("Trip/newer.txt", "new one"));
        assert!(!at.exists());
        a.shutdown();
        b.shutdown();
        fs::remove_dir_all(&t).unwrap();
    }
}
