import 'dart:async';
import 'dart:io';
import 'dart:math';

import 'package:flutter_hbb/common/widgets/administrator_rights.dart';
import 'package:flutter_hbb/common/widgets/overlay.dart';
import 'package:flutter_hbb/common/widgets/dialog.dart';
import 'package:flutter_hbb/common/widgets/popup_menu_position.dart';
import 'package:flutter_hbb/common/widgets/start_ellipsis_text.dart';
import 'package:flutter_hbb/desktop/widgets/dragable_divider.dart';
import 'package:percent_indicator/percent_indicator.dart';
import 'package:desktop_drop/desktop_drop.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_breadcrumb/flutter_breadcrumb.dart';
import 'package:flutter_hbb/desktop/widgets/list_search_action_listener.dart';
import 'package:flutter_hbb/desktop/widgets/menu_button.dart';
import 'package:flutter_hbb/desktop/widgets/shown_drop_target.dart';
import 'package:flutter_hbb/desktop/widgets/tabbar_widget.dart';
import 'package:flutter_hbb/models/file_model.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:get/get.dart';
import 'package:flutter_hbb/web/dummy.dart'
    if (dart.library.html) 'package:flutter_hbb/web/web_unique.dart';

import '../../consts.dart';
import '../../desktop/widgets/material_mod_popup_menu.dart' as mod_menu;
import '../../common.dart';
import '../../models/model.dart';
import '../../models/platform_model.dart';
import '../widgets/popup_menu.dart';

/// status of location bar
enum LocationStatus {
  /// normal bread crumb bar
  bread,

  /// show path text field
  pathLocation,

  /// show file search bar text field
  fileSearchBar
}

/// The status of currently focused scope of the mouse
enum MouseFocusScope {
  /// Mouse is in local field.
  local,

  /// Mouse is in remote field.
  remote,

  /// Mouse is not in local field, remote neither.
  none
}

class FileManagerPage extends StatefulWidget {
  FileManagerPage(
      {Key? key,
      required this.id,
      required this.password,
      this.tabController,
      this.connToken})
      : super(key: key);
  final String id;
  final String? password;
  final String? connToken;
  final DesktopTabController? tabController;
  final SimpleWrapper<State<FileManagerPage>?> _lastState = SimpleWrapper(null);

  FFI get ffi => (_lastState.value! as _FileManagerPageState)._ffi;

  /// Returns when the other computer knows that the session is over. With its last window the program can end. If it
  /// were faster, the other computer would wait for this one to come back, for minutes.
  Future<void> prepareForRemoval() async {
    final state = _lastState.value;
    if (state is _FileManagerPageState) await state._closeSession();
  }

  @override
  State<StatefulWidget> createState() {
    final state = _FileManagerPageState();
    _lastState.value = state;
    return state;
  }
}

class _FileManagerPageState extends State<FileManagerPage>
    with AutomaticKeepAliveClientMixin, WidgetsBindingObserver {
  final _mouseFocusScope = Rx<MouseFocusScope>(MouseFocusScope.none);

  final _dropMaskVisible = false.obs; // TODO impl drop mask
  final _overlayKeyState = OverlayKeyState();
  final _uniqueKey = UniqueKey();

  late FFI _ffi;
  late final SessionID _sessionId;
  Future<void>? _closing;

  FileModel get model => _ffi.fileModel;
  JobController get jobController => model.jobController;

  @override
  void initState() {
    super.initState();
    _ffi = FFI(null);
    _sessionId = _ffi.start(widget.id,
        isFileTransfer: true,
        password: widget.password,
        connToken: widget.connToken);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_ffi.isCurrentSession(_sessionId)) return;
      _ffi.dialogManager
          .showLoading(translate('Connecting...'), onCancel: closeConnection);
    });
    Get.put<FFI>(_ffi, tag: 'ft_${widget.id}');
    WakelockManager.enable(_uniqueKey);
    if (isWeb) {
      _ffi.ffiModel.updateEventListener(_sessionId, widget.id);
    }
    debugPrint("File manager page init success with id ${widget.id}");
    _ffi.dialogManager.setOverlayState(_overlayKeyState);
    WidgetsBinding.instance.addObserver(this);
  }

  Future<void> _closeSession() => _closing ??= () async {
        try {
          try {
            await model.close(_sessionId);
          } catch (error, stackTrace) {
            debugPrint('Failed to close file model session $_sessionId: $error');
            debugPrintStack(stackTrace: stackTrace);
          }
          await _ffi.close(expectedSessionId: _sessionId);
        } catch (error, stackTrace) {
          debugPrint('Failed to finish file session $_sessionId cleanup: $error');
          debugPrintStack(stackTrace: stackTrace);
        } finally {
          if (_ffi.sessionId == _sessionId) {
            _ffi.dialogManager.dismissAll();
          }
          Get.delete<FFI>(tag: 'ft_${widget.id}');
        }
      }();

  @override
  void dispose() {
    WakelockManager.disable(_uniqueKey);
    unawaited(_closeSession());
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  bool get wantKeepAlive => true;

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    super.didChangeAppLifecycleState(state);
    if (state == AppLifecycleState.resumed) {
      jobController.jobTable.refresh();
    }
  }

  Widget willPopScope(Widget child) {
    if (isWeb) {
      return WillPopScope(
        onWillPop: () async {
          clientClose(_sessionId, _ffi);
          return false;
        },
        child: child,
      );
    } else {
      return child;
    }
  }

  @override
  Widget build(BuildContext context) {
    super.build(context);
    return Overlay(key: _overlayKeyState.key, initialEntries: [
      OverlayEntry(builder: (_) {
        return willPopScope(Scaffold(
          backgroundColor: Theme.of(context).scaffoldBackgroundColor,
          body: Stack(fit: StackFit.passthrough, children: [
            Row(
              children: [
                if (!isWeb)
                  Flexible(
                      flex: 3,
                      child: dropArea(FileManagerView(
                          model.localController,
                          _ffi,
                          _mouseFocusScope,
                          _sessionId))),
                Flexible(
                    flex: 3,
                    child: dropArea(FileManagerView(
                        model.remoteController,
                        _ffi,
                        _mouseFocusScope,
                        _sessionId))),
                Flexible(flex: 2, child: statusList())
              ],
            ),
            SilenceNotice(_ffi),
          ]),
        ));
      })
    ]);
  }

  Widget dropArea(FileManagerView fileView) {
    return ShownDropTarget(
        onDragDone: (detail) async =>
            await handleDragDone(detail, fileView.controller.isLocal),
        onDragEntered: (enter) {
          _dropMaskVisible.value = true;
        },
        onDragExited: (exit) {
          _dropMaskVisible.value = false;
        },
        child: fileView);
  }

  Widget generateCard(Widget child) {
    return Container(
      decoration: BoxDecoration(
        color: Theme.of(context).cardColor,
        borderRadius: BorderRadius.all(
          Radius.circular(15.0),
        ),
      ),
      child: child,
    );
  }

  /// transfer status list
  /// watch transfer status
  Widget statusList() {
    Widget getIcon(JobProgress job) {
      final color = Theme.of(context).tabBarTheme.labelColor;
      switch (job.type) {
        case JobType.deleteDir:
        case JobType.deleteFile:
          return Icon(Icons.delete_outline, color: color);
        default:
          return Transform.rotate(
            angle: isWeb
                ? job.isRemoteToLocal
                    ? pi / 2
                    : pi / 2 * 3
                : job.isRemoteToLocal
                    ? pi
                    : 0,
            child: Icon(Icons.arrow_forward_ios, color: color),
          );
      }
    }

    statusListView(List<JobProgress> jobs) => ListView.builder(
          controller: ScrollController(),
          itemBuilder: (BuildContext context, int index) {
            final item = jobs[index];
            final status = item.getStatus();
            return Padding(
              padding: const EdgeInsets.only(bottom: 5),
              child: generateCard(
                Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Row(
                      crossAxisAlignment: CrossAxisAlignment.center,
                      children: [
                        getIcon(item)
                            .marginSymmetric(horizontal: 10, vertical: 12),
                        Expanded(
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Tooltip(
                                waitDuration: Duration(milliseconds: 500),
                                message: item.jobName,
                                child: StartEllipsisText(item.jobName),
                              ),
                              Tooltip(
                                waitDuration: Duration(milliseconds: 500),
                                message: status,
                                child: Text(status,
                                    style: TextStyle(
                                      fontSize: 12,
                                      color: MyTheme.darkGray,
                                    )).marginOnly(top: 6),
                              ),
                              Offstage(
                                offstage: item.type != JobType.transfer ||
                                    item.state != JobState.inProgress,
                                child: LinearPercentIndicator(
                                  animateFromLastPercent: true,
                                  center: Text(item.percentText),
                                  barRadius: Radius.circular(15),
                                  percent: item.percent,
                                  progressColor: MyTheme.accent,
                                  backgroundColor: Theme.of(context).hoverColor,
                                  lineHeight: kDesktopFileTransferRowHeight,
                                ).paddingSymmetric(vertical: 8),
                              ),
                            ],
                          ),
                        ),
                        Row(
                          mainAxisAlignment: MainAxisAlignment.end,
                          children: [
                            Offstage(
                              offstage: item.state != JobState.paused,
                              child: MenuButton(
                                tooltip: translate("Resume"),
                                onPressed: () async {
                                  await jobController.resumeJob(item.id,
                                      expectedSessionId: _sessionId);
                                },
                                child: SvgPicture.asset(
                                  "assets/refresh.svg",
                                  colorFilter: svgColor(Colors.white),
                                ),
                                color: MyTheme.accent,
                                hoverColor: MyTheme.accent80,
                              ),
                            ),
                            MenuButton(
                              tooltip: translate("Delete"),
                              child: SvgPicture.asset(
                                "assets/close.svg",
                                colorFilter: svgColor(Colors.white),
                              ),
                              onPressed: () async {
                                final expectedSessionId = _sessionId;
                                final canceled = await jobController.cancelJob(
                                    item.id,
                                    expectedSessionId: expectedSessionId);
                                if (canceled) {
                                  jobController.removeJob(
                                      expectedSessionId, item.id);
                                }
                              },
                              color: MyTheme.accent,
                              hoverColor: MyTheme.accent80,
                            ),
                          ],
                        ).marginAll(12),
                      ],
                    ),
                  ],
                ),
              ),
            );
          },
          itemCount: jobController.jobTable.length,
        );

    return PreferredSize(
      preferredSize: const Size(200, double.infinity),
      child: Container(
          margin: const EdgeInsets.only(top: 16.0, bottom: 16.0, right: 16.0),
          padding: const EdgeInsets.all(8.0),
          child: Obx(
            () => jobController.jobTable.isEmpty
                ? generateCard(
                    Center(
                      child: Column(
                        mainAxisAlignment: MainAxisAlignment.center,
                        children: [
                          SvgPicture.asset(
                            "assets/transfer.svg",
                            colorFilter: svgColor(
                                Theme.of(context).tabBarTheme.labelColor),
                            height: 40,
                          ).paddingOnly(bottom: 10),
                          Text(
                            translate("No transfers in progress"),
                            textAlign: TextAlign.center,
                            textScaler: TextScaler.linear(1.20),
                            style: TextStyle(
                                color:
                                    Theme.of(context).tabBarTheme.labelColor),
                          ),
                        ],
                      ),
                    ),
                  )
                : statusListView(jobController.jobTable),
          )),
    );
  }

  Future<void> handleDragDone(DropDoneDetails details, bool isLocal) async {
    final expectedSessionId = _sessionId;
    if (!_ffi.isCurrentSession(expectedSessionId)) return;
    if (isLocal) {
      // ignore local
      return;
    }
    // What is dropped onto the list of the other computer are files of this one.
    final items = SelectedItems(isLocal: true);
    for (var file in details.files) {
      final isFolder = FileSystemEntity.isDirectorySync(file.path);
      items.add(Entry()
        ..entryType = isFolder ? 0 : 4
        ..path = file.path
        ..name = file.name
        ..size = isFolder ? 0 : File(file.path).lengthSync());
    }
    await model.localController.sendFiles(
        items, model.remoteController.directoryData(),
        expectedSessionId: expectedSessionId);
  }
}

class FileManagerView extends StatefulWidget {
  final FileController controller;
  final FFI _ffi;
  final Rx<MouseFocusScope> _mouseFocusScope;
  final SessionID expectedSessionId;

  FileManagerView(this.controller, this._ffi, this._mouseFocusScope,
      this.expectedSessionId);

  @override
  State<StatefulWidget> createState() => _FileManagerViewState();
}

/// The buttons above a list of files. In a narrow window "Send" and "Receive" move below the others, so that they cover none.
class FileButtons extends StatelessWidget {
  const FileButtons(
      {super.key,
      required this.isLocal,
      required this.buttons,
      required this.send});

  final bool isLocal;
  final List<Widget> buttons;
  final List<Widget> send;

  @override
  Widget build(BuildContext context) => SizedBox(
        width: double.infinity,
        child: Wrap(
          textDirection: isLocal ? TextDirection.ltr : TextDirection.rtl,
          // In languages from right to left the buttons stand beside "Send", so that the menu of the last one fits below it.
          alignment: Directionality.of(context) == TextDirection.ltr
              ? WrapAlignment.spaceBetween
              : WrapAlignment.end,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            Wrap(children: buttons),
            Wrap(
                textDirection: isLocal ? TextDirection.ltr : TextDirection.rtl,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: send),
          ],
        ),
      );
}

class _FileManagerViewState extends State<FileManagerView> {
  static const _dividerThickness = 1.0;
  static const _dividerPadding = EdgeInsets.all(1.0);
  double get _dividerWidth => _dividerThickness + _dividerPadding.horizontal;

  final _locationStatus = LocationStatus.bread.obs;
  final _locationNode = FocusNode();
  final _locationBarKey = GlobalKey();
  final _searchText = "".obs;
  final _breadCrumbScroller = ScrollController();
  final _keyboardNode = FocusNode();
  final _listSearchBuffer = TimeoutStringBuffer();
  final _nameColWidth = 0.0.obs;
  final _modifiedColWidth = 0.0.obs;
  final _fileListScrollController = ScrollController();
  final _globalHeaderKey = GlobalKey();
  late final StreamSubscription<FileDirectory> _directorySubscription;
  Timer? _breadCrumbTimer;

  /// [_lastClickTime], [_lastClickEntry] help to handle double click
  var _lastClickTime =
      DateTime.now().millisecondsSinceEpoch - bind.getDoubleClickTime() - 1000;
  Entry? _lastClickEntry;

  double? _windowWidthPrev;
  double _fileTransferMinimumWidth = 0.0;

  FileController get controller => widget.controller;
  bool get isLocal => widget.controller.isLocal;
  FFI get _ffi => widget._ffi;
  SessionID get expectedSessionId => widget.expectedSessionId;
  bool get isCurrentSession => _ffi.isCurrentSession(expectedSessionId);
  SelectedItems get selectedItems => controller.selectedItems;

  @override
  void initState() {
    super.initState();
    // register location listener
    _locationNode.addListener(onLocationFocusChanged);
    _directorySubscription =
        controller.directory.listen((e) => breadCrumbScrollToEnd());
  }

  @override
  void dispose() {
    _locationNode.removeListener(onLocationFocusChanged);
    unawaited(_directorySubscription.cancel());
    _breadCrumbTimer?.cancel();
    _locationNode.dispose();
    _keyboardNode.dispose();
    _breadCrumbScroller.dispose();
    _fileListScrollController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    _handleColumnPorportions();
    return Container(
      margin: const EdgeInsets.all(16.0),
      padding: const EdgeInsets.all(8.0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          headTools(),
          Expanded(
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(
                  child: MouseRegion(
                    onEnter: (evt) {
                      if (!isCurrentSession) return;
                      widget._mouseFocusScope.value = isLocal
                          ? MouseFocusScope.local
                          : MouseFocusScope.remote;
                      _keyboardNode.requestFocus();
                    },
                    onExit: (evt) {
                      if (isCurrentSession) {
                        widget._mouseFocusScope.value = MouseFocusScope.none;
                      }
                    },
                    child: _buildFileList(context, _fileListScrollController),
                  ),
                )
              ],
            ),
          ),
        ],
      ),
    );
  }

  void _handleColumnPorportions() {
    final windowWidthNow = MediaQuery.of(context).size.width;
    if (_windowWidthPrev == null) {
      _windowWidthPrev = windowWidthNow;
      final defaultColumnWidth = windowWidthNow * 0.115;
      _fileTransferMinimumWidth = defaultColumnWidth / 3;
      _nameColWidth.value = defaultColumnWidth;
      _modifiedColWidth.value = defaultColumnWidth;
    }

    if (_windowWidthPrev != windowWidthNow) {
      final difference = windowWidthNow / _windowWidthPrev!;
      _windowWidthPrev = windowWidthNow;
      _fileTransferMinimumWidth *= difference;
      _nameColWidth.value *= difference;
      _modifiedColWidth.value *= difference;
    }
  }

  void onLocationFocusChanged() {
    debugPrint("focus changed on local");
    if (_locationNode.hasFocus) {
      // ignore
    } else {
      // lost focus, change to bread
      if (_locationStatus.value != LocationStatus.fileSearchBar) {
        _locationStatus.value = LocationStatus.bread;
      }
    }
  }

  Widget headTools() {
    var uploadButtonTapPosition = Offset.zero;
    RxBool isUploadFolder =
        (bind.mainGetLocalOption(key: 'upload-folder-button') == 'Y').obs;
    return Container(
      child: Column(
        children: [
          // symbols
          PreferredSize(
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.center,
                    children: [
                      Container(
                          width: 50,
                          height: 50,
                          decoration: BoxDecoration(
                            borderRadius: BorderRadius.all(Radius.circular(8)),
                            color: MyTheme.accent,
                          ),
                          padding: EdgeInsets.all(8.0),
                          child: FutureBuilder<String>(
                              future: bind.sessionGetPlatform(
                                  sessionId: expectedSessionId,
                                  isRemote: !isLocal),
                              builder: (context, snapshot) {
                                if (snapshot.hasData &&
                                    snapshot.data!.isNotEmpty) {
                                  return getPlatformImage('${snapshot.data}');
                                } else {
                                  return CircularProgressIndicator(
                                    color: Theme.of(context)
                                        .tabBarTheme
                                        .labelColor,
                                  );
                                }
                              })),
                      Text(isLocal
                              ? translate("Local Computer")
                              : translate("Remote Computer"))
                          .marginOnly(left: 8.0),
                      if (!isLocal)
                        AdministratorSign(_ffi.ffiModel)
                            .marginOnly(left: 8.0)
                    ],
                  ),
                  preferredSize: Size(double.infinity, 70))
              .paddingOnly(bottom: 15),
          // buttons
          Row(
            children: [
              Row(
                children: [
                  MenuButton(
                    tooltip: translate('Back'),
                    padding: EdgeInsets.only(
                      right: 3,
                    ),
                    child: RotatedBox(
                      quarterTurns: 2,
                      child: SvgPicture.asset(
                        "assets/arrow.svg",
                        colorFilter:
                            svgColor(Theme.of(context).tabBarTheme.labelColor),
                      ),
                    ),
                    color: Theme.of(context).cardColor,
                    hoverColor: Theme.of(context).hoverColor,
                    onPressed: () {
                      if (!isCurrentSession) return;
                      controller.goBack(
                          expectedSessionId: expectedSessionId);
                    },
                  ),
                  MenuButton(
                    tooltip: translate('Parent directory'),
                    child: RotatedBox(
                      quarterTurns: 3,
                      child: SvgPicture.asset(
                        "assets/arrow.svg",
                        colorFilter:
                            svgColor(Theme.of(context).tabBarTheme.labelColor),
                      ),
                    ),
                    color: Theme.of(context).cardColor,
                    hoverColor: Theme.of(context).hoverColor,
                    onPressed: () {
                      if (!isCurrentSession) return;
                      controller.goToParentDirectory(
                          expectedSessionId: expectedSessionId);
                    },
                  ),
                ],
              ),
              Expanded(
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 3.0),
                  child: Container(
                    decoration: BoxDecoration(
                      color: Theme.of(context).cardColor,
                      borderRadius: BorderRadius.all(
                        Radius.circular(8.0),
                      ),
                    ),
                    child: Padding(
                      padding: EdgeInsets.symmetric(vertical: 2.5),
                      child: GestureDetector(
                        onTap: () {
                          if (!isCurrentSession) return;
                          _locationStatus.value =
                              _locationStatus.value == LocationStatus.bread
                                  ? LocationStatus.pathLocation
                                  : LocationStatus.bread;
                          Future.delayed(Duration.zero, () {
                            if (!mounted || !isCurrentSession) return;
                            if (_locationStatus.value ==
                                LocationStatus.pathLocation) {
                              _locationNode.requestFocus();
                            }
                          });
                        },
                        child: Obx(
                          () => Container(
                            child: Row(
                              children: [
                                Expanded(
                                    child: _locationStatus.value ==
                                            LocationStatus.bread
                                        ? buildBread()
                                        : buildPathLocation()),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
              Obx(() {
                switch (_locationStatus.value) {
                  case LocationStatus.bread:
                    return MenuButton(
                      tooltip: translate('Search'),
                      onPressed: () {
                        if (!isCurrentSession) return;
                        _locationStatus.value = LocationStatus.fileSearchBar;
                        Future.delayed(
                            Duration.zero, () {
                          if (mounted && isCurrentSession) {
                            _locationNode.requestFocus();
                          }
                        });
                      },
                      child: SvgPicture.asset(
                        "assets/search.svg",
                        colorFilter:
                            svgColor(Theme.of(context).tabBarTheme.labelColor),
                      ),
                      color: Theme.of(context).cardColor,
                      hoverColor: Theme.of(context).hoverColor,
                    );
                  case LocationStatus.pathLocation:
                    return MenuButton(
                      onPressed: null,
                      child: SvgPicture.asset(
                        "assets/close.svg",
                        colorFilter:
                            svgColor(Theme.of(context).tabBarTheme.labelColor),
                      ),
                      color: Theme.of(context).disabledColor,
                      hoverColor: Theme.of(context).hoverColor,
                    );
                  case LocationStatus.fileSearchBar:
                    return MenuButton(
                      tooltip: translate('Clear'),
                      onPressed: () {
                        if (!isCurrentSession) return;
                        onSearchText("", isLocal);
                        _locationStatus.value = LocationStatus.bread;
                      },
                      child: SvgPicture.asset(
                        "assets/close.svg",
                        colorFilter:
                            svgColor(Theme.of(context).tabBarTheme.labelColor),
                      ),
                      color: Theme.of(context).cardColor,
                      hoverColor: Theme.of(context).hoverColor,
                    );
                }
              }),
              MenuButton(
                tooltip: translate('Refresh File'),
                padding: EdgeInsets.only(
                  left: 3,
                ),
                onPressed: () {
                  controller.refresh(expectedSessionId: expectedSessionId);
                },
                child: SvgPicture.asset(
                  "assets/refresh.svg",
                  colorFilter:
                      svgColor(Theme.of(context).tabBarTheme.labelColor),
                ),
                color: Theme.of(context).cardColor,
                hoverColor: Theme.of(context).hoverColor,
              ),
            ],
          ),
          FileButtons(
            isLocal: isLocal,
            buttons: [
              MenuButton(
                tooltip: translate('Home'),
                padding: EdgeInsets.only(
                  right: 3,
                ),
                onPressed: () {
                  controller.goToHomeDirectory(
                      expectedSessionId: expectedSessionId);
                },
                child: SvgPicture.asset(
                  "assets/home.svg",
                  colorFilter:
                      svgColor(Theme.of(context).tabBarTheme.labelColor),
                ),
                color: Theme.of(context).cardColor,
                hoverColor: Theme.of(context).hoverColor,
              ),
              MenuButton(
                tooltip: translate('Create Folder'),
                onPressed: () {
                  if (!isCurrentSession) return;
                  final directoryPath = controller.directory.value.path;
                  final targetIsWindows =
                      controller.options.value.isWindows;
                  if (PathUtil.isDriveList(directoryPath, targetIsWindows)) {
                    controller.showMessage(translate('Open a drive first'));
                    return;
                  }
                  final name = TextEditingController();
                  String? errorText;
                  final dialog =
                      _ffi.dialogManager.show((setState, close, context) {
                    submit() async {
                      if (!isCurrentSession) return;
                      if (name.value.text.isNotEmpty) {
                        if (!PathUtil.validName(name.value.text,
                            targetIsWindows)) {
                          setState(() {
                            errorText = translate("Invalid folder name");
                          });
                          return;
                        }
                        late final bool created;
                        try {
                          created = await controller.createDir(PathUtil.join(
                            directoryPath,
                            name.value.text,
                            targetIsWindows,
                          ), expectedSessionId: expectedSessionId);
                        } catch (e) {
                          if (!mounted ||
                              !_ffi.isCurrentSession(
                                  expectedSessionId)) return;
                          setState(() {
                            errorText = fileErrorText(e);
                          });
                          return;
                        }
                        if (!created ||
                            !mounted ||
                            !_ffi.isCurrentSession(
                                expectedSessionId)) return;
                        close();
                      }
                    }

                    cancel() => close(false);
                    return CustomAlertDialog(
                      title: Row(
                        mainAxisAlignment: MainAxisAlignment.center,
                        children: [
                          SvgPicture.asset("assets/folder_new.svg",
                              colorFilter: svgColor(MyTheme.accent)),
                          Text(
                            translate("Create Folder"),
                          ).paddingOnly(
                            left: 10,
                          ),
                        ],
                      ),
                      content: Column(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          TextFormField(
                            decoration: InputDecoration(
                              labelText: translate(
                                "Please enter the folder name",
                              ),
                              errorText: errorText,
                              errorMaxLines: 5,
                            ),
                            controller: name,
                            autofocus: true,
                            onChanged: (_) {
                              if (errorText != null &&
                                  mounted &&
                                  isCurrentSession) {
                                setState(() {
                                  errorText = null;
                                });
                              }
                            },
                          ),
                        ],
                      ),
                      actions: [
                        dialogButton(
                          "Cancel",
                          icon: Icon(Icons.close_rounded),
                          onPressed: cancel,
                          isOutline: true,
                        ),
                        dialogButton(
                          "Ok",
                          icon: Icon(Icons.done_rounded),
                          onPressed: submit,
                        ),
                      ],
                      onSubmit: submit,
                      onCancel: cancel,
                    );
                  });
                  unawaited(dialog.whenComplete(name.dispose));
                },
                child: SvgPicture.asset(
                  "assets/folder_new.svg",
                  colorFilter:
                      svgColor(Theme.of(context).tabBarTheme.labelColor),
                ),
                color: Theme.of(context).cardColor,
                hoverColor: Theme.of(context).hoverColor,
              ),
              Obx(() => MenuButton(
                    tooltip: translate('Delete'),
                    onPressed: SelectedItems.valid(selectedItems.items)
                        ? () async {
                            if (!isCurrentSession) return;
                            final completed = await (controller
                                .removeAction(selectedItems,
                                    expectedSessionId:
                                        expectedSessionId));
                            if (!completed ||
                                !mounted ||
                                !_ffi.isCurrentSession(
                                    expectedSessionId)) return;
                            selectedItems.clear();
                          }
                        : null,
                    child: SvgPicture.asset(
                      "assets/trash.svg",
                      colorFilter: svgColor(
                          Theme.of(context).tabBarTheme.labelColor),
                    ),
                    color: Theme.of(context).cardColor,
                    hoverColor: Theme.of(context).hoverColor,
                  )),
              menu(isLocal: isLocal),
            ],
            send: [
              if (isWeb)
                Obx(() => ElevatedButton.icon(
                      style: ButtonStyle(
                        padding: MaterialStateProperty.all<EdgeInsetsGeometry>(
                            isLocal
                                ? EdgeInsets.only(left: 10)
                                : EdgeInsets.only(right: 10)),
                        backgroundColor: MaterialStateProperty.all(
                          selectedItems.items.isEmpty
                              ? MyTheme.accent80
                              : MyTheme.accent,
                        ),
                      ),
                      onPressed: () async {
                        if (!isCurrentSession) return;
                        await webselectFiles(
                            is_folder: isUploadFolder.value);
                        if (!isCurrentSession) return;
                      },
                      label: InkWell(
                        hoverColor: Colors.transparent,
                        splashColor: Colors.transparent,
                        highlightColor: Colors.transparent,
                        focusColor: Colors.transparent,
                        onTapDown: (e) {
                          if (!isCurrentSession) return;
                          uploadButtonTapPosition = e.globalPosition;
                        },
                        onTap: () async {
                          if (!isCurrentSession) return;
                          final value = await showMenu<bool>(
                              context: context,
                              position: popupMenuPosition(
                                  context, uploadButtonTapPosition),
                              items: [
                                PopupMenuItem<bool>(
                                  value: false,
                                  child: Text(translate('Upload files')),
                                ),
                                PopupMenuItem<bool>(
                                  value: true,
                                  child: Text(translate('Upload folder')),
                                ),
                              ]);
                          if (value != null &&
                              mounted &&
                              isCurrentSession) {
                            if (!await mainSetLocalOption(
                                    'upload-folder-button', value ? 'Y' : '') ||
                                !mounted || !isCurrentSession) return;
                            isUploadFolder.value = bind.mainGetLocalOption(
                                    key: 'upload-folder-button') == 'Y';
                            await webselectFiles(is_folder: isUploadFolder.value);
                            if (!isCurrentSession) return;
                          }
                        },
                        child: Icon(Icons.arrow_drop_down),
                      ),
                      icon: Text(
                        translate(isUploadFolder.isTrue
                            ? 'Upload folder'
                            : 'Upload files'),
                        textAlign: TextAlign.right,
                        style: TextStyle(
                          color: Colors.white,
                        ),
                      ).marginOnly(left: 8),
                    )).marginOnly(left: 16),
              Obx(() => ElevatedButton.icon(
                    style: ButtonStyle(
                      padding: MaterialStateProperty.all<EdgeInsetsGeometry>(
                          isLocal
                              ? EdgeInsets.only(left: 10)
                              : EdgeInsets.only(right: 10)),
                      backgroundColor: MaterialStateProperty.all(
                        selectedItems.items.isEmpty
                            ? MyTheme.accent80
                            : MyTheme.accent,
                      ),
                    ),
                    onPressed: SelectedItems.valid(selectedItems.items)
                        ? () async {
                            if (!isCurrentSession) return;
                            final otherSideData =
                                controller.getOtherSideDirectoryData();
                            final isSent = await controller.sendFiles(
                                selectedItems, otherSideData,
                                expectedSessionId: expectedSessionId);
                            if (!isSent ||
                                !mounted ||
                                !_ffi.isCurrentSession(expectedSessionId)) {
                              return;
                            }
                            selectedItems.clear();
                          }
                        : null,
                    icon: isLocal
                        ? Text(
                            translate('Send'),
                            textAlign: TextAlign.right,
                            style: TextStyle(
                              color: selectedItems.items.isEmpty
                                  ? Theme.of(context).brightness ==
                                          Brightness.light
                                      ? MyTheme.grayBg
                                      : MyTheme.darkGray
                                  : Colors.white,
                            ),
                          )
                        : isWeb
                            ? Offstage()
                            : RotatedBox(
                                quarterTurns: 2,
                                child: SvgPicture.asset(
                                  "assets/arrow.svg",
                                  colorFilter: svgColor(
                                      selectedItems.items.isEmpty
                                          ? Theme.of(context).brightness ==
                                                  Brightness.light
                                              ? MyTheme.grayBg
                                              : MyTheme.darkGray
                                          : Colors.white),
                                  alignment: Alignment.bottomRight,
                                ),
                              ),
                    label: isLocal
                        ? SvgPicture.asset(
                            "assets/arrow.svg",
                            colorFilter: svgColor(selectedItems.items.isEmpty
                                ? Theme.of(context).brightness ==
                                        Brightness.light
                                    ? MyTheme.grayBg
                                    : MyTheme.darkGray
                                : Colors.white),
                          )
                        : Text(
                            translate(isWeb ? 'Download' : 'Receive'),
                            style: TextStyle(
                              color: selectedItems.items.isEmpty
                                  ? Theme.of(context).brightness ==
                                          Brightness.light
                                      ? MyTheme.grayBg
                                      : MyTheme.darkGray
                                  : Colors.white,
                            ),
                          ),
                  )),
            ],
          ).marginOnly(top: 8.0)
        ],
      ),
    );
  }

  Widget menu({bool isLocal = false}) {
    // Made when it is opened, because only then it is known what the computer can do.
    List<MenuEntryBase<String>> makeItems() => [
      MenuEntrySwitch<String>(
        switchType: SwitchType.scheckbox,
        text: translate("Show Hidden Files"),
        getter: () async {
          return controller.options.value.showHidden;
        },
        setter: (bool v) async {
          controller.toggleShowHidden(
              expectedSessionId: expectedSessionId);
        },
        padding: kDesktopMenuPadding,
        dismissOnClicked: true,
      ),
      if (!isLocal && _ffi.ffiModel.pi.platform == kPeerPlatformWindows)
        MenuEntrySwitch<String>(
          switchType: SwitchType.scheckbox,
          text: translate(AdministratorRights.label),
          getter: () => AdministratorRights.ofFiles.areChosen(_ffi),
          setter: (bool v) => AdministratorRights.ofFiles.choose(_ffi, v),
          padding: kDesktopMenuPadding,
          dismissOnClicked: true,
        ),
      MenuEntryButton(
          childBuilder: (style) => Text(translate("Select All"), style: style),
          proc: () {
            _selectAll();
          },
          padding: kDesktopMenuPadding,
          dismissOnClicked: true),
      MenuEntryButton(
          childBuilder: (style) =>
              Text(translate("Unselect All"), style: style),
          proc: () {
            if (isCurrentSession) selectedItems.clear();
          },
          padding: kDesktopMenuPadding,
          dismissOnClicked: true)
    ];

    return Builder(
      builder: (context) => MenuButton(
        tooltip: translate('More'),
        onPressed: () {
          final button = context.findRenderObject() as RenderBox;
          final offset = button.localToGlobal(Offset(
            Directionality.of(context) == TextDirection.rtl
                ? button.size.width
                : 0,
            button.size.height,
          ));
          mod_menu.showMenu(
            context: context,
            position: popupMenuPosition(context, offset),
            items: makeItems()
                .map(
                  (e) => e.build(
                    context,
                    MenuConfig(
                        commonColor: CustomPopupMenuTheme.commonColor,
                        height: CustomPopupMenuTheme.height,
                        dividerHeight: CustomPopupMenuTheme.dividerHeight),
                  ),
                )
                .expand((i) => i)
                .toList(),
            elevation: 8,
          );
        },
        child: SvgPicture.asset(
          "assets/dots.svg",
          colorFilter: svgColor(Theme.of(context).tabBarTheme.labelColor),
        ),
        color: Theme.of(context).cardColor,
        hoverColor: Theme.of(context).hoverColor,
      ),
    );
  }

  /// What the search hides must not be sent or deleted unseen.
  List<Entry> get _shownEntries {
    final entries = controller.directory.value.entries;
    final search = _searchText.value.toLowerCase();
    return search.isEmpty
        ? entries
        : entries
            .where((entry) => entry.name.toLowerCase().contains(search))
            .toList(growable: false);
  }

  void _selectAll() {
    if (!isCurrentSession) return;
    setState(() => selectedItems.selectAll(_shownEntries));
  }

  Widget _buildFileList(
      BuildContext context, ScrollController scrollController) {
    Rx<Entry?> rightClickEntry = Rx(null);

    return ListSearchActionListener(
      node: _keyboardNode,
      buffer: _listSearchBuffer,
      onSelectAll: _selectAll,
      onNext: (buffer) {
        if (!mounted || !isCurrentSession) return;
        // Below the selected row, and then again from the top.
        final entries = _shownEntries;
        final selected = selectedItems.items.isEmpty
            ? -1
            : entries.indexOf(selectedItems.items.first);
        _selectFirst([
          ...entries.skip(selected + 1),
          ...entries.take(selected + 1),
        ], buffer, scrollController);
      },
      onSearch: (buffer) {
        if (!mounted || !isCurrentSession) return;
        _selectFirst(_shownEntries, buffer, scrollController);
      },
      child: Obx(() {
        final filteredEntries = _shownEntries;
        final rows = filteredEntries.map((entry) {
          final sizeStr =
              entry.isFile ? readableFileSize(entry.size.toDouble()) : "";
          final lastModifiedStr = entry.isDrive
              ? " "
              : "${entry.lastModifiedText()}   ";
          var secondaryPosition = Offset.zero;
          onTap() {
            if (!isCurrentSession) return;
            final items = selectedItems;
            // handle double click
            if (_checkDoubleClick(entry)) {
              controller.openDirectory(entry.path,
                  expectedSessionId: expectedSessionId);
              return;
            }
            _onSelectedChanged(items, filteredEntries, entry, isLocal);
          }

          onSecondaryTap() {
            if (!isCurrentSession) return;
            final items = [
              if (!entry.isDrive &&
                  versionCmp(_ffi.ffiModel.pi.version, "1.3.0") >= 0)
                mod_menu.PopupMenuItem(
                  child: Text(translate("Rename")),
                  height: CustomPopupMenuTheme.height,
                  onTap: () async {
                    await controller.renameAction(entry, isLocal,
                        expectedSessionId: expectedSessionId);
                  },
                )
            ];
            if (items.isNotEmpty) {
              rightClickEntry.value = entry;
              final future = mod_menu.showMenu(
                context: context,
                position: popupMenuPosition(context, secondaryPosition),
                items: items,
              );
              future.then((value) {
                rightClickEntry.value = null;
              });
              future.onError((error, stackTrace) {
                rightClickEntry.value = null;
              });
            }
          }

          onSecondaryTapDown(details) {
            if (!isCurrentSession) return;
            secondaryPosition = details.globalPosition;
          }

          return Padding(
            padding: EdgeInsets.symmetric(vertical: 1),
            child: Obx(() => Container(
                decoration: BoxDecoration(
                  color: selectedItems.items.contains(entry)
                      ? MyTheme.button
                      : Theme.of(context).cardColor,
                  borderRadius: BorderRadius.all(
                    Radius.circular(5.0),
                  ),
                  border: rightClickEntry.value == entry
                      ? Border.all(
                          color: MyTheme.button,
                          width: 1.0,
                        )
                      : null,
                ),
                key: ValueKey(entry.name),
                height: kDesktopFileTransferRowHeight,
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.spaceAround,
                  children: [
                    Expanded(
                      child: InkWell(
                        child: Row(
                          children: [
                            GestureDetector(
                              child: Obx(
                                () => Container(
                                    width: _nameColWidth.value,
                                    child: Tooltip(
                                      waitDuration: Duration(milliseconds: 500),
                                      message: entry.name,
                                      child: Row(children: [
                                        // A narrow window allows columns that
                                        // are narrower than these icons.
                                        ConstrainedBox(
                                          constraints: BoxConstraints(
                                              maxWidth: _nameColWidth.value),
                                          child: entry.isDrive
                                              ? Image(
                                                      image: iconHardDrive,
                                                      fit: BoxFit.scaleDown,
                                                      color: Theme.of(context)
                                                          .iconTheme
                                                          .color
                                                          ?.withOpacity(0.7))
                                                  .paddingAll(4)
                                              : SvgPicture.asset(
                                                  entry.isFile
                                                      ? "assets/file.svg"
                                                      : "assets/folder.svg",
                                                  colorFilter: svgColor(
                                                      Theme.of(context)
                                                          .tabBarTheme
                                                          .labelColor),
                                                ),
                                        ),
                                        Expanded(
                                            child: Text(entry.name.nonBreaking,
                                                style: TextStyle(
                                                    color: selectedItems.items
                                                            .contains(entry)
                                                        ? Colors.white
                                                        : null),
                                                overflow:
                                                    TextOverflow.ellipsis))
                                      ]),
                                    )),
                              ),
                              onTap: onTap,
                              onSecondaryTap: onSecondaryTap,
                              onSecondaryTapDown: onSecondaryTapDown,
                            ),
                            SizedBox(
                              width: _dividerWidth,
                            ),
                            GestureDetector(
                              child: Obx(
                                () => SizedBox(
                                  width: _modifiedColWidth.value,
                                  child: Tooltip(
                                      waitDuration: Duration(milliseconds: 500),
                                      message: lastModifiedStr,
                                      child: Text(
                                        lastModifiedStr,
                                        overflow: TextOverflow.ellipsis,
                                        style: TextStyle(
                                          fontSize: 12,
                                          color: selectedItems.items
                                                  .contains(entry)
                                              ? Colors.white70
                                              : MyTheme.darkGray,
                                        ),
                                      )),
                                ),
                              ),
                              onTap: onTap,
                              onSecondaryTap: onSecondaryTap,
                              onSecondaryTapDown: onSecondaryTapDown,
                            ),
                            // Divider from header.
                            SizedBox(
                              width: _dividerWidth,
                            ),
                            Expanded(
                              // width: 100,
                              child: GestureDetector(
                                child: Tooltip(
                                  waitDuration: Duration(milliseconds: 500),
                                  message: sizeStr,
                                  child: Text(
                                    sizeStr,
                                    overflow: TextOverflow.ellipsis,
                                    style: TextStyle(
                                        fontSize: 10,
                                        color:
                                            selectedItems.items.contains(entry)
                                                ? Colors.white70
                                                : MyTheme.darkGray),
                                  ),
                                ),
                                onTap: onTap,
                                onSecondaryTap: onSecondaryTap,
                                onSecondaryTapDown: onSecondaryTapDown,
                              ),
                            ),
                          ],
                        ),
                      ),
                    ),
                  ],
                ))),
          );
        }).toList(growable: false);

        return Column(
          children: [
            // Header
            Row(
              children: [
                Expanded(child: _buildFileBrowserHeader(context)),
              ],
            ),
            Obx(() => controller.isSlow.value
                ? const LinearProgressIndicator(minHeight: 2)
                : const SizedBox(height: 2)),
            // Body
            Expanded(
              child: ListView.builder(
                controller: scrollController,
                itemExtent: kDesktopFileTransferRowHeight,
                itemBuilder: (context, index) {
                  return rows[index];
                },
                itemCount: rows.length,
              ),
            ),
          ],
        );
      }),
    );
  }

  onSearchText(String searchText, bool isLocal) {
    if (!isCurrentSession) return;
    selectedItems.clear();
    _searchText.value = searchText;
  }

  /// Selects the first of the entries whose name begins so, and scrolls to it.
  void _selectFirst(
      List<Entry> entries, String start, ScrollController scrollController) {
    selectedItems.clear();
    final index = entries
        .indexWhere((entry) => entry.name.toLowerCase().startsWith(start));
    if (index < 0) return;
    selectedItems.add(entries[index]);
    if (!scrollController.hasClients) return;
    final row = _shownEntries.indexOf(entries[index]);
    scrollController.jumpTo(min(row * kDesktopFileTransferRowHeight,
        scrollController.position.maxScrollExtent));
  }

  void _onSelectedChanged(SelectedItems selectedItems, List<Entry> entries,
      Entry entry, bool isLocal) {
    if (!isCurrentSession) return;
    final isCtrlDown = RawKeyboard.instance.keysPressed
            .contains(LogicalKeyboardKey.controlLeft) ||
        RawKeyboard.instance.keysPressed
            .contains(LogicalKeyboardKey.controlRight);
    final isShiftDown = RawKeyboard.instance.keysPressed
            .contains(LogicalKeyboardKey.shiftLeft) ||
        RawKeyboard.instance.keysPressed
            .contains(LogicalKeyboardKey.shiftRight);
    if (isCtrlDown) {
      if (selectedItems.items.contains(entry)) {
        selectedItems.remove(entry);
      } else {
        selectedItems.add(entry);
      }
    } else if (isShiftDown) {
      final List<int> indexGroup = [];
      for (var selected in selectedItems.items) {
        indexGroup.add(entries.indexOf(selected));
      }
      indexGroup.add(entries.indexOf(entry));
      indexGroup.removeWhere((e) => e == -1);
      final maxIndex = indexGroup.reduce(max);
      final minIndex = indexGroup.reduce(min);
      selectedItems.clear();
      entries
          .getRange(minIndex, maxIndex + 1)
          .forEach((e) => selectedItems.add(e));
    } else {
      selectedItems.clear();
      selectedItems.add(entry);
    }
    setState(() {});
  }

  bool _checkDoubleClick(Entry entry) {
    final current = DateTime.now().millisecondsSinceEpoch;
    final elapsed = current - _lastClickTime;
    _lastClickTime = current;
    if (_lastClickEntry == entry) {
      if (elapsed < bind.getDoubleClickTime()) {
        return true;
      }
    } else {
      _lastClickEntry = entry;
    }
    return false;
  }

  void _onDrag(double dx, {required bool resizeNameColumn}) {
    if (!mounted) return;
    final headerWidth = _globalHeaderKey.currentContext?.size?.width;
    if (headerWidth == null) return;
    final column = resizeNameColumn ? _nameColWidth : _modifiedColWidth;
    final followingWidth = resizeNameColumn
        ? _modifiedColWidth.value
        : headerWidth - _nameColWidth.value - _modifiedColWidth.value -
            2 * _dividerWidth;
    final minimumDelta = _fileTransferMinimumWidth - column.value;
    final maximumDelta = followingWidth - _fileTransferMinimumWidth;
    if (minimumDelta > maximumDelta) return;
    final delta = dx.clamp(minimumDelta, maximumDelta).toDouble();
    column.value += delta;
    if (resizeNameColumn) _modifiedColWidth.value -= delta;
  }

  Widget _buildFileBrowserHeader(BuildContext context) {
    return SizedBox(
      key: _globalHeaderKey,
      height: kDesktopFileTransferHeaderHeight,
      child: Row(
        children: [
          Obx(
            () => headerItemFunc(
                _nameColWidth.value, SortBy.name, translate("Name")),
          ),
          Semantics(
            label: translate("Name"),
            child: DraggableDivider(
              axis: Axis.vertical,
              thickness: _dividerThickness,
              onPointerMove: (dx) => _onDrag(dx, resizeNameColumn: true),
              padding: _dividerPadding,
            ),
          ),
          Obx(
            () => headerItemFunc(_modifiedColWidth.value, SortBy.modified,
                translate("Modified")),
          ),
          Semantics(
            label: translate("Modified"),
            child: DraggableDivider(
              axis: Axis.vertical,
              thickness: _dividerThickness,
              onPointerMove: (dx) => _onDrag(dx, resizeNameColumn: false),
              padding: _dividerPadding,
            ),
          ),
          Expanded(
              child: headerItemFunc(
                  null, SortBy.size, translate("Size")))
        ],
      ),
    );
  }

  Widget headerItemFunc(double? width, SortBy sortBy, String name) {
    final headerTextStyle =
        Theme.of(context).dataTableTheme.headingTextStyle ?? TextStyle();
    return ObxValue<Rx<bool?>>((ascending) {
      // Read it here to observe it. The layout below runs after this builder.
      final isAscending = ascending.value;
      return InkWell(
        onTap: () {
          if (!isCurrentSession) return;
          if (ascending.value == null) {
            ascending.value = true;
          } else {
            ascending.value = !ascending.value!;
          }
          controller.changeSortStyle(sortBy,
              isLocal: isLocal,
              ascending: ascending.value!,
              expectedSessionId: expectedSessionId);
        },
        child: SizedBox(
          width: width,
          height: kDesktopFileTransferHeaderHeight,
          child: LayoutBuilder(
            builder: (context, constraints) => Row(
              children: [
                Expanded(
                  child: Text(
                    name,
                    style: headerTextStyle,
                    overflow: TextOverflow.ellipsis,
                  ).marginOnly(left: 4),
                ),
                if (isAscending != null)
                  ConstrainedBox(
                    constraints: BoxConstraints(maxWidth: constraints.maxWidth),
                    child: FittedBox(
                      fit: BoxFit.scaleDown,
                      child: Icon(
                        isAscending
                            ? Icons.keyboard_arrow_up_rounded
                            : Icons.keyboard_arrow_down_rounded,
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
      );
    }, () {
      if (controller.sortBy.value == sortBy) {
        return controller.sortAscending.obs;
      } else {
        return Rx<bool?>(null);
      }
    }());
  }

  Widget buildBread() {
    final items = getPathBreadCrumbItems(isLocal, (list) {
      if (!isCurrentSession) return;
      var path = "";
      for (var item in list) {
        path = PathUtil.join(path, item, controller.options.value.isWindows);
      }
      controller.openDirectory(path,
          expectedSessionId: expectedSessionId);
    });

    return items.isEmpty
        ? Offstage()
        : Row(
            key: _locationBarKey,
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            children: [
                Expanded(
                  child: Listener(
                    // handle mouse wheel
                    onPointerSignal: (e) {
                      if (e is PointerScrollEvent) {
                        final sc = _breadCrumbScroller;
                        final scale = isWindows ? 2 : 4;
                        sc.jumpTo(sc.offset + e.scrollDelta.dy / scale);
                      }
                    },
                    child: BreadCrumb(
                      items: items,
                      divider: const Icon(Icons.keyboard_arrow_right_rounded),
                      overflow: ScrollableOverflow(
                        controller: _breadCrumbScroller,
                      ),
                    ),
                  ),
                ),
                ActionIcon(
                  message: "",
                  icon: Icons.keyboard_arrow_down_rounded,
                  onTap: () async {
                    if (!isCurrentSession) return;
                    final renderBox = _locationBarKey.currentContext
                        ?.findRenderObject() as RenderBox;
                    _locationBarKey.currentContext?.size;

                    final size = renderBox.size;
                    final position =
                        renderBox.localToGlobal(Offset(0, size.height + 1));

                    final isPeerWindows = controller.options.value.isWindows;
                    final List<MenuEntryBase> menuItems = [
                      MenuEntryButton(
                          childBuilder: (TextStyle? style) => isPeerWindows
                              ? buildWindowsThisPC(context, style)
                              : Text(
                                  '/',
                                  style: style,
                                ),
                          proc: () {
                            controller.openDirectory('/',
                                expectedSessionId: expectedSessionId);
                          },
                          dismissOnClicked: true),
                      MenuEntryDivider()
                    ];
                    if (isPeerWindows) {
                      var loadingTag = "";
                      if (!isLocal) {
                        loadingTag = _ffi.dialogManager.showLoading("Waiting");
                      }
                      try {
                        final drives = await controller.listWindowsDrives(
                            expectedSessionId: expectedSessionId);
                        if (drives == null ||
                            !mounted ||
                            !_ffi.isCurrentSession(expectedSessionId)) {
                          return;
                        }
                        for (var entry in drives) {
                          menuItems.add(MenuEntryButton(
                              childBuilder: (TextStyle? style) =>
                                  Row(children: [
                                    Image(
                                        image: iconHardDrive,
                                        fit: BoxFit.scaleDown,
                                        color: Theme.of(context)
                                            .iconTheme
                                            .color
                                            ?.withOpacity(0.7)),
                                    SizedBox(width: 10),
                                    Text(
                                      entry.name,
                                      style: style,
                                    )
                              ]),
                              proc: () {
                                controller.openDirectory('${entry.name}\\',
                                    expectedSessionId: expectedSessionId);
                              },
                              dismissOnClicked: true));
                        }
                        menuItems.add(MenuEntryDivider());
                      } catch (e) {
                        debugPrint("buildBread fetchDirectory err=$e");
                      } finally {
                        if (!isLocal &&
                            _ffi.isCurrentSession(expectedSessionId)) {
                          _ffi.dialogManager.dismissByTag(loadingTag);
                        }
                      }
                    }
                    if (!mounted || !isCurrentSession) return;
                    mod_menu.showMenu(
                        context: context,
                        position: popupMenuPosition(context, position),
                        elevation: 4,
                        items: menuItems
                            .map((e) => e.build(
                                context,
                                MenuConfig(
                                    commonColor:
                                        CustomPopupMenuTheme.commonColor,
                                    height: CustomPopupMenuTheme.height,
                                    dividerHeight:
                                        CustomPopupMenuTheme.dividerHeight,
                                    boxWidth: size.width)))
                            .expand((i) => i)
                            .toList());
                  },
                  iconSize: 20,
                )
              ]);
  }

  List<BreadCrumbItem> getPathBreadCrumbItems(
      bool isLocal, void Function(List<String>) onPressed) {
    final path = controller.directory.value.path;
    final breadCrumbList = List<BreadCrumbItem>.empty(growable: true);
    final isWindows = controller.options.value.isWindows;
    if (isWindows && path == '/') {
      breadCrumbList.add(BreadCrumbItem(
          content: TextButton(
                  child: buildWindowsThisPC(context),
                  style: ButtonStyle(
                      minimumSize: MaterialStateProperty.all(Size(0, 0))),
                  onPressed: () => onPressed(['/']))
              .marginSymmetric(horizontal: 4)));
    } else {
      final list = PathUtil.split(path, isWindows);
      breadCrumbList.addAll(
        list.asMap().entries.map(
              (e) => BreadCrumbItem(
                content: TextButton(
                  child: Text(e.value),
                  style: ButtonStyle(
                    minimumSize: MaterialStateProperty.all(
                      Size(0, 0),
                    ),
                  ),
                  onPressed: () => onPressed(
                    list.sublist(0, e.key + 1),
                  ),
                ).marginSymmetric(horizontal: 4),
              ),
            ),
      );
    }
    return breadCrumbList;
  }

  breadCrumbScrollToEnd() {
    _breadCrumbTimer?.cancel();
    _breadCrumbTimer = Timer(Duration(milliseconds: 200), () {
      if (!mounted || !isCurrentSession) return;
      if (_breadCrumbScroller.hasClients) {
        _breadCrumbScroller.animateTo(
            _breadCrumbScroller.position.maxScrollExtent,
            duration: Duration(milliseconds: 200),
            curve: Curves.fastLinearToSlowEaseIn);
      }
    });
  }

  Widget buildPathLocation() {
    final text = _locationStatus.value == LocationStatus.pathLocation
        ? controller.directory.value.path
        : _searchText.value;
    final textController = TextEditingController(text: text)
      ..selection = TextSelection.collapsed(offset: text.length);
    return Row(
      children: [
        SvgPicture.asset(
          _locationStatus.value == LocationStatus.pathLocation
              ? "assets/folder.svg"
              : "assets/search.svg",
          colorFilter: svgColor(Theme.of(context).tabBarTheme.labelColor),
        ),
        Expanded(
          child: TextField(
            focusNode: _locationNode,
            decoration: InputDecoration(
              border: InputBorder.none,
              isDense: true,
              prefix: Padding(
                padding: EdgeInsets.only(left: 4.0),
              ),
            ),
            controller: textController,
            onSubmitted: (path) {
              controller.openDirectory(path,
                  expectedSessionId: expectedSessionId);
            },
            onChanged: _locationStatus.value == LocationStatus.fileSearchBar
                ? (searchText) => onSearchText(searchText, isLocal)
                : null,
          ),
        )
      ],
    );
  }

  // openDirectory(String path, {bool isLocal = false}) {
  //   model.openDirectory(path, isLocal: isLocal);
  // }
}

Widget buildWindowsThisPC(BuildContext context, [TextStyle? textStyle]) {
  final color = Theme.of(context).iconTheme.color?.withOpacity(0.7);
  return Row(children: [
    Icon(Icons.computer, size: 20, color: color),
    SizedBox(width: 10),
    Text(translate('This PC'), style: textStyle)
  ]);
}
