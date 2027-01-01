#![cfg(windows)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, LocalFree, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{FreeSid, PSID, SECURITY_CAPABILITIES};
use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, ResumeThread,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain(Some(0)).collect()
}

fn last_error(context: &str) -> String {
    format!("{context}: Windows error {}", unsafe { GetLastError() })
}

fn quote_argument(argument: &str) -> String {
    if !argument.is_empty()
        && !argument
            .chars()
            .any(|character| character.is_whitespace() || character == '"')
    {
        return argument.to_owned();
    }
    let mut output = String::from("\"");
    let mut backslashes = 0usize;
    for character in argument.chars() {
        if character == '\\' {
            backslashes += 1;
        } else if character == '"' {
            output.push_str(&"\\".repeat(backslashes * 2 + 1));
            output.push('"');
            backslashes = 0;
        } else {
            output.push_str(&"\\".repeat(backslashes));
            output.push(character);
            backslashes = 0;
        }
    }
    output.push_str(&"\\".repeat(backslashes * 2));
    output.push('"');
    output
}

fn app_container_sid() -> Result<PSID, String> {
    let name = wide("Lanting.LocalSandbox");
    let display = wide("Lanting local sandbox");
    let description = wide("Restricted local execution for Lanting");
    let mut sid: PSID = null_mut();
    let result = unsafe {
        CreateAppContainerProfile(
            name.as_ptr(),
            display.as_ptr(),
            description.as_ptr(),
            null(),
            0,
            &mut sid,
        )
    };
    if result >= 0 {
        return Ok(sid);
    }
    let error = unsafe { GetLastError() };
    if error != ERROR_ALREADY_EXISTS && result as u32 != 0x8007_00b7 {
        return Err(format!(
            "CreateAppContainerProfile failed: HRESULT {result:#x}, Windows error {error}"
        ));
    }
    let result = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
    if result < 0 {
        return Err(format!(
            "DeriveAppContainerSidFromAppContainerName failed: HRESULT {result:#x}"
        ));
    }
    Ok(sid)
}

fn sid_string(sid: PSID) -> Result<String, String> {
    let mut raw = null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut raw) } == 0 {
        return Err(last_error("ConvertSidToStringSidW"));
    }
    let length = (0..)
        .take_while(|index| unsafe { *raw.add(*index) } != 0)
        .count();
    let value = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(raw, length) });
    unsafe {
        LocalFree(raw.cast());
    }
    Ok(value)
}

fn grant_workspace(workspace: &Path, sid: &str) -> Result<(), String> {
    let grant = format!("*{sid}:(OI)(CI)M");
    let status = std::process::Command::new("icacls.exe")
        .arg(workspace)
        .args(["/grant", &grant, "/T", "/C", "/Q"])
        .status()
        .map_err(|error| format!("could not run icacls: {error}"))?;
    if !status.success() {
        return Err(format!("icacls could not grant sandbox access: {status}"));
    }
    Ok(())
}

fn run() -> Result<u32, String> {
    let mut arguments = std::env::args_os().skip(1);
    let flag = arguments
        .next()
        .ok_or_else(|| "missing --workspace".to_owned())?;
    if flag != "--workspace" {
        return Err("missing --workspace".to_owned());
    }
    let workspace = PathBuf::from(
        arguments
            .next()
            .ok_or_else(|| "missing workspace path".to_owned())?,
    );
    let separator = arguments
        .next()
        .ok_or_else(|| "missing command separator".to_owned())?;
    if separator != "--" {
        return Err("missing -- before command".to_owned());
    }
    let program = arguments
        .next()
        .ok_or_else(|| "missing command".to_owned())?;
    let command_arguments = arguments
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>();

    let sid = app_container_sid()?;
    let sid_text = sid_string(sid)?;
    grant_workspace(&workspace, &sid_text)?;

    let mut capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: sid,
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let mut attribute_size = 0usize;
    unsafe {
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attribute_size);
    }
    let mut attribute_words = vec![0usize; attribute_size.div_ceil(std::mem::size_of::<usize>())];
    let attribute_list = attribute_words.as_mut_ptr().cast();
    if unsafe { InitializeProcThreadAttributeList(attribute_list, 1, 0, &mut attribute_size) } == 0
    {
        unsafe {
            FreeSid(sid);
        }
        return Err(last_error("InitializeProcThreadAttributeList"));
    }
    let update = unsafe {
        UpdateProcThreadAttribute(
            attribute_list,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            (&mut capabilities as *mut SECURITY_CAPABILITIES).cast(),
            std::mem::size_of::<SECURITY_CAPABILITIES>(),
            null_mut(),
            null(),
        )
    };
    if update == 0 {
        unsafe {
            DeleteProcThreadAttributeList(attribute_list);
            FreeSid(sid);
        }
        return Err(last_error("UpdateProcThreadAttribute"));
    }

    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdOutput = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    startup.StartupInfo.hStdError = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    startup.lpAttributeList = attribute_list;

    let mut command_line = quote_argument(&program.to_string_lossy());
    for argument in &command_arguments {
        command_line.push(' ');
        command_line.push_str(&quote_argument(argument));
    }
    let mut command_line = wide(command_line);
    let mut process = PROCESS_INFORMATION::default();
    let created = unsafe {
        CreateProcessW(
            null(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            null(),
            workspace
                .as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
                .as_ptr(),
            &startup.StartupInfo,
            &mut process,
        )
    };
    unsafe {
        DeleteProcThreadAttributeList(attribute_list);
    }
    if created == 0 {
        unsafe {
            FreeSid(sid);
        }
        return Err(last_error("CreateProcessW in AppContainer"));
    }

    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        unsafe {
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
            FreeSid(sid);
        }
        return Err(last_error("CreateJobObjectW"));
    }
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let configured = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    let assigned =
        configured != 0 && unsafe { AssignProcessToJobObject(job, process.hProcess) } != 0;
    if !assigned {
        unsafe {
            CloseHandle(job);
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
            FreeSid(sid);
        }
        return Err(last_error("could not attach AppContainer process to job"));
    }
    if unsafe { ResumeThread(process.hThread) } == u32::MAX {
        unsafe {
            CloseHandle(job);
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
            FreeSid(sid);
        }
        return Err(last_error("ResumeThread"));
    }
    let waited = unsafe { WaitForSingleObject(process.hProcess, u32::MAX) };
    let mut exit_code = 1u32;
    let read_exit = waited == WAIT_OBJECT_0
        && unsafe { GetExitCodeProcess(process.hProcess, &mut exit_code) } != 0;
    unsafe {
        CloseHandle(job);
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
        FreeSid(sid);
    }
    if !read_exit {
        return Err(last_error("GetExitCodeProcess"));
    }
    Ok(exit_code)
}

fn main() {
    match run() {
        Ok(code) => std::process::exit(code as i32),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(125);
        }
    }
}
