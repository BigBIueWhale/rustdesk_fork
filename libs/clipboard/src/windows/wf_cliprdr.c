// to-do: TOO MANY compilation warnings. Fix them.

/**
 * FreeRDP: A Remote Desktop Protocol Implementation
 * Windows Clipboard Redirection
 *
 * Copyright 2012 Jason Champion
 * Copyright 2014 Marc-Andre Moreau <marcandre.moreau@gmail.com>
 * Copyright 2015 Thincast Technologies GmbH
 * Copyright 2015 DI (FH) Martin Haimberger <martin.haimberger@thincast.com>
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

#define CINTERFACE
#define COBJMACROS

#include <ole2.h>
#include <shlobj.h>
#include <windows.h>
#include <winuser.h>
#include <tchar.h>

#include <strsafe.h>

#include <windef.h>

#include "../cliprdr.h"

#define CLIPRDR_SVC_CHANNEL_NAME "cliprdr"

/* The longest list of files, like MAX_NATIVE_FILE_LIST_BYTES in lib.rs */
#define WF_CLIPRDR_MAX_FORMAT_DATA_BYTES (90u * 1024u * 1024u)
#define WF_CLIPRDR_MAX_FILE_CONTENTS_BYTES (8u * 1024u * 1024u)
#define WF_CLIPRDR_MAX_LOCAL_FILES                                                                 \
	((WF_CLIPRDR_MAX_FORMAT_DATA_BYTES - offsetof(FILEGROUPDESCRIPTORW, fgd)) /                    \
	 sizeof(FILEDESCRIPTORW))

/* Validates the remote descriptor array size after cItems has been read safely. */
static BOOL wf_cliprdr_file_group_descriptor_size_valid(SIZE_T size, UINT count)
{
	SIZE_T header_size = offsetof(FILEGROUPDESCRIPTORW, fgd);
	SIZE_T descriptors_size;

	if (count == 0)
		return FALSE;

	if (size < header_size)
		return FALSE;

	if ((SIZE_T)count > (((SIZE_T)-1) - header_size) / sizeof(FILEDESCRIPTORW))
		return FALSE;

	descriptors_size = header_size + (SIZE_T)count * sizeof(FILEDESCRIPTORW);
	return size >= descriptors_size;
}

static BOOL wf_cliprdr_file_group_descriptor_response_size(size_t count, size_t *out)
{
	size_t header_size = offsetof(FILEGROUPDESCRIPTORW, fgd);

	if (!out)
		return FALSE;

	if (count > WF_CLIPRDR_MAX_LOCAL_FILES)
		return FALSE;

	*out = header_size + count * sizeof(FILEDESCRIPTORW);
	return TRUE;
}

/**
 * Clipboard Formats
 */
#define CB_FORMAT_HTML 0xD010
#define CB_FORMAT_PNG 0xD011
#define CB_FORMAT_JPEG 0xD012
#define CB_FORMAT_GIF 0xD013
#define CB_FORMAT_TEXTURILIST 0xD014
#define CB_FORMAT_GNOMECOPIEDFILES 0xD015
#define CB_FORMAT_MATECOPIEDFILES 0xD016

/* CLIPRDR_HEADER.msgType */
#define CB_MONITOR_READY 0x0001
#define CB_FORMAT_LIST 0x0002
#define CB_FORMAT_LIST_RESPONSE 0x0003
#define CB_FORMAT_DATA_REQUEST 0x0004
#define CB_FORMAT_DATA_RESPONSE 0x0005
#define CB_TEMP_DIRECTORY 0x0006
#define CB_CLIP_CAPS 0x0007
#define CB_FILECONTENTS_REQUEST 0x0008
#define CB_FILECONTENTS_RESPONSE 0x0009
#define CB_LOCK_CLIPDATA 0x000A
#define CB_UNLOCK_CLIPDATA 0x000B

/* CLIPRDR_HEADER.msgFlags */
#define CB_RESPONSE_OK 0x0001
#define CB_RESPONSE_FAIL 0x0002
#define CB_ASCII_NAMES 0x0004

/* CLIPRDR_CAPS_SET.capabilitySetType */
#define CB_CAPSTYPE_GENERAL 0x0001

/* CLIPRDR_GENERAL_CAPABILITY.lengthCapability */
#define CB_CAPSTYPE_GENERAL_LEN 12

/* CLIPRDR_GENERAL_CAPABILITY.version */
#define CB_CAPS_VERSION_1 0x00000001
#define CB_CAPS_VERSION_2 0x00000002

/* CLIPRDR_GENERAL_CAPABILITY.generalFlags */
#define CB_USE_LONG_FORMAT_NAMES 0x00000002
#define CB_STREAM_FILECLIP_ENABLED 0x00000004
#define CB_FILECLIP_NO_FILE_PATHS 0x00000008
#define CB_CAN_LOCK_CLIPDATA 0x00000010
#define CB_HUGE_FILE_SUPPORT_ENABLED 0x00000020

/* File Contents Request Flags */
#define FILECONTENTS_SIZE 0x00000001
#define FILECONTENTS_RANGE 0x00000002

/* Special Clipboard Response Formats */

struct _CLIPRDR_MFPICT
{
	UINT32 mappingMode;
	UINT32 xExt;
	UINT32 yExt;
	UINT32 metaFileSize;
	BYTE *metaFileData;
};
typedef struct _CLIPRDR_MFPICT CLIPRDR_MFPICT;

struct _FORMAT_IDS
{
	UINT32 connID;
	UINT32 size;
	UINT32 *formats;
};
typedef struct _FORMAT_IDS FORMAT_IDS;

/* File Contents Request Flags */
#define FILECONTENTS_SIZE 0x00000001
#define FILECONTENTS_RANGE 0x00000002

#define CHANNEL_RC_OK 0
#define CHANNEL_RC_ALREADY_INITIALIZED 1
#define CHANNEL_RC_NOT_INITIALIZED 2
#define CHANNEL_RC_ALREADY_CONNECTED 3
#define CHANNEL_RC_NOT_CONNECTED 4
#define CHANNEL_RC_TOO_MANY_CHANNELS 5
#define CHANNEL_RC_BAD_CHANNEL 6
#define CHANNEL_RC_BAD_CHANNEL_HANDLE 7
#define CHANNEL_RC_NO_BUFFER 8
#define CHANNEL_RC_BAD_INIT_HANDLE 9
#define CHANNEL_RC_NOT_OPEN 10
#define CHANNEL_RC_BAD_PROC 11
#define CHANNEL_RC_NO_MEMORY 12
#define CHANNEL_RC_UNKNOWN_CHANNEL_NAME 13
#define CHANNEL_RC_ALREADY_OPEN 14
#define CHANNEL_RC_NOT_IN_VIRTUALCHANNELENTRY 15
#define CHANNEL_RC_NULL_DATA 16
#define CHANNEL_RC_ZERO_LENGTH 17
#define CHANNEL_RC_INVALID_INSTANCE 18
#define CHANNEL_RC_UNSUPPORTED_VERSION 19
#define CHANNEL_RC_INITIALIZATION_ERROR 20

#define TAG "windows"

#ifdef WITH_DEBUG_CLIPRDR
#define DEBUG_CLIPRDR(fmt, ...)                                                                  \
	fprintf(stderr, "DEBUG %s[%d] %s() " fmt "\n", __FILE__, __LINE__, __func__, ##__VA_ARGS__); \
	fflush(stderr)
#else
#define DEBUG_CLIPRDR(fmt, ...) \
	do                          \
	{                           \
	} while (0)
#endif

typedef BOOL(WINAPI *fnAddClipboardFormatListener)(HWND hwnd);
typedef BOOL(WINAPI *fnRemoveClipboardFormatListener)(HWND hwnd);
typedef BOOL(WINAPI *fnGetUpdatedClipboardFormats)(PUINT lpuiFormats, UINT cFormats,
												   PUINT pcFormatsOut);

struct format_mapping
{
	UINT32 remote_format_id;
	UINT32 local_format_id;
	WCHAR *name;
};
typedef struct format_mapping formatMapping;

struct _CliprdrEnumFORMATETC
{
	IEnumFORMATETC iEnumFORMATETC;

	LONG m_lRefCount;
	LONG m_nIndex;
	LONG m_nNumFormats;
	FORMATETC *m_pFormatEtc;
};
typedef struct _CliprdrEnumFORMATETC CliprdrEnumFORMATETC;

struct _CliprdrStream
{
	IStream iStream;

	LONG m_lRefCount;
	ULONG m_lIndex;
	ULARGE_INTEGER m_lSize;
	ULARGE_INTEGER m_lOffset;
	FILEDESCRIPTORW m_Dsc;
	void *m_pData;
	UINT32 m_connID;
	/* The question to which its list was the answer. */
	UINT32 m_list;
	/* The shell pastes it, so what is missing is told, and it can be skipped. */
	BOOL m_isPasted;
	/* The beginning of the file, until it is read. */
	BYTE *m_pFirst;
	UINT32 m_firstSize;
	BOOL m_isRead;
	/* A CLIPRDR_PIECE, and nothing more is asked for after a failure. */
	int m_failure;
	BOOL m_isTold;
};
typedef struct _CliprdrStream CliprdrStream;

/* The interface by which the shell pastes in a thread of its own: IDataObjectAsyncCapability, formerly IAsyncOperation. Its window
 * stays usable meanwhile, it skips a file for which there is no medium, and it says when it has finished. */
struct _CliprdrPaste;
typedef struct
{
	HRESULT(STDMETHODCALLTYPE *QueryInterface)(struct _CliprdrPaste *This, REFIID riid, void **ppvObject);
	ULONG(STDMETHODCALLTYPE *AddRef)(struct _CliprdrPaste *This);
	ULONG(STDMETHODCALLTYPE *Release)(struct _CliprdrPaste *This);
	HRESULT(STDMETHODCALLTYPE *SetAsyncMode)(struct _CliprdrPaste *This, BOOL isAsync);
	HRESULT(STDMETHODCALLTYPE *GetAsyncMode)(struct _CliprdrPaste *This, BOOL *isAsync);
	HRESULT(STDMETHODCALLTYPE *StartOperation)(struct _CliprdrPaste *This, IBindCtx *reserved);
	HRESULT(STDMETHODCALLTYPE *InOperation)(struct _CliprdrPaste *This, BOOL *isPasting);
	HRESULT(STDMETHODCALLTYPE *EndOperation)(struct _CliprdrPaste *This, HRESULT result, IBindCtx *reserved, DWORD effects);
} CliprdrPasteVtbl;
struct _CliprdrPaste
{
	const CliprdrPasteVtbl *lpVtbl;
};
typedef struct _CliprdrPaste CliprdrPaste;
static const IID IID_CliprdrPaste = {0x3d8b0590, 0xf691, 0x11d2, {0x8e, 0xa9, 0x00, 0x60, 0x97, 0xdf, 0x5b, 0xd4}};

struct _CliprdrDataObject
{
	IDataObject iDataObject;

	LONG m_lRefCount;
	FORMATETC *m_pFormatEtc;
	STGMEDIUM *m_pStgMedium;
	ULONG m_nNumFormats;
	ULONG m_nStreams;
	IStream **m_pStream;
	void *m_pData;
	DWORD m_processID;
	UINT32 m_connID;
	/* The question to which the present list was the answer. */
	UINT32 m_list;
	CliprdrPaste iPaste;
	/* How many pastes of the shell go on. All of them name a file by its place in one list, which stays as it is meanwhile. */
	LONG m_nPastes;
	BOOL m_keepsList;
};
typedef struct _CliprdrDataObject CliprdrDataObject;

/* The local files whose names one connection was sent. A contents request carries only an index
 * into this list, so each connection owns its own and nothing else can change what an index means. */
struct wf_file_list
{
	UINT32 connID;
	size_t nFiles;
	size_t file_array_size;
	WCHAR **file_names;
	FILEDESCRIPTORW **fileDescriptor;
	struct wf_file_list *next;
};
typedef struct wf_file_list wfFileList;

struct wf_clipboard
{
	// wfContext* wfc;
	// rdpChannels* channels;
	CliprdrClientContext *context;

	BOOL sync;
	UINT32 capabilities;

	// This flag is not really needed,
	// but we can use it to double confirm that files can only be pasted after `Ctrl+C`.
	// Not sure `is_file_descriptor_from_remote()` is engough to check all cases on all Windows.
	BOOL copied;

	size_t map_size;
	size_t map_capacity;
	formatMapping *format_mappings;

	UINT32 requestedFormatId;

	HWND hwnd;
	HANDLE hmem;
	SIZE_T hmem_data_len;
	HANDLE thread;
	HANDLE formatDataRespEvent;
	BOOL formatDataRespReceived;

	/* Guards the two pending requests and the buffers their answers fill. A buffer belongs to the
	 * peer's answer only while its request is pending, and to the clipboard thread otherwise. */
	SRWLOCK response_lock;
	BOOL format_data_pending;
	UINT32 format_data_conn_id;
	BOOL file_contents_pending;
	UINT32 file_contents_conn_id;
	UINT32 file_contents_stream_id;

	/* The remote files we offer. Only the clipboard thread may touch this. */
	LPDATAOBJECT data_obj;
	/* Files that wait for the clipboard, which could not be opened, and what Windows had counted then. */
	LPDATAOBJECT unset_obj;
	DWORD unset_number;
	DWORD thread_id;
	/* Set by the clipboard thread once hwnd is valid, or will never be. */
	HANDLE window_event;
	/* Set once, by wf_cliprdr_uninit. Unlike IsStopped, no new request clears it. */
	volatile BOOL closing;

	ULONG req_fsize;
	char *req_fdata;
	HANDLE req_fevent;
	BOOL req_f_received;
	/* The answer was that it is not possible. */
	BOOL req_f_refused;
	/* The last piece was refused, and the list was still in force. */
	BOOL only_files_fail;
	/* The shell has let go of the last file without reading it, because the user keeps his older one. */
	BOOL was_left;

	wfFileList *file_lists;

	BOOL legacyApi;
	HMODULE hUser32;
	HWND hWndNextViewer;
	fnAddClipboardFormatListener AddClipboardFormatListener;
	fnRemoveClipboardFormatListener RemoveClipboardFormatListener;
	fnGetUpdatedClipboardFormats GetUpdatedClipboardFormats;
};
typedef struct wf_clipboard wfClipboard;

static void wf_cliprdr_clear_hmem_response(wfClipboard *clipboard)
{
	if (!clipboard)
		return;

	if (clipboard->hmem)
		GlobalFree(clipboard->hmem);

	clipboard->hmem = NULL;
	clipboard->hmem_data_len = 0;
}

static void wf_cliprdr_forget_hmem_response(wfClipboard *clipboard)
{
	if (!clipboard)
		return;

	clipboard->hmem = NULL;
	clipboard->hmem_data_len = 0;
}

static void wf_cliprdr_clear_file_response(wfClipboard *clipboard)
{
	if (!clipboard)
		return;

	if (clipboard->req_fdata)
		free(clipboard->req_fdata);

	clipboard->req_fdata = NULL;
	clipboard->req_fsize = 0;
}

#define WM_CLIPRDR_MESSAGE (WM_USER + 156)
#define OLE_SETCLIPBOARD 1
#define DELAYED_RENDERING 2
#define OLE_EMPTYCLIPBOARD 3
#define OLE_ANNOUNCEFILES 4
#define OLE_FORGET_UNSET 5

/* The timer that tries again to offer files that the clipboard could not take, and how often. Somebody who
 * unlocks a computer pastes right after. */
#define UNSET_FILES_TIMER 1
#define UNSET_FILES_RETRY_MILLIS 250

BOOL wf_cliprdr_init(wfClipboard *clipboard, CliprdrClientContext *cliprdr);
BOOL wf_cliprdr_uninit(wfClipboard *clipboard, CliprdrClientContext *cliprdr);
BOOL wf_do_empty_cliprdr(wfClipboard *clipboard);
BOOL announce_cliprdr_files(CliprdrClientContext *context, UINT32 connID);

static BOOL wf_create_file_obj(UINT32 *connID, wfClipboard *clipboard, IDataObject **ppDataObject);
static void wf_destroy_file_obj(IDataObject *instance);
static void wf_forget_unset_files(wfClipboard *clipboard);
static void wf_offer_files(wfClipboard *clipboard, IDataObject *offer);
static UINT32 get_remote_format_id(wfClipboard *clipboard, UINT32 local_format);
static UINT cliprdr_send_data_request(UINT32 connID, wfClipboard *clipboard, UINT32 format);
static UINT cliprdr_send_lock(wfClipboard *clipboard);
static UINT cliprdr_send_unlock(wfClipboard *clipboard);
static UINT cliprdr_send_request_filecontents(wfClipboard *clipboard, UINT32 connID, const void *streamid,
											  ULONG index, UINT32 flag, DWORD positionhigh,
											  DWORD positionlow, ULONG request);

static BOOL is_file_descriptor_from_remote();
static BOOL is_set_by_instance(wfClipboard *clipboard);

static void CliprdrDataObject_Delete(CliprdrDataObject *instance);

static CliprdrEnumFORMATETC *CliprdrEnumFORMATETC_New(ULONG nFormats, FORMATETC *pFormatEtc);
static void CliprdrEnumFORMATETC_Delete(CliprdrEnumFORMATETC *instance);

static void CliprdrStream_Delete(CliprdrStream *instance);

static BOOL try_open_clipboard(HWND hwnd)
{
	size_t x;
	for (x = 0; x < 10; x++)
	{
		if (OpenClipboard(hwnd))
			return TRUE;
		Sleep(10);
	}
	return FALSE;
}

/**
 * IStream
 */

static HRESULT STDMETHODCALLTYPE CliprdrStream_QueryInterface(IStream *This, REFIID riid,
															  void **ppvObject)
{
	if (ppvObject == NULL)
		return E_INVALIDARG;

	if (IsEqualIID(riid, &IID_IStream) || IsEqualIID(riid, &IID_IUnknown))
	{
		IStream_AddRef(This);
		*ppvObject = This;
		return S_OK;
	}
	else
	{
		*ppvObject = 0;
		return E_NOINTERFACE;
	}
}

static ULONG STDMETHODCALLTYPE CliprdrStream_AddRef(IStream *This)
{
	CliprdrStream *instance = (CliprdrStream *)This;

	if (!instance)
		return 0;

	return InterlockedIncrement(&instance->m_lRefCount);
}

static ULONG STDMETHODCALLTYPE CliprdrStream_Release(IStream *This)
{
	LONG count;
	CliprdrStream *instance = (CliprdrStream *)This;

	if (!instance)
		return 0;

	count = InterlockedDecrement(&instance->m_lRefCount);

	if (count == 0)
	{
		CliprdrStream_Delete(instance);
		return 0;
	}
	else
	{
		return count;
	}
}

/* This file alone cannot be read, or the whole list is no longer in force: nobody answers, or not what was asked. */
#define CLIPRDR_PIECE_HERE 0
#define CLIPRDR_PIECE_REFUSED 1
#define CLIPRDR_PIECE_LIST_GONE 2

/* The shell asks for the content before it touches an older file with the same name. If the user keeps many of those, only the
 * second amount of a larger file comes for nothing. Small ones are asked for ahead, as a whole (SMALL in read_ahead.rs). */
#define CLIPRDR_FIRST_PIECE_BYTES (1024 * 1024)
#define CLIPRDR_FIRST_PIECE_AFTER_LEFT_BYTES (4 * 1024)
#define CLIPRDR_SMALL_FILE_BYTES (128 * 1024)

/* The other computer names the size from its list, without opening the file. */
static BOOL cliprdr_list_answers(wfClipboard *clipboard, CliprdrStream *instance)
{
	BOOL is_listed = cliprdr_send_request_filecontents(clipboard, instance->m_connID, (void *)instance, instance->m_lIndex,
													   FILECONTENTS_SIZE, 0, 0, sizeof(LONGLONG)) == ERROR_SUCCESS &&
					 clipboard->req_fsize == sizeof(LONGLONG);

	wf_cliprdr_clear_file_response(clipboard);
	return is_listed;
}

static int cliprdr_stream_fetch_piece(CliprdrStream *instance, unsigned long long offset, UINT32 length, void *room, UINT32 *taken)
{
	wfClipboard *clipboard = (wfClipboard *)instance->m_pData;
	ULARGE_INTEGER position;
	int result = CLIPRDR_PIECE_LIST_GONE;
	const ULONGLONG begun = GetTickCount64();

	*taken = 0;
	if (!cliprdr_list_is_in_force(instance->m_connID, instance->m_list))
		return result;

	position.QuadPart = offset;
	if (cliprdr_send_request_filecontents(clipboard, instance->m_connID, (void *)instance, instance->m_lIndex,
										  FILECONTENTS_RANGE, position.HighPart, position.LowPart, length) == ERROR_SUCCESS)
	{
		*taken = clipboard->req_fsize;
		if (cliprdr_take_range(clipboard->req_fdata, *taken, room, length, instance->m_lSize.QuadPart - offset) &&
			cliprdr_piece_came_in_time(instance->m_connID, *taken, GetTickCount64() - begun))
			result = CLIPRDR_PIECE_HERE;
		clipboard->only_files_fail = FALSE;
	}
	else if (clipboard->req_f_refused)
	{
		/* Once is enough for many such files in a row. */
		if (clipboard->only_files_fail || cliprdr_list_answers(clipboard, instance))
			result = CLIPRDR_PIECE_REFUSED;
		clipboard->only_files_fail = result == CLIPRDR_PIECE_REFUSED;
	}
	wf_cliprdr_clear_file_response(clipboard);
	/* All that follow fail at once then, and not after half a minute each. */
	if (result == CLIPRDR_PIECE_LIST_GONE)
		cliprdr_list_is_gone(instance->m_connID, instance->m_list);
	return result;
}

static void cliprdr_stream_forget_first(CliprdrStream *instance)
{
	free(instance->m_pFirst);
	instance->m_pFirst = NULL;
	instance->m_firstSize = 0;
}

static void cliprdr_stream_tell(CliprdrStream *instance, int why)
{
	if (!instance->m_isPasted || instance->m_isTold)
		return;
	instance->m_isTold = TRUE;
	cliprdr_file_is_missing(instance->m_connID, instance->m_Dsc.cFileName,
							sizeof(instance->m_Dsc.cFileName) / sizeof(instance->m_Dsc.cFileName[0]), why);
}

/* The shell is about to paste this file. False: it cannot, and an older file with this name should stay. */
static BOOL cliprdr_stream_begins(CliprdrStream *instance)
{
	wfClipboard *clipboard = (wfClipboard *)instance->m_pData;
	ULARGE_INTEGER size = instance->m_lSize;
	UINT32 length = clipboard->was_left && size.QuadPart > CLIPRDR_SMALL_FILE_BYTES ? CLIPRDR_FIRST_PIECE_AFTER_LEFT_BYTES
																				   : CLIPRDR_FIRST_PIECE_BYTES;

	if (size.QuadPart < length)
		length = size.LowPart;
	instance->m_isPasted = TRUE;
	if (length == 0 ||
		((instance->m_Dsc.dwFlags & FD_ATTRIBUTES) && (instance->m_Dsc.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY)))
		return TRUE;

	instance->m_pFirst = (BYTE *)malloc(length);
	if (!instance->m_pFirst)
		return TRUE;
	instance->m_failure = cliprdr_stream_fetch_piece(instance, 0, length, instance->m_pFirst, &instance->m_firstSize);
	if (instance->m_failure == CLIPRDR_PIECE_HERE)
		return TRUE;
	cliprdr_stream_forget_first(instance);
	cliprdr_stream_tell(instance, instance->m_failure == CLIPRDR_PIECE_REFUSED ? CLIPRDR_FILE_UNREADABLE : CLIPRDR_FILE_NOT_OFFERED);
	return FALSE;
}

static int cliprdr_stream_read_piece(void *paste, unsigned long long offset, UINT32 length, void *room, UINT32 *taken)
{
	CliprdrStream *instance = (CliprdrStream *)paste;

	instance->m_isRead = TRUE;
	if (instance->m_pFirst && offset < instance->m_firstSize)
	{
		*taken = min(length, instance->m_firstSize - (UINT32)offset);
		CopyMemory(room, instance->m_pFirst + offset, *taken);
		/* Whoever reads it once more gets it from the other computer. */
		if (offset + *taken == instance->m_firstSize)
			cliprdr_stream_forget_first(instance);
		return TRUE;
	}
	if (instance->m_failure == CLIPRDR_PIECE_HERE)
	{
		instance->m_failure = cliprdr_stream_fetch_piece(instance, offset, length, room, taken);
		if (instance->m_failure == CLIPRDR_PIECE_REFUSED && instance->m_isPasted)
		{
			/* An older file with its name is gone already, and somebody may have locked this one only for a moment. */
			Sleep(1000);
			instance->m_failure = cliprdr_stream_fetch_piece(instance, offset, length, room, taken);
		}
	}
	return instance->m_failure == CLIPRDR_PIECE_HERE;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_Read(IStream *This, void *pv, ULONG cb,
													ULONG *pcbRead)
{
	UINT32 received = 0;
	CliprdrStream *instance = (CliprdrStream *)This;
	wfClipboard *clipboard = NULL;

	if (!pv || !pcbRead || !instance)
		return E_INVALIDARG;

	clipboard = (wfClipboard *)instance->m_pData;
	*pcbRead = 0;
	if (!clipboard)
		return E_INVALIDARG;

	if (cb == 0)
		return S_OK;

	if (instance->m_lOffset.QuadPart >= instance->m_lSize.QuadPart)
		return S_FALSE;

	/* Many programs take a short read for the end of the file. So only the end is short. */
	if (!cliprdr_read_pieces(instance, cliprdr_stream_read_piece, instance->m_lOffset.QuadPart,
							 instance->m_lSize.QuadPart - instance->m_lOffset.QuadPart, pv, cb, &received))
	{
		if (instance->m_failure == CLIPRDR_PIECE_HERE)
		{
			/* It comes too slowly to be honest. */
			instance->m_failure = CLIPRDR_PIECE_LIST_GONE;
			cliprdr_list_is_gone(instance->m_connID, instance->m_list);
		}
		if (!instance->m_isPasted)
			return instance->m_failure == CLIPRDR_PIECE_REFUSED ? STG_E_ACCESSDENIED : E_FAIL;
		/* At this error, the shell removes what it has of the file and goes on with the next one. At any other, it gives up all
		 * that would come after it, and does not say which file it was. */
		cliprdr_stream_tell(instance, CLIPRDR_FILE_BROKEN_OFF);
		return HRESULT_FROM_WIN32(ERROR_CANCELLED);
	}

	/* The program that pastes takes this for the whole file. */
	if (received < cb && received < instance->m_lSize.QuadPart - instance->m_lOffset.QuadPart)
		cliprdr_stream_tell(instance, CLIPRDR_FILE_SHORTER);

	*pcbRead = received;
	instance->m_lOffset.QuadPart += received;

	if (received < cb)
		return S_FALSE;

	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_Write(IStream *This, const void *pv, ULONG cb,
													 ULONG *pcbWritten)
{
	(void)This;
	(void)pv;
	(void)cb;
	(void)pcbWritten;
	return STG_E_ACCESSDENIED;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_Seek(IStream *This, LARGE_INTEGER dlibMove,
													DWORD dwOrigin, ULARGE_INTEGER *plibNewPosition)
{
	ULONGLONG newoffset;
	CliprdrStream *instance = (CliprdrStream *)This;

	if (!instance)
		return E_INVALIDARG;

	newoffset = instance->m_lOffset.QuadPart;

	switch (dwOrigin)
	{
	case STREAM_SEEK_SET:
		newoffset = dlibMove.QuadPart;
		break;

	case STREAM_SEEK_CUR:
		newoffset += dlibMove.QuadPart;
		break;

	case STREAM_SEEK_END:
		newoffset = instance->m_lSize.QuadPart + dlibMove.QuadPart;
		break;

	default:
		return E_INVALIDARG;
	}

	if (newoffset < 0 || newoffset >= instance->m_lSize.QuadPart)
		return E_FAIL;

	instance->m_lOffset.QuadPart = newoffset;

	if (plibNewPosition)
		plibNewPosition->QuadPart = instance->m_lOffset.QuadPart;

	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_SetSize(IStream *This, ULARGE_INTEGER libNewSize)
{
	(void)This;
	(void)libNewSize;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_CopyTo(IStream *This, IStream *pstm,
													  ULARGE_INTEGER cb, ULARGE_INTEGER *pcbRead,
													  ULARGE_INTEGER *pcbWritten)
{
	(void)This;
	(void)pstm;
	(void)cb;
	(void)pcbRead;
	(void)pcbWritten;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_Commit(IStream *This, DWORD grfCommitFlags)
{
	(void)This;
	(void)grfCommitFlags;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_Revert(IStream *This)
{
	(void)This;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_LockRegion(IStream *This, ULARGE_INTEGER libOffset,
														  ULARGE_INTEGER cb, DWORD dwLockType)
{
	(void)This;
	(void)libOffset;
	(void)cb;
	(void)dwLockType;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_UnlockRegion(IStream *This, ULARGE_INTEGER libOffset,
															ULARGE_INTEGER cb, DWORD dwLockType)
{
	(void)This;
	(void)libOffset;
	(void)cb;
	(void)dwLockType;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_Stat(IStream *This, STATSTG *pstatstg,
													DWORD grfStatFlag)
{
	CliprdrStream *instance = (CliprdrStream *)This;

	if (!instance)
		return E_INVALIDARG;

	if (pstatstg == NULL)
		return STG_E_INVALIDPOINTER;

	ZeroMemory(pstatstg, sizeof(STATSTG));

	switch (grfStatFlag)
	{
	case STATFLAG_DEFAULT:
		return STG_E_INSUFFICIENTMEMORY;

	case STATFLAG_NONAME:
		pstatstg->cbSize.QuadPart = instance->m_lSize.QuadPart;
		pstatstg->grfLocksSupported = LOCK_EXCLUSIVE;
		pstatstg->grfMode = GENERIC_READ;
		pstatstg->grfStateBits = 0;
		pstatstg->type = STGTY_STREAM;
		break;

	case STATFLAG_NOOPEN:
		return STG_E_INVALIDFLAG;

	default:
		return STG_E_INVALIDFLAG;
	}

	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrStream_Clone(IStream *This, IStream **ppstm)
{
	(void)This;
	(void)ppstm;
	return E_NOTIMPL;
}

static CliprdrStream *CliprdrStream_New(UINT32 connID, UINT32 list, ULONG index, void *pData, const FILEDESCRIPTORW *dsc)
{
	IStream *iStream = NULL;
	BOOL success = FALSE;
	CliprdrStream *instance = NULL;

	if (!(pData && dsc))
	{
		return NULL;
	}

	instance = (CliprdrStream *)calloc(1, sizeof(CliprdrStream));

	if (instance)
	{
		instance->m_Dsc = *dsc;
		iStream = &instance->iStream;
		iStream->lpVtbl = (IStreamVtbl *)calloc(1, sizeof(IStreamVtbl));

		if (iStream->lpVtbl)
		{
			iStream->lpVtbl->QueryInterface = CliprdrStream_QueryInterface;
			iStream->lpVtbl->AddRef = CliprdrStream_AddRef;
			iStream->lpVtbl->Release = CliprdrStream_Release;
			iStream->lpVtbl->Read = CliprdrStream_Read;
			iStream->lpVtbl->Write = CliprdrStream_Write;
			iStream->lpVtbl->Seek = CliprdrStream_Seek;
			iStream->lpVtbl->SetSize = CliprdrStream_SetSize;
			iStream->lpVtbl->CopyTo = CliprdrStream_CopyTo;
			iStream->lpVtbl->Commit = CliprdrStream_Commit;
			iStream->lpVtbl->Revert = CliprdrStream_Revert;
			iStream->lpVtbl->LockRegion = CliprdrStream_LockRegion;
			iStream->lpVtbl->UnlockRegion = CliprdrStream_UnlockRegion;
			iStream->lpVtbl->Stat = CliprdrStream_Stat;
			iStream->lpVtbl->Clone = CliprdrStream_Clone;
			instance->m_lRefCount = 1;
			instance->m_lIndex = index;
			instance->m_pData = pData;
			instance->m_lOffset.QuadPart = 0;
			instance->m_connID = connID;
			instance->m_list = list;

			/* Windows computers have always written the size without its flag, for the sake of older ones. To ask for each file would
			 * take as many ways there and back before a paste begins. */
			instance->m_lSize.QuadPart = ((UINT64)instance->m_Dsc.nFileSizeHigh << 32) | instance->m_Dsc.nFileSizeLow;
			success = TRUE;
		}
	}

	if (!success)
	{
		CliprdrStream_Delete(instance);
		instance = NULL;
	}

	return instance;
}

/* The content of the same file for one more reader, with a position of its own. The first one of a list is only the pattern. */
static CliprdrStream *CliprdrStream_Copy(const CliprdrStream *pattern)
{
	CliprdrStream *instance = (CliprdrStream *)calloc(1, sizeof(CliprdrStream));

	if (!instance)
		return NULL;
	instance->iStream.lpVtbl = (IStreamVtbl *)malloc(sizeof(IStreamVtbl));
	if (!instance->iStream.lpVtbl)
	{
		free(instance);
		return NULL;
	}
	*instance->iStream.lpVtbl = *pattern->iStream.lpVtbl;
	instance->m_lRefCount = 1;
	instance->m_lIndex = pattern->m_lIndex;
	instance->m_lSize = pattern->m_lSize;
	instance->m_Dsc = pattern->m_Dsc;
	instance->m_pData = pattern->m_pData;
	instance->m_connID = pattern->m_connID;
	instance->m_list = pattern->m_list;
	return instance;
}

void CliprdrStream_Delete(CliprdrStream *instance)
{
	if (instance)
	{
		if (instance->m_isPasted && instance->m_firstSize + instance->m_isRead > 0)
			((wfClipboard *)instance->m_pData)->was_left = !instance->m_isRead;
		free(instance->iStream.lpVtbl);
		instance->iStream.lpVtbl = NULL;
		cliprdr_stream_forget_first(instance);
		free(instance);
	}
}

static void wf_cliprdr_release_streams(IStream **streams, ULONG count)
{
	ULONG i;

	if (!streams)
		return;

	for (i = 0; i < count; i++)
	{
		if (streams[i])
			CliprdrStream_Release(streams[i]);
	}

	free(streams);
}

static void wf_cliprdr_reset_streams(CliprdrDataObject *instance)
{
	if (!instance)
		return;

	wf_cliprdr_release_streams(instance->m_pStream, instance->m_nStreams);
	instance->m_pStream = NULL;
	instance->m_nStreams = 0;
}

/* Only call after clipboard->hmem has been locked by GlobalLock. */
static HRESULT wf_cliprdr_fail_locked_file_descriptor_data(wfClipboard *clipboard,
															STGMEDIUM *medium,
															CliprdrDataObject *instance,
															IStream **streams,
															ULONG stream_count,
															HRESULT error)
{
	GlobalUnlock(clipboard->hmem);
	GlobalFree(clipboard->hmem);
	clipboard->hmem = NULL;
	clipboard->hmem_data_len = 0;
	medium->hGlobal = NULL;
	wf_cliprdr_release_streams(streams, stream_count);
	wf_cliprdr_reset_streams(instance);
	return error;
}

/**
 * IDataObject
 */

static LONG cliprdr_lookup_format(CliprdrDataObject *instance, FORMATETC *pFormatEtc)
{
	ULONG i;

	if (!instance || !pFormatEtc)
		return -1;

	for (i = 0; i < instance->m_nNumFormats; i++)
	{
		if ((pFormatEtc->tymed & instance->m_pFormatEtc[i].tymed) &&
			pFormatEtc->cfFormat == instance->m_pFormatEtc[i].cfFormat &&
			pFormatEtc->dwAspect & instance->m_pFormatEtc[i].dwAspect)
		{
			return (LONG)i;
		}
	}

	return -1;
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_QueryInterface(IDataObject *This, REFIID riid,
																  void **ppvObject)
{
	(void)This;

	if (!ppvObject)
		return E_INVALIDARG;

	if (IsEqualIID(riid, &IID_IDataObject) || IsEqualIID(riid, &IID_IUnknown))
	{
		IDataObject_AddRef(This);
		*ppvObject = This;
		return S_OK;
	}
	else if (IsEqualIID(riid, &IID_CliprdrPaste))
	{
		IDataObject_AddRef(This);
		*ppvObject = &((CliprdrDataObject *)This)->iPaste;
		return S_OK;
	}
	else
	{
		*ppvObject = 0;
		return E_NOINTERFACE;
	}
}

static ULONG STDMETHODCALLTYPE CliprdrDataObject_AddRef(IDataObject *This)
{
	CliprdrDataObject *instance = (CliprdrDataObject *)This;

	if (!instance)
		return E_INVALIDARG;

	return InterlockedIncrement(&instance->m_lRefCount);
}

static ULONG STDMETHODCALLTYPE CliprdrDataObject_Release(IDataObject *This)
{
	LONG count;
	CliprdrDataObject *instance = (CliprdrDataObject *)This;

	if (!instance)
		return E_INVALIDARG;

	count = InterlockedDecrement(&instance->m_lRefCount);

	if (count == 0)
	{
		CliprdrDataObject_Delete(instance);
		return 0;
	}
	else
		return count;
}

static CliprdrDataObject *cliprdr_object_of(CliprdrPaste *This)
{
	return CONTAINING_RECORD(This, CliprdrDataObject, iPaste);
}

static HRESULT STDMETHODCALLTYPE CliprdrPaste_QueryInterface(CliprdrPaste *This, REFIID riid, void **ppvObject)
{
	return CliprdrDataObject_QueryInterface(&cliprdr_object_of(This)->iDataObject, riid, ppvObject);
}

static ULONG STDMETHODCALLTYPE CliprdrPaste_AddRef(CliprdrPaste *This)
{
	return CliprdrDataObject_AddRef(&cliprdr_object_of(This)->iDataObject);
}

static ULONG STDMETHODCALLTYPE CliprdrPaste_Release(CliprdrPaste *This)
{
	return CliprdrDataObject_Release(&cliprdr_object_of(This)->iDataObject);
}

static HRESULT STDMETHODCALLTYPE CliprdrPaste_SetAsyncMode(CliprdrPaste *This, BOOL isAsync)
{
	(void)This;
	(void)isAsync;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrPaste_GetAsyncMode(CliprdrPaste *This, BOOL *isAsync)
{
	(void)This;
	if (!isAsync)
		return E_INVALIDARG;
	*isAsync = TRUE;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrPaste_StartOperation(CliprdrPaste *This, IBindCtx *reserved)
{
	CliprdrDataObject *instance = cliprdr_object_of(This);

	(void)reserved;
	/* The first one asks for the list as it is now. */
	if (InterlockedIncrement(&instance->m_nPastes) == 1)
		instance->m_keepsList = FALSE;
	cliprdr_paste_begins(instance->m_connID);
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrPaste_InOperation(CliprdrPaste *This, BOOL *isPasting)
{
	if (!isPasting)
		return E_INVALIDARG;
	*isPasting = cliprdr_object_of(This)->m_nPastes > 0;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrPaste_EndOperation(CliprdrPaste *This, HRESULT result, IBindCtx *reserved, DWORD effects)
{
	CliprdrDataObject *instance = cliprdr_object_of(This);

	(void)result;
	(void)reserved;
	(void)effects;
	if (instance->m_nPastes <= 0)
		return E_UNEXPECTED;
	InterlockedDecrement(&instance->m_nPastes);
	cliprdr_paste_ends(instance->m_connID);
	return S_OK;
}

static const CliprdrPasteVtbl cliprdr_paste_vtbl = {
	CliprdrPaste_QueryInterface, CliprdrPaste_AddRef,		  CliprdrPaste_Release,		CliprdrPaste_SetAsyncMode,
	CliprdrPaste_GetAsyncMode,	 CliprdrPaste_StartOperation, CliprdrPaste_InOperation, CliprdrPaste_EndOperation};

/* The content of one file for the shell. What the Explorer of Windows 11 (build 26100) does if a file cannot be had, as seen with a
 * data object that gives one of these answers for one file of many:
 *
 *   GetData: S_OK with TYMED_NULL       it goes on with the others, and an older file with this name stays
 *   GetData: S_FALSE with TYMED_NULL    the same with IDataObjectAsyncCapability; without it, the paste stops
 *   GetData: an error (seven tried)     the paste stops without a word
 *   GetData: TYMED_ISTREAM and NULL     the Explorer crashes
 *   Read: ERROR_CANCELLED               it removes what it has of the file and goes on. An older file is lost, because it is
 *                                       emptied after GetData, before the first Seek
 *   Read: 0x80270022                    the paste stops without a word
 *   Read: another error (five tried)    the paste stops with a message that does not name the file
 *
 * EndOperation comes after the first two and after ERROR_CANCELLED. With the errors that was not looked at. */
static HRESULT cliprdr_paste_file(CliprdrDataObject *instance, LONG index, STGMEDIUM *pMedium)
{
	CliprdrStream *stream;

	pMedium->tymed = TYMED_NULL;
	pMedium->pstm = NULL;
	pMedium->pUnkForRelease = NULL;
	if (index < 0 || (ULONG)index >= instance->m_nStreams)
	{
		/* The list is lost, and with it the name. */
		cliprdr_file_is_missing(instance->m_connID, L"?", 1, CLIPRDR_FILE_NOT_OFFERED);
		return S_OK;
	}

	instance->m_keepsList = TRUE;
	stream = CliprdrStream_Copy((CliprdrStream *)instance->m_pStream[index]);
	if (!stream)
		return E_OUTOFMEMORY;
	if (cliprdr_stream_begins(stream))
	{
		pMedium->tymed = TYMED_ISTREAM;
		pMedium->pstm = &stream->iStream;
	}
	else
	{
		CliprdrStream_Release(&stream->iStream);
	}
	return S_OK;
}

/* The present list once more. Another question could change what a place in it means, because a Windows computer looks into the
 * copied folders for each one. */
static HRESULT cliprdr_repeat_list(CliprdrDataObject *instance, STGMEDIUM *pMedium)
{
	const SIZE_T size = offsetof(FILEGROUPDESCRIPTORW, fgd) + (SIZE_T)instance->m_nStreams * sizeof(FILEDESCRIPTORW);
	HGLOBAL memory = GlobalAlloc(GMEM_MOVEABLE, size);
	FILEGROUPDESCRIPTORW *list = memory ? (FILEGROUPDESCRIPTORW *)GlobalLock(memory) : NULL;
	ULONG i;

	if (!list)
	{
		if (memory)
			GlobalFree(memory);
		return E_OUTOFMEMORY;
	}
	list->cItems = instance->m_nStreams;
	for (i = 0; i < instance->m_nStreams; i++)
		list->fgd[i] = ((CliprdrStream *)instance->m_pStream[i])->m_Dsc;
	GlobalUnlock(memory);
	pMedium->tymed = TYMED_HGLOBAL;
	pMedium->hGlobal = memory;
	pMedium->pUnkForRelease = NULL;
	return S_OK;
}

/* Whether each place still means the same file. */
static BOOL cliprdr_is_same_list(const CliprdrDataObject *instance, const FILEGROUPDESCRIPTORW *list)
{
	ULONG i;

	if (list->cItems != instance->m_nStreams)
		return FALSE;
	for (i = 0; i < instance->m_nStreams; i++)
	{
		if (memcmp(&list->fgd[i], &((CliprdrStream *)instance->m_pStream[i])->m_Dsc, sizeof(FILEDESCRIPTORW)) != 0)
			return FALSE;
	}
	return TRUE;
}

static HRESULT cliprdr_get_data(CliprdrDataObject *instance, FORMATETC *pFormatEtc,
								STGMEDIUM *pMedium)
{
	ULONG i;
	LONG idx;
	wfClipboard *clipboard = NULL;

	// Not the same process id
	if (instance->m_processID != GetCurrentProcessId())
	{
		return E_INVALIDARG;
	}

	clipboard = (wfClipboard *)instance->m_pData;

	if (!clipboard)
		return E_INVALIDARG;

	/* Also when its files are no longer on the clipboard. */
	if (instance->m_nPastes > 0 && (pFormatEtc->tymed & TYMED_ISTREAM) &&
		pFormatEtc->cfFormat == RegisterClipboardFormat(CFSTR_FILECONTENTS))
		return cliprdr_paste_file(instance, pFormatEtc->lindex, pMedium);

	// If `Ctrl+C` is not pressed yet, do not handle the file paste, and empty the clipboard.
	if (!clipboard->copied) {
		if (try_open_clipboard(clipboard->hwnd)) {
			if (is_set_by_instance(clipboard))
				EmptyClipboard();
			CloseClipboard();
		}
		return E_UNEXPECTED;
	}

	if ((idx = cliprdr_lookup_format(instance, pFormatEtc)) == -1)
	{
		// empty clipboard here?
		return DV_E_FORMATETC;
	}

	pMedium->tymed = instance->m_pFormatEtc[idx].tymed;
	pMedium->pUnkForRelease = 0;

	if (instance->m_pFormatEtc[idx].cfFormat == RegisterClipboardFormat(CFSTR_FILEDESCRIPTORW))
	{
		// FILEGROUPDESCRIPTOR *dsc;
		FILEGROUPDESCRIPTORW *dsc;
		IStream **streams = NULL;
		UINT stream_count = 0;
		SIZE_T hmem_size;
		static LONG lastList = 0;
		const BOOL isPasting = instance->m_nPastes > 0 && instance->m_keepsList;
		UINT32 number;

		/* If something newer was copied, a question would get the newer list, and take it away from its own paste. */
		const BOOL isReplaced = clipboard->data_obj != (LPDATAOBJECT)&instance->iDataObject;

		if (isReplaced && instance->m_nStreams == 0)
			return E_UNEXPECTED;
		if (isReplaced || (isPasting && cliprdr_list_is_in_force(instance->m_connID, instance->m_list)))
			return cliprdr_repeat_list(instance, pMedium);
		// DWORD remote_format_id = get_remote_format_id(clipboard, instance->m_pFormatEtc[idx].cfFormat);
		// FIXME: origin code may be failed here???
		number = (UINT32)InterlockedIncrement(&lastList);
		cliprdr_list_is_asked(instance->m_connID, number);
		clipboard->only_files_fail = FALSE;
		if (cliprdr_send_data_request(instance->m_connID, clipboard, instance->m_pFormatEtc[idx].cfFormat) != 0)
		{
			return E_UNEXPECTED;
		}
		if (!clipboard->hmem)
		{
			return E_UNEXPECTED;
		}

		pMedium->hGlobal = clipboard->hmem; /* points to a FILEGROUPDESCRIPTOR structure */
		/* GlobalLock returns a pointer to the first byte of the memory block,
		 * in which is a FILEGROUPDESCRIPTOR structure, whose first UINT member
		 * is the number of FILEDESCRIPTOR's */
		// dsc = (FILEGROUPDESCRIPTOR *)GlobalLock(clipboard->hmem);
		dsc = (FILEGROUPDESCRIPTORW *)GlobalLock(clipboard->hmem);
		if (!dsc)
		{
			pMedium->hGlobal = NULL;
			GlobalFree(clipboard->hmem);
			clipboard->hmem = NULL;
			clipboard->hmem_data_len = 0;
			wf_cliprdr_reset_streams(instance);
			return E_UNEXPECTED;
		}

		hmem_size = clipboard->hmem_data_len;
		/* cItems is remote-controlled; verify the fixed header exists before reading it. */
		if (hmem_size < offsetof(FILEGROUPDESCRIPTORW, fgd))
			return wf_cliprdr_fail_locked_file_descriptor_data(
			    clipboard, pMedium, instance, NULL, 0, E_UNEXPECTED);

		stream_count = dsc->cItems;
		if (!wf_cliprdr_file_group_descriptor_size_valid(hmem_size, stream_count))
			return wf_cliprdr_fail_locked_file_descriptor_data(
			    clipboard, pMedium, instance, NULL, 0, E_UNEXPECTED);

		/* Another program that is still reading keeps its place. The shell says when it is, others do not. */
		if (instance->m_nStreams > 0 && cliprdr_is_same_list(instance, dsc))
		{
			cliprdr_list_is_asked(instance->m_connID, instance->m_list);
			instance->m_keepsList = instance->m_nPastes > 0;
			GlobalUnlock(clipboard->hmem);
			wf_cliprdr_forget_hmem_response(clipboard);
			return S_OK;
		}
		/* The other computer has not answered for a while, and the paste before still goes on. */
		if (isPasting)
		{
			cliprdr_list_is_gone(instance->m_connID, number);
			GlobalUnlock(clipboard->hmem);
			wf_cliprdr_clear_hmem_response(clipboard);
			pMedium->hGlobal = NULL;
			return E_UNEXPECTED;
		}

		streams = (IStream **)calloc(stream_count, sizeof(IStream *));
		if (!streams)
			return wf_cliprdr_fail_locked_file_descriptor_data(
			    clipboard, pMedium, instance, NULL, 0, E_OUTOFMEMORY);

		for (i = 0; i < stream_count; i++)
		{
			streams[i] =
			    (IStream *)CliprdrStream_New(instance->m_connID, number, i, clipboard, &dsc->fgd[i]);
			if (!streams[i])
			{
				return wf_cliprdr_fail_locked_file_descriptor_data(
				    clipboard, pMedium, instance, streams, i, E_OUTOFMEMORY);
			}
		}

		GlobalUnlock(clipboard->hmem);
		/* With no pUnkForRelease the caller frees the medium, so it owns the buffer from here. */
		wf_cliprdr_forget_hmem_response(clipboard);
		wf_cliprdr_reset_streams(instance);
		instance->m_pStream = streams;
		instance->m_nStreams = stream_count;
		instance->m_list = number;
		instance->m_keepsList = instance->m_nPastes > 0;
		return S_OK;
	}
	else if (instance->m_pFormatEtc[idx].cfFormat == RegisterClipboardFormat(CFSTR_FILECONTENTS))
	{
		if ((pFormatEtc->lindex >= 0) && ((ULONG)pFormatEtc->lindex < instance->m_nStreams))
		{
			/* Another program than the shell, which gets the errors as they are. */
			CliprdrStream *stream = CliprdrStream_Copy((CliprdrStream *)instance->m_pStream[pFormatEtc->lindex]);
			if (!stream)
				return E_OUTOFMEMORY;
			pMedium->pstm = &stream->iStream;
		}
		else
			return E_INVALIDARG;
	}
	else
		return E_UNEXPECTED;

	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_GetData(IDataObject *This, FORMATETC *pFormatEtc,
														   STGMEDIUM *pMedium)
{
	HRESULT result;

	if (!pFormatEtc || !pMedium || !This)
		return E_INVALIDARG;

	/* OLE calls this on the reference that the clipboard holds. A stop during the wait for the peer
	 * empties the clipboard, which drops that reference and ours. */
	CliprdrDataObject_AddRef(This);
	result = cliprdr_get_data((CliprdrDataObject *)This, pFormatEtc, pMedium);
	CliprdrDataObject_Release(This);
	return result;
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_GetDataHere(IDataObject *This,
															   FORMATETC *pformatetc,
															   STGMEDIUM *pmedium)
{
	(void)This;
	(void)pformatetc;
	(void)pmedium;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_QueryGetData(IDataObject *This,
																FORMATETC *pformatetc)
{
	CliprdrDataObject *instance = (CliprdrDataObject *)This;

	if (!pformatetc)
		return E_INVALIDARG;

	if (cliprdr_lookup_format(instance, pformatetc) == -1)
		return DV_E_FORMATETC;

	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_GetCanonicalFormatEtc(IDataObject *This,
																		 FORMATETC *pformatetcIn,
																		 FORMATETC *pformatetcOut)
{
	(void)This;
	(void)pformatetcIn;

	if (!pformatetcOut)
		return E_INVALIDARG;

	pformatetcOut->ptd = NULL;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_SetData(IDataObject *This, FORMATETC *pformatetc,
														   STGMEDIUM *pmedium, BOOL fRelease)
{
	(void)This;
	(void)pformatetc;
	(void)pmedium;
	(void)fRelease;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_EnumFormatEtc(IDataObject *This,
																 DWORD dwDirection,
																 IEnumFORMATETC **ppenumFormatEtc)
{
	CliprdrDataObject *instance = (CliprdrDataObject *)This;

	if (!instance || !ppenumFormatEtc)
		return E_INVALIDARG;

	if (dwDirection == DATADIR_GET)
	{
		*ppenumFormatEtc = (IEnumFORMATETC *)CliprdrEnumFORMATETC_New(instance->m_nNumFormats,
																	  instance->m_pFormatEtc);
		return (*ppenumFormatEtc) ? S_OK : E_OUTOFMEMORY;
	}
	else
	{
		return E_NOTIMPL;
	}
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_DAdvise(IDataObject *This, FORMATETC *pformatetc,
														   DWORD advf, IAdviseSink *pAdvSink,
														   DWORD *pdwConnection)
{
	(void)This;
	(void)pformatetc;
	(void)advf;
	(void)pAdvSink;
	(void)pdwConnection;
	return OLE_E_ADVISENOTSUPPORTED;
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_DUnadvise(IDataObject *This, DWORD dwConnection)
{
	(void)This;
	(void)dwConnection;
	return OLE_E_ADVISENOTSUPPORTED;
}

static HRESULT STDMETHODCALLTYPE CliprdrDataObject_EnumDAdvise(IDataObject *This,
															   IEnumSTATDATA **ppenumAdvise)
{
	(void)This;
	(void)ppenumAdvise;
	return OLE_E_ADVISENOTSUPPORTED;
}

static CliprdrDataObject *CliprdrDataObject_New(UINT32 connID, FORMATETC *fmtetc, STGMEDIUM *stgmed, ULONG count,
												void *data)
{
	CliprdrDataObject *instance = NULL;
	IDataObject *iDataObject = NULL;
	instance = (CliprdrDataObject *)calloc(1, sizeof(CliprdrDataObject));

	if (!instance)
		goto error;

	instance->m_pFormatEtc = NULL;
	instance->m_pStgMedium = NULL;

	iDataObject = &instance->iDataObject;
	iDataObject->lpVtbl = NULL;
	iDataObject->lpVtbl = (IDataObjectVtbl *)calloc(1, sizeof(IDataObjectVtbl));

	if (!iDataObject->lpVtbl)
		goto error;

	iDataObject->lpVtbl->QueryInterface = CliprdrDataObject_QueryInterface;
	iDataObject->lpVtbl->AddRef = CliprdrDataObject_AddRef;
	iDataObject->lpVtbl->Release = CliprdrDataObject_Release;
	iDataObject->lpVtbl->GetData = CliprdrDataObject_GetData;
	iDataObject->lpVtbl->GetDataHere = CliprdrDataObject_GetDataHere;
	iDataObject->lpVtbl->QueryGetData = CliprdrDataObject_QueryGetData;
	iDataObject->lpVtbl->GetCanonicalFormatEtc = CliprdrDataObject_GetCanonicalFormatEtc;
	iDataObject->lpVtbl->SetData = CliprdrDataObject_SetData;
	iDataObject->lpVtbl->EnumFormatEtc = CliprdrDataObject_EnumFormatEtc;
	iDataObject->lpVtbl->DAdvise = CliprdrDataObject_DAdvise;
	iDataObject->lpVtbl->DUnadvise = CliprdrDataObject_DUnadvise;
	iDataObject->lpVtbl->EnumDAdvise = CliprdrDataObject_EnumDAdvise;
	instance->m_lRefCount = 1;
	instance->m_nNumFormats = count;
	instance->m_pData = data;
	instance->m_nStreams = 0;
	instance->m_pStream = NULL;
	instance->m_processID = GetCurrentProcessId();
	instance->m_connID = connID;
	instance->iPaste.lpVtbl = &cliprdr_paste_vtbl;

	if (count > 0)
	{
		ULONG i;
		instance->m_pFormatEtc = (FORMATETC *)calloc(count, sizeof(FORMATETC));

		if (!instance->m_pFormatEtc)
			goto error;

		instance->m_pStgMedium = (STGMEDIUM *)calloc(count, sizeof(STGMEDIUM));

		if (!instance->m_pStgMedium)
			goto error;

		for (i = 0; i < count; i++)
		{
			instance->m_pFormatEtc[i] = fmtetc[i];
			instance->m_pStgMedium[i] = stgmed[i];
		}
	}

	return instance;
error:
	if (iDataObject && iDataObject->lpVtbl)
	{
		free(iDataObject->lpVtbl);
	}
	if (instance)
	{
		if (instance->m_pFormatEtc)
		{
			free(instance->m_pFormatEtc);
		}

		if (instance->m_pStgMedium)
		{
			free(instance->m_pStgMedium);
		}

		CliprdrDataObject_Delete(instance);
	}
	return NULL;
}

void CliprdrDataObject_Delete(CliprdrDataObject *instance)
{
	if (instance)
	{
		/* The shell has ended in the middle. */
		for (; instance->m_nPastes > 0; instance->m_nPastes--)
			cliprdr_paste_ends(instance->m_connID);

		free(instance->iDataObject.lpVtbl);
		free(instance->m_pFormatEtc);
		free(instance->m_pStgMedium);

		if (instance->m_pStream)
		{
			ULONG i;

			for (i = 0; i < instance->m_nStreams; i++)
				CliprdrStream_Release(instance->m_pStream[i]);

			free(instance->m_pStream);
		}

		free(instance);
	}
}

static BOOL wf_create_file_obj(UINT32 *connID, wfClipboard *clipboard, IDataObject **ppDataObject)
{
	FORMATETC fmtetc[2];
	STGMEDIUM stgmeds[2];

	if (!ppDataObject)
		return FALSE;

	fmtetc[0].cfFormat = RegisterClipboardFormat(CFSTR_FILEDESCRIPTORW);
	fmtetc[0].dwAspect = DVASPECT_CONTENT;
	fmtetc[0].lindex = 0;
	fmtetc[0].ptd = NULL;
	fmtetc[0].tymed = TYMED_HGLOBAL;
	stgmeds[0].tymed = TYMED_HGLOBAL;
	stgmeds[0].hGlobal = NULL;
	stgmeds[0].pUnkForRelease = NULL;
	fmtetc[1].cfFormat = RegisterClipboardFormat(CFSTR_FILECONTENTS);
	fmtetc[1].dwAspect = DVASPECT_CONTENT;
	fmtetc[1].lindex = 0;
	fmtetc[1].ptd = NULL;
	fmtetc[1].tymed = TYMED_ISTREAM;
	stgmeds[1].tymed = TYMED_ISTREAM;
	stgmeds[1].pstm = NULL;
	stgmeds[1].pUnkForRelease = NULL;
	*ppDataObject = (IDataObject *)CliprdrDataObject_New(*connID, fmtetc, stgmeds, 2, clipboard);
	return (*ppDataObject) ? TRUE : FALSE;
}

static void wf_destroy_file_obj(IDataObject *instance)
{
	if (instance)
		IDataObject_Release(instance);
}

/**
 * IEnumFORMATETC
 */

static void cliprdr_format_deep_copy(FORMATETC *dest, FORMATETC *source)
{
	*dest = *source;

	if (source->ptd)
	{
		dest->ptd = (DVTARGETDEVICE *)CoTaskMemAlloc(sizeof(DVTARGETDEVICE));

		if (dest->ptd)
			*(dest->ptd) = *(source->ptd);
	}
}

static HRESULT STDMETHODCALLTYPE CliprdrEnumFORMATETC_QueryInterface(IEnumFORMATETC *This,
																	 REFIID riid, void **ppvObject)
{
	(void)This;
	if (!ppvObject)
		return E_INVALIDARG;

	if (IsEqualIID(riid, &IID_IEnumFORMATETC) || IsEqualIID(riid, &IID_IUnknown))
	{
		IEnumFORMATETC_AddRef(This);
		*ppvObject = This;
		return S_OK;
	}
	else
	{
		*ppvObject = 0;
		return E_NOINTERFACE;
	}
}

static ULONG STDMETHODCALLTYPE CliprdrEnumFORMATETC_AddRef(IEnumFORMATETC *This)
{
	CliprdrEnumFORMATETC *instance = (CliprdrEnumFORMATETC *)This;

	if (!instance)
		return 0;

	return InterlockedIncrement(&instance->m_lRefCount);
}

static ULONG STDMETHODCALLTYPE CliprdrEnumFORMATETC_Release(IEnumFORMATETC *This)
{
	LONG count;
	CliprdrEnumFORMATETC *instance = (CliprdrEnumFORMATETC *)This;

	if (!instance)
		return 0;

	count = InterlockedDecrement(&instance->m_lRefCount);

	if (count == 0)
	{
		CliprdrEnumFORMATETC_Delete(instance);
		return 0;
	}
	else
	{
		return count;
	}
}

static HRESULT STDMETHODCALLTYPE CliprdrEnumFORMATETC_Next(IEnumFORMATETC *This, ULONG celt,
														   FORMATETC *rgelt, ULONG *pceltFetched)
{
	ULONG copied = 0;
	CliprdrEnumFORMATETC *instance = (CliprdrEnumFORMATETC *)This;

	if (!instance || !celt || !rgelt)
		return E_INVALIDARG;

	while ((instance->m_nIndex < instance->m_nNumFormats) && (copied < celt))
	{
		cliprdr_format_deep_copy(&rgelt[copied++], &instance->m_pFormatEtc[instance->m_nIndex++]);
	}

	if (pceltFetched != 0)
		*pceltFetched = copied;

	return (copied == celt) ? S_OK : E_FAIL;
}

static HRESULT STDMETHODCALLTYPE CliprdrEnumFORMATETC_Skip(IEnumFORMATETC *This, ULONG celt)
{
	CliprdrEnumFORMATETC *instance = (CliprdrEnumFORMATETC *)This;

	if (!instance)
		return E_INVALIDARG;

	if (instance->m_nIndex + (LONG)celt > instance->m_nNumFormats)
		return E_FAIL;

	instance->m_nIndex += celt;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrEnumFORMATETC_Reset(IEnumFORMATETC *This)
{
	CliprdrEnumFORMATETC *instance = (CliprdrEnumFORMATETC *)This;

	if (!instance)
		return E_INVALIDARG;

	instance->m_nIndex = 0;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE CliprdrEnumFORMATETC_Clone(IEnumFORMATETC *This,
															IEnumFORMATETC **ppEnum)
{
	CliprdrEnumFORMATETC *instance = (CliprdrEnumFORMATETC *)This;

	if (!instance || !ppEnum)
		return E_INVALIDARG;

	*ppEnum =
		(IEnumFORMATETC *)CliprdrEnumFORMATETC_New(instance->m_nNumFormats, instance->m_pFormatEtc);

	if (!*ppEnum)
		return E_OUTOFMEMORY;

	((CliprdrEnumFORMATETC *)*ppEnum)->m_nIndex = instance->m_nIndex;
	return S_OK;
}

CliprdrEnumFORMATETC *CliprdrEnumFORMATETC_New(ULONG nFormats, FORMATETC *pFormatEtc)
{
	ULONG i;
	CliprdrEnumFORMATETC *instance;
	IEnumFORMATETC *iEnumFORMATETC;

	if ((nFormats != 0) && !pFormatEtc)
		return NULL;

	instance = (CliprdrEnumFORMATETC *)calloc(1, sizeof(CliprdrEnumFORMATETC));

	if (!instance)
		goto error;

	iEnumFORMATETC = &instance->iEnumFORMATETC;
	iEnumFORMATETC->lpVtbl = (IEnumFORMATETCVtbl *)calloc(1, sizeof(IEnumFORMATETCVtbl));

	if (!iEnumFORMATETC->lpVtbl)
		goto error;

	iEnumFORMATETC->lpVtbl->QueryInterface = CliprdrEnumFORMATETC_QueryInterface;
	iEnumFORMATETC->lpVtbl->AddRef = CliprdrEnumFORMATETC_AddRef;
	iEnumFORMATETC->lpVtbl->Release = CliprdrEnumFORMATETC_Release;
	iEnumFORMATETC->lpVtbl->Next = CliprdrEnumFORMATETC_Next;
	iEnumFORMATETC->lpVtbl->Skip = CliprdrEnumFORMATETC_Skip;
	iEnumFORMATETC->lpVtbl->Reset = CliprdrEnumFORMATETC_Reset;
	iEnumFORMATETC->lpVtbl->Clone = CliprdrEnumFORMATETC_Clone;
	instance->m_lRefCount = 1;
	instance->m_nIndex = 0;
	instance->m_nNumFormats = nFormats;

	if (nFormats > 0)
	{
		instance->m_pFormatEtc = (FORMATETC *)calloc(nFormats, sizeof(FORMATETC));

		if (!instance->m_pFormatEtc)
			goto error;

		for (i = 0; i < nFormats; i++)
			cliprdr_format_deep_copy(&instance->m_pFormatEtc[i], &pFormatEtc[i]);
	}

	return instance;
error:
	CliprdrEnumFORMATETC_Delete(instance);
	return NULL;
}

void CliprdrEnumFORMATETC_Delete(CliprdrEnumFORMATETC *instance)
{
	LONG i;

	if (instance)
	{
		free(instance->iEnumFORMATETC.lpVtbl);

		if (instance->m_pFormatEtc)
		{
			for (i = 0; i < instance->m_nNumFormats; i++)
			{
				if (instance->m_pFormatEtc[i].ptd)
					CoTaskMemFree(instance->m_pFormatEtc[i].ptd);
			}

			free(instance->m_pFormatEtc);
		}

		free(instance);
	}
}

/***********************************************************************************/

static UINT32 get_local_format_id_by_name(wfClipboard *clipboard, const TCHAR *format_name)
{
	size_t i;
	formatMapping *map;
	WCHAR *unicode_name;
#if !defined(UNICODE)
	size_t size;
	int towchar_count;
#endif

	if (!clipboard || !format_name)
		return 0;

#if defined(UNICODE)
	unicode_name = _wcsdup(format_name);
	if (!unicode_name)
		return 0;
#else
	size = _tcslen(format_name);
	unicode_name = calloc(size + 1, sizeof(WCHAR));

	if (!unicode_name)
		return 0;

	towchar_count = MultiByteToWideChar(CP_OEMCP, 0, format_name, strlen(format_name), NULL, 0);
	if (towchar_count <= 0 || towchar_count > size)
		return 0;
	towchar_count = MultiByteToWideChar(CP_OEMCP, 0, format_name, strlen(format_name), unicode_name, size);
	if (towchar_count <= 0)
		return 0;
#endif

	for (i = 0; i < clipboard->map_size; i++)
	{
		map = &clipboard->format_mappings[i];

		if (map->name)
		{
			if (wcscmp(map->name, unicode_name) == 0)
			{
				free(unicode_name);
				return map->local_format_id;
			}
		}
	}

	free(unicode_name);
	return 0;
}

static BOOL file_transferring(wfClipboard *clipboard)
{
	return get_local_format_id_by_name(clipboard, CFSTR_FILEDESCRIPTORW) ? TRUE : FALSE;
}

static UINT32 get_remote_format_id(wfClipboard *clipboard, UINT32 local_format)
{
	UINT32 i;
	formatMapping *map;

	if (!clipboard)
		return 0;

	for (i = 0; i < clipboard->map_size; i++)
	{
		map = &clipboard->format_mappings[i];

		if (map->local_format_id == local_format)
			return map->remote_format_id;
	}

	return local_format;
}

static BOOL map_ensure_capacity(wfClipboard *clipboard, size_t needed)
{
	if (!clipboard)
		return FALSE;

	if (needed > clipboard->map_capacity)
	{
		size_t old_size;
		size_t new_size;
		formatMapping *new_map;
		old_size = clipboard->map_capacity;
		new_size = clipboard->map_capacity ? clipboard->map_capacity : 32;
		while (new_size < needed)
		{
			if (new_size > ((size_t)-1) / 2)
				return FALSE;
			new_size *= 2;
		}
		if (new_size > ((size_t)-1) / sizeof(formatMapping))
			return FALSE;
		new_map =
			(formatMapping *)realloc(clipboard->format_mappings, sizeof(formatMapping) * new_size);

		if (!new_map)
			return FALSE;

		clipboard->format_mappings = new_map;
		ZeroMemory(&clipboard->format_mappings[old_size], sizeof(formatMapping) * (new_size - old_size));
		clipboard->map_capacity = new_size;
	}

	return TRUE;
}

static BOOL clear_format_map(wfClipboard *clipboard)
{
	size_t i;
	formatMapping *map;

	if (!clipboard)
		return FALSE;

	if (clipboard->format_mappings)
	{
		for (i = 0; i < clipboard->map_capacity; i++)
		{
			map = &clipboard->format_mappings[i];
			map->remote_format_id = 0;
			map->local_format_id = 0;
			free(map->name);
			map->name = NULL;
		}
	}

	clipboard->map_size = 0;
	return TRUE;
}

static UINT cliprdr_send_tempdir(wfClipboard *clipboard)
{
	CLIPRDR_TEMP_DIRECTORY tempDirectory;

	if (!clipboard)
		return -1;

	// to-do:
	// Directly use the environment variable `TEMP` is not safe.
	// But this function is not used for now.
	if (GetEnvironmentVariableA("TEMP", tempDirectory.szTempDir, sizeof(tempDirectory.szTempDir)) ==
		0)
		return -1;

	return clipboard->context->TempDirectory(clipboard->context, &tempDirectory);
}

static BOOL cliprdr_GetUpdatedClipboardFormats(wfClipboard *clipboard, PUINT lpuiFormats,
											   UINT cFormats, PUINT pcFormatsOut)
{
	UINT index = 0;
	UINT format = 0;
	BOOL clipboardOpen = FALSE;

	if (!clipboard->legacyApi)
		return clipboard->GetUpdatedClipboardFormats(lpuiFormats, cFormats, pcFormatsOut);

	clipboardOpen = try_open_clipboard(clipboard->hwnd);

	if (!clipboardOpen)
	{
		*pcFormatsOut = 0;
		return TRUE; /* Other app holding clipboard */
	}

	while (index < cFormats)
	{
		format = EnumClipboardFormats(format);

		if (!format)
			break;

		lpuiFormats[index] = format;
		index++;
	}

	*pcFormatsOut = index;
	CloseClipboard();
	return TRUE;
}

static UINT cliprdr_send_format_list(wfClipboard *clipboard, UINT32 connID)
{
	UINT rc;
	UINT32 index;
	char names[2][64] = {0};
	CLIPRDR_FORMAT formats[2] = {0};
	CLIPRDR_FORMAT_LIST formatList = {0};

	if (!clipboard)
		return ERROR_INTERNAL_ERROR;

	if (!IsClipboardFormatAvailable(CF_HDROP))
	{
		return ERROR_SUCCESS;
	}

	/* A peer gets files in these two formats, whatever else was copied. So the clipboard need not be opened,
	 * which fails while another program holds it. */
	formats[0].formatId = RegisterClipboardFormat(CFSTR_FILEDESCRIPTORW);
	formats[1].formatId = RegisterClipboardFormat(CFSTR_FILECONTENTS);
	for (index = 0; index < 2; index++)
	{
		if (!GetClipboardFormatNameA(formats[index].formatId, names[index], sizeof(names[index])))
			return ERROR_INTERNAL_ERROR;
		formats[index].formatName = names[index];
	}

	formatList.connID = connID;
	formatList.numFormats = 2;
	formatList.formats = formats;
	formatList.msgType = CB_FORMAT_LIST;

	rc = clipboard->context->ClientFormatList(clipboard->context, &formatList);
	// No need to check `rc`, `copied` is only used to indicate `Ctrl+C` is pressed.
	clipboard->copied = TRUE;

	return rc;
}

// Ensure the event is not signaled, and reset it if it is.
UINT try_reset_event(HANDLE event)
{
	if (!event)
	{
		return ERROR_INTERNAL_ERROR;
	}

	DWORD result = WaitForSingleObject(event, 0);
	if (result == WAIT_OBJECT_0)
	{
		if (!ResetEvent(event))
		{
			return GetLastError();
		}
		else
		{
			return ERROR_SUCCESS;
		}
	}
	else if (result == WAIT_TIMEOUT)
	{
		return ERROR_SUCCESS;
	}
	else
	{
		return ERROR_INTERNAL_ERROR;
	}
}

UINT wait_response_event(UINT32 connID, wfClipboard *clipboard, HANDLE event, BOOL* recvedFlag, void **data)
{
	UINT rc = ERROR_SUCCESS;
	DWORD waitOnceTimeoutMillis = 50;
	int waitCount = 1000 * clipboard->context->ResponseWaitTimeoutSecs / waitOnceTimeoutMillis;
	/* As LONGEST_ANSWER in exchange.rs. */
	const ULONGLONG longestAnswerMillis = 600 * 1000;
	const ULONGLONG begun = GetTickCount64();
	int i = 0;
	for (; i < waitCount; i++)
	{
		DWORD waitRes = WaitForSingleObject(event, waitOnceTimeoutMillis);
		if (cliprdr_answer_is_coming(connID) && GetTickCount64() - begun < longestAnswerMillis)
			i = 0;
		BOOL stopped = clipboard->closing || clipboard->context->IsStopped;
		if (waitRes == WAIT_TIMEOUT && !stopped)
		{
			if ((*recvedFlag) == TRUE) {
				// The data has been received, but the event is still not signaled.
				// We just skip the rest of the waiting and reset the flag.
				*recvedFlag = FALSE;
				// Explicitly set the waitRes to WAIT_OBJECT_0, because we have received the data.
				waitRes = WAIT_OBJECT_0;
			} else {
				// The data has not been received yet, we should continue to wait.
				continue;
			}
		}

		if (!ResetEvent(event))
		{
			// NOTE: critical error here, crash may be better
		}

		if (stopped)
		{
			wf_do_empty_cliprdr(clipboard);
			rc = ERROR_INTERNAL_ERROR;
		}

		if (waitRes != WAIT_OBJECT_0)
		{
			return ERROR_INTERNAL_ERROR;
		}

		if ((*data) == NULL)
		{
			rc = ERROR_INTERNAL_ERROR;
		}

		return rc;
	}

	if (i == waitCount)
	{
		NOTIFICATION_MESSAGE msg;
		msg.type = 2;
		msg.msg = "clipboard_wait_response_timeout_tip";
		msg.details = NULL;
		clipboard->context->NotifyClipboardMsg(connID, &msg);
		rc = ERROR_INTERNAL_ERROR;

		if (!ResetEvent(event))
		{
			// NOTE: critical error here, crash may be better
		}
	}
	else if ((*data) != NULL)
	{
		if (!ResetEvent(event))
		{
			// NOTE: critical error here, crash may be better
		}
		return ERROR_SUCCESS;
	}

	return ERROR_INTERNAL_ERROR;
}

static UINT cliprdr_send_data_request(UINT32 connID, wfClipboard *clipboard, UINT32 formatId)
{
	UINT rc;
	UINT32 remoteFormatId;
	CLIPRDR_FORMAT_DATA_REQUEST formatDataRequest;

	if (!clipboard || !clipboard->context || !clipboard->context->ClientFormatDataRequest)
		return ERROR_INTERNAL_ERROR;
	if (clipboard->closing)
		return ERROR_INTERNAL_ERROR;

	rc = try_reset_event(clipboard->formatDataRespEvent);
	if (rc != ERROR_SUCCESS)
	{
		return rc;
	}
	AcquireSRWLockExclusive(&clipboard->response_lock);
	wf_cliprdr_clear_hmem_response(clipboard);
	clipboard->formatDataRespReceived = FALSE;
	clipboard->format_data_conn_id = connID;
	clipboard->format_data_pending = TRUE;
	ReleaseSRWLockExclusive(&clipboard->response_lock);

	remoteFormatId = get_remote_format_id(clipboard, formatId);

	formatDataRequest.connID = connID;
	formatDataRequest.requestedFormatId = remoteFormatId;
	clipboard->requestedFormatId = formatId;
	/* Before the request goes out, so that a stop it causes is not lost. */
	clipboard->context->IsStopped = FALSE;
	rc = clipboard->context->ClientFormatDataRequest(clipboard->context, &formatDataRequest);
	if (rc == ERROR_SUCCESS)
	{
		rc = wait_response_event(connID, clipboard, clipboard->formatDataRespEvent, &clipboard->formatDataRespReceived, &clipboard->hmem);
	}

	AcquireSRWLockExclusive(&clipboard->response_lock);
	clipboard->format_data_pending = FALSE;
	ReleaseSRWLockExclusive(&clipboard->response_lock);
	return rc;
}

UINT cliprdr_send_request_filecontents(wfClipboard *clipboard, UINT32 connID, const void *streamid, ULONG index,
									   UINT32 flag, DWORD positionhigh, DWORD positionlow,
									   ULONG nreq)
{
	/* The peer echoes this id. One stream makes many requests, so each gets its own: an answer that
	 * arrives after its request timed out must not pass for the answer to the next one. */
	static LONG lastStreamId = 0;
	UINT32 streamId;
	UINT rc;
	CLIPRDR_FILE_CONTENTS_REQUEST fileContentsRequest;

	(void)streamid;
	if (!clipboard || !clipboard->context || !clipboard->context->ClientFileContentsRequest)
		return ERROR_INTERNAL_ERROR;
	if (clipboard->closing)
		return ERROR_INTERNAL_ERROR;

	streamId = (UINT32)InterlockedIncrement(&lastStreamId);
	rc = try_reset_event(clipboard->req_fevent);
	if (rc != ERROR_SUCCESS)
	{
		return rc;
	}
	AcquireSRWLockExclusive(&clipboard->response_lock);
	wf_cliprdr_clear_file_response(clipboard);
	clipboard->req_f_received = FALSE;
	clipboard->req_f_refused = FALSE;
	clipboard->file_contents_conn_id = connID;
	clipboard->file_contents_stream_id = streamId;
	clipboard->file_contents_pending = TRUE;
	ReleaseSRWLockExclusive(&clipboard->response_lock);

	fileContentsRequest.connID = connID;
	fileContentsRequest.streamId = streamId;
	fileContentsRequest.listIndex = index;
	fileContentsRequest.dwFlags = flag;
	fileContentsRequest.nPositionLow = positionlow;
	fileContentsRequest.nPositionHigh = positionhigh;
	fileContentsRequest.cbRequested = nreq;
	fileContentsRequest.clipDataId = 0;
	fileContentsRequest.msgFlags = 0;
	clipboard->context->IsStopped = FALSE;
	rc = clipboard->context->ClientFileContentsRequest(clipboard->context, &fileContentsRequest);
	if (rc == ERROR_SUCCESS)
	{
		rc = wait_response_event(connID, clipboard, clipboard->req_fevent, &clipboard->req_f_received, (void **)&clipboard->req_fdata);
	}

	AcquireSRWLockExclusive(&clipboard->response_lock);
	clipboard->file_contents_pending = FALSE;
	ReleaseSRWLockExclusive(&clipboard->response_lock);
	return rc;
}

static UINT cliprdr_send_response_filecontents(
	wfClipboard *clipboard,
	UINT32 connID,
	UINT16 msgFlags,
	UINT32 streamId,
	UINT32 size,
	BYTE *data)
{
	CLIPRDR_FILE_CONTENTS_RESPONSE fileContentsResponse;

	if (!clipboard || !clipboard->context || !clipboard->context->ClientFileContentsResponse)
	{
		data = NULL;
		size = 0;
		msgFlags = CB_RESPONSE_FAIL;
	}

	fileContentsResponse.connID = connID;
	fileContentsResponse.streamId = streamId;
	fileContentsResponse.cbRequested = size;
	fileContentsResponse.requestedData = data;
	fileContentsResponse.msgFlags = msgFlags;
	return clipboard->context->ClientFileContentsResponse(clipboard->context,
														  &fileContentsResponse);
}

static LRESULT CALLBACK cliprdr_proc(HWND hWnd, UINT Msg, WPARAM wParam, LPARAM lParam)
{
	static wfClipboard *clipboard = NULL;

	switch (Msg)
	{
	case WM_CREATE:
		DEBUG_CLIPRDR("info: WM_CREATE");
		clipboard = (wfClipboard *)((CREATESTRUCT *)lParam)->lpCreateParams;
		clipboard->hwnd = hWnd;

		if (!clipboard->legacyApi)
			clipboard->AddClipboardFormatListener(hWnd);
		else
			clipboard->hWndNextViewer = SetClipboardViewer(hWnd);

		break;

	case WM_CLOSE:
		DEBUG_CLIPRDR("info: WM_CLOSE");

		if (!clipboard->legacyApi)
			clipboard->RemoveClipboardFormatListener(hWnd);

		break;

	case WM_DESTROY:
		if (clipboard->legacyApi)
			ChangeClipboardChain(hWnd, clipboard->hWndNextViewer);

		break;

	case WM_CLIPBOARDUPDATE:
		DEBUG_CLIPRDR("info: WM_CLIPBOARDUPDATE");
		// if (clipboard->sync)
		{
			if (!is_set_by_instance(clipboard))
			{
				wf_cliprdr_clear_hmem_response(clipboard);

				cliprdr_send_format_list(clipboard, 0);
			}
		}

		break;

	case WM_RENDERALLFORMATS:
		DEBUG_CLIPRDR("info: WM_RENDERALLFORMATS");

		/* discard all contexts in clipboard */
		if (!try_open_clipboard(clipboard->hwnd))
		{
			DEBUG_CLIPRDR("OpenClipboard failed with 0x%x", GetLastError());
			break;
		}

		EmptyClipboard();
		CloseClipboard();
		break;

	case WM_RENDERFORMAT:
		DEBUG_CLIPRDR("info: WM_RENDERFORMAT");

		// https://docs.microsoft.com/en-us/windows/win32/dataxchg/wm-renderformat?redirectedfrom=MSDN
		// to-do: ensure usage of 0
		if (cliprdr_send_data_request(0, clipboard, (UINT32)wParam) != 0)
		{
			DEBUG_CLIPRDR("error: cliprdr_send_data_request failed.");
			break;
		}

		if (!SetClipboardData((UINT)wParam, clipboard->hmem))
		{
			DEBUG_CLIPRDR("SetClipboardData failed with 0x%x", GetLastError());

			wf_cliprdr_clear_hmem_response(clipboard);
		}
		else
		{
			wf_cliprdr_forget_hmem_response(clipboard);
		}

		/* Note: GlobalFree() is not needed when success */
		break;

	case WM_DRAWCLIPBOARD:
		if (clipboard->legacyApi)
		{
			if ((GetClipboardOwner() != clipboard->hwnd) &&
				(S_FALSE == OleIsCurrentClipboard(clipboard->data_obj)))
			{
				cliprdr_send_format_list(clipboard, 0);
			}

			SendMessage(clipboard->hWndNextViewer, Msg, wParam, lParam);
		}

		break;

	case WM_CHANGECBCHAIN:
		if (clipboard->legacyApi)
		{
			HWND hWndCurrViewer = (HWND)wParam;
			HWND hWndNextViewer = (HWND)lParam;

			if (hWndCurrViewer == clipboard->hWndNextViewer)
				clipboard->hWndNextViewer = hWndNextViewer;
			else if (clipboard->hWndNextViewer)
				SendMessage(clipboard->hWndNextViewer, Msg, wParam, lParam);
		}

		break;

	case WM_CLIPRDR_MESSAGE:
		DEBUG_CLIPRDR("info: WM_CLIPRDR_MESSAGE");

		switch (wParam)
		{
		case OLE_SETCLIPBOARD:
		{
			LPDATAOBJECT offer = NULL;

			DEBUG_CLIPRDR("info: OLE_SETCLIPBOARD");

			if (clipboard->closing)
			{
				free((void *)lParam);
				break;
			}
			/* It takes the place of files that were still waiting. */
			wf_forget_unset_files(clipboard);
			if (wf_create_file_obj((UINT32 *)lParam, clipboard, &offer))
				wf_offer_files(clipboard, offer);
			free((void *)lParam);

			break;
		}

		case OLE_ANNOUNCEFILES:
			DEBUG_CLIPRDR("info: OLE_ANNOUNCEFILES");

			/* The files of one peer are not passed on to another. */
			if (!is_set_by_instance(clipboard))
				cliprdr_send_format_list(clipboard, (UINT32)lParam);

			break;

		case OLE_FORGET_UNSET:
			wf_forget_unset_files(clipboard);
			break;

		case OLE_EMPTYCLIPBOARD:
			DEBUG_CLIPRDR("info: OLE_EMPTYCLIPBOARD");

			if (clipboard->unset_obj != NULL &&
				((CliprdrDataObject *)clipboard->unset_obj)->m_connID == (UINT32)lParam)
			{
				wf_forget_unset_files(clipboard);
			}

			if (clipboard->data_obj != NULL &&
				((CliprdrDataObject *)clipboard->data_obj)->m_connID == (UINT32)lParam)
			{
				wf_do_empty_cliprdr(clipboard);
			}

			break;

		case DELAYED_RENDERING:
			FORMAT_IDS *format_ids = (FORMAT_IDS *)lParam;
			if (!try_open_clipboard(clipboard->hwnd))
			{
				// failed to open clipboard
				free(format_ids->formats);
				free(format_ids);
				break;
			}

			for (UINT32 i = 0; i < format_ids->size; ++i)
			{
				if (cliprdr_send_data_request(format_ids->connID, clipboard, format_ids->formats[i]) != 0)
				{
					DEBUG_CLIPRDR("error: cliprdr_send_data_request failed.");
					continue;
				}

				if (!SetClipboardData(format_ids->formats[i], clipboard->hmem))
				{
					printf("SetClipboardData failed with 0x%x\n", GetLastError());
					DEBUG_CLIPRDR("SetClipboardData failed with 0x%x", GetLastError());

					wf_cliprdr_clear_hmem_response(clipboard);
				}
				else
				{
					wf_cliprdr_forget_hmem_response(clipboard);
				}
			}

			if (!CloseClipboard() && GetLastError())
			{
				// failed to close clipboard?
			}

			free(format_ids->formats);
			free(format_ids);
			break;

		default:
			break;
		}

		break;

	case WM_TIMER:
		if (wParam == UNSET_FILES_TIMER)
		{
			IDataObject *offer = clipboard->unset_obj;
			DWORD number = GetClipboardSequenceNumber();

			/* Windows counts its changes also while the clipboard is closed to everybody, so a later copy shows.
			 * 0 means that it does not say, and then nothing is thrown away. */
			if (!offer || clipboard->closing ||
				(number != 0 && clipboard->unset_number != 0 && number != clipboard->unset_number))
				wf_forget_unset_files(clipboard);
			else
			{
				KillTimer(hWnd, UNSET_FILES_TIMER);
				clipboard->unset_obj = NULL;
				wf_offer_files(clipboard, offer);
			}
		}

		break;

	case WM_DESTROYCLIPBOARD:
		// to-do: clear clipboard data?
	case WM_ASKCBFORMATNAME:
	case WM_HSCROLLCLIPBOARD:
	case WM_PAINTCLIPBOARD:
	case WM_SIZECLIPBOARD:
	case WM_VSCROLLCLIPBOARD:
	default:
		return DefWindowProc(hWnd, Msg, wParam, lParam);
	}

	return 0;
}

static int create_cliprdr_window(wfClipboard *clipboard)
{
	WNDCLASSEX wnd_cls;
	ZeroMemory(&wnd_cls, sizeof(WNDCLASSEX));
	wnd_cls.cbSize = sizeof(WNDCLASSEX);
	wnd_cls.style = CS_OWNDC;
	wnd_cls.lpfnWndProc = cliprdr_proc;
	wnd_cls.cbClsExtra = 0;
	wnd_cls.cbWndExtra = 0;
	wnd_cls.hIcon = NULL;
	wnd_cls.hCursor = NULL;
	wnd_cls.hbrBackground = NULL;
	wnd_cls.lpszMenuName = NULL;
	wnd_cls.lpszClassName = _T("ClipboardHiddenMessageProcessor");
	wnd_cls.hInstance = GetModuleHandle(NULL);
	wnd_cls.hIconSm = NULL;
	RegisterClassEx(&wnd_cls);
	clipboard->hwnd =
		CreateWindowEx(WS_EX_LEFT, _T("ClipboardHiddenMessageProcessor"), _T("rdpclip"), 0, 0, 0, 0,
					   0, HWND_MESSAGE, NULL, GetModuleHandle(NULL), clipboard);

	if (!clipboard->hwnd)
	{
		DEBUG_CLIPRDR("error: CreateWindowEx failed with %x.", GetLastError());
		return -1;
	}

	return 0;
}

static DWORD WINAPI cliprdr_thread_func(LPVOID arg)
{
	int ret;
	MSG msg;
	BOOL mcode;
	wfClipboard *clipboard = (wfClipboard *)arg;
	clipboard->thread_id = GetCurrentThreadId();
	OleInitialize(0);

	ret = create_cliprdr_window(clipboard);
	SetEvent(clipboard->window_event);
	if (ret != 0)
	{
		OleUninitialize();
		DEBUG_CLIPRDR("error: create clipboard window failed.");
		return 0;
	}

	while ((mcode = GetMessage(&msg, 0, 0, 0)) != 0)
	{
		if (mcode == -1)
		{
			DEBUG_CLIPRDR("error: clipboard thread GetMessage failed.");
			break;
		}
		else
		{
			TranslateMessage(&msg);
			DispatchMessage(&msg);
		}
	}

	wf_forget_unset_files(clipboard);
	wf_do_empty_cliprdr(clipboard);
	OleUninitialize();
	return 0;
}

/* Puts the files of `offer`, which is ours, on the clipboard. A locked Windows lets no program at it, and nor
 * does one that holds it. Then they are kept and offered again until they get there, or are not wanted any
 * more. Only for the clipboard thread. */
static void wf_offer_files(wfClipboard *clipboard, IDataObject *offer)
{
	IDataObject *previous = clipboard->data_obj;
	DWORD number = GetClipboardSequenceNumber();

	if (OleSetClipboard(offer) == S_OK)
	{
		clipboard->data_obj = offer;
		wf_destroy_file_obj(previous);
		/* Withdrawing the previous offer may have cleared this since the peer copied. */
		clipboard->copied = TRUE;
		return;
	}
	/* The clipboard may still offer the previous files, so they stay ours to withdraw. */
	clipboard->unset_obj = offer;
	clipboard->unset_number = number;
	if (!SetTimer(clipboard->hwnd, UNSET_FILES_TIMER, UNSET_FILES_RETRY_MILLIS, NULL))
		wf_forget_unset_files(clipboard);
}

/* Only for the clipboard thread. */
static void wf_forget_unset_files(wfClipboard *clipboard)
{
	if (!clipboard->unset_obj)
		return;
	KillTimer(clipboard->hwnd, UNSET_FILES_TIMER);
	wf_destroy_file_obj(clipboard->unset_obj);
	clipboard->unset_obj = NULL;
}

static void free_file_list(wfFileList *list)
{
	size_t i;

	if (!list)
		return;

	for (i = 0; i < list->nFiles; i++)
	{
		free(list->file_names[i]);
		free(list->fileDescriptor[i]);
	}
	free(list->file_names);
	free(list->fileDescriptor);
	free(list);
}

static wfFileList *find_file_list(wfClipboard *clipboard, UINT32 connID)
{
	wfFileList *list;

	for (list = clipboard->file_lists; list; list = list->next)
	{
		if (list->connID == connID)
			return list;
	}
	return NULL;
}

/* Whoever takes it has to free it, or to put it back. */
static wfFileList *take_file_list(wfClipboard *clipboard, UINT32 connID)
{
	wfFileList **link;

	for (link = &clipboard->file_lists; *link; link = &(*link)->next)
	{
		if ((*link)->connID == connID)
		{
			wfFileList *list = *link;

			*link = list->next;
			list->next = NULL;
			return list;
		}
	}
	return NULL;
}

static void remove_file_list(wfClipboard *clipboard, UINT32 connID)
{
	wfFileList **link = &clipboard->file_lists;

	while (*link)
	{
		wfFileList *list = *link;
		if (list->connID == connID)
		{
			*link = list->next;
			free_file_list(list);
			return;
		}
		link = &list->next;
	}
}

static BOOL wf_cliprdr_get_file_contents(WCHAR *file_name, BYTE *buffer, LONG positionLow,
										 LONG positionHigh, DWORD nRequested, DWORD *puSize)
{
	BOOL res = FALSE;
	HANDLE hFile = NULL;
	DWORD nGet, rc;

	if (!file_name || !buffer || !puSize)
	{
		printf("get file contents Invalid Arguments.\n");
		return FALSE;
	}

	/* A log can be read while its program has it open. */
	hFile = CreateFileW(file_name, GENERIC_READ,
						FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL, OPEN_EXISTING,
						FILE_ATTRIBUTE_NORMAL | FILE_FLAG_BACKUP_SEMANTICS, NULL);

	if (hFile == INVALID_HANDLE_VALUE)
		return FALSE;

	rc = SetFilePointer(hFile, positionLow, &positionHigh, FILE_BEGIN);

	if (rc == INVALID_SET_FILE_POINTER)
		goto error;

	if (!ReadFile(hFile, buffer, nRequested, &nGet, NULL))
	{
		DEBUG_CLIPRDR("ReadFile failed with 0x%08lX.", GetLastError());
		goto error;
	}

	res = TRUE;
error:
	if (hFile)
	{
		if (!CloseHandle(hFile))
			res = FALSE;
	}

	if (res)
		*puSize = nGet;

	return res;
}

static BOOL wf_cliprdr_array_ensure_capacity(wfFileList *list)
{
	if (!list)
		return FALSE;

	if (list->nFiles >= WF_CLIPRDR_MAX_LOCAL_FILES)
		return FALSE;

	if (list->nFiles == list->file_array_size)
	{
		size_t old_size;
		size_t new_size;
		FILEDESCRIPTORW **new_fd;
		WCHAR **new_name;
		old_size = list->file_array_size;
		new_size = (list->file_array_size + 1) * 2;
		if (new_size > WF_CLIPRDR_MAX_LOCAL_FILES)
			new_size = WF_CLIPRDR_MAX_LOCAL_FILES;
		if (new_size <= old_size)
			return FALSE;
		new_fd = (FILEDESCRIPTORW **)realloc(list->fileDescriptor,
											 new_size * sizeof(FILEDESCRIPTORW *));

		if (new_fd)
			list->fileDescriptor = new_fd;

		new_name = (WCHAR **)realloc(list->file_names, new_size * sizeof(WCHAR *));

		if (new_name)
			list->file_names = new_name;

		if (!new_fd || !new_name)
			return FALSE;

		ZeroMemory(&list->fileDescriptor[old_size],
				   (new_size - old_size) * sizeof(FILEDESCRIPTORW *));
		ZeroMemory(&list->file_names[old_size],
				   (new_size - old_size) * sizeof(WCHAR *));
		list->file_array_size = new_size;
	}

	return TRUE;
}

/* See pcAddCopiedFile. */
static BOOL wf_cliprdr_add_file(void *context, const WCHAR *file, const WCHAR *name, DWORD attributes,
								UINT64 size, UINT64 written)
{
	wfFileList *list = (wfFileList *)context;
	FILEDESCRIPTORW *fd;
	WCHAR *place;

	if (wcslen(name) >= sizeof(fd->cFileName) / sizeof(fd->cFileName[0]))
		return FALSE;

	if (!wf_cliprdr_array_ensure_capacity(list))
		return FALSE;

	fd = (FILEDESCRIPTORW *)calloc(1, sizeof(FILEDESCRIPTORW));
	place = _wcsdup(file);

	if (!fd || !place)
	{
		free(fd);
		free(place);
		return FALSE;
	}

	// to-do: use `fd->dwFlags = FD_ATTRIBUTES | FD_FILESIZE | FD_WRITESTIME | FD_PROGRESSUI`.
	// We keep `fd->dwFlags = FD_ATTRIBUTES | FD_WRITESTIME | FD_PROGRESSUI` for compatibility.
	fd->dwFlags = FD_ATTRIBUTES | FD_WRITESTIME | FD_PROGRESSUI;
	fd->dwFileAttributes = attributes;
	fd->ftLastWriteTime.dwLowDateTime = (DWORD)(written & 0xFFFFFFFFu);
	fd->ftLastWriteTime.dwHighDateTime = (DWORD)(written >> 32);
	fd->nFileSizeLow = (DWORD)(size & 0xFFFFFFFFu);
	fd->nFileSizeHigh = (DWORD)(size >> 32);
	wcscpy_s(fd->cFileName, sizeof(fd->cFileName) / sizeof(fd->cFileName[0]), name);

	list->file_names[list->nFiles] = place;
	list->fileDescriptor[list->nFiles] = fd;
	list->nFiles++;
	return TRUE;
}

static UINT wf_cliprdr_send_client_capabilities(wfClipboard *clipboard)
{
	CLIPRDR_CAPABILITIES capabilities;
	CLIPRDR_GENERAL_CAPABILITY_SET generalCapabilitySet;

	if (!clipboard || !clipboard->context)
		return ERROR_INTERNAL_ERROR;

	// Ignore ClientCapabilities for now
	if (!clipboard->context->ClientCapabilities)
	{
		return CHANNEL_RC_OK;
	}

	capabilities.connID = 0;
	capabilities.cCapabilitiesSets = 1;
	capabilities.capabilitySets = (CLIPRDR_CAPABILITY_SET *)&(generalCapabilitySet);
	generalCapabilitySet.capabilitySetType = CB_CAPSTYPE_GENERAL;
	generalCapabilitySet.capabilitySetLength = 12;
	generalCapabilitySet.version = CB_CAPS_VERSION_2;
	generalCapabilitySet.generalFlags =
		CB_USE_LONG_FORMAT_NAMES | CB_STREAM_FILECLIP_ENABLED | CB_FILECLIP_NO_FILE_PATHS;
	return clipboard->context->ClientCapabilities(clipboard->context, &capabilities);
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT wf_cliprdr_monitor_ready(CliprdrClientContext *context,
									 const CLIPRDR_MONITOR_READY *monitorReady)
{
	UINT rc;
	wfClipboard *clipboard = (wfClipboard *)context->Custom;

	if (!context || !monitorReady)
		return ERROR_INTERNAL_ERROR;

	clipboard->sync = TRUE;
	rc = wf_cliprdr_send_client_capabilities(clipboard);

	if (rc != CHANNEL_RC_OK)
		return rc;

	return announce_cliprdr_files(context, monitorReady->connID) ? CHANNEL_RC_OK : ERROR_INTERNAL_ERROR;
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT wf_cliprdr_server_capabilities(CliprdrClientContext *context,
										   const CLIPRDR_CAPABILITIES *capabilities)
{
	UINT32 index;
	CLIPRDR_CAPABILITY_SET *capabilitySet;
	wfClipboard *clipboard = (wfClipboard *)context->Custom;

	if (!context || !capabilities)
		return ERROR_INTERNAL_ERROR;

	for (index = 0; index < capabilities->cCapabilitiesSets; index++)
	{
		capabilitySet = &(capabilities->capabilitySets[index]);

		if ((capabilitySet->capabilitySetType == CB_CAPSTYPE_GENERAL) &&
			(capabilitySet->capabilitySetLength >= CB_CAPSTYPE_GENERAL_LEN))
		{
			CLIPRDR_GENERAL_CAPABILITY_SET *generalCapabilitySet =
				(CLIPRDR_GENERAL_CAPABILITY_SET *)capabilitySet;
			clipboard->capabilities = generalCapabilitySet->generalFlags;
			break;
		}
	}

	return CHANNEL_RC_OK;
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT wf_cliprdr_server_format_list(CliprdrClientContext *context,
										  const CLIPRDR_FORMAT_LIST *formatList)
{
	UINT rc = ERROR_INTERNAL_ERROR;
	UINT32 i;
	formatMapping *mapping;
	CLIPRDR_FORMAT *format;
	wfClipboard *clipboard = NULL;

	if (!context || !formatList)
		return ERROR_INTERNAL_ERROR;
	
	clipboard = (wfClipboard *)context->Custom;
	if (!clipboard)
		return ERROR_INTERNAL_ERROR;

	if (!clear_format_map(clipboard))
		return ERROR_INTERNAL_ERROR;

	clipboard->copied = TRUE;

	for (i = 0; i < formatList->numFormats; i++)
	{
		if (!map_ensure_capacity(clipboard, clipboard->map_size + 1))
			return ERROR_OUTOFMEMORY;

		format = &(formatList->formats[i]);
		mapping = &(clipboard->format_mappings[clipboard->map_size]);
		mapping->remote_format_id = format->formatId;

		if (format->formatName)
		{
			int size = MultiByteToWideChar(CP_UTF8, 0, format->formatName,
										   strlen(format->formatName), NULL, 0);
			mapping->name = calloc(size + 1, sizeof(WCHAR));

			if (mapping->name)
			{
				MultiByteToWideChar(CP_UTF8, 0, format->formatName, strlen(format->formatName),
									mapping->name, size);
				mapping->local_format_id = RegisterClipboardFormatW((LPWSTR)mapping->name);
			}
		}
		else
		{
			mapping->name = NULL;
			mapping->local_format_id = mapping->remote_format_id;
		}

		clipboard->map_size++;
	}

	if (file_transferring(clipboard))
	{
		if (context->EnableFiles)
		{
			UINT32 *p_conn_id = (UINT32 *)calloc(1, sizeof(UINT32));
			if (p_conn_id) {
				*p_conn_id = formatList->connID;
				if (PostMessage(clipboard->hwnd, WM_CLIPRDR_MESSAGE, OLE_SETCLIPBOARD, p_conn_id))
					rc = CHANNEL_RC_OK;
				else
					free(p_conn_id);
			}
		}
		else
		{
			rc = CHANNEL_RC_OK;
		}
	}
	else
	{
		if (context->EnableOthers)
		{
			if (!try_open_clipboard(clipboard->hwnd))
				return CHANNEL_RC_OK; /* Ignore, other app holding clipboard */

			if (EmptyClipboard())
			{
				// Modified: do not apply delayed rendering
				// for (i = 0; i < (UINT32)clipboard->map_size; i++)
				//    SetClipboardData(clipboard->format_mappings[i].local_format_id, NULL);

				FORMAT_IDS *format_ids = (FORMAT_IDS *)calloc(1, sizeof(FORMAT_IDS));
				if (format_ids)
				{
					format_ids->connID = formatList->connID;
					format_ids->size = (UINT32)clipboard->map_size;
					format_ids->formats = (UINT32 *)calloc(format_ids->size, sizeof(UINT32));
					if (format_ids->formats)
					{
						for (i = 0; i < format_ids->size; ++i)
						{
							format_ids->formats[i] = clipboard->format_mappings[i].local_format_id;
						}
						if (PostMessage(clipboard->hwnd, WM_CLIPRDR_MESSAGE, DELAYED_RENDERING, format_ids))
						{
							rc = CHANNEL_RC_OK;
						}
						else
						{
							rc = ERROR_INTERNAL_ERROR;
						}
					}
					else
					{
						rc = ERROR_INTERNAL_ERROR;
					}
				}
				else
				{
					rc = ERROR_INTERNAL_ERROR;
				}
			}

			if (!CloseClipboard() && GetLastError())
				return ERROR_INTERNAL_ERROR;
		}
		else
		{
			rc = CHANNEL_RC_OK;
		}
	}

	return rc;
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT
wf_cliprdr_server_format_list_response(CliprdrClientContext *context,
									   const CLIPRDR_FORMAT_LIST_RESPONSE *formatListResponse)
{
	(void)context;
	(void)formatListResponse;

	if (formatListResponse->msgFlags != CB_RESPONSE_OK)
		return E_FAIL;

	return CHANNEL_RC_OK;
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT
wf_cliprdr_server_lock_clipboard_data(CliprdrClientContext *context,
									  const CLIPRDR_LOCK_CLIPBOARD_DATA *lockClipboardData)
{
	(void)context;
	(void)lockClipboardData;
	return CHANNEL_RC_OK;
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT
wf_cliprdr_server_unlock_clipboard_data(CliprdrClientContext *context,
										const CLIPRDR_UNLOCK_CLIPBOARD_DATA *unlockClipboardData)
{
	(void)context;
	(void)unlockClipboardData;
	return CHANNEL_RC_OK;
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT
wf_cliprdr_server_format_data_request(CliprdrClientContext *context,
									  const CLIPRDR_FORMAT_DATA_REQUEST *formatDataRequest)
{
	UINT rc = ERROR_SUCCESS;
	size_t size = 0;
	void *buff = NULL;
	UINT32 requestedFormatId;
	CLIPRDR_FORMAT_DATA_RESPONSE response;
	wfClipboard *clipboard = NULL;
	wfFileList *list = NULL;

	if (!context || !formatDataRequest)
	{
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	clipboard = (wfClipboard *)context->Custom;

	if (!clipboard)
	{
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	requestedFormatId = formatDataRequest->requestedFormatId;
	list = formatDataRequest->isRepeated ? take_file_list(clipboard, formatDataRequest->connID) : NULL;
	/* The answer replaces the connection's list. If it fails, there is none. */
	remove_file_list(clipboard, formatDataRequest->connID);

	if (requestedFormatId == RegisterClipboardFormat(CFSTR_FILEDESCRIPTORW) && list)
	{
		/* Nothing else was copied since then. A look into the folders could give each file another place, and an answer that comes
		 * late may be taken for the one to this question. */
		size_t i;
		FILEGROUPDESCRIPTORW *groupDsc = NULL;

		if (wf_cliprdr_file_group_descriptor_response_size(list->nFiles, &size))
			groupDsc = (FILEGROUPDESCRIPTORW *)malloc(size);
		if (!groupDsc)
		{
			rc = ERROR_INTERNAL_ERROR;
			goto exit;
		}
		groupDsc->cItems = (UINT)list->nFiles;
		for (i = 0; i < list->nFiles; i++)
			groupDsc->fgd[i] = *list->fileDescriptor[i];
		buff = groupDsc;
		list->next = clipboard->file_lists;
		clipboard->file_lists = list;
		list = NULL;
	}
	else if (requestedFormatId == RegisterClipboardFormat(CFSTR_FILEDESCRIPTORW))
	{
		size_t i;
		BOOL listed;
		HRESULT result;
		LPDATAOBJECT dataObj = NULL;
		FORMATETC format_etc;
		STGMEDIUM stg_medium;
		void *dropFiles;
		FILEGROUPDESCRIPTORW *groupDsc;
		result = OleGetClipboard(&dataObj);

		if (FAILED(result))
		{
			rc = ERROR_INTERNAL_ERROR;
			goto exit;
		}

		ZeroMemory(&format_etc, sizeof(FORMATETC));
		ZeroMemory(&stg_medium, sizeof(STGMEDIUM));
		/* get DROPFILES struct from OLE */
		format_etc.cfFormat = CF_HDROP;
		format_etc.tymed = TYMED_HGLOBAL;
		format_etc.dwAspect = 1;
		format_etc.lindex = -1;
		result = IDataObject_GetData(dataObj, &format_etc, &stg_medium);

		if (FAILED(result))
		{
			rc = ERROR_INTERNAL_ERROR;
			IDataObject_Release(dataObj);
			goto exit;
		}

		dropFiles = stg_medium.tymed == TYMED_HGLOBAL ? GlobalLock(stg_medium.hGlobal) : NULL;

		if (!dropFiles)
		{
			ReleaseStgMedium(&stg_medium);
			IDataObject_Release(dataObj);
			rc = ERROR_INTERNAL_ERROR;
			goto exit;
		}

		list = (wfFileList *)calloc(1, sizeof(wfFileList));
		if (!list)
		{
			rc = ERROR_INTERNAL_ERROR;
			GlobalUnlock(stg_medium.hGlobal);
			ReleaseStgMedium(&stg_medium);
			IDataObject_Release(dataObj);
			goto exit;
		}
		list->connID = formatDataRequest->connID;

		listed = clipboard->context->ListCopiedFiles(list->connID, dropFiles, GlobalSize(stg_medium.hGlobal), list,
													 wf_cliprdr_add_file);

		GlobalUnlock(stg_medium.hGlobal);
		ReleaseStgMedium(&stg_medium);
		if (!listed || !wf_cliprdr_file_group_descriptor_response_size(list->nFiles, &size))
		{
			rc = ERROR_INTERNAL_ERROR;
			IDataObject_Release(dataObj);
			goto exit;
		}
		groupDsc = (FILEGROUPDESCRIPTORW *)malloc(size);

		if (groupDsc)
		{
			groupDsc->cItems = (UINT)list->nFiles;

			for (i = 0; i < list->nFiles; i++)
			{
				groupDsc->fgd[i] = *list->fileDescriptor[i];
			}

			buff = groupDsc;

			list->next = clipboard->file_lists;
			clipboard->file_lists = list;
			list = NULL;
		}
		else
		{
			rc = ERROR_INTERNAL_ERROR;
			IDataObject_Release(dataObj);
			goto exit;
		}

		IDataObject_Release(dataObj);
		rc = ERROR_SUCCESS;
	}
	else
	{
		/* Only the file list is offered to a peer. No other clipboard format may be read for one. */
		rc = ERROR_INTERNAL_ERROR;
	}

exit:
	if (clipboard && formatDataRequest)
	{
		if (rc == ERROR_SUCCESS)
		{
			response.msgFlags = CB_RESPONSE_OK;
		}
		else
		{
			response.msgFlags = CB_RESPONSE_FAIL;
		}
		response.connID = formatDataRequest->connID;
		response.dataLen = buff ? (UINT32)size : 0;
		response.requestedFormatData = (BYTE *)buff;
		if (ERROR_SUCCESS != clipboard->context->ClientFormatDataResponse(clipboard->context, &response))
		{
			// CAUTION: if failed to send, server will wait a long time, default 30 seconds.
		}
	}

	if (buff)
	{
		free(buff);
	}
	free_file_list(list);
	return rc;
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT
wf_cliprdr_server_format_data_response(CliprdrClientContext *context,
									   const CLIPRDR_FORMAT_DATA_RESPONSE *formatDataResponse)
{
	UINT rc = ERROR_INTERNAL_ERROR;
	BYTE *data;
	HANDLE hMem;
	wfClipboard *clipboard = NULL;

	if (!context || !formatDataResponse)
		return ERROR_INTERNAL_ERROR;

	clipboard = (wfClipboard *)context->Custom;
	if (!clipboard)
		return ERROR_INTERNAL_ERROR;

	AcquireSRWLockExclusive(&clipboard->response_lock);
	if (!clipboard->format_data_pending ||
		clipboard->format_data_conn_id != formatDataResponse->connID)
	{
		/* Nothing is waiting for this answer, and the buffer may be in use by a paste. */
		ReleaseSRWLockExclusive(&clipboard->response_lock);
		return CHANNEL_RC_OK;
	}
	clipboard->format_data_pending = FALSE;

	do
	{
		wf_cliprdr_clear_hmem_response(clipboard);

		if (formatDataResponse->msgFlags != CB_RESPONSE_OK)
		{
			/* The peer could not answer. The paste sees that as an empty buffer. */
			rc = CHANNEL_RC_OK;
			break;
		}

		if (formatDataResponse->dataLen > WF_CLIPRDR_MAX_FORMAT_DATA_BYTES ||
			(formatDataResponse->dataLen > 0 && !formatDataResponse->requestedFormatData))
		{
			rc = ERROR_INTERNAL_ERROR;
			break;
		}

		hMem = GlobalAlloc(GMEM_MOVEABLE, formatDataResponse->dataLen);
		if (!hMem)
		{
			rc = ERROR_INTERNAL_ERROR;
			break;
		}

		data = (BYTE *)GlobalLock(hMem);
		if (!data)
		{
			GlobalFree(hMem);
			rc = ERROR_INTERNAL_ERROR;
			break;
		}

		CopyMemory(data, formatDataResponse->requestedFormatData, formatDataResponse->dataLen);

		if (!GlobalUnlock(hMem) && GetLastError())
		{
			GlobalFree(hMem);
			rc = ERROR_INTERNAL_ERROR;
			break;
		}

		clipboard->hmem_data_len = formatDataResponse->dataLen;
		clipboard->hmem = hMem;
		rc = CHANNEL_RC_OK;
	} while (0);

	if (!SetEvent(clipboard->formatDataRespEvent))
	{
		// If failed to set event, set flag to indicate the event is received.
		DEBUG_CLIPRDR("wf_cliprdr_server_format_data_response(), SetEvent failed with 0x%x", GetLastError());
		clipboard->formatDataRespReceived = TRUE;
		rc = ERROR_INTERNAL_ERROR;
	}
	ReleaseSRWLockExclusive(&clipboard->response_lock);
	return rc;
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT
wf_cliprdr_server_file_contents_request(CliprdrClientContext *context,
										const CLIPRDR_FILE_CONTENTS_REQUEST *fileContentsRequest)
{
	DWORD uSize = 0;
	BYTE *pData = NULL;
	wfClipboard *clipboard = NULL;
	wfFileList *list = NULL;
	UINT rc = ERROR_INTERNAL_ERROR;
	UINT sRc = CHANNEL_RC_OK;
	UINT32 cbRequested;

	if (!context || !fileContentsRequest)
	{
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	clipboard = (wfClipboard *)context->Custom;

	if (!clipboard)
	{
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	// If the clipboard is set by the instance, or the file descriptor is from remote,
	// we should not process the request.
	// Because this may be the following cases:
	// 1. `A` -> `B`, `C`
	// 2. Copy in `A`
	// 3. Copy in `B`
	// 4. Paste in `C`
	// In this case, `C` should not get the file content from `A`. The clipboard is set by `B`.
	//
	// Or
	// 1. `B` -> `A` -> `C`
	// 2. Copy in `A`
	// 2. Copy in `B`
	// 3. Paste in `C`
	// In this case, `C` should not get the file content from `A`. The clipboard is set by `B`.
	//
	// We can simply notify `C` to clear the clipboard when `A` received copy message from `B`,
	// if connections are in the same process.
	// But if connections are in different processes, it is not easy to notify the other process.
	// So we just ignore the request from `C` in this case.
	if (is_set_by_instance(clipboard) || is_file_descriptor_from_remote()) {
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	if (fileContentsRequest->dwFlags != FILECONTENTS_SIZE &&
		fileContentsRequest->dwFlags != FILECONTENTS_RANGE) {
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	if (fileContentsRequest->dwFlags == FILECONTENTS_RANGE &&
		fileContentsRequest->cbRequested > WF_CLIPRDR_MAX_FILE_CONTENTS_BYTES) {
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	list = find_file_list(clipboard, fileContentsRequest->connID);
	if (!list || list->nFiles <= fileContentsRequest->listIndex)
	{
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	cbRequested = fileContentsRequest->cbRequested;
	if (fileContentsRequest->dwFlags == FILECONTENTS_SIZE)
		cbRequested = sizeof(UINT64);

	pData = (BYTE *)calloc(1, cbRequested);

	if (!pData)
	{
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	/* Always the listed path: the clipboard may already hold something this peer was not offered. */
	if (fileContentsRequest->dwFlags == FILECONTENTS_SIZE)
	{
		*((UINT32 *)&pData[0]) = list->fileDescriptor[fileContentsRequest->listIndex]->nFileSizeLow;
		*((UINT32 *)&pData[4]) = list->fileDescriptor[fileContentsRequest->listIndex]->nFileSizeHigh;
		uSize = cbRequested;
	}
	else if (!wf_cliprdr_get_file_contents(
				 list->file_names[fileContentsRequest->listIndex], pData,
				 fileContentsRequest->nPositionLow, fileContentsRequest->nPositionHigh, cbRequested,
				 &uSize))
	{
		printf("get file contents failed.\n");
		rc = ERROR_INTERNAL_ERROR;
		goto exit;
	}

	rc = CHANNEL_RC_OK;
exit:

	if (rc != CHANNEL_RC_OK)
	{
		uSize = 0;
	}

	if (uSize == 0)
	{
		if (pData)
		{
			free(pData);
			pData = NULL;
		}
	}

	if (clipboard && fileContentsRequest)
	{
		sRc =
			cliprdr_send_response_filecontents(
				clipboard,
				fileContentsRequest->connID,
				rc == CHANNEL_RC_OK ? CB_RESPONSE_OK : CB_RESPONSE_FAIL,
				fileContentsRequest->streamId,
				uSize,
				pData);
	}
	(void)sRc;

	if (pData)
	{
		free(pData);
	}

	// if (sRc != CHANNEL_RC_OK)
	//     return sRc;

	return rc;
}

/**
 * Function description
 *
 * @return 0 on success, otherwise a Win32 error code
 */
static UINT
wf_cliprdr_server_file_contents_response(CliprdrClientContext *context,
										 const CLIPRDR_FILE_CONTENTS_RESPONSE *fileContentsResponse)
{
	wfClipboard *clipboard = NULL;
	UINT rc = ERROR_INTERNAL_ERROR;

	if (!context || !fileContentsResponse)
		return ERROR_INTERNAL_ERROR;

	clipboard = (wfClipboard *)context->Custom;
	if (!clipboard)
		return ERROR_INTERNAL_ERROR;

	AcquireSRWLockExclusive(&clipboard->response_lock);
	if (!clipboard->file_contents_pending ||
		clipboard->file_contents_conn_id != fileContentsResponse->connID ||
		clipboard->file_contents_stream_id != fileContentsResponse->streamId)
	{
		/* Nothing is waiting for this answer, and the buffer may be in use by a paste. */
		ReleaseSRWLockExclusive(&clipboard->response_lock);
		return CHANNEL_RC_OK;
	}
	clipboard->file_contents_pending = FALSE;

	do
	{
		wf_cliprdr_clear_file_response(clipboard);

		if (fileContentsResponse->msgFlags != CB_RESPONSE_OK)
		{
			/* The peer could not answer. The paste sees that as an empty buffer. */
			clipboard->req_f_refused = TRUE;
			rc = CHANNEL_RC_OK;
			break;
		}

		if (fileContentsResponse->cbRequested > WF_CLIPRDR_MAX_FILE_CONTENTS_BYTES ||
			(fileContentsResponse->cbRequested > 0 && !fileContentsResponse->requestedData))
		{
			rc = ERROR_INTERNAL_ERROR;
			break;
		}

		clipboard->req_fsize = fileContentsResponse->cbRequested;
		clipboard->req_fdata = (char *)malloc(fileContentsResponse->cbRequested);
		if (!clipboard->req_fdata)
		{
			rc = ERROR_INTERNAL_ERROR;
			break;
		}

		CopyMemory(clipboard->req_fdata, fileContentsResponse->requestedData,
				   fileContentsResponse->cbRequested);

		rc = CHANNEL_RC_OK;
	} while (0);

	if (!SetEvent(clipboard->req_fevent))
	{
		// If failed to set event, set flag to indicate the event is received.
		DEBUG_CLIPRDR("wf_cliprdr_server_file_contents_response(), SetEvent failed with 0x%x", GetLastError());
		clipboard->req_f_received = TRUE;
	}
	ReleaseSRWLockExclusive(&clipboard->response_lock);
	return rc;
}

/* OleSetClipboard offers data_obj through a window it creates on the calling thread, and the clipboard
 * thread offers nothing else. OleIsCurrentClipboard would answer only on that thread. */
BOOL is_set_by_instance(wfClipboard *clipboard)
{
	HWND owner = GetClipboardOwner();

	return owner && clipboard->thread_id &&
		   GetWindowThreadProcessId(owner, NULL) == clipboard->thread_id;
}

BOOL is_file_descriptor_from_remote()
{
	UINT fsid = 0;
	if (IsClipboardFormatAvailable(CF_HDROP)) {
		return FALSE;
	}
	fsid = RegisterClipboardFormat(CFSTR_FILEDESCRIPTORW);
	if (IsClipboardFormatAvailable(fsid)) {
		return TRUE;
	}
	return FALSE;
}

/* The context calls wf_cliprdr_uninit exactly once when it is dropped, whether or not this succeeds. */
BOOL wf_cliprdr_init(wfClipboard *clipboard, CliprdrClientContext *cliprdr)
{
	if (!clipboard || !cliprdr)
		return FALSE;

	ZeroMemory(clipboard, sizeof(*clipboard));
	InitializeSRWLock(&clipboard->response_lock);
	clipboard->context = cliprdr;
	clipboard->map_capacity = 32;
	clipboard->hUser32 = LoadLibraryA("user32.dll");

	if (clipboard->hUser32)
	{
		clipboard->AddClipboardFormatListener = (fnAddClipboardFormatListener)GetProcAddress(
			clipboard->hUser32, "AddClipboardFormatListener");
		clipboard->RemoveClipboardFormatListener = (fnRemoveClipboardFormatListener)GetProcAddress(
			clipboard->hUser32, "RemoveClipboardFormatListener");
		clipboard->GetUpdatedClipboardFormats = (fnGetUpdatedClipboardFormats)GetProcAddress(
			clipboard->hUser32, "GetUpdatedClipboardFormats");
	}

	if (!(clipboard->hUser32 && clipboard->AddClipboardFormatListener &&
		  clipboard->RemoveClipboardFormatListener && clipboard->GetUpdatedClipboardFormats))
		clipboard->legacyApi = TRUE;

	if (!(clipboard->format_mappings =
			  (formatMapping *)calloc(clipboard->map_capacity, sizeof(formatMapping))))
		return FALSE;

	if (!(clipboard->formatDataRespEvent = CreateEvent(NULL, TRUE, FALSE, NULL)))
		return FALSE;

	if (!(clipboard->req_fevent = CreateEvent(NULL, TRUE, FALSE, NULL)))
		return FALSE;

	if (!(clipboard->window_event = CreateEvent(NULL, TRUE, FALSE, NULL)))
		return FALSE;

	if (!(clipboard->thread = CreateThread(NULL, 0, cliprdr_thread_func, clipboard, 0, NULL)))
		return FALSE;

	/* Only a message to its window ends the thread, so uninit must never run before there is one. */
	WaitForSingleObject(clipboard->window_event, INFINITE);
	if (!clipboard->hwnd)
		return FALSE;

	cliprdr->MonitorReady = wf_cliprdr_monitor_ready;
	cliprdr->ServerCapabilities = wf_cliprdr_server_capabilities;
	cliprdr->ServerFormatList = wf_cliprdr_server_format_list;
	cliprdr->ServerFormatListResponse = wf_cliprdr_server_format_list_response;
	cliprdr->ServerLockClipboardData = wf_cliprdr_server_lock_clipboard_data;
	cliprdr->ServerUnlockClipboardData = wf_cliprdr_server_unlock_clipboard_data;
	cliprdr->ServerFormatDataRequest = wf_cliprdr_server_format_data_request;
	cliprdr->ServerFormatDataResponse = wf_cliprdr_server_format_data_response;
	cliprdr->ServerFileContentsRequest = wf_cliprdr_server_file_contents_request;
	cliprdr->ServerFileContentsResponse = wf_cliprdr_server_file_contents_response;
	cliprdr->Custom = (void *)clipboard;
	return TRUE;
}

BOOL wf_cliprdr_uninit(wfClipboard *clipboard, CliprdrClientContext *cliprdr)
{
	if (!clipboard || !cliprdr)
		return FALSE;

	clipboard->copied = FALSE;
	cliprdr->Custom = NULL;
	/* Ends a paste that is waiting for a peer. The thread then empties the clipboard and returns. */
	clipboard->closing = TRUE;

	if (clipboard->thread)
	{
		/* A peer can fill the queue while a paste waits. Then posting fails until the thread, which
		 * no longer waits for anyone, has made room. */
		while (clipboard->hwnd && !PostMessage(clipboard->hwnd, WM_QUIT, 0, 0) &&
			   WaitForSingleObject(clipboard->thread, 10) == WAIT_TIMEOUT)
			;
		WaitForSingleObject(clipboard->thread, INFINITE);
		CloseHandle(clipboard->thread);
	}

	/* An answer that came after its paste gave up. */
	wf_cliprdr_clear_hmem_response(clipboard);
	wf_cliprdr_clear_file_response(clipboard);

	if (clipboard->window_event)
		CloseHandle(clipboard->window_event);

	if (clipboard->formatDataRespEvent)
		CloseHandle(clipboard->formatDataRespEvent);

	if (clipboard->req_fevent)
		CloseHandle(clipboard->req_fevent);

	while (clipboard->file_lists)
		remove_file_list(clipboard, clipboard->file_lists->connID);
	clear_format_map(clipboard);
	free(clipboard->format_mappings);
	return TRUE;
}

wfClipboard clipboard;

BOOL init_cliprdr(CliprdrClientContext *context)
{
	return wf_cliprdr_init(&clipboard, context);
}

BOOL uninit_cliprdr(CliprdrClientContext *context)
{
	return wf_cliprdr_uninit(&clipboard, context);
}

/* Tells one connection about files that were copied before it was there. Only the thread of the window can
 * say whose files the clipboard holds. */
BOOL announce_cliprdr_files(CliprdrClientContext *context, UINT32 connID)
{
	wfClipboard *clipboard = context ? (wfClipboard *)context->Custom : NULL;

	if (!clipboard || !clipboard->hwnd || connID == 0)
		return FALSE;

	return PostMessage(clipboard->hwnd, WM_CLIPRDR_MESSAGE, OLE_ANNOUNCEFILES, (LPARAM)connID);
}

/* A newer clip has come some other way, so files that still wait for the clipboard are not wanted. */
BOOL forget_unset_cliprdr(CliprdrClientContext *context)
{
	wfClipboard *clipboard = context ? (wfClipboard *)context->Custom : NULL;

	if (!clipboard || !clipboard->hwnd)
		return FALSE;

	return PostMessage(clipboard->hwnd, WM_CLIPRDR_MESSAGE, OLE_FORGET_UNSET, 0);
}

/* Withdraws the files of one connection from the clipboard, if they are what it holds. */
BOOL empty_cliprdr(CliprdrClientContext *context, UINT32 connID)
{
	wfClipboard *clipboard = NULL;

	if (!context)
	{
		return FALSE;
	}
	if (connID == 0)
	{
		return TRUE;
	}

	clipboard = (wfClipboard *)context->Custom;
	if (!clipboard || !clipboard->hwnd)
	{
		return FALSE;
	}

	return PostMessage(clipboard->hwnd, WM_CLIPRDR_MESSAGE, OLE_EMPTYCLIPBOARD, (LPARAM)connID);
}

void release_cliprdr_files(CliprdrClientContext *context, UINT32 connID)
{
	if (context && context->Custom)
		remove_file_list((wfClipboard *)context->Custom, connID);
}

/* Only for the clipboard thread, which owns data_obj. */
BOOL wf_do_empty_cliprdr(wfClipboard *clipboard)
{
	BOOL rc = TRUE;

	if (!clipboard || !clipboard->data_obj)
	{
		return TRUE;
	}

	clipboard->copied = FALSE;

	if (try_open_clipboard(clipboard->hwnd))
	{
		/* The local user may have copied something since, and that is not ours to discard. */
		if (is_set_by_instance(clipboard) && !EmptyClipboard())
		{
			rc = FALSE;
		}

		if (!CloseClipboard())
		{
			// critical error!!!
		}
	}
	else
	{
		DEBUG_CLIPRDR("OpenClipboard failed with 0x%x", GetLastError());
		rc = FALSE;
	}

	wf_destroy_file_obj(clipboard->data_obj);
	clipboard->data_obj = NULL;
	return rc;
}
