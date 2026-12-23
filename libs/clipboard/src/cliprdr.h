#ifndef WF_CLIPRDR_H__
#define WF_CLIPRDR_H__

#ifdef __cplusplus
extern "C"
{
#endif

    typedef signed char INT8, *PINT8;
    typedef signed short INT16, *PINT16;
    typedef signed int INT32, *PINT32;
    typedef unsigned char UINT8, *PUINT8;
    typedef unsigned short UINT16, *PUINT16;
    typedef unsigned int UINT32, *PUINT32;
    typedef unsigned int UINT;
    typedef int BOOL;
    typedef unsigned char BYTE;

    /* Copies an answer to a request for a piece of a file, unless its length does not fit (pasted_range.rs). */
    extern int cliprdr_take_range(const void *answer, UINT32 length, void *room, UINT32 space, unsigned long long rest_of_file);
    /* Whether another piece of an answer has come from this connection since the last call (pasted_range.rs). */
    extern int cliprdr_answer_is_coming(UINT32 connID);
    /* What a paste by the shell cannot bring (pastes.rs, which tells the user): a file that the other computer cannot read, only the
     * end of it, one that has become shorter, or all that it no longer offers. */
#define CLIPRDR_FILE_UNREADABLE 0
#define CLIPRDR_FILE_BROKEN_OFF 1
#define CLIPRDR_FILE_SHORTER 2
#define CLIPRDR_FILE_NOT_OFFERED 3
    extern void cliprdr_paste_begins(UINT32 connID);
    extern void cliprdr_paste_ends(UINT32 connID);
    /* `name` ends with a zero or after `units`. */
    extern void cliprdr_file_is_missing(UINT32 connID, const WCHAR *name, UINT32 units, int why);
    /* A request for content names a file only by its place in the list that the other computer was asked for last. Each question
     * has another number. */
    extern void cliprdr_list_is_asked(UINT32 connID, UINT32 list);
    extern int cliprdr_list_is_in_force(UINT32 connID, UINT32 list);
    extern void cliprdr_list_is_gone(UINT32 connID, UINT32 list);
    /* False: the other computer has held the shell for too long with answers that hardly bring anything. */
    extern int cliprdr_piece_came_in_time(UINT32 connID, UINT32 size, unsigned long long millis);
    /* Gets `length` bytes of a file from `offset` on, or fewer at its end. False: there was no fitting answer. */
    typedef int (*pcReadPiece)(void *paste, unsigned long long offset, UINT32 length, void *room, UINT32 *taken);
    /* Fills `room` with as many pieces as it needs, none longer than what a peer serves (pasted_range.rs). */
    extern int cliprdr_read_pieces(void *paste, pcReadPiece read_piece, unsigned long long offset, unsigned long long rest_of_file,
                                   void *room, UINT32 space, UINT32 *taken);

/* Clipboard Messages */
#define DEFINE_CLIPRDR_HEADER_COMMON() \
    UINT32 connID;                     \
    UINT16 msgType;                    \
    UINT16 msgFlags;                   \
    UINT32 dataLen

    struct _CLIPRDR_HEADER
    {
        DEFINE_CLIPRDR_HEADER_COMMON();
    };
    typedef struct _CLIPRDR_HEADER CLIPRDR_HEADER;

    struct _CLIPRDR_CAPABILITY_SET
    {
        UINT16 capabilitySetType;
        UINT16 capabilitySetLength;
    };
    typedef struct _CLIPRDR_CAPABILITY_SET CLIPRDR_CAPABILITY_SET;

    struct _CLIPRDR_GENERAL_CAPABILITY_SET
    {
        UINT16 capabilitySetType;
        UINT16 capabilitySetLength;

        UINT32 version;
        UINT32 generalFlags;
    };
    typedef struct _CLIPRDR_GENERAL_CAPABILITY_SET CLIPRDR_GENERAL_CAPABILITY_SET;

    struct _CLIPRDR_CAPABILITIES
    {
        DEFINE_CLIPRDR_HEADER_COMMON();

        UINT32 cCapabilitiesSets;
        CLIPRDR_CAPABILITY_SET *capabilitySets;
    };
    typedef struct _CLIPRDR_CAPABILITIES CLIPRDR_CAPABILITIES;

    struct _CLIPRDR_MONITOR_READY
    {
        DEFINE_CLIPRDR_HEADER_COMMON();
    };
    typedef struct _CLIPRDR_MONITOR_READY CLIPRDR_MONITOR_READY;

    struct _CLIPRDR_TEMP_DIRECTORY
    {
        DEFINE_CLIPRDR_HEADER_COMMON();

        char szTempDir[520];
    };
    typedef struct _CLIPRDR_TEMP_DIRECTORY CLIPRDR_TEMP_DIRECTORY;

    struct _CLIPRDR_FORMAT
    {
        UINT32 formatId;
        char *formatName;
    };
    typedef struct _CLIPRDR_FORMAT CLIPRDR_FORMAT;

    struct _CLIPRDR_FORMAT_LIST
    {
        DEFINE_CLIPRDR_HEADER_COMMON();

        UINT32 numFormats;
        CLIPRDR_FORMAT *formats;
    };
    typedef struct _CLIPRDR_FORMAT_LIST CLIPRDR_FORMAT_LIST;

    struct _CLIPRDR_FORMAT_LIST_RESPONSE
    {
        DEFINE_CLIPRDR_HEADER_COMMON();
    };
    typedef struct _CLIPRDR_FORMAT_LIST_RESPONSE CLIPRDR_FORMAT_LIST_RESPONSE;

    struct _CLIPRDR_LOCK_CLIPBOARD_DATA
    {
        DEFINE_CLIPRDR_HEADER_COMMON();

        UINT32 clipDataId;
    };
    typedef struct _CLIPRDR_LOCK_CLIPBOARD_DATA CLIPRDR_LOCK_CLIPBOARD_DATA;

    struct _CLIPRDR_UNLOCK_CLIPBOARD_DATA
    {
        DEFINE_CLIPRDR_HEADER_COMMON();

        UINT32 clipDataId;
    };
    typedef struct _CLIPRDR_UNLOCK_CLIPBOARD_DATA CLIPRDR_UNLOCK_CLIPBOARD_DATA;

    struct _CLIPRDR_FORMAT_DATA_REQUEST
    {
        DEFINE_CLIPRDR_HEADER_COMMON();

        UINT32 requestedFormatId;
        /* Of a host: nothing was copied since it has answered the same question of this connection. */
        BOOL isRepeated;
    };
    typedef struct _CLIPRDR_FORMAT_DATA_REQUEST CLIPRDR_FORMAT_DATA_REQUEST;

    struct _CLIPRDR_FORMAT_DATA_RESPONSE
    {
        DEFINE_CLIPRDR_HEADER_COMMON();

        const BYTE *requestedFormatData;
    };
    typedef struct _CLIPRDR_FORMAT_DATA_RESPONSE CLIPRDR_FORMAT_DATA_RESPONSE;

    struct _CLIPRDR_FILE_CONTENTS_REQUEST
    {
        DEFINE_CLIPRDR_HEADER_COMMON();

        UINT32 streamId;
        UINT32 listIndex;
        UINT32 dwFlags;
        UINT32 nPositionLow;
        UINT32 nPositionHigh;
        UINT32 cbRequested;
        BOOL haveClipDataId;
        UINT32 clipDataId;
    };
    typedef struct _CLIPRDR_FILE_CONTENTS_REQUEST CLIPRDR_FILE_CONTENTS_REQUEST;

    struct _CLIPRDR_FILE_CONTENTS_RESPONSE
    {
        DEFINE_CLIPRDR_HEADER_COMMON();

        UINT32 streamId;
        UINT32 cbRequested;
        const BYTE *requestedData;
    };
    typedef struct _CLIPRDR_FILE_CONTENTS_RESPONSE CLIPRDR_FILE_CONTENTS_RESPONSE;

    typedef struct _cliprdr_client_context CliprdrClientContext;

    struct _NOTIFICATION_MESSAGE
    {
        // 0 - info, 1 - warning, 2 - error
        UINT32 type;
        char *msg;
        char *details;
    };
    typedef struct _NOTIFICATION_MESSAGE NOTIFICATION_MESSAGE;

    typedef UINT (*pcCliprdrServerCapabilities)(CliprdrClientContext *context,
                                                const CLIPRDR_CAPABILITIES *capabilities);
    typedef UINT (*pcCliprdrClientCapabilities)(CliprdrClientContext *context,
                                                const CLIPRDR_CAPABILITIES *capabilities);
    typedef UINT (*pcCliprdrMonitorReady)(CliprdrClientContext *context,
                                          const CLIPRDR_MONITOR_READY *monitorReady);
    typedef UINT (*pcCliprdrTempDirectory)(CliprdrClientContext *context,
                                           const CLIPRDR_TEMP_DIRECTORY *tempDirectory);

    typedef UINT (*pcNotifyClipboardMsg)(UINT32 connID, const NOTIFICATION_MESSAGE *msg);

    /* Adds a file to the list of a connection. `file` is its place here and `name` its path in the paste. */
    typedef BOOL (*pcAddCopiedFile)(void *list, const WCHAR *file, const WCHAR *name,
                                    DWORD attributes, UINT64 size, UINT64 written);
    /* Lists the copied files, and folders with what is in them. `dropFiles` is the DROPFILES of any program, and
     * `size` what was allocated for it. */
    typedef BOOL (*pcListCopiedFiles)(UINT32 connID, const void *dropFiles, size_t size, void *list,
                                      pcAddCopiedFile add);

    typedef UINT (*pcCliprdrClientFormatList)(CliprdrClientContext *context,
                                              const CLIPRDR_FORMAT_LIST *formatList);
    typedef UINT (*pcCliprdrServerFormatList)(CliprdrClientContext *context,
                                              const CLIPRDR_FORMAT_LIST *formatList);
    typedef UINT (*pcCliprdrClientFormatListResponse)(
        CliprdrClientContext *context, const CLIPRDR_FORMAT_LIST_RESPONSE *formatListResponse);
    typedef UINT (*pcCliprdrServerFormatListResponse)(
        CliprdrClientContext *context, const CLIPRDR_FORMAT_LIST_RESPONSE *formatListResponse);
    typedef UINT (*pcCliprdrClientLockClipboardData)(
        CliprdrClientContext *context, const CLIPRDR_LOCK_CLIPBOARD_DATA *lockClipboardData);
    typedef UINT (*pcCliprdrServerLockClipboardData)(
        CliprdrClientContext *context, const CLIPRDR_LOCK_CLIPBOARD_DATA *lockClipboardData);
    typedef UINT (*pcCliprdrClientUnlockClipboardData)(
        CliprdrClientContext *context, const CLIPRDR_UNLOCK_CLIPBOARD_DATA *unlockClipboardData);
    typedef UINT (*pcCliprdrServerUnlockClipboardData)(
        CliprdrClientContext *context, const CLIPRDR_UNLOCK_CLIPBOARD_DATA *unlockClipboardData);
    typedef UINT (*pcCliprdrClientFormatDataRequest)(
        CliprdrClientContext *context, const CLIPRDR_FORMAT_DATA_REQUEST *formatDataRequest);
    typedef UINT (*pcCliprdrServerFormatDataRequest)(
        CliprdrClientContext *context, const CLIPRDR_FORMAT_DATA_REQUEST *formatDataRequest);
    typedef UINT (*pcCliprdrClientFormatDataResponse)(
        CliprdrClientContext *context, const CLIPRDR_FORMAT_DATA_RESPONSE *formatDataResponse);
    typedef UINT (*pcCliprdrServerFormatDataResponse)(
        CliprdrClientContext *context, const CLIPRDR_FORMAT_DATA_RESPONSE *formatDataResponse);
    typedef UINT (*pcCliprdrClientFileContentsRequest)(
        CliprdrClientContext *context, const CLIPRDR_FILE_CONTENTS_REQUEST *fileContentsRequest);
    typedef UINT (*pcCliprdrServerFileContentsRequest)(
        CliprdrClientContext *context, const CLIPRDR_FILE_CONTENTS_REQUEST *fileContentsRequest);
    typedef UINT (*pcCliprdrClientFileContentsResponse)(
        CliprdrClientContext *context, const CLIPRDR_FILE_CONTENTS_RESPONSE *fileContentsResponse);
    typedef UINT (*pcCliprdrServerFileContentsResponse)(
        CliprdrClientContext *context, const CLIPRDR_FILE_CONTENTS_RESPONSE *fileContentsResponse);

    // TODO: hide more members of clipboard context
    struct _cliprdr_client_context
    {
        void *Custom;
        BOOL EnableFiles;
        BOOL EnableOthers;

        BOOL IsStopped;
        UINT32 ResponseWaitTimeoutSecs;
        pcCliprdrServerCapabilities ServerCapabilities;
        pcCliprdrClientCapabilities ClientCapabilities;
        pcCliprdrMonitorReady MonitorReady;
        pcCliprdrTempDirectory TempDirectory;
        pcNotifyClipboardMsg NotifyClipboardMsg;
        pcCliprdrClientFormatList ClientFormatList;
        pcCliprdrServerFormatList ServerFormatList;
        pcCliprdrClientFormatListResponse ClientFormatListResponse;
        pcCliprdrServerFormatListResponse ServerFormatListResponse;
        pcCliprdrClientLockClipboardData ClientLockClipboardData;
        pcCliprdrServerLockClipboardData ServerLockClipboardData;
        pcCliprdrClientUnlockClipboardData ClientUnlockClipboardData;
        pcCliprdrServerUnlockClipboardData ServerUnlockClipboardData;
        pcCliprdrClientFormatDataRequest ClientFormatDataRequest;
        pcCliprdrServerFormatDataRequest ServerFormatDataRequest;
        pcCliprdrClientFormatDataResponse ClientFormatDataResponse;
        pcCliprdrServerFormatDataResponse ServerFormatDataResponse;
        pcCliprdrClientFileContentsRequest ClientFileContentsRequest;
        pcCliprdrServerFileContentsRequest ServerFileContentsRequest;
        pcCliprdrClientFileContentsResponse ClientFileContentsResponse;
        pcCliprdrServerFileContentsResponse ServerFileContentsResponse;

        UINT32 LastRequestedFormatId;
        pcListCopiedFiles ListCopiedFiles;
    };

#ifdef __cplusplus
}
#endif

#endif // WF_CLIPRDR_H__
