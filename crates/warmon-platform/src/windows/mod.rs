//! Windows background OS adapters (`#[cfg(windows)]` audited FFI submodule):
//! - `EnumProcesses` + `QueryFullProcessImageNameW` Warframe discovery
//! - Read-only `OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)` + `VirtualQueryEx` +
//!   `K32QueryWorkingSetEx` resident-first scanner (ZERO `WriteProcessMemory`)
//! - Two-phase `THREAD_PRIORITY_HIGHEST` `DBWIN_BUFFER` listener (signals `DBWIN_BUFFER_READY`
//!   immediately after 4096-byte copy before any decode/channel send; pulses on timeout/shutdown)
//! - `SetProcessMitigationPolicy` third-party DLL-injection mitigation helper
//! - Windows Credential Manager (`CredReadW`/`CredWriteW`/`CredDeleteW`) `SecretStore`

#![allow(unsafe_code)]

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MEM_COMMIT, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW,
    PAGE_GUARD, PAGE_NOACCESS, PAGE_READWRITE, UnmapViewOfFile, VirtualQueryEx,
};
use windows::Win32::System::ProcessStatus::{
    EnumProcesses, K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcess, PROCESS_MITIGATION_BINARY_SIGNATURE_POLICY,
    PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ, ProcessSignaturePolicy,
    QueryFullProcessImageNameW, SetEvent, SetProcessMitigationPolicy, SetThreadPriority,
    THREAD_PRIORITY_HIGHEST, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use warmon_domain::passes_debug_line_gate;

use crate::PlatformError;
use crate::mem_scan::{extract_best_authz_token, extract_inventory_json_from_slice};
use crate::traits::{
    DebugStreamSource, GameAuthToken, GameMemoryReader, GameProcessTracker, MemoryReadError,
    SecretStore,
};

const DBWIN_BUF_SIZE: usize = 4096;
const AUTHZ_CHUNK_BYTES: usize = 4 * 1024 * 1024;
const CHUNK_OVERLAP_BYTES: usize = 256;

#[derive(Debug, Default)]
pub struct WindowsProcessTracker;

impl GameProcessTracker for WindowsProcessTracker {
    fn find_warframe_pid(&self) -> Option<u32> {
        let mut pids = vec![0u32; 2048];
        let mut bytes_returned = 0u32;
        // SAFETY: `pids` is a valid writable buffer and `bytes_returned` is an initialized out-param.
        let ok = unsafe {
            EnumProcesses(
                pids.as_mut_ptr(),
                (pids.len() * std::mem::size_of::<u32>()) as u32,
                &mut bytes_returned,
            )
        };
        if ok.is_err() {
            return None;
        }
        let count = (bytes_returned as usize) / std::mem::size_of::<u32>();
        for &pid in &pids[..count.min(pids.len())] {
            if pid == 0 {
                continue;
            }
            // SAFETY: Read-only process query handle; closed immediately after querying image name.
            let handle = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, false, pid) };
            let Ok(h) = handle else { continue };
            let mut buf = vec![0u16; 512];
            let mut len = buf.len() as u32;
            // SAFETY: `h` is a valid process handle and `buf` has capacity `len`.
            let res = unsafe {
                QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            };
            // SAFETY: Closing our owned handle.
            let _ = unsafe { CloseHandle(h) };
            if res.is_ok() {
                let path = OsString::from_wide(&buf[..len as usize]);
                if path
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with("warframe.x64.exe")
                {
                    return Some(pid);
                }
            }
        }
        None
    }

    fn discover_ee_log_path(&self, override_path: Option<&Path>) -> Option<PathBuf> {
        if let Some(p) = override_path
            && p.exists()
        {
            return Some(p.to_path_buf());
        }
        if let Some(env_p) = std::env::var_os("WARMON_EE_LOG") {
            let pb = PathBuf::from(env_p);
            if pb.exists() {
                return Some(pb);
            }
        }
        let local = std::env::var_os("LOCALAPPDATA")?;
        let candidate = PathBuf::from(local).join("Warframe").join("EE.log");
        candidate.exists().then_some(candidate)
    }
}

/// Enable Windows third-party DLL-injection mitigation (`SetProcessMitigationPolicy`, opt-in default on).
pub fn apply_dll_injection_mitigation() -> Result<(), PlatformError> {
    let mut policy = PROCESS_MITIGATION_BINARY_SIGNATURE_POLICY::default();
    policy.Anonymous.Flags = 0x1; // MicrosoftSignedOnly = 1
    // SAFETY: `policy` is properly initialized and sized for `ProcessSignaturePolicy`.
    unsafe {
        SetProcessMitigationPolicy(
            ProcessSignaturePolicy,
            std::ptr::from_ref(&policy).cast(),
            std::mem::size_of::<PROCESS_MITIGATION_BINARY_SIGNATURE_POLICY>(),
        )
        .map_err(|e| PlatformError::Ipc(format!("SetProcessMitigationPolicy failed: {e}")))?;
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct WindowsMemoryReader;

impl WindowsMemoryReader {
    fn open_readonly(pid: u32) -> Result<HANDLE, MemoryReadError> {
        // SAFETY: Strictly read-only handle (`PROCESS_QUERY_INFORMATION | PROCESS_VM_READ`).
        unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) }
            .map_err(|_| MemoryReadError::AccessDeniedElevated)
    }

    fn is_page_resident(handle: HANDLE, addr: usize) -> bool {
        let mut info = PSAPI_WORKING_SET_EX_INFORMATION {
            VirtualAddress: addr as *mut std::ffi::c_void,
            ..Default::default()
        };
        // SAFETY: `handle` is valid and `info` is an initialized stack struct.
        let ok = unsafe {
            K32QueryWorkingSetEx(
                handle,
                std::ptr::from_mut(&mut info).cast(),
                std::mem::size_of::<PSAPI_WORKING_SET_EX_INFORMATION>() as u32,
            )
            .as_bool()
        };
        // Bit 0 of `VirtualAttributes.Flags` is `Valid` (page currently resident in working set).
        ok && (info.VirtualAttributes.Flags & 1) != 0
    }

    fn scan_process_authz(
        pid: u32,
        handle: HANDLE,
        resident_only: bool,
    ) -> Result<GameAuthToken, MemoryReadError> {
        let mut chunks: Vec<Vec<u8>> = Vec::new();
        let mut addr: usize = 0;
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        loop {
            // SAFETY: `handle` is valid and `mbi` is sized correctly for `VirtualQueryEx`.
            let queried = unsafe {
                VirtualQueryEx(
                    handle,
                    Some(addr as *const std::ffi::c_void),
                    &mut mbi,
                    std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if queried == 0 {
                break;
            }
            let next_addr = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
            let readable = mbi.State == MEM_COMMIT
                && (mbi.Protect.0 & PAGE_GUARD.0) == 0
                && (mbi.Protect.0 & PAGE_NOACCESS.0) == 0;
            if readable
                && (!resident_only || Self::is_page_resident(handle, mbi.BaseAddress as usize))
            {
                let mut cur = mbi.BaseAddress as usize;
                while cur < next_addr {
                    let to_read = (next_addr - cur).min(AUTHZ_CHUNK_BYTES);
                    let mut buf = vec![0u8; to_read];
                    let mut read_len = 0usize;
                    // SAFETY: Strictly read-only `ReadProcessMemory` into owned `buf`.
                    let ok = unsafe {
                        ReadProcessMemory(
                            handle,
                            cur as *const std::ffi::c_void,
                            buf.as_mut_ptr().cast(),
                            to_read,
                            Some(&mut read_len),
                        )
                    };
                    if ok.is_ok() && read_len > 0 {
                        buf.truncate(read_len);
                        if buf.windows(10).any(|w| w == b"accountId=") {
                            chunks.push(buf);
                        }
                    }
                    if to_read <= CHUNK_OVERLAP_BYTES {
                        break;
                    }
                    cur = cur.saturating_add(to_read - CHUNK_OVERLAP_BYTES);
                }
            }
            if next_addr <= addr {
                break;
            }
            addr = next_addr;
        }
        let slices: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
        extract_best_authz_token(pid, &slices)
    }
}

impl GameMemoryReader for WindowsMemoryReader {
    fn read_authz(&self, pid: u32) -> Result<GameAuthToken, MemoryReadError> {
        let handle = Self::open_readonly(pid)?;
        // Pass 1: resident-only to preserve Warframe frame pacing at login.
        let res = match Self::scan_process_authz(pid, handle, true) {
            Ok(tok) => Ok(tok),
            Err(MemoryReadError::TokenNotFound) => Self::scan_process_authz(pid, handle, false),
            Err(e) => Err(e),
        };
        // SAFETY: Closing owned read-only process handle.
        let _ = unsafe { CloseHandle(handle) };
        res
    }

    fn read_resident_inventory(&self, pid: u32) -> Result<Vec<u8>, MemoryReadError> {
        let handle = Self::open_readonly(pid)?;
        let mut addr: usize = 0;
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        let mut found = Err(MemoryReadError::SnapshotNotFound);

        loop {
            // SAFETY: Valid process handle and initialized `MEMORY_BASIC_INFORMATION`.
            let queried = unsafe {
                VirtualQueryEx(
                    handle,
                    Some(addr as *const std::ffi::c_void),
                    &mut mbi,
                    std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if queried == 0 {
                break;
            }
            let next_addr = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
            let is_private_rw = mbi.State == MEM_COMMIT
                && mbi.Protect == PAGE_READWRITE
                && mbi.RegionSize <= 32 * 1024 * 1024;
            if is_private_rw && Self::is_page_resident(handle, mbi.BaseAddress as usize) {
                let mut buf = vec![0u8; mbi.RegionSize];
                let mut read_len = 0usize;
                // SAFETY: Strictly read-only `ReadProcessMemory` on resident private RW region.
                let ok = unsafe {
                    ReadProcessMemory(
                        handle,
                        mbi.BaseAddress,
                        buf.as_mut_ptr().cast(),
                        buf.len(),
                        Some(&mut read_len),
                    )
                };
                if ok.is_ok()
                    && read_len > 0
                    && let Ok(json) = extract_inventory_json_from_slice(&buf[..read_len])
                {
                    found = Ok(json);
                    break;
                }
            }
            if next_addr <= addr {
                break;
            }
            addr = next_addr;
        }
        // SAFETY: Closing owned read-only process handle.
        let _ = unsafe { CloseHandle(handle) };
        found
    }
}

/// Two-phase `THREAD_PRIORITY_HIGHEST` Windows `DBWIN_BUFFER` listener (`ADR-0002`).
pub struct WindowsDbwinStream {
    stop_flag: Arc<AtomicBool>,
    buffer: Arc<Mutex<Vec<String>>>,
}

impl WindowsDbwinStream {
    pub fn start_when_enabled(enabled: bool, target_pid: Option<u32>) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(!enabled));
        let buffer = Arc::new(Mutex::new(Vec::new()));
        if enabled && std::env::var_os("WARMON_DISABLE_DBWIN").is_none() && target_pid.is_some() {
            let stop_clone = Arc::clone(&stop_flag);
            let buf_clone = Arc::clone(&buffer);
            let _ = std::thread::Builder::new()
                .name("warmon-dbwin".to_owned())
                .spawn(move || run_dbwin_loop(&stop_clone, &buf_clone, target_pid));
        }
        Self { stop_flag, buffer }
    }
}

impl Drop for WindowsDbwinStream {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

impl DebugStreamSource for WindowsDbwinStream {
    fn is_available(&self) -> bool {
        !self.stop_flag.load(Ordering::SeqCst)
    }

    fn poll_lines(&self) -> Vec<String> {
        self.buffer
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn run_dbwin_loop(stop: &AtomicBool, out: &Mutex<Vec<String>>, target_pid: Option<u32>) {
    let ready_name = wide_null("DBWIN_BUFFER_READY");
    let data_name = wide_null("DBWIN_DATA_READY");
    let map_name = wide_null("DBWIN_BUFFER");

    // SAFETY: Standard Win32 `DBWIN_*` kernel synchronization objects; thread priority raised so
    // `SetEvent(DBWIN_BUFFER_READY)` is always signaled immediately after copying the 4 KB buffer.
    unsafe {
        let _ = SetThreadPriority(GetCurrentProcess(), THREAD_PRIORITY_HIGHEST);
        let Ok(ready_ev) = CreateEventW(None, false, false, PCWSTR(ready_name.as_ptr())) else {
            return;
        };
        let Ok(data_ev) = CreateEventW(None, false, false, PCWSTR(data_name.as_ptr())) else {
            let _ = CloseHandle(ready_ev);
            return;
        };
        let Ok(mapping) = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(map_name.as_ptr()))
        else {
            let _ = CloseHandle(data_ev);
            let _ = CloseHandle(ready_ev);
            return;
        };
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, DBWIN_BUF_SIZE);
        if view.Value.is_null() {
            let _ = CloseHandle(mapping);
            let _ = CloseHandle(data_ev);
            let _ = CloseHandle(ready_ev);
            return;
        }

        let mut local_copy = [0u8; DBWIN_BUF_SIZE];
        let _ = SetEvent(ready_ev);

        while !stop.load(Ordering::Relaxed) {
            let wait = WaitForSingleObject(data_ev, 250);
            if wait == WAIT_OBJECT_0 {
                // Critical invariant: copy 4 KB and immediately signal `DBWIN_BUFFER_READY`
                // BEFORE any PID filtering, UTF-8 decoding, gate check, or mutex lock!
                std::ptr::copy_nonoverlapping(
                    view.Value.cast::<u8>(),
                    local_copy.as_mut_ptr(),
                    DBWIN_BUF_SIZE,
                );
                let _ = SetEvent(ready_ev);

                let pid = u32::from_le_bytes([
                    local_copy[0],
                    local_copy[1],
                    local_copy[2],
                    local_copy[3],
                ]);
                if target_pid.is_none_or(|t| t == pid) {
                    let msg_bytes = &local_copy[4..];
                    let end = msg_bytes
                        .iter()
                        .position(|&b| b == 0)
                        .unwrap_or(msg_bytes.len());
                    let line = String::from_utf8_lossy(&msg_bytes[..end])
                        .trim_end_matches(['\r', '\n'])
                        .to_owned();
                    if passes_debug_line_gate(&line)
                        && let Ok(mut guard) = out.lock()
                    {
                        guard.push(line);
                    }
                }
            } else {
                // Pulse ready event on timeout so Warframe's logger can never stall for 10 s.
                let _ = SetEvent(ready_ev);
            }
        }

        let _ = SetEvent(ready_ev);
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(mapping);
        let _ = CloseHandle(data_ev);
        let _ = CloseHandle(ready_ev);
    }
}

/// Windows Credential Manager `SecretStore` (`WarMon/<key>`).
#[derive(Debug, Default)]
pub struct WindowsSecretStore;

impl SecretStore for WindowsSecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, PlatformError> {
        let target = wide_null(&format!("WarMon/{key}"));
        let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is null-terminated UTF-16 and `cred_ptr` is freed via `CredFree`.
        let res = unsafe {
            CredReadW(
                PCWSTR(target.as_ptr()),
                CRED_TYPE_GENERIC,
                None,
                &mut cred_ptr,
            )
        };
        if res.is_err() || cred_ptr.is_null() {
            return Ok(None);
        }
        // SAFETY: `cred_ptr` was returned by `CredReadW` and has `CredentialBlobSize` valid bytes.
        let value = unsafe {
            let slice = std::slice::from_raw_parts(
                (*cred_ptr).CredentialBlob,
                (*cred_ptr).CredentialBlobSize as usize,
            );
            let s = String::from_utf8_lossy(slice).into_owned();
            CredFree(cred_ptr.cast());
            s
        };
        Ok(Some(value))
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), PlatformError> {
        let mut target = wide_null(&format!("WarMon/{key}"));
        let mut blob = value.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: `target` and `blob` outlive the `CredWriteW` call.
        unsafe {
            CredWriteW(&cred, 0)
                .map_err(|e| PlatformError::Ipc(format!("CredWriteW failed: {e}")))?;
        }
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), PlatformError> {
        let target = wide_null(&format!("WarMon/{key}"));
        // SAFETY: `target` is null-terminated UTF-16.
        let _ = unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) };
        Ok(())
    }
}
