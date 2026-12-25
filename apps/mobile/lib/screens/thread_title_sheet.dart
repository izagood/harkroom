import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api/thread_title.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/tokens.dart';

/// 스레드 머리 제목 — 첫 줄은 보이는 제목, 둘째 줄은 「# 채널」. 고칠 수 있으면 제목 끝에 옅은 연필이 붙고,
/// 누르면 고치기 시트가 열린다. 자동 제목인지는 머리가 아니라 시트의 도움말이 알린다(좁은 폰에서 제목 자리를 지킨다).
class ThreadTitleHeader extends StatelessWidget {
  const ThreadTitleHeader({
    super.key,
    required this.title,
    required this.subtitle,
    required this.onTap,
  });

  final String title;
  final String? subtitle;

  /// null 이면 고칠 수 없다(루트를 아직 모름·보관된 채널) — 연필도 없다.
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
      if (onTap != null) ...[
        const SizedBox(width: 4),
        Icon(Icons.edit_outlined, key: const Key('thread-title-edit'), size: 14, color: k.fgMuted),
      ],
    ]);
    final sub = subtitle;
    final body = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisAlignment: MainAxisAlignment.center,
      mainAxisSize: MainAxisSize.min,
      children: [
        head,
        if (sub != null && sub.isNotEmpty)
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
      child: InkWell(
        key: const Key('thread-title'),
        onTap: onTap,
        // 누르는 자리는 44(HIG) 이상 — 두 줄 글자만으로는 34 다.
        child: ConstrainedBox(constraints: const BoxConstraints(minHeight: HarkroomSize.row), child: body),
      ),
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

  /// 지금 제목이 어떤 것인지에 맞춘 도움말 — 사람이 정함 / 없음(채널 이름이 보임) / 자동.
  String _helper(Strings t) {
    if (widget.current?.manual != null) return t.threadTitleHelperManual;
    return widget.shown.isEmpty ? t.threadTitleHelperNone : t.threadTitleHelperAuto;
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
            // 긴 제목이 다 보이게 세 줄까지 는다. 글자 칸은 `text` 로 둔다 — 여러 줄 자판은 「완료」 대신 줄바꿈을 넣는다.
            minLines: 1,
            maxLines: 3,
            keyboardType: TextInputType.text,
            textInputAction: TextInputAction.done,
            // 붙여 넣은 줄바꿈은 빈칸으로 — 제목은 한 줄 글이다.
            inputFormatters: [FilteringTextInputFormatter.deny(RegExp(r'[\r\n]+'), replacementString: ' ')],
            decoration: InputDecoration(
              helperText: _helper(t),
              helperMaxLines: 2,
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
