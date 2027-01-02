import 'package:flutter/material.dart';

import '../api/agent_meta.dart';
import '../api/api_error.dart';
import '../api/device_line.dart';
import '../api/models.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../time.dart';
import '../ui/tokens.dart';
import 'message_link.dart';

/// 꺼진 기기를 기다리는 줄과 그 기기들. 기기 이름은 에이전트의 주인에게만 서버가 준다(`GET /device-lines/{글}`, 남에게는 403) —
/// 이 화면은 그 답이 있을 때만 이름과 버튼을 그린다.

/// 얼마나 기다렸나 — 「2시간째」.
String deviceWaitSpan(DateTime since, DateTime now, Strings t) {
  final d = now.difference(since);
  final (text, n) = d < const Duration(hours: 1)
      ? (t.deviceWaitMinutes, d.inMinutes < 1 ? 1 : d.inMinutes)
      : d < const Duration(hours: 48)
          ? (t.deviceWaitHours, d.inHours)
          : (t.deviceWaitDays, d.inDays);
  return text.replaceFirst('{n}', '$n');
}

/// 시작하지 않은 까닭. 모르는 코드는 일반 문구다.
String deviceWhyText(Object? why, Strings t) => switch (why) {
      'gone' => t.deviceWhyGone,
      'agent_off' => t.deviceWhyAgentOff,
      'requester' => t.deviceWhyRequester,
      'closed' => t.deviceWhyClosed,
      'canceled' => t.deviceWhyCanceled,
      'unknown' => t.deviceWhyUnknown,
      'devices' => t.deviceWhyDevices,
      'stopped' => t.deviceWhyStopped,
      _ => t.deviceWhyOther,
    };

/// 거절 → 사람이 읽을 한 줄.
String deviceErrorText(Object e, Strings t) => switch (e is ApiError ? e.code : '') {
      'already_started' => t.deviceErrStarted,
      'wait_over' => t.deviceErrOver,
      'device_off' => t.deviceErrOff,
      'device_fixed' => t.deviceErrFixed,
      _ => t.deviceErrFailed,
    };

/// 고를 수 없는 기기의 까닭. 고를 수 있으면 `null`.
String? deviceBlockedText(AgentDevice d, Strings t) =>
    d.usable ? null : '✕ ${d.why == 'no_connection' ? t.deviceNoConnection : t.deviceCannotUse}';

/// 「● 켜짐」·「○ 꺼짐」 — 기호와 글자가 말하고, 파랑은 거들 뿐이다.
TextSpan deviceLiveSpan(AgentDevice d, BuildContext context) => TextSpan(
      text: d.live ? '● ${context.t.deviceOn}' : '○ ${context.t.deviceOff}',
      style: TextStyle(color: d.live ? context.tokens.stateActive : context.tokens.fgMuted, fontWeight: FontWeight.w400, fontSize: 12),
    );

/// 대기 줄의 기기를 한 번 읽는다. 읽는 중·꺼진 서버·옛 서버는 아무것도 그리지 않는다.
class DeviceLineLoader extends StatefulWidget {
  const DeviceLineLoader({super.key, required this.messageId, required this.builder});

  final String messageId;
  final Widget Function(BuildContext context, DeviceLineRead read, Future<DeviceLineRead> Function() reload) builder;

  @override
  State<DeviceLineLoader> createState() => _DeviceLineLoaderState();
}

/// 읽은 결과. [line] 이 있으면 보는 사람이 주인이다.
class DeviceLineRead {
  const DeviceLineRead({this.line, this.notOwner = false, this.failed = false});
  final DeviceLine? line;
  final bool notOwner;
  final bool failed;
}

class _DeviceLineLoaderState extends State<DeviceLineLoader> {
  DeviceLineRead _read = const DeviceLineRead();
  bool _asked = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_asked) return;
    _asked = true;
    _load();
  }

  Future<DeviceLineRead> _load() async {
    final api = AppScope.read(context).api;
    DeviceLineRead next;
    try {
      next = api == null ? const DeviceLineRead() : DeviceLineRead(line: await api.deviceLine(widget.messageId));
    } on ApiError catch (e) {
      next = DeviceLineRead(notOwner: e.status == 403, failed: e.status >= 500);
    } on Object {
      next = const DeviceLineRead(failed: true);
    }
    if (mounted) setState(() => _read = next);
    return next;
  }

  @override
  Widget build(BuildContext context) => widget.builder(context, _read, _load);
}

/// 「나에게만 · 기기 ● 켜짐 · 기기 ○ 꺼짐」 — 주인에게만 보이는 한 줄.
class DeviceOwnerLine extends StatelessWidget {
  const DeviceOwnerLine({super.key, required this.devices});

  final List<AgentDevice> devices;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return Text.rich(
      key: const Key('device-owner-line'),
      TextSpan(children: [
        WidgetSpan(
          alignment: PlaceholderAlignment.middle,
          child: Container(
            margin: const EdgeInsets.only(right: 6),
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
            decoration: BoxDecoration(color: k.surface, border: Border.all(color: k.borderStrong), borderRadius: BorderRadius.circular(99)),
            child: Text(context.t.deviceOnlyMe, style: TextStyle(fontSize: 11, color: k.fgMuted)),
          ),
        ),
        for (final (i, d) in devices.indexed) ...[
          if (i > 0) const TextSpan(text: '  ·  '),
          TextSpan(text: '${d.name} '),
          deviceLiveSpan(d, context),
        ],
      ]),
      style: TextStyle(fontSize: 13, color: k.fg, height: 1.5),
    );
  }
}

/// 꺼진 기기를 기다리는 줄. 기다리는 동안은 상자, 끝나면 한 줄이다.
class DeviceWaitRow extends StatelessWidget {
  const DeviceWaitRow({super.key, required this.message, required this.wake, required this.now, required this.padding});

  final MessageRow message;
  final WakeMeta wake;
  final DateTime now;
  final EdgeInsets padding;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final mark = wake.deviceWait!;
    final name = context.app.displayNameOf(message.authorId);
    // 시작하지 않고 닫힌 줄이 먼저다 — 닫힌 까닭이 적혀 있으면 시작한 것이 아니다.
    final closed = mark.ended != null || (wake.canceledAt != null && wake.firedAt == null);
    if (closed || wake.firedAt != null) {
      final (sign, text) = !closed
          ? ('✓', mark.moved ? t.deviceWaitMoved : t.deviceWaitStarted)
          : ('–', mark.ended == 'stopped' ? t.deviceWaitStopped : t.deviceWaitEnded);
      final at = closed ? wake.canceledAt : wake.firedAt;
      return Padding(
        key: Key('wake-${message.id}'),
        padding: padding,
        child: Text.rich(
          key: Key('device-wait-past-${message.id}'),
          TextSpan(children: [
            TextSpan(text: '$sign $text', style: TextStyle(color: k.fg, fontWeight: FontWeight.w600)),
            TextSpan(text: ' · $name${at == null ? '' : ' · ${stampLabel(at, now)}'}'),
          ]),
          style: TextStyle(fontSize: 12, height: 1.38, color: k.fgMuted),
        ),
      );
    }
    final asked = wake.wakeAt.isBefore(now);
    final span = deviceWaitSpan(message.createdAt, now, t);
    return Padding(
      key: Key('wake-${message.id}'),
      padding: padding,
      child: Container(
        key: Key('device-wait-${message.id}'),
        width: double.infinity,
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(
          color: k.warningSurface,
          border: Border.all(color: k.warningBorder),
          borderRadius: BorderRadius.circular(HarkroomRadius.row),
        ),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Text('⏳ ${t.deviceWaitHead}', style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600, color: k.fg)),
          const SizedBox(height: 2),
          Text('$name · ${(asked ? t.deviceWaitAsked : t.deviceWaitStarts).replaceFirst('{span}', span)}',
              style: TextStyle(fontSize: 13, color: k.fg)),
          DeviceLineLoader(
            messageId: message.id,
            builder: (context, read, reload) => _WaitOwner(messageId: message.id, read: read, reload: reload),
          ),
        ]),
      ),
    );
  }
}

class _WaitOwner extends StatefulWidget {
  const _WaitOwner({required this.messageId, required this.read, required this.reload});

  final String messageId;
  final DeviceLineRead read;
  final Future<DeviceLineRead> Function() reload;

  @override
  State<_WaitOwner> createState() => _WaitOwnerState();
}

class _WaitOwnerState extends State<_WaitOwner> {
  bool _busy = false;
  String? _note;

  Future<void> _stop() async {
    final t = context.t;
    final api = AppScope.read(context).api;
    setState(() {
      _busy = true;
      _note = null;
    });
    String? note;
    try {
      await api!.stopDeviceLine(widget.messageId);
    } on Object catch (e) {
      note = deviceErrorText(e, t);
    }
    if (!mounted) return;
    setState(() {
      _busy = false;
      _note = note;
    });
  }

  Future<void> _move() async {
    setState(() => _busy = true);
    // 여는 사이 켜지고 꺼진 것을 맞춘다.
    final now = await widget.reload();
    if (!mounted) return;
    setState(() {
      _busy = false;
      _note = null;
    });
    final line = now.line;
    if (line == null || !line.canMove) return;
    final note = await showModalBottomSheet<String>(
      context: context,
      useRootNavigator: true,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (_) => _MoveSheet(messageId: widget.messageId, devices: line.devices),
    );
    if (mounted && note != null) setState(() => _note = note);
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final read = widget.read;
    final line = read.line;
    if (read.notOwner) {
      return Padding(
        padding: const EdgeInsets.only(top: 4),
        child: Text(t.deviceWaitOwnerMoves, key: const Key('device-wait-not-owner'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
      );
    }
    if (read.failed) {
      return Row(children: [
        Expanded(child: Text(t.deviceUnknown, key: const Key('device-wait-unknown'), style: TextStyle(fontSize: 12, color: k.fgMuted))),
        TextButton(onPressed: widget.reload, child: Text(t.deviceRetry)),
      ]);
    }
    if (line == null) return const SizedBox.shrink();
    Widget button(String key, String label, VoidCallback onTap) => Padding(
          padding: const EdgeInsets.only(top: 8),
          child: SizedBox(
            width: double.infinity,
            child: OutlinedButton(
              key: Key(key),
              style: OutlinedButton.styleFrom(backgroundColor: k.surface, foregroundColor: k.fg, minimumSize: const Size(0, 44)),
              onPressed: _busy ? null : onTap,
              child: Text(label, textAlign: TextAlign.center),
            ),
          ),
        );
    return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
      Divider(height: 17, color: k.warningBorder),
      if (line.picked.isNotEmpty) DeviceOwnerLine(devices: line.picked),
      if (line.canMove)
        button('device-wait-move', t.deviceMoveElse, _move)
      else if (line.devices.any((d) => d.usable && d.live && !d.picked))
        Padding(
          padding: const EdgeInsets.only(top: 4),
          child: Text(t.deviceWaitFixed, key: const Key('device-wait-fixed'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
        ),
      button('device-wait-stop', '■ ${t.deviceStop}', _stop),
      if (_note != null)
        Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Text('⚠ $_note', key: const Key('device-wait-note'), style: TextStyle(fontSize: 13, color: k.warning)),
        ),
    ]);
  }
}

/// 고르는 줄 하나 — 고를 수 없으면 까닭을 적고 누를 수 없다.
class DeviceOptionTile extends StatelessWidget {
  const DeviceOptionTile({super.key, required this.title, required this.selected, this.live, this.sub, this.onTap});

  final String title;
  final bool selected;
  final AgentDevice? live;
  final String? sub;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final off = onTap == null;
    return Padding(
      padding: const EdgeInsets.only(bottom: 6),
      child: Semantics(
        inMutuallyExclusiveGroup: true,
        checked: selected,
        enabled: !off,
        child: Material(
          color: selected ? k.stateActiveSurface : k.surface,
          shape: RoundedRectangleBorder(
            side: BorderSide(color: selected ? k.stateActive : k.border, width: selected ? 1.5 : 1),
            borderRadius: BorderRadius.circular(HarkroomRadius.row),
          ),
          child: InkWell(
            borderRadius: BorderRadius.circular(HarkroomRadius.row),
            onTap: onTap,
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 48),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
                child: Row(children: [
                  Icon(selected ? Icons.radio_button_checked : Icons.radio_button_unchecked,
                      size: 20, color: selected ? k.stateActive : off ? k.borderStrong : k.fgMuted),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                      Text.rich(
                        TextSpan(children: [
                          TextSpan(text: title),
                          if (live != null) ...[const TextSpan(text: '  '), deviceLiveSpan(live!, context)],
                        ]),
                        style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600, color: off ? k.fgMuted : k.fg),
                      ),
                      if (sub != null) Text(sub!, style: TextStyle(fontSize: 12, color: k.fgMuted)),
                    ]),
                  ),
                ]),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _MoveSheet extends StatefulWidget {
  const _MoveSheet({required this.messageId, required this.devices});

  final String messageId;
  final List<AgentDevice> devices;

  @override
  State<_MoveSheet> createState() => _MoveSheetState();
}

class _MoveSheetState extends State<_MoveSheet> {
  late String? _pick = [for (final d in widget.devices) if (d.usable && d.live) d.id].firstOrNull;
  bool _busy = false;
  String? _note;

  Future<void> _start() async {
    final t = context.t;
    final api = AppScope.read(context).api;
    final navigator = Navigator.of(context);
    setState(() {
      _busy = true;
      _note = null;
    });
    try {
      await api!.startDeviceLine(widget.messageId, _pick!);
      if (mounted) navigator.pop();
    } on Object catch (e) {
      if (!mounted) return;
      final note = deviceErrorText(e, t);
      // 이미 시작했거나 닫혔으면 고를 것이 없다 — 시트를 닫고 줄에 적는다.
      if (e is ApiError && const {'already_started', 'wait_over', 'device_fixed'}.contains(e.code)) return navigator.pop(note);
      setState(() {
        _busy = false;
        _note = note;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    return SafeArea(
      child: SingleChildScrollView(
        key: const Key('device-move-sheet'),
        padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
        child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Text(t.deviceMoveTitle, style: Theme.of(context).textTheme.titleMedium),
          const SizedBox(height: 10),
          for (final d in widget.devices)
            DeviceOptionTile(
              key: Key('device-move-${d.id}'),
              title: d.name,
              live: d,
              selected: _pick == d.id,
              sub: deviceBlockedText(d, t),
              onTap: d.usable && d.live && !_busy ? () => setState(() => _pick = d.id) : null,
            ),
          const SizedBox(height: 4),
          Text(t.deviceMoveNote, style: TextStyle(fontSize: 13, color: k.fgMuted)),
          if (_note != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text('⚠ $_note', key: const Key('device-move-note'), style: TextStyle(fontSize: 13, color: k.warning)),
            ),
          const SizedBox(height: 12),
          FilledButton(key: const Key('device-move-start'), onPressed: _busy || _pick == null ? null : _start, child: Text(t.deviceMoveStart)),
          TextButton(onPressed: () => Navigator.of(context).pop(), child: Text(t.sectionCancel)),
        ]),
      ),
    );
  }
}

/// 기기를 옮기는 예약의 상태 글자 — 이름은 주인에게만 있고, 남에게는 「정해 둔 기기」다.
String deviceMoveStatus(WakeMeta wake, DeviceLine? line, Strings t) {
  final to = line?.picked ?? const <AgentDevice>[];
  final name = to.where((d) => d.live).firstOrNull?.name ?? to.firstOrNull?.name ?? t.deviceChosen;
  if (wake.firedAt == null && wake.canceledAt != null) return t.deviceMoveLineCanceled;
  return (wake.firedAt != null ? t.deviceMoveLineDone : t.deviceMoveLine).replaceFirst('{device}', name);
}

/// 「시작하지 않습니다」 줄(`meta.deviceWaitEnded`)의 글과 부른 글. 그런 줄이 아니면 `null`.
({String text, String? callId})? deviceEndedLine(MessageRow m, String Function(String id) nameOf, Strings t) {
  final e = m.meta['deviceWaitEnded'];
  if (m.kind != MessageKind.system || e is! Map) return null;
  final call = e['callId'];
  return (
    text: t.deviceEndedLine.replaceFirst('{why}', deviceWhyText(e['why'], t)).replaceFirst('{name}', nameOf(m.authorId)),
    callId: call is String && call.isNotEmpty ? call : null,
  );
}

class DeviceEndedBody extends StatelessWidget {
  const DeviceEndedBody({super.key, required this.text, this.callId});

  final String text;
  final String? callId;

  @override
  Widget build(BuildContext context) => Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Text(text, key: const Key('device-ended-text')),
        if (callId case final id?)
          TextButton(
            key: const Key('device-ended-open'),
            style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44), foregroundColor: context.tokens.link),
            onPressed: () => openMessageLink(context, id),
            child: Text('${context.t.deviceEndedOpen} ›'),
          ),
      ]);
}

/// 열린 물음 아래의 「나에게만」 칸.
class DeviceCardOwner extends StatelessWidget {
  const DeviceCardOwner({super.key, required this.lineId});

  final String lineId;

  @override
  Widget build(BuildContext context) => DeviceLineLoader(
        messageId: lineId,
        builder: (context, read, _) => (read.line?.picked ?? const []).isEmpty
            ? const SizedBox.shrink()
            : Padding(padding: const EdgeInsets.only(top: 8), child: DeviceOwnerLine(devices: read.line!.picked)),
      );
}

/// 스레드 설정 시트의 기기 칸 — 에이전트의 주인에게만 선다. 꺼진 서버·옛 서버·남에게는 아무것도 그리지 않는다.
class ThreadDeviceSection extends StatefulWidget {
  const ThreadDeviceSection({super.key, required this.agentId, required this.rootId});

  final String agentId;
  final String rootId;

  @override
  State<ThreadDeviceSection> createState() => _ThreadDeviceSectionState();
}

class _ThreadDeviceSectionState extends State<ThreadDeviceSection> {
  DeviceChoice? _choice;
  bool _asked = false;
  bool _failed = false;
  bool _busy = false;
  String? _pick;
  bool _only = false;
  ({bool ok, String text})? _note;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_asked) return;
    _asked = true;
    _load();
  }

  Future<void> _load() async {
    final api = AppScope.read(context).api;
    if (api == null) return;
    try {
      final c = await api.threadDevice(widget.agentId, widget.rootId);
      if (!mounted) return;
      setState(() {
        _choice = c;
        _failed = false;
        _pick = c.thread?.deviceId;
        _only = c.thread?.only ?? false;
      });
    } on ApiError catch (e) {
      if (mounted) setState(() => _failed = e.status >= 500);
    } on Object {
      if (mounted) setState(() => _failed = true);
    }
  }

  Future<void> _save() async {
    final t = context.t;
    final api = AppScope.read(context).api;
    setState(() {
      _busy = true;
      _note = null;
    });
    ({bool ok, String text}) note;
    final next = _pick == null ? null : DevicePref(deviceId: _pick!, only: _only);
    try {
      await api!.setThreadDevice(widget.agentId, widget.rootId, next);
      note = (ok: true, text: t.deviceThreadSaved);
      final c = _choice!;
      _choice = DeviceChoice(devices: c.devices, agent: c.agent, thread: next);
    } on Object catch (e) {
      note = (ok: false, text: deviceErrorText(e, t));
    }
    if (!mounted) return;
    setState(() {
      _busy = false;
      _note = note;
    });
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final c = _choice;
    final head = Text(t.deviceThreadTitle, style: Theme.of(context).textTheme.labelMedium);
    if (c == null) {
      if (!_failed) return const SizedBox.shrink();
      return Row(key: const Key('thread-device-unknown'), children: [
        head,
        const SizedBox(width: 8),
        Expanded(child: Text(t.deviceThreadUnset, style: TextStyle(color: k.fgMuted))),
        TextButton(onPressed: _load, child: Text(t.deviceRetry)),
      ]);
    }
    String nameOf(String id) => c.devices.where((d) => d.id == id).firstOrNull?.name ?? t.deviceThreadUnset;
    if (c.agent case final a? when a.only) {
      return Column(key: const Key('thread-device-locked'), crossAxisAlignment: CrossAxisAlignment.start, children: [
        head,
        const SizedBox(height: 4),
        Text(t.deviceThreadLocked.replaceFirst('{device}', nameOf(a.deviceId)), style: const TextStyle(fontWeight: FontWeight.w600)),
        Text(t.deviceThreadLockedHow, style: TextStyle(fontSize: 12, color: k.fgMuted)),
        const SizedBox(height: 12),
      ]);
    }
    final changed = _pick != c.thread?.deviceId || (_pick != null && _only != (c.thread?.only ?? false));
    return Column(key: const Key('thread-device'), crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      head,
      const SizedBox(height: 6),
      DeviceOptionTile(
        key: const Key('thread-device-agent'),
        title: t.deviceThreadAgent,
        sub: c.agent == null ? t.deviceThreadNone : nameOf(c.agent!.deviceId),
        selected: _pick == null,
        onTap: _busy ? null : () => setState(() => _pick = null),
      ),
      for (final d in c.devices)
        DeviceOptionTile(
          key: Key('thread-device-${d.id}'),
          title: d.name,
          live: d,
          sub: deviceBlockedText(d, t),
          selected: _pick == d.id,
          onTap: d.usable && !_busy ? () => setState(() => _pick = d.id) : null,
        ),
      if (_pick != null)
        SwitchListTile(
          key: const Key('thread-device-only'),
          contentPadding: const EdgeInsets.symmetric(horizontal: 4),
          title: Text(t.deviceThreadOnly, style: const TextStyle(fontSize: 15, fontWeight: FontWeight.w600)),
          subtitle: Text(_only ? t.deviceThreadOnlyOn : t.deviceThreadOnlyOff, style: TextStyle(fontSize: 12, color: k.fgMuted)),
          activeTrackColor: k.stateActive,
          value: _only,
          onChanged: _busy ? null : (v) => setState(() => _only = v),
        ),
      if (changed)
        Container(
          margin: const EdgeInsets.only(top: 4, bottom: 8),
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(color: k.warningSurface, border: Border.all(color: k.warningBorder), borderRadius: BorderRadius.circular(HarkroomRadius.row)),
          child: Text('⚠ ${t.deviceThreadWarn}', key: const Key('thread-device-warn'), style: TextStyle(fontSize: 13, color: k.fg)),
        ),
      if (changed) FilledButton(key: const Key('thread-device-save'), onPressed: _busy ? null : _save, child: Text(t.deviceThreadSave)),
      if (_note case final n?)
        Padding(
          padding: const EdgeInsets.only(top: 6),
          child: Text('${n.ok ? '✓' : '⚠'} ${n.text}', key: const Key('thread-device-note'),
              style: TextStyle(fontSize: 13, color: n.ok ? k.stateActive : k.warning)),
        ),
      const SizedBox(height: 12),
    ]);
  }
}
