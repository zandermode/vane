//! Windows sandbox primitives for renderer child processes.
//!
//! A renderer is launched suspended, assigned to a Job object that caps its
//! memory and process count, inherits only the two IPC pipe handles, and runs
//! with process mitigation policies (DEP, SEHOP, forced relocation, bottom-up
//! and high-entropy ASLR, strict handle checks). The Job is created with
//! `KILL_ON_JOB_CLOSE`, so closing the sandbox terminates every renderer it
//! owns.

use std::ffi::c_void;
use std::fs::File;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::time::{Duration, Instant};

type Handle = *mut c_void;

const JOB_OBJECT_LIMIT_PROCESS_MEMORY: u32 = 0x0000_0100;
const JOB_OBJECT_LIMIT_ACTIVE_PROCESS: u32 = 0x0000_0008;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: u32 = 9;
const JOB_OBJECT_BASIC_UI_RESTRICTIONS: u32 = 4;

const JOB_OBJECT_UILIMIT_DESKTOP: u32 = 0x0000_0040;
const JOB_OBJECT_UILIMIT_DISPLAYSETTINGS: u32 = 0x0000_0080;
const JOB_OBJECT_UILIMIT_EXITWINDOWS: u32 = 0x0000_0010;
const JOB_OBJECT_UILIMIT_GLOBALATOMS: u32 = 0x0000_0020;
const JOB_OBJECT_UILIMIT_HANDLES: u32 = 0x0000_0001;
const JOB_OBJECT_UILIMIT_READCLIPBOARD: u32 = 0x0000_0002;
const JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS: u32 = 0x0000_0008;
const JOB_OBJECT_UILIMIT_WRITECLIPBOARD: u32 = 0x0000_0004;

const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;

const CREATE_SUSPENDED: u32 = 0x0000_0004;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
const STARTF_USESTDHANDLES: u32 = 0x0000_0100;

const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
const PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY: usize = 0x0002_0007;

const MITIGATION_POLICY: u64 = 0x0000_0001 // DEP
    | 0x0000_0004 // SEHOP
    | 0x0000_0100 // force relocation (ASLR for images without /DYNAMICBASE)
    | 0x0001_0000 // bottom-up ASLR
    | 0x0010_0000 // high-entropy ASLR
    | 0x0100_0000; // strict handle checks

#[repr(C)]
struct BasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
struct ExtendedLimitInformation {
    basic: BasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[repr(C)]
struct StartupInfoW {
    cb: u32,
    lp_reserved: *mut u16,
    lp_desktop: *mut u16,
    lp_title: *mut u16,
    dw_x: u32,
    dw_y: u32,
    dw_x_size: u32,
    dw_y_size: u32,
    dw_x_count_chars: u32,
    dw_y_count_chars: u32,
    dw_fill_attribute: u32,
    dw_flags: u32,
    w_show_window: u16,
    cb_reserved2: u16,
    lp_reserved2: *mut u8,
    h_std_input: Handle,
    h_std_output: Handle,
    h_std_error: Handle,
}

#[repr(C)]
struct StartupInfoExW {
    startup: StartupInfoW,
    attribute_list: *mut c_void,
}

#[repr(C)]
struct ProcessInformation {
    process: Handle,
    thread: Handle,
    process_id: u32,
    thread_id: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
    fn SetInformationJobObject(
        job: Handle,
        class: u32,
        information: *const c_void,
        length: u32,
    ) -> i32;
    fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
    fn TerminateJobObject(job: Handle, exit_code: u32) -> i32;
    fn CreatePipe(
        read: *mut Handle,
        write: *mut Handle,
        attributes: *const c_void,
        size: u32,
    ) -> i32;
    fn SetHandleInformation(object: Handle, mask: u32, flags: u32) -> i32;
    fn CreateProcessW(
        application: *const u16,
        command_line: *mut u16,
        process_attributes: *const c_void,
        thread_attributes: *const c_void,
        inherit_handles: i32,
        flags: u32,
        environment: *const c_void,
        current_directory: *const u16,
        startup_info: *const StartupInfoW,
        process_information: *mut ProcessInformation,
    ) -> i32;
    fn ResumeThread(thread: Handle) -> u32;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn GetExitCodeProcess(process: Handle, exit_code: *mut u32) -> i32;
    fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> Handle;
    fn TerminateProcess(process: Handle, exit_code: u32) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
    fn PeekNamedPipe(
        pipe: Handle,
        buffer: *mut c_void,
        buffer_size: u32,
        bytes_read: *mut u32,
        bytes_available: *mut u32,
        bytes_left: *mut u32,
    ) -> i32;
    fn GetLastError() -> u32;
    fn InitializeProcThreadAttributeList(
        list: *mut c_void,
        attribute_count: u32,
        flags: u32,
        size: *mut usize,
    ) -> i32;
    fn UpdateProcThreadAttribute(
        list: *mut c_void,
        flags: u32,
        attribute: usize,
        value: *const c_void,
        size: usize,
        previous_value: *mut c_void,
        return_size: *mut usize,
    ) -> i32;
    fn DeleteProcThreadAttributeList(list: *mut c_void);
}

#[derive(Clone, Copy, Debug)]
pub struct SandboxLimits {
    /// Per-process committed memory ceiling.
    pub memory_bytes: u64,
    /// Maximum number of processes alive in the job.
    pub active_processes: u32,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        Self {
            memory_bytes: 512 * 1024 * 1024,
            active_processes: 1,
        }
    }
}

#[derive(Debug)]
pub enum SandboxError {
    Job(String),
    Limits(String),
    Pipe(String),
    Spawn(String),
    Assign(String),
    Wait(String),
}

impl std::fmt::Display for SandboxError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SandboxError::Job(message) => write!(formatter, "sandbox job error: {message}"),
            SandboxError::Limits(message) => write!(formatter, "sandbox limit error: {message}"),
            SandboxError::Pipe(message) => write!(formatter, "sandbox pipe error: {message}"),
            SandboxError::Spawn(message) => write!(formatter, "sandbox spawn error: {message}"),
            SandboxError::Assign(message) => {
                write!(formatter, "sandbox assignment error: {message}")
            }
            SandboxError::Wait(message) => write!(formatter, "sandbox wait error: {message}"),
        }
    }
}

impl std::error::Error for SandboxError {}

fn last_error() -> u32 {
    unsafe { GetLastError() }
}

/// Owns one Job object; dropping it terminates its processes.
pub struct Sandbox {
    job: OwnedHandle,
}

impl Sandbox {
    /// Creates a Job object enforcing `limits` and UI restrictions.
    pub fn create(limits: SandboxLimits) -> Result<Self, SandboxError> {
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(SandboxError::Job(format!(
                "CreateJobObjectW failed: 0x{:08x}",
                last_error()
            )));
        }
        let job = unsafe { OwnedHandle::from_raw_handle(job as RawHandle) };

        let information = ExtendedLimitInformation {
            basic: BasicLimitInformation {
                per_process_user_time_limit: 0,
                per_job_user_time_limit: 0,
                limit_flags: JOB_OBJECT_LIMIT_PROCESS_MEMORY
                    | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                    | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                minimum_working_set_size: 0,
                maximum_working_set_size: 0,
                active_process_limit: limits.active_processes.max(1),
                affinity: 0,
                priority_class: 0,
                scheduling_class: 0,
            },
            io_info: IoCounters {
                read_operation_count: 0,
                write_operation_count: 0,
                other_operation_count: 0,
                read_transfer_count: 0,
                write_transfer_count: 0,
                other_transfer_count: 0,
            },
            process_memory_limit: limits.memory_bytes as usize,
            job_memory_limit: 0,
            peak_process_memory_used: 0,
            peak_job_memory_used: 0,
        };
        let applied = unsafe {
            SetInformationJobObject(
                job.as_raw_handle() as Handle,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &information as *const _ as *const c_void,
                std::mem::size_of::<ExtendedLimitInformation>() as u32,
            )
        };
        if applied == 0 {
            return Err(SandboxError::Limits(format!(
                "SetInformationJobObject(extended) failed: 0x{:08x}",
                last_error()
            )));
        }

        let ui_restrictions: u32 = JOB_OBJECT_UILIMIT_HANDLES
            | JOB_OBJECT_UILIMIT_READCLIPBOARD
            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_GLOBALATOMS
            | JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_EXITWINDOWS;
        let applied = unsafe {
            SetInformationJobObject(
                job.as_raw_handle() as Handle,
                JOB_OBJECT_BASIC_UI_RESTRICTIONS,
                &ui_restrictions as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            )
        };
        if applied == 0 {
            return Err(SandboxError::Limits(format!(
                "SetInformationJobObject(ui) failed: 0x{:08x}",
                last_error()
            )));
        }

        Ok(Self { job })
    }

    /// Adds `process` to the job. Handles are opaque values, never dereferenced
    /// here, so the raw-pointer signature stays crate-internal.
    fn assign(&self, process: Handle) -> Result<(), SandboxError> {
        let assigned =
            unsafe { AssignProcessToJobObject(self.job.as_raw_handle() as Handle, process) };
        if assigned == 0 {
            return Err(SandboxError::Assign(format!(
                "AssignProcessToJobObject failed: 0x{:08x}",
                last_error()
            )));
        }
        Ok(())
    }

    /// Terminates every process in the job.
    pub fn terminate(&self) {
        unsafe {
            TerminateJobObject(self.job.as_raw_handle() as Handle, 1);
        }
    }
}

/// A sandboxed child process with pipe-based stdio.
pub struct SandboxedChild {
    pub stdin: File,
    pub stdout: File,
    process: OwnedHandle,
    pub pid: u32,
    pub sandbox: Sandbox,
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn quote_argument(argument: &str) -> String {
    if argument.is_empty() || argument.contains([' ', '\t', '"']) {
        let escaped = argument.replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        argument.to_owned()
    }
}

/// Resolves a bare executable name through `PATH` (and `PATHEXT`'s `.exe`).
///
/// `CreateProcessW` only searches `PATH` when `lpApplicationName` is null, so
/// the sandbox resolves the path itself before creating the process.
fn resolve_executable(executable: &Path) -> std::path::PathBuf {
    if executable.is_absolute() || executable.components().count() > 1 {
        return executable.to_path_buf();
    }
    let mut candidates = vec![executable.to_path_buf()];
    if executable.extension().is_none() {
        let mut with_extension = executable.as_os_str().to_os_string();
        with_extension.push(".exe");
        candidates.push(with_extension.into());
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            for candidate in &candidates {
                let full = directory.join(candidate);
                if full.is_file() {
                    return full;
                }
            }
        }
    }
    executable.to_path_buf()
}

/// Whether `pid` is still running (queries the process exit code).
pub fn process_is_running(pid: u32) -> bool {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut exit_code = 0u32;
        let ok = GetExitCodeProcess(process, &mut exit_code);
        CloseHandle(process);
        ok != 0 && exit_code == STILL_ACTIVE
    }
}

impl SandboxedChild {
    /// Spawns `executable` suspended, assigns it to a fresh Job, then resumes it.
    pub fn spawn(
        executable: &Path,
        arguments: &[String],
        limits: SandboxLimits,
    ) -> Result<Self, SandboxError> {
        let executable = resolve_executable(executable);
        let sandbox = Sandbox::create(limits)?;

        let mut child_stdin_read: Handle = std::ptr::null_mut();
        let mut parent_stdin_write: Handle = std::ptr::null_mut();
        let mut parent_stdout_read: Handle = std::ptr::null_mut();
        let mut child_stdout_write: Handle = std::ptr::null_mut();
        unsafe {
            if CreatePipe(
                &mut child_stdin_read,
                &mut parent_stdin_write,
                std::ptr::null(),
                0,
            ) == 0
            {
                return Err(SandboxError::Pipe(format!(
                    "CreatePipe(stdin) failed: 0x{:08x}",
                    last_error()
                )));
            }
            if CreatePipe(
                &mut parent_stdout_read,
                &mut child_stdout_write,
                std::ptr::null(),
                0,
            ) == 0
            {
                CloseHandle(parent_stdin_write);
                CloseHandle(child_stdin_read);
                return Err(SandboxError::Pipe(format!(
                    "CreatePipe(stdout) failed: 0x{:08x}",
                    last_error()
                )));
            }
            SetHandleInformation(child_stdin_read, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
            SetHandleInformation(child_stdout_write, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
            SetHandleInformation(parent_stdin_write, HANDLE_FLAG_INHERIT, 0);
            SetHandleInformation(parent_stdout_read, HANDLE_FLAG_INHERIT, 0);
        }

        let mut attribute_size = 0usize;
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut attribute_size);
        }
        if attribute_size == 0 {
            unsafe {
                CloseHandle(child_stdin_read);
                CloseHandle(parent_stdin_write);
                CloseHandle(parent_stdout_read);
                CloseHandle(child_stdout_write);
            }
            return Err(SandboxError::Spawn(format!(
                "InitializeProcThreadAttributeList(size) failed: 0x{:08x}",
                last_error()
            )));
        }
        // Allocate 8-byte-aligned storage for the opaque attribute list.
        let attribute_words = attribute_size.div_ceil(std::mem::size_of::<usize>());
        let mut attribute_storage = vec![0usize; attribute_words];
        let attribute_list = attribute_storage.as_mut_ptr() as *mut c_void;
        unsafe {
            if InitializeProcThreadAttributeList(attribute_list, 2, 0, &mut attribute_size) == 0 {
                DeleteProcThreadAttributeList(attribute_list);
                CloseHandle(child_stdin_read);
                CloseHandle(parent_stdin_write);
                CloseHandle(parent_stdout_read);
                CloseHandle(child_stdout_write);
                return Err(SandboxError::Spawn(format!(
                    "InitializeProcThreadAttributeList failed: 0x{:08x}",
                    last_error()
                )));
            }
        }

        let inherited = [child_stdin_read, child_stdout_write];
        let mitigations = MITIGATION_POLICY;
        unsafe {
            UpdateProcThreadAttribute(
                attribute_list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                inherited.as_ptr() as *const c_void,
                std::mem::size_of_val(&inherited),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            UpdateProcThreadAttribute(
                attribute_list,
                0,
                PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
                &mitigations as *const u64 as *const c_void,
                std::mem::size_of::<u64>(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }

        let mut startup: StartupInfoExW = unsafe { std::mem::zeroed() };
        startup.startup.cb = std::mem::size_of::<StartupInfoExW>() as u32;
        startup.startup.dw_flags = STARTF_USESTDHANDLES;
        startup.startup.h_std_input = child_stdin_read;
        startup.startup.h_std_output = child_stdout_write;
        startup.startup.h_std_error = child_stdout_write;
        startup.attribute_list = attribute_list;

        let application = wide(&executable.to_string_lossy());
        let command_line = wide(
            &std::iter::once(quote_argument(&executable.to_string_lossy()))
                .chain(arguments.iter().map(|argument| quote_argument(argument)))
                .collect::<Vec<_>>()
                .join(" "),
        );
        let mut command_line = command_line;
        let mut process_information: ProcessInformation = unsafe { std::mem::zeroed() };
        let created = unsafe {
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null(),
                std::ptr::null(),
                &startup.startup,
                &mut process_information,
            )
        };
        unsafe {
            DeleteProcThreadAttributeList(attribute_list);
            CloseHandle(child_stdin_read);
            CloseHandle(child_stdout_write);
        }
        if created == 0 {
            unsafe {
                CloseHandle(parent_stdin_write);
                CloseHandle(parent_stdout_read);
            }
            return Err(SandboxError::Spawn(format!(
                "CreateProcessW failed: 0x{:08x}",
                last_error()
            )));
        }

        let process =
            unsafe { OwnedHandle::from_raw_handle(process_information.process as RawHandle) };
        if let Err(error) = sandbox.assign(process_information.process) {
            unsafe {
                TerminateProcess(process_information.process, 1);
                CloseHandle(process_information.thread);
                CloseHandle(parent_stdin_write);
                CloseHandle(parent_stdout_read);
            }
            return Err(error);
        }
        unsafe {
            ResumeThread(process_information.thread);
            CloseHandle(process_information.thread);
        }

        let stdin = unsafe { File::from_raw_handle(parent_stdin_write as RawHandle) };
        let stdout = unsafe { File::from_raw_handle(parent_stdout_read as RawHandle) };
        Ok(Self {
            stdin,
            stdout,
            process,
            pid: process_information.process_id,
            sandbox,
        })
    }

    /// Process handle for job assignment and status queries.
    fn raw_process(&self) -> Handle {
        self.process.as_raw_handle() as Handle
    }

    /// Stdout pipe handle used for readiness polling.
    pub fn stdout_handle(&self) -> Handle {
        self.stdout.as_raw_handle() as Handle
    }

    /// Returns the exit code if the child already exited.
    pub fn try_wait(&self) -> Option<u32> {
        let state = unsafe { WaitForSingleObject(self.raw_process(), 0) };
        if state == 0 {
            let mut code: u32 = 0;
            unsafe {
                GetExitCodeProcess(self.raw_process(), &mut code);
            }
            Some(code)
        } else {
            None
        }
    }

    /// Waits up to `timeout` for the child to exit.
    pub fn wait(&self, timeout: Duration) -> Option<u32> {
        let milliseconds = timeout.as_millis().min(u128::from(u32::MAX)) as u32;
        let state = unsafe { WaitForSingleObject(self.raw_process(), milliseconds) };
        if state != 0 {
            return None;
        }
        let mut code: u32 = 0;
        unsafe {
            GetExitCodeProcess(self.raw_process(), &mut code);
        }
        Some(code)
    }

    /// Terminates the child and every process in its job.
    pub fn kill(&self) {
        self.sandbox.terminate();
        unsafe {
            TerminateProcess(self.raw_process(), 1);
        }
    }

    /// Number of bytes waiting on the stdout pipe.
    pub fn stdout_available(&self) -> u32 {
        let mut available = 0u32;
        unsafe {
            PeekNamedPipe(
                self.stdout_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            );
        }
        available
    }
}

impl Drop for SandboxedChild {
    fn drop(&mut self) {
        // Closing the job (kill-on-close) reaps the child even if it ignored
        // the pipe EOF. The process handle itself is closed by `OwnedHandle`.
        self.sandbox.terminate();
    }
}

/// Sleeps briefly while polling a pipe.
pub fn poll_pause() {
    std::thread::sleep(Duration::from_millis(2));
}

/// Waits until `condition` reports data or the deadline elapses.
pub fn wait_until(deadline: Instant, mut condition: impl FnMut() -> bool) -> bool {
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        poll_pause();
    }
}
