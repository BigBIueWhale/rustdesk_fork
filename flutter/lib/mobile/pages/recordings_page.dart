import 'package:flutter/material.dart';

import '../../common.dart';
import '../../models/platform_model.dart';

class _Recording {
  _Recording(Map<Object?, Object?> value)
      : name = value['name'] as String,
        size = value['size'] as int,
        time = DateTime.fromMillisecondsSinceEpoch(value['time'] as int),
        isOpen = value['open'] as bool;

  final String name;
  final int size;
  final DateTime time;

  /// Whether a recorder may still write to it.
  final bool isOpen;
}

/// The recordings of a phone. They lie where no other app can read them, so this is the only way to
/// them on the phone itself: save a copy elsewhere, or delete one.
class RecordingsPage extends StatefulWidget {
  const RecordingsPage({super.key});

  @override
  State<RecordingsPage> createState() => _RecordingsPageState();
}

class _RecordingsPageState extends State<RecordingsPage> {
  List<_Recording>? _recordings;
  bool _failed = false;

  /// The recording that is being copied. Android shows one dialog at a time.
  String? _copying;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    List<_Recording>? recordings;
    try {
      final values = await platformFFI.invokeMethod('recordings') as List;
      recordings = [for (final value in values) _Recording(value as Map)];
    } catch (error) {
      debugPrint('Failed to list the recordings: $error');
    }
    if (!mounted) return;
    setState(() {
      _recordings = recordings;
      _failed = recordings == null;
    });
  }

  Future<void> _saveCopy(_Recording recording) async {
    setState(() => _copying = recording.name);
    String? outcome;
    try {
      outcome = await platformFFI.invokeMethod(
          'save_recording_copy', recording.name) as String?;
    } catch (error) {
      debugPrint('Failed to save a copy of a recording: $error');
    }
    if (outcome != 'CANCELLED') {
      showToast(translate(switch (outcome) {
        'SAVED' => 'The copy was saved.',
        'LEFTOVER' =>
          'The copy was not saved. Delete the incomplete file that is left.',
        _ => 'The copy was not saved.',
      }));
    }
    if (!mounted) return;
    setState(() => _copying = null);
    await _load();
  }

  Future<void> _delete(_Recording recording) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(translate('Delete this recording?')),
        content: Text(recording.name),
        actions: [
          TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: Text(translate('Cancel'))),
          TextButton(
              onPressed: () => Navigator.pop(context, true),
              child: Text(translate('Delete'))),
        ],
      ),
    );
    if (confirmed != true) return;
    var deleted = false;
    try {
      deleted = await platformFFI.invokeMethod(
              'delete_recording', recording.name) ==
          true;
    } catch (error) {
      debugPrint('Failed to delete a recording: $error');
    }
    if (!deleted) showToast(translate('The recording was not deleted.'));
    if (mounted) await _load();
  }

  Widget _tile(_Recording recording) {
    final time = MaterialLocalizations.of(context);
    final idle = _copying == null && !recording.isOpen;
    return ListTile(
      title: Text(recording.name, maxLines: 2, overflow: TextOverflow.ellipsis),
      subtitle: Text(recording.isOpen
          ? translate('Still recording')
          : '${time.formatShortDate(recording.time)}, '
              '${time.formatTimeOfDay(TimeOfDay.fromDateTime(recording.time))}, '
              '${readableFileSize(recording.size.toDouble())}'),
      trailing: _copying == recording.name
          ? const SizedBox.square(
              dimension: 24, child: CircularProgressIndicator(strokeWidth: 2))
          : Row(mainAxisSize: MainAxisSize.min, children: [
              IconButton(
                  icon: const Icon(Icons.save_alt),
                  tooltip: translate('Save a copy'),
                  onPressed: idle ? () => _saveCopy(recording) : null),
              IconButton(
                  icon: const Icon(Icons.delete_outline),
                  tooltip: translate('Delete'),
                  onPressed: idle ? () => _delete(recording) : null),
            ]),
    );
  }

  @override
  Widget build(BuildContext context) {
    final recordings = _recordings;
    return Scaffold(
      appBar: AppBar(title: Text(translate('Recordings'))),
      body: ListView(children: [
        Padding(
          padding: const EdgeInsets.all(16),
          child: Text(translate(
              'No other app can read these recordings. Android deletes them together with RustDesk, so save a copy of what you want to keep. Recordings from older versions are in the folder RustDesk/ScreenRecord of the shared storage, where other apps can read them.')),
        ),
        if (_failed)
          ListTile(title: Text(translate('The recordings cannot be listed.')))
        else if (recordings == null)
          const Center(child: CircularProgressIndicator())
        else if (recordings.isEmpty)
          ListTile(title: Text(translate('No recordings')))
        else
          for (final recording in recordings) _tile(recording),
      ]),
    );
  }
}
