//! windows implementation
#![allow(dead_code)]
#![allow(non_camel_case_types)]
#![allow(unused_variables)]
#![allow(non_snake_case)]
#![allow(deref_nullptr)]

use crate::{
    admit_peer_message, copied_files, dropped_files,
    copied_files::{MAX_LONG_PATH_UNITS, MAX_PATH_UNITS},
    exchange::{
        descriptor_format_id, write_long_paths, FILE_CONTENTS_FORMAT, FILE_GROUP_DESCRIPTOR_FORMAT, LONG_PATHS_FORMAT_ID, SAME_LIST_FOR,
    },
    paste_names::{adapt_descriptor_names, ToldNames},
    read_ahead::{listed_sizes, Pastes, Request, Step},
    send_data, send_data_exclude, ClipboardFile, CliprdrError, CliprdrServiceContext, LeftOut,
    MAX_NATIVE_FILE_LIST_BYTES, ResultType, ERR_CODE_INVALID_PARAMETER, ERR_CODE_SEND_MSG,
    ERR_CODE_SERVER_FUNCTION_NONE, RESPONSE_FAIL,
};
use hbb_common::{allow_err, log};
use std::{
    boxed::Box,
    collections::HashMap,
    ffi::{CStr, CString, OsString},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    result::Result,
    sync::Mutex,
    time::Instant,
};

/// A request for a piece of a file, and an answer that has one.
const FILECONTENTS_RANGE: i32 = 2;
const CB_RESPONSE_OK: i32 = 1;

// only used error code will be recorded here
/// success
const CHANNEL_RC_OK: u32 = 0;
/// error code from WinError.h
/// success
const ERROR_SUCCESS: u32 = 0;
/// allocation failure
const CHANNEL_RC_NO_MEMORY: u32 = 12;
/// error code from WinError.h
/// used by FreeRDP to represent errors.
const ERROR_INTERNAL_ERROR: u32 = 0x54F;

pub type size_t = ::std::os::raw::c_ulonglong;
pub type __vcrt_bool = bool;
pub type wchar_t = ::std::os::raw::c_ushort;

pub type POINTER_64_INT = ::std::os::raw::c_ulonglong;
pub type INT8 = ::std::os::raw::c_schar;
pub type PINT8 = *mut ::std::os::raw::c_schar;
pub type INT16 = ::std::os::raw::c_short;
pub type PINT16 = *mut ::std::os::raw::c_short;
pub type INT32 = ::std::os::raw::c_int;
pub type PINT32 = *mut ::std::os::raw::c_int;
pub type INT64 = ::std::os::raw::c_longlong;
pub type PINT64 = *mut ::std::os::raw::c_longlong;
pub type UINT8 = ::std::os::raw::c_uchar;
pub type PUINT8 = *mut ::std::os::raw::c_uchar;
pub type UINT16 = ::std::os::raw::c_ushort;
pub type PUINT16 = *mut ::std::os::raw::c_ushort;
pub type UINT32 = ::std::os::raw::c_uint;
pub type PUINT32 = *mut ::std::os::raw::c_uint;
pub type UINT64 = ::std::os::raw::c_ulonglong;
pub type PUINT64 = *mut ::std::os::raw::c_ulonglong;
pub type LONG32 = ::std::os::raw::c_int;
pub type PLONG32 = *mut ::std::os::raw::c_int;
pub type ULONG32 = ::std::os::raw::c_uint;
pub type PULONG32 = *mut ::std::os::raw::c_uint;
pub type DWORD32 = ::std::os::raw::c_uint;
pub type PDWORD32 = *mut ::std::os::raw::c_uint;
pub type INT_PTR = ::std::os::raw::c_longlong;
pub type PINT_PTR = *mut ::std::os::raw::c_longlong;
pub type UINT_PTR = ::std::os::raw::c_ulonglong;
pub type PUINT_PTR = *mut ::std::os::raw::c_ulonglong;
pub type LONG_PTR = ::std::os::raw::c_longlong;
pub type PLONG_PTR = *mut ::std::os::raw::c_longlong;
pub type ULONG_PTR = ::std::os::raw::c_ulonglong;
pub type PULONG_PTR = *mut ::std::os::raw::c_ulonglong;
pub type SHANDLE_PTR = ::std::os::raw::c_longlong;
pub type HANDLE_PTR = ::std::os::raw::c_ulonglong;
pub type UHALF_PTR = ::std::os::raw::c_uint;
pub type PUHALF_PTR = *mut ::std::os::raw::c_uint;
pub type HALF_PTR = ::std::os::raw::c_int;
pub type PHALF_PTR = *mut ::std::os::raw::c_int;
pub type SIZE_T = ULONG_PTR;
pub type PSIZE_T = *mut ULONG_PTR;
pub type SSIZE_T = LONG_PTR;
pub type PSSIZE_T = *mut LONG_PTR;
pub type DWORD_PTR = ULONG_PTR;
pub type PDWORD_PTR = *mut ULONG_PTR;
pub type LONG64 = ::std::os::raw::c_longlong;
pub type PLONG64 = *mut ::std::os::raw::c_longlong;
pub type ULONG64 = ::std::os::raw::c_ulonglong;
pub type PULONG64 = *mut ::std::os::raw::c_ulonglong;
pub type DWORD64 = ::std::os::raw::c_ulonglong;
pub type PDWORD64 = *mut ::std::os::raw::c_ulonglong;
pub type KAFFINITY = ULONG_PTR;
pub type PKAFFINITY = *mut KAFFINITY;
pub type PVOID = *mut ::std::os::raw::c_void;
pub type CHAR = ::std::os::raw::c_char;
pub type SHORT = ::std::os::raw::c_short;
pub type LONG = ::std::os::raw::c_long;
pub type WCHAR = wchar_t;
pub type PWCHAR = *mut WCHAR;
pub type LPWCH = *mut WCHAR;
pub type PWCH = *mut WCHAR;
pub type LPCWCH = *const WCHAR;
pub type PCWCH = *const WCHAR;
pub type NWPSTR = *mut WCHAR;
pub type LPWSTR = *mut WCHAR;
pub type PWSTR = *mut WCHAR;
pub type PZPWSTR = *mut PWSTR;
pub type PCZPWSTR = *const PWSTR;
pub type LPUWSTR = *mut WCHAR;
pub type PUWSTR = *mut WCHAR;
pub type LPCWSTR = *const WCHAR;
pub type PCWSTR = *const WCHAR;
pub type PZPCWSTR = *mut PCWSTR;
pub type PCZPCWSTR = *const PCWSTR;
pub type LPCUWSTR = *const WCHAR;
pub type PCUWSTR = *const WCHAR;
pub type PZZWSTR = *mut WCHAR;
pub type PCZZWSTR = *const WCHAR;
pub type PUZZWSTR = *mut WCHAR;
pub type PCUZZWSTR = *const WCHAR;
pub type PNZWCH = *mut WCHAR;
pub type PCNZWCH = *const WCHAR;
pub type PUNZWCH = *mut WCHAR;
pub type PCUNZWCH = *const WCHAR;
pub type PCHAR = *mut CHAR;
pub type LPCH = *mut CHAR;
pub type PCH = *mut CHAR;
pub type LPCCH = *const CHAR;
pub type PCCH = *const CHAR;
pub type NPSTR = *mut CHAR;
pub type LPSTR = *mut CHAR;
pub type PSTR = *mut CHAR;
pub type PZPSTR = *mut PSTR;
pub type PCZPSTR = *const PSTR;
pub type LPCSTR = *const CHAR;
pub type PCSTR = *const CHAR;
pub type PZPCSTR = *mut PCSTR;
pub type PCZPCSTR = *const PCSTR;
pub type PZZSTR = *mut CHAR;
pub type PCZZSTR = *const CHAR;
pub type PNZCH = *mut CHAR;
pub type PCNZCH = *const CHAR;
pub type TCHAR = ::std::os::raw::c_char;
pub type PTCHAR = *mut ::std::os::raw::c_char;
pub type TBYTE = ::std::os::raw::c_uchar;
pub type PTBYTE = *mut ::std::os::raw::c_uchar;
pub type LPTCH = LPCH;
pub type PTCH = LPCH;
pub type LPCTCH = LPCCH;
pub type PCTCH = LPCCH;
pub type PTSTR = LPSTR;
pub type LPTSTR = LPSTR;
pub type PUTSTR = LPSTR;
pub type LPUTSTR = LPSTR;
pub type PCTSTR = LPCSTR;
pub type LPCTSTR = LPCSTR;
pub type PCUTSTR = LPCSTR;
pub type LPCUTSTR = LPCSTR;
pub type PZZTSTR = PZZSTR;
pub type PUZZTSTR = PZZSTR;
pub type PCZZTSTR = PCZZSTR;
pub type PCUZZTSTR = PCZZSTR;
pub type PZPTSTR = PZPSTR;
pub type PNZTCH = PNZCH;
pub type PUNZTCH = PNZCH;
pub type PCNZTCH = PCNZCH;
pub type PCUNZTCH = PCNZCH;
pub type PSHORT = *mut SHORT;
pub type PLONG = *mut LONG;
pub type ULONG = ::std::os::raw::c_ulong;
pub type PULONG = *mut ULONG;
pub type USHORT = ::std::os::raw::c_ushort;
pub type PUSHORT = *mut USHORT;
pub type UCHAR = ::std::os::raw::c_uchar;
pub type PUCHAR = *mut UCHAR;
pub type PSZ = *mut ::std::os::raw::c_char;
pub type DWORD = ::std::os::raw::c_ulong;
pub type BOOL = ::std::os::raw::c_int;
pub type BYTE = ::std::os::raw::c_uchar;
pub type WORD = ::std::os::raw::c_ushort;
pub type FLOAT = f32;
pub type PFLOAT = *mut FLOAT;
pub type PBOOL = *mut BOOL;
pub type LPBOOL = *mut BOOL;
pub type PBYTE = *mut BYTE;
pub type LPBYTE = *mut BYTE;
pub type PINT = *mut ::std::os::raw::c_int;
pub type LPINT = *mut ::std::os::raw::c_int;
pub type PWORD = *mut WORD;
pub type LPWORD = *mut WORD;
pub type LPLONG = *mut ::std::os::raw::c_long;
pub type PDWORD = *mut DWORD;
pub type LPDWORD = *mut DWORD;
pub type LPVOID = *mut ::std::os::raw::c_void;
pub type LPCVOID = *const ::std::os::raw::c_void;
pub type INT = ::std::os::raw::c_int;
pub type UINT = ::std::os::raw::c_uint;
pub type PUINT = *mut ::std::os::raw::c_uint;
pub type va_list = *mut ::std::os::raw::c_char;

pub const TRUE: ::std::os::raw::c_int = 1;
pub const FALSE: ::std::os::raw::c_int = 0;

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_HEADER {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
}
pub type CLIPRDR_HEADER = _CLIPRDR_HEADER;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_CAPABILITY_SET {
    pub capabilitySetType: UINT16,
    pub capabilitySetLength: UINT16,
}
pub type CLIPRDR_CAPABILITY_SET = _CLIPRDR_CAPABILITY_SET;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_GENERAL_CAPABILITY_SET {
    pub capabilitySetType: UINT16,
    pub capabilitySetLength: UINT16,
    pub version: UINT32,
    pub generalFlags: UINT32,
}
pub type CLIPRDR_GENERAL_CAPABILITY_SET = _CLIPRDR_GENERAL_CAPABILITY_SET;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_CAPABILITIES {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
    pub cCapabilitiesSets: UINT32,
    pub capabilitySets: *mut CLIPRDR_CAPABILITY_SET,
}
pub type CLIPRDR_CAPABILITIES = _CLIPRDR_CAPABILITIES;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_MONITOR_READY {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
}
pub type CLIPRDR_MONITOR_READY = _CLIPRDR_MONITOR_READY;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_TEMP_DIRECTORY {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
    pub szTempDir: [::std::os::raw::c_char; 520usize],
}
pub type CLIPRDR_TEMP_DIRECTORY = _CLIPRDR_TEMP_DIRECTORY;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_FORMAT {
    pub formatId: UINT32,
    pub formatName: *mut ::std::os::raw::c_char,
}
pub type CLIPRDR_FORMAT = _CLIPRDR_FORMAT;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_FORMAT_LIST {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
    pub numFormats: UINT32,
    pub formats: *mut CLIPRDR_FORMAT,
}
pub type CLIPRDR_FORMAT_LIST = _CLIPRDR_FORMAT_LIST;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_FORMAT_LIST_RESPONSE {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
}
pub type CLIPRDR_FORMAT_LIST_RESPONSE = _CLIPRDR_FORMAT_LIST_RESPONSE;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_LOCK_CLIPBOARD_DATA {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
    pub clipDataId: UINT32,
}
pub type CLIPRDR_LOCK_CLIPBOARD_DATA = _CLIPRDR_LOCK_CLIPBOARD_DATA;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_UNLOCK_CLIPBOARD_DATA {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
    pub clipDataId: UINT32,
}
pub type CLIPRDR_UNLOCK_CLIPBOARD_DATA = _CLIPRDR_UNLOCK_CLIPBOARD_DATA;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_FORMAT_DATA_REQUEST {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
    pub requestedFormatId: UINT32,
    pub isRepeated: BOOL,
}
pub type CLIPRDR_FORMAT_DATA_REQUEST = _CLIPRDR_FORMAT_DATA_REQUEST;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_FORMAT_DATA_RESPONSE {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
    pub requestedFormatData: *const BYTE,
}
pub type CLIPRDR_FORMAT_DATA_RESPONSE = _CLIPRDR_FORMAT_DATA_RESPONSE;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_FILE_CONTENTS_REQUEST {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
    pub streamId: UINT32,
    pub listIndex: UINT32,
    pub dwFlags: UINT32,
    pub nPositionLow: UINT32,
    pub nPositionHigh: UINT32,
    pub cbRequested: UINT32,
    pub haveClipDataId: BOOL,
    pub clipDataId: UINT32,
}
pub type CLIPRDR_FILE_CONTENTS_REQUEST = _CLIPRDR_FILE_CONTENTS_REQUEST;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _CLIPRDR_FILE_CONTENTS_RESPONSE {
    pub connID: UINT32,
    pub msgType: UINT16,
    pub msgFlags: UINT16,
    pub dataLen: UINT32,
    pub streamId: UINT32,
    pub cbRequested: UINT32,
    pub requestedData: *const BYTE,
}
pub type CLIPRDR_FILE_CONTENTS_RESPONSE = _CLIPRDR_FILE_CONTENTS_RESPONSE;
pub type CliprdrClientContext = _cliprdr_client_context;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct _NOTIFICATION_MESSAGE {
    pub r#type: UINT32, // 0 - info, 1 - warning, 2 - error
    pub msg: *const BYTE,
    pub details: *const BYTE,
}
pub type NOTIFICATION_MESSAGE = _NOTIFICATION_MESSAGE;
pub type pcCliprdrServerCapabilities = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        capabilities: *const CLIPRDR_CAPABILITIES,
    ) -> UINT,
>;
pub type pcCliprdrClientCapabilities = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        capabilities: *const CLIPRDR_CAPABILITIES,
    ) -> UINT,
>;
pub type pcCliprdrMonitorReady = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        monitorReady: *const CLIPRDR_MONITOR_READY,
    ) -> UINT,
>;
pub type pcCliprdrTempDirectory = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        tempDirectory: *const CLIPRDR_TEMP_DIRECTORY,
    ) -> UINT,
>;
pub type pcNotifyClipboardMsg = ::std::option::Option<
    unsafe extern "C" fn(connID: UINT32, msg: *const NOTIFICATION_MESSAGE) -> UINT,
>;
/// See cliprdr.h.
pub type pcAddCopiedFile = unsafe extern "C" fn(
    list: *mut ::std::os::raw::c_void,
    file: *const u16,
    name: *const u16,
    attributes: DWORD32,
    size: UINT64,
    written: UINT64,
) -> BOOL;
pub type pcListCopiedFiles = ::std::option::Option<
    unsafe extern "C" fn(
        connID: UINT32,
        dropFiles: *const ::std::os::raw::c_void,
        size: usize,
        list: *mut ::std::os::raw::c_void,
        add: pcAddCopiedFile,
    ) -> BOOL,
>;
pub type pcCliprdrClientFormatList = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        formatList: *const CLIPRDR_FORMAT_LIST,
    ) -> UINT,
>;
pub type pcCliprdrServerFormatList = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        formatList: *const CLIPRDR_FORMAT_LIST,
    ) -> UINT,
>;
pub type pcCliprdrClientFormatListResponse = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        formatListResponse: *const CLIPRDR_FORMAT_LIST_RESPONSE,
    ) -> UINT,
>;
pub type pcCliprdrServerFormatListResponse = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        formatListResponse: *const CLIPRDR_FORMAT_LIST_RESPONSE,
    ) -> UINT,
>;
pub type pcCliprdrClientLockClipboardData = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        lockClipboardData: *const CLIPRDR_LOCK_CLIPBOARD_DATA,
    ) -> UINT,
>;
pub type pcCliprdrServerLockClipboardData = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        lockClipboardData: *const CLIPRDR_LOCK_CLIPBOARD_DATA,
    ) -> UINT,
>;
pub type pcCliprdrClientUnlockClipboardData = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        unlockClipboardData: *const CLIPRDR_UNLOCK_CLIPBOARD_DATA,
    ) -> UINT,
>;
pub type pcCliprdrServerUnlockClipboardData = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        unlockClipboardData: *const CLIPRDR_UNLOCK_CLIPBOARD_DATA,
    ) -> UINT,
>;
pub type pcCliprdrClientFormatDataRequest = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        formatDataRequest: *const CLIPRDR_FORMAT_DATA_REQUEST,
    ) -> UINT,
>;
pub type pcCliprdrServerFormatDataRequest = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        formatDataRequest: *const CLIPRDR_FORMAT_DATA_REQUEST,
    ) -> UINT,
>;
pub type pcCliprdrClientFormatDataResponse = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        formatDataResponse: *const CLIPRDR_FORMAT_DATA_RESPONSE,
    ) -> UINT,
>;
pub type pcCliprdrServerFormatDataResponse = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        formatDataResponse: *const CLIPRDR_FORMAT_DATA_RESPONSE,
    ) -> UINT,
>;
pub type pcCliprdrClientFileContentsRequest = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        fileContentsRequest: *const CLIPRDR_FILE_CONTENTS_REQUEST,
    ) -> UINT,
>;
pub type pcCliprdrServerFileContentsRequest = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        fileContentsRequest: *const CLIPRDR_FILE_CONTENTS_REQUEST,
    ) -> UINT,
>;
pub type pcCliprdrClientFileContentsResponse = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        fileContentsResponse: *const CLIPRDR_FILE_CONTENTS_RESPONSE,
    ) -> UINT,
>;
pub type pcCliprdrServerFileContentsResponse = ::std::option::Option<
    unsafe extern "C" fn(
        context: *mut CliprdrClientContext,
        fileContentsResponse: *const CLIPRDR_FILE_CONTENTS_RESPONSE,
    ) -> UINT,
>;

// TODO: hide more members of clipboard context
#[repr(C)]
#[derive(Debug, Clone)]
pub struct _cliprdr_client_context {
    pub Custom: *mut ::std::os::raw::c_void,
    pub EnableFiles: BOOL,
    pub EnableOthers: BOOL,
    pub IsStopped: BOOL,
    pub ResponseWaitTimeoutSecs: UINT32,
    pub ServerCapabilities: pcCliprdrServerCapabilities,
    pub ClientCapabilities: pcCliprdrClientCapabilities,
    pub MonitorReady: pcCliprdrMonitorReady,
    pub TempDirectory: pcCliprdrTempDirectory,
    pub NotifyClipboardMsg: pcNotifyClipboardMsg,
    pub ClientFormatList: pcCliprdrClientFormatList,
    pub ServerFormatList: pcCliprdrServerFormatList,
    pub ClientFormatListResponse: pcCliprdrClientFormatListResponse,
    pub ServerFormatListResponse: pcCliprdrServerFormatListResponse,
    pub ClientLockClipboardData: pcCliprdrClientLockClipboardData,
    pub ServerLockClipboardData: pcCliprdrServerLockClipboardData,
    pub ClientUnlockClipboardData: pcCliprdrClientUnlockClipboardData,
    pub ServerUnlockClipboardData: pcCliprdrServerUnlockClipboardData,
    pub ClientFormatDataRequest: pcCliprdrClientFormatDataRequest,
    pub ServerFormatDataRequest: pcCliprdrServerFormatDataRequest,
    pub ClientFormatDataResponse: pcCliprdrClientFormatDataResponse,
    pub ServerFormatDataResponse: pcCliprdrServerFormatDataResponse,
    pub ClientFileContentsRequest: pcCliprdrClientFileContentsRequest,
    pub ServerFileContentsRequest: pcCliprdrServerFileContentsRequest,
    pub ClientFileContentsResponse: pcCliprdrClientFileContentsResponse,
    pub ServerFileContentsResponse: pcCliprdrServerFileContentsResponse,
    pub LastRequestedFormatId: UINT32,
    pub ListCopiedFiles: pcListCopiedFiles,
}

// #[link(name = "user32")]
// #[link(name = "ole32")]
extern "C" {
    pub(crate) fn init_cliprdr(context: *mut CliprdrClientContext) -> BOOL;
    pub(crate) fn uninit_cliprdr(context: *mut CliprdrClientContext) -> BOOL;
    pub(crate) fn announce_cliprdr_files(
        context: *mut CliprdrClientContext,
        connID: UINT32,
    ) -> BOOL;
    pub(crate) fn empty_cliprdr(context: *mut CliprdrClientContext, connID: UINT32) -> BOOL;
    pub(crate) fn forget_unset_cliprdr(context: *mut CliprdrClientContext) -> BOOL;
    pub(crate) fn release_cliprdr_files(context: *mut CliprdrClientContext, connID: UINT32);
}

unsafe impl Send for CliprdrClientContext {}

unsafe impl Sync for CliprdrClientContext {}

impl CliprdrClientContext {
    pub fn create(
        enable_files: bool,
        enable_others: bool,
        response_wait_timeout_secs: u32,
        notify_callback: pcNotifyClipboardMsg,
        client_format_list: pcCliprdrClientFormatList,
        client_format_list_response: pcCliprdrClientFormatListResponse,
        client_format_data_request: pcCliprdrClientFormatDataRequest,
        client_format_data_response: pcCliprdrClientFormatDataResponse,
        client_file_contents_request: pcCliprdrClientFileContentsRequest,
        client_file_contents_response: pcCliprdrClientFileContentsResponse,
    ) -> Result<Box<Self>, CliprdrError> {
        let context = CliprdrClientContext {
            Custom: 0 as *mut _,
            EnableFiles: if enable_files { TRUE } else { FALSE },
            EnableOthers: if enable_others { TRUE } else { FALSE },
            IsStopped: FALSE,
            ResponseWaitTimeoutSecs: response_wait_timeout_secs,
            ServerCapabilities: None,
            ClientCapabilities: None,
            MonitorReady: None,
            TempDirectory: None,
            NotifyClipboardMsg: notify_callback,
            ClientFormatList: client_format_list,
            ServerFormatList: None,
            ClientFormatListResponse: client_format_list_response,
            ServerFormatListResponse: None,
            ClientLockClipboardData: None,
            ServerLockClipboardData: None,
            ClientUnlockClipboardData: None,
            ServerUnlockClipboardData: None,
            ClientFormatDataRequest: client_format_data_request,
            ServerFormatDataRequest: None,
            ClientFormatDataResponse: client_format_data_response,
            ServerFormatDataResponse: None,
            ClientFileContentsRequest: client_file_contents_request,
            ServerFileContentsRequest: None,
            ClientFileContentsResponse: client_file_contents_response,
            ServerFileContentsResponse: None,
            LastRequestedFormatId: 0,
            ListCopiedFiles: Some(list_copied_files),
        };
        let mut context = Box::new(context);
        unsafe {
            if FALSE == init_cliprdr(&mut (*context)) {
                println!("Failed to init cliprdr");
                Err(CliprdrError::CliprdrInit)
            } else {
                Ok(context)
            }
        }
    }
}

impl Drop for CliprdrClientContext {
    fn drop(&mut self) {
        unsafe {
            if FALSE == uninit_cliprdr(&mut *self) {
                println!("Failed to uninit cliprdr");
            } else {
                println!("Succeeded to uninit cliprdr");
            }
        }
    }
}

impl CliprdrServiceContext for CliprdrClientContext {
    fn set_is_stopped(&mut self) -> Result<(), CliprdrError> {
        self.IsStopped = TRUE;
        Ok(())
    }

    fn empty_clipboard(&mut self, conn_id: i32) -> Result<bool, CliprdrError> {
        Ok(empty_clipboard(self, conn_id))
    }

    fn announce_files(&mut self, conn_id: i32) -> Result<(), CliprdrError> {
        match unsafe { announce_cliprdr_files(self, conn_id as u32) } {
            FALSE => Err(CliprdrError::ClipboardInternalError),
            _ => Ok(()),
        }
    }

    fn server_clip_file(&mut self, conn_id: i32, msg: ClipboardFile) -> Result<(), CliprdrError> {
        let ret = server_clip_file(self, conn_id, msg);
        ret_to_result(ret)
    }

    fn cancel(&mut self) {}

    fn forget_unset_files(&mut self) {
        unsafe { forget_unset_cliprdr(self) };
    }

    fn release_files(&mut self, conn_id: i32) {
        LEFT_OUT.lock().unwrap().remove(&conn_id);
        LISTED.lock().unwrap().remove(&conn_id);
        TOLD_NAMES.lock().unwrap().forget(conn_id);
        PASTES.lock().unwrap().forget(conn_id);
        unsafe { release_cliprdr_files(self, conn_id as u32) }
    }
}

lazy_static::lazy_static! {
    /// What is not in the list that a connection was sent, and whether that list has a file, until its user has
    /// been told.
    static ref LEFT_OUT: Mutex<HashMap<i32, (LeftOut, bool)>> = Default::default();
    static ref TOLD_NAMES: Mutex<ToldNames> = Default::default();
    /// Files that are asked for before the program that pastes reads them.
    static ref PASTES: Mutex<Pastes> = Default::default();
    static ref LISTED: Mutex<HashMap<i32, Listed>> = Default::default();
}

/// The last list that a connection was sent. The C code has its files.
struct Listed {
    /// Which copy it was, or 0 if Windows does not say.
    copy: u32,
    /// When it has last asked for the list or for a piece of a file.
    asked: Instant,
    /// The paths that have no room in the usual list, if the connection has asked for them, with the places of their files.
    takes_long_paths: bool,
    long_paths: Vec<(usize, Vec<u16>)>,
}

impl Listed {
    /// Returns whether a connection has asked the same not long before. Then it gets the same list, even if something in the
    /// copied folders has changed: each file keeps its place for a paste that still goes on, and an answer that comes late is
    /// right for the next question too.
    fn is_asked(all: &mut HashMap<i32, Listed>, conn_id: i32, takes_long_paths: bool, copy: u32, now: Instant) -> bool {
        if let Some(last) = all.get_mut(&conn_id) {
            let is_recent = now.saturating_duration_since(last.asked) <= SAME_LIST_FOR;
            if copy != 0 && last.copy == copy && last.takes_long_paths == takes_long_paths && is_recent {
                last.asked = now;
                return true;
            }
        }
        all.insert(conn_id, Listed { copy, asked: now, takes_long_paths, long_paths: Vec::new() });
        false
    }
}

/// Another one whenever something is copied.
fn copy_number() -> u32 {
    #[link(name = "user32")]
    extern "system" {
        fn GetClipboardSequenceNumber() -> u32;
    }
    unsafe { GetClipboardSequenceNumber() }
}

/// Some computers ask for the list after each copy. So only a request for the content of a file means a paste,
/// unless there are only folders.
fn tell_left_out(conn_id: i32, is_list_request: bool) {
    let mut all = LEFT_OUT.lock().unwrap();
    if is_list_request && all.get(&conn_id).map_or(false, |(_, has_file)| *has_file) { return; }
    let left_out = all.remove(&conn_id);
    drop(all);
    if let Some((left_out, _)) = left_out {
        log::warn!("{left_out}");
        allow_err!(send_data(conn_id, left_out.notice()));
    }
}

/// See cliprdr.h.
unsafe extern "C" fn list_copied_files(
    conn_id: UINT32,
    drop_files: *const ::std::os::raw::c_void,
    size: usize,
    list: *mut ::std::os::raw::c_void,
    add: pcAddCopiedFile,
) -> BOOL {
    let conn_id = conn_id as i32;
    LEFT_OUT.lock().unwrap().remove(&conn_id);
    let block = std::slice::from_raw_parts(drop_files.cast::<u8>(), size);
    let paths = match dropped_files::paths(block) {
        Some(dropped_files::Paths::Utf16(paths)) => paths,
        Some(dropped_files::Paths::Ansi(paths)) => paths.iter().map(|path| from_ansi(path)).collect(),
        None => {
            log::warn!("A program put a damaged list of files on the clipboard");
            return FALSE;
        }
    };
    let copied: Vec<_> = paths.iter().map(|path| PathBuf::from(OsString::from_wide(path))).collect();
    let mut has_file = false;
    let takes_long_paths = LISTED.lock().unwrap().get(&conn_id).map_or(false, |listed| listed.takes_long_paths);
    let longest = if takes_long_paths { MAX_LONG_PATH_UNITS } else { MAX_PATH_UNITS };
    let mut long_paths = Vec::new();
    let mut count = 0;
    let listed = copied_files::list(&copied, longest, MAX_NATIVE_FILE_LIST_BYTES, &mut |path, around, metadata| {
        let mut name = path.strip_prefix(around).unwrap_or(path).as_os_str().encode_wide().collect::<Vec<_>>();
        let is_long = name.len() > MAX_PATH_UNITS;
        name.push(0);
        let in_descriptor = if is_long { &[0][..] } else { &name[..] };
        let (attributes, written) = (metadata.file_attributes(), metadata.last_write_time());
        let place = native_path(path);
        if add(list, place.as_ptr(), in_descriptor.as_ptr(), attributes, metadata.file_size(), written) == FALSE {
            return Err(std::io::Error::new(std::io::ErrorKind::Other, "there are too many files for one paste"));
        }
        // Only a file that is in the list has a place there.
        if is_long {
            name.pop();
            long_paths.push((count, name));
        }
        count += 1;
        has_file = has_file || metadata.is_file();
        Ok(())
    });
    if let Some(listed) = LISTED.lock().unwrap().get_mut(&conn_id) { listed.long_paths = long_paths; }
    match listed {
        Ok(left_out) => {
            if !left_out.is_empty() { LEFT_OUT.lock().unwrap().insert(conn_id, (left_out, has_file)); }
            TRUE
        }
        Err((path, err)) => {
            let error = CliprdrError::FileError { path: path.to_string_lossy().into_owned(), err };
            log::warn!("{error}");
            allow_err!(send_data(conn_id, crate::unreadable_copy(&error)));
            FALSE
        }
    }
}

fn from_ansi(path: &[u8]) -> Vec<u16> {
    extern "system" {
        fn MultiByteToWideChar(page: u32, flags: u32, from: *const u8, bytes: i32, to: *mut u16, units: i32) -> i32;
    }
    const SYSTEM_CODE_PAGE: u32 = 0;
    // No code page makes more UTF-16 units than it has bytes.
    let mut units = vec![0; path.len()];
    let Ok(length) = i32::try_from(path.len()) else { return Vec::new() };
    let written = unsafe {
        MultiByteToWideChar(SYSTEM_CODE_PAGE, 0, path.as_ptr(), length, units.as_mut_ptr(), length)
    };
    units.truncate(usize::try_from(written).unwrap_or(0));
    units
}

/// `path` for the functions of Windows, which take more than 259 characters only in another form.
fn native_path(path: &Path) -> Vec<u16> {
    let path: Vec<u16> = path.as_os_str().encode_wide().collect();
    let begins = |with: &str| path.starts_with(&with.encode_utf16().collect::<Vec<_>>());
    let (form, rest) = match path.len() {
        0..=247 => ("", &path[..]),
        _ if begins(r"\\?\") => ("", &path[..]),
        _ if begins(r"\\") => (r"\\?\UNC\", &path[2..]),
        _ => (r"\\?\", &path[..]),
    };
    form.encode_utf16().chain(rest.iter().copied()).chain([0]).collect()
}

fn ret_to_result(ret: u32) -> Result<(), CliprdrError> {
    match ret {
        #[allow(unreachable_patterns)]
        // CHANNEL_RC_OK is unreachable, but ignore it
        ERROR_SUCCESS | CHANNEL_RC_OK => Ok(()),
        CHANNEL_RC_NO_MEMORY => Err(CliprdrError::CliprdrOutOfMemory),
        ERROR_INTERNAL_ERROR => Err(CliprdrError::ClipboardInternalError),
        e => Err(CliprdrError::Unknown(e)),
    }
}

pub fn empty_clipboard(context: &mut CliprdrClientContext, conn_id: i32) -> bool {
    unsafe { TRUE == empty_cliprdr(context, conn_id as u32) }
}

pub fn server_clip_file(
    context: &mut CliprdrClientContext,
    conn_id: i32,
    msg: ClipboardFile,
) -> u32 {
    if let Err(error) = admit_peer_message(conn_id, &msg) {
        log::debug!("refused a clipboard file message from conn {conn_id}: {error}");
        if let Some(refusal) = msg.refusal() {
            allow_err!(send_data(conn_id, refusal));
        }
        // Handled: the message had no effect, and late answers are ordinary on a slow connection.
        return CHANNEL_RC_OK;
    }
    let mut ret = 0;
    match msg {
        ClipboardFile::NotifyCallback { .. } => {
            // unreachable
        }
        ClipboardFile::MonitorReady => {
            log::debug!("server_monitor_ready called");
            ret = server_monitor_ready(context, conn_id);
            log::debug!(
                "server_monitor_ready called, conn_id {}, return {}",
                conn_id,
                ret
            );
        }
        ClipboardFile::FormatList { format_list } => {
            log::debug!(
                "server_format_list called, conn_id {}, {} formats",
                conn_id,
                format_list.len()
            );
            if descriptor_format_id(&format_list).is_none() {
                log::debug!("ignored a clipboard format list without files from conn {conn_id}");
                return CHANNEL_RC_OK;
            }
            // Registered format names are never freed, so a peer may only name the two file formats.
            let format_list = format_list
                .into_iter()
                .filter(|(_, name)| {
                    name == FILE_GROUP_DESCRIPTOR_FORMAT || name == FILE_CONTENTS_FORMAT
                })
                .collect();
            TOLD_NAMES.lock().unwrap().forget(conn_id);
            send_data_exclude(conn_id as _, ClipboardFile::TryEmpty);
            ret = server_format_list(context, conn_id, format_list);
            log::debug!(
                "server_format_list called, conn_id {}, return {}",
                conn_id,
                ret
            );
        }
        ClipboardFile::FormatListResponse { msg_flags } => {
            log::debug!("server_format_list_response called");
            ret = server_format_list_response(context, conn_id, msg_flags);
            log::debug!(
                "server_format_list_response called, conn_id {}, msg_flags {}, return {}",
                conn_id,
                msg_flags,
                ret
            );
        }
        ClipboardFile::FormatDataRequest {
            requested_format_id,
        } => {
            log::debug!("server_format_data_request called");
            // The C code knows only the usual list.
            let takes_long_paths = requested_format_id == LONG_PATHS_FORMAT_ID;
            let usual = || crate::route_exchange(conn_id)?.lock().unwrap().announced_format_id();
            let requested_format_id = if takes_long_paths { usual() } else { None }.unwrap_or(requested_format_id);
            let is_repeated = Listed::is_asked(&mut LISTED.lock().unwrap(), conn_id, takes_long_paths, copy_number(), Instant::now());
            ret = server_format_data_request(context, conn_id, requested_format_id, is_repeated);
            tell_left_out(conn_id, true);
            log::debug!(
                "server_format_data_request called, conn_id {}, requested_format_id {}, return {}",
                conn_id,
                requested_format_id,
                ret
            );
            // The peer has its answer, including when the files could not be read.
            ret = CHANNEL_RC_OK;
        }
        ClipboardFile::FormatDataResponse {
            msg_flags,
            mut format_data,
        } => {
            log::debug!("server_format_data_response called");
            let adapted = if msg_flags == RESPONSE_FAIL {
                Ok(None)
            } else {
                adapt_descriptor_names(&mut format_data)
            };
            let (msg_flags, format_data) = match adapted {
                Ok(changed) => {
                    let notice = changed.and_then(|changed| TOLD_NAMES.lock().unwrap().notice(conn_id, &changed));
                    if let Some(notice) = notice { allow_err!(send_data(conn_id, notice)); }
                    (msg_flags, format_data)
                }
                Err(reason) => {
                    log::warn!("refused a clipboard file list from conn {conn_id}: {reason}");
                    allow_err!(send_data(
                        conn_id,
                        ClipboardFile::NotifyCallback {
                            r#type: "custom-error-nocancel-nook-hasclose".to_owned(),
                            title: "Clipboard".to_owned(),
                            text: format!("These files cannot be pasted here: {reason}"),
                        }
                    ));
                    // The paste is still waiting, so end it instead of leaving it to time out.
                    (RESPONSE_FAIL, Vec::new())
                }
            };
            // The numbers of the next requests are places in this list.
            PASTES.lock().unwrap().begin(conn_id, listed_sizes(&format_data));
            ret = server_format_data_response(context, conn_id, msg_flags, format_data);
            log::debug!(
                "server_format_data_response called, conn_id {}, msg_flags: {}, return {}",
                conn_id,
                msg_flags,
                ret
            );
        }
        ClipboardFile::FileContentsRequest {
            stream_id,
            list_index,
            dw_flags,
            n_position_low,
            n_position_high,
            cb_requested,
            have_clip_data_id,
            clip_data_id,
        } => {
            log::debug!("server_file_contents_request called");
            if let Some(listed) = LISTED.lock().unwrap().get_mut(&conn_id) { listed.asked = Instant::now(); }
            tell_left_out(conn_id, false);
            ret = server_file_contents_request(
                context,
                conn_id,
                stream_id,
                list_index,
                dw_flags,
                n_position_low,
                n_position_high,
                cb_requested,
                have_clip_data_id,
                clip_data_id,
            );
            log::debug!("server_file_contents_request called, conn_id {}, stream_id: {}, list_index {}, dw_flags {}, n_position_low {}, n_position_high {}, cb_requested {}, have_clip_data_id {}, clip_data_id {}, return {}",                 conn_id,
                stream_id,
                list_index,
                dw_flags,
                n_position_low,
                n_position_high,
                cb_requested,
                have_clip_data_id,
                clip_data_id,
                ret
            );
            // The peer has its answer, including when the files could not be read.
            ret = CHANNEL_RC_OK;
        }
        ClipboardFile::FileContentsResponse {
            msg_flags,
            stream_id,
            requested_data,
        } => {
            log::debug!("server_file_contents_response called");
            let has_content = msg_flags != RESPONSE_FAIL;
            let mut content = Some(requested_data).filter(|_| has_content);
            let steps = PASTES.lock().unwrap().take(conn_id, stream_id, &mut content, Instant::now());
            ret = match steps {
                Some(steps) => unsafe { go_on_with_paste(context, conn_id, steps) },
                None => server_file_contents_response(
                    context,
                    conn_id,
                    msg_flags,
                    stream_id,
                    content.unwrap_or_default(),
                ),
            };
            log::debug!("server_file_contents_response called, conn_id {}, msg_flags {}, stream_id {}, return {}",
                conn_id,
                msg_flags,
                stream_id,
                ret
            );
        }
        ClipboardFile::TryEmpty => {
            log::debug!("empty_clipboard called");
            let ret = empty_clipboard(context, conn_id);
            log::debug!(
                "empty_clipboard called, conn_id {}, return {}",
                conn_id,
                ret
            );
        }
        ClipboardFile::Files { .. } => {
            // unreachable
        }
    }
    ret
}

pub fn server_monitor_ready(context: &mut CliprdrClientContext, conn_id: i32) -> u32 {
    unsafe {
        let monitor_ready = CLIPRDR_MONITOR_READY {
            connID: conn_id as UINT32,
            msgType: 0 as UINT16,
            msgFlags: 0 as UINT16,
            dataLen: 0 as UINT32,
        };
        if let Some(f) = context.MonitorReady {
            let ret = f(context, &monitor_ready);
            ret as u32
        } else {
            ERR_CODE_SERVER_FUNCTION_NONE
        }
    }
}

pub fn server_format_list(
    context: &mut CliprdrClientContext,
    conn_id: i32,
    format_list: Vec<(i32, String)>,
) -> u32 {
    unsafe {
        let num_formats = format_list.len() as UINT32;
        let mut formats = format_list
            .into_iter()
            .map(|format| {
                if format.1.is_empty() {
                    CLIPRDR_FORMAT {
                        formatId: format.0 as UINT32,
                        formatName: 0 as *mut _,
                    }
                } else {
                    let n = match CString::new(format.1) {
                        Ok(n) => n,
                        Err(_) => CString::new("").unwrap_or_default(),
                    };
                    CLIPRDR_FORMAT {
                        formatId: format.0 as UINT32,
                        formatName: n.into_raw(),
                    }
                }
            })
            .collect::<Vec<CLIPRDR_FORMAT>>();

        let format_list = CLIPRDR_FORMAT_LIST {
            connID: conn_id as UINT32,
            msgType: 0 as UINT16,
            msgFlags: 0 as UINT16,
            dataLen: 0 as UINT32,
            numFormats: num_formats,
            formats: formats.as_mut_ptr(),
        };

        let ret = if let Some(f) = context.ServerFormatList {
            f(context, &format_list)
        } else {
            ERR_CODE_SERVER_FUNCTION_NONE
        };

        for f in formats {
            if !f.formatName.is_null() {
                // retake pointer to free memory
                let _ = CString::from_raw(f.formatName);
            }
        }

        ret as u32
    }
}

pub fn server_format_list_response(
    context: &mut CliprdrClientContext,
    conn_id: i32,
    msg_flags: i32,
) -> u32 {
    unsafe {
        let format_list_response = CLIPRDR_FORMAT_LIST_RESPONSE {
            connID: conn_id as UINT32,
            msgType: 0 as UINT16,
            msgFlags: msg_flags as UINT16,
            dataLen: 0 as UINT32,
        };

        if let Some(f) = context.ServerFormatListResponse {
            f(context, &format_list_response)
        } else {
            ERR_CODE_SERVER_FUNCTION_NONE
        }
    }
}

pub fn server_format_data_request(
    context: &mut CliprdrClientContext,
    conn_id: i32,
    requested_format_id: i32,
    is_repeated: bool,
) -> u32 {
    unsafe {
        let format_data_request = CLIPRDR_FORMAT_DATA_REQUEST {
            connID: conn_id as UINT32,
            msgType: 0 as UINT16,
            msgFlags: 0 as UINT16,
            dataLen: 0 as UINT32,
            requestedFormatId: requested_format_id as UINT32,
            isRepeated: if is_repeated { TRUE } else { FALSE },
        };
        if let Some(f) = context.ServerFormatDataRequest {
            f(context, &format_data_request)
        } else {
            ERR_CODE_SERVER_FUNCTION_NONE
        }
    }
}

pub fn server_format_data_response(
    context: &mut CliprdrClientContext,
    conn_id: i32,
    msg_flags: i32,
    mut format_data: Vec<u8>,
) -> u32 {
    unsafe {
        let format_data_response = CLIPRDR_FORMAT_DATA_RESPONSE {
            connID: conn_id as UINT32,
            msgType: 0 as UINT16,
            msgFlags: msg_flags as UINT16,
            dataLen: format_data.len() as UINT32,
            requestedFormatData: format_data.as_mut_ptr(),
        };
        if let Some(f) = context.ServerFormatDataResponse {
            f(context, &format_data_response)
        } else {
            ERR_CODE_SERVER_FUNCTION_NONE
        }
    }
}

pub fn server_file_contents_request(
    context: &mut CliprdrClientContext,
    conn_id: i32,
    stream_id: i32,
    list_index: i32,
    dw_flags: i32,
    n_position_low: i32,
    n_position_high: i32,
    cb_requested: i32,
    have_clip_data_id: bool,
    clip_data_id: i32,
) -> u32 {
    unsafe {
        let file_contents_request = CLIPRDR_FILE_CONTENTS_REQUEST {
            connID: conn_id as UINT32,
            msgType: 0 as UINT16,
            msgFlags: 0 as UINT16,
            dataLen: 0 as UINT32,
            streamId: stream_id as UINT32,
            listIndex: list_index as UINT32,
            dwFlags: dw_flags as UINT32,
            nPositionLow: n_position_low as UINT32,
            nPositionHigh: n_position_high as UINT32,
            cbRequested: cb_requested as UINT32,
            haveClipDataId: if have_clip_data_id { TRUE } else { FALSE },
            clipDataId: clip_data_id as UINT32,
        };
        if let Some(f) = context.ServerFileContentsRequest {
            f(context, &file_contents_request)
        } else {
            ERR_CODE_SERVER_FUNCTION_NONE
        }
    }
}

/// Asks for files and gives the C code what is here for it. Returns whether that was possible for the first step, which is
/// the one that the C code waits for.
///
/// # Safety
/// `context` is valid. The C code guards what an answer changes with a lock of its own, because answers come on another
/// thread than requests.
unsafe fn go_on_with_paste(context: *mut CliprdrClientContext, conn_id: i32, steps: Vec<Step>) -> u32 {
    let mut result = CHANNEL_RC_OK;
    for (place, step) in steps.into_iter().enumerate() {
        let done = match step {
            Step::Give(stream_id, content) => file_contents_response(context, conn_id, CB_RESPONSE_OK, stream_id, content),
            Step::Ask(Request { index, length, stream_id }, offset) => {
                let request = ClipboardFile::FileContentsRequest {
                    stream_id,
                    list_index: index,
                    dw_flags: FILECONTENTS_RANGE,
                    n_position_low: offset as i32,
                    n_position_high: (offset >> 32) as i32,
                    cb_requested: length,
                    have_clip_data_id: false,
                    clip_data_id: 0,
                };
                match send_data(conn_id, request) {
                    Ok(()) => CHANNEL_RC_OK,
                    Err(error) => {
                        log::error!("failed to send file contents request: {error:?}");
                        PASTES.lock().unwrap().give_up(conn_id);
                        ERR_CODE_SEND_MSG
                    }
                }
            }
        };
        if place == 0 { result = done; }
        if done != CHANNEL_RC_OK { break; }
    }
    result
}

pub fn server_file_contents_response(
    context: &mut CliprdrClientContext,
    conn_id: i32,
    msg_flags: i32,
    stream_id: i32,
    requested_data: Vec<u8>,
) -> u32 {
    unsafe { file_contents_response(context, conn_id, msg_flags, stream_id, requested_data) }
}

unsafe fn file_contents_response(
    context: *mut CliprdrClientContext,
    conn_id: i32,
    msg_flags: i32,
    stream_id: i32,
    mut requested_data: Vec<u8>,
) -> u32 {
    {
        let file_contents_response = CLIPRDR_FILE_CONTENTS_RESPONSE {
            connID: conn_id as UINT32,
            msgType: 0 as UINT16,
            msgFlags: msg_flags as UINT16,
            dataLen: 4 + requested_data.len() as UINT32,
            streamId: stream_id as UINT32,
            cbRequested: requested_data.len() as UINT32,
            requestedData: requested_data.as_mut_ptr(),
        };
        if let Some(f) = (*context).ServerFileContentsResponse {
            f(context, &file_contents_response)
        } else {
            ERR_CODE_SERVER_FUNCTION_NONE
        }
    }
}

pub fn create_cliprdr_context(
    enable_files: bool,
    enable_others: bool,
    response_wait_timeout_secs: u32,
) -> ResultType<Box<CliprdrClientContext>> {
    Ok(CliprdrClientContext::create(
        enable_files,
        enable_others,
        response_wait_timeout_secs,
        Some(notify_callback),
        Some(client_format_list),
        Some(client_format_list_response),
        Some(client_format_data_request),
        Some(client_format_data_response),
        Some(client_file_contents_request),
        Some(client_file_contents_response),
    )?)
}

extern "C" fn notify_callback(conn_id: UINT32, msg: *const NOTIFICATION_MESSAGE) -> UINT {
    log::debug!("notify_callback called");
    let data = unsafe {
        let msg = &*msg;
        let details = if msg.details.is_null() {
            Ok("")
        } else {
            CStr::from_ptr(msg.details as _).to_str()
        };
        match (CStr::from_ptr(msg.msg as _).to_str(), details) {
            (Ok(m), Ok(d)) => {
                let msgtype = format!(
                    "custom-{}-nocancel-nook-hasclose",
                    if msg.r#type == 0 {
                        "info"
                    } else if msg.r#type == 1 {
                        "warn"
                    } else {
                        "error"
                    }
                );
                let title = "Clipboard";
                let text = if d.is_empty() {
                    m.to_string()
                } else {
                    format!("{} {}", m, d)
                };
                ClipboardFile::NotifyCallback {
                    r#type: msgtype,
                    title: title.to_string(),
                    text,
                }
            }
            _ => {
                log::error!("notify_callback: failed to convert msg");
                return ERR_CODE_INVALID_PARAMETER;
            }
        }
    };
    // no need to handle result here
    allow_err!(send_data(conn_id as _, data));

    0
}

extern "C" fn client_format_list(
    _context: *mut CliprdrClientContext,
    clip_format_list: *const CLIPRDR_FORMAT_LIST,
) -> UINT {
    let conn_id;
    let mut format_list: Vec<(i32, String)> = Vec::new();
    unsafe {
        let mut i = 0u32;
        while i < (*clip_format_list).numFormats {
            let format_data = &(*(*clip_format_list).formats.offset(i as isize));
            if format_data.formatName.is_null() {
                format_list.push((format_data.formatId as i32, "".to_owned()));
            } else {
                let format_name = CStr::from_ptr(format_data.formatName).to_str();
                let format_name = match format_name {
                    Ok(n) => n.to_owned(),
                    Err(_) => {
                        log::warn!("failed to get format name");
                        "".to_owned()
                    }
                };
                format_list.push((format_data.formatId as i32, format_name));
            }
            // log::debug!("format list item {}: format id: {}, format name: {}", i, format_data.formatId, &format_name);
            i += 1;
        }
        conn_id = (*clip_format_list).connID as i32;
    }
    log::debug!(
        "client_format_list called, client id: {}, format_list: {:?}",
        conn_id,
        &format_list
    );
    if descriptor_format_id(&format_list).is_some() { format_list.push(crate::long_paths_format()); }
    let data = ClipboardFile::FormatList { format_list };
    if conn_id == 0 {
        send_data_exclude(0, data);
    } else {
        match send_data(conn_id, data) {
            Ok(_) => {}
            Err(e) => {
                log::error!("failed to send format list: {:?}", e);
                return ERR_CODE_SEND_MSG;
            }
        }
    }

    0
}

extern "C" fn client_format_list_response(
    _context: *mut CliprdrClientContext,
    format_list_response: *const CLIPRDR_FORMAT_LIST_RESPONSE,
) -> UINT {
    let conn_id;
    let msg_flags;
    unsafe {
        conn_id = (*format_list_response).connID as i32;
        msg_flags = (*format_list_response).msgFlags as i32;
    }
    log::debug!(
        "client_format_list_response called, client id: {}, msg_flags: {}",
        conn_id,
        msg_flags
    );
    let data = ClipboardFile::FormatListResponse { msg_flags };
    match send_data(conn_id, data) {
        Ok(_) => 0,
        Err(e) => {
            log::error!("failed to send format list response: {:?}", e);
            ERR_CODE_SEND_MSG
        }
    }
}

extern "C" fn client_format_data_request(
    _context: *mut CliprdrClientContext,
    format_data_request: *const CLIPRDR_FORMAT_DATA_REQUEST,
) -> UINT {
    let conn_id;
    let requested_format_id;
    unsafe {
        conn_id = (*format_data_request).connID as i32;
        requested_format_id = (*format_data_request).requestedFormatId as i32;
    }
    let data = ClipboardFile::FormatDataRequest {
        requested_format_id,
    };
    log::debug!(
        "client_format_data_request called, conn_id: {}, requested_format_id: {}",
        conn_id,
        requested_format_id
    );
    match send_data(conn_id, data) {
        Ok(_) => 0,
        Err(e) => {
            log::error!("failed to send format data request: {:?}", e);
            ERR_CODE_SEND_MSG
        }
    }
}

extern "C" fn client_format_data_response(
    _context: *mut CliprdrClientContext,
    format_data_response: *const CLIPRDR_FORMAT_DATA_RESPONSE,
) -> UINT {
    let conn_id;
    let msg_flags;
    let mut format_data;
    unsafe {
        conn_id = (*format_data_response).connID as i32;
        msg_flags = (*format_data_response).msgFlags as i32;
        if (*format_data_response).requestedFormatData.is_null() {
            format_data = Vec::new();
        } else {
            format_data = std::slice::from_raw_parts(
                (*format_data_response).requestedFormatData,
                (*format_data_response).dataLen as usize,
            )
            .to_vec();
        }
    }
    log::debug!(
        "client_format_data_response called, client id: {}, msg_flags: {}",
        conn_id,
        msg_flags
    );
    if let Some(listed) = LISTED.lock().unwrap().get(&conn_id).filter(|_| msg_flags != RESPONSE_FAIL) {
        write_long_paths(&mut format_data, listed.long_paths.iter().map(|(index, path)| (*index, path.as_slice())));
    }
    let data = ClipboardFile::FormatDataResponse {
        msg_flags,
        format_data,
    };
    match send_data(conn_id, data) {
        Ok(_) => 0,
        Err(e) => {
            log::error!("failed to send format data response: {:?}", e);
            ERR_CODE_SEND_MSG
        }
    }
}

extern "C" fn client_file_contents_request(
    context: *mut CliprdrClientContext,
    file_contents_request: *const CLIPRDR_FILE_CONTENTS_REQUEST,
) -> UINT {
    // TODO: support huge file?
    // if (!cliprdr->hasHugeFileSupport)
    // {
    // 	if (((UINT64)fileContentsRequest->cbRequested + fileContentsRequest->nPositionLow) >
    // 	    UINT32_MAX)
    // 		return ERROR_INVALID_PARAMETER;
    // 	if (fileContentsRequest->nPositionHigh != 0)
    // 		return ERROR_INVALID_PARAMETER;
    // }

    let conn_id;
    let stream_id;
    let list_index;
    let dw_flags;
    let n_position_low;
    let n_position_high;
    let cb_requested;
    let have_clip_data_id;
    let clip_data_id;
    unsafe {
        conn_id = (*file_contents_request).connID as i32;
        stream_id = (*file_contents_request).streamId as i32;
        list_index = (*file_contents_request).listIndex as i32;
        dw_flags = (*file_contents_request).dwFlags as i32;
        n_position_low = (*file_contents_request).nPositionLow as i32;
        n_position_high = (*file_contents_request).nPositionHigh as i32;
        cb_requested = (*file_contents_request).cbRequested as i32;
        have_clip_data_id = (*file_contents_request).haveClipDataId == TRUE;
        clip_data_id = (*file_contents_request).clipDataId as i32;
    }
    if dw_flags == FILECONTENTS_RANGE {
        let offset = u64::from(n_position_high as u32) << 32 | u64::from(n_position_low as u32);
        let request = Request { index: list_index, length: cb_requested, stream_id };
        let steps = PASTES.lock().unwrap().ask(conn_id, request, offset, Instant::now());
        return unsafe { go_on_with_paste(context, conn_id, steps) };
    }
    let data = ClipboardFile::FileContentsRequest {
        stream_id,
        list_index,
        dw_flags,
        n_position_low,
        n_position_high,
        cb_requested,
        have_clip_data_id,
        clip_data_id,
    };
    log::debug!("client_file_contents_request called, data: {:?}", &data);
    match send_data(conn_id, data) {
        Ok(_) => 0,
        Err(e) => {
            log::error!("failed to send file contents request: {:?}", e);
            ERR_CODE_SEND_MSG
        }
    }
}

extern "C" fn client_file_contents_response(
    _context: *mut CliprdrClientContext,
    file_contents_response: *const CLIPRDR_FILE_CONTENTS_RESPONSE,
) -> UINT {
    let conn_id;
    let msg_flags;
    let stream_id;
    let requested_data;
    unsafe {
        conn_id = (*file_contents_response).connID as i32;
        msg_flags = (*file_contents_response).msgFlags as i32;
        stream_id = (*file_contents_response).streamId as i32;
        if (*file_contents_response).requestedData.is_null() {
            requested_data = Vec::new();
        } else {
            requested_data = std::slice::from_raw_parts(
                (*file_contents_response).requestedData,
                (*file_contents_response).cbRequested as usize,
            )
            .to_vec();
        }
    }
    let data = ClipboardFile::FileContentsResponse {
        msg_flags,
        stream_id,
        requested_data,
    };
    log::debug!(
        "client_file_contents_response called, conn_id: {}, msg_flags: {}, stream_id: {}",
        conn_id,
        msg_flags,
        stream_id
    );
    match send_data(conn_id, data) {
        Ok(_) => 0,
        Err(e) => {
            log::error!("failed to send file contents response: {:?}", e);
            ERR_CODE_SEND_MSG
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "user32")]
    extern "system" {
        fn CreateWindowExA(extended: u32, class: *const u8, name: *const u8, style: u32, x: i32, y: i32, width: i32,
            height: i32, parent: isize, menu: isize, instance: isize, parameter: *const u8) -> isize;
        fn DestroyWindow(window: isize) -> BOOL;
        fn OpenClipboard(window: isize) -> BOOL;
        fn CloseClipboard() -> BOOL;
        fn EmptyClipboard() -> BOOL;
        fn IsClipboardFormatAvailable(format: u32) -> BOOL;
        fn RegisterClipboardFormatW(name: *const u16) -> u32;
        fn PeekMessageA(message: *mut Message, window: isize, first: u32, last: u32, remove: u32) -> BOOL;
        fn DispatchMessageA(message: *const Message) -> isize;
        fn GetOpenClipboardWindow() -> isize;
        fn GetClassNameA(window: isize, name: *mut u8, room: i32) -> i32;
    }

    #[repr(C)]
    struct Message {
        window: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        x: i32,
        y: i32,
    }

    /// The owner of the clipboard is asked before anybody takes it from him, and answers only while it handles its
    /// messages, as every program does.
    fn wait(time: std::time::Duration) {
        let end = Instant::now() + time;
        let mut message = unsafe { std::mem::zeroed::<Message>() };
        while Instant::now() < end {
            // PM_REMOVE
            while unsafe { PeekMessageA(&mut message, 0, 0, 0, 1) } != 0 {
                unsafe { DispatchMessageA(&message) };
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Another program, or a locked computer, can keep the clipboard from everybody. The files of a peer get there
    /// when it is free again, unless something newer has been copied by then, or they are no longer wanted.
    #[test]
    fn files_wait_for_a_clipboard_that_is_held() {
        let mut context = create_cliprdr_context(true, false, 1).unwrap();
        let (conn_id, _receiver, _route) = crate::register_cliprdr_viewer("held");
        let descriptor: Vec<u16> = FILE_GROUP_DESCRIPTOR_FORMAT.encode_utf16().chain([0]).collect();
        let descriptor = unsafe { RegisterClipboardFormatW(descriptor.as_ptr()) };
        let offered = || unsafe { IsClipboardFormatAvailable(descriptor) != 0 };
        // A window of its own, as another program would have, which the message-only parent keeps out of sight.
        let null = std::ptr::null();
        let holder = unsafe { CreateWindowExA(0, b"STATIC\0".as_ptr(), null, 0, 0, 0, 0, 0, -3, 0, 0, null) };
        assert!(holder != 0);
        let list = ClipboardFile::FormatList {
            format_list: vec![(1, FILE_GROUP_DESCRIPTOR_FORMAT.to_owned()), (2, FILE_CONTENTS_FORMAT.to_owned())],
        };
        let pause = std::time::Duration::from_millis(800);
        let hold = |step: &str| {
            let begun = Instant::now();
            while begun.elapsed() < std::time::Duration::from_secs(10) {
                if unsafe { OpenClipboard(holder) } != 0 {
                    if begun.elapsed() > std::time::Duration::from_secs(1) { println!("{step}: free after {:?}", begun.elapsed()); }
                    return;
                }
                wait(std::time::Duration::from_millis(20));
            }
            let mut name = [0u8; 80];
            let window = unsafe { GetOpenClipboardWindow() };
            let length = unsafe { GetClassNameA(window, name.as_mut_ptr(), name.len() as i32) }.max(0) as usize;
            panic!("{step}: the clipboard is never free, open by {window:#x} {}", String::from_utf8_lossy(&name[..length]));
        };
        let release = || unsafe { assert!(CloseClipboard() != 0) };
        let clear = |step: &str| {
            hold(step);
            unsafe { assert!(EmptyClipboard() != 0) };
            release();
        };
        let begin = |context: &mut Box<CliprdrClientContext>, step: &str| {
            clear(step);
            hold(step);
            context.server_clip_file(conn_id, list.clone()).unwrap();
            wait(pause);
            assert!(!offered());
        };

        begin(&mut context, "the first copy");
        release();
        wait(pause);
        assert!(offered(), "the files are lost");

        // Somebody copies something else before the clipboard is free.
        begin(&mut context, "something else is copied");
        unsafe { assert!(EmptyClipboard() != 0) };
        release();
        wait(pause);
        assert!(!offered());

        // A newer clip has come some other way.
        begin(&mut context, "a newer clip");
        context.forget_unset_files();
        wait(pause);
        release();
        wait(pause);
        assert!(!offered());

        // Their session has ended.
        begin(&mut context, "the session ends");
        context.empty_clipboard(conn_id).unwrap();
        wait(pause);
        release();
        wait(pause);
        assert!(!offered());

        clear("the end");
        unsafe { DestroyWindow(holder) };
    }

    #[test]
    fn a_list_is_made_anew_only_for_another_copy_or_another_question() {
        let mut all = HashMap::new();
        let begin = Instant::now();
        for (second, conn_id, takes_long_paths, copy, is_repeated) in [
            (0, 1, true, 5, false), (0, 1, true, 5, true), (0, 2, true, 5, false), (0, 1, false, 5, false), (0, 1, false, 6, false),
            // Each question renews the pause. After it, a file that was put into the folder comes along.
            (100, 1, false, 6, true), (200, 1, false, 6, true), (321, 1, false, 6, false), (321, 1, false, 6, true),
            // Windows does not say which copy it is.
            (321, 1, false, 0, false), (321, 1, false, 0, false),
        ] {
            let now = begin + std::time::Duration::from_secs(second);
            let was_asked = Listed::is_asked(&mut all, conn_id, takes_long_paths, copy, now);
            assert_eq!(was_asked, is_repeated, "{second} {conn_id} {takes_long_paths} {copy}");
            if was_asked { assert_eq!(all[&conn_id].long_paths.len(), 1, "the paths are lost"); }
            all.get_mut(&conn_id).unwrap().long_paths = vec![(0, vec![])];
        }
    }

    #[test]
    fn a_long_path_belongs_to_the_file_at_its_place_in_the_list() {
        const ID: i32 = 7_300_001;
        unsafe extern "C" fn add(
            list: *mut ::std::os::raw::c_void,
            file: *const u16,
            _name: *const u16,
            _attributes: DWORD32,
            _size: UINT64,
            _written: UINT64,
        ) -> BOOL {
            let length = (0..).take_while(|at| *file.add(*at) != 0).count();
            let place = String::from_utf16_lossy(std::slice::from_raw_parts(file, length));
            if place.ends_with("refused.txt") { return FALSE; }
            (*list.cast::<Vec<String>>()).push(place);
            TRUE
        }
        let root = std::env::temp_dir().join(format!("paste-index-{}", std::process::id()));
        let deep = format!("a\\{}\\{}", "d".repeat(200), "e".repeat(100));
        std::fs::create_dir_all(root.join(&deep)).unwrap();
        for name in ["refused.txt", "last.txt", &format!("{deep}\\deep.txt")] { std::fs::write(root.join(name), "").unwrap(); }
        // DROPFILES: where the names begin, a point and a flag that nobody needs, and that they are UTF-16.
        let mut block: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|field| field.to_le_bytes()).collect();
        for name in ["a", "refused.txt", "last.txt"] {
            block.extend(root.join(name).as_os_str().encode_wide().chain([0]).flat_map(u16::to_le_bytes));
        }
        block.extend([0, 0]);

        let mut places: Vec<String> = Vec::new();
        assert!(!Listed::is_asked(&mut LISTED.lock().unwrap(), ID, true, 1, Instant::now()));
        let list = &mut places as *mut Vec<String>;
        let listed = unsafe { list_copied_files(ID as _, block.as_ptr().cast(), block.len(), list.cast(), add) };
        let long_paths = LISTED.lock().unwrap().remove(&ID).unwrap().long_paths;
        let left_out = LEFT_OUT.lock().unwrap().remove(&ID);
        std::fs::remove_dir_all(&root).unwrap();

        assert!(listed == TRUE && left_out.unwrap().0.to_string().contains("refused.txt (there are too many files"));
        let long_paths: Vec<_> = long_paths.iter().map(|(at, path)| (*at, String::from_utf16_lossy(path))).collect();
        assert_eq!(long_paths, [(3, deep.clone()), (4, format!("{deep}\\deep.txt"))]);
        assert_eq!(places.len(), 5);
        for (at, path) in long_paths { assert!(places[at].ends_with(&path), "{at}: {}", places[at]); }
    }
}
