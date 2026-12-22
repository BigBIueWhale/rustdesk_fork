import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter_hbb/common.dart' show SessionID;
import 'package:flutter_hbb/models/file_model.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

String _listing(String path) => jsonEncode({
      'id': 0,
      'path': path,
      'entries': [
        {'entry_type': 4, 'name': 'gamma.m', 'size': 20, 'modified_time': 200},
        {'entry_type': 4, 'name': 'alpha.z', 'size': 30, 'modified_time': 100},
        {'entry_type': 4, 'name': 'beta.a', 'size': 10, 'modified_time': 300},
      ],
    });

FileFetcherRequests _localRequests(
        {ReadLocalDirectory? flat, ReadLocalDirectory? empty}) =>
    FileFetcherRequests(
      readDirectory: (_, __, ___) async {},
      readEmptyDirectories: (_, __, ___) async {},
      readDirectoryTree: (_, __, ___, ____, _____) async {},
      readLocalDirectory: flat ?? (_, path, __) async => _listing(path),
      readLocalEmptyDirectories: empty ?? (_, __, ___) async => '[]',
    );

class _LocalCompletionHarness {
  _LocalCompletionHarness(this.empty,
      {this.timeout = const Duration(seconds: 2)});

  final bool empty;
  final Duration timeout;
  final session = const Uuid().v4obj();
  final ownerError = StateError('Local session owner is unavailable');
  final completion = Completer<String>();
  final uncaught = <Object>[];
  var ownerUnavailable = false;
  var ownerReads = 0;
  var dispatches = 0;

  SessionID currentSession() {
    ownerReads++;
    if (ownerUnavailable) throw ownerError;
    return session;
  }

  String value(String path) => empty ? '[]' : _listing(path);

  Future<String> dispatch(SessionID _, String path, bool __) {
    dispatches++;
    return dispatches == 1 ? completion.future : Future.value(value(path));
  }

  late final fetcher = FileFetcher(currentSession,
      maxPending: 1,
      requestTimeout: timeout,
      requests: _localRequests(flat: dispatch, empty: dispatch));

  Future<Object> start() {
    late Future<Object> result;
    runZonedGuarded(() {
      final Future<Object> request = empty
          ? fetcher.readEmptyDirs('/local', true, false)
          : fetcher.fetchDirectory('/local', true, false);
      result = request.then<Object>((value) => value,
          onError: (Object error, StackTrace _) => error);
    }, (Object error, StackTrace _) {
      uncaught.add(error);
    });
    return result;
  }

  Future<void> drain() async {
    fetcher.cancelPending();
    ownerUnavailable = false;
    if (!completion.isCompleted) completion.complete(value('/local'));
    await Future<void>.delayed(Duration.zero);
  }
}

enum _RemoteListing { directory, empty, recursive }

class _MeasuredEntry extends Entry {
  int metadataReads = 0;

  @override
  String get name {
    metadataReads++;
    return super.name;
  }

  @override
  int get size {
    metadataReads++;
    return super.size;
  }

  @override
  int get modifiedTime {
    metadataReads++;
    return super.modifiedTime;
  }
}

Entry _sortEntry(int type, String name, int modified, [int size = 0]) => Entry()
  ..entryType = type
  ..name = name
  ..modifiedTime = modified
  ..size = size;

class _RemoteListingHarness {
  var session = const Uuid().v4obj();
  final dispatches = <SessionID>[];
  final completions = <Completer<void>>[];
  final int capacity;
  final Duration timeout;

  _RemoteListingHarness({this.capacity = 1,
      this.timeout = const Duration(seconds: 2)});

  Future<void> dispatch(SessionID actual) {
    dispatches.add(actual);
    final completion = Completer<void>();
    completions.add(completion);
    return completion.future;
  }

  late final fetcher = FileFetcher(() => session,
      maxPending: capacity,
      requestTimeout: timeout,
      requests: FileFetcherRequests(
        readDirectory: (actual, _, __) => dispatch(actual),
        readEmptyDirectories: (actual, _, __) => dispatch(actual),
        readDirectoryTree: (actual, _, __, ___, ____) => dispatch(actual),
        readLocalDirectory: (_, path, __) async => _listing(path),
        readLocalEmptyDirectories: (_, __, ___) async => '[]',
      ));

  Future<Object> start(_RemoteListing kind, {SessionID? expectedSessionId}) {
    switch (kind) {
      case _RemoteListing.directory:
        return fetcher.fetchDirectory('/remote', false, false,
            expectedSessionId: expectedSessionId);
      case _RemoteListing.empty:
        return fetcher.readEmptyDirs('/remote', false, false,
            expectedSessionId: expectedSessionId);
      case _RemoteListing.recursive:
        return fetcher.fetchDirectoryRecursiveToRemove(7, '/remote', false, false,
            expectedSessionId: expectedSessionId);
    }
  }

  bool reply(_RemoteListing kind, SessionID actual) {
    if (kind == _RemoteListing.empty) {
      return fetcher.tryCompleteEmptyDirsTask(actual,
          jsonEncode({'path': '/remote', 'empty_dirs': []}), 'false');
    }
    final listing = jsonDecode(_listing('/remote'));
    if (kind == _RemoteListing.recursive) listing['id'] = 7;
    return fetcher.tryCompleteTask(actual, jsonEncode(listing), 'false');
  }

  Future<void> drain() async {
    fetcher.cancelPending();
    for (final completion in completions) {
      if (!completion.isCompleted) completion.complete();
    }
    await Future<void>.delayed(Duration.zero);
  }
}

class _ListingHarness {
  var session = const Uuid().v4obj();
  var failDirectoryRequest = false;
  var failVersionQuery = false;
  var nextJobId = 0;
  final sentPaths = <String>[];
  final messages = <String>[];
  final firstSendEntered = Completer<void>();
  Completer<void>? firstSendRelease;
  late final fetcher = FileFetcher(
    () => session,
    requests: FileFetcherRequests(
      readDirectory: (_, __, ___) async {
        if (failDirectoryRequest) throw StateError('directory unavailable');
      },
      readEmptyDirectories: (_, __, ___) async {},
      readDirectoryTree: (_, __, ___, ____, _____) async {},
    ),
  );
  late final controller = FileController(
    isLocal: false,
    getSessionID: () => session,
    getDialogManager: () => null,
    isCurrentSession: (actual) => actual == session,
    getPeerPlatform: () => 'Linux',
    comparePeerVersion: (_) {
      if (failVersionQuery) throw StateError('version unavailable');
      return 1;
    },
    jobController: JobController(
      () => session,
      () => null,
      isCurrentSession: (actual) => actual == session,
      nextJobId: () => ++nextJobId,
    ),
    fileFetcher: fetcher,
    getOtherSideDirectoryData: () =>
        DirectoryData(FileDirectory(), DirectoryOptions()),
    translateText: (text) => text,
    showMessage: messages.add,
    requests: FileControllerRequests(
      sendFiles: (_, __, path, ___, ____, _____, ______, _______) async {
        sentPaths.add(path);
        if (!firstSendEntered.isCompleted) firstSendEntered.complete();
        final release = firstSendRelease;
        if (release != null && sentPaths.length == 1) await release.future;
      },
      removeFile: (_, __, ___, ____, _____) async {},
      removeEmptyDirectories: (_, __, ___, ____) async {},
      createDirectory: (_, __, ___, ____) async {},
      createTransferredDirectory: (_, __, ___, ____, _____, ______) async {},
      renameFile: (_, __, ___, ____, _____) async {},
    ),
  );

  _ListingHarness() {
    controller.directory.value =
        FileDirectory.fromJson(jsonDecode(_listing('/current')))..format(false);
  }

  Iterable<String> get names =>
      controller.directory.value.entries.map((entry) => entry.name);

  void reply(String path, {String without = ''}) {
    final listing = jsonDecode(_listing(path)) as Map<String, dynamic>;
    (listing['entries'] as List).removeWhere((e) => e['name'] == without);
    expect(
        fetcher.tryCompleteTask(session, jsonEncode(listing), 'false'), isTrue);
  }

  Entry selectFirst() {
    final entry = controller.directory.value.entries.first;
    controller.selectedItems.add(entry);
    return entry;
  }

  DirectoryData get destination =>
      DirectoryData(FileDirectory()..path = '/destination', DirectoryOptions());
}

void main() {
  for (final sort in [SortBy.modified, SortBy.size]) {
    test('numeric ${sort.name} sorting has bounded metadata work', () {
      final failures = <String>[];
      for (final count in [256, 2048]) {
        for (final ascending in [false, true]) {
          final entries = List.generate(count, (index) {
            final rank = (index * 577) % count;
            return _MeasuredEntry()
              ..name = 'entry-$index'
              ..path = '/listing/entry-$index'
              ..size = 9007199254740992 + rank
              ..modifiedTime = rank - count ~/ 2;
          });
          final directory = FileDirectory()..entries = [...entries];
          final watch = Stopwatch()..start();
          directory.changeSortStyle(sort, ascending: ascending);
          watch.stop();
          final reads = entries.fold<int>(0, (sum, e) => sum + e.metadataReads);
          if (reads > count * 128) {
            failures.add('work:$count:$ascending:$reads');
          }
          final identities = Set<Entry>.identity()..addAll(directory.entries);
          expect(directory.entries.length, count);
          expect(identities.length, count);
          expect(entries.every(identities.contains), isTrue);
          var ordered = true;
          for (var index = 1; index < count; index++) {
            final previous = directory.entries[index - 1];
            final current = directory.entries[index];
            final order = sort == SortBy.size
                ? previous.size.compareTo(current.size)
                : previous.modifiedTime.compareTo(current.modifiedTime);
            // The first click shows the newest or largest first.
            ordered = ordered && (ascending ? order >= 0 : order <= 0);
          }
          if (!ordered) failures.add('order:$count:$ascending');
          debugPrint('FILE_NUMERIC_SORT sort=${sort.name} count=$count '
              'ascending=$ascending reads=$reads ordered=$ordered '
              'micros=${watch.elapsedMicroseconds}');
          for (var index = 0; index < count; index++) {
            final rank = (index * 577) % count;
            expect(entries[index].path, '/listing/entry-$index');
            expect(entries[index].name, 'entry-$index');
            expect(entries[index].size, 9007199254740992 + rank);
            expect(entries[index].modifiedTime, rank - count ~/ 2);
          }
        }
      }
      expect(failures, isEmpty);
    });
  }

  test('every sort preserves drives directories files and selection', () {
    final failures = <String>[];
    for (final sort in SortBy.values) {
      for (final ascending in [false, true]) {
        final harness = _ListingHarness();
        final entries = [
          _sortEntry(3, 'C:', 1),
          _sortEntry(3, 'D:', 1),
          _sortEntry(1, 'folder', 2),
          _sortEntry(2, 'link', 2),
          _sortEntry(4, 'file.txt', 3, 5),
          _sortEntry(5, 'link.txt', 3, 5),
        ];
        harness.controller.directory.value.entries = [...entries];
        // Drives cannot be selected.
        harness.controller.selectedItems.add(entries.last);
        harness.controller.changeSortStyle(sort, ascending: ascending);
        final result = harness.controller.directory.value.entries;
        debugPrint('FILE_SORT_ENTRIES sort=${sort.name} ascending=$ascending '
            'before=${entries.length} after=${result.length}');
        final identities = Set<Entry>.identity()..addAll(result);
        if (result.length != entries.length ||
            identities.length != entries.length ||
            !entries.every(identities.contains)) {
          failures.add('${sort.name}:$ascending');
        }
        expect(harness.controller.selectedItems.items, [entries.last]);
        if (sort != SortBy.modified && result.length == entries.length) {
          expect(result.take(4).every((e) => e.isDirectory || e.isDrive), isTrue);
          expect(result.skip(4).every((e) => e.isFile), isTrue);
        }
      }
    }
    expect(failures, isEmpty);
  });

  final descending = {
    SortBy.name: ['gamma.m', 'beta.a', 'alpha.z'],
    SortBy.type: ['alpha.z', 'gamma.m', 'beta.a'],
    SortBy.modified: ['alpha.z', 'gamma.m', 'beta.a'],
    SortBy.size: ['beta.a', 'gamma.m', 'alpha.z'],
  };

  for (final sort in descending.keys) {
    test('refresh retains descending ${sort.name} order', () async {
      final harness = _ListingHarness();
      addTearDown(harness.fetcher.cancelPending);
      harness.controller.changeSortStyle(sort, ascending: false);
      expect(harness.names, descending[sort]);

      final refresh = harness.controller.refresh();
      harness.reply('/current');
      expect(await refresh, isTrue);

      expect(harness.names, descending[sort]);
      expect(harness.controller.sortBy.value, sort);
      expect(harness.controller.sortAscending, isFalse);
    });
  }

  test('refresh retains ascending name order', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    harness.controller.changeSortStyle(SortBy.name);

    final refresh = harness.controller.refresh();
    harness.reply('/current');
    expect(await refresh, isTrue);

    expect(harness.names, ['alpha.z', 'beta.a', 'gamma.m']);
    expect(harness.controller.sortAscending, isTrue);
  });

  test('folder navigation retains the selected sort direction', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    harness.controller.changeSortStyle(SortBy.name, ascending: false);

    final navigation = harness.controller.openDirectory('/next');
    harness.reply('/next');
    expect(await navigation, isTrue);

    expect(harness.controller.directory.value.path, '/next');
    expect(harness.names, descending[SortBy.name]);
  });

  test('pending listing uses the latest selected sort and direction', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    final refresh = harness.controller.refresh();
    harness.controller.changeSortStyle(SortBy.type, ascending: false);

    harness.reply('/current');
    expect(await refresh, isTrue);

    expect(harness.names, descending[SortBy.type]);
    expect(harness.controller.sortBy.value, SortBy.type);
    expect(harness.controller.sortAscending, isFalse);
  });

  test('retired listing cannot replace the current directory', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    final original = harness.controller.directory.value;
    final retiredSession = harness.session;
    final refresh = harness.controller.refresh();
    harness.session = const Uuid().v4obj();

    expect(
        harness.fetcher
            .tryCompleteTask(retiredSession, _listing('/current'), 'false'),
        isTrue);
    expect(await refresh, isFalse);

    expect(harness.controller.directory.value, same(original));
  });

  test('initial home listing retains the selected sort direction', () {
    final harness = _ListingHarness();
    harness.controller.changeSortStyle(SortBy.name, ascending: false);

    harness.controller.initDirAndHome({'value': _listing('/home')});

    expect(harness.controller.options.value.home, '/home');
    expect(harness.controller.directory.value.path, '/home');
    expect(harness.names, descending[SortBy.name]);
  });

  test('refresh keeps the selection of what is still there', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    final controller = harness.controller;
    controller.selectedItems.selectAll(controller.directory.value.entries);

    final refresh = controller.refresh();
    harness.reply('/current', without: 'beta.a');
    expect(await refresh, isTrue);

    final selected = controller.selectedItems.items;
    expect(selected.map((entry) => entry.name), ['alpha.z', 'gamma.m']);
    expect(selected.every(controller.directory.value.entries.contains), isTrue);
  });

  test('only the folder that was opened last appears', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    final controller = harness.controller;
    final slow = controller.openDirectory('/slow');
    final fast = controller.openDirectory('/fast');
    harness.reply('/fast');
    expect(await fast, isTrue);
    harness.reply('/slow');
    expect(await slow, isFalse);
    expect(controller.directory.value.path, '/fast');

    // A folder can be asked for again while its first answer is on its way.
    unawaited(controller.openDirectory('/slow'));
    unawaited(controller.openDirectory('/fast'));
    final again = controller.openDirectory('/slow');
    harness.reply('/slow');
    expect(await again, isTrue);
    expect(controller.directory.value.path, '/slow');
  });

  test('a copy that ends while a folder opens refreshes that folder', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    final controller = harness.controller;
    final opening = controller.openDirectory('/next');
    final refresh = controller.refresh(quiet: true);
    harness.reply('/next', without: 'beta.a');
    expect(await opening, isTrue);
    expect(await refresh, isTrue);
    expect(harness.names, hasLength(2));
    harness.reply('/next');
    await Future<void>.delayed(Duration.zero);
    expect(controller.directory.value.path, '/next');
    expect(harness.names, hasLength(3));
  });

  test('a folder that cannot be read says so at once', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    final controller = harness.controller;
    bool refuse(String path) =>
        harness.fetcher.tryFailDirectory(harness.session, path, 'no permission');
    final opening = controller.openDirectory('/root');
    expect(refuse('/other'), isFalse);
    expect(refuse('/root'), isTrue);
    expect(await opening, isFalse);
    expect(harness.messages, ['Error: no permission']);
    expect(controller.directory.value.path, '/current');

    // Nobody has asked for this one.
    final refresh = controller.refresh(quiet: true);
    expect(refuse('/current'), isTrue);
    expect(await refresh, isFalse);
    expect(harness.messages, hasLength(1));
  });

  test('navigation retires the preceding directory selection', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    harness.selectFirst();

    final navigation = harness.controller.openDirectory('/next');
    harness.reply('/next');
    expect(await navigation, isTrue);

    expect(harness.controller.directory.value.path, '/next');
    expect(harness.controller.selectedItems.items, isEmpty);
  });

  test('initial home listing retires the preceding selection', () {
    final harness = _ListingHarness();
    harness.selectFirst();

    harness.controller.initDirAndHome({'value': _listing('/home')});

    expect(harness.controller.directory.value.path, '/home');
    expect(harness.controller.selectedItems.items, isEmpty);
  });

  test('failed navigation retains the displayed directory and selection',
      () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    final original = harness.controller.directory.value;
    final selected = harness.selectFirst();
    harness.failDirectoryRequest = true;

    expect(await harness.controller.openDirectory('/unavailable'), isFalse);

    expect(harness.controller.directory.value, same(original));
    expect(harness.controller.selectedItems.items, [selected]);
  });

  test('sorting a displayed directory retains its selection', () {
    final harness = _ListingHarness();
    final selected = harness.selectFirst();

    harness.controller.changeSortStyle(SortBy.name, ascending: false);

    expect(harness.controller.selectedItems.items, [selected]);
    expect(harness.controller.directory.value.entries, contains(selected));
  });

  test('retired listing preserves the replacement selection', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    final retiredSession = harness.session;
    final refresh = harness.controller.refresh();
    harness.session = const Uuid().v4obj();
    harness.controller.resetForSession();
    final replacement =
        FileDirectory.fromJson(jsonDecode(_listing('/replacement')));
    harness.controller.directory.value = replacement;
    final selected = harness.selectFirst();

    expect(
        harness.fetcher
            .tryCompleteTask(retiredSession, _listing('/current'), 'false'),
        isTrue);
    expect(await refresh, isFalse);

    expect(harness.controller.directory.value, same(replacement));
    expect(harness.controller.selectedItems.items, [selected]);
  });

  test('what a refresh no longer lists is not sent', () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    final selected = harness.selectFirst();

    final refresh = harness.controller.refresh();
    harness.reply('/current', without: selected.name);
    expect(await refresh, isTrue);
    await harness.controller
        .sendFiles(harness.controller.selectedItems, harness.destination);

    expect(harness.sentPaths, isEmpty);
    expect(harness.controller.jobController.jobTable, isEmpty);
  });

  test('current directory selection still dispatches a transfer', () async {
    final harness = _ListingHarness();
    harness.selectFirst();

    await harness.controller
        .sendFiles(harness.controller.selectedItems, harness.destination);

    expect(harness.sentPaths, ['/current/gamma.m']);
    expect(harness.controller.jobController.jobTable, hasLength(1));
  });

  test('published listing does not cancel an admitted transfer snapshot',
      () async {
    final harness = _ListingHarness();
    addTearDown(harness.fetcher.cancelPending);
    harness.controller.selectedItems
      ..add(harness.controller.directory.value.entries[0])
      ..add(harness.controller.directory.value.entries[1]);
    final release = Completer<void>();
    harness.firstSendRelease = release;
    final send = harness.controller
        .sendFiles(harness.controller.selectedItems, harness.destination);
    await harness.firstSendEntered.future;

    try {
      final refresh = harness.controller.refresh();
      harness.reply('/current');
      expect(await refresh, isTrue);
      expect(harness.sentPaths, ['/current/gamma.m']);

      release.complete();
      await send;

      expect(harness.sentPaths, ['/current/gamma.m', '/current/alpha.z']);
    } finally {
      if (!release.isCompleted) release.complete();
      await send;
    }
  });

  test('peer compatibility failure prevents transfer dispatch', () async {
    final harness = _ListingHarness();
    harness.selectFirst();
    harness.failVersionQuery = true;

    await expectLater(
        harness.controller
            .sendFiles(harness.controller.selectedItems, harness.destination),
        throwsA(isA<StateError>()));

    expect(harness.sentPaths, isEmpty);
    expect(harness.controller.jobController.jobTable, isEmpty);
    expect(harness.controller.selectedItems.items, hasLength(1));
  });

  test('local listing methods share capacity before native dispatch', () async {
    final session = const Uuid().v4obj();
    final flat = Completer<String>();
    final empty = Completer<String>();
    var dispatches = 0;
    final fetcher = FileFetcher(() => session,
        maxPending: 2,
        requests: _localRequests(flat: (actual, path, hidden) {
          expect(actual, session);
          expect(path, '/flat');
          expect(hidden, isTrue);
          dispatches++;
          return flat.future;
        }, empty: (actual, path, hidden) {
          expect(actual, session);
          expect(path, '/empty');
          expect(hidden, isFalse);
          dispatches++;
          return empty.future;
        }));
    final first = fetcher.fetchDirectory('/flat', true, true);
    final second = fetcher.readEmptyDirs('/empty', true, false);
    try {
      await expectLater(fetcher.fetchDirectory('/flat', true, true)
              .timeout(const Duration(milliseconds: 500)),
          throwsA(isA<StateError>()));
      await expectLater(fetcher.readEmptyDirs('/empty', true, false)
              .timeout(const Duration(milliseconds: 500)),
          throwsA(isA<StateError>()));
      await expectLater(fetcher.fetchDirectory('/remote', false, false),
          throwsA(isA<StateError>()));
      expect(dispatches, 2);
    } finally {
      flat.complete(_listing('/flat'));
      empty.complete('[]');
      expect((await first).path, '/flat');
      expect(await second, isEmpty);
      fetcher.cancelPending();
    }
  });

  test('remote listing owner also bounds local listing admission', () async {
    final session = const Uuid().v4obj();
    var localDispatches = 0;
    final fetcher = FileFetcher(() => session,
        maxPending: 1,
        requests: _localRequests(flat: (_, path, __) async {
          localDispatches++;
          return _listing(path);
        }, empty: (_, __, ___) async {
          localDispatches++;
          return '[]';
        }));
    final remote = fetcher.fetchDirectory('/remote', false, false);
    try {
      await expectLater(fetcher.fetchDirectory('/local', true, false),
          throwsA(isA<StateError>()));
      await expectLater(fetcher.readEmptyDirs('/local', true, false),
          throwsA(isA<StateError>()));
      expect(localDispatches, 0);
    } finally {
      expect(fetcher.tryCompleteTask(session, _listing('/remote'), 'false'),
          isTrue);
      await remote;
    }
    expect((await fetcher.fetchDirectory('/local', true, false)).path, '/local');
    expect(await fetcher.readEmptyDirs('/local', true, false), isEmpty);
    expect(localDispatches, 2);
  });

  test('cancelled local request retains capacity until native completion',
      () async {
    var session = const Uuid().v4obj();
    final native = Completer<String>();
    var dispatches = 0;
    final fetcher = FileFetcher(() => session,
        maxPending: 1,
        requests: _localRequests(flat: (_, path, __) {
          dispatches++;
          return dispatches == 1 ? native.future : Future.value(_listing(path));
        }));
    final result = fetcher.fetchDirectory('/old', true, false);
    final cancelled = expectLater(
        result.timeout(const Duration(milliseconds: 500)),
        throwsA(isA<StateError>()));
    try {
      fetcher.cancelPending();
      await cancelled;
      session = const Uuid().v4obj();
      fetcher.cancelPending();
      await expectLater(fetcher.fetchDirectory('/new', true, false),
          throwsA(isA<StateError>()));
      await expectLater(fetcher.fetchDirectory('/remote', false, false),
          throwsA(isA<StateError>()));
      expect(dispatches, 1);
    } finally {
      native.complete(_listing('/old'));
      await Future<void>.delayed(Duration.zero);
    }
    expect((await fetcher.fetchDirectory('/new', true, false)).path, '/new');
    expect(dispatches, 2);
  });

  test('timed out local request retains capacity through late native error',
      () async {
    final session = const Uuid().v4obj();
    final native = Completer<String>();
    var dispatches = 0;
    final fetcher = FileFetcher(() => session,
        maxPending: 1,
        requestTimeout: const Duration(milliseconds: 20),
        requests: _localRequests(empty: (_, __, ___) {
          dispatches++;
          return dispatches == 1 ? native.future : Future.value('[]');
        }));
    final result = fetcher.readEmptyDirs('/slow', true, false);
    final observed = result.then<Object>((_) => 'unexpected success',
        onError: (Object error) => error);
    try {
      expect(await observed.timeout(const Duration(milliseconds: 500)),
          isA<TimeoutException>());
      await expectLater(fetcher.readEmptyDirs('/retry', true, false),
          throwsA(isA<StateError>()));
      expect(dispatches, 1);
    } finally {
      native.completeError(const FfiException('RESULT_ERROR', 'late native error'));
      await Future<void>.delayed(Duration.zero);
    }
    expect(await fetcher.readEmptyDirs('/retry', true, false), isEmpty);
    expect(dispatches, 2);
  });

  test('local error and malformed JSON release exact capacity slots', () async {
    final session = const Uuid().v4obj();
    final immediate = StateError('synchronous dispatch failure');
    const native = FfiException('RESULT_ERROR', 'Permission denied (os error 13)');
    var mode = 0;
    Future<String> request(_, String path, __) {
      if (mode == 0) throw immediate;
      if (mode == 1) return Future.error(native);
      if (mode == 2) return Future.value('invalid JSON');
      return Future.value(_listing(path));
    }

    final fetcher = FileFetcher(() => session,
        maxPending: 1, requests: _localRequests(flat: request));
    await expectLater(fetcher.fetchDirectory('/failure', true, false),
        throwsA(same(immediate)));
    mode = 1;
    await expectLater(fetcher.fetchDirectory('/failure', true, false),
        throwsA(same(native)));
    mode = 2;
    await expectLater(fetcher.fetchDirectory('/failure', true, false),
        throwsA(isA<FormatException>()));
    mode = 3;
    expect((await fetcher.fetchDirectory('/valid', true, false)).path, '/valid');
    expect(await fetcher.readEmptyDirs('/valid', true, false), isEmpty);
  });

  test('retired local session refuses dispatch and late native success', () async {
    var session = const Uuid().v4obj();
    final retiredSession = session;
    final native = Completer<String>();
    var dispatches = 0;
    final fetcher = FileFetcher(() => session,
        maxPending: 1,
        requests: _localRequests(flat: (_, path, __) {
          dispatches++;
          return dispatches == 1 ? native.future : Future.value(_listing(path));
        }));
    final result = fetcher.fetchDirectory('/old', true, false);
    final retired = expectLater(result, throwsA(isA<StateError>()));
    session = const Uuid().v4obj();
    try {
      await expectLater(
          fetcher.readEmptyDirs('/stale', true, false,
              expectedSessionId: retiredSession),
          throwsA(isA<StateError>()));
      expect(dispatches, 1);
    } finally {
      native.complete(_listing('/old'));
      await retired;
    }
    expect((await fetcher.fetchDirectory('/new', true, false)).path, '/new');
    expect(dispatches, 2);
  });

  test('cancelled remote dispatches retain shared capacity until settlement',
      () async {
    for (final kind in _RemoteListing.values) {
      final harness = _RemoteListingHarness();
      addTearDown(harness.drain);
      final cancelled = expectLater(harness.start(kind), throwsA(isA<StateError>()));
      harness.fetcher.cancelPending();
      await cancelled;
      harness.session = const Uuid().v4obj();
      harness.fetcher.cancelPending();
      await expectLater(harness.start(kind), throwsA(isA<StateError>()));
      await expectLater(harness.fetcher.fetchDirectory('/local', true, false),
          throwsA(isA<StateError>()));
      expect(harness.dispatches, hasLength(1));
      await harness.drain();
      expect((await harness.fetcher.fetchDirectory('/local', true, false)).path,
          '/local');
      final replacement = harness.start(kind);
      harness.completions.last.complete();
      expect(harness.reply(kind, harness.session), isTrue);
      await replacement;
    }
  });

  test('late remote dispatch errors release only their retired owner', () async {
    for (final kind in _RemoteListing.values) {
      final harness = _RemoteListingHarness(capacity: 2);
      addTearDown(harness.drain);
      final retiredSession = harness.session;
      final cancelled = expectLater(harness.start(kind), throwsA(isA<StateError>()));
      harness.fetcher.cancelPending();
      await cancelled;
      harness.session = const Uuid().v4obj();
      final replacement = harness.start(kind);
      try {
        await expectLater(harness.fetcher.fetchDirectory('/local', true, false),
            throwsA(isA<StateError>()));
        expect(harness.reply(kind, retiredSession), isFalse);
        harness.completions.first.completeError(
            const FfiException('RESULT_ERROR', 'retired dispatch failure'));
        await Future<void>.delayed(Duration.zero);
        expect((await harness.fetcher.fetchDirectory('/local', true, false)).path,
            '/local');
        expect(harness.reply(kind, harness.session), isTrue);
        harness.completions.last.complete();
      } finally {
        await harness.drain();
        await replacement;
      }
    }
  });

  test('stale remote sessions refuse every dispatch family', () async {
    for (final kind in _RemoteListing.values) {
      final harness = _RemoteListingHarness();
      addTearDown(harness.drain);
      final retiredSession = harness.session;
      harness.session = const Uuid().v4obj();
      await expectLater(harness.start(kind, expectedSessionId: retiredSession),
          throwsA(isA<StateError>()));
      expect(harness.dispatches, isEmpty);
      final current = harness.start(kind);
      harness.completions.single.complete();
      expect(harness.reply(kind, harness.session), isTrue);
      await current;
    }
  });

  test('timed out remote dispatches stay bounded across cancellation', () async {
    for (final kind in _RemoteListing.values) {
      final harness = _RemoteListingHarness(
          timeout: const Duration(milliseconds: 20));
      addTearDown(harness.drain);
      await expectLater(harness.start(kind), throwsA(isA<TimeoutException>()));
      harness.fetcher.cancelPending();
      harness.session = const Uuid().v4obj();
      await expectLater(harness.fetcher.readEmptyDirs('/local', true, false),
          throwsA(isA<StateError>()));
      expect(harness.dispatches, hasLength(1));
      harness.completions.single.completeError(
          const FfiException('RESULT_ERROR', 'late timed-out dispatch failure'));
      await Future<void>.delayed(Duration.zero);
      expect(await harness.fetcher.readEmptyDirs('/local', true, false), isEmpty);
    }
  });

  test('early remote responses retain cancelled dispatch capacity', () async {
    for (final kind in _RemoteListing.values) {
      final harness = _RemoteListingHarness();
      addTearDown(harness.drain);
      final result = harness.start(kind);
      expect(harness.reply(kind, harness.session), isTrue);
      await result;
      harness.fetcher.cancelPending();
      await expectLater(harness.fetcher.fetchDirectory('/local', true, false),
          throwsA(isA<StateError>()));
      await harness.drain();
      expect((await harness.fetcher.fetchDirectory('/local', true, false)).path,
          '/local');
    }
  });

  test('synchronous listing completions cannot resurrect capacity owners',
      () async {
    final session = const Uuid().v4obj();
    final fetcher = FileFetcher(() => session,
        maxPending: 1,
        requests: _localRequests(
            flat: (_, path, __) => SynchronousFuture(_listing(path)),
            empty: (_, __, ___) => SynchronousFuture('[]')));
    addTearDown(fetcher.cancelPending);
    for (var i = 0; i < 3; i++) {
      expect((await fetcher.fetchDirectory('/local', true, false)).path, '/local');
      expect(await fetcher.readEmptyDirs('/local', true, false), isEmpty);
    }
  });

  test('retired local listing completions never consult their session owner',
      () async {
    for (final empty in [false, true]) {
      final harness = _LocalCompletionHarness(empty);
      addTearDown(harness.drain);
      final result = harness.start();
      harness.fetcher.cancelPending();
      expect(await result, isA<StateError>());
      harness.ownerUnavailable = true;
      final reads = harness.ownerReads;
      harness.completion.complete(harness.value('/local'));
      await Future<void>.delayed(Duration.zero);
      expect(harness.ownerReads, reads);
      expect(harness.uncaught, isEmpty);
      harness.ownerUnavailable = false;
      final replacement = await harness.start();
      expect(empty ? replacement : (replacement as FileDirectory).path,
          empty ? isEmpty : '/local');
      expect(harness.dispatches, 2);
    }
  });

  test('timed-out local listing completions never consult their session owner',
      () async {
    for (final empty in [false, true]) {
      final harness = _LocalCompletionHarness(empty,
          timeout: const Duration(milliseconds: 20));
      addTearDown(harness.drain);
      final result = harness.start();
      expect(await result, isA<TimeoutException>());
      harness.ownerUnavailable = true;
      final reads = harness.ownerReads;
      harness.completion.complete(harness.value('/local'));
      await Future<void>.delayed(Duration.zero);
      expect(harness.ownerReads, reads);
      expect(harness.uncaught, isEmpty);
      harness.ownerUnavailable = false;
      final replacement = await harness.start();
      expect(empty ? replacement : (replacement as FileDirectory).path,
          empty ? isEmpty : '/local');
      expect(harness.dispatches, 2);
    }
  });

  test('local listing owner lookup failures reach the caller and release capacity',
      () async {
    for (final empty in [false, true]) {
      final harness = _LocalCompletionHarness(empty,
          timeout: const Duration(milliseconds: 20));
      addTearDown(harness.drain);
      final result = harness.start();
      harness.ownerUnavailable = true;
      harness.completion.complete(harness.value('/local'));
      expect(await result, same(harness.ownerError));
      expect(harness.uncaught, isEmpty);
      harness.ownerUnavailable = false;
      final replacement = await harness.start();
      expect(empty ? replacement : (replacement as FileDirectory).path,
          empty ? isEmpty : '/local');
      expect(harness.dispatches, 2);
    }
  });

  test('new remote listing owners share retained dispatch admission', () async {
    final owners = <_RemoteListingHarness>[];
    final results = <Future<Object>>[];
    Future<Object> start(_RemoteListing kind,
        {Duration timeout = const Duration(seconds: 2)}) {
      final owner = _RemoteListingHarness(timeout: timeout);
      owners.add(owner);
      final result = owner.start(kind).then<Object>((value) => value,
          onError: (Object error, StackTrace _) => error);
      results.add(result);
      return result;
    }
    addTearDown(() async {
      await Future.wait(owners.map((owner) => owner.drain()));
      await Future.wait(results);
    });
    for (var i = 0; i < 64; i++) {
      final result = start(_RemoteListing.values[i % 3]);
      owners.last.fetcher.cancelPending();
      expect(await result, isA<StateError>());
    }
    final capacity = isA<StateError>().having(
        (error) => error.message, 'message', 'File request capacity exhausted');
    expect(await start(_RemoteListing.directory,
        timeout: const Duration(milliseconds: 20)), capacity);
    expect(owners.last.dispatches, isEmpty);
    owners.first.completions.single.completeError(StateError('retired dispatch'));
    await Future<void>.delayed(Duration.zero);
    final current = start(_RemoteListing.recursive);
    final currentOwner = owners.last;
    expect(currentOwner.reply(_RemoteListing.recursive, currentOwner.session),
        isTrue);
    owners.first.fetcher.cancelPending();
    expect(await start(_RemoteListing.empty,
        timeout: const Duration(milliseconds: 20)), capacity);
    expect(owners.last.dispatches, isEmpty);
    currentOwner.completions.single.complete();
    expect((await current as FileDirectory).id, 7);
  });

  test('new local listing owners share retained dispatch admission', () async {
    final owners = <FileFetcher>[];
    final completions = <Completer<String>>[];
    final values = <String>[];
    final results = <Future<Object>>[];
    var dispatches = 0;
    Future<Object> start(bool empty,
        {Duration timeout = const Duration(seconds: 2)}) {
      final session = const Uuid().v4obj();
      final completion = Completer<String>();
      completions.add(completion);
      values.add(empty ? '[]' : _listing('/local'));
      Future<String> dispatch(SessionID _, String __, bool ___) {
        dispatches++;
        return completion.future;
      }
      final owner = FileFetcher(() => session,
          maxPending: 1,
          requestTimeout: timeout,
          requests: _localRequests(flat: dispatch, empty: dispatch));
      owners.add(owner);
      final Future<Object> request = empty
          ? owner.readEmptyDirs('/local', true, false)
          : owner.fetchDirectory('/local', true, false);
      final result = request.then<Object>((value) => value,
          onError: (Object error, StackTrace _) => error);
      results.add(result);
      return result;
    }
    addTearDown(() async {
      for (final owner in owners) {
        owner.cancelPending();
      }
      for (var i = 0; i < completions.length; i++) {
        if (!completions[i].isCompleted) completions[i].complete(values[i]);
      }
      await Future.wait(results);
      await Future<void>.delayed(Duration.zero);
    });
    for (var i = 0; i < 64; i++) {
      final result = start(i.isOdd);
      owners.last.cancelPending();
      expect(await result, isA<StateError>());
    }
    final capacity = isA<StateError>().having(
        (error) => error.message, 'message', 'File request capacity exhausted');
    expect(await start(false, timeout: const Duration(milliseconds: 20)), capacity);
    expect(dispatches, 64);
    completions.first.completeError(StateError('retired native listing'));
    await Future<void>.delayed(Duration.zero);
    final current = start(false);
    final currentCompletion = completions.last;
    owners.first.cancelPending();
    expect(await start(true, timeout: const Duration(milliseconds: 20)), capacity);
    expect(dispatches, 65);
    currentCompletion.complete(_listing('/local'));
    expect((await current as FileDirectory).path, '/local');
  });
}
