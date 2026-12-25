//! Windows ACL enforcement for the gevcard file
//! backend (A6e-E1 follow-up): the protected
//! DACL a credential file is created with,
//! verified against, and repaired to.
//!
//! E1 reported that the std library exposes no
//! ACL API and named the requirement; Jojo
//! approved the `windows-sys` dependency for
//! this stage. This module is the only place
//! that dependency is used, and it is compiled
//! only on Windows.
//!
//! ## The intended descriptor
//!
//! Every credential file — the store itself and
//! every temp that will be renamed over it —
//! carries the same descriptor:
//!
//! - **Owner:** the current user.
//! - **DACL: protected** (`SE_DACL_PROTECTED` —
//!   inheritance from the parent directory is
//!   cut, so a broadly-shared config directory
//!   cannot widen the file), holding exactly
//!   three access-allowed ACEs, each
//!   `FILE_ALL_ACCESS`: the current user,
//!   `SYSTEM` (S-1-5-18), and the built-in
//!   **Administrators** group (S-1-5-32-544).
//!
//! SYSTEM and Administrators are included
//! deliberately: a local administrator can take
//! ownership of any file on the machine, so
//! excluding them would buy no barrier against
//! that class, while including them matches
//! the platform's own convention for protected
//! per-user files and keeps SYSTEM-context
//! backup and recovery tooling working. The
//! boundary this descriptor actually enforces
//! is against other *standard* users and
//! against inherited broad ACEs (Users,
//! Everyone, Authenticated Users) — exactly
//! what profile inheritance would otherwise
//! grant on a shared machine.
//!
//! ## No insecure creation window
//!
//! The store file only ever comes into
//! existence as the rename of a transaction
//! temp, so the temp is where the descriptor
//! must be right: [`create_protected_temp`]
//! creates it through `CreateFileW` with a
//! `SECURITY_ATTRIBUTES` carrying the intended
//! descriptor, so the temp is born protected,
//! and a same-directory rename preserves the
//! descriptor onto the landed store file. At
//! no instant does a file holding credential
//! content exist under a broader descriptor.
//!
//! ## Assessment and repair
//!
//! [`assess_file`] reads a file's descriptor
//! back and judges it against the intended
//! one: an owner that is neither the current
//! user nor the token's default owner (below)
//! is [`AclVerdict::Refuse`] (never repaired —
//! gev does not take over another user's file);
//! any other deviation — unprotected DACL, a
//! missing DACL, an ACE for anyone outside the
//! intended three, a user ACE that does not
//! grant full access — is [`AclVerdict::Repair`],
//! fixed by [`repair_file`] replacing the DACL
//! wholesale and re-verified by the caller.
//! The directory holding the store is judged
//! more loosely by [`assess_directory`]: it
//! must be owned by the current user and grant
//! no write-like access to anyone outside the
//! intended three; inheritance on the directory
//! is normal (it is gev's shared config
//! directory, not a credential file) and is not
//! held against it.
//!
//! ## Who owns a new file: TokenUser vs TokenOwner
//!
//! Windows assigns a newly created object's
//! owner from the creator token's *default
//! owner* (`TokenOwner`), not from `TokenUser`.
//! Under an ordinary, non-elevated token the
//! default owner is the user's own SID, and the
//! two are identical. Under an elevated
//! administrator token the default owner is the
//! built-in Administrators group SID
//! (S-1-5-32-544): every file and directory the
//! process creates is Administrators-owned.
//! (Confirmed by Jojo's diagnostic on his
//! machine, 2026-12-06: TokenUser …-1001,
//! TokenOwner and both new-object owners
//! S-1-5-32-544.) Ownership assessment therefore
//! accepts exactly the two SIDs this process's
//! own token names — `TokenUser` and
//! `TokenOwner`. That is not a whitelist of
//! foreign ownership: a file owned by any other
//! principal (another user, SYSTEM) still
//! refuses, and on a non-elevated token an
//! Administrators-owned file refuses too,
//! because there Administrators is not the
//! token's default owner.
//!
//! ## Diagnostics
//!
//! The detailed assessors
//! (`assess_file_detailed` /
//! `assess_directory_detailed`) pair every
//! non-Ok verdict with a [`RefusalReason`], so
//! a refusal can be attributed precisely
//! (ownership mismatch, a disallowed ACE, an
//! unprotected or missing DACL, a security-API
//! failure) instead of collapsing into a bare
//! verdict. [`diagnose_file`] goes one step
//! further — verdict, reason and the owner's
//! SID string in one value — and is retained
//! for test runs (A6e-E4 disposition: its
//! demonstrated use is failure attribution in
//! Windows verification runs, so it is scoped
//! to `#[cfg(test)]` rather than carried as
//! dead production surface; `diagnose_directory`,
//! which had no caller in any configuration,
//! was removed — the directory path consumes
//! only the verdict). SIDs of the user's own
//! token and files are not secrets; no
//! credential material is ever part of a
//! diagnosis.

use std::ffi::c_void;
use std::io;
use std::path::Path;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{
    GetNamedSecurityInfoW, SetNamedSecurityInfoW, SE_FILE_OBJECT,
};
// Only the test-scoped diagnosis surface
// renders SIDs as strings (A6e-E4).
#[cfg(test)]
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{
    AddAccessAllowedAce, AllocateAndInitializeSid, CopySid, EqualSid, FreeSid, GetAce,
    GetLengthSid, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, GetTokenInformation, InitializeAcl, InitializeSecurityDescriptor,
    IsValidSid, SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
    SetSecurityDescriptorOwner, TokenOwner, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    DACL_SECURITY_INFORMATION, OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    SECURITY_DESCRIPTOR, SECURITY_NT_AUTHORITY, SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_OWNER,
    TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, CREATE_NEW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_NORMAL,
    FILE_GENERIC_WRITE,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// How a file's (or directory's) actual
/// descriptor compares to the intended one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AclVerdict {
    /// The descriptor is the intended posture.
    Ok,
    /// The owner is the current user but the
    /// DACL deviates; replacing the DACL with
    /// the intended one repairs it.
    Repair,
    /// The owner is not the current user. Never
    /// repaired: gev does not take over, re-own
    /// or silently use another user's file.
    Refuse,
}

/// Why an assessment refused or asked for
/// repair — the targeted, non-secret diagnostic
/// that accompanies a non-Ok verdict (see the
/// module docs' Diagnostics section).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalReason {
    /// The owner is neither the token's user
    /// nor its default owner.
    OwnerMismatch,
    /// The owner could not be read from the
    /// descriptor at all.
    OwnerUnreadable,
    /// The DACL is not protected: inheritance
    /// from the parent directory is live.
    UnprotectedDacl,
    /// No DACL is present (a NULL DACL grants
    /// everyone full access), or the descriptor
    /// read itself failed.
    MissingDacl,
    /// A deny ACE is present; none belongs in
    /// the intended descriptor.
    DenyAcePresent,
    /// An ACE of a type the intended descriptor
    /// never carries.
    UnexpectedAceType,
    /// An access-allowed ACE names a principal
    /// outside the intended three.
    OutsiderAce,
    /// The user's own ACE is missing or grants
    /// less than full access.
    UserAceIncomplete,
    /// A directory ACE grants write-like access
    /// to a principal outside the intended
    /// three.
    OutsiderWriteAce,
    /// A security API call failed mid-judgment.
    SecurityApiFailure,
}

/// An assessment with its diagnostic context:
/// the verdict, the precise reason when the
/// verdict is not Ok, and the object's owner
/// in SID string form. Test-scoped (A6e-E4):
/// produced by [`diagnose_file`], whose use is
/// failure attribution in verification runs.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclDiagnosis {
    pub verdict: AclVerdict,
    pub reason: Option<RefusalReason>,
    pub owner: Option<String>,
}

/// ACE type values (`ACE_HEADER::AceType` is a
/// byte; the named constants live in an
/// unrelated module of the bindings, so the
/// values are stated here): access-allowed and
/// access-denied.
const ACE_TYPE_ALLOWED: u8 = 0;
const ACE_TYPE_DENIED: u8 = 1;

/// The security-descriptor revision
/// `InitializeSecurityDescriptor` requires
/// (likewise stated rather than imported from
/// the bindings' SystemServices module, which
/// would cost a feature for one constant).
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

/// Write-like access bits for the directory
/// rule: an access-allowed ACE granting any of
/// these to a SID outside the intended three
/// makes the directory unfit to hold the store.
const WRITE_LIKE_MASK: u32 = 0x0000_0002 // FILE_WRITE_DATA
    | 0x0000_0004 // FILE_APPEND_DATA
    | 0x0000_0010 // FILE_WRITE_EA
    | 0x0000_0040 // FILE_DELETE_CHILD
    | 0x0000_0100 // FILE_WRITE_ATTRIBUTES
    | 0x0001_0000 // DELETE
    | 0x0004_0000 // WRITE_DAC
    | 0x0008_0000 // WRITE_OWNER
    | 0x1000_0000 // GENERIC_ALL
    | 0x4000_0000; // GENERIC_WRITE

/// An owned SID (a byte buffer holding one
/// `SID`, kept pointer-aligned by construction).
struct Sid(Vec<u64>);

impl Sid {
    fn as_psid(&self) -> PSID {
        self.0.as_ptr() as PSID
    }

    fn len(&self) -> u32 {
        unsafe { GetLengthSid(self.as_psid()) }
    }
}

/// Copy a SID out of an API-owned buffer into
/// an owned one.
fn sid_from_psid(psid: PSID) -> io::Result<Sid> {
    unsafe {
        if psid.is_null() || IsValidSid(psid) == 0 {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        let len = GetLengthSid(psid);
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        if CopySid(len, buf.as_mut_ptr() as PSID, psid) == 0 {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        Ok(Sid(buf))
    }
}

/// The current process's user SID, from its
/// access token.
fn current_user_sid() -> io::Result<Sid> {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        let mut needed = 0u32;
        // The first call sizes the buffer (and
        // is expected to fail); the second fills it.
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        );
        let result = if ok == 0 {
            Err(io::Error::from_raw_os_error(GetLastError() as i32))
        } else {
            let token_user = &*(buf.as_ptr() as *const TOKEN_USER);
            sid_from_psid(token_user.User.Sid)
        };
        CloseHandle(token);
        result
    }
}

/// The current process's *default owner* SID,
/// from its access token (`TokenOwner`): the
/// owner Windows assigns to objects this
/// process creates. Equal to the user SID
/// under an ordinary token; the Administrators
/// group SID under an elevated one (see the
/// module docs).
fn current_default_owner_sid() -> io::Result<Sid> {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TokenOwner, std::ptr::null_mut(), 0, &mut needed);
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        let ok = GetTokenInformation(
            token,
            TokenOwner,
            buf.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        );
        let result = if ok == 0 {
            Err(io::Error::from_raw_os_error(GetLastError() as i32))
        } else {
            let token_owner = &*(buf.as_ptr() as *const TOKEN_OWNER);
            sid_from_psid(token_owner.Owner)
        };
        CloseHandle(token);
        result
    }
}

/// Render a SID in its string form
/// (S-1-5-…) for diagnostics. The user's own
/// SIDs are not secret material. Test-scoped
/// (A6e-E4): its callers are the test-scoped
/// diagnosis surface and the tests themselves.
#[cfg(test)]
fn sid_to_string(psid: PSID) -> Option<String> {
    unsafe {
        let mut wide: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(psid, &mut wide) == 0 || wide.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *wide.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(wide, len));
        LocalFree(wide as *mut c_void);
        Some(text)
    }
}

/// A well-known SID under the NT authority
/// (SYSTEM: subauthorities [18]; Administrators:
/// [32, 544]).
fn well_known_sid(subauthorities: &[u32]) -> io::Result<Sid> {
    unsafe {
        let mut subs = [0u32; 8];
        subs[..subauthorities.len()].copy_from_slice(subauthorities);
        let mut psid: PSID = std::ptr::null_mut();
        let ok = AllocateAndInitializeSid(
            &SECURITY_NT_AUTHORITY,
            subauthorities.len() as u8,
            subs[0],
            subs[1],
            subs[2],
            subs[3],
            subs[4],
            subs[5],
            subs[6],
            subs[7],
            &mut psid,
        );
        if ok == 0 {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        let result = sid_from_psid(psid);
        FreeSid(psid);
        result
    }
}

/// The intended descriptor's three principals,
/// resolved once per operation, plus the
/// token's default owner for ownership
/// assessment (see the module docs).
struct Principals {
    user: Sid,
    token_owner: Sid,
    system: Sid,
    admins: Sid,
}

impl Principals {
    fn new() -> io::Result<Principals> {
        Ok(Principals {
            user: current_user_sid()?,
            token_owner: current_default_owner_sid()?,
            system: well_known_sid(&[18])?,
            admins: well_known_sid(&[32, 544])?,
        })
    }

    /// An owner is accepted iff it is one of
    /// the two SIDs this process's own token
    /// names: the user, or the default owner
    /// Windows assigns to this process's
    /// creations. Any other principal — another
    /// user, SYSTEM — is foreign ownership.
    fn is_accepted_owner(&self, psid: PSID) -> bool {
        unsafe {
            EqualSid(psid, self.user.as_psid()) != 0
                || EqualSid(psid, self.token_owner.as_psid()) != 0
        }
    }

    fn is_intended(&self, psid: PSID) -> bool {
        unsafe {
            EqualSid(psid, self.user.as_psid()) != 0
                || EqualSid(psid, self.system.as_psid()) != 0
                || EqualSid(psid, self.admins.as_psid()) != 0
        }
    }
}

/// An owned, initialized security descriptor
/// plus the ACL buffer its DACL points into.
/// Both buffers are pointer-aligned and must
/// be kept alive together for as long as the
/// descriptor is in use.
struct DescriptorBuf {
    sd: Vec<u64>,
    acl: Vec<u64>,
}

impl DescriptorBuf {
    fn as_ptr(&self) -> PSECURITY_DESCRIPTOR {
        self.sd.as_ptr() as PSECURITY_DESCRIPTOR
    }

    fn dacl(&self) -> *const ACL {
        self.acl.as_ptr() as *const ACL
    }
}

/// Build a descriptor with the given owner and
/// access-allowed ACEs. With `protected`, the
/// DACL carries `SE_DACL_PROTECTED` in the
/// descriptor itself, so a file created with it
/// is born protected (see the module docs).
fn build_descriptor(
    owner: &Sid,
    aces: &[(&Sid, u32)],
    protected: bool,
) -> io::Result<DescriptorBuf> {
    unsafe {
        let acl_len: u32 = std::mem::size_of::<ACL>() as u32
            + aces
                .iter()
                .map(|(sid, _)| {
                    std::mem::size_of::<ACCESS_ALLOWED_ACE>() as u32 + sid.len()
                        - std::mem::size_of::<u32>() as u32
                })
                .sum::<u32>();
        let mut acl = vec![0u64; (acl_len as usize).div_ceil(8)];
        if InitializeAcl(
            acl.as_mut_ptr() as *mut ACL,
            acl_len,
            2, /* ACL_REVISION */
        ) == 0
        {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        for (sid, mask) in aces {
            if AddAccessAllowedAce(acl.as_mut_ptr() as *mut ACL, 2, *mask, sid.as_psid()) == 0 {
                return Err(io::Error::from_raw_os_error(GetLastError() as i32));
            }
        }
        let mut sd = vec![0u64; std::mem::size_of::<SECURITY_DESCRIPTOR>().div_ceil(8)];
        let sd_ptr = sd.as_mut_ptr() as PSECURITY_DESCRIPTOR;
        if InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) == 0 {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        if SetSecurityDescriptorDacl(sd_ptr, 1, acl.as_ptr() as *const ACL, 0) == 0 {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        // The owner of an absolute descriptor
        // used at creation/repair time.
        // SetSecurityDescriptorOwner is part of
        // the same API family.
        if SetSecurityDescriptorOwner(sd_ptr, owner.as_psid(), 0) == 0 {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        if protected {
            if SetSecurityDescriptorControl(sd_ptr, SE_DACL_PROTECTED, SE_DACL_PROTECTED) == 0 {
                return Err(io::Error::from_raw_os_error(GetLastError() as i32));
            }
        }
        Ok(DescriptorBuf { sd, acl })
    }
}

/// The intended descriptor for credential files
/// (see the module docs).
fn intended_descriptor(principals: &Principals) -> io::Result<DescriptorBuf> {
    build_descriptor(
        &principals.user,
        &[
            (&principals.user, FILE_ALL_ACCESS),
            (&principals.system, FILE_ALL_ACCESS),
            (&principals.admins, FILE_ALL_ACCESS),
        ],
        true,
    )
}

fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt as _;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// An API-allocated security descriptor (from
/// `GetNamedSecurityInfoW`), freed with
/// `LocalFree` on drop. The owner/DACL pointers
/// the API hands out point into this buffer.
struct ReadDescriptor(PSECURITY_DESCRIPTOR);

impl ReadDescriptor {
    fn as_ptr(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }
}

impl Drop for ReadDescriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn read_descriptor(path: &Path, info: OBJECT_SECURITY_INFORMATION) -> io::Result<ReadDescriptor> {
    let wide = wide_path(path);
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let rc = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            info,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    Ok(ReadDescriptor(sd))
}

/// Judge a descriptor against the intended file
/// posture. Pure but for the API reads of the
/// descriptor itself — the tests drive it with
/// locally built descriptors.
fn assess_file_descriptor(sd: PSECURITY_DESCRIPTOR, principals: &Principals) -> AclVerdict {
    assess_file_detailed(sd, principals).0
}

/// [`assess_file_descriptor`] with the precise
/// refusal/repair reason attached.
fn assess_file_detailed(
    sd: PSECURITY_DESCRIPTOR,
    principals: &Principals,
) -> (AclVerdict, Option<RefusalReason>) {
    unsafe {
        // Owner: neither the token's user nor
        // its default owner is the one
        // unrepairable fact.
        let mut owner: PSID = std::ptr::null_mut();
        let mut defaulted = 0i32;
        if GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0 || owner.is_null() {
            return (AclVerdict::Refuse, Some(RefusalReason::OwnerUnreadable));
        }
        if !principals.is_accepted_owner(owner) {
            return (AclVerdict::Refuse, Some(RefusalReason::OwnerMismatch));
        }
        // The DACL must be present, protected
        // (inheritance cut), and exactly the
        // intended shape.
        let mut control: u16 = 0;
        let mut revision = 0u32;
        if GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0 {
            return (AclVerdict::Repair, Some(RefusalReason::SecurityApiFailure));
        }
        if control & SE_DACL_PROTECTED == 0 {
            return (AclVerdict::Repair, Some(RefusalReason::UnprotectedDacl));
        }
        let mut present = 0i32;
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut dacl_defaulted = 0i32;
        if GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut dacl_defaulted) == 0
            || present == 0
            || dacl.is_null()
        {
            // A missing (NULL) DACL grants
            // everyone full access in Windows
            // semantics — the broadest possible
            // deviation, and repairable.
            return (AclVerdict::Repair, Some(RefusalReason::MissingDacl));
        }
        let mut user_has_full = false;
        for i in 0..(*dacl).AceCount {
            let mut ace: *mut c_void = std::ptr::null_mut();
            if GetAce(dacl, i as u32, &mut ace) == 0 || ace.is_null() {
                return (AclVerdict::Repair, Some(RefusalReason::SecurityApiFailure));
            }
            let header = &*(ace as *const ACE_HEADER);
            if header.AceType == ACE_TYPE_DENIED {
                // No deny ACE belongs in the
                // intended descriptor.
                return (AclVerdict::Repair, Some(RefusalReason::DenyAcePresent));
            }
            if header.AceType != ACE_TYPE_ALLOWED {
                return (AclVerdict::Repair, Some(RefusalReason::UnexpectedAceType));
            }
            let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
            let sid = &allowed.SidStart as *const u32 as PSID;
            if EqualSid(sid, principals.user.as_psid()) != 0 {
                if allowed.Mask & FILE_ALL_ACCESS == FILE_ALL_ACCESS {
                    user_has_full = true;
                } else {
                    return (AclVerdict::Repair, Some(RefusalReason::UserAceIncomplete));
                }
            } else if !principals.is_intended(sid) {
                return (AclVerdict::Repair, Some(RefusalReason::OutsiderAce));
            }
        }
        if user_has_full {
            (AclVerdict::Ok, None)
        } else {
            (AclVerdict::Repair, Some(RefusalReason::UserAceIncomplete))
        }
    }
}

/// Judge a directory's descriptor (see the
/// module docs for the looser rule): owner must
/// be the current user, and no access-allowed
/// ACE may grant write-like access to a SID
/// outside the intended three.
fn assess_directory_descriptor(sd: PSECURITY_DESCRIPTOR, principals: &Principals) -> AclVerdict {
    assess_directory_detailed(sd, principals).0
}

/// [`assess_directory_descriptor`] with the
/// precise refusal reason attached.
fn assess_directory_detailed(
    sd: PSECURITY_DESCRIPTOR,
    principals: &Principals,
) -> (AclVerdict, Option<RefusalReason>) {
    unsafe {
        let mut owner: PSID = std::ptr::null_mut();
        let mut defaulted = 0i32;
        if GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0 || owner.is_null() {
            return (AclVerdict::Refuse, Some(RefusalReason::OwnerUnreadable));
        }
        if !principals.is_accepted_owner(owner) {
            return (AclVerdict::Refuse, Some(RefusalReason::OwnerMismatch));
        }
        let mut present = 0i32;
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut dacl_defaulted = 0i32;
        if GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut dacl_defaulted) == 0
            || present == 0
            || dacl.is_null()
        {
            return (AclVerdict::Refuse, Some(RefusalReason::MissingDacl));
        }
        for i in 0..(*dacl).AceCount {
            let mut ace: *mut c_void = std::ptr::null_mut();
            if GetAce(dacl, i as u32, &mut ace) == 0 || ace.is_null() {
                return (AclVerdict::Refuse, Some(RefusalReason::SecurityApiFailure));
            }
            let header = &*(ace as *const ACE_HEADER);
            if header.AceType != ACE_TYPE_ALLOWED {
                continue;
            }
            let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
            let sid = &allowed.SidStart as *const u32 as PSID;
            if !principals.is_intended(sid) && allowed.Mask & WRITE_LIKE_MASK != 0 {
                return (AclVerdict::Refuse, Some(RefusalReason::OutsiderWriteAce));
            }
        }
        (AclVerdict::Ok, None)
    }
}

/// The descriptor's owner in SID string form,
/// for diagnostics. Test-scoped (A6e-E4): its
/// only caller is the test-scoped
/// [`diagnose_file`].
#[cfg(test)]
fn descriptor_owner_string(sd: PSECURITY_DESCRIPTOR) -> Option<String> {
    unsafe {
        let mut owner: PSID = std::ptr::null_mut();
        let mut defaulted = 0i32;
        if GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0 || owner.is_null() {
            return None;
        }
        sid_to_string(owner)
    }
}

/// Diagnose the store file's descriptor: the
/// verdict, the precise reason when it is not
/// Ok, and the owner in SID string form.
/// Test-scoped (A6e-E4): retained for failure
/// attribution in Windows verification runs —
/// the E1 follow-up's root-causing was done
/// through exactly this surface — while
/// production failure reporting consumes the
/// verdict and the [`RefusalReason`] classes.
/// (The directory twin had no caller in any
/// configuration and was removed at the same
/// disposition.)
#[cfg(test)]
pub fn diagnose_file(path: &Path) -> io::Result<AclDiagnosis> {
    let principals = Principals::new()?;
    let sd = read_descriptor(path, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION)?;
    let (verdict, reason) = assess_file_detailed(sd.as_ptr(), &principals);
    Ok(AclDiagnosis {
        verdict,
        reason,
        owner: descriptor_owner_string(sd.as_ptr()),
    })
}

/// Test support: put a fixture directory under
/// the intended directory descriptor (owner:
/// the token's user; DACL: protected, the
/// intended three at full access), so Windows
/// tests judge the production rules against
/// deliberately controlled security instead of
/// the host TEMP directory's inherited ACLs.
/// Production code never calls this — gev does
/// not take over its shared config directory.
/// Compiled only for tests: `cfg(test)` for the
/// lib's own, and the non-default `test-support`
/// feature for integration tests, which reach
/// it through gevcard's doc-hidden test-support
/// module. A default build contains neither.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn apply_fixture_directory_descriptor(path: &Path) -> io::Result<()> {
    let principals = Principals::new()?;
    let intended = intended_descriptor(&principals)?;
    let mut owner: PSID = std::ptr::null_mut();
    let mut defaulted = 0i32;
    if unsafe { GetSecurityDescriptorOwner(intended.as_ptr(), &mut owner, &mut defaulted) } == 0
        || owner.is_null()
    {
        return Err(io::Error::last_os_error());
    }
    let wide = wide_path(path);
    let rc = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION
                | DACL_SECURITY_INFORMATION
                | PROTECTED_DACL_SECURITY_INFORMATION,
            owner,
            std::ptr::null_mut(),
            intended.dacl(),
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    Ok(())
}

/// Assess the store file's descriptor.
pub fn assess_file(path: &Path) -> io::Result<AclVerdict> {
    let principals = Principals::new()?;
    let sd = read_descriptor(path, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION)?;
    Ok(assess_file_descriptor(sd.as_ptr(), &principals))
}

/// Assess the store directory's descriptor
/// (the directory is refused, never repaired —
/// it is gev's shared config directory).
pub fn assess_directory(path: &Path) -> io::Result<AclVerdict> {
    let principals = Principals::new()?;
    let sd = read_descriptor(path, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION)?;
    Ok(assess_directory_descriptor(sd.as_ptr(), &principals))
}

/// Replace the file's DACL with the intended
/// protected one. The owner is not touched (a
/// repair is only ever attempted when the
/// owner is already the current user).
pub fn repair_file(path: &Path) -> io::Result<()> {
    let principals = Principals::new()?;
    let intended = intended_descriptor(&principals)?;
    let wide = wide_path(path);
    let rc = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            intended.dacl(),
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    Ok(())
}

/// Whether the file at `path` currently carries
/// exactly the intended descriptor (the
/// post-landing verification for writes).
pub fn verify_landed(path: &Path) -> bool {
    matches!(assess_file(path), Ok(AclVerdict::Ok))
}

/// Create a private directory at `path` with the intended protected
/// descriptor applied at creation (exclusive: `CreateDirectoryW` fails
/// if the path already exists). Used by the runtime spool and other
/// gev-owned short-lived directories.
pub fn create_protected_directory(path: &Path) -> io::Result<()> {
    let principals = Principals::new()?;
    let intended = intended_descriptor(&principals)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: intended.as_ptr() as *mut c_void,
        bInheritHandle: 0,
    };
    let wide = wide_path(path);
    let ok = unsafe { CreateDirectoryW(wide.as_ptr(), &attributes) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Create the transaction temp at `path` with
/// the intended descriptor applied at creation
/// (the `persist::TransactOpts::temp_create`
/// hook): the file never exists under a broader
/// descriptor, and the rename that lands it
/// over the store preserves this descriptor.
/// Exclusive creation, matching the mechanism's
/// `create_new` semantics.
pub fn create_protected_temp(path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::io::FromRawHandle as _;
    let principals = Principals::new()?;
    let intended = intended_descriptor(&principals)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: intended.as_ptr() as *mut c_void,
        bInheritHandle: 0,
    };
    let wide = wide_path(path);
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_GENERIC_WRITE,
            0,
            &attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { std::fs::File::from_raw_handle(handle as std::os::windows::io::RawHandle) })
}

#[cfg(test)]
mod tests {
    use super::*;


    struct TestDir(crate::temp::TestDir);

    impl TestDir {
        fn new(tag: &str) -> TestDir {
            TestDir(crate::temp::TestDir::new(&format!("gev-winacl-test-{tag}")))
        }
    }

    fn everyone_sid() -> Sid {
        // S-1-1-0: SECURITY_WORLD_SID_AUTHORITY
        // is identifier authority 1.
        unsafe {
            let authority = windows_sys::Win32::Security::SID_IDENTIFIER_AUTHORITY {
                Value: [0, 0, 0, 0, 0, 1],
            };
            let mut psid: PSID = std::ptr::null_mut();
            let ok = AllocateAndInitializeSid(&authority, 1, 0, 0, 0, 0, 0, 0, 0, 0, &mut psid);
            assert_ne!(ok, 0);
            let sid = sid_from_psid(psid).unwrap();
            FreeSid(psid);
            sid
        }
    }

    /// The assessment core, driven with locally
    /// built descriptors (no filesystem, no
    /// privileges): the intended descriptor is
    /// Ok, a foreign owner is Refuse, and any
    /// DACL deviation under the right owner is
    /// Repair.
    #[test]
    fn descriptor_assessment_matrix() {
        let principals = Principals::new().unwrap();
        let intended = intended_descriptor(&principals).unwrap();
        assert_eq!(
            assess_file_descriptor(intended.as_ptr(), &principals),
            AclVerdict::Ok
        );

        // Foreign owner (SYSTEM owns it): refuse.
        let foreign = build_descriptor(
            &principals.system,
            &[(&principals.system, FILE_ALL_ACCESS)],
            true,
        )
        .unwrap();
        assert_eq!(
            assess_file_descriptor(foreign.as_ptr(), &principals),
            AclVerdict::Refuse
        );
        // And its reason is the ownership
        // mismatch, precisely.
        assert_eq!(
            assess_file_detailed(foreign.as_ptr(), &principals),
            (AclVerdict::Refuse, Some(RefusalReason::OwnerMismatch))
        );

        // The token's default owner (the
        // Administrators SID under an elevated
        // token, the user SID otherwise) with
        // the intended DACL: Ok — that is the
        // owner Windows itself assigns to this
        // process's creations, not foreign
        // ownership.
        let default_owned = build_descriptor(
            &principals.token_owner,
            &[
                (&principals.user, FILE_ALL_ACCESS),
                (&principals.system, FILE_ALL_ACCESS),
                (&principals.admins, FILE_ALL_ACCESS),
            ],
            true,
        )
        .unwrap();
        assert_eq!(
            assess_file_descriptor(default_owned.as_ptr(), &principals),
            AclVerdict::Ok
        );

        // Right owner, but an ACE for Everyone:
        // repair.
        let everyone = everyone_sid();
        let broad = build_descriptor(
            &principals.user,
            &[
                (&principals.user, FILE_ALL_ACCESS),
                (&everyone, FILE_ALL_ACCESS),
            ],
            true,
        )
        .unwrap();
        assert_eq!(
            assess_file_descriptor(broad.as_ptr(), &principals),
            AclVerdict::Repair
        );

        // Right owner and ACEs, but the DACL is
        // not protected: repair.
        let unprotected = build_descriptor(
            &principals.user,
            &[(&principals.user, FILE_ALL_ACCESS)],
            false,
        )
        .unwrap();
        assert_eq!(
            assess_file_descriptor(unprotected.as_ptr(), &principals),
            AclVerdict::Repair
        );
    }

    /// Characterization (from Jojo's diagnostic
    /// on his machine, 2026-12-06): the token's
    /// default owner is the user SID under an
    /// ordinary token and the Administrators
    /// SID under an elevated one, and a plainly
    /// created file is owned by exactly that
    /// SID. Any third possibility is a platform
    /// fact this module's policy does not
    /// cover — the assertions name both SIDs
    /// rather than failing opaquely.
    #[test]
    fn token_owner_is_the_legitimate_default_owner() {
        let principals = Principals::new().unwrap();
        let user = sid_to_string(principals.user.as_psid()).unwrap();
        let default_owner = sid_to_string(principals.token_owner.as_psid()).unwrap();
        let admins = sid_to_string(principals.admins.as_psid()).unwrap();
        assert!(
            default_owner == user || default_owner == admins,
            "TokenOwner {default_owner} is neither TokenUser {user} nor Administrators {admins}"
        );
        let dir = TestDir::new("owner");
        let file = dir.0.join("plain.toml");
        std::fs::write(&file, "x").unwrap();
        let d = diagnose_file(&file).unwrap();
        assert_eq!(
            d.owner.as_deref(),
            Some(default_owner.as_str()),
            "a created file's owner is the token's default owner"
        );
        assert_ne!(
            d.reason,
            Some(RefusalReason::OwnerMismatch),
            "the default owner must not read as foreign ownership"
        );
    }

    /// The no-insecure-window construction: a
    /// temp created through the hook carries
    /// the intended descriptor from birth.
    #[test]
    fn protected_temp_is_born_protected() {
        let dir = TestDir::new("temp");
        let temp = dir.0.join("store.toml.tmp-1-1");
        let file = create_protected_temp(&temp).unwrap();
        drop(file);
        let d = diagnose_file(&temp).unwrap();
        assert_eq!(
            d.verdict,
            AclVerdict::Ok,
            "owner {:?} reason {:?}",
            d.owner,
            d.reason
        );
        // Exclusive creation: a second attempt
        // at the same path fails.
        assert!(create_protected_temp(&temp).is_err());
    }

    /// A plainly created file (inherited DACL)
    /// assesses Repair under its owner's hand,
    /// and repair lands the intended descriptor.
    #[test]
    fn inherited_file_repairs_to_the_intended_descriptor() {
        let dir = TestDir::new("repair");
        let target = dir.0.join("gevcard.toml");
        std::fs::write(&target, "x").unwrap();
        let d = diagnose_file(&target).unwrap();
        assert_eq!(
            d.verdict,
            AclVerdict::Repair,
            "an inherited DACL is a deviation, got {:?} (owner {:?}, reason {:?})",
            d.verdict,
            d.owner,
            d.reason
        );
        repair_file(&target).unwrap();
        let d = diagnose_file(&target).unwrap();
        assert_eq!(
            d.verdict,
            AclVerdict::Ok,
            "owner {:?} reason {:?}",
            d.owner,
            d.reason
        );
        assert!(verify_landed(&target));
    }
}

/// Creation and handle verification for embedded recording. Unlike the
/// credential store, fresh objects allow exactly the current user.
pub(crate) struct RecordingAcl {
    descriptor: DescriptorBuf,
    principals: Principals,
}

impl RecordingAcl {
    pub(crate) fn new() -> io::Result<Self> {
        let principals = Principals::new()?;
        let descriptor = build_descriptor(
            &principals.user,
            &[(&principals.user, FILE_ALL_ACCESS)],
            true,
        )?;
        Ok(Self {
            descriptor,
            principals,
        })
    }

    pub(crate) fn descriptor(&self) -> PSECURITY_DESCRIPTOR {
        self.descriptor.as_ptr()
    }

    pub(crate) fn verifies(&self, handle: HANDLE, fresh: bool, anchor: bool) -> bool {
        use windows_sys::Wdk::Storage::FileSystem::NtQuerySecurityObject;
        // Bound even adversarial existing ACLs. Pointers below borrow this
        // aligned kernel-returned self-relative descriptor for this call.
        let mut buf = [0u64; 1024];
        let sd = buf.as_mut_ptr().cast();
        let mut size = 0;
        let mut owner = std::ptr::null_mut();
        let mut acl = std::ptr::null_mut();
        let (mut defaulted, mut present, mut control, mut revision) = (0, 0, 0, 0);
        unsafe {
            if NtQuerySecurityObject(
                handle,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                sd,
                8192,
                &mut size,
            ) != 0
                || GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0
                || owner.is_null()
                || GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) == 0
                || present == 0
                || acl.is_null()
                || GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0
            {
                return false;
            }
            if fresh {
                if EqualSid(owner, self.principals.user.as_psid()) == 0
                    || control & SE_DACL_PROTECTED == 0
                    || (*acl).AceCount != 1
                {
                    return false;
                }
            } else if !self.principals.is_intended(owner) {
                // The Windows system volume root is normally TrustedInstaller-owned.
                if !anchor
                    || !well_known_sid(&[
                        80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464,
                    ])
                    .is_ok_and(|sid| EqualSid(owner, sid.as_psid()) != 0)
                {
                    return false;
                }
            }

            for i in 0..(*acl).AceCount {
                let mut ptr = std::ptr::null_mut();
                if GetAce(acl, i.into(), &mut ptr) == 0 || ptr.is_null() {
                    return false;
                }
                let header = &*ptr.cast::<ACE_HEADER>();
                if !fresh && (header.AceType == 1 || header.AceFlags & 8 != 0) {
                    continue;
                }
                if header.AceType != ACE_TYPE_ALLOWED {
                    return false;
                }
                let ace = &*ptr.cast::<ACCESS_ALLOWED_ACE>();
                let sid = &ace.SidStart as *const u32 as PSID;
                if fresh {
                    return header.AceFlags == 0
                        && ace.Mask == FILE_ALL_ACCESS
                        && EqualSid(sid, self.principals.user.as_psid()) != 0;
                }
                // Standard drive roots allow users to create directories,
                // but never allow substitution of an existing child.
                let mask = if anchor {
                    WRITE_LIKE_MASK & !6
                } else {
                    WRITE_LIKE_MASK
                };
                if !self.principals.is_intended(sid) && ace.Mask & mask != 0 {
                    return false;
                }
            }
            !fresh
        }
    }
}
