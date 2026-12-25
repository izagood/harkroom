import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api/thread_title.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/tokens.dart';

/// 스레드 머리 제목(시안 B) — 첫 줄은 보이는 제목, 둘째 줄은 「# 채널」. 자동 제목이면 옅은 「자동」 표지를 단다.
/// 누르면 고치기 시트가 열린다.
class ThreadTitleHeader extends StatelessWidget {
  const ThreadTitleHeader({
    super.key,
    required this.title,
    required this.subtitle,
    required this.auto,
    required this.onTap,
  });

  final String title;
  final String? subtitle;

  /// 사람이 정한 제목이 아니다 — 「자동」 표지.
  final bool auto;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final head = Row(mainAxisSize: MainAxisSize.min, children: [
      Flexible(
        child: Text(
          title,
          key: const Key('thread-title-text'),
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: TextStyle(fontSize: HarkroomType.name, fontWeight: FontWeight.w600, color: k.fg),
        ),
      ),
      if (auto) ...[
        const SizedBox(width: 6),
        Container(
          key: const Key('thread-title-auto'),
          padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
          decoration: BoxDecoration(
            border: Border.all(color: k.border),
            borderRadius: BorderRadius.circular(999),
          ),
          child: Text(t.threadTitleAuto, style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted)),
        ),
      ],
    ]);
    final sub = subtitle;
    final body = sub == null || sub.isEmpty
        ? head
        : Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              head,
              Text(
                sub,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted),
              ),
            ],
          );
    if (onTap == null) return body;
    return Semantics(
      button: true,
      hint: t.threadTitleEditTooltip,
      child: InkWell(key: const Key('thread-title'), onTap: onTap, child: body),
    );
  }
}

/// 제목 고치기 시트. 저장은 `PUT`, 「자동으로」는 `DELETE`(사람이 정한 제목이 있을 때만 선다).
Future<void> openThreadTitleSheet(
  BuildContext context, {
  required String channelId,
  required String rootId,
  required ThreadTitle? current,
  required String shown,
}) {
  return showModalBottomSheet<void>(
    context: context,
    useRootNavigator: true,
    useSafeArea: true,
    isScrollControlled: true,
    builder: (_) => _ThreadTitleSheet(channelId: channelId, rootId: rootId, current: current, shown: shown),
  );
}

class _ThreadTitleSheet extends StatefulWidget {
  const _ThreadTitleSheet({required this.channelId, required this.rootId, required this.current, required this.shown});

  final String channelId;
  final String rootId;
  final ThreadTitle? current;

  /// 지금 보이는 제목 — 칸의 처음 값.
  final String shown;

  @override
  State<_ThreadTitleSheet> createState() => _ThreadTitleSheetState();
}

class _ThreadTitleSheetState extends State<_ThreadTitleSheet> {
  late final TextEditingController _field = TextEditingController(text: _initial());
  bool _busy = false;
  bool _failed = false;

  String _initial() {
    final s = widget.current?.manual ?? widget.shown;
    return s.runes.length > threadTitleMaxLength ? String.fromCharCodes(s.runes.take(threadTitleMaxLength)) : s;
  }

  @override
  void dispose() {
    _field.dispose();
    super.dispose();
  }

  Future<void> _run(Future<void> Function() job) async {
    setState(() {
      _busy = true;
      _failed = false;
    });
    try {
      await job();
      if (mounted) Navigator.of(context).pop();
    } on Object {
      if (mounted) {
        setState(() {
          _busy = false;
          _failed = true;
        });
      }
    }
  }

  /// 자동 제목을 고치지 않고 저장하면 그냥 닫는다 — 그 글자를 사람 제목으로 PUT 하면 「자동」이 풀리고
  /// 뒤에 오는 계획판 목표·에이전트 제목에 잠긴다. 사람 제목이 있으면 같은 값이어도 지금처럼 보낸다.
  void _save(AppState app) {
    final draft = _field.text.trim();
    if (widget.current?.manual == null && draft == widget.shown.trim()) {
      Navigator.of(context).pop();
      return;
    }
    _run(() => app.setThreadTitle(widget.channelId, widget.rootId, draft));
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final app = AppScope.read(context);
    final hasManual = widget.current?.manual != null;
    return Padding(
      padding: EdgeInsets.only(left: 16, right: 16, top: 16, bottom: 16 + MediaQuery.viewInsetsOf(context).bottom),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(t.threadTitleSheetTitle,
              style: TextStyle(fontSize: HarkroomType.name, fontWeight: FontWeight.w600, color: k.fg)),
          const SizedBox(height: 12),
          TextField(
            key: const Key('thread-title-field'),
            controller: _field,
            autofocus: true,
            enabled: !_busy,
            maxLength: threadTitleMaxLength,
            maxLengthEnforcement: MaxLengthEnforcement.enforced,
            textInputAction: TextInputAction.done,
            decoration: InputDecoration(
              helperText: t.threadTitleHelper,
              errorText: _failed ? t.threadTitleSaveFailed : null,
            ),
            onSubmitted: _busy
                ? null
                : (_) => _save(app),
          ),
          const SizedBox(height: 12),
          Row(children: [
            if (hasManual)
              TextButton(
                key: const Key('thread-title-auto-reset'),
                onPressed: _busy ? null : () => _run(() => app.clearThreadTitle(widget.channelId, widget.rootId)),
                child: Text(t.threadTitleUseAuto),
              ),
            const Spacer(),
            TextButton(
              key: const Key('thread-title-cancel'),
              onPressed: _busy ? null : () => Navigator.of(context).pop(),
              child: Text(t.threadTitleCancel),
            ),
            const SizedBox(width: 8),
            FilledButton(
              key: const Key('thread-title-save'),
              onPressed: _busy
                  ? null
                  : () => _save(app),
              child: Text(t.threadTitleSave),
            ),
          ]),
        ],
      ),
    );
  }
}
