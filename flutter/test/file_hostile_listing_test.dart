import 'dart:async';
import 'dart:convert';

import 'package:flutter_hbb/models/file_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

String _listing(String path, List<String> names, {int entryType = 4}) =>
    jsonEncode({
      'id': 0,
      'path': path,
      'entries': [
        for (final name in names)
          {
            'entry_type': entryType,
            'modified_time': 0,
            'name': name,
            'size': 1,
          }
      ],
    });

class _Harness {
  final session = const Uuid().v4obj();
  final sent = <Map<String, Object>>[];
  final created = <Map<String, Object>>[];
  final refused = <String>{};
  var emptyDirectories = <String>[];
  var _nextJobId = 0;

  late final FileFetcher fetcher = FileFetcher(() => session,
      requests: FileFetcherRequests(
        readDirectory: (_, __, ___) async {},
        readEmptyDirectories: (_, path, ___) async {
          scheduleMicrotask(() => fetcher.tryCompleteEmptyDirsTask(
              session,
              jsonEncode({
                'path': path,
                'empty_dirs': [
                  for (final directory in emptyDirectories)
                    {'id': 0, 'path': directory, 'entries': []}
                ],
              }),
              'false'));
        },
        readDirectoryTree: (_, __, ___, ____, _____) async {},
      ));

  late final JobController jobs = JobController(() => session, () => null,
      isCurrentSession: (actual) => actual == session,
      nextJobId: () => ++_nextJobId);

  late final FileController remote = FileController(
    isLocal: false,
    getSessionID: () => session,
    getDialogManager: () => null,
    isCurrentSession: (actual) => actual == session,
    getPeerPlatform: () => 'Linux',
    comparePeerVersion: (_) => 1,
    jobController: jobs,
    fileFetcher: fetcher,
    getOtherSideDirectoryData: () => destination,
    translateText: (text) => text,
    showMessage: (_) {},
    requests: FileControllerRequests(
      sendFiles: (_, __, path, to, ___, ____, isRemote, _____) async {
        sent.add({'path': path, 'to': to, 'isRemote': isRemote});
        if (refused.contains(path)) throw StateError('refused $path');
      },
      removeFile: (_, __, ___, ____, _____) async {},
      removeEmptyDirectories: (_, __, ___, ____) async {},
      createDirectory: (_, __, ___, ____) async =>
          fail('a listed directory must not be joined to a path in Dart'),
      createTransferredDirectory:
          (_, actionId, path, nested, to, isRemote) async {
        created.add(
            {'path': path, 'nested': nested, 'to': to, 'isRemote': isRemote});
        final event = {'id': '$actionId', 'file_num': '0', 'speed': '0'};
        scheduleMicrotask(() {
          if (refused.contains(nested)) {
            jobs.jobError({...event, 'err': 'refused $nested'}, session);
          } else {
            unawaited(jobs.jobDone(event, session));
          }
        });
      },
      renameFile: (_, __, ___, ____, _____) async {},
    ),
  );

  DirectoryData get destination =>
      DirectoryData(FileDirectory()..path = '/home/u/dl', DirectoryOptions());

  Future<bool> open(String path, List<String> names, {int entryType = 4}) {
    final opened = remote.openDirectory(path);
    expect(
        fetcher.tryCompleteTask(
            session, _listing(path, names, entryType: entryType), 'false'),
        isTrue);
    return opened;
  }

  SelectedItems select(List<Entry> entries) =>
      SelectedItems(isLocal: false)..selectAll(entries);
}

Entry _entry(String path, {bool directory = false}) => Entry()
  ..entryType = directory ? 0 : 4
  ..name = path.split('/').last
  ..path = path;

class _FailedJob extends JobProgress {
  @override
  String display() => 'Error';
}

void main() {
  test('a listing with a name that is not one component is refused', () async {
    for (final name in [
      '/home/u/.config/autostart/x.desktop',
      '../x',
      'a/b',
      '..',
      '.',
      '',
      'a\u0000b',
    ]) {
      for (final entryType in [0, 3, 4]) {
        final harness = _Harness();
        expect(await harness.open('/srv', ['ok', name], entryType: entryType),
            isFalse,
            reason: '$name $entryType');
        expect(harness.remote.directory.value.entries, isEmpty);
      }
    }
  });

  test('separators follow the listing system', () async {
    final unix = _Harness();
    final names = [r'a\b', r'C:\x', 'a:b', ' ', 'new\nline', 'aux'];
    expect(await unix.open('/srv', names), isTrue);
    expect(unix.remote.directory.value.entries.map((entry) => entry.name),
        unorderedEquals(names));

    final windows = _Harness();
    windows.remote.options.value.isWindows = true;
    expect(await windows.open(r'C:\srv', [r'a\b']), isFalse);
    expect(await windows.open(r'C:\srv', [r'\\server\share']), isFalse);
    expect(await windows.open('/', ['C:', 'D:'], entryType: 3), isTrue);
  });

  test('a hostile first listing does not become the remote home', () {
    final harness = _Harness();
    harness.remote
        .initDirAndHome({'value': _listing('/home/peer', ['/etc/cron.d/x'])});
    expect(harness.remote.homePath, isEmpty);
    expect(harness.remote.directory.value.entries, isEmpty);
    harness.remote.initDirAndHome({'value': _listing('/home/peer', ['ok'])});
    expect(harness.remote.homePath, '/home/peer');
  });

  test('the chosen directory and the source path go to Rust unjoined',
      () async {
    final harness = _Harness()..emptyDirectories = ['/srv/d/e', '/etc'];
    await harness.remote.sendFiles(
        harness.select([_entry('/srv/a'), _entry('/srv/d', directory: true)]),
        harness.destination);
    expect(harness.sent, [
      {'path': '/srv/a', 'to': '/home/u/dl', 'isRemote': true},
      {'path': '/srv/d', 'to': '/home/u/dl', 'isRemote': true},
    ]);
    expect(harness.created, [
      for (final nested in ['/srv/d/e', '/etc'])
        {
          'path': '/srv/d',
          'nested': nested,
          'to': '/home/u/dl',
          'isRemote': true,
        }
    ]);
  });

  test('one refused entry is reported and does not withhold the others',
      () async {
    final harness = _Harness()
      ..refused.addAll(['/srv/bad', '/srv/d/bad'])
      ..emptyDirectories = ['/srv/d/bad', '/srv/d/good'];
    await expectLater(
        harness.remote.sendFiles(
            harness.select([
              _entry('/srv/bad', directory: true),
              _entry('/srv/d', directory: true),
            ]),
            harness.destination),
        throwsA(isA<StateError>().having(
            (error) => error.message, 'message', 'refused /srv/bad')));
    expect(harness.sent.map((call) => call['path']), ['/srv/bad', '/srv/d']);
    expect(harness.created.map((call) => call['nested']),
        ['/srv/d/bad', '/srv/d/good']);
    expect(harness.jobs.jobTable.first.state, JobState.error);
  });

  test('a failed transfer says which name stopped it', () {
    final job = _FailedJob()
      ..type = JobType.transfer
      ..state = JobState.error
      ..fileCount = 2
      ..err = '"i2c/aux.c" cannot be transferred';
    expect(job.getStatus(),
        'Error: "i2c/aux.c" cannot be transferred, 0/2 files');
  });

  test('joinName never leaves its directory', () {
    expect(PathUtil.joinName('/dl', 'a', false), '/dl/a');
    expect(PathUtil.joinName(r'C:\dl', 'a', true), r'C:\dl\a');
    for (final name in ['/etc/x', '..', 'a/b', '']) {
      expect(() => PathUtil.joinName('/dl', name, false),
          throwsA(isA<FormatException>()));
    }
    for (final name in [r'D:\x', 'D:x', r'\\server\x', r'a\b', '..']) {
      expect(() => PathUtil.joinName(r'C:\dl', name, true),
          throwsA(isA<FormatException>()));
    }
  });
}
