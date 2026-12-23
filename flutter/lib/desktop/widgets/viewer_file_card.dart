import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/models/platform_model.dart';

/// What the viewer in a single file keeps, or an empty text in the installed program.
String viewerFileState() => bind.mainGetCommonSync(key: 'viewer-file');

/// On the start page: the settings beside the file are in use. Somebody else may have put them there, for example in a
/// folder for downloads, and then this user's computers would stay there.
class ViewerFileNotice extends StatefulWidget {
  final String Function() state;
  final Future<void> Function() onLeave;
  final String Function(String) translateText;

  const ViewerFileNotice(
      {Key? key,
      this.state = viewerFileState,
      this.onLeave = _leave,
      this.translateText = translate})
      : super(key: key);

  static Future<void> _leave() =>
      bind.mainSetCommon(key: 'viewer-file-keeps-settings', value: 'not now');

  @override
  State<ViewerFileNotice> createState() => _ViewerFileNoticeState();
}

class _ViewerFileNoticeState extends State<ViewerFileNotice> {
  @override
  Widget build(BuildContext context) {
    if (widget.state() != 'beside') return const Offstage();
    final style = Theme.of(context).textTheme.bodySmall;
    return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
      const SizedBox(height: 12),
      Text(
          widget.translateText(
              'The computers that you connect to are kept in the folder beside this file.'),
          style: style),
      TextButton(
          onPressed: () async {
            await widget.onLeave();
            if (mounted) setState(() {});
          },
          child: Text(widget.translateText('Keep nothing this time'))),
    ]);
  }
}

/// Says what the viewer in a single file leaves on this computer, and lets the user keep his settings beside the file.
class ViewerFileSettings extends StatefulWidget {
  final String Function() state;
  final Future<void> Function(bool keep) onKeep;
  final String Function(String) translateText;

  const ViewerFileSettings(
      {Key? key,
      this.state = viewerFileState,
      this.onKeep = _keep,
      this.translateText = translate})
      : super(key: key);

  static Future<void> _keep(bool keep) => bind.mainSetCommon(
      key: 'viewer-file-keeps-settings', value: keep ? 'Y' : 'N');

  @override
  State<ViewerFileSettings> createState() => _ViewerFileSettingsState();
}

class _ViewerFileSettingsState extends State<ViewerFileSettings> {
  bool _working = false;
  bool _asksToDelete = false;

  Future<void> _set(bool keep) async {
    setState(() => _working = true);
    await widget.onKeep(keep);
    if (mounted) {
      setState(() {
        _working = false;
        _asksToDelete = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final state = widget.state();
    final translate = widget.translateText;
    final isKept = state == 'beside';
    final text = {
          'beside':
              'Your computers and settings are in the folder "RustDesk Viewer settings" beside this file. Passwords are never kept there.',
          'of-another-copy':
              'Another window of this viewer uses the settings beside this file. This one changes nothing there.',
          'only-read':
              'This viewer runs as administrator. It has read the settings beside this file, but changes nothing there.',
          'failed':
              'The folder beside this file cannot be written. Your changes are lost when you close the viewer.',
        }[state] ??
        'Nothing stays on this computer: no addresses, no passwords, no settings. When you close the viewer, all of it is forgotten.';
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(translate(text)),
        const SizedBox(height: 8),
        if (_asksToDelete) Text(translate('Delete the folder with your computers and settings?')),
        Wrap(spacing: 8, children: [
          if (state == 'nothing' || state == 'failed')
            ElevatedButton(
                onPressed: _working ? null : () => _set(true),
                child: Text(translate('Keep settings beside this file'))),
          if (isKept && !_asksToDelete)
            OutlinedButton(
                onPressed: () => setState(() => _asksToDelete = true),
                child: Text(translate('Delete'))),
          if (_asksToDelete) ...[
            OutlinedButton(
                onPressed: () => setState(() => _asksToDelete = false),
                child: Text(translate('Cancel'))),
            ElevatedButton(
                onPressed: _working ? null : () => _set(false),
                child: Text(translate('Delete'))),
          ],
        ]),
      ],
    );
  }
}
