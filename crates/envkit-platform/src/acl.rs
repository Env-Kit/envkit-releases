//! Windows: who may open EnvKit's data folder.
//!
//! A folder made under `C:\ProgramData` (the classic installer's default data folder) inherits
//! `BUILTIN\Users:(RX)` plus "create files": every local user could read `certs\ca.key` (a root
//! this machine trusts), the MCP token in `mcp.json`, the MySQL root password in `config.toml`,
//! and add files under `services\`. A data folder outside the user's
//! profile therefore carries a protected access list: no inheritance from its parent, full control
//! for its user, SYSTEM and Administrators, and nothing else, on the folder and on everything in
//! it ([`protect_tree`]). New files inherit it.
//!
//! The elevated helper applies it too (`repair-data-dir`), so nothing here follows a link (#20):
//! every item is opened with `FILE_FLAG_OPEN_REPARSE_POINT` and changed through that handle. A
//! junction or symlink gets the access list on the link itself and is never entered; a folder is
//! only entered when its real path is still below the root's.

/// `NT AUTHORITY\SYSTEM`.
pub const SID_SYSTEM: &str = "S-1-5-18";
/// `BUILTIN\Administrators`.
pub const SID_ADMINS: &str = "S-1-5-32-544";

/// One entry of an access list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ace {
    pub allow: bool,
    pub sid: String,
    pub mask: u32,
}

/// What a file or folder says about access to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Security {
    pub owner: String,
    /// The access list takes nothing from the parent folder.
    pub protected: bool,
    pub aces: Vec<Ace>,
}

fn trusted(sid: &str, user: &str) -> bool {
    [user, SID_SYSTEM, SID_ADMINS].iter().any(|t| t.eq_ignore_ascii_case(sid))
}

/// The accounts and groups, other than `user`, SYSTEM and Administrators, this access list lets in.
pub fn others_with_access(sec: &Security, user: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for a in sec.aces.iter().filter(|a| a.allow && a.mask != 0 && !trusted(&a.sid, user)) {
        if !out.contains(&a.sid) {
            out.push(a.sid.clone());
        }
    }
    out
}

/// The owner an elevated repair accepts for the data folder itself: the user it repairs for,
/// Administrators (what an elevated classic EnvKit leaves) or SYSTEM. Anyone else's folder is
/// not this user's data folder.
pub fn owner_allowed(owner: &str, user: &str) -> bool {
    trusted(owner, user)
}

/// Which access list an item gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The data folder: protected, inherited by everything below.
    Root,
    /// A folder below it: the same entries, as inherited ones.
    Dir,
    /// A file below it.
    File,
    /// A file with a secret in it, wherever it is: protected, its own entries.
    PrivateFile,
}

/// The access list as SDDL: full control for `user`, SYSTEM and Administrators.
pub fn sddl(kind: Kind, user: &str) -> String {
    let (control, flags) = match kind {
        Kind::Root => ("PARAI", "OICI"),
        Kind::Dir => ("ARAI", "OICIID"),
        Kind::File => ("ARAI", "ID"),
        Kind::PrivateFile => ("PARAI", ""),
    };
    let ace = |sid: &str| format!("(A;{flags};FA;;;{sid})");
    format!("D:{control}{}{}{}", ace(user), ace(SID_SYSTEM), ace(SID_ADMINS))
}

/// A file's own access list as SDDL, for the file that takes its place.
#[cfg(any(windows, test))]
fn own_sddl(sec: &Security) -> String {
    let ace = |a: &Ace| format!("({};;{:#x};;;{})", if a.allow { 'A' } else { 'D' }, a.mask, a.sid);
    format!("D:PAI{}", sec.aces.iter().map(ace).collect::<String>())
}

/// What [`protect_tree`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Files and folders that now carry the access list.
    pub changed: u64,
    /// Junctions and symlinks: changed themselves, never entered.
    pub links: u64,
    /// Files with more than one name (hard links), left alone by an elevated repair: the other
    /// name may be outside the data folder.
    pub hard_links: u64,
    /// Items that could not be changed (someone else's, or a folder that could not be listed).
    pub failed: u64,
    pub first_failure: Option<String>,
}

impl Outcome {
    pub fn summary(&self) -> String {
        let mut s = format!("{} files and folders", self.changed + self.links);
        if self.hard_links > 0 {
            s.push_str(&format!(", {} hard-linked files left as they are", self.hard_links));
        }
        if self.failed > 0 {
            s.push_str(&format!(", {} could not be changed (first: {})", self.failed, self.first_failure.as_deref().unwrap_or("?")));
        }
        s
    }
}

#[cfg(windows)]
pub use sys::*;

#[cfg(windows)]
mod sys {
    use super::*;
    use std::ffi::c_void;
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LUID};
    use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        AclSizeInformation, AdjustTokenPrivileges, GetAce, GetAclInformation, GetSecurityDescriptorControl, GetTokenInformation, LookupPrivilegeValueW, SetKernelObjectSecurity, TokenUser,
        ACCESS_ALLOWED_ACE, ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SECURITY_ATTRIBUTES, SE_DACL_PROTECTED, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER, UNPROTECTED_DACL_SECURITY_INFORMATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, BY_HANDLE_FILE_INFORMATION, CREATE_NEW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;
    /// Read, write and delete sharing: a file a running service has open is still reached.
    const SHARE_ALL: u32 = 7;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// The item itself, never what a link points at.
    fn open(path: &Path, access: u32) -> io::Result<File> {
        std::fs::OpenOptions::new().access_mode(access).share_mode(SHARE_ALL).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path)
    }

    /// (attributes, number of names).
    fn info(f: &File) -> io::Result<(u32, u32)> {
        // SAFETY: an open handle and a correctly sized, zeroed out-struct.
        unsafe {
            let mut i: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            if GetFileInformationByHandle(f.as_raw_handle() as HANDLE, &mut i) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok((i.dwFileAttributes, i.nNumberOfLinks))
        }
    }

    /// Where the handle really is (`\\?\C:\…`), in lower case.
    fn final_path(f: &File) -> io::Result<String> {
        let mut buf = vec![0u16; 1024];
        loop {
            // SAFETY: buf holds buf.len() characters.
            let n = unsafe { GetFinalPathNameByHandleW(f.as_raw_handle() as HANDLE, buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
            if n == 0 {
                return Err(io::Error::last_os_error());
            }
            if n < buf.len() {
                return Ok(String::from_utf16_lossy(&buf[..n]).to_lowercase());
            }
            buf.resize(n + 1, 0);
        }
    }

    unsafe fn sid_string(sid: PSID) -> io::Result<String> {
        let mut s: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut s) == 0 {
            return Err(io::Error::last_os_error());
        }
        let n = (0..).take_while(|i| *s.add(*i) != 0).count();
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
        LocalFree(s.cast());
        Ok(out)
    }

    fn security_of(f: &File) -> io::Result<Security> {
        // SAFETY: the descriptor GetSecurityInfo allocates outlives every pointer into it and is
        // freed once; each ACE is read within the size its header gives.
        unsafe {
            let mut owner: PSID = std::ptr::null_mut();
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            let rc =
                GetSecurityInfo(f.as_raw_handle() as HANDLE, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut sd);
            if rc != 0 {
                return Err(io::Error::from_raw_os_error(rc as i32));
            }
            let result = (|| {
                let mut control = 0u16;
                let mut rev = 0u32;
                if GetSecurityDescriptorControl(sd, &mut control, &mut rev) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let owner = if owner.is_null() { String::new() } else { sid_string(owner)? };
                let mut aces = vec![];
                if dacl.is_null() {
                    // No access list at all: everyone, everything.
                    aces.push(Ace { allow: true, sid: "S-1-1-0".into(), mask: u32::MAX });
                } else {
                    let mut size: ACL_SIZE_INFORMATION = std::mem::zeroed();
                    if GetAclInformation(dacl, (&mut size as *mut ACL_SIZE_INFORMATION).cast(), std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation) == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    for i in 0..size.AceCount {
                        let mut ace: *mut c_void = std::ptr::null_mut();
                        if GetAce(dacl, i, &mut ace) == 0 {
                            return Err(io::Error::last_os_error());
                        }
                        let a = &*(ace as *const ACCESS_ALLOWED_ACE);
                        let allow = match a.Header.AceType {
                            ACCESS_ALLOWED_ACE_TYPE => true,
                            ACCESS_DENIED_ACE_TYPE => false,
                            // Object and callback entries have another layout: said as an entry
                            // for someone unknown, so the list never reads as private.
                            _ => {
                                aces.push(Ace { allow: true, sid: format!("ace-type-{}", a.Header.AceType), mask: u32::MAX });
                                continue;
                            }
                        };
                        aces.push(Ace { allow, sid: sid_string((&a.SidStart as *const u32) as PSID)?, mask: a.Mask });
                    }
                }
                Ok(Security { owner, protected: control & SE_DACL_PROTECTED != 0, aces })
            })();
            LocalFree(sd);
            result
        }
    }

    /// Owner and access list of the item at `path` itself (a link is not followed).
    pub fn read_security(path: &Path) -> io::Result<Security> {
        security_of(&open(path, READ_CONTROL)?)
    }

    /// The first part of `path` (the folder itself or one above it) that is a junction, a symlink
    /// or any other reparse point.
    pub fn reparse_component(path: &Path) -> io::Result<Option<PathBuf>> {
        use std::os::windows::fs::MetadataExt;
        let mut parts: Vec<&Path> = path.ancestors().filter(|a| a.parent().is_some()).collect();
        parts.reverse();
        for part in parts {
            if std::fs::symlink_metadata(part)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Ok(Some(part.to_path_buf()));
            }
        }
        Ok(None)
    }

    /// This process's user as a string SID.
    pub fn current_user_sid() -> io::Result<String> {
        // SAFETY: a token of this process read into an 8-byte aligned buffer, then closed.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut buf = vec![0u64; 64];
            let mut len = 0u32;
            let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len);
            let err = io::Error::last_os_error();
            CloseHandle(token);
            if ok == 0 {
                return Err(err);
            }
            sid_string((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid)
        }
    }

    /// Backup, restore and take-ownership rights switched on in this (elevated) process, so an
    /// item whose access list shuts administrators out can still be opened and re-owned. Best
    /// effort: without them such an item is reported as failed.
    fn enable_repair_privileges() {
        // SAFETY: this process's token, adjusted with correctly sized structs, then closed.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
                return;
            }
            for name in ["SeBackupPrivilege", "SeRestorePrivilege", "SeTakeOwnershipPrivilege"] {
                let mut luid = LUID { LowPart: 0, HighPart: 0 };
                if LookupPrivilegeValueW(std::ptr::null(), wide(name).as_ptr(), &mut luid) == 0 {
                    continue;
                }
                let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
                AdjustTokenPrivileges(token, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut());
            }
            CloseHandle(token);
        }
    }

    /// A security descriptor built from SDDL, freed on drop.
    struct Descriptor(PSECURITY_DESCRIPTOR);
    impl Descriptor {
        fn new(sddl: &str) -> io::Result<Self> {
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: a NUL-terminated string; the descriptor is owned by the returned value.
            if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(sddl).as_ptr(), 1, &mut sd, std::ptr::null_mut()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(sd))
        }
        /// Applied to the open item itself (the kernel call: nothing is looked up by name, and
        /// nothing below the item is touched).
        fn apply(&self, f: &File, what: u32) -> io::Result<()> {
            // SAFETY: an open handle and a valid descriptor.
            if unsafe { SetKernelObjectSecurity(f.as_raw_handle() as HANDLE, what, self.0) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }
    impl Drop for Descriptor {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe { LocalFree(self.0) };
        }
    }

    const SET_PROTECTED: u32 = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    const SET_INHERITED: u32 = DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION;

    /// A just-created file with a secret in it (`ca.key`, `mcp.json`, `config.toml`, …), opened
    /// with `WRITE_DAC`: only `user`, SYSTEM and Administrators, whatever its folder would hand
    /// down. Called before the secret is written into it.
    pub fn protect_private_file(f: &File, user: &str) -> io::Result<()> {
        Descriptor::new(&sddl(Kind::PrivateFile, user))?.apply(f, SET_PROTECTED)
    }

    /// A new file for a secret, which nobody but `user`, SYSTEM and Administrators can open at any
    /// moment: it is made with that access list, not given it afterwards. An error when the list
    /// can't be made or did not take, unless the volume keeps no lists at all (FAT). The caller
    /// removes the file after an error.
    pub fn create_private_file(path: &Path, user: &str) -> io::Result<File> {
        let list = Descriptor::new(&sddl(Kind::PrivateFile, user))?;
        let attributes = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: list.0, bInheritHandle: 0 };
        let name = long_name(path)?;
        // SAFETY: a NUL-terminated name, and a descriptor that outlives the call; the handle is owned
        // by the File from here on.
        let f = unsafe {
            let h = CreateFileW(name.as_ptr(), GENERIC_WRITE | READ_CONTROL, SHARE_ALL, &attributes, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut());
            if h == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            File::from_raw_handle(h as _)
        };
        // A list that is seen to be there needs no answer about the volume.
        if !security_of(&f).is_ok_and(|s| s.protected) && keeps_lists(&f)? {
            return Err(io::Error::other("the file could not be closed to other users"));
        }
        Ok(f)
    }

    /// `path` for a call that std does not make: whole, and past the 260 characters of a plain one.
    fn long_name(path: &Path) -> io::Result<Vec<u16>> {
        let whole: Vec<u16> = std::path::absolute(path)?.as_os_str().encode_wide().collect();
        let starts = |with: &str| whole.starts_with(&with.encode_utf16().collect::<Vec<_>>());
        let (prefix, rest) = if starts(r"\\?\") || starts(r"\\.\") {
            ("", &whole[..])
        } else if starts(r"\\") {
            (r"\\?\UNC\", &whole[2..])
        } else {
            (r"\\?\", &whole[..])
        };
        Ok(prefix.encode_utf16().chain(rest.iter().copied()).chain(Some(0)).collect())
    }

    /// Whether the volume `dir` is on stores access lists. An error is no answer, never a "no".
    pub fn folder_keeps_lists(dir: &Path) -> io::Result<bool> {
        keeps_lists(&std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).share_mode(SHARE_ALL).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir)?)
    }

    /// Whether the volume the file is on stores access lists.
    fn keeps_lists(f: &File) -> io::Result<bool> {
        const FILE_PERSISTENT_ACLS: u32 = 0x8;
        let mut flags = 0u32;
        // SAFETY: an open handle; only the flags are asked for.
        let ok = unsafe { GetVolumeInformationByHandleW(f.as_raw_handle() as HANDLE, std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut(), &mut flags, std::ptr::null_mut(), 0) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(flags & FILE_PERSISTENT_ACLS != 0)
    }

    /// The same for a file that replaces one with an access list of its own (`old.protected`): it
    /// gets that list. An entry that is no plain allow or deny is an error, and nothing is set.
    pub fn keep_own_list(f: &File, old: &Security) -> io::Result<()> {
        Descriptor::new(&own_sddl(old))?.apply(f, SET_PROTECTED)
    }

    struct Lists {
        root: Descriptor,
        dir: Descriptor,
        file: Descriptor,
        owner: Descriptor,
    }

    enum Item {
        Dir,
        File,
        Link,
        HardLink,
    }

    fn protect_item(path: &Path, user: &str, admin: bool, base: &str, lists: &Lists) -> io::Result<Item> {
        let access = READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES | if admin { WRITE_OWNER } else { 0 };
        let f = open(path, access)?;
        let (attrs, names) = info(&f)?;
        let dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
        let link = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        if !dir && !link && names > 1 && admin {
            return Ok(Item::HardLink);
        }
        if dir && !link {
            // Still inside the data folder (a parent swapped for a junction since it was listed).
            let real = final_path(&f)?;
            if !(real.len() > base.len() && real.starts_with(base) && real.as_bytes()[base.len()] == b'\\') {
                return Err(io::Error::other(format!("it is outside the data folder ({real})")));
            }
        }
        if admin && !owner_allowed(&security_of(&f)?.owner, user) {
            // Someone else's file in this user's data folder: its owner could hand the rights
            // straight back. Administrators own it from here on.
            lists.owner.apply(&f, OWNER_SECURITY_INFORMATION)?;
        }
        (if dir { &lists.dir } else { &lists.file }).apply(&f, SET_INHERITED)?;
        Ok(match (link, dir) {
            (true, _) => Item::Link,
            (false, true) => Item::Dir,
            (false, false) => Item::File,
        })
    }

    /// Gives `root` and everything in it the private access list (module docs).
    ///
    /// `admin`: the elevated helper. It also takes over items someone else owns, and it insists
    /// that the folder's owner is `user`, Administrators or SYSTEM. Without it (the daemon, as the
    /// user) only what this user may change is changed; the rest is counted in `failed`.
    ///
    /// Refused outright, with nothing changed: a `root` that is (or sits below) a junction, a
    /// symlink or a mount point, and with `admin` a root owned by someone else.
    pub fn protect_tree(root: &Path, user: &str, admin: bool) -> Result<Outcome, String> {
        let at = |e: io::Error| format!("{}: {e}", root.display());
        let refuse_link = || -> Result<(), String> {
            match reparse_component(root).map_err(at)? {
                Some(link) => Err(format!("{} is a junction, a symbolic link or a mount point; EnvKit changes access rights only on a real folder", link.display())),
                None => Ok(()),
            }
        };
        if admin {
            enable_repair_privileges();
        }
        refuse_link()?;
        let f = open(root, READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES).map_err(at)?;
        let (attrs, _) = info(&f).map_err(at)?;
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 || attrs & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(format!("{} is not a real folder", root.display()));
        }
        // Again, now that the folder itself is held open: a part swapped in between is seen.
        refuse_link()?;
        if admin {
            let owner = security_of(&f).map_err(at)?.owner;
            if !owner_allowed(&owner, user) {
                return Err(format!("{} belongs to another account ({owner}), not to {user}, Administrators or SYSTEM; its access rights are left as they are", root.display()));
            }
        }
        let base = final_path(&f).map_err(at)?;
        let base = base.trim_end_matches('\\');
        let lists = (|| -> io::Result<Lists> {
            Ok(Lists {
                root: Descriptor::new(&sddl(Kind::Root, user))?,
                dir: Descriptor::new(&sddl(Kind::Dir, user))?,
                file: Descriptor::new(&sddl(Kind::File, user))?,
                owner: Descriptor::new(&format!("O:{SID_ADMINS}"))?,
            })
        })()
        .map_err(at)?;
        lists.root.apply(&f, SET_PROTECTED).map_err(at)?;
        let mut out = Outcome { changed: 1, ..Outcome::default() };
        let fail = |out: &mut Outcome, p: &Path, e: io::Error| {
            out.failed += 1;
            out.first_failure.get_or_insert_with(|| format!("{}: {e}", p.display()));
        };
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                Err(e) => {
                    fail(&mut out, &dir, e);
                    continue;
                }
            };
            for entry in entries {
                let path = match entry {
                    Ok(e) => e.path(),
                    Err(e) => {
                        fail(&mut out, &dir, e);
                        continue;
                    }
                };
                match protect_item(&path, user, admin, base, &lists) {
                    Ok(Item::Dir) => {
                        out.changed += 1;
                        stack.push(path);
                    }
                    Ok(Item::File) => out.changed += 1,
                    Ok(Item::Link) => out.links += 1,
                    Ok(Item::HardLink) => out.hard_links += 1,
                    // Gone since the listing (a temp file, a pid file): nothing to protect.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => fail(&mut out, &path, e),
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "S-1-5-21-1-2-3-1001";

    fn sec(protected: bool, aces: &[(bool, &str, u32)]) -> Security {
        Security { owner: USER.into(), protected, aces: aces.iter().map(|(allow, sid, mask)| Ace { allow: *allow, sid: sid.to_string(), mask: *mask }).collect() }
    }

    #[test]
    fn only_the_user_system_and_administrators_are_private() {
        let private = sec(true, &[(true, USER, 0x1f01ff), (true, SID_SYSTEM, 0x1f01ff), (true, SID_ADMINS, 0x1f01ff)]);
        assert!(others_with_access(&private, USER).is_empty());
        // What C:\ProgramData hands down: Users read, Users create, the creator.
        let inherited = sec(false, &[(true, SID_SYSTEM, 0x1f01ff), (true, SID_ADMINS, 0x1f01ff), (true, "S-1-3-0", 0x1000_0000), (true, "S-1-5-32-545", 0x1200a9), (true, "S-1-5-32-545", 0x116)]);
        assert_eq!(others_with_access(&inherited, USER), vec!["S-1-3-0".to_string(), "S-1-5-32-545".to_string()]);
        // Another user's entry counts; a deny entry and an empty one do not.
        let other = sec(true, &[(true, "S-1-5-21-1-2-3-1002", 0x1200a9), (false, "S-1-1-0", 0x1f01ff), (true, "S-1-5-11", 0)]);
        assert_eq!(others_with_access(&other, USER), vec!["S-1-5-21-1-2-3-1002".to_string()]);
    }

    #[test]
    fn a_files_own_list_is_written_entry_by_entry() {
        let own = sec(true, &[(false, "S-1-5-32-546", 0x1f01ff), (true, USER, 0x1200a9)]);
        assert_eq!(own_sddl(&own), format!("D:PAI(D;;0x1f01ff;;;S-1-5-32-546)(A;;0x1200a9;;;{USER})"));
    }

    #[test]
    fn a_repaired_folder_belongs_to_its_user_or_the_system() {
        assert!(owner_allowed(USER, USER));
        assert!(owner_allowed(SID_ADMINS, USER));
        assert!(owner_allowed(SID_SYSTEM, USER));
        assert!(!owner_allowed("S-1-5-21-1-2-3-1002", USER));
        assert!(!owner_allowed("S-1-5-32-545", USER));
        assert!(!owner_allowed("", USER));
    }

    #[test]
    fn the_access_lists_name_three_accounts_and_only_the_root_blocks_inheritance() {
        assert_eq!(sddl(Kind::Root, USER), format!("D:PARAI(A;OICI;FA;;;{USER})(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)"));
        assert_eq!(sddl(Kind::Dir, USER), format!("D:ARAI(A;OICIID;FA;;;{USER})(A;OICIID;FA;;;S-1-5-18)(A;OICIID;FA;;;S-1-5-32-544)"));
        assert_eq!(sddl(Kind::File, USER), format!("D:ARAI(A;ID;FA;;;{USER})(A;ID;FA;;;S-1-5-18)(A;ID;FA;;;S-1-5-32-544)"));
        assert!(sddl(Kind::PrivateFile, USER).starts_with("D:PARAI(A;;FA;;;S-1-5-21-"));
    }

    #[cfg(windows)]
    mod real {
        use super::super::*;
        use std::path::{Path, PathBuf};

        /// A scratch folder outside the user profile where one is given
        /// (`ENVKIT_ACL_SCRATCH`, a folder that inherits ProgramData-like rights), else a temp one.
        fn scratch() -> tempfile::TempDir {
            match std::env::var_os("ENVKIT_ACL_SCRATCH").filter(|v| !v.is_empty()) {
                Some(d) => {
                    std::fs::create_dir_all(&d).unwrap();
                    tempfile::tempdir_in(d).unwrap()
                }
                None => tempfile::tempdir().unwrap(),
            }
        }

        fn junction(link: &Path, target: &Path) {
            let out = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
            assert!(out.status.success(), "mklink /J: {}", String::from_utf8_lossy(&out.stderr));
        }

        fn icacls_grant(path: &Path, grant: &str) {
            let out = std::process::Command::new("icacls").arg(path).args(["/grant", grant]).output().unwrap();
            assert!(out.status.success(), "icacls: {}", String::from_utf8_lossy(&out.stdout));
        }

        fn tree(root: &Path) -> Vec<PathBuf> {
            let files = [root.join("config.toml"), root.join("certs").join("ca.key"), root.join("services").join("nginx").join("nginx.exe")];
            for f in &files {
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, "x").unwrap();
            }
            files.to_vec()
        }

        #[test]
        fn the_whole_tree_becomes_private_and_new_files_inherit_it() {
            let t = scratch();
            let root = t.path().join("envkit");
            let files = tree(&root);
            // What ProgramData does to a folder made in it, on the root (inherited down) and,
            // explicitly, on one file.
            icacls_grant(&root, "*S-1-5-32-545:(OI)(CI)RX");
            icacls_grant(&files[1], "*S-1-1-0:R");
            let me = current_user_sid().unwrap();
            assert!(!others_with_access(&read_security(&root).unwrap(), &me).is_empty());
            assert!(!others_with_access(&read_security(&files[1]).unwrap(), &me).is_empty());

            let out = protect_tree(&root, &me, false).unwrap();
            assert_eq!(out.failed, 0, "{out:?}");
            assert_eq!(out.changed, 7, "the root, 3 folders, 3 files: {out:?}");
            let r = read_security(&root).unwrap();
            assert!(r.protected, "{r:?}");
            assert!(others_with_access(&r, &me).is_empty(), "{r:?}");
            let mut all = files.clone();
            all.extend([root.join("certs"), root.join("services"), root.join("services").join("nginx")]);
            for p in &all {
                let s = read_security(p).unwrap();
                assert!(others_with_access(&s, &me).is_empty(), "{}: {s:?}", p.display());
                assert!(!s.protected, "{}: inherits from the root", p.display());
                assert!(s.aces.iter().any(|a| a.allow && a.sid == me && a.mask & 0x1f01ff == 0x1f01ff), "{}: {s:?}", p.display());
            }
            // A file and a folder made afterwards get the same list, and the user still works in it.
            let later = root.join("services").join("php").join("php.ini");
            std::fs::create_dir_all(later.parent().unwrap()).unwrap();
            std::fs::write(&later, "y").unwrap();
            for p in [later.as_path(), later.parent().unwrap()] {
                let s = read_security(p).unwrap();
                assert!(others_with_access(&s, &me).is_empty(), "{}: {s:?}", p.display());
                assert_eq!(s.aces.len(), 3, "{}: {s:?}", p.display());
            }
            std::fs::write(&files[0], "changed").unwrap();
            std::fs::remove_file(&files[2]).unwrap();
            // Running it again changes nothing.
            assert_eq!(protect_tree(&root, &me, false).unwrap().failed, 0);
        }

        /// #20: a junction is never followed, neither as the folder itself, nor above it, nor in it.
        #[test]
        fn links_are_refused_or_left_unentered() {
            let t = scratch();
            let me = current_user_sid().unwrap();
            // The victim: a folder with an entry of its own that must survive.
            let victim = t.path().join("victim");
            std::fs::create_dir_all(victim.join("inner")).unwrap();
            std::fs::write(victim.join("secret.txt"), "s").unwrap();
            std::fs::write(victim.join("config.toml"), "").unwrap();
            icacls_grant(&victim, "*S-1-5-32-545:(OI)(CI)RX");
            let before: Vec<Security> = [victim.clone(), victim.join("secret.txt"), victim.join("inner")].iter().map(|p| read_security(p).unwrap()).collect();
            let untouched = || {
                let now: Vec<Security> = [victim.clone(), victim.join("secret.txt"), victim.join("inner")].iter().map(|p| read_security(p).unwrap()).collect();
                assert_eq!(now, before, "the junction's target was changed");
            };

            // The data folder itself is a junction.
            let as_root = t.path().join("envkit");
            junction(&as_root, &victim);
            assert_eq!(reparse_component(&as_root).unwrap(), Some(as_root.clone()));
            let e = protect_tree(&as_root, &me, false).unwrap_err();
            assert!(e.contains("junction"), "{e}");
            untouched();

            // A folder above it is one.
            let below = as_root.join("inner");
            assert_eq!(reparse_component(&below).unwrap(), Some(as_root.clone()));
            assert!(protect_tree(&below, &me, false).unwrap_err().contains("junction"));
            untouched();

            // A junction inside a real data folder: the link itself gets the list, its target nothing.
            let real = t.path().join("real");
            tree(&real);
            junction(&real.join("services").join("link"), &victim);
            assert_eq!(reparse_component(&real).unwrap(), None);
            let out = protect_tree(&real, &me, false).unwrap();
            assert_eq!((out.links, out.failed), (1, 0), "{out:?}");
            untouched();
            assert!(read_security(&real).unwrap().protected);
            // The link is still a link to the same place.
            assert!(real.join("services").join("link").join("secret.txt").is_file());
        }

        #[test]
        fn a_file_or_a_missing_folder_is_refused() {
            let t = scratch();
            let me = current_user_sid().unwrap();
            let file = t.path().join("envkit");
            std::fs::write(&file, "x").unwrap();
            assert!(protect_tree(&file, &me, false).unwrap_err().contains("not a real folder"));
            assert!(protect_tree(&t.path().join("nope"), &me, false).is_err());
        }

        /// The owner an elevated repair checks is the one Windows reports for the folder.
        #[test]
        fn a_folder_this_user_made_is_owned_by_an_accepted_account() {
            let t = scratch();
            let me = current_user_sid().unwrap();
            let s = read_security(t.path()).unwrap();
            // The user, or Administrators when the test runs elevated.
            assert!(owner_allowed(&s.owner, &me), "{s:?}");
            assert!(!owner_allowed(&s.owner, "S-1-5-21-9-9-9-9999") || s.owner == SID_ADMINS, "{s:?}");
        }

        #[test]
        fn a_private_file_ignores_what_its_folder_hands_down() {
            use std::os::windows::fs::OpenOptionsExt;
            let t = scratch();
            let me = current_user_sid().unwrap();
            icacls_grant(t.path(), "*S-1-5-32-545:(OI)(CI)RX");
            let plain = t.path().join("plain.txt");
            std::fs::write(&plain, "x").unwrap();
            assert!(!others_with_access(&read_security(&plain).unwrap(), &me).is_empty());
            let key = t.path().join("ca.key");
            let f = std::fs::OpenOptions::new().access_mode(0x4000_0000 | 0x0004_0000 | 0x0002_0000).create_new(true).open(&key).unwrap();
            protect_private_file(&f, &me).unwrap();
            drop(f);
            let s = read_security(&key).unwrap();
            assert!(s.protected && others_with_access(&s, &me).is_empty(), "{s:?}");
            // Renamed into place (write_atomic), it keeps its own list.
            let moved = t.path().join("moved.key");
            std::fs::rename(&key, &moved).unwrap();
            let s = read_security(&moved).unwrap();
            assert!(s.protected && others_with_access(&s, &me).is_empty(), "{s:?}");
        }

        /// Not even for a moment open to the readers its folder hands down, also under a path longer
        /// than 260 characters; and never made without the list.
        #[test]
        fn a_private_file_is_made_with_its_list() {
            use std::io::Write;
            let t = scratch();
            let me = current_user_sid().unwrap();
            icacls_grant(t.path(), "*S-1-5-32-545:(OI)(CI)RX");
            let deep = t.path().join("d".repeat(120)).join("e".repeat(120));
            std::fs::create_dir_all(&deep).unwrap();
            for key in [t.path().join("run.bat"), deep.join("run.bat")] {
                let mut f = create_private_file(&key, &me).unwrap();
                let s = read_security(&key).unwrap();
                assert!(s.protected && others_with_access(&s, &me).is_empty(), "{s:?}");
                f.write_all(b"secret").unwrap();
                drop(f);
                assert_eq!(std::fs::read(&key).unwrap(), b"secret");
                assert_eq!(create_private_file(&key, &me).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
            }
            let bad = t.path().join("bad.bat");
            assert!(create_private_file(&bad, "nobody").is_err() && !bad.exists());
            assert!(folder_keeps_lists(t.path()).unwrap());
            assert!(folder_keeps_lists(&t.path().join("gone")).is_err());
        }
    }
}
