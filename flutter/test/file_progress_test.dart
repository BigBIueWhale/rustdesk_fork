import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter_hbb/desktop/widgets/tabbar_widget.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:flutter_hbb/models/cm_file_model.dart';
import 'package:flutter_hbb/models/file_model.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/server_model.dart';
import 'package:flutter_hbb/mobile/widgets/file_job_status.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:get/get.dart';
import 'package:percent_indicator/percent_indicator.dart';
import 'package:uuid/uuid.dart';

class _CmServer implements ServerModel {
  @override
  final clients = <Client>[];
  @override
  final tabController = DesktopTabController(tabType: DesktopTabType.cm);

  _CmServer() {
    tabController.state.value.tabs.add(
        TabInfo(key: '41', label: 'peer', page: const SizedBox.shrink()));
  }

  @override
  bool ownsClientGeneration(int id, int generation) => clients.any(
      (client) => client.id == id && client.registryGeneration == generation);

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _CmChat implements ChatModel {
  @override
  bool get isShowCMSidePage => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _CmFfi implements FFI {
  @override
  final serverModel = _CmServer();
  @override
  final chatModel = _CmChat();

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _CmRateHarness {
  final ffi = _CmFfi();
  late final model = CmFileModel(WeakReference<FFI>(ffi));
  int generation = 73;

  Future<void> selectOwner() async {
    final client = Client(41, true, true, false, 'owner', 'peer',
        false, false, false)..registryGeneration = generation;
    ffi.serverModel.clients
      ..clear()
      ..add(client);
    model.reconcileClients([client]);
    model.updateCurrentClient(client);
    await Future<void>.delayed(Duration.zero);
  }

  void report(int id, int transferred,
      {int? owner, int total = 1000000, bool done = false, String error = ''}) {
    final data = {
      'connId': 41, 'id': id, 'dataSource': '/file-$id',
      'isRemote': id.isEven, 'totalSize': total,
      'finishedSize': transferred, 'transferred': transferred,
      if (done) 'done': true,
      if (error.isNotEmpty) 'error': error,
    };
    model.onFileTransferLog({
      'id': '41',
      'registry_generation': '${owner ?? generation}',
      'action': 'transfer',
      'log': jsonEncode(done || error.isNotEmpty ? data : [data]),
    });
  }

  CmFileLog job(int id) => model.currentJobTable.singleWhere((job) => job.id == id);

  void action(String action, int id, String path, {String error = '', bool dir = false}) {
    model.onFileTransferLog({
      'id': '41', 'registry_generation': '$generation', 'action': action,
      'log': jsonEncode({
        'connId': 41, 'id': id, 'path': path, 'dir': dir,
        'newName': 'renamed', 'error': error,
      }),
    });
  }

  void dispose() {
    model.reconcileClients([]);
    ffi.serverModel.tabController.state.value.scrollController.dispose();
    ffi.serverModel.tabController.state.value.pageController.dispose();
  }
}

void _expectMeasuredRate(CmFileLog job, int bytes, Stopwatch clock) {
  final expected = bytes / clock.elapsedMicroseconds *
      Duration.microsecondsPerSecond;
  expect(job.speed, closeTo(expected, expected * 0.1));
}

class _ProgressHarness {
  final session = const Uuid().v4obj();
  late final controller = JobController(() => session, () => null,
      isCurrentSession: (actual) => actual == session, nextJobId: () => 7);

  _ProgressHarness() {
    controller.addTransferJob(Entry()..path = '/source/file', true, session);
    job.fileNum = 2;
    job.speed = 10;
    job.finishedSize = 20;
  }

  JobProgress get job => controller.jobTable.single;
  List<Object> get snapshot =>
      [job.fileNum, job.speed, job.finishedSize, job.recvJobRes];

  Map<String, dynamic> event() =>
      {'id': '7', 'file_num': '3', 'speed': '12.5', 'finished_size': '40'};
}

class _ResumeHarness {
  final session = const Uuid().v4obj();
  late var currentSession = session;
  final calls = <List<Object>>[];
  final replies = <Completer<void>>[];
  late final controller = JobController(() => currentSession, () => null,
      isCurrentSession: (actual) => actual == currentSession,
      nextJobId: () => 7,
      requests: JobControllerRequests(
        cancelJob: (_, __) async {},
        addJob: (_, __, ___, ____, _____, ______, _______) async {},
        resumeJob: (sessionId, actionId, isRemote) {
          calls.add([sessionId, actionId, isRemote]);
          final reply = Completer<void>();
          replies.add(reply);
          return reply.future;
        },
      ));

  _ResumeHarness() {
    controller.addTransferJob(Entry()..path = '/source/file', true, session);
    job.state = JobState.paused;
  }

  JobProgress get job => controller.jobTable.single;
  Future<bool> resume() =>
      controller.resumeJob(7, expectedSessionId: session);
}


class _StatusJob extends JobProgress {
  @override
  String display() => 'Rendered status';
}

class _StatusHarness {
  final session = const Uuid().v4obj();
  late var currentSession = session;
  var nextId = 1;
  final calls = <List<Object>>[];
  final replies = <Completer<void>>[];
  late final controller = JobController(() => currentSession, () => null,
      isCurrentSession: (actual) => actual == currentSession,
      requests: JobControllerRequests(
        cancelJob: (sessionId, actionId) {
          calls.add([sessionId, actionId]);
          final reply = Completer<void>();
          replies.add(reply);
          return reply.future;
        },
        addJob: (_, __, ___, ____, _____, ______, _______) async {},
        resumeJob: (_, __, ___) async {},
      ));

  JobProgress add({JobState state = JobState.inProgress}) {
    final job = _StatusJob()
      ..id = nextId++
      ..type = JobType.transfer
      ..state = state;
    controller.jobTable.add(job);
    return job;
  }

  List<int> get ids => controller.jobTable.map((job) => job.id).toList();

  Future<void> render(WidgetTester tester) => tester.pumpWidget(MaterialApp(
        home: Scaffold(
          bottomSheet: FileJobStatus(controller: controller,
              sessionId: session, translateText: (text) => text),
        ),
      ));

  VoidCallback action(WidgetTester tester) =>
      tester.widget<IconButton>(
          find.widgetWithIcon(IconButton, Icons.cancel_outlined)).onPressed!;
}


void main() {
  test('CM filesystem action logs preserve success and failure outcomes', () async {
    final h = _CmRateHarness();
    addTearDown(h.dispose);
    await h.selectOwner();
    var id = 0;
    for (final action in ['create_dir', 'rename', 'remove']) {
      for (final error in ['', 'Permission denied']) {
        h.action(action, ++id, '/action-$id', error: error, dir: action == 'create_dir');
        final row = h.model.currentJobTable.last;
        expect(row.state, error.isEmpty ? JobState.done : JobState.error);
        expect(row.err, error);
      }
    }
    expect(h.model.currentJobTable, hasLength(6));
    expect(h.ffi.serverModel.clients.single.unreadChatMessageCount.value, 6);
    // An operation is listed when it is requested; a later failure marks that row.
    for (final action in ['create_dir', 'rename', 'remove']) {
      h.action(action, 7, '/late-$action');
      h.action(action, 7, '/late-$action', error: 'Permission denied');
      expect(h.model.currentJobTable.last.state, JobState.error);
      expect(h.model.currentJobTable.last.err, 'Permission denied');
    }
    expect(h.model.currentJobTable, hasLength(9));
    expect(h.ffi.serverModel.clients.single.unreadChatMessageCount.value, 9);
  });

  test('CM failed directory removal preserves earlier child outcomes', () async {
    final h = _CmRateHarness();
    addTearDown(h.dispose);
    await h.selectOwner();
    h.action('remove', 1, '/tree/removed');
    h.action('remove', 2, '/tree/retained', error: 'Permission denied');
    h.action('remove', 3, '/tree', error: 'Directory not empty', dir: true);
    expect(h.model.currentJobTable.map((row) => row.id), [1, 2, 3]);
    expect(h.job(2).state, JobState.error);
    expect(h.job(3).state, JobState.error);
    expect(h.ffi.serverModel.clients.single.unreadChatMessageCount.value, 3);
    h.action('remove', 4, '/tree', dir: true);
    expect(h.model.currentJobTable.map((row) => row.id), [2, 3, 4]);
    expect(h.job(4).state, JobState.done);
    expect(h.job(2).err, 'Permission denied');
    expect(h.job(3).err, 'Directory not empty');
    expect(h.ffi.serverModel.clients.single.unreadChatMessageCount.value, 3);
  });


  for (final id in [1, 2]) {
    final direction = id.isEven ? 'receive' : 'send';
    test('CM $direction waits for a terminal result after full byte progress', () async {
      final h = _CmRateHarness();
      addTearDown(h.dispose);
      await h.selectOwner();
      h.report(id, 0, total: 100);
      expect(h.job(id).state, JobState.none);
      h.report(id, 50, total: 100);
      expect(h.job(id).state, JobState.inProgress);
      h.report(id, 100, total: 100);
      expect(h.job(id).finishedSize, 100);
      expect(h.job(id).state, JobState.inProgress);
      h.report(id, 120, total: 100);
      expect(h.job(id).finishedSize, 100);
      expect(h.job(id).state, JobState.inProgress);
      h.report(id, 120, total: 100, done: true, owner: 72);
      expect(h.job(id).state, JobState.inProgress);
      h.report(id, 120, total: 100, done: true);
      expect(h.job(id).state, JobState.done);
      h.report(id + 2, 1, total: 100);
      expect(h.job(id).state, JobState.done);
    });
  }

  test('CM terminal events preserve empty successes and native failures', () async {
    final h = _CmRateHarness();
    addTearDown(h.dispose);
    await h.selectOwner();
    for (final id in [1, 2]) {
      h.report(id, 0, total: 0, done: true);
      expect(h.job(id).finishedSize, 0);
      expect(h.job(id).state, JobState.done);
      h.report(id + 2, 100, total: 100);
      h.report(id + 2, 100, total: 100, error: 'finalization failed');
      expect(h.job(id + 2).state, JobState.error);
      expect(h.job(id + 2).err, 'finalization failed');
      h.report(id + 4, 0, total: 100, error: 'source open failed');
      expect(h.job(id + 4).state, JobState.error);
      expect(h.job(id + 4).err, 'source open failed');
    }
  });

  test('CM transfer speed uses elapsed seconds', () async {
    final h = _CmRateHarness();
    addTearDown(h.dispose);
    await h.selectOwner();
    final clock = Stopwatch()..start();
    h.report(1, 0);
    await Future<void>.delayed(const Duration(milliseconds: 2200));
    h.report(1, 6000);
    _expectMeasuredRate(h.job(1), 6000, clock);
    expect(h.job(1).finishedSize, 6000);
    expect(h.job(1).state, JobState.inProgress);
    clock.reset();
    await Future<void>.delayed(const Duration(milliseconds: 1200));
    const largeCounter = 9007199254740993;
    h.report(1, largeCounter);
    expect(h.job(1).speed.isFinite, isTrue);
    _expectMeasuredRate(h.job(1), largeCounter - 6000, clock);
    await Future<void>.delayed(const Duration(milliseconds: 1200));
    h.report(1, largeCounter);
    expect(h.job(1).speed, 0);
  });

  test('CM transfer speeds keep independent sample windows', () async {
    final h = _CmRateHarness();
    addTearDown(h.dispose);
    await h.selectOwner();
    h.report(1, 0);
    final clock = Stopwatch()..start();
    h.report(2, 0);
    await Future<void>.delayed(const Duration(milliseconds: 1200));
    h.report(1, 1200);
    final firstRate = h.job(1).speed;
    await Future<void>.delayed(const Duration(milliseconds: 1200));
    h.report(2, 2400);
    _expectMeasuredRate(h.job(2), 2400, clock);
    expect(h.job(1).speed, firstRate);
    expect(h.job(1).action, CmFileAction.localToRemote);
    expect(h.job(2).action, CmFileAction.remoteToLocal);
  });

  test('CM transfer speed starts with each job and rebases counters', () async {
    final h = _CmRateHarness();
    addTearDown(h.dispose);
    await h.selectOwner();
    h.report(1, 0);
    await Future<void>.delayed(const Duration(milliseconds: 1200));
    final clock = Stopwatch()..start();
    h.report(2, 50000);
    expect(h.job(2).speed, 0);
    await Future<void>.delayed(const Duration(milliseconds: 1200));
    h.report(2, 51200);
    _expectMeasuredRate(h.job(2), 1200, clock);
    h.report(2, 51400);
    h.report(2, 51300);
    expect(h.job(2).speed, 0);
    h.report(2, 100);
    expect(h.job(2).speed, 0);
    clock.reset();
    await Future<void>.delayed(const Duration(milliseconds: 1200));
    h.report(2, 1300);
    _expectMeasuredRate(h.job(2), 1200, clock);
  });

  test('CM transfer speed rejects stale owners and retires rate history', () async {
    final h = _CmRateHarness();
    addTearDown(h.dispose);
    await h.selectOwner();
    h.report(1, 0);
    await Future<void>.delayed(const Duration(milliseconds: 1200));
    h.report(1, 1200);
    final oldJob = h.job(1);
    final rate = oldJob.speed;
    h.report(1, 50000, owner: 72);
    expect(h.job(1), same(oldJob));
    expect(oldJob.speed, rate);
    expect(oldJob.finishedSize, 1200);
    h.generation = 74;
    await h.selectOwner();
    expect(h.model.currentJobTable, isEmpty);
    h.report(1, 80000);
    expect(h.job(1), isNot(same(oldJob)));
    expect(h.job(1).speed, 0);
    expect(h.job(1).finishedSize, 80000);
  });

  test('folder summary accepts native whole-number totals', () {
    final h = _ProgressHarness();
    h.job.fileCount = 2;
    h.job.totalSize = 100;
    for (final sample in [
      (count: 0, bytes: 0.0),
      (count: 3, bytes: 1264822.0),
      (count: 10000, bytes: 4294967296.0),
      (count: 1, bytes: 9007199254740992.0),
    ]) {
      final before = h.snapshot;
      h.controller.updateFolderFiles(
          {'info': jsonEncode({'id': 7, 'num_entries': sample.count,
            'total_size': sample.bytes})}, h.session);
      expect(h.job.fileCount, sample.count);
      expect(h.job.totalSize, sample.bytes.toInt());
      expect(h.snapshot, before);
      expect(h.job.state, JobState.inProgress);
    }
  });

  test('folder summary accepts exact integer totals without rounding', () {
    final h = _ProgressHarness();
    for (final bytes in [0, 4294967297, 9007199254740993, 9223372036854775807]) {
      h.controller.updateFolderFiles(
          {'info': jsonEncode({'id': 7, 'num_entries': 1,
            'total_size': bytes})}, h.session);
      expect(h.job.fileCount, 1);
      expect(h.job.totalSize, bytes);
    }
  });

  test('totals are shown as open while more files are found', () {
    final h = _ProgressHarness();
    void summary(int files, int bytes, Object? more) =>
        h.controller.updateFolderFiles({
          'info': jsonEncode({
            'id': 7,
            'num_entries': files,
            'total_size': bytes,
            'more': more
          })
        }, h.session);
    h.job.state = JobState.inProgress;
    summary(10000, 4096, true);
    expect(h.job.percent, 0);
    expect(h.job.percentText, isEmpty);
    expect(h.job.getStatus(), contains('/10000+ files'));
    expect(h.job.getStatus(), endsWith('+'));
    summary(10050, 40, 'yes');
    expect(h.job.fileCount, 10000);
    summary(10050, 40, false);
    expect(h.job.percentText, '50%');
    expect(h.job.getStatus(), contains('/10050 files'));
    expect(h.job.getStatus(), isNot(contains('+')));
  });

  test('a transfer goes on after the connection was lost', () async {
    final h = _ResumeHarness();
    h.job.state = JobState.inProgress;
    h.controller.pauseTransfers(const Uuid().v4obj());
    expect(h.job.state, JobState.inProgress);
    h.controller.pauseTransfers(h.session);
    expect(h.job.state, JobState.paused);
    Map<String, dynamic> saved(bool sameWindow) => {
          'value': jsonEncode({
            'id': sameWindow ? 7 : 3,
            'remote': '/source/file',
            'to': '/target',
            'show_hidden': false,
            'file_num': 0,
            'is_remote': true,
            if (sameWindow) 'auto_start': true,
          })
        };
    // The same window shows the same row.
    final again = h.controller.loadLastJob(saved(true), h.session);
    await pumpEventQueue();
    h.replies.removeLast().complete();
    await again;
    expect(h.job.state, JobState.inProgress);
    // A new window has a new row, and it goes on as well.
    h.controller.clear();
    final reopened = h.controller.loadLastJob(saved(false), h.session);
    await pumpEventQueue();
    expect(h.job.state, JobState.paused);
    h.replies.removeLast().complete();
    await reopened;
    expect(h.job.state, JobState.inProgress);
    expect(h.calls, hasLength(2));
  });

  test('folder summary refuses malformed shapes and oversized input', () {
    final h = _ProgressHarness();
    h.job.fileCount = 2;
    h.job.totalSize = 100;
    final valid = '{"id":7,"num_entries":3,"total_size":120.0}';
    final rejected = <Object?>[
      null, true, 7, <Object>[], <String, Object>{},
      '', '{', 'null', 'false', '7', '[]', '{}',
      '{"id":7,"num_entries":3}', '[$valid]', '$valid trailing',
      '{"id":7,"num_entries":3,"total_size":120.0,"extra":"private-summary"}',
      valid.padRight(257),
    ];
    final exceptions = <int>[];
    final changed = <int>[];
    for (var i = 0; i < rejected.length; i++) {
      try {
        h.controller.updateFolderFiles({'info': rejected[i]}, h.session);
      } catch (_) {
        exceptions.add(i);
      }
      if (h.job.fileCount != 2 || h.job.totalSize != 100) changed.add(i);
      h.job.fileCount = 2;
      h.job.totalSize = 100;
    }
    expect(exceptions, isEmpty);
    expect(changed, isEmpty);
    h.controller.updateFolderFiles({'info': valid.padRight(256)}, h.session);
    expect([h.job.fileCount, h.job.totalSize], [3, 120]);
  });

  test('folder summary refuses invalid action and count fields', () {
    final exceptions = <String>[];
    final changed = <String>[];
    for (final field in ['id', 'num_entries']) {
      for (final value in <Object?>[
        null, true, '7', <Object>[], <String, Object>{}, -1,
        1.5, 7.0, 2147483648, if (field == 'id') 0,
      ]) {
        final h = _ProgressHarness();
        h.job.fileCount = 2;
        h.job.totalSize = 100;
        final info = <String, Object?>{
          'id': 7, 'num_entries': 3, 'total_size': 120.0,
        }..[field] = value;
        final label = '$field/${value.runtimeType}/$value';
        try {
          h.controller.updateFolderFiles({'info': jsonEncode(info)}, h.session);
        } catch (_) {
          exceptions.add(label);
        }
        if (h.job.fileCount != 2 || h.job.totalSize != 100) changed.add(label);
      }
    }
    expect(exceptions, isEmpty);
    expect(changed, isEmpty);
  });

  test('folder summary refuses invalid totals without partial mutation', () {
    final exceptions = <String>[];
    final changed = <String>[];
    for (final value in [
      'null', 'true', '"120"', '[]', '{}', '-1.0', '0.5',
      '1e999', '-1e999', '9223372036854775808.0', '1e30',
    ]) {
      final h = _ProgressHarness();
      h.job.fileCount = 2;
      h.job.totalSize = 100;
      try {
        h.controller.updateFolderFiles(
            {'info': '{"id":7,"num_entries":3,"total_size":$value}'}, h.session);
      } catch (_) {
        exceptions.add(value);
      }
      if (h.job.fileCount != 2 || h.job.totalSize != 100) changed.add(value);
      h.controller.updateFolderFiles(
          {'info': '{"id":7,"num_entries":4,"total_size":200.0}'}, h.session);
      expect([h.job.fileCount, h.job.totalSize], [4, 200]);
    }
    expect(exceptions, isEmpty);
    expect(changed, isEmpty);
  });

  test('folder summary preserves stale unknown and nontransfer owners', () {
    final h = _ProgressHarness();
    h.job.fileCount = 2;
    h.job.totalSize = 100;
    final info = {'info': '{"id":7,"num_entries":3,"total_size":120.0}'};
    h.controller.updateFolderFiles(info, const Uuid().v4obj());
    h.controller.updateFolderFiles(
        {'info': '{"id":8,"num_entries":3,"total_size":120.0}'}, h.session);
    expect([h.job.fileCount, h.job.totalSize], [2, 100]);
    for (final type in [JobType.none, JobType.deleteFile, JobType.deleteDir]) {
      h.job.type = type;
      h.controller.updateFolderFiles(info, h.session);
      expect([h.job.fileCount, h.job.totalSize], [2, 100]);
    }
    h.job.type = JobType.transfer;
    h.controller.updateFolderFiles(info, h.session);
    expect([h.job.fileCount, h.job.totalSize], [3, 120]);
  });

  testWidgets('folder summary renders recovery without disclosing payloads',
      (tester) async {
    final h = _ProgressHarness();
    h.job.fileCount = 2;
    h.job.totalSize = 100;
    final messages = <String>[];
    final original = debugPrint;
    debugPrint = (message, {wrapWidth}) => messages.add(message ?? '');
    try {
      await tester.pumpWidget(MaterialApp(home: Scaffold(body: Obx(() {
        final job = h.controller.jobTable.single;
        return Text('${job.fileCount} files / ${job.totalSize} bytes');
      }))));
      expect(find.text('2 files / 100 bytes'), findsOneWidget);
      h.controller.updateFolderFiles(
          {'info': '{"id":7,"num_entries":3,"total_size":120.0,'
              '"extra":"private-folder-marker"}'}, h.session);
      await tester.pump();
      expect(find.text('2 files / 100 bytes'), findsOneWidget);
      h.controller.updateFolderFiles(
          {'info': '{"id":7,"num_entries":4,"total_size":200.0}'}, h.session);
      await tester.pump();
      expect(find.text('4 files / 200 bytes'), findsOneWidget);
      expect(messages.join('\n'), isNot(contains('private-folder-marker')));
      expect(tester.takeException(), isNull);
    } finally {
      debugPrint = original;
      await tester.pumpWidget(const SizedBox.shrink());
    }
  });

  for (final direction in TextDirection.values) {
    testWidgets('mobile action sheet keeps long ${direction.name} text and actions inside a narrow screen',
        (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(320, 640);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final title = List.filled(8, 'Selected files').join(' ');
      final detail = List.filled(8, '123456789 items from this device').join(' ');
      final calls = <String>[];
      await tester.pumpWidget(MaterialApp(
        home: Directionality(
          textDirection: direction,
          child: Scaffold(
            bottomSheet: BottomSheetBody(
              leading: const Icon(Icons.check),
              title: title,
              text: detail,
              actions: [
                IconButton(icon: const Icon(Icons.compare_arrows),
                    onPressed: () => calls.add('switch')),
                IconButton(icon: const Icon(Icons.delete_forever),
                    onPressed: () => calls.add('delete')),
              ],
              onCanceled: () => calls.add('cancel'),
            ),
          ),
        ),
      ));
      expect(tester.takeException(), isNull);
      final sheet = tester.getRect(find.byType(BottomSheetBody));
      for (final text in [title, detail]) {
        final bounds = tester.getRect(find.text(text));
        expect(sheet.contains(bounds.topLeft), isTrue);
        expect(sheet.contains(bounds.bottomRight), isTrue);
      }
      for (final icon in [Icons.compare_arrows, Icons.delete_forever,
          Icons.cancel_outlined]) {
        final button = find.widgetWithIcon(IconButton, icon);
        final bounds = tester.getRect(button);
        expect(sheet.contains(bounds.center), isTrue);
        expect(bounds.left, greaterThanOrEqualTo(0));
        expect(bounds.right, lessThanOrEqualTo(320));
        await tester.tap(button);
      }
      expect(calls, ['switch', 'delete', 'cancel']);
    });
  }

  testWidgets('mobile action sheet grows for accessibility text without overflow',
      (tester) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(320, 640);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    var canceled = false;
    await tester.pumpWidget(MaterialApp(
      home: MediaQuery(
        data: const MediaQueryData(textScaler: TextScaler.linear(3)),
        child: Scaffold(
          bottomSheet: BottomSheetBody(
            leading: const Icon(Icons.check),
            title: 'Selected',
            text: '1 item',
            onCanceled: () => canceled = true,
          ),
        ),
      ),
    ));
    expect(tester.takeException(), isNull);
    final sheet = tester.getRect(find.byType(BottomSheetBody));
    expect(sheet.height, greaterThan(65));
    expect(sheet.height, lessThan(320));
    for (final text in ['Selected', '1 item']) {
      final bounds = tester.getRect(find.text(text));
      expect(sheet.contains(bounds.topLeft), isTrue);
      expect(sheet.contains(bounds.bottomRight), isTrue);
    }
    await tester.tap(find.byIcon(Icons.cancel_outlined));
    expect(canceled, isTrue);
  });


  testWidgets('mobile action sheet preserves supplied actions across rebuilds',
      (tester) async {
    var customCalls = 0;
    var cancelCalls = 0;
    final action = IconButton(
        icon: const Icon(Icons.compare_arrows),
        onPressed: () => customCalls++);
    final actions = [action];
    Future<void> render() => tester.pumpWidget(MaterialApp(
          home: Scaffold(
            bottomSheet: BottomSheetBody(
              leading: const Icon(Icons.check),
              title: 'Selected',
              text: '1 item',
              actions: actions,
              onCanceled: () => cancelCalls++,
            ),
          ),
        ));

    for (var i = 0; i < 3; i++) {
      await render();
      expect(tester.takeException(), isNull);
      expect(find.byIcon(Icons.cancel_outlined), findsOneWidget);
      expect(find.byIcon(Icons.compare_arrows), findsOneWidget);
      await tester.tap(find.byIcon(Icons.compare_arrows));
      await tester.tap(find.byIcon(Icons.cancel_outlined));
    }
    expect(actions, [action]);
    expect(customCalls, 3);
    expect(cancelCalls, 3);
  });

  testWidgets('mobile action sheet accepts immutable action lists',
      (tester) async {
    const actions = [
      IconButton(icon: Icon(Icons.delete_forever), onPressed: null),
    ];
    var cancelCalls = 0;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        bottomSheet: BottomSheetBody(
          leading: const Icon(Icons.check),
          title: 'Selected',
          text: '1 item',
          actions: actions,
          onCanceled: () => cancelCalls++,
        ),
      ),
    ));
    expect(tester.takeException(), isNull);
    expect(actions, hasLength(1));
    expect(find.byIcon(Icons.cancel_outlined), findsOneWidget);
    final supplied = tester.widget<IconButton>(
        find.widgetWithIcon(IconButton, Icons.delete_forever));
    expect(identical(supplied, actions.single), isTrue);
    expect(supplied.onPressed, isNull);
    await tester.tap(find.byIcon(Icons.cancel_outlined));
    expect(cancelCalls, 1);
  });

  testWidgets('mobile action sheet child rebuild keeps one disabled cancel',
      (tester) async {
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        bottomSheet: BottomSheetBody(
          leading: const Icon(Icons.check),
          title: 'Selected',
          text: '0 items',
        ),
      ),
    ));
    final state = tester.state(find.descendant(
        of: find.byType(BottomSheetBody),
        matching: find.byType(BottomSheet)));
    for (var i = 0; i < 3; i++) {
      state.setState(() {});
      await tester.pump();
      expect(tester.takeException(), isNull);
      expect(find.byIcon(Icons.cancel_outlined), findsOneWidget);
      expect(tester.widget<IconButton>(
          find.widgetWithIcon(IconButton, Icons.cancel_outlined)).onPressed,
          isNull);
    }
  });


  testWidgets('mobile cancel preserves other jobs and result waiters',
      (tester) async {
    final h = _StatusHarness();
    final first = h.add();
    final second = h.add();
    final outcomes = <Object>[];
    final waiter = h.controller.jobResultListener.dispatchAndWait(
        expectedSessionId: h.session, actionId: second.id, fileNum: 0,
        dispatch: () async {}).then<void>(
            (value) => outcomes.add(value),
            onError: (Object error) { outcomes.add(error); });
    addTearDown(h.controller.jobResultListener.clear);
    await h.render(tester);
    await tester.tap(find.byIcon(Icons.cancel_outlined));
    expect(h.calls, [[h.session, first.id]]);
    expect(h.ids, [first.id, second.id]);
    final third = h.add();
    h.replies.single.complete();
    await tester.pump();
    expect(h.ids, [second.id, third.id]);
    expect(outcomes, isEmpty);
    expect(find.byIcon(Icons.cancel_outlined), findsOneWidget);
    expect(h.controller.jobResultListener.tryComplete(h.session,
        {'id': second.id.toString(), 'file_num': '0'}), isTrue);
    await waiter;
    expect(outcomes.single, isA<Map<String, dynamic>>());
    await tester.tap(find.byIcon(Icons.cancel_outlined));
    expect(h.calls.last, [h.session, second.id]);
    h.replies.last.complete();
    await tester.pump();
    expect(h.ids, [third.id]);
  });

  testWidgets('mobile late cancel cannot remove replacement or cleared jobs',
      (tester) async {
    for (final replace in [false, true]) {
      final h = _StatusHarness();
      final first = h.add();
      final second = h.add();
      await h.render(tester);
      await tester.tap(find.byIcon(Icons.cancel_outlined));
      h.controller.removeJob(h.session, first.id);
      JobProgress? replacement;
      if (replace) {
        replacement = h.add()..id = first.id;
      }
      h.replies.single.complete();
      await tester.pump();
      expect(h.ids, [second.id, if (replace) first.id]);
      if (replacement != null) {
        expect(identical(h.controller.jobTable.last, replacement), isTrue);
      }
      await tester.pumpWidget(const SizedBox.shrink());
    }
  });

  testWidgets('mobile stale status callback cannot act on replacement jobs',
      (tester) async {
    for (final state in [JobState.inProgress, JobState.done, JobState.error]) {
      final h = _StatusHarness();
      final first = h.add(state: state);
      await h.render(tester);
      final callback = h.action(tester);
      h.controller.removeJob(h.session, first.id);
      final replacement = h.add()..id = first.id;
      final result = (callback as dynamic)();
      if (result is Future) {
        if (h.replies.isNotEmpty) h.replies.single.complete();
        await result;
      }
      expect(h.calls, isEmpty);
      expect(h.ids, [first.id]);
      expect(identical(h.controller.jobTable.single, replacement), isTrue);
      await tester.pumpWidget(const SizedBox.shrink());
    }
  });

  testWidgets('mobile completed status dismisses only displayed job',
      (tester) async {
    for (final state in [JobState.done, JobState.error]) {
      final h = _StatusHarness();
      final first = h.add(state: JobState.error);
      final second = h.add(state: state);
      await h.render(tester);
      expect(find.text(state == JobState.done ? 'Successful!' : 'Error!'),
          findsOneWidget);
      await tester.tap(find.byIcon(Icons.cancel_outlined));
      await tester.pump();
      expect(h.ids, [first.id]);
      expect(h.calls, isEmpty);
      expect(find.text('Error!'), findsOneWidget);
      expect(second.state, state);
      await tester.pumpWidget(const SizedBox.shrink());
    }
  });

  testWidgets('mobile cancel failure preserves jobs and permits retry',
      (tester) async {
    final h = _StatusHarness();
    final first = h.add();
    final second = h.add();
    await h.render(tester);
    final failed = (h.action(tester) as dynamic)() as Future<void>;
    final observed = expectLater(failed, throwsA(isA<StateError>()));
    h.replies.single.completeError(StateError('bridge refused'));
    await observed;
    await tester.pump();
    expect(h.ids, [first.id, second.id]);
    await tester.tap(find.byIcon(Icons.cancel_outlined));
    expect(h.calls, [[h.session, first.id], [h.session, first.id]]);
    h.replies.last.complete();
    await tester.pump();
    expect(h.ids, [second.id]);
  });

  testWidgets('mobile cancel obeys session ownership before and after dispatch',
      (tester) async {
    final h = _StatusHarness();
    final first = h.add();
    await h.render(tester);
    final callback = h.action(tester);
    h.currentSession = const Uuid().v4obj();
    await (callback as dynamic)();
    expect(h.calls, isEmpty);
    expect(h.ids, [first.id]);
    h.currentSession = h.session;
    final pending = (callback as dynamic)() as Future<void>;
    expect(h.calls, [[h.session, first.id]]);
    h.currentSession = const Uuid().v4obj();
    h.controller.clear();
    final replacement = h.add();
    h.replies.single.complete();
    await pending;
    expect(h.ids, [replacement.id]);
  });

  testWidgets('mobile status hides after its only job is cancelled',
      (tester) async {
    final h = _StatusHarness();
    await h.render(tester);
    expect(find.byIcon(Icons.cancel_outlined), findsNothing);
    final job = h.add();
    await tester.pump();
    await tester.tap(find.byIcon(Icons.cancel_outlined));
    expect(h.calls, [[h.session, job.id]]);
    expect(h.ids, [job.id]);
    h.replies.single.complete();
    await tester.pump();
    expect(h.ids, isEmpty);
    expect(find.byIcon(Icons.cancel_outlined), findsNothing);
  });


  for (final outcome in ['done', 'error', 'skipped']) {
    test('resume reply preserves earlier $outcome event', () async {
      for (final download in [false, true]) {
        final h = _ResumeHarness();
        h.job.isRemoteToLocal = download;
        h.job.totalSize = 100;
        final resumed = h.resume();
        expect(h.calls, [[h.session, 7, download]]);
        final event = {'id': '7', 'file_num': '0'};
        if (outcome == 'done') {
          expect(await h.controller.jobDone(event, h.session), isTrue);
        } else {
          h.controller.jobError(
              {...event, 'err': outcome}, h.session);
        }
        final expected = outcome == 'error' ? JobState.error : JobState.done;
        expect(h.job.state, expected);
        final before = [h.job.err, h.job.fileNum, h.job.finishedSize];
        h.replies.single.complete();
        expect(await resumed, isTrue);
        expect(h.job.state, expected);
        expect([h.job.err, h.job.fileNum, h.job.finishedSize], before);
      }
    });
  }

  test('resume reply cannot mutate a removed or replacement job', () async {
    for (final replace in [false, true]) {
      final h = _ResumeHarness();
      final original = h.job;
      final resumed = h.resume();
      expect(h.controller.removeJob(h.session, 7), isTrue);
      if (replace) {
        h.controller.addTransferJob(
            Entry()..path = '/source/replacement', false, h.session);
        h.job.state = JobState.paused;
      }
      h.replies.single.complete();
      expect(await resumed, isFalse);
      expect(original.state, JobState.paused);
      if (replace) expect(h.job.state, JobState.paused);
    }
  });

  test('resume accepts current paused jobs and refuses stale sessions', () async {
    for (final download in [false, true]) {
      final h = _ResumeHarness();
      h.job.isRemoteToLocal = download;
      final resumed = h.resume();
      expect(h.calls, [[h.session, 7, download]]);
      expect(h.job.state, JobState.paused);
      h.replies.single.complete();
      expect(await resumed, isTrue);
      expect(h.job.state, JobState.inProgress);
    }
    final h = _ResumeHarness();
    final resumed = h.resume();
    h.currentSession = const Uuid().v4obj();
    h.replies.single.complete();
    expect(await resumed, isFalse);
    expect(h.job.state, JobState.paused);
    expect(await h.resume(), isFalse);
    expect(await h.controller.resumeJob(8), isFalse);
    expect(h.calls, hasLength(1));
  });

  test('resume admits one pending request per exact job', () async {
    for (final download in [false, true]) {
      final h = _ResumeHarness();
      h.job.isRemoteToLocal = download;
      final first = h.resume();
      final duplicate = h.resume();
      try {
        expect(h.calls, [[h.session, 7, download]]);
        expect(h.job.state, JobState.paused);
      } finally {
        for (final reply in h.replies) {
          reply.complete();
        }
        await Future.wait([first, duplicate]);
      }
      expect(await first, isTrue);
      expect(await duplicate, isFalse);
      expect(h.job.state, JobState.inProgress);
      expect(await h.resume(), isFalse);
    }
  });

  test('resume pending ownership permits independent jobs and failure retry',
      () async {
    final h = _ResumeHarness();
    final original = h.job;
    final other = JobProgress()
      ..id = 8
      ..type = JobType.transfer
      ..state = JobState.paused
      ..isRemoteToLocal = false;
    h.controller.jobTable.add(other);
    final first = expectLater(h.resume(), completion(isFalse));
    final second = h.controller.resumeJob(8, expectedSessionId: h.session);
    expect(h.calls, [[h.session, 7, true], [h.session, 8, false]]);
    h.replies[1].complete();
    expect(await second, isTrue);
    expect(other.state, JobState.inProgress);
    expect(original.state, JobState.paused);
    final duplicate = h.resume();
    try {
      expect(h.calls, hasLength(2));
    } finally {
      h.replies[0].completeError(StateError('bridge failed'));
      for (final reply in h.replies.skip(2)) {
        reply.complete();
      }
      await first;
      await duplicate;
    }
    expect(await duplicate, isFalse);
    expect(original.state, JobState.paused);
    expect(original.err, contains('bridge failed'));
    final retry = h.resume();
    h.replies.last.complete();
    expect(await retry, isTrue);
    expect(h.calls, hasLength(3));
    expect(original.state, JobState.inProgress);
    expect(original.err, isEmpty);
  });

  test('retired resume cannot release replacement job admission', () async {
    final h = _ResumeHarness();
    final original = h.job;
    final first = h.resume();
    h.controller.clear();
    h.controller.addTransferJob(
        Entry()..path = '/source/replacement', false, h.session);
    h.job.state = JobState.paused;
    final second = h.resume();
    expect(h.calls, [[h.session, 7, true], [h.session, 7, false]]);
    h.replies[0].complete();
    expect(await first, isFalse);
    expect(original.state, JobState.paused);
    final duplicate = h.resume();
    try {
      expect(h.calls, hasLength(2));
    } finally {
      for (final reply in h.replies.skip(1)) {
        reply.complete();
      }
      await Future.wait([second, duplicate]);
    }
    expect(await second, isTrue);
    expect(await duplicate, isFalse);
    expect(h.job.state, JobState.inProgress);
  });

  test('resume bridge failure preserves the job and permits retry', () async {
    for (final download in [false, true]) {
      final h = _ResumeHarness();
      h.job.isRemoteToLocal = download;
      final failed = expectLater(h.resume(), completion(isFalse));
      h.replies.single.completeError(StateError('bridge failed'));
      await failed;
      expect(h.job.state, JobState.paused);
      expect(h.job.err, contains('bridge failed'));
      final retried = h.resume();
      expect(h.job.err, contains('bridge failed'));
      h.replies.last.complete();
      expect(await retried, isTrue);
      expect(h.job.state, JobState.inProgress);
      expect(h.job.err, isEmpty);
      expect(h.calls, [[h.session, 7, download], [h.session, 7, download]]);
    }
  });

  test('resume failure cannot publish to retired or replacement jobs', () async {
    for (final retirement in ['removed', 'replaced', 'session']) {
      final h = _ResumeHarness();
      final original = h.job;
      final failed = expectLater(h.resume(), completion(isFalse));
      if (retirement == 'session') {
        h.currentSession = const Uuid().v4obj();
      } else {
        h.controller.clear();
        if (retirement == 'replaced') {
          h.controller.addTransferJob(
              Entry()..path = '/replacement', false, h.session);
          h.job.state = JobState.paused;
          h.job.err = 'replacement status';
        }
      }
      h.replies.single.completeError(StateError('retired failure'));
      await failed;
      expect(original.state, JobState.paused);
      expect(original.err, isEmpty);
      if (retirement == 'replaced') {
        expect(h.job.state, JobState.paused);
        expect(h.job.err, 'replacement status');
      }
    }
  });

  test('resume failure preserves an earlier terminal event', () async {
    for (final outcome in ['done', 'error', 'skipped']) {
      final h = _ResumeHarness();
      final failed = expectLater(h.resume(), completion(isFalse));
      h.controller.jobNote({'id': '7', 'note': '1 name changed'}, h.session);
      final event = {'id': '7', 'file_num': '0'};
      if (outcome == 'done') {
        expect(await h.controller.jobDone(event, h.session), isTrue);
      } else {
        h.controller.jobError({...event, 'err': outcome}, h.session);
      }
      expect(h.job.note, '1 name changed');
      final before = [h.job.state, h.job.err, h.job.fileNum, h.job.finishedSize];
      h.replies.single.completeError(StateError('late bridge failure'));
      await failed;
      expect([h.job.state, h.job.err, h.job.fileNum, h.job.finishedSize], before);
    }
  });

  test('synchronous resume failure publishes status and releases retry', () async {
    final session = const Uuid().v4obj();
    var fail = true;
    var calls = 0;
    final controller = JobController(() => session, () => null,
        isCurrentSession: (actual) => actual == session,
        nextJobId: () => 7,
        requests: JobControllerRequests(
          cancelJob: (_, __) async {},
          addJob: (_, __, ___, ____, _____, ______, _______) async {},
          resumeJob: (_, __, ___) {
            calls++;
            if (fail) throw StateError('synchronous failure');
            return Future.value();
          },
        ));
    controller.addTransferJob(Entry()..path = '/file', true, session);
    final job = controller.jobTable.single..state = JobState.paused;
    expect(await controller.resumeJob(7), isFalse);
    expect(job.state, JobState.paused);
    expect(job.err, contains('synchronous failure'));
    fail = false;
    expect(await controller.resumeJob(7), isTrue);
    expect(job.state, JobState.inProgress);
    expect(job.err, isEmpty);
    expect(calls, 2);
  });

  test('paused transfer status includes its resume failure', () {
    // The status formatter is production code; translation alone is controlled.
    final job = _StatusJob()
      ..type = JobType.transfer
      ..state = JobState.paused
      ..fileCount = 2
      ..err = 'resume request refused';
    expect(job.getStatus(), 'Rendered status: resume request refused, 0/2 files');
    job.err = '';
    expect(job.getStatus(), 'Rendered status, 0/2 files');
    job.note = '1 name changed: a:b → a_b';
    expect(job.getStatus(),
        'Rendered status, 0/2 files. 1 name changed: a:b → a_b');
    job.note = '';
    job.state = JobState.inProgress;
    job.err = 'old failure';
    expect(job.getStatus(), '0/2 files');
  });

  test('resume refuses nonpaused and nontransfer jobs before dispatch', () async {
    final h = _ResumeHarness();
    for (final state in JobState.values.where((s) => s != JobState.paused)) {
      h.job.state = state;
      final resumed = h.resume();
      if (h.replies.isNotEmpty) {
        h.replies.removeLast().complete();
      }
      expect(await resumed, isFalse);
      expect(h.job.state, state);
    }
    h.job.state = JobState.paused;
    for (final type in JobType.values.where((t) => t != JobType.transfer)) {
      h.job.type = type;
      final resumed = h.resume();
      if (h.replies.isNotEmpty) {
        h.replies.removeLast().complete();
      }
      expect(await resumed, isFalse);
      expect(h.job.state, JobState.paused);
    }
    expect(h.calls, isEmpty);
  });

  test('file progress accepts zero fractional speed and large byte counts', () {
    final h = _ProgressHarness();
    for (final size in ['0', '4294967296', '9007199254740992']) {
      h.controller.tryUpdateJobProgress(
          h.event()..['finished_size'] = size, h.session);
      expect(h.snapshot, [3, 12.5, int.parse(size), true]);
    }
    h.controller.tryUpdateJobProgress(h.event()..['speed'] = '0', h.session);
    expect(h.snapshot, [3, 0.0, 40, true]);
  });

  test('file progress refuses invalid speeds without partial mutation', () {
    final changed = <int>[];
    final values = <Object?>[
      null, 12, true, [], {}, 'bad', 'NaN', 'Infinity', '-Infinity', '-1', '1e999'
    ];
    for (var i = 0; i < values.length; i++) {
      final h = _ProgressHarness();
      h.controller.tryUpdateJobProgress(
          h.event()..['speed'] = values[i], h.session);
      if (!listEquals(h.snapshot, [2, 10.0, 20, false])) changed.add(i);
      h.controller.tryUpdateJobProgress(h.event(), h.session);
      expect(h.snapshot, [3, 12.5, 40, true]);
    }
    expect(changed, isEmpty);
  });

  test('file progress refuses invalid byte counts without partial mutation', () {
    final changed = <int>[];
    final values = <Object?>[
      null, 12, true, [], {}, 'bad', '-1', '1.5', '9223372036854775808',
      '0x10', '01', '+1', ' 1 '
    ];
    for (var i = 0; i < values.length; i++) {
      final h = _ProgressHarness();
      h.controller.tryUpdateJobProgress(
          h.event()..['finished_size'] = values[i], h.session);
      if (!listEquals(h.snapshot, [2, 10.0, 20, false])) changed.add(i);
      h.controller.tryUpdateJobProgress(h.event(), h.session);
      expect(h.snapshot, [3, 12.5, 40, true]);
    }
    expect(changed, isEmpty);
  });

  test('file progress refuses invalid action and file identities', () {
    final h = _ProgressHarness();
    for (final key in ['id', 'file_num']) {
      for (final value in <Object?>[
        null, 7, key == 'id' ? '-1' : '-2', '-01', ' -1', '-1.0',
        '01', '2147483648', 'bad'
      ]) {
        h.controller.tryUpdateJobProgress(
            h.event()..[key] = value, h.session);
        expect(h.snapshot, [2, 10.0, 20, false]);
      }
    }
    h.controller.tryUpdateJobProgress(h.event()..['id'] = '0', h.session);
    expect(h.snapshot, [2, 10.0, 20, false]);
  });

  test('file progress preserves current jobs on stale or unknown events', () {
    final h = _ProgressHarness();
    h.controller.tryUpdateJobProgress(h.event(), const Uuid().v4obj());
    expect(h.snapshot, [2, 10.0, 20, false]);
    h.controller.tryUpdateJobProgress(h.event()..['id'] = '8', h.session);
    expect(h.snapshot, [2, 10.0, 20, false]);
    h.controller.tryUpdateJobProgress(h.event(), h.session);
    expect(h.snapshot, [3, 12.5, 40, true]);
  });

  test('file progress diagnostics do not disclose rejected event contents', () {
    final h = _ProgressHarness();
    final messages = <String>[];
    final original = debugPrint;
    debugPrint = (message, {wrapWidth}) => messages.add(message ?? '');
    try {
      h.controller.tryUpdateJobProgress(
          h.event()..['finished_size'] = 'private-event-marker', h.session);
    } finally {
      debugPrint = original;
    }
    expect(messages.join('\n'), isNot(contains('private-event-marker')));
    expect(messages.join('\n'), isNot(contains('finished_size')));
  });

  for (final download in [false, true]) {
    final direction = download ? 'download' : 'upload';
    testWidgets('first file $direction progress renders before file completion',
        (tester) async {
      final h = _ProgressHarness();
      h.job
        ..fileNum = 0
        ..finishedSize = 0
        ..totalSize = 100
        ..fileCount = 2
        ..isRemoteToLocal = download;
      Future<void> render() => tester.pumpWidget(MaterialApp(
            home: Scaffold(
              body: Column(children: [
                Text(h.job.getStatus()),
                LinearPercentIndicator(
                  animateFromLastPercent: true,
                  center: Text(h.job.percentText),
                  percent: h.job.percent,
                ),
              ]),
            ),
          ));

      await render();
      expect(find.text('0%'), findsOneWidget);
      h.controller.tryUpdateJobProgress(
          h.event()..['file_num'] = '-1', h.session);
      await render();
      expect(find.text('40%'), findsOneWidget);
      expect(h.job.getStatus(), startsWith('0/2 files'));
      expect(h.snapshot, [-1, 12.5, 40, true]);
      expect(h.job.state, JobState.inProgress);
      expect(tester.takeException(), isNull);

      h.controller.tryUpdateJobProgress(
          h.event()
            ..['file_num'] = '0'
            ..['finished_size'] = '60',
          h.session);
      await render();
      expect(find.text('60%'), findsOneWidget);
      expect(h.job.getStatus(), startsWith('1/2 files'));
      expect(h.snapshot, [0, 12.5, 60, true]);
      expect(tester.takeException(), isNull);

      for (final sample in [
        (total: 100, bytes: 140, text: '100%'),
        (total: 0, bytes: 140, text: '0%'),
        (total: 100, bytes: 50, text: '50%'),
        (total: 100, bytes: 100, text: '100%'),
        (total: 1, bytes: 9223372036854775807, text: '100%'),
        (total: 100, bytes: 0, text: '0%'),
      ]) {
        h.job.totalSize = sample.total;
        h.controller.tryUpdateJobProgress(
            h.event()
              ..['file_num'] = '0'
              ..['finished_size'] = sample.bytes.toString(),
            h.session);
        await render();
        expect(tester.takeException(), isNull);
        expect(find.text(sample.text), findsOneWidget);
        expect(h.job.finishedSize, sample.bytes);
        expect(h.job.totalSize, sample.total);
        expect(h.job.state, JobState.inProgress);
      }
    });
  }

  test('before-first progress index cannot complete a file command', () async {
    final h = _ProgressHarness();
    final listener = h.controller.jobResultListener;
    final result = listener.dispatchAndWait(
        expectedSessionId: h.session,
        actionId: 7,
        fileNum: 0,
        dispatch: () async {});
    try {
      final beforeFirst = h.event()..['file_num'] = '-1';
      expect(await h.controller.jobDone(beforeFirst, h.session), isFalse);
      expect(h.job.state, JobState.inProgress);
      expect(listener.tryComplete(h.session, beforeFirst), isFalse);
      expect(listener.tryCompleteError(
          h.session, {...beforeFirst, 'err': 'unowned'}), isFalse);
      expect(listener.tryComplete(
          h.session, h.event()..['file_num'] = '0'), isTrue);
      expect((await result)['file_num'], '0');
    } finally {
      listener.clear();
    }
  });
}
