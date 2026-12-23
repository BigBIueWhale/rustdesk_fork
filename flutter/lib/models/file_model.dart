import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/dialog.dart';
import 'package:flutter_hbb/utils/event_loop.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart'
    show FfiException;
import 'package:get/get.dart';
import 'package:path/path.dart' as path;
import 'package:flutter_hbb/web/dummy.dart'
    if (dart.library.html) 'package:flutter_hbb/web/web_unique.dart';

import '../consts.dart';
import 'model.dart';
import 'platform_model.dart';
import 'file_timestamp.dart';

enum SortBy {
  name,
  type,
  modified,
  size;

  @override
  String toString() {
    final str = this.name.toString();
    return "${str[0].toUpperCase()}${str.substring(1)}";
  }
}

class JobID {
  JobID({int Function()? nativeNext})
      : _nativeNext = nativeNext ?? (() => bind.mainNextFileJobId());

  final int Function() _nativeNext;
  int _count = 0;
  int next() {
    if (!isWeb) {
      return _nativeNext();
    }
    _count++;
    return _count;
  }
}

typedef GetSessionID = SessionID Function();
typedef GetDialogManager = OverlayDialogManager? Function();
typedef IsCurrentSession = bool Function(SessionID sessionId);
typedef GetPeerPlatform = String? Function();
typedef ComparePeerVersion = int Function(String version);
typedef TranslateText = String Function(String text);
typedef ReadRemoteDirectory = Future<void> Function(
    SessionID sessionId, String path, bool showHidden);
typedef ReadLocalDirectory = Future<String> Function(
    SessionID sessionId, String path, bool showHidden);
typedef ReadRemoteDirectoryTree = Future<void> Function(SessionID sessionId,
    int actionId, String path, bool isRemote, bool showHidden);
// Transfers the entry at `path` into the directory `to`, keeping its name. On
// the web `to` already ends with that name.
typedef SendFilesRequest = Future<void> Function(
    SessionID sessionId,
    int actionId,
    String path,
    String to,
    int fileNum,
    bool includeHidden,
    bool isRemote,
    bool isDirectory);
typedef RemoveFileRequest = Future<void> Function(SessionID sessionId,
    int actionId, String path, bool isRemote, int fileNum);
typedef RemoveEmptyDirectoriesRequest = Future<void> Function(
    SessionID sessionId, int actionId, String path, bool isRemote);
typedef CreateDirectoryRequest = Future<void> Function(
    SessionID sessionId, int actionId, String path, bool isRemote);
// Creates `nested`, an empty directory inside the transferred entry at `path`,
// at its place under the directory `to`.
typedef CreateTransferredDirectoryRequest = Future<void> Function(
    SessionID sessionId,
    int actionId,
    String path,
    String nested,
    String to,
    bool isRemote);
typedef RenameFileRequest = Future<void> Function(SessionID sessionId,
    int actionId, String path, String newName, bool isRemote);
typedef CancelJobRequest = Future<void> Function(
    SessionID sessionId, int actionId);
typedef AddJobRequest = Future<void> Function(
    SessionID sessionId,
    bool isRemote,
    bool includeHidden,
    int actionId,
    String path,
    String to,
    int fileNum);
typedef ResumeJobRequest = Future<void> Function(
    SessionID sessionId, int actionId, bool isRemote);

/// A lost connection ends its requests at once, so this is only for a computer that is still connected
/// and does not answer. A large folder on a slow line needs some of it.
const kFileRequestTimeout = Duration(minutes: 1);

class FileFetcherRequests {
  const FileFetcherRequests({
    required this.readDirectory,
    required this.readEmptyDirectories,
    required this.readDirectoryTree,
    this.readLocalDirectory = _readLocalDirectory,
    this.readLocalEmptyDirectories = _readLocalEmptyDirectories,
  });

  final ReadRemoteDirectory readDirectory;
  final ReadRemoteDirectory readEmptyDirectories;
  final ReadRemoteDirectoryTree readDirectoryTree;
  final ReadLocalDirectory readLocalDirectory;
  final ReadLocalDirectory readLocalEmptyDirectories;

  static Future<String> _readLocalDirectory(
          SessionID sessionId, String path, bool showHidden) =>
      bind.sessionReadLocalDirSync(
          sessionId: sessionId, path: path, showHidden: showHidden);

  static Future<String> _readLocalEmptyDirectories(
          SessionID sessionId, String path, bool showHidden) =>
      bind.sessionReadLocalEmptyDirsRecursiveSync(
          sessionId: sessionId, path: path, includeHidden: showHidden);

  static final native = FileFetcherRequests(
    readDirectory: (sessionId, path, showHidden) => bind.sessionReadRemoteDir(
        sessionId: sessionId, path: path, includeHidden: showHidden),
    readEmptyDirectories: (sessionId, path, showHidden) =>
        bind.sessionReadRemoteEmptyDirsRecursiveSync(
            sessionId: sessionId, path: path, includeHidden: showHidden),
    readDirectoryTree: (sessionId, actionId, path, isRemote, showHidden) =>
        bind.sessionReadDirToRemoveRecursive(
            sessionId: sessionId,
            actId: actionId,
            path: path,
            isRemote: isRemote,
            showHidden: showHidden),
  );
}

class FileControllerRequests {
  const FileControllerRequests({
    required this.sendFiles,
    required this.removeFile,
    required this.removeEmptyDirectories,
    required this.createDirectory,
    required this.createTransferredDirectory,
    required this.renameFile,
  });

  final SendFilesRequest sendFiles;
  final RemoveFileRequest removeFile;
  final RemoveEmptyDirectoriesRequest removeEmptyDirectories;
  final CreateDirectoryRequest createDirectory;
  final CreateTransferredDirectoryRequest createTransferredDirectory;
  final RenameFileRequest renameFile;

  static final native = FileControllerRequests(
    sendFiles: (sessionId, actionId, path, to, fileNum, includeHidden,
            isRemote, isDirectory) =>
        bind.sessionSendFiles(
            sessionId: sessionId,
            actId: actionId,
            path: path,
            to: to,
            fileNum: fileNum,
            includeHidden: includeHidden,
            isRemote: isRemote,
            isDir: isDirectory),
    removeFile: (sessionId, actionId, path, isRemote, fileNum) =>
        bind.sessionRemoveFile(
            sessionId: sessionId,
            actId: actionId,
            path: path,
            isRemote: isRemote,
            fileNum: fileNum),
    removeEmptyDirectories: (sessionId, actionId, path, isRemote) =>
        bind.sessionRemoveAllEmptyDirs(
            sessionId: sessionId,
            actId: actionId,
            path: path,
            isRemote: isRemote),
    createDirectory: (sessionId, actionId, path, isRemote) =>
        bind.sessionCreateDir(
            sessionId: sessionId,
            actId: actionId,
            path: path,
            isRemote: isRemote),
    createTransferredDirectory:
        (sessionId, actionId, path, nested, to, isRemote) =>
            bind.sessionCreateTransferredDir(
                sessionId: sessionId,
                actId: actionId,
                path: path,
                nested: nested,
                to: to,
                isRemote: isRemote),
    renameFile: (sessionId, actionId, path, newName, isRemote) =>
        bind.sessionRenameFile(
            sessionId: sessionId,
            actId: actionId,
            path: path,
            newName: newName,
            isRemote: isRemote),
  );
}

class JobControllerRequests {
  const JobControllerRequests({
    required this.cancelJob,
    required this.addJob,
    required this.resumeJob,
  });

  final CancelJobRequest cancelJob;
  final AddJobRequest addJob;
  final ResumeJobRequest resumeJob;

  static final native = JobControllerRequests(
    cancelJob: (sessionId, actionId) =>
        bind.sessionCancelJob(sessionId: sessionId, actId: actionId),
    addJob: (sessionId, isRemote, includeHidden, actionId, path, to, fileNum) =>
        bind.sessionAddJob(
            sessionId: sessionId,
            isRemote: isRemote,
            includeHidden: includeHidden,
            actId: actionId,
            path: path,
            to: to,
            fileNum: fileNum),
    resumeJob: (sessionId, actionId, isRemote) => bind.sessionResumeJob(
        sessionId: sessionId, actId: actionId, isRemote: isRemote),
  );
}

@immutable
class FileOverrideConfirmation {
  static const int maxReadPathCodeUnits = 32768;
  static const int _maxNativeInt = 0x7fffffff;

  const FileOverrideConfirmation({
    required this.jobId,
    required this.fileNum,
    required this.readPath,
    required this.isUpload,
  });

  final int jobId;
  final int fileNum;
  final String readPath;
  final bool isUpload;

  static FileOverrideConfirmation? tryParse(Map<String, dynamic> event) {
    final rawJobId = event['id'];
    final rawFileNum = event['file_num'];
    final readPath = event['read_path'];
    final rawIsUpload = event['is_upload'];
    if (event['name'] != 'override_file_confirm' ||
        rawJobId is! String ||
        rawFileNum is! String ||
        readPath is! String ||
        rawIsUpload is! String) {
      return null;
    }
    final jobId = int.tryParse(rawJobId);
    final fileNum = int.tryParse(rawFileNum);
    final isUpload = _tryParseBool(rawIsUpload);
    if (jobId == null ||
        jobId <= 0 ||
        jobId > _maxNativeInt ||
        rawJobId != jobId.toString() ||
        fileNum == null ||
        fileNum < 0 ||
        fileNum > _maxNativeInt ||
        rawFileNum != fileNum.toString() ||
        readPath.isEmpty ||
        readPath.length > maxReadPathCodeUnits ||
        readPath.contains('\u0000') ||
        isUpload == null) {
      return null;
    }
    return FileOverrideConfirmation(
      jobId: jobId,
      fileNum: fileNum,
      readPath: readPath,
      isUpload: isUpload,
    );
  }

  static bool? _tryParseBool(String value) {
    if (value == 'true') return true;
    if (value == 'false') return false;
    return null;
  }
}

class FileModel {
  final WeakReference<FFI> parent;
  late final FileFetcher fileFetcher;
  late final JobController jobController;

  late final FileController localController;
  late final FileController remoteController;

  late final GetSessionID getSessionID;
  late final GetDialogManager getDialogManager;
  SessionID get sessionId => getSessionID();
  late final FileDialogEventLoop evtLoop;
  SessionID? _ownedSessionId;

  FileModel(this.parent) {
    getSessionID = () => parent.target!.sessionId;
    getDialogManager = () => parent.target?.dialogManager;
    final isCurrentSession = _isCurrentSession;
    fileFetcher = FileFetcher(getSessionID);
    jobController = JobController(getSessionID, getDialogManager,
        isCurrentSession: isCurrentSession);
    localController = FileController(
        isLocal: true,
        getSessionID: getSessionID,
        getDialogManager: getDialogManager,
        isCurrentSession: isCurrentSession,
        getPeerPlatform: () => parent.target?.ffiModel.pi.platform,
        comparePeerVersion: (version) =>
            versionCmp(parent.target?.ffiModel.pi.version ?? '', version),
        listsInPieces: () =>
            parent.target?.ffiModel.pi.features.fileListPieces ?? false,
        jobController: jobController,
        fileFetcher: fileFetcher,
        translateText: translate,
        getOtherSideDirectoryData: () => remoteController.directoryData());
    remoteController = FileController(
        isLocal: false,
        getSessionID: getSessionID,
        getDialogManager: getDialogManager,
        isCurrentSession: isCurrentSession,
        getPeerPlatform: () => parent.target?.ffiModel.pi.platform,
        comparePeerVersion: (version) =>
            versionCmp(parent.target?.ffiModel.pi.version ?? '', version),
        listsInPieces: () =>
            parent.target?.ffiModel.pi.features.fileListPieces ?? false,
        jobController: jobController,
        fileFetcher: fileFetcher,
        translateText: translate,
        getOtherSideDirectoryData: () => localController.directoryData());
    evtLoop = FileDialogEventLoop();
    _ownedSessionId = getSessionID();
  }

  bool _isCurrentSession(SessionID expectedSessionId) =>
      _ownedSessionId == expectedSessionId &&
      parent.target?.isCurrentSession(expectedSessionId) == true;

  void beginSession(SessionID expectedSessionId) {
    if (parent.target?.isCurrentSession(expectedSessionId) != true) return;
    _ownedSessionId = null;
    unawaited(evtLoop.close());
    parent.target?.dialogManager.dismissAll();
    fileFetcher.cancelPending();
    jobController.clear();
    localController.resetForSession();
    remoteController.resetForSession();
    fileConfirmCheckboxRemember = false;
    _ownedSessionId = expectedSessionId;
  }

  Future<void> onReady(SessionID expectedSessionId) async {
    if (_ownedSessionId != expectedSessionId ||
        !_isCurrentSession(expectedSessionId)) return;
    await evtLoop.onReady();
    if (!_isCurrentSession(expectedSessionId)) return;
    if (!isWeb) {
      await localController.onReady(expectedSessionId);
      if (!_isCurrentSession(expectedSessionId)) return;
    }
    await remoteController.onReady(expectedSessionId);
  }

  Future<void> close(SessionID expectedSessionId) async {
    if (_ownedSessionId != expectedSessionId ||
        parent.target?.sessionId != expectedSessionId) return;
    // Retire every file-operation admission edge synchronously. Cleanup may
    // await native state persistence, but no old continuation may survive that
    // await and become work owned by a replacement mobile session.
    _ownedSessionId = null;
    final eventLoopClose = evtLoop.close();
    fileFetcher.cancelPending();
    jobController.clear();
    parent.target?.dialogManager.dismissAll();
    fileConfirmCheckboxRemember = false;
    await eventLoopClose;
    if (parent.target?.sessionId != expectedSessionId) return;
    await localController.close(expectedSessionId);
    if (parent.target?.sessionId != expectedSessionId) return;
    await remoteController.close(expectedSessionId);
  }

  Future<void> refreshAll(SessionID expectedSessionId) async {
    if (!_isCurrentSession(expectedSessionId)) return;
    // Side by side, because a drive that hangs must not hold up the other list.
    await Future.wait([
      if (!isWeb)
        localController.refresh(
            expectedSessionId: expectedSessionId, quiet: true),
      remoteController.refresh(
          expectedSessionId: expectedSessionId, quiet: true),
    ]);
  }

  void receiveFileDir(
      Map<String, dynamic> evt, SessionID expectedSessionId) {
    if (!_isCurrentSession(expectedSessionId)) return;
    if (evt['is_local'] == "false") {
      // init remote home, the remote connection will send one dir event when established. TODO opt
      remoteController.initDirAndHome(evt);
    }
    fileFetcher.tryCompleteTask(
        expectedSessionId, evt['value'], evt['is_local']);
  }

  void receiveFolderError(
      Map<String, dynamic> evt, SessionID expectedSessionId) {
    if (!_isCurrentSession(expectedSessionId)) return;
    fileFetcher.tryFailDirectory(expectedSessionId, evt['path'], evt['err']);
  }

  void receiveEmptyDirs(
      Map<String, dynamic> evt, SessionID expectedSessionId) {
    if (!_isCurrentSession(expectedSessionId)) return;
    fileFetcher.tryCompleteEmptyDirsTask(
        expectedSessionId, evt['value'], evt['is_local']);
  }

  // Recursive inspection is reserved before its delete job enters jobTable, so
  // route the exact raw event to that owner before the ordinary job-status sink.
  void handleJobError(Map<String, dynamic> evt, SessionID expectedSessionId) {
    if (!_isCurrentSession(expectedSessionId)) return;
    fileFetcher.tryCompleteRecursiveTaskWithError(expectedSessionId, evt);
    // What arrived before the error is there.
    if (jobController.jobError(evt, expectedSessionId)) {
      unawaited(refreshAll(expectedSessionId));
    }
  }

  bool postOverrideFileConfirm(
      Map<String, dynamic> event, SessionID expectedSessionId) {
    if (!_isCurrentSession(expectedSessionId)) return false;
    final confirmation = FileOverrideConfirmation.tryParse(event);
    if (confirmation == null) return false;
    return evtLoop.pushEvent(_FileDialogEvent(WeakReference(this),
        expectedSessionId, FileDialogType.overwrite, confirmation));
  }

  Future<void> overrideFileConfirm(FileOverrideConfirmation confirmation,
      {required SessionID expectedSessionId,
      bool? overrideConfirm,
      bool skip = false}) async {
    if (!_isCurrentSession(expectedSessionId)) return;
    final id = confirmation.jobId;
    if (jobController.getJob(id) == -1) {
      throw StateError('File confirmation has no matching job');
    }
    // If `skip == true`, it means to skip this file without showing dialog.
    // Because `resp` may be null after the user operation or the last remembered operation,
    // and we should distinguish them.
    final resp = overrideConfirm ??
        (!skip
            ? await showFileConfirmDialog(translate("Overwrite"),
                confirmation.readPath, true)
            : null);
    if (!_isCurrentSession(expectedSessionId)) return;
    if (false == resp) {
      final canceled = await jobController.cancelJob(id,
          expectedSessionId: expectedSessionId);
      if (!canceled) return;
      if (!_isCurrentSession(expectedSessionId)) return;
      final currentJobIndex = jobController.getJob(id);
      if (currentJobIndex == -1) return;
      final job = jobController.jobTable[currentJobIndex];
      job.state = JobState.done;
      jobController.jobTable.refresh();
    } else {
      var need_override = false;
      if (resp == null) {
        // skip
        need_override = false;
      } else {
        // overwrite
        need_override = true;
      }
      // Update the loop config.
      if (fileConfirmCheckboxRemember) {
        evtLoop.setSkip(!need_override);
      }
      await bind.sessionSetConfirmOverrideFile(
          sessionId: expectedSessionId,
          actId: id,
          fileNum: confirmation.fileNum,
          needOverride: need_override,
          remember: fileConfirmCheckboxRemember,
          isUpload: confirmation.isUpload);
      if (!_isCurrentSession(expectedSessionId)) return;
    }
    // Update the loop config.
    if (fileConfirmCheckboxRemember) {
      evtLoop.setOverrideConfirm(resp);
    }
  }

  bool fileConfirmCheckboxRemember = false;

  Future<bool?> showFileConfirmDialog(
      String title, String content, bool showCheckbox,
      {TranslateText? translateText}) async {
    final t = translateText ?? translate;
    fileConfirmCheckboxRemember = false;
    return await parent.target?.dialogManager.show<bool?>(
        (setState, DialogClose close, context) {
      cancel() => close(false);
      submit() => close(true);
      return CustomAlertDialog(
        title: Row(
          children: [
            const Icon(Icons.warning_rounded, color: Colors.red),
            Text(title).paddingOnly(
              left: 10,
            ),
          ],
        ),
        contentBoxConstraints:
            BoxConstraints(minHeight: 100, minWidth: 400, maxWidth: 400),
        content: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(t("This file exists, skip or overwrite this file?"),
                  style: const TextStyle(fontWeight: FontWeight.bold)),
              const SizedBox(height: 5),
              Text(content),
              showCheckbox
                  ? CheckboxListTile(
                      contentPadding: const EdgeInsets.all(0),
                      dense: true,
                      controlAffinity: ListTileControlAffinity.leading,
                      title: Text(
                        t("Do this for all conflicts"),
                      ),
                      value: fileConfirmCheckboxRemember,
                      onChanged: (v) {
                        if (v == null) return;
                        setState(() => fileConfirmCheckboxRemember = v);
                      },
                    )
                  : const SizedBox.shrink()
            ]),
        actions: [
          dialogButton(
            "Cancel",
            translateText: t,
            icon: Icon(Icons.close_rounded),
            onPressed: cancel,
            isOutline: true,
          ),
          dialogButton(
            "Skip",
            translateText: t,
            icon: Icon(Icons.navigate_next_rounded),
            onPressed: () => close(null),
            isOutline: true,
          ),
          dialogButton(
            "OK",
            translateText: t,
            icon: Icon(Icons.done_rounded),
            onPressed: submit,
          ),
        ],
        onSubmit: submit,
        onCancel: cancel,
      );
    }, useAnimation: false);
  }

  Future<void> onSelectedFiles(
      dynamic obj, SessionID expectedSessionId) async {
    if (!_isCurrentSession(expectedSessionId)) return;
    localController.selectedItems.clear();
    int? jobID;
    try {
      int handleIndex = int.parse(obj['handleIndex']);
      final file = jsonDecode(obj['file']);
      var entry = Entry.fromJson(file);
      entry.path = entry.name;
      final otherSideData = remoteController.directoryData();
      final toPath = otherSideData.directory.path;
      final isWindows = otherSideData.options.isWindows;
      final showHidden = otherSideData.options.showHidden;
      if (PathUtil.isDriveList(toPath, isWindows)) {
        showToast(translate('Open a drive first'));
        return;
      }
      jobID = jobController.addTransferJob(entry, false, expectedSessionId);
      if (jobID == null) return;
      await webSendLocalFiles(
        handleIndex: handleIndex,
        actId: jobID,
        path: entry.path,
        to: PathUtil.joinName(toPath, entry.name, isWindows),
        fileNum: 0,
        includeHidden: showHidden,
        isRemote: false,
      );
      if (!_isCurrentSession(expectedSessionId)) return;
    } catch (error) {
      if (!_isCurrentSession(expectedSessionId)) return;
      if (jobID != null) {
        jobController.updateJobStatus(expectedSessionId, jobID,
            error: error.toString(), state: JobState.error);
      }
      debugPrint("Failed to send selected web files: $error");
    }
  }

  Future<void> sendEmptyDirs(
      dynamic obj, SessionID expectedSessionId) async {
    if (!_isCurrentSession(expectedSessionId)) return;
    late final List<dynamic> emptyDirs;
    try {
      emptyDirs = jsonDecode(obj['dirs'] as String);
    } catch (e) {
      debugPrint("Failed to decode sendEmptyDirs: $e");
      return;
    }
    final otherSideData = remoteController.directoryData();
    final toPath = otherSideData.directory.path;
    final isPeerWindows = otherSideData.options.isWindows;

    final isLocalWindows = isWindows || isWebOnWindows;
    for (var dir in emptyDirs) {
      if (!_isCurrentSession(expectedSessionId)) return;
      if (isLocalWindows != isPeerWindows) {
        dir = PathUtil.convert(dir, isLocalWindows, isPeerWindows);
      }
      var peerPath = PathUtil.join(toPath, dir, isPeerWindows);
      await remoteController.createDirWithRemote(peerPath, true,
          expectedSessionId: expectedSessionId);
    }
  }
}

class DirectoryData {
  final DirectoryOptions options;
  final FileDirectory directory;
  DirectoryData(this.directory, this.options);
}

@immutable
class _FileOperationEntry {
  const _FileOperationEntry({
    required this.entryType,
    required this.name,
    required this.path,
    required this.size,
  });

  factory _FileOperationEntry.fromEntry(Entry entry) => _FileOperationEntry(
      entryType: entry.entryType,
      name: entry.name,
      path: entry.path,
      size: entry.size);

  final int entryType;
  final String name;
  final String path;
  final int size;

  bool get isFile => entryType > 3;
  bool get isDirectory => entryType < 3;
  bool get isDirectoryLink => entryType == 2;

  Entry toEntry() => Entry()
    ..entryType = entryType
    ..name = name
    ..path = path
    ..size = size;
}

class _RemoveConfirmationState {
  bool remember = false;
}

class FileController {
  final bool isLocal;
  final GetSessionID getSessionID;
  SessionID get sessionId => getSessionID();
  final GetDialogManager getDialogManager;
  final IsCurrentSession isCurrentSession;
  final GetPeerPlatform getPeerPlatform;
  final ComparePeerVersion comparePeerVersion;
  final bool Function() listsInPieces;
  final FileControllerRequests _requests;
  final TranslateText _translate;
  final void Function(String text) showMessage;

  final FileFetcher fileFetcher;

  static bool _oneList() => false;

  final options = DirectoryOptions().obs;
  final directory = FileDirectory().obs;

  final history = RxList<String>.empty(growable: true);
  final sortBy = SortBy.name.obs;
  var sortAscending = true;
  final JobController jobController;

  final DirectoryData Function() getOtherSideDirectoryData;
  late final SelectedItems selectedItems = SelectedItems(isLocal: isLocal);

  // The folder that was asked for last. A late answer for another one is ignored.
  Future<bool>? _opening;
  String? _openingPath;
  int _openings = 0;
  bool _refreshAfterOpening = false;

  /// Whether opening a folder takes so long that one should see it.
  final isSlow = false.obs;

  FileController(
      {required this.isLocal,
      required this.getSessionID,
      required this.getDialogManager,
      required this.isCurrentSession,
      required this.getPeerPlatform,
      required this.comparePeerVersion,
      this.listsInPieces = _oneList,
      required this.jobController,
      required this.fileFetcher,
      required this.getOtherSideDirectoryData,
      required TranslateText translateText,
      this.showMessage = showToast,
      FileControllerRequests? requests})
      : _requests = requests ?? FileControllerRequests.native,
        _translate = translateText;

  void resetForSession() {
    directory.value.clear();
    options.value.clear();
    history.clear();
    selectedItems.clear();
    _openings++;
    _opening = null;
    _refreshAfterOpening = false;
    isSlow.value = false;
  }

  String get homePath => options.value.home;
  void set homePath(String path) => options.value.home = path;
  OverlayDialogManager? get dialogManager => getDialogManager();

  String get shortPath {
    final dirPath = directory.value.path;
    if (dirPath.startsWith(homePath)) {
      var path = dirPath.replaceFirst(homePath, "");
      if (path.isEmpty) return "";
      if (path[0] == "/" || path[0] == "\\") {
        // remove more '/' or '\'
        path = path.replaceFirst(path[0], "");
      }
      return path;
    } else {
      return dirPath.replaceFirst(homePath, "");
    }
  }

  DirectoryData directoryData() {
    return DirectoryData(directory.value, options.value);
  }

  bool _isCurrentSession(SessionID expectedSessionId) =>
      isCurrentSession(expectedSessionId);

  Future<void> onReady(SessionID expectedSessionId) async {
    if (!_isCurrentSession(expectedSessionId)) return;
    if (isLocal) {
      final home = await bind.mainGetHomeDir();
      if (!_isCurrentSession(expectedSessionId)) return;
      options.value.home = home;
    }
    final showHidden = (await bind.sessionGetPeerOption(
      sessionId: expectedSessionId,
      name: isLocal ? "local_show_hidden" : "remote_show_hidden",
    ))
        .isNotEmpty;
    if (!_isCurrentSession(expectedSessionId)) return;
    options.value.showHidden = showHidden;
    options.value.isWindows = isLocal
        ? isWindows
        : getPeerPlatform() == kPeerPlatformWindows;

    await Future.delayed(Duration(milliseconds: 100));
    if (!_isCurrentSession(expectedSessionId)) return;

    final savedDir = (await bind.sessionGetPeerOption(
        sessionId: expectedSessionId,
        name: isLocal ? "local_dir" : "remote_dir"));
    if (!_isCurrentSession(expectedSessionId)) return;
    Future<bool> tryOpenReadyDirs() async {
      final dirs = <String>{
        if (directory.value.path.isNotEmpty) directory.value.path,
        if (savedDir.isNotEmpty) savedDir,
        options.value.home,
      };
      for (final dir in dirs) {
        final opening = _openDirectoryPath(dir,
            isBack: true, expectedSessionId: expectedSessionId, quiet: true);
        final openings = _openings;
        if (await opening) return true;
        if (!_isCurrentSession(expectedSessionId)) return false;
        // The user has chosen a folder meanwhile.
        if (openings != _openings) return true;
      }
      return false;
    }

    var opened = await tryOpenReadyDirs();
    if (!_isCurrentSession(expectedSessionId)) return;

    await Future.delayed(Duration(seconds: 1));
    if (!_isCurrentSession(expectedSessionId)) return;

    if (!opened) {
      // The peer may become ready during the reconnect delay, so retry the
      // same candidates instead of only retrying the default home directory.
      await tryOpenReadyDirs();
    }
  }

  Future<void> close(SessionID expectedSessionId) async {
    if (sessionId != expectedSessionId) return;
    // Every kind of session closes this. One that has shown no folder must not forget the last ones.
    if (directory.value.path.isNotEmpty) await _saveView(expectedSessionId);
    if (sessionId != expectedSessionId) return;
    directory.value.clear();
    options.value.clear();
  }

  Future<void> _saveView(SessionID expectedSessionId) async {
    Map<String, String> msgMap = {};
    msgMap[isLocal ? "local_dir" : "remote_dir"] = directory.value.path;
    msgMap[isLocal ? "local_show_hidden" : "remote_show_hidden"] =
        options.value.showHidden ? "Y" : "";
    for (final msg in msgMap.entries) {
      await bind.sessionPeerOption(
          sessionId: expectedSessionId, name: msg.key, value: msg.value);
      if (sessionId != expectedSessionId) return;
    }
  }

  void toggleShowHidden(
      {bool? showHidden, SessionID? expectedSessionId}) {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return;
    options.value.showHidden = showHidden ?? !options.value.showHidden;
    unawaited(refresh(expectedSessionId: selectedSessionId));
  }

  void changeSortStyle(SortBy sort,
      {bool? isLocal,
      bool ascending = true,
      SessionID? expectedSessionId}) {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return;
    sortBy.value = sort;
    sortAscending = ascending;
    directory.update((dir) {
      dir?.changeSortStyle(sort, ascending: ascending);
    });
  }

  Future<bool> refresh(
      {SessionID? expectedSessionId, bool quiet = false}) async {
    final opening = _opening;
    if (opening != null) {
      // The answer on its way can be older than what has changed.
      _refreshAfterOpening = true;
      return await opening;
    }
    // "." can be both a refresh command and a real remote directory path.
    // Refresh must bypass openDirectory's command dispatch to avoid recursion.
    return await _openDirectoryPath(directory.value.path,
        isBack: true, expectedSessionId: expectedSessionId, quiet: quiet);
  }

  Future<bool> openDirectory(String path,
      {bool isBack = false, SessionID? expectedSessionId}) async {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return false;
    if (!isBack && path == ".") {
      return await refresh(expectedSessionId: selectedSessionId);
    }
    if (!isBack && path == "..") {
      return await _goToParentDirectory(
          isBack: isBack, expectedSessionId: selectedSessionId);
    }
    return await _openDirectoryPath(path,
        isBack: isBack, expectedSessionId: selectedSessionId);
  }

  Future<List<Entry>?> listWindowsDrives(
      {SessionID? expectedSessionId}) async {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return null;
    final showHidden = options.value.showHidden;
    try {
      final fd = await fileFetcher.fetchDirectory(
          '/', isLocal, showHidden,
          expectedSessionId: selectedSessionId);
      if (!_isCurrentSession(selectedSessionId)) return null;
      return fd.entries
          .map((entry) => Entry()
            ..entryType = entry.entryType
            ..modifiedTime = entry.modifiedTime
            ..name = entry.name
            ..path = entry.path
            ..size = entry.size)
          .toList(growable: false);
    } catch (error) {
      if (_isCurrentSession(selectedSessionId)) {
        debugPrint('listWindowsDrives failed: $error');
      }
      return null;
    }
  }

  /// With [quiet], nobody has asked for the folder just now, so a failure is not worth a message.
  Future<bool> _openDirectoryPath(String path,
      {bool isBack = false,
      SessionID? expectedSessionId,
      bool quiet = false}) {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return Future.value(false);
    if (!isBack) {
      pushHistory();
    }
    final isWindows = options.value.isWindows;
    // process /C:\ -> C:\ on Windows
    if (isWindows && path.length > 1 && path[0] == '/') {
      path = path.substring(1);
      if (path[path.length - 1] != '\\') {
        path = "$path\\";
      }
    }
    final running = _opening;
    if (running != null && path == _openingPath) return running;
    final number = ++_openings;
    _openingPath = path;
    return _opening = _fetchAndShow(path, selectedSessionId, number, quiet)
        .whenComplete(() {
      if (number != _openings) return;
      _opening = null;
      if (_refreshAfterOpening) {
        _refreshAfterOpening = false;
        unawaited(refresh(expectedSessionId: selectedSessionId, quiet: true));
      }
    });
  }

  Future<bool> _fetchAndShow(
      String path, SessionID selectedSessionId, int number, bool quiet) async {
    bool isWanted() =>
        number == _openings && _isCurrentSession(selectedSessionId);
    isSlow.value = false;
    final slowTimer = Timer(const Duration(milliseconds: 500), () {
      if (isWanted()) isSlow.value = true;
    });
    try {
      final fd = await fileFetcher.fetchDirectory(
          path, isLocal, options.value.showHidden,
          expectedSessionId: selectedSessionId);
      if (!isWanted()) return false;
      final isWindows = options.value.isWindows;
      if (!isLocal) fd.checkEntryNames(isWindows);
      fd.format(isWindows, sort: sortBy.value, ascending: sortAscending);
      // A copy that ends must not undo what the user is selecting.
      final selected = fd.path == directory.value.path
          ? {for (final item in selectedItems.items) item.name}
          : const <String>{};
      selectedItems.clear();
      fd.entries
          .where((entry) => selected.contains(entry.name))
          .forEach(selectedItems.items.add);
      directory.value = fd;
      return true;
    } catch (e) {
      debugPrint("Failed to openDirectory $path: $e");
      if (!quiet && isWanted()) showMessage(_openingFailure(e));
      return false;
    } finally {
      slowTimer.cancel();
      if (number == _openings) isSlow.value = false;
    }
  }

  String _openingFailure(Object error) =>
      "${_translate('Error')}: ${fileErrorText(error, translateText: _translate)}";

  void pushHistory() {
    if (history.isNotEmpty && history.last == directory.value.path) {
      return;
    }
    history.add(directory.value.path);
  }

  void goToHomeDirectory({SessionID? expectedSessionId}) {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return;
    if (isLocal) {
      unawaited(openDirectory(homePath,
          expectedSessionId: selectedSessionId));
      return;
    }
    homePath = "";
    unawaited(openDirectory(homePath,
        expectedSessionId: selectedSessionId));
  }

  void goBack({SessionID? expectedSessionId}) {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return;
    if (history.isEmpty) return;
    final path = history.removeAt(history.length - 1);
    if (path.isEmpty) return;
    if (directory.value.path == path) {
      goBack(expectedSessionId: selectedSessionId);
      return;
    }
    unawaited(_openDirectoryPath(path,
            isBack: true, expectedSessionId: selectedSessionId)
        .then<void>((_) {}));
  }

  void goToParentDirectory({SessionID? expectedSessionId}) {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return;
    unawaited(_goToParentDirectory(expectedSessionId: selectedSessionId)
        .then<void>((_) {}));
  }

  Future<bool> _goToParentDirectory(
      {bool isBack = false, SessionID? expectedSessionId}) async {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return false;
    final isWindows = options.value.isWindows;
    final dirPath = directory.value.path;
    var parent = PathUtil.dirname(dirPath, isWindows);
    // specially for C:\, D:\, goto '/'
    if (parent == dirPath && isWindows) {
      return await _openDirectoryPath('/',
          isBack: isBack, expectedSessionId: selectedSessionId);
    }
    return await _openDirectoryPath(parent,
        isBack: isBack, expectedSessionId: selectedSessionId);
  }

  // TODO deprecated this
  void initDirAndHome(Map<String, dynamic> evt) {
    try {
      final fd = FileDirectory.fromJson(jsonDecode(evt['value']));
      fd.format(options.value.isWindows,
          sort: sortBy.value, ascending: sortAscending);
      if (fd.id > 0) {
        final jobIndex = jobController.getJob(fd.id);
        if (jobIndex != -1) {
          final job = jobController.jobTable[jobIndex];
          var totalSize = 0;
          var fileCount = fd.entries.length;
          for (var element in fd.entries) {
            totalSize += element.size;
          }
          job.totalSize = totalSize;
          job.fileCount = fileCount;
          debugPrint("update receive details: ${fd.path}");
          jobController.jobTable.refresh();
        }
      } else if (options.value.home.isEmpty) {
        if (!isLocal) fd.checkEntryNames(options.value.isWindows);
        options.value.home = fd.path;
        debugPrint("init remote home: ${fd.path}");
        selectedItems.clear();
        directory.value = fd;
      }
    } catch (e) {
      debugPrint("initDirAndHome err=$e");
    }
  }

  /// sendFiles from current side (FileController.isLocal) to other side (SelectedItems).
  /// Returns false if nothing is sent because the other side shows no folder. Then the selection is worth keeping.
  Future<bool> sendFiles(
      SelectedItems items, DirectoryData otherSideData,
      {SessionID? expectedSessionId}) async {
    if (items.isLocal != isLocal) {
      return true;
    }
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return true;
    if (PathUtil.isDriveList(
        otherSideData.directory.path, otherSideData.options.isWindows)) {
      showMessage(_translate('Open a drive first'));
      return false;
    }
    final entries = items.items
        .map(_FileOperationEntry.fromEntry)
        .toList(growable: false);
    final isRemoteToLocal = !isLocal;
    final toPath = otherSideData.directory.path;
    final isPeerWindows = otherSideData.options.isWindows;
    final showHidden = otherSideData.options.showHidden;
    final enumerateEmptyDirectories = !isWeb &&
        !listsInPieces() &&
        (isLocal || comparePeerVersion('1.3.3') >= 0);

    // A name the destination cannot hold fails its own entry, not the others.
    Object? firstError;
    StackTrace? firstStackTrace;
    final sent = <_FileOperationEntry>[];
    for (final from in entries) {
      if (!_isCurrentSession(selectedSessionId)) return true;
      final jobID = jobController.addTransferJob(
          from.toEntry(), isRemoteToLocal, selectedSessionId);
      if (jobID == null) return true;
      try {
        final destination = isWeb
            ? PathUtil.joinName(toPath, from.name, isPeerWindows)
            : toPath;
        await _requests.sendFiles(selectedSessionId, jobID, from.path,
            destination, 0, showHidden, isRemoteToLocal, from.isDirectory);
        sent.add(from);
      } catch (error, stackTrace) {
        if (!_isCurrentSession(selectedSessionId)) return true;
        jobController.updateJobStatus(selectedSessionId, jobID,
            error: error.toString(), state: JobState.error);
        firstError ??= error;
        firstStackTrace ??= stackTrace;
      }
      if (!_isCurrentSession(selectedSessionId)) return true;
      debugPrint('path: ${from.path}, to: $toPath');
    }

    if (enumerateEmptyDirectories) {
      for (final item in sent) {
        if (!_isCurrentSession(selectedSessionId)) return true;
        if (!item.isDirectory) {
          continue;
        }
        final emptyDirs = await fileFetcher.readEmptyDirs(
            item.path, isLocal, showHidden,
            expectedSessionId: selectedSessionId);
        if (!_isCurrentSession(selectedSessionId)) return true;
        for (final emptyDir in emptyDirs) {
          try {
            final created = await _createTransferredDirectory(
                item.path, emptyDir.path, toPath, selectedSessionId);
            if (!created) return true;
          } catch (error, stackTrace) {
            if (!_isCurrentSession(selectedSessionId)) return true;
            firstError ??= error;
            firstStackTrace ??= stackTrace;
          }
        }
      }
    }
    if (firstError != null) {
      Error.throwWithStackTrace(
          firstError, firstStackTrace ?? StackTrace.current);
    }
    return true;
  }

  Future<bool> _createTransferredDirectory(String path, String nested,
      String toPath, SessionID selectedSessionId) async {
    final actionId = jobController.allocateJobId(selectedSessionId);
    if (actionId == null) return false;
    await jobController.dispatchAndWaitForResult(
        expectedSessionId: selectedSessionId,
        actionId: actionId,
        fileNum: 0,
        dispatch: () => _requests.createTransferredDirectory(
            selectedSessionId, actionId, path, nested, toPath, !isLocal));
    return _isCurrentSession(selectedSessionId);
  }

  Future<bool> removeAction(SelectedItems items,
      {SessionID? expectedSessionId}) async {
    if (items.isLocal != isLocal) {
      debugPrint("Failed to removeFile, wrong files");
      return false;
    }
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return false;
    final manager = dialogManager;
    try {
      await _removeSelected(items, selectedSessionId, manager);
      return _isCurrentSession(selectedSessionId);
    } catch (error) {
      if (!_isCurrentSession(selectedSessionId)) return false;
      if (manager != null) {
        msgBox(selectedSessionId, 'custom-error-nook-nocancel-hasclose',
            _translate("Error"), error.toString(), '', manager);
      } else {
        debugPrint("removeAction error msgbox failed: $error");
      }
      return false;
    }
  }

  Future<void> _removeSelected(SelectedItems items, SessionID selectedSessionId,
      OverlayDialogManager? manager) async {
    final selectedEntries = <_FileOperationEntry, Entry>{
      for (final entry in items.items) _FileOperationEntry.fromEntry(entry): entry,
    };
    final listedDirectory = directory.value;
    final listedPath = listedDirectory.path;
    final isWindows = options.value.isWindows;
    void removeDeletedEntry(_FileOperationEntry item, Entry entry) {
      if (!_isCurrentSession(selectedSessionId) ||
          !identical(directory.value, listedDirectory) ||
          listedDirectory.path != listedPath ||
          entry.path != item.path ||
          !listedDirectory.entries.any((current) => identical(current, entry))) {
        return;
      }
      listedDirectory.entries = listedDirectory.entries
          .where((current) => !identical(current, entry))
          .toList();
      items.remove(entry);
      if (!identical(items, selectedItems)) selectedItems.remove(entry);
      directory.refresh();
    }

    final confirmationState = _RemoveConfirmationState();
    for (final selection in selectedEntries.entries) {
      final item = selection.key;
      final listedEntry = selection.value;
      if (!_isCurrentSession(selectedSessionId)) return;
      final removeAsLeaf = item.isFile || item.isDirectoryLink;
      var title = "";
      var content = "";
      late List<_FileOperationEntry> entries;
      // A large folder is listed and deleted in pieces.
      var more = false;
      if (removeAsLeaf) {
        title = _translate("Are you sure you want to delete this file?");
        content = item.name;
        entries = [item];
      } else if (item.isDirectory) {
        final jobID = jobController.allocateJobId(selectedSessionId);
        if (jobID == null) return;
        title = _translate("Not an empty directory");
        manager?.showLoading(_translate("Waiting"));
        final fd = await _listToRemove(
            jobID, item.path, isWindows, selectedSessionId);
        if (!_isCurrentSession(selectedSessionId)) return;
        manager?.dismissAll();
        if (fd.entries.isEmpty) {
          final deleteJobId = jobController.addDeleteDirJob(
              item.toEntry(), !isLocal, 0, selectedSessionId);
          if (deleteJobId == null) return;
          final confirm = await _showRemoveDialog(
              _translate(
                  "Are you sure you want to delete this empty directory?"),
              item.name,
              false,
              selectedSessionId,
              manager,
              confirmationState);
          if (!_isCurrentSession(selectedSessionId)) return;
          if (confirm == true) {
            if (!await _sendRemoveEmptyDir(selectedSessionId, item.path,
                deleteJobId, isWindows)) return;
            removeDeletedEntry(item, listedEntry);
          } else {
            jobController.updateJobStatus(selectedSessionId, deleteJobId,
                error: "cancel", state: JobState.done);
          }
          continue;
        }
        entries = fd.entries
            .map(_FileOperationEntry.fromEntry)
            .toList(growable: false);
        more = fd.more;
      } else {
        entries = [];
      }
      int deleteJobId;
      if (!removeAsLeaf && item.isDirectory) {
        final id = jobController.addDeleteDirJob(
            item.toEntry(), !isLocal, entries.length, selectedSessionId);
        if (id == null) return;
        deleteJobId = id;
      } else {
        final id = jobController.addDeleteFileJob(
            item.toEntry(), !isLocal, selectedSessionId);
        if (id == null) return;
        deleteJobId = id;
      }

      // The files of the pieces before this one.
      var before = 0;
      var allRemoved = true;
      Future<void> removeListed(int i) async {
        final last = before + entries.length - 1;
        final res = await _removeFileAndWait(
            selectedSessionId, entries[i].path, before + i, deleteJobId);
        if (!_isCurrentSession(selectedSessionId)) return;
        if (removeAsLeaf) {
          removeDeletedEntry(item, listedEntry);
        } else if (item.isDirectory &&
            !more &&
            res['file_num'] == last.toString()) {
          if (await _sendRemoveEmptyDir(
              selectedSessionId, item.path, deleteJobId, isWindows)) {
            removeDeletedEntry(item, listedEntry);
          }
        }
      }

      while (true) {
        for (var i = 0; i < entries.length; i++) {
          if (!_isCurrentSession(selectedSessionId)) return;
          final dirShow = !removeAsLeaf && item.isDirectory
              ? "${_translate("Are you sure you want to delete the file of this directory?")}\n"
              : "";
          final known = before + entries.length;
          final count = known > 1 || more
              ? "${before + i + 1}/$known${more ? '+' : ''}"
              : "";
          content = "$dirShow\n\n${entries[i].path}".trim();
          final confirm = confirmationState.remember && before > 0
              ? true
              : await _showRemoveDialog(
                  count.isEmpty ? title : "$title ($count)",
                  content,
                  !removeAsLeaf && item.isDirectory,
                  selectedSessionId,
                  manager,
                  confirmationState,
                );
          if (!_isCurrentSession(selectedSessionId)) return;
          try {
            if (confirm == true) {
              await removeListed(i);
              if (!_isCurrentSession(selectedSessionId)) return;
            } else {
              allRemoved = false;
              jobController.updateJobStatus(selectedSessionId, deleteJobId,
                  file_num: before + i, error: "cancel");
            }
            if (confirmationState.remember) {
              if (confirm == true) {
                for (var j = i + 1; j < entries.length; j++) {
                  await removeListed(j);
                  if (!_isCurrentSession(selectedSessionId)) return;
                }
              } else {
                jobController.updateJobStatus(selectedSessionId, deleteJobId,
                    error: "cancel",
                    file_num: before + entries.length,
                    state: JobState.done);
              }
              break;
            }
          } catch (error) {
            if (!_isCurrentSession(selectedSessionId)) return;
            jobController.updateJobStatus(selectedSessionId, deleteJobId,
                file_num: before + i,
                error: error.toString(),
                state: JobState.error);
            rethrow;
          }
        }
        // A file that the user has kept would be in the next piece again.
        if (!more || !allRemoved) break;
        before += entries.length;
        final listId = jobController.allocateJobId(selectedSessionId);
        if (listId == null) return;
        final next = await _listToRemove(
            listId, item.path, isWindows, selectedSessionId);
        if (!_isCurrentSession(selectedSessionId)) return;
        entries = next.entries
            .map(_FileOperationEntry.fromEntry)
            .toList(growable: false);
        more = next.more;
        if (entries.isEmpty && !more) {
          if (await _sendRemoveEmptyDir(
              selectedSessionId, item.path, deleteJobId, isWindows)) {
            removeDeletedEntry(item, listedEntry);
          }
          break;
        }
        jobController.addFilesToDelete(deleteJobId, entries.length);
      }
    }
    if (_isCurrentSession(selectedSessionId)) {
      await refresh(expectedSessionId: selectedSessionId);
    }
  }

  /// What is in [folder], to be deleted there. The list comes from the other
  /// computer, but nothing outside of the folder that the user has chosen is
  /// deleted.
  Future<FileDirectory> _listToRemove(
      int id, String folder, bool isWindows, SessionID session) async {
    final fd = await fileFetcher.fetchDirectoryRecursiveToRemove(
        id, folder, isLocal, true,
        expectedSessionId: session);
    fd.path = folder;
    if (!isLocal) fd.checkPathsBelow(isWindows);
    fd.format(isWindows);
    return fd;
  }

  Future<bool?> _showRemoveDialog(
      String title,
      String content,
      bool showCheckbox,
      SessionID expectedSessionId,
      OverlayDialogManager? manager,
      _RemoveConfirmationState confirmationState) async {
    if (!_isCurrentSession(expectedSessionId) || manager == null) return null;
    final result = await manager.show<bool>(
        (setState, DialogClose close, context) {
      cancel() => close(false);
      submit() => close(true);
      return CustomAlertDialog(
        title: Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            const Icon(Icons.warning_rounded, color: Colors.red),
            Expanded(
              child: Text(title).paddingOnly(
                left: 10,
              ),
            ),
          ],
        ),
        contentBoxConstraints:
            BoxConstraints(minHeight: 100, minWidth: 400, maxWidth: 400),
        content: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(content),
            Text(
              _translate("This is irreversible!"),
              style: const TextStyle(
                fontWeight: FontWeight.bold,
                color: Colors.red,
              ),
            ).paddingOnly(top: 20),
            showCheckbox
                ? CheckboxListTile(
                    contentPadding: const EdgeInsets.all(0),
                    dense: true,
                    controlAffinity: ListTileControlAffinity.leading,
                    title: Text(
                      _translate("Do this for all conflicts"),
                    ),
                    value: confirmationState.remember,
                    onChanged: (v) {
                      if (v == null) return;
                      setState(() => confirmationState.remember = v);
                    },
                  )
                : const SizedBox.shrink()
          ],
        ),
        actions: [
          dialogButton(
            "Cancel",
            icon: Icon(Icons.close_rounded),
            onPressed: cancel,
            isOutline: true,
            translateText: _translate,
          ),
          dialogButton(
            "OK",
            icon: Icon(Icons.done_rounded),
            onPressed: submit,
            translateText: _translate,
          ),
        ],
        onSubmit: submit,
        onCancel: cancel,
      );
    }, useAnimation: false);
    if (!_isCurrentSession(expectedSessionId)) return null;
    return result;
  }

  Future<Map<String, dynamic>> _removeFileAndWait(SessionID expectedSessionId,
      String path, int fileNum, int actionId) {
    return jobController.dispatchDeleteFileAndWait(
        expectedSessionId: expectedSessionId,
        actionId: actionId,
        fileNum: fileNum,
        dispatch: () => _requests.removeFile(
            expectedSessionId, actionId, path, !isLocal, fileNum));
  }

  Future<bool> _sendRemoveEmptyDir(SessionID expectedSessionId, String path,
      int displayJobId, bool isWindows) async {
    if (!_isCurrentSession(expectedSessionId)) return false;
    final isRemote = !isLocal;
    final operationId = isRemote
        ? jobController.allocateJobId(expectedSessionId)
        : displayJobId;
    if (operationId == null) return false;
    try {
      if (isRemote) {
        await jobController.dispatchAndWaitForResult(
            expectedSessionId: expectedSessionId,
            actionId: operationId,
            fileNum: 0,
            dispatch: () => _requests.removeEmptyDirectories(
                expectedSessionId, operationId, path, true));
      } else {
        await _requests.removeEmptyDirectories(
            expectedSessionId, operationId, path, false);
      }
    } catch (error) {
      jobController.updateJobStatus(expectedSessionId, displayJobId,
          error: error.toString(), state: JobState.error);
      rethrow;
    }
    if (!_isCurrentSession(expectedSessionId)) return false;
    history.removeWhere(
        (element) => PathUtil.isSameOrDescendant(element, path, isWindows));
    jobController.updateJobStatus(expectedSessionId, displayJobId,
        state: JobState.done);
    return true;
  }

  Future<bool> createDirWithRemote(String path, bool isRemote,
      {SessionID? expectedSessionId}) async {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return false;
    final actionId = jobController.allocateJobId(selectedSessionId);
    if (actionId == null) return false;
    await jobController.dispatchAndWaitForResult(
        expectedSessionId: selectedSessionId,
        actionId: actionId,
        fileNum: 0,
        dispatch: () => _requests.createDirectory(
            selectedSessionId, actionId, path, isRemote));
    return _isCurrentSession(selectedSessionId);
  }

  Future<bool> createDir(String path, {SessionID? expectedSessionId}) async {
    final selectedSessionId = expectedSessionId ?? sessionId;
    final created = await createDirWithRemote(path, !isLocal,
        expectedSessionId: selectedSessionId);
    // This is no transfer, whose end would refresh the list.
    if (created) {
      unawaited(refresh(expectedSessionId: selectedSessionId, quiet: true));
    }
    return created;
  }

  Future<void> renameAction(Entry item, bool isLocal,
      {SessionID? expectedSessionId}) async {
    if (isLocal != this.isLocal) return;
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!_isCurrentSession(selectedSessionId)) return;
    final ownedItem = _FileOperationEntry.fromEntry(item);
    final manager = dialogManager;
    if (manager == null) return;
    final existingNames = Set<String>.unmodifiable(
        directory.value.entries.map((entry) => entry.name));
    final targetIsWindows = options.value.isWindows;
    final renameRemotely = !this.isLocal;
    final textEditingController = TextEditingController(text: ownedItem.name);
    String? errorText;
    var submitting = false;
    VoidCallback? textChanged;
    try {
      await manager.show((setState, close, context) {
        bool current() =>
            close.isCurrent && _isCurrentSession(selectedSessionId);
        final previousListener = textChanged;
        if (previousListener != null) {
          textEditingController.removeListener(previousListener);
        }
        void clearError() {
          if (errorText != null && current()) {
            setState(() {
              errorText = null;
            });
          }
        }

        textChanged = clearError;
        textEditingController.addListener(clearError);
        submit() async {
          if (submitting || !current()) return;
          final newName = textEditingController.text;
          if (newName.isEmpty || newName == ownedItem.name) {
            close();
            return;
          }
          if (existingNames.contains(newName)) {
            setState(() {
              errorText = _translate("Already exists");
            });
            return;
          }
          if (!PathUtil.validName(newName, targetIsWindows)) {
            setState(() {
              if (ownedItem.isDirectory) {
                errorText = _translate("Invalid folder name");
              } else {
                errorText = _translate("Invalid file name");
              }
            });
            return;
          }
          setState(() => submitting = true);
          try {
            final actionId = jobController.allocateJobId(selectedSessionId);
            if (actionId == null) return;
            await jobController.dispatchAndWaitForResult(
                expectedSessionId: selectedSessionId,
                actionId: actionId,
                fileNum: 0,
                dispatch: () => _requests.renameFile(selectedSessionId,
                    actionId, ownedItem.path, newName, renameRemotely));
            unawaited(
                refresh(expectedSessionId: selectedSessionId, quiet: true));
          } catch (error) {
            if (!current()) {
              debugPrint("Rename failed after dialog retirement: $error");
              return;
            }
            setState(() {
              errorText = fileErrorText(error, translateText: _translate);
            });
            return;
          } finally {
            if (current()) setState(() => submitting = false);
          }
          if (!current()) return;
          close();
        }

        return CustomAlertDialog(
          content: Column(
            children: [
              DialogTextField(
                title: '${_translate('Rename')} ${ownedItem.name}',
                controller: textEditingController,
                errorText: errorText,
                enabled: !submitting,
              ),
              if (submitting) const LinearProgressIndicator(),
            ],
          ),
          actions: [
            dialogButton(
              "Cancel",
              icon: Icon(Icons.close_rounded),
              onPressed: close,
              isOutline: true,
              translateText: _translate,
            ),
            dialogButton(
              "OK",
              icon: Icon(Icons.done_rounded),
              onPressed: submitting ? null : submit,
              translateText: _translate,
            ),
          ],
          onSubmit: submitting ? null : submit,
          onCancel: close,
        );
      });
    } finally {
      textEditingController.dispose();
    }
  }
}

/// Why something with files has failed, for the user.
String fileErrorText(Object error, {String Function(String) translateText = translate}) {
  final reason = switch (error) {
    TimeoutException() => 'Timeout',
    FfiException(:final message) => message,
    StateError(:final message) => message,
    FormatException(:final message) => message,
    _ => 'Failed',
  };
  // The text comes from the other computer.
  return translateText(reason.characters.take(200).string);
}

const _kOneWayFileTransferError = 'one-way-file-transfer-tip';
const _kMaxNativeFileJobInt = 0x7fffffff;
const _kMaxPendingFileRequests = 64;

// Replacing a model cannot reset admission while its dispatches still drain.
final _pendingFileRequestOwners = Set<Object>.identity();

bool _tryAdmitFileRequest(Object owner) {
  if (_pendingFileRequestOwners.length >= _kMaxPendingFileRequests) return false;
  return _pendingFileRequestOwners.add(owner);
}

class JobController {
  static final JobID jobID = JobID();
  final jobTable = List<JobProgress>.empty(growable: true).obs;
  final JobResultListener jobResultListener;
  final GetSessionID getSessionID;
  final GetDialogManager getDialogManager;
  final IsCurrentSession isCurrentSession;
  final JobControllerRequests _requests;
  final int Function() _nextJobId;
  final _resumingJobs = Set<JobProgress>.identity();
  SessionID get sessionId => getSessionID();
  OverlayDialogManager? get alogManager => getDialogManager();
  int _lastTimeShowMsgbox = DateTime.now().millisecondsSinceEpoch;

  JobController(this.getSessionID, this.getDialogManager,
      {required this.isCurrentSession,
      JobControllerRequests? requests,
      int Function()? nextJobId,
      Duration resultTimeout = const Duration(seconds: 5)})
      : _requests = requests ?? JobControllerRequests.native,
        _nextJobId = nextJobId ?? JobController.jobID.next,
        jobResultListener = JobResultListener(requestTimeout: resultTimeout);

  int? allocateJobId(SessionID expectedSessionId) {
    if (!isCurrentSession(expectedSessionId)) return null;
    final id = _nextJobId();
    if (id <= 0 || id > _kMaxNativeFileJobInt) {
      throw StateError('Invalid file-job action ID');
    }
    return id;
  }

  int getJob(int id) {
    return jobTable.indexWhere((element) => element.id == id);
  }

  // return jobID
  int? addTransferJob(
      Entry from, bool isRemoteToLocal, SessionID expectedSessionId) {
    final jobID = allocateJobId(expectedSessionId);
    if (jobID == null) return null;
    jobTable.add(JobProgress()
      ..type = JobType.transfer
      ..fileName = path.basename(from.path)
      ..jobName = from.path
      ..totalSize = from.size
      ..state = JobState.inProgress
      ..id = jobID
      ..isRemoteToLocal = isRemoteToLocal);
    return jobID;
  }

  int? addDeleteFileJob(
      Entry file, bool isRemote, SessionID expectedSessionId) {
    final jobID = allocateJobId(expectedSessionId);
    if (jobID == null) return null;
    jobTable.add(JobProgress()
      ..type = JobType.deleteFile
      ..fileName = path.basename(file.path)
      ..jobName = file.path
      ..totalSize = file.size
      ..state = JobState.none
      ..id = jobID
      ..isRemoteToLocal = isRemote);
    return jobID;
  }

  void addFilesToDelete(int id, int count) {
    final index = getJob(id);
    if (index == -1) return;
    jobTable[index].fileCount += count;
    jobTable.refresh();
  }

  int? addDeleteDirJob(Entry file, bool isRemote, int fileCount,
      SessionID expectedSessionId) {
    final jobID = allocateJobId(expectedSessionId);
    if (jobID == null) return null;
    jobTable.add(JobProgress()
      ..type = JobType.deleteDir
      ..fileName = path.basename(file.path)
      ..jobName = file.path
      ..fileCount = fileCount
      ..totalSize = file.size
      ..state = JobState.none
      ..id = jobID
      ..isRemoteToLocal = isRemote);
    return jobID;
  }

  static int? _eventInt(Object? value, {int minimum = 0}) {
    if (value is! String) return null;
    final parsed = int.tryParse(value);
    if (parsed == null || value != parsed.toString()) return null;
    if (parsed < minimum) return null;
    if (parsed > _kMaxNativeFileJobInt) return null;
    return parsed;
  }

  void tryUpdateJobProgress(
      Map<String, dynamic> evt, SessionID expectedSessionId) {
    if (!isCurrentSession(expectedSessionId)) return;
    final id = _eventInt(evt['id'], minimum: 1);
    // Progress reports the last completed file, or -1 before the first completes.
    final fileNum = _eventInt(evt['file_num'], minimum: -1);
    if (id == null || fileNum == null) return;
    final jobIndex = getJob(id);
    if (jobIndex < 0) return;
    final speedValue = evt['speed'];
    final sizeValue = evt['finished_size'];
    final speed = speedValue is String ? double.tryParse(speedValue) : null;
    final finishedSize = sizeValue is String ? int.tryParse(sizeValue) : null;
    if (speed == null ||
        !speed.isFinite ||
        speed < 0 ||
        finishedSize == null ||
        finishedSize < 0 ||
        sizeValue != finishedSize.toString()) {
      debugPrint('Failed to update file progress: invalid numeric fields');
      return;
    }
    final job = jobTable[jobIndex];
    job.fileNum = fileNum;
    job.speed = speed;
    job.finishedSize = finishedSize;
    job.recvJobRes = true;
    jobTable.refresh();
  }

  Future<bool> jobDone(
      Map<String, dynamic> evt, SessionID expectedSessionId) async {
    if (!isCurrentSession(expectedSessionId)) return false;
    final id = _eventInt(evt['id'], minimum: 1);
    final eventFileNum = _eventInt(evt['file_num']);
    if (id == null || eventFileNum == null) return false;
    jobResultListener.tryComplete(expectedSessionId, evt);
    final fileNum = eventFileNum;
    double? speed = 0;
    final jobIndex = getJob(id);
    if (jobIndex == -1) return false;
    final job = jobTable[jobIndex];
    // Delete commands have an exact result owner. Their caller applies visible
    // state only after both that response and native dispatch have settled.
    // An ambient event keyed only by the display-job ID has no such authority.
    if (job.type == JobType.deleteFile || job.type == JobType.deleteDir) {
      return false;
    }
    job.recvJobRes = true;
    try {
      speed = double.tryParse(evt['speed']);
    } catch (_) {}
    job.fileNum = fileNum;
    if (speed != null) job.speed = speed;
    job.state = JobState.done;
    jobTable.refresh();
    return true;
  }

  /// Comes just before the end of a job.
  void jobNote(Map<String, dynamic> evt, SessionID expectedSessionId) {
    if (!isCurrentSession(expectedSessionId)) return;
    final id = _eventInt(evt['id'], minimum: 1);
    final note = evt['note'];
    if (id == null || note is! String) return;
    final jobIndex = getJob(id);
    if (jobIndex == -1) return;
    jobTable[jobIndex].note = note;
    jobTable.refresh();
  }

  /// Whether files may have changed.
  bool jobError(Map<String, dynamic> evt, SessionID expectedSessionId) {
    if (!isCurrentSession(expectedSessionId)) return false;
    final id = _eventInt(evt['id'], minimum: 1);
    final errValue = evt['err'];
    if (id == null || errValue is! String) return false;
    var isTransfer = false;
    final err = errValue;
    jobResultListener.tryCompleteError(expectedSessionId, evt);
    final jobIndex = getJob(id);
    if (jobIndex != -1) {
      final job = jobTable[jobIndex];
      // As with successful deletion, only the exact command waiter may apply
      // a delete error after dispatch finality. Unmatched events are inert.
      if (job.type == JobType.deleteFile || job.type == JobType.deleteDir) {
        return false;
      }
      isTransfer = job.type == JobType.transfer;
      job.state = JobState.error;
      job.err = err;
      job.recvJobRes = true;
      if (job.type == JobType.transfer) {
        final fileNum = _eventInt(evt['file_num']);
        if (fileNum != null) job.fileNum = fileNum;
        if (err == "skipped") {
          job.state = JobState.done;
          job.finishedSize = job.totalSize;
        }
      }
      jobTable.refresh();
    }
    if (err == _kOneWayFileTransferError) {
      if (DateTime.now().millisecondsSinceEpoch - _lastTimeShowMsgbox > 3000) {
        final dm = alogManager;
        if (dm != null) {
          _lastTimeShowMsgbox = DateTime.now().millisecondsSinceEpoch;
          msgBox(expectedSessionId, 'custom-nocancel', 'Error', err, '', dm);
        }
      }
    }
    debugPrint("jobError $evt");
    return isTransfer;
  }

  void updateJobStatus(SessionID expectedSessionId, int id,
      {int? file_num, String? error, JobState? state}) {
    if (!isCurrentSession(expectedSessionId)) return;
    final jobIndex = getJob(id);
    if (jobIndex < 0) return;
    final job = jobTable[jobIndex];
    job.recvJobRes = true;
    if (file_num != null) {
      job.fileNum = file_num;
    }
    if (error != null) {
      job.err = error;
      job.state = JobState.error;
    }
    if (state != null) {
      job.state = state;
    }
    if (job.type == JobType.deleteFile && error == null) {
      job.state = JobState.done;
    }
    jobTable.refresh();
  }

  Future<bool> cancelJob(int id, {SessionID? expectedSessionId}) async {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!isCurrentSession(selectedSessionId) ||
        id <= 0 ||
        id > _kMaxNativeFileJobInt ||
        getJob(id) == -1) return false;
    await _requests.cancelJob(selectedSessionId, id);
    return isCurrentSession(selectedSessionId);
  }

  Future<Map<String, dynamic>> dispatchAndWaitForResult(
      {required SessionID expectedSessionId,
      required int actionId,
      required int fileNum,
      required Future<void> Function() dispatch}) {
    if (!isCurrentSession(expectedSessionId)) {
      return Future.error(StateError('Superseded file-transfer session'));
    }
    return jobResultListener.dispatchAndWait(
        expectedSessionId: expectedSessionId,
        actionId: actionId,
        fileNum: fileNum,
        dispatch: dispatch);
  }

  Future<Map<String, dynamic>> dispatchDeleteFileAndWait(
      {required SessionID expectedSessionId,
      required int actionId,
      required int fileNum,
      required Future<void> Function() dispatch}) async {
    if (!isCurrentSession(expectedSessionId)) {
      throw StateError('Superseded file-transfer session');
    }
    final jobIndex = getJob(actionId);
    if (jobIndex == -1) {
      throw StateError('Delete command has no matching display job');
    }
    final job = jobTable[jobIndex];
    final ownsFile = job.type == JobType.deleteFile && fileNum == 0;
    final ownsDirectoryEntry = job.type == JobType.deleteDir &&
        fileNum >= 0 &&
        fileNum < job.fileCount;
    if (!ownsFile && !ownsDirectoryEntry) {
      throw StateError('Delete command does not belong to the display job');
    }
    final result = await dispatchAndWaitForResult(
        expectedSessionId: expectedSessionId,
        actionId: actionId,
        fileNum: fileNum,
        dispatch: dispatch);
    updateJobStatus(expectedSessionId, actionId, file_num: fileNum);
    return result;
  }

  Future<void> loadLastJob(
      Map<String, dynamic> evt, SessionID expectedSessionId) async {
    if (!isCurrentSession(expectedSessionId)) return;
    debugPrint("load last job: $evt");
    final encoded = evt['value'];
    if (encoded is! String) return;
    final Object? decoded;
    try {
      decoded = json.decode(encoded);
    } catch (_) {
      return;
    }
    if (decoded is! Map<String, dynamic>) return;
    final jobDetail = decoded;
    final remoteValue = jobDetail['remote'];
    final toValue = jobDetail['to'];
    final showHiddenValue = jobDetail['show_hidden'];
    final fileNumValue = jobDetail['file_num'];
    final isRemoteValue = jobDetail['is_remote'];
    if (remoteValue is! String ||
        toValue is! String ||
        showHiddenValue is! bool ||
        fileNumValue is! int ||
        fileNumValue < 0 ||
        fileNumValue > _kMaxNativeFileJobInt ||
        isRemoteValue is! bool) return;
    final remote = remoteValue;
    final to = toValue;
    final showHidden = showHiddenValue;
    final fileNum = fileNumValue;
    final isRemote = isRemoteValue;
    bool isAutoStart = jobDetail['auto_start'] == true;
    int currJobId = -1;
    if (isAutoStart) {
      // Ensure jobDetail['id'] exists and is an int
      final id = jobDetail['id'];
      if (id is int && id > 0 && id <= _kMaxNativeFileJobInt) {
        currJobId = id;
      }
    }
    if (currJobId < 0) {
      // If id is missing or invalid, disable auto-start and assign a new job id
      isAutoStart = false;
      final allocated = allocateJobId(expectedSessionId);
      if (allocated == null) return;
      currJobId = allocated;
    }

    final hasJobList = isDesktop || isWebDesktop;
    // Mobile does not support job list view now. A transfer from an earlier
    // session would run there without anybody seeing it.
    if (!isAutoStart && !hasJobList) return;

    if (hasJobList && getJob(currJobId) == -1) {
      String fileName = path.basename(isRemote ? remote : to);
      final jobProgress = JobProgress()
        ..type = JobType.transfer
        ..fileName = fileName
        ..jobName = isRemote ? remote : to
        ..id = currJobId
        ..isRemoteToLocal = isRemote
        ..fileNum = fileNum
        ..remote = remote
        ..to = to
        ..showHidden = showHidden
        ..state = JobState.paused;
      jobTable.add(jobProgress);
    }

    await _requests.addJob(expectedSessionId, isRemote, showHidden,
        currJobId, isRemote ? remote : to, isRemote ? to : remote, fileNum);
    if (!isCurrentSession(expectedSessionId)) return;

    final index = getJob(currJobId);
    if (index != -1 && jobTable[index].state == JobState.paused) {
      await resumeJob(currJobId, expectedSessionId: expectedSessionId);
    } else {
      await _requests.resumeJob(expectedSessionId, currJobId, isRemote);
    }
  }

  /// The connection is lost. The transfers are saved, and they go on when the
  /// viewer has connected again.
  void pauseTransfers(SessionID expectedSessionId) {
    if (!isCurrentSession(expectedSessionId)) return;
    for (final job in jobTable) {
      if (job.type == JobType.transfer &&
          (job.state == JobState.inProgress || job.state == JobState.none)) {
        job.state = JobState.paused;
        job.speed = 0;
      }
    }
    jobTable.refresh();
  }

  Future<bool> resumeJob(int jobId, {SessionID? expectedSessionId}) async {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (!isCurrentSession(selectedSessionId)) return false;
    final jobIndex = getJob(jobId);
    if (jobIndex != -1) {
      final job = jobTable[jobIndex];
      if (job.type != JobType.transfer || job.state != JobState.paused) {
        return false;
      }
      if (!_resumingJobs.add(job)) return false;
      final actionId = job.id;
      final isRemote = job.isRemoteToLocal;
      bool isCurrentJob() {
        if (!isCurrentSession(selectedSessionId)) return false;
        final currentIndex = getJob(actionId);
        return currentIndex != -1 && identical(jobTable[currentIndex], job);
      }

      try {
        try {
          await _requests.resumeJob(selectedSessionId, actionId, isRemote);
        } catch (error) {
          if (isCurrentJob() && job.state == JobState.paused) {
            job.err = error.toString();
            jobTable.refresh();
          }
          return false;
        }
        if (!isCurrentJob()) return false;
        // A job event can settle the transfer before the bridge reply arrives.
        if (job.state == JobState.paused) {
          job.err = '';
          job.state = JobState.inProgress;
          jobTable.refresh();
        }
        return true;
      } finally {
        _resumingJobs.remove(job);
      }
    } else {
      debugPrint("jobId $jobId is not exists");
      return false;
    }
  }

  void updateFolderFiles(
      Map<String, dynamic> evt, SessionID expectedSessionId) {
    if (!isCurrentSession(expectedSessionId)) return;
    final encoded = evt['info'];
    // The native summary contains only an action ID, count and byte total.
    if (encoded is! String || encoded.length > 256) {
      debugPrint('Failed to update folder summary: invalid event');
      return;
    }
    final Object? decoded;
    try {
      decoded = json.decode(encoded);
    } on FormatException {
      debugPrint('Failed to update folder summary: invalid event');
      return;
    }
    final more = decoded is Map<String, dynamic> ? decoded['more'] : null;
    if (decoded is! Map<String, dynamic> ||
        decoded.length != (more is bool ? 4 : 3)) {
      debugPrint('Failed to update folder summary: invalid event');
      return;
    }
    final id = decoded['id'];
    final fileCount = decoded['num_entries'];
    final totalSize = decoded['total_size'];
    if (id is! int ||
        id <= 0 ||
        id > _kMaxNativeFileJobInt ||
        fileCount is! int ||
        fileCount < 0 ||
        fileCount > _kMaxNativeFileJobInt ||
        totalSize is! num ||
        !totalSize.isFinite ||
        totalSize < 0 ||
        (totalSize is double && totalSize >= 9223372036854775808.0)) {
      debugPrint('Failed to update folder summary: invalid event');
      return;
    }
    final bytes = totalSize.toInt();
    if (bytes != totalSize) {
      debugPrint('Failed to update folder summary: invalid event');
      return;
    }
    final jobIndex = getJob(id);
    if (jobIndex == -1) return;
    final job = jobTable[jobIndex];
    if (job.type != JobType.transfer) return;
    job.fileCount = fileCount;
    job.totalSize = bytes;
    job.listGoesOn = more == true;
    jobTable.refresh();
  }

  void clear() {
    jobTable.clear();
    jobResultListener.clear();
  }

  bool clearForSession(SessionID expectedSessionId) {
    if (!isCurrentSession(expectedSessionId)) return false;
    clear();
    return true;
  }

  bool removeJob(SessionID expectedSessionId, int id) {
    if (!isCurrentSession(expectedSessionId)) return false;
    final index = getJob(id);
    if (index == -1) return false;
    jobTable.removeAt(index);
    return true;
  }
}

class JobResultListener {
  JobResultListener(
      {this.maxPending = _kMaxPendingFileRequests,
      this.requestTimeout = kFileRequestTimeout}) {
    if (maxPending < 1) {
      throw ArgumentError.value(maxPending, 'maxPending');
    }
    if (requestTimeout.inMicroseconds < 1) {
      throw ArgumentError.value(requestTimeout, 'requestTimeout');
    }
  }

  final int maxPending;
  final Duration requestTimeout;
  final Map<_JobResultKey, _PendingJobResult> _pending = {};
  // Response routing can retire before native dispatch completes.
  final Map<_PendingJobResult, Future<void>?> _pendingTasks = {};

  void _releasePendingTask(_PendingJobResult pending) {
    _pendingTasks.remove(pending);
    _pendingFileRequestOwners.remove(pending);
  }

  Future<Map<String, dynamic>> dispatchAndWait(
      {required SessionID expectedSessionId,
      required int actionId,
      required int fileNum,
      required Future<void> Function() dispatch}) {
    if (actionId <= 0 ||
        actionId > _kMaxNativeFileJobInt ||
        fileNum < 0 ||
        fileNum > _kMaxNativeFileJobInt) {
      return Future.error(ArgumentError('Invalid file-job result owner'));
    }
    final key = _JobResultKey(expectedSessionId, actionId, fileNum);
    if (_pending.containsKey(key)) {
      return Future.error(StateError('File-job result is already pending'));
    }
    if (_pendingTasks.length >= maxPending) {
      return Future.error(StateError('File-job result capacity exhausted'));
    }
    final pending = _PendingJobResult();
    if (!_tryAdmitFileRequest(pending)) {
      return Future.error(StateError('File-job result capacity exhausted'));
    }
    _pending[key] = pending;
    _pendingTasks[pending] = null;
    pending.startTimeout(requestTimeout, () {
      if (!identical(_pending[key], pending)) return;
      // Keep an exact bounded tombstone. A late response must be consumed by
      // this owner instead of completing a same-key retry. The same deadline
      // also covers a bridge dispatch that never settles after an early event.
      pending.completeError(TimeoutException(
          'File-job transaction did not settle', requestTimeout));
    });

    late final Future<void> dispatchResult;
    try {
      dispatchResult = dispatch();
    } catch (error, stackTrace) {
      _releasePendingTask(pending);
      if (identical(_pending[key], pending)) _pending.remove(key);
      pending.completeError(error, stackTrace);
      return pending.future;
    }
    final completion = dispatchResult.then<void>((_) {
      pending.markDispatchSettled();
      if (pending.responseReceived || !identical(_pending[key], pending)) {
        _releasePendingTask(pending);
        if (identical(_pending[key], pending)) _pending.remove(key);
      }
    }, onError: (Object error, StackTrace stackTrace) {
      _releasePendingTask(pending);
      if (identical(_pending[key], pending)) {
        _pending.remove(key);
        pending.completeError(error, stackTrace);
      }
    });
    if (_pendingTasks.containsKey(pending)) {
      _pendingTasks[pending] = completion;
    }
    return pending.future;
  }

  bool tryComplete(
      SessionID expectedSessionId, Map<String, dynamic> event) {
    final actionId = JobController._eventInt(event['id'], minimum: 1);
    final fileNum = JobController._eventInt(event['file_num']);
    if (actionId == null || fileNum == null) return false;
    final key = _JobResultKey(expectedSessionId, actionId, fileNum);
    final pending = _pending[key];
    if (pending == null) return false;
    if (pending.isCompleted) {
      _retainLateResponseUntilDispatchSettles(key, pending);
      return false;
    }
    if (pending.responseReceived) return false;
    pending.complete(Map<String, dynamic>.unmodifiable(event));
    if (pending.dispatchSettled) {
      _pending.remove(key);
      _releasePendingTask(pending);
    }
    return true;
  }

  bool tryCompleteError(
      SessionID expectedSessionId, Map<String, dynamic> event) {
    final actionId = JobController._eventInt(event['id'], minimum: 1);
    final fileNum = JobController._eventInt(event['file_num']);
    final error = event['err'];
    if (actionId == null || fileNum == null || error is! String) return false;
    final key = _JobResultKey(expectedSessionId, actionId, fileNum);
    final pending = _pending[key];
    if (pending == null) return false;
    if (pending.isCompleted) {
      _retainLateResponseUntilDispatchSettles(key, pending);
      return false;
    }
    if (pending.responseReceived) return false;
    pending.completeResponseError(StateError(error));
    if (pending.dispatchSettled) {
      _pending.remove(key);
      _releasePendingTask(pending);
    }
    return true;
  }

  void _retainLateResponseUntilDispatchSettles(
      _JobResultKey key, _PendingJobResult pending) {
    if (!pending.markLateResponseReceived()) return;
    if (pending.dispatchSettled && identical(_pending[key], pending)) {
      _pending.remove(key);
      _releasePendingTask(pending);
    }
  }

  void clear() {
    final pending = _pendingTasks.keys.toList(growable: false);
    _pending.clear();
    final error = StateError('Superseded file-transfer session');
    for (final result in pending) {
      result.completeError(error);
      if (result.dispatchSettled) _releasePendingTask(result);
    }
  }
}

@immutable
class _JobResultKey {
  const _JobResultKey(this.sessionId, this.actionId, this.fileNum);

  final SessionID sessionId;
  final int actionId;
  final int fileNum;

  @override
  bool operator ==(Object other) =>
      other is _JobResultKey &&
      other.sessionId == sessionId &&
      other.actionId == actionId &&
      other.fileNum == fileNum;

  @override
  int get hashCode => Object.hash(sessionId, actionId, fileNum);
}

class _PendingJobResult {
  final Completer<Map<String, dynamic>> _done =
      Completer<Map<String, dynamic>>();
  Timer? _timer;
  bool _dispatchSettled = false;
  bool _responseReceived = false;
  Map<String, dynamic>? _responseValue;
  Object? _responseError;

  Future<Map<String, dynamic>> get future => _done.future;
  bool get dispatchSettled => _dispatchSettled;
  bool get isCompleted => _done.isCompleted;
  bool get responseReceived => _responseReceived;

  void startTimeout(Duration timeout, void Function() onTimeout) {
    _timer = Timer(timeout, onTimeout);
  }

  void complete(Map<String, dynamic> value) {
    if (_done.isCompleted) return;
    _responseReceived = true;
    _responseValue = value;
    _completeResponseIfDispatchSettled();
  }

  void completeError(Object error, [StackTrace? stackTrace]) {
    if (_done.isCompleted) return;
    _timer?.cancel();
    _timer = null;
    _done.completeError(error, stackTrace);
  }

  void completeResponseError(Object error) {
    if (_done.isCompleted) return;
    _responseReceived = true;
    _responseError = error;
    _completeResponseIfDispatchSettled();
  }

  void markDispatchSettled() {
    _dispatchSettled = true;
    _completeResponseIfDispatchSettled();
  }

  bool markLateResponseReceived() {
    if (!_done.isCompleted || _responseReceived) return false;
    _responseReceived = true;
    return true;
  }

  void _completeResponseIfDispatchSettled() {
    if (!_dispatchSettled || !_responseReceived || _done.isCompleted) return;
    _timer?.cancel();
    _timer = null;
    final error = _responseError;
    if (error != null) {
      _done.completeError(error);
      return;
    }
    final value = _responseValue;
    if (value == null) {
      _done.completeError(StateError('File-job result payload is missing'));
      return;
    }
    _done.complete(value);
  }
}

class FileFetcher {
  // Response lookup keys can retire while native dispatch is still running.
  final Map<_PendingFileRequest<Object?>, Future<void>?> _pendingTasks = {};
  final Map<String, _PendingFileRequest<FileDirectory>> _remoteTasks = {};
  final Map<String, _PendingFileRequest<List<FileDirectory>>>
      _remoteEmptyDirsTasks = {};
  final Map<int, _PendingFileRequest<FileDirectory>> _readRecursiveTasks = {};
  // Folders whose answer did not come in time.
  final Set<String> _unansweredPaths = {};

  final GetSessionID getSessionID;
  final FileFetcherRequests _requests;
  final int maxPending;
  final Duration requestTimeout;
  SessionID get sessionId => getSessionID();

  FileFetcher(this.getSessionID,
      {FileFetcherRequests? requests,
      this.maxPending = _kMaxPendingFileRequests,
      this.requestTimeout = kFileRequestTimeout})
      : _requests = requests ?? FileFetcherRequests.native {
    if (maxPending < 1) {
      throw ArgumentError.value(maxPending, 'maxPending');
    }
    if (requestTimeout.inMicroseconds < 1) {
      throw ArgumentError.value(requestTimeout, 'requestTimeout');
    }
  }

  int get _pendingCount => _pendingTasks.length;

  void _releasePendingTask(_PendingFileRequest<Object?> pending) {
    _pendingTasks.remove(pending);
    _pendingFileRequestOwners.remove(pending);
  }

  void cancelPending() {
    final pendingTasks = _pendingTasks.keys.toList(growable: false);
    _remoteTasks.clear();
    _remoteEmptyDirsTasks.clear();
    _readRecursiveTasks.clear();
    _unansweredPaths.clear();
    final error = StateError('Superseded file-transfer session');
    for (final task in pendingTasks) {
      task.completeError(error);
      if (task.dispatchSettled) _releasePendingTask(task);
    }
  }

  Future<String> _readLocal(ReadLocalDirectory request,
      SessionID expectedSessionId, String path, bool showHidden) {
    if (expectedSessionId != sessionId) {
      throw StateError('Superseded file-transfer session');
    }
    if (_pendingCount >= maxPending) {
      throw StateError('File request capacity exhausted');
    }
    final pending = _PendingFileRequest<String>(expectedSessionId, true);
    if (!_tryAdmitFileRequest(pending)) {
      throw StateError('File request capacity exhausted');
    }
    _pendingTasks[pending] = null;
    pending.startTimeout(requestTimeout, () {
      pending.completeError(TimeoutException(
          'Local directory request did not complete', requestTimeout));
    });
    try {
      // Logical cancellation retains the exact native completion and its slot.
      final completion = request(expectedSessionId, path, showHidden)
          .then<void>((value) {
        _releasePendingTask(pending);
        if (pending.isCompleted) return;
        try {
          if (expectedSessionId != sessionId) {
            pending.completeError(StateError('Superseded file-transfer session'));
          } else {
            pending.complete(value);
          }
        } catch (error, stackTrace) {
          pending.completeError(error, stackTrace);
        }
      }, onError: (Object error, StackTrace stackTrace) {
        _releasePendingTask(pending);
        pending.completeError(error, stackTrace);
      });
      if (_pendingTasks.containsKey(pending)) {
        _pendingTasks[pending] = completion;
      }
    } catch (error, stackTrace) {
      _releasePendingTask(pending);
      pending.completeError(error, stackTrace);
    }
    return pending.future;
  }

  _PendingFileRequest<T> _reserve<K, T>(
      Map<K, _PendingFileRequest<T>> tasks,
      K key,
      SessionID expectedSessionId,
      bool isLocal,
      String operation) {
    if (expectedSessionId != sessionId) {
      throw StateError('Superseded file-transfer session');
    }
    if (tasks.containsKey(key)) {
      throw StateError('$operation is already pending');
    }
    if (_pendingCount >= maxPending) {
      throw StateError('File request capacity exhausted');
    }
    final pending = _PendingFileRequest<T>(expectedSessionId, isLocal);
    if (!_tryAdmitFileRequest(pending)) {
      throw StateError('File request capacity exhausted');
    }
    tasks[key] = pending;
    _pendingTasks[pending] = null;
    pending.startTimeout(requestTimeout, () {
      if (!identical(tasks[key], pending) || pending.responseReceived) return;
      // Free the place, or this folder could never be opened again. If the
      // answer comes late, it lists the same folder as a repeated request.
      tasks.remove(key);
      if (identical(tasks, _remoteTasks) && key is String) {
        _unansweredPaths.add(key);
      }
      if (pending.dispatchSettled) _releasePendingTask(pending);
      pending.completeError(TimeoutException(
          '$operation did not receive a response', requestTimeout));
    });
    return pending;
  }

  Future<T> _dispatchAndWait<K, T>(
      Map<K, _PendingFileRequest<T>> tasks,
      K key,
      _PendingFileRequest<T> pending,
      Future<void> Function() dispatch) {
    late final Future<void> dispatchResult;
    try {
      dispatchResult = dispatch();
    } catch (error, stackTrace) {
      _releasePendingTask(pending);
      if (identical(tasks[key], pending)) {
        tasks.remove(key);
      }
      pending.completeError(error, stackTrace);
      return pending.future;
    }

    final completion = dispatchResult.then<void>((_) {
      pending.markDispatchSettled();
      if (pending.responseReceived || !identical(tasks[key], pending)) {
        _releasePendingTask(pending);
        if (identical(tasks[key], pending)) tasks.remove(key);
      }
    }, onError: (Object error, StackTrace stackTrace) {
      _releasePendingTask(pending);
      if (identical(tasks[key], pending)) {
        tasks.remove(key);
        pending.completeError(error, stackTrace);
      }
    });
    if (_pendingTasks.containsKey(pending)) {
      _pendingTasks[pending] = completion;
    }
    return pending.future;
  }

  bool _complete<K, T>(
      Map<K, _PendingFileRequest<T>> tasks,
      K key,
      SessionID expectedSessionId,
      bool isLocal,
      T value) {
    final pending = tasks[key];
    if (pending == null ||
        pending.expectedSessionId != expectedSessionId ||
        pending.isLocal != isLocal) {
      return false;
    }
    if (pending.responseReceived) return false;
    pending.complete(value);
    if (pending.dispatchSettled) {
      tasks.remove(key);
      _releasePendingTask(pending);
    }
    return true;
  }

  static bool? _parseIsLocal(Object? value) {
    if (value == 'true') return true;
    if (value == 'false') return false;
    return null;
  }

  bool tryCompleteEmptyDirsTask(SessionID expectedSessionId, Object? msg,
      Object? isLocalValue) {
    final isLocal = _parseIsLocal(isLocalValue);
    if (msg is! String || isLocal == null) return false;
    try {
      final map = jsonDecode(msg);
      final String path = map["path"];
      final List<dynamic> fdJsons = map["empty_dirs"];
      final List<FileDirectory> fds =
          fdJsons.map((fdJson) => FileDirectory.fromJson(fdJson)).toList();
      return _complete(_remoteEmptyDirsTasks, path, expectedSessionId,
          isLocal, fds);
    } catch (e) {
      debugPrint("tryCompleteJob err: $e");
      return false;
    }
  }

  bool tryCompleteTask(SessionID expectedSessionId, Object? msg,
      Object? isLocalValue) {
    final isLocal = _parseIsLocal(isLocalValue);
    if (msg is! String || isLocal == null) return false;
    try {
      final fd = FileDirectory.fromJson(jsonDecode(msg));
      if (fd.id > 0) {
        return _complete(_readRecursiveTasks, fd.id, expectedSessionId,
            isLocal, fd);
      } else if (fd.id == 0 && fd.path.isNotEmpty) {
        final late = _unansweredPaths.remove(fd.path);
        if (_remoteTasks.containsKey(fd.path)) {
          return _complete(
              _remoteTasks, fd.path, expectedSessionId, isLocal, fd);
        }
        // The home folder is requested with an empty path, and the answer names
        // it. So it is the one folder that nobody has asked for by name.
        return !late &&
            _complete(_remoteTasks, '', expectedSessionId, isLocal, fd);
      }
    } catch (e) {
      debugPrint("tryCompleteJob err: $e");
    }
    return false;
  }

  bool tryFailDirectory(
      SessionID expectedSessionId, Object? path, Object? error) {
    if (path is! String || error is! String) return false;
    final pending = _remoteTasks[path];
    if (pending == null ||
        pending.expectedSessionId != expectedSessionId ||
        pending.responseReceived) {
      return false;
    }
    pending.completeResponseError(StateError(error));
    if (pending.dispatchSettled) {
      _remoteTasks.remove(path);
      _releasePendingTask(pending);
    }
    return true;
  }

  // Validate the raw event at the response owner rather than trusting the
  // event handler to derive an action identity.
  bool tryCompleteRecursiveTaskWithError(
      SessionID expectedSessionId, Map<String, dynamic> event) {
    final id = JobController._eventInt(event['id'], minimum: 1);
    final error = event['err'];
    if (id == null || error is! String) return false;
    final pending = _readRecursiveTasks[id];
    if (pending == null ||
        pending.expectedSessionId != expectedSessionId) {
      return false;
    }
    if (pending.responseReceived) return false;
    pending.completeResponseError(StateError(error));
    if (pending.dispatchSettled) {
      _readRecursiveTasks.remove(id);
      _releasePendingTask(pending);
    }
    return true;
  }

  Future<List<FileDirectory>> readEmptyDirs(
      String path, bool isLocal, bool showHidden,
      {SessionID? expectedSessionId}) async {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (isLocal) {
      final res = await _readLocal(_requests.readLocalEmptyDirectories,
          selectedSessionId, path, showHidden);

      final List<dynamic> fdJsons = jsonDecode(res);

      return fdJsons
          .map((fdJson) => FileDirectory.fromJson(fdJson))
          .toList();
    }
    final pending = _reserve(_remoteEmptyDirsTasks, path, selectedSessionId,
        false, 'Remote empty-directory request');
    return _dispatchAndWait(_remoteEmptyDirsTasks, path, pending,
        () => _requests.readEmptyDirectories(
            selectedSessionId, path, showHidden));
  }

  Future<FileDirectory> fetchDirectory(
      String path, bool isLocal, bool showHidden,
      {SessionID? expectedSessionId}) async {
    final selectedSessionId = expectedSessionId ?? sessionId;
    if (isLocal) {
      final res = await _readLocal(_requests.readLocalDirectory,
          selectedSessionId, path, showHidden);
      return FileDirectory.fromJson(jsonDecode(res));
    }
    final asked = _remoteTasks[path];
    if (asked != null &&
        asked.expectedSessionId == selectedSessionId &&
        !asked.isCompleted) {
      return asked.future;
    }
    final pending = _reserve(_remoteTasks, path, selectedSessionId, false,
        'Remote directory request');
    return _dispatchAndWait(_remoteTasks, path, pending,
        () => _requests.readDirectory(selectedSessionId, path, showHidden));
  }

  Future<FileDirectory> fetchDirectoryRecursiveToRemove(
      int actID, String path, bool isLocal, bool showHidden,
      {SessionID? expectedSessionId}) async {
    // TODO test Recursive is show hidden default?
    if (actID <= 0 || actID > _kMaxNativeFileJobInt) {
      throw ArgumentError.value(
          actID, 'actID', 'must be a positive 32-bit integer');
    }
    final selectedSessionId = expectedSessionId ?? sessionId;
    final pending = _reserve(_readRecursiveTasks, actID, selectedSessionId,
        isLocal, 'Recursive directory request');
    return _dispatchAndWait(
        _readRecursiveTasks,
        actID,
        pending,
        () => _requests.readDirectoryTree(
            selectedSessionId, actID, path, !isLocal, showHidden));
  }
}

class _PendingFileRequest<T> {
  _PendingFileRequest(this.expectedSessionId, this.isLocal);

  final SessionID expectedSessionId;
  final bool isLocal;
  final Completer<T> _done = Completer<T>();
  Timer? _timer;
  bool _dispatchSettled = false;
  bool _responseReceived = false;

  Future<T> get future => _done.future;
  bool get dispatchSettled => _dispatchSettled;
  bool get isCompleted => _done.isCompleted;
  bool get responseReceived => _responseReceived;

  void startTimeout(Duration timeout, void Function() onTimeout) {
    if (_timer != null || _done.isCompleted) {
      throw StateError('File request timeout already started');
    }
    _timer = Timer(timeout, onTimeout);
  }

  void complete(T value) {
    if (_done.isCompleted) return;
    _responseReceived = true;
    _timer?.cancel();
    _timer = null;
    _done.complete(value);
  }

  void completeError(Object error, [StackTrace? stackTrace]) {
    if (_done.isCompleted) return;
    _timer?.cancel();
    _timer = null;
    _done.completeError(error, stackTrace);
  }

  void completeResponseError(Object error) {
    if (_done.isCompleted) return;
    _responseReceived = true;
    _timer?.cancel();
    _timer = null;
    _done.completeError(error);
  }

  void markDispatchSettled() {
    _dispatchSettled = true;
  }
}

class FileDirectory {
  List<Entry> entries = [];
  int id = 0;
  String path = "";
  // These are the first files only.
  bool more = false;

  FileDirectory();

  FileDirectory.fromJson(Map<String, dynamic> json) {
    id = json['id'];
    path = json['path'];
    more = json['more'] == true;
    json['entries'].forEach((v) {
      entries.add(Entry.fromJson(v));
    });
  }

  // A directory lists its own entries, so a name that is not one path component
  // cannot come from an honest peer, and every path built from it would point
  // somewhere other than the row the user sees.
  void checkEntryNames(bool isWindows) {
    for (final entry in entries) {
      if (!PathUtil.isSingleName(entry.name, isWindows)) {
        throw FormatException(
            'The other computer listed an invalid file name', entry.name);
      }
    }
  }

  // The list of a whole folder names what is below it, for example `sub\a.txt`.
  void checkPathsBelow(bool isWindows) {
    for (final entry in entries) {
      final names = entry.name.split(isWindows ? RegExp(r'[/\\]') : '/');
      if (!names.every((name) =>
          PathUtil.isSingleName(name, isWindows) &&
          !(isWindows && name.contains(':')))) {
        throw FormatException(
            'The other computer listed a file outside of the folder',
            entry.name);
      }
    }
  }

  // generate full path for every entry , init sort style if need.
  format(bool isWindows, {SortBy? sort, bool ascending = true}) {
    for (var entry in entries) {
      entry.path = PathUtil.join(path, entry.name, isWindows);
    }
    if (sort != null) {
      changeSortStyle(sort, ascending: ascending);
    }
  }

  changeSortStyle(SortBy sort, {bool ascending = true}) {
    entries = sortEntries(entries, sort, ascending);
  }

  clear() {
    entries = [];
    id = 0;
    path = "";
  }
}

class Entry {
  int entryType = 4;
  int modifiedTime = 0;
  String name = "";
  String path = "";
  int size = 0;

  Entry();

  Entry.fromJson(Map<String, dynamic> json) {
    entryType = json['entry_type'];
    modifiedTime = json['modified_time'];
    name = json['name'];
    size = json['size'];
  }

  bool get isFile => entryType > 3;

  bool get isDirectory => entryType < 3;

  bool get isDrive => entryType == 3;

  String lastModifiedText() => formatFileModifiedTime(modifiedTime);
}

enum JobState { none, inProgress, done, error, paused }

extension JobStateDisplay on JobState {
  String display() {
    switch (this) {
      case JobState.none:
        return translate("Waiting");
      case JobState.inProgress:
        return translate("Transfer file");
      case JobState.done:
        return translate("Finished");
      case JobState.error:
        return translate("Error");
      case JobState.paused:
        return translate("Goes on when you connect again");
      default:
        return "";
    }
  }
}

enum JobType { none, transfer, deleteFile, deleteDir }

class JobProgress {
  JobType type = JobType.none;
  JobState state = JobState.none;
  var recvJobRes = false;
  var id = 0;
  var fileNum = 0;
  var speed = 0.0;
  var finishedSize = 0;
  var totalSize = 0;
  var fileCount = 0;
  // More files are being found, so the count and the size are not the totals.
  var listGoesOn = false;
  // [isRemote == true] means [remote -> local]
  // var isRemote = false;
  // to-do use enum
  var isRemoteToLocal = false;
  var jobName = "";
  var fileName = "";
  var remote = "";
  var to = "";
  var showHidden = false;
  var err = "";
  // What the user should know about the result, such as names that had to be changed.
  var note = "";
  int lastTransferredSize = 0;

  double get percent =>
      totalSize > 0 && !listGoesOn
          ? (finishedSize / totalSize).clamp(0.0, 1.0).toDouble()
          : 0.0;
  String get percentText =>
      listGoesOn ? '' : '${(percent * 100).toStringAsFixed(0)}%';

  clear() {
    type = JobType.none;
    state = JobState.none;
    recvJobRes = false;
    id = 0;
    fileNum = 0;
    speed = 0;
    finishedSize = 0;
    jobName = "";
    fileName = "";
    fileCount = 0;
    listGoesOn = false;
    remote = "";
    to = "";
    err = "";
    note = "";
  }

  String display() {
    if (type == JobType.transfer) {
      if (state == JobState.done && err == "skipped") {
        return translate("Skipped");
      }
    } else if (type == JobType.deleteFile) {
      if (err == "cancel") {
        return translate("Cancel");
      }
    }

    return state.display();
  }

  String getStatus() {
    int handledFileCount = recvJobRes ? fileNum + 1 : fileNum;
    if (handledFileCount >= fileCount) {
      handledFileCount = fileCount;
    }
    if (state == JobState.done) {
      handledFileCount = fileCount;
      finishedSize = totalSize;
    }
    final orMore = listGoesOn ? "+" : "";
    final filesStr = "$handledFileCount/$fileCount$orMore files";
    final sizeStr = totalSize > 0
        ? "${readableFileSize(totalSize.toDouble())}$orMore"
        : "";
    final sizePercentStr = totalSize > 0 && finishedSize > 0
        ? "${readableFileSize(finishedSize.toDouble())} / $sizeStr"
        : "";
    if (type == JobType.deleteFile) {
      return display();
    } else if (type == JobType.deleteDir) {
      var res = '';
      if (state == JobState.done || state == JobState.error) {
        res = display();
      }
      if (filesStr.isNotEmpty) {
        if (res.isNotEmpty) {
          res += " ";
        }
        res += filesStr;
      }

      if (sizeStr.isNotEmpty) {
        if (res.isNotEmpty) {
          res += ", ";
        }
        res += sizeStr;
      }
      return res;
    } else if (type == JobType.transfer) {
      var res = "";
      if (state != JobState.inProgress && state != JobState.none) {
        res += display();
      }
      if ((state == JobState.paused || state == JobState.error) &&
          err.isNotEmpty) {
        res += ': $err';
      }
      if (filesStr.isNotEmpty) {
        if (res.isNotEmpty) {
          res += ", ";
        }
        res += filesStr;
      }
      if (sizeStr.isNotEmpty && state != JobState.inProgress) {
        if (res.isNotEmpty) {
          res += ", ";
        }
        res += sizeStr;
      }
      if (sizePercentStr.isNotEmpty && state == JobState.inProgress) {
        if (res.isNotEmpty) {
          res += ", ";
        }
        res += sizePercentStr;
      }
      if (note.isNotEmpty) {
        res += ". $note";
      }
      return res;
    }
    return '';
  }
}

class PathUtil {
  static final windowsContext = path.Context(style: path.Style.windows);
  static final posixContext = path.Context(style: path.Style.posix);

  /// Whether [name] is exactly one component of a path, and so names an entry
  /// of the directory that lists it.
  /// Windows has a list of its drives where other systems have a root folder, and the window names it "/". What is
  /// sent or made there would land on the drive of the program, mostly C:\.
  static bool isDriveList(String path, bool isWindows) =>
      isWindows && path == '/';

  static bool isSingleName(String name, bool isWindows) =>
      name.isNotEmpty &&
      name != '.' &&
      name != '..' &&
      !name.contains(isWindows ? RegExp(r'[/\\\x00]') : RegExp(r'[/\x00]'));

  /// Joins one name to [directory]. [join] discards [directory] when the name
  /// is absolute, so a name from another computer must never reach it.
  static String joinName(String directory, String name, bool isWindows) {
    if (!isSingleName(name, isWindows) || (isWindows && name.contains(':'))) {
      throw FormatException('Not a file name', name);
    }
    return join(directory, name, isWindows);
  }

  static String join(String path1, String path2, bool isWindows) {
    final pathUtil = isWindows ? windowsContext : posixContext;
    return pathUtil.join(path1, path2);
  }

  static List<String> split(String path, bool isWindows) {
    final pathUtil = isWindows ? windowsContext : posixContext;
    return pathUtil.split(path);
  }

  static String convert(String path, bool isMainWindows, bool isOtherWindows) {
    final mainPathUtil = isMainWindows ? windowsContext : posixContext;
    final otherPathUtil = isOtherWindows ? windowsContext : posixContext;
    return otherPathUtil.joinAll(mainPathUtil.split(path));
  }

  static String dirname(String path, bool isWindows) {
    final pathUtil = isWindows ? windowsContext : posixContext;
    return pathUtil.dirname(path);
  }

  static bool isSameOrDescendant(
      String candidate, String ancestor, bool isWindows) {
    final pathUtil = isWindows ? windowsContext : posixContext;
    var normalizedCandidate = pathUtil.normalize(candidate);
    var normalizedAncestor = pathUtil.normalize(ancestor);
    if (isWindows) {
      normalizedCandidate = normalizedCandidate.toLowerCase();
      normalizedAncestor = normalizedAncestor.toLowerCase();
    }
    if (normalizedCandidate == normalizedAncestor) return true;
    final separator = isWindows ? r'\' : '/';
    final prefix = normalizedAncestor.endsWith(separator)
        ? normalizedAncestor
        : '$normalizedAncestor$separator';
    return normalizedCandidate.startsWith(prefix);
  }

  static bool validName(String name, bool isWindows) {
    final unixFileNamePattern = RegExp(r'^[^/\0]+$');
    final windowsFileNamePattern = RegExp(r'^[^<>:"/\\|?*]+$');
    final reg = isWindows ? windowsFileNamePattern : unixFileNamePattern;
    return reg.hasMatch(name);
  }
}

class DirectoryOptions {
  String home;
  bool showHidden;
  bool isWindows;

  DirectoryOptions(
      {this.home = "", this.showHidden = false, this.isWindows = false});

  clear() {
    home = "";
    showHidden = false;
    isWindows = false;
  }
}

class SelectedItems {
  final bool isLocal;
  final items = RxList<Entry>.empty(growable: true);

  SelectedItems({required this.isLocal});

  void add(Entry e) {
    if (e.isDrive) return;
    if (!items.contains(e)) {
      items.add(e);
    }
  }

  void remove(Entry e) {
    items.remove(e);
  }

  void clear() {
    items.clear();
  }

  void selectAll(List<Entry> entries) {
    items.clear();
    items.addAll(entries.where((entry) => !entry.isDrive));
  }

  static bool valid(RxList<Entry> items) {
    if (items.isNotEmpty) {
      // exclude DirDrive type
      return items.any((item) => !item.isDrive);
    }
    return false;
  }
}

/// Folders and drives come first and have no size or type to sort by. Only dates sort them together
/// with the files. "Ascending" is what the first click asks for: from A to Z, but the newest and the
/// largest first.
@visibleForTesting
List<Entry> sortEntries(List<Entry> list, SortBy sortType, bool ascending) {
  int byName(Entry a, Entry b) =>
      a.name.toLowerCase().compareTo(b.name.toLowerCase());
  String extension(Entry entry) => entry.name.toLowerCase().split('.').last;
  int compare(Entry a, Entry b) {
    switch (sortType) {
      case SortBy.name:
        return byName(a, b);
      case SortBy.modified:
        return b.modifiedTime.compareTo(a.modifiedTime);
      case SortBy.type:
        return extension(a).compareTo(extension(b));
      case SortBy.size:
        return b.size.compareTo(a.size);
    }
  }

  List<Entry> sorted(Iterable<Entry> entries, Comparator<Entry> comparator) =>
      entries.toList()
        ..sort((a, b) {
          final order = comparator(a, b);
          return ascending ? order : -order;
        });

  if (sortType == SortBy.modified) return sorted(list, compare);
  return [
    ...sorted(list.where((entry) => !entry.isFile), byName),
    ...sorted(list.where((entry) => entry.isFile), compare),
  ];
}

/// Define a general queue which can accepts different dialog type.
///
/// [Visibility]
/// The `_FileDialogType` and `_DialogEvent` are invisible for other models.
enum FileDialogType { overwrite }

class _FileDialogEvent
    extends BaseEvent<FileDialogType, FileOverrideConfirmation> {
  final WeakReference<FileModel> fileModel;
  final SessionID expectedSessionId;
  bool? _overrideConfirm;
  bool _skip = false;

  _FileDialogEvent(
      this.fileModel, this.expectedSessionId, super.type, super.data);

  void setOverrideConfirm(bool? confirm) {
    _overrideConfirm = confirm;
  }

  void setSkip(bool skip) {
    _skip = skip;
  }

  @override
  EventCallback<FileOverrideConfirmation>? findCallback(FileDialogType type) {
    final model = fileModel.target;
    if (model == null || !model._isCurrentSession(expectedSessionId)) {
      return null;
    }
    switch (type) {
      case FileDialogType.overwrite:
        return (data) async {
          await model.overrideFileConfirm(data,
              expectedSessionId: expectedSessionId,
              overrideConfirm: _overrideConfirm,
              skip: _skip);
        };
    }
  }
}

class FileDialogEventLoop
    extends BaseEventLoop<FileDialogType, FileOverrideConfirmation> {
  static const int maxOwnedConfirmations = 64;

  FileDialogEventLoop() : super(maxOwnedEvents: maxOwnedConfirmations);

  bool? _overrideConfirm;
  bool _skip = false;

  @override
  void onEventsRetired() {
    _overrideConfirm = null;
    _skip = false;
  }

  @override
  Future<void> onPreConsume(
      BaseEvent<FileDialogType, FileOverrideConfirmation> evt) async {
    final event = evt as _FileDialogEvent;
    event.setOverrideConfirm(_overrideConfirm);
    event.setSkip(_skip);
    debugPrint(
        "FileDialogEventLoop: consuming<jobId: ${evt.data.jobId} overrideConfirm: $_overrideConfirm, skip: $_skip>");
  }

  @override
  Future<void> onEventsClear() {
    _overrideConfirm = null;
    _skip = false;
    return super.onEventsClear();
  }

  @override
  void onTerminalError(
      BaseEvent<FileDialogType, FileOverrideConfirmation>? event,
      Object error,
      StackTrace stackTrace) {
    final fileEvent = event;
    if (fileEvent is _FileDialogEvent) {
      final ffi = fileEvent.fileModel.target?.parent.target;
      if (ffi != null) {
        ffi.reportFileDialogFailure(fileEvent.expectedSessionId);
        return;
      }
    }
    super.onTerminalError(event, error, stackTrace);
  }

  void setOverrideConfirm(bool? confirm) {
    _overrideConfirm = confirm;
  }

  void setSkip(bool skip) {
    _skip = skip;
  }
}
