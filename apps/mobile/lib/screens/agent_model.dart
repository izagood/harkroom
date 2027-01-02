import 'package:flutter/material.dart';

import '../api/models.dart';
import '../i18n/i18n.dart';
import '../mention/mention.dart';
import '../mention/mention_suggest.dart';
import '../state/app_scope.dart';
import '../ui/parts.dart' show GlassStrip, HarkroomAvatar;
import '../ui/tokens.dart';
import 'device_wait.dart';

/// 스레드 × 에이전트 모델 지정(서버 079 · 소유자 승인 결정 1~13)의 모바일 화면.
///
/// 데스크톱과 같은 순서를 따른다(designer 목업 v2 6절):
/// 1. `@` 후보 줄에서 에이전트를 고른다 — 지금처럼 부르기만 된다.
/// 2. 고른 **바로 그 자리**가 모델 빠른 줄(기본 / 목록 앞 셋 / 더보기)로 바뀐다. 그냥 계속 쓰면
///    기본값으로 부른다 — 대부분의 호출에서 손이 멈추지 않는다.
/// 3. 더보기나 "부를 상대" 칩을 누르면 바텀시트(모델·effort·기본값·비용)가 열린다.
///
/// 작성칸에서 고른 값은 그 글과 함께 간다(`agentModels[]`). 채널 작성칸은 보낸 뒤 기본으로
/// 돌아간다(결정 12) — 화면이 그 값을 들고 있지 않고 보내는 순간 비운다.

typedef ModelPick = ({String? model, String? effort});

String? formatModelPick(String? model, String? effort) {
  final parts = [
    model,
    effort,
  ].whereType<String>().where((s) => s.isNotEmpty).toList();
  return parts.isEmpty ? null : parts.join(' · ');
}

/// 본문이 부르는 **에이전트** id(순서 유지). 사람은 모델 칩이 없다.
List<String> calledAgentIds(String body, Iterable<AccountView> accounts) {
  final byHandle = {for (final a in accounts) a.handle.toLowerCase(): a};
  final out = <String>[];
  for (final h in mentionedHandles(body)) {
    final a = byHandle[h.toLowerCase()];
    if (a != null && a.isAgent && !out.contains(a.id)) out.add(a.id);
  }
  return out;
}

/// 고른 모델 중 **지금 본문이 부르는 에이전트** 것만 보낸다 — 고른 뒤 본문에서 지운 상대의
/// 스레드 지정까지 바뀌면 안 된다. 두 축이 다 빈 것(`기본`)도 뺀다: 보내면 지정을 **푼다**.
///
/// 예외 하나: 스레드에서 이어받은 지정을 [스레드 지정 풀기]로 비운 값(두 축 null)은 **싣는다** —
/// 그래야 실제로 풀린다(designer 검토 2). [threadRows] 에 그 에이전트의 지정이 있을 때만이다.
Map<String, ModelPick> picksForBody(
  Map<String, ModelPick> picks,
  String body,
  Iterable<AccountView> accounts, {
  List<ThreadAgentModel> threadRows = const [],
}) {
  if (picks.isEmpty) return const {};
  final called = calledAgentIds(body, accounts).toSet();
  final hasRow = {for (final r in threadRows) r.agentId};
  return {
    for (final e in picks.entries)
      if (called.contains(e.key) &&
          (e.value.model != null ||
              e.value.effort != null ||
              hasRow.contains(e.key)))
        e.key: e.value,
  };
}

/// 경고 색 — 무효 지정은 실패가 아니다(designer 검토 3). 앱 토큰의 `warning` 을 쓴다(모바일 S1 이
/// 들인 [HarkroomTokens]). 토큰이 없는 테마(시험의 맨 MaterialApp)에서는 amber 로 물러난다.
Color warningColor(BuildContext context) =>
    Theme.of(context).extension<HarkroomTokens>()?.warning ??
    (Theme.of(context).brightness == Brightness.dark
        ? Colors.amber.shade300
        : Colors.amber.shade900);

/// 작성칸 위의 줄 — `@` 후보 줄, 고른 직후의 모델 빠른 줄, "부를 상대" 모델 칩 줄을 한 자리에서.
///
/// **채널 화면과 스레드 화면이 이 하나를 쓴다**(모바일 스레드 화면에는 `@` 후보 줄이 없었다 —
/// 그래서 스레드 안에서는 모델을 고를 길이 없었다).
class MentionModelBar extends StatefulWidget {
  const MentionModelBar({
    super.key,
    required this.controller,
    required this.picks,
    required this.onPicksChanged,
    this.composerKey,
    this.channelId,
    this.threadRootId,
  });

  final TextEditingController controller;

  /// 이 작성칸이 글을 올리는 채널 — 채널 자동 멘션(#173)을 이 채널에서 찾는다. 스레드 작성칸도 넘긴다:
  /// 자동 멘션은 채널의 사실이라 스레드 안에서도 그 채널의 것이 붙는다(데스크탑 `autoMentionChannelId`).
  final String? channelId;

  /// 이 작성칸의 키(채널 id 또는 스레드 루트 id) — 고정 멘션 칩을 이 키로 찾는다. 없으면 칩이 없다.
  final String? composerKey;
  final Map<String, ModelPick> picks;
  final ValueChanged<Map<String, ModelPick>> onPicksChanged;

  /// 스레드 작성칸이면 그 루트 — 스레드 지정값을 칩에 이어받아 보인다.
  final String? threadRootId;

  @override
  State<MentionModelBar> createState() => _MentionModelBarState();
}

class _MentionModelBarState extends State<MentionModelBar> {
  /// 방금 후보에서 고른 에이전트 — 그 자리가 모델 빠른 줄로 바뀐다. 글을 더 치면 접힌다.
  String? _quickFor;
  String _quickAt = '';

  void _setPick(String agentId, ModelPick? v) {
    final next = Map<String, ModelPick>.from(widget.picks);
    // null 은 "이 글에서 고른 것 없음"(이어받거나 기본), 두 축 null 은 "스레드 지정 풀기" 다.
    if (v == null) {
      next.remove(agentId);
    } else {
      next[agentId] = v;
    }
    widget.onPicksChanged(next);
  }

  void _pickHandle(AccountView a) {
    final c = widget.controller;
    final sel = c.selection;
    final cursor = sel.isValid ? sel.baseOffset : c.text.length;
    final query = mentionQueryAt(c.text, cursor);
    if (query == null) return;
    final next = applyMention(c.text, query, a.handle);
    c.value = TextEditingValue(
      text: next.text,
      selection: TextSelection.collapsed(offset: next.cursor),
    );
    setState(() {
      _quickFor = a.isAgent ? a.id : null;
      _quickAt = next.text;
    });
  }

  /// 스레드에서 **이어받은** 값(이 글에서 고른 것이 없을 때만). 새로 고른 값과 다른 모양으로 그린다.
  ThreadAgentModel? _threadRow(String agentId) {
    final root = widget.threadRootId;
    if (root == null) return null;
    for (final r
        in context.app.threadAgentModels[root] ?? const <ThreadAgentModel>[]) {
      if (r.agentId == agentId) return r;
    }
    return null;
  }

  ModelPick? _inherited(String agentId) {
    if (widget.picks.containsKey(agentId)) return null;
    final root = widget.threadRootId;
    if (root == null) return null;
    for (final r
        in context.app.threadAgentModels[root] ?? const <ThreadAgentModel>[]) {
      if (r.agentId == agentId && !r.stale) {
        return (model: r.model, effort: r.effort);
      }
    }
    return null;
  }

  ModelPick? _effective(String agentId) {
    final own = widget.picks[agentId];
    if (own != null) return own;
    final root = widget.threadRootId;
    if (root == null) return null;
    for (final r
        in context.app.threadAgentModels[root] ?? const <ThreadAgentModel>[]) {
      if (r.agentId == agentId && !r.stale) {
        return (model: r.model, effort: r.effort);
      }
    }
    return null;
  }

  Future<void> _openSheet(String agentId) async {
    final app = context.app;
    final handle = app.accounts[agentId]?.handle ?? '';
    final cur = _effective(agentId);
    final inherited = _inherited(agentId) != null;
    final result = await showAgentModelSheet(
      context,
      agentId: agentId,
      handle: handle,
      current: cur,
      clearsThread: inherited,
    );
    if (result == null || !mounted) return;
    // 이어받은 값을 되돌리면 "스레드 지정 풀기" — 빈 값을 남겨 보낼 때 실제로 푼다.
    _setPick(
      agentId,
      result.reset
          ? (inherited ? (model: null, effort: null) : null)
          : result.value,
    );
  }

  /// 에이전트 칩 하나 — 모델 칩을 겸한다(`📌 @forge · 기본 ×`). 몸통을 누르면 모델 시트가 열리고,
  /// 지정·상속·`@lead 지정` 표시도 모델 칩과 같다. 사람은 모델이 없으니 `@handle ×` 뿐이다.
  Widget _keptChip(AccountView a, {required Key key, required bool auto, required String deleteTooltip, required VoidCallback onDeleted}) {
    final app = context.app;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 6),
      child: _ModelChip(
        key: key,
        handle: a.handle,
        pinned: !auto,
        auto: auto,
        person: !a.isAgent,
        value: a.isAgent ? formatModelPick(_effective(a.id)?.model, _effective(a.id)?.effort) : null,
        inherited: a.isAgent && _inherited(a.id) != null,
        setByAgent: !a.isAgent || _inherited(a.id) == null
            ? null
            : setByAgentHandle(_threadRow(a.id), app.accounts),
        onPressed: a.isAgent ? () => _openSheet(a.id) : null,
        deleteTooltip: deleteTooltip,
        onDeleted: onDeleted,
      ),
    );
  }

  /// 작성칸 위 한 줄 — **이 작성칸이 부르는 상대와 부를 수 있는 상대**.
  ///
  /// 세 가지가 한 가로 줄에 선다(모바일은 세로가 가장 빠듯하다 — designer #1028 검토):
  /// 1. 자동 멘션(`always`) 칩 `⚡ @forge · 기본 ×` — 채널이 매 글에 붙인다. × 는 **이번 글에서만** 뺀다.
  /// 2. 고정 칩 `📌 @forge · 기본 ×` — 한 번 부른 상대. × 는 고정을 푼다.
  /// 3. "이 채널의 에이전트"(`available`) 칩 `+ @forge` — 아직 안 부른 상대. 누르면 2가 된다.
  ///
  /// **같은 상대는 한 번만 선다**: 자동 상대는 고정 칩에서 빠지고, 고정된 상대는 3에서 빠진다.
  /// 칩이 보여야 한다 — 보이지 않는 접두는 사람이 모르는 사이에 에이전트를 깨운다.
  Widget? _keptRow(String composerKey, String? channelId) {
    final t = context.t;
    final app = context.app;
    final auto = channelId == null ? const <AccountView>[] : app.autoAccounts(channelId, composerKey);
    final stuck = channelId == null ? app.stickyAccounts(composerKey) : app.composerSticky(channelId, composerKey);
    final available = channelId == null ? const <AccountView>[] : app.availableAccounts(channelId, composerKey);
    if (auto.isEmpty && stuck.isEmpty && available.isEmpty) return null;
    final scheme = Theme.of(context).colorScheme;
    return Semantics(
      container: true,
      label: t.stickyMentionsLabel,
      child: SizedBox(
        key: const Key('sticky-mentions'),
        height: 44,
        child: ListView(
          scrollDirection: Axis.horizontal,
          padding: const EdgeInsets.symmetric(horizontal: 8),
          children: [
            for (final a in auto)
              _keptChip(
                a,
                key: Key('auto-mention-${a.handle}'),
                auto: true,
                deleteTooltip: t.autoMentionSkip.replaceAll('{handle}', '@${a.handle}'),
                onDeleted: () => app.skipAutoOnce(composerKey, a.id),
              ),
            for (final a in stuck)
              _keptChip(
                a,
                key: Key('sticky-mention-${a.handle}'),
                auto: false,
                deleteTooltip: t.stickyMentionRemove.replaceAll('{handle}', '@${a.handle}'),
                onDeleted: () => app.dropStickyMention(composerKey, a.id),
              ),
            for (final a in available)
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 6),
                // 칠하지 않는다 — 칠해 두면 이미 부른 것처럼 읽힌다(데스크탑은 점선 테두리).
                child: Tooltip(
                  message: t.channelAgentTitle,
                  child: ActionChip(
                    key: Key('channel-agent-${a.handle}'),
                    backgroundColor: Colors.transparent,
                    side: BorderSide(color: scheme.outlineVariant),
                    avatar: ExcludeSemantics(child: Icon(Icons.add, size: 16, color: scheme.onSurfaceVariant)),
                    label: Text('@${a.handle}', style: TextStyle(color: scheme.onSurfaceVariant)),
                    onPressed: () => app.pinStickyMention(composerKey, a.id),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final app = context.app;
    final c = widget.controller;
    // 글을 더 쳤으면 빠른 줄은 끝났다 — 기본값으로 부른다.
    if (_quickFor != null && c.text != _quickAt) _quickFor = null;

    final rows = <Widget>[];
    final stickyKey = widget.composerKey;
    if (stickyKey != null) {
      final kept = _keptRow(stickyKey, widget.channelId);
      if (kept != null) rows.add(kept);
    }
    if (_quickFor != null) {
      rows.add(
        _QuickRow(
          key: const Key('model-quick-row'),
          agentId: _quickFor!,
          handle: app.accounts[_quickFor!]?.handle ?? '',
          current: formatModelPick(
            _effective(_quickFor!)?.model,
            _effective(_quickFor!)?.effort,
          ),
          onPick: (v) {
            _setPick(_quickFor!, v);
            setState(() => _quickFor = null);
          },
          onMore: () {
            final id = _quickFor!;
            setState(() => _quickFor = null);
            _openSheet(id);
          },
        ),
      );
    } else {
      final sel = c.selection;
      final query = mentionQueryAt(
        c.text,
        sel.isValid ? sel.baseOffset : c.text.length,
      );
      if (query != null) {
        final candidates = rankMentionCandidates(
          // 나는 후보가 아니다 — 스스로를 불러도 아무 턴도 뜨지 않는다. 데스크톱
          // `MentionSuggest.tsx` 도 `a.id !== myId` 로 뺀다.
          app.accounts.values.where((a) => !a.isDisabled && a.id != app.me?.id),
          query.prefix,
          handleOf: (a) => a.handle,
          displayNameOf: (a) => a.displayName,
          usageOf: (a) => app.mentionUse[a.id],
        );
        if (candidates.isNotEmpty) {
          rows.add(
            SizedBox(
              key: const Key('mention-picker'),
              height: 52,
              child: ListView.builder(
                scrollDirection: Axis.horizontal,
                padding: const EdgeInsets.symmetric(horizontal: 8),
                itemCount: candidates.length,
                itemBuilder: (context, i) {
                  final a = candidates[i];
                  final v = a.isAgent ? _effective(a.id) : null;
                  final hint = v == null
                      ? null
                      : formatModelPick(v.model, v.effort);
                  return Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 4,
                      vertical: 8,
                    ),
                    child: ActionChip(
                      key: Key('mention-candidate-${a.handle}'),
                      avatar: a.isAgent
                          ? const Icon(Icons.smart_toy_outlined, size: 16)
                          : null,
                      // 스레드에 지정이 있는 에이전트만 옅게 적는다(결정 13).
                      label: Text(
                        [
                          '@${a.handle}',
                          if (a.isExternal) context.t.externalBadge,
                          if (hint != null && !a.isExternal) hint,
                        ].join(' · '),
                      ),
                      onPressed: () => _pickHandle(a),
                    ),
                  );
                },
              ),
            ),
          );
        }
      }
    }

    // "부를 상대" 칩 줄에는 **고정되지 않은 채 본문에서 부른** 에이전트만 둔다. 고정된 에이전트의
    // 모델 칩은 위 고정 칩이 겸한다(designer #1028 검토) — 두 줄에 같은 이름이 서면 어느 것을
    // 눌러야 할지 헷갈리고, 키보드가 올라온 화면에서 세로 한 줄을 늘 더 먹는다. 보낼 때
    // `picksForBody` 는 여전히 접두가 붙은 본문으로 세므로 고정 칩에서 고른 모델도 함께 간다.
    // 자동 멘션 칩도 같은 이유로 모델 칩을 겸한다.
    final key = widget.composerKey;
    final ch = widget.channelId;
    final pinned = key == null
        ? const <String>{}
        : {
            for (final a in ch == null ? app.stickyAccounts(key) : app.composerSticky(ch, key)) a.id,
            if (ch != null) for (final a in app.autoAccounts(ch, key)) a.id,
          };
    final called = [
      for (final id in calledAgentIds(c.text, app.accounts.values))
        if (!pinned.contains(id)) id,
    ];
    if (called.isNotEmpty) {
      rows.add(
        SizedBox(
          key: const Key('called-model-chips'),
          height: 44,
          child: ListView(
            scrollDirection: Axis.horizontal,
            padding: const EdgeInsets.symmetric(horizontal: 8),
            children: [
              for (final id in called)
                Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 4,
                    vertical: 6,
                  ),
                  child: _ModelChip(
                    key: Key('model-chip-${app.accounts[id]?.handle ?? id}'),
                    handle: app.accounts[id]?.handle ?? '',
                    value: formatModelPick(
                      _effective(id)?.model,
                      _effective(id)?.effort,
                    ),
                    inherited: _inherited(id) != null,
                    setByAgent: _inherited(id) == null
                        ? null
                        : setByAgentHandle(_threadRow(id), app.accounts),
                    onPressed: () => _openSheet(id),
                  ),
                ),
            ],
          ),
        ),
      );
    }
    if (rows.isEmpty) return const SizedBox.shrink();
    return Column(mainAxisSize: MainAxisSize.min, children: rows);
  }
}

/// 고른 직후의 빠른 줄: 기본 / 하네스가 밝힌 목록의 앞 셋 / 더보기.
class _QuickRow extends StatefulWidget {
  const _QuickRow({
    super.key,
    required this.agentId,
    required this.handle,
    required this.current,
    required this.onPick,
    required this.onMore,
  });
  final String agentId;
  final String handle;

  /// 지금 값(null = 기본). ✓ 로 표시한다.
  final String? current;
  final ValueChanged<ModelPick?> onPick;
  final VoidCallback onMore;
  @override
  State<_QuickRow> createState() => _QuickRowState();
}

class _QuickRowState extends State<_QuickRow> {
  AgentModelOptions? _options;
  bool _asked = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_asked) return;
    _asked = true;
    context.app.agentModelOptions(widget.agentId).then((o) {
      if (mounted) setState(() => _options = o);
    }, onError: (Object _) {});
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final top = (_options?.models ?? const <HarnessModelOption>[])
        .take(3)
        .toList();
    return SizedBox(
      height: 52,
      child: ListView(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.symmetric(horizontal: 8),
        children: [
          // 무엇을 고르는 줄인지 맨 앞에 적는다(designer 검토 5) — 없으면 후보 줄과 구별되지 않는다.
          Center(
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 4),
              child: Text(
                t.modelQuickLabel.replaceAll('{handle}', '@${widget.handle}'),
                key: const Key('model-quick-label'),
                style: Theme.of(context).textTheme.labelMedium,
              ),
            ),
          ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 8),
            child: ActionChip(
              key: const Key('model-quick-default'),
              label: Text(
                widget.current == null ? '✓ ${t.modelDefault}' : t.modelDefault,
              ),
              onPressed: () => widget.onPick(null),
            ),
          ),
          for (final m in top)
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 8),
              child: ActionChip(
                key: Key('model-quick-${m.id}'),
                label: Text(
                  widget.current == m.id
                      ? '✓ ${m.label ?? m.id}'
                      : (m.label ?? m.id),
                ),
                onPressed: () => widget.onPick((model: m.id, effort: null)),
              ),
            ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 8),
            child: ActionChip(
              key: const Key('model-quick-more'),
              label: Text(t.modelMore),
              onPressed: widget.onMore,
            ),
          ),
        ],
      ),
    );
  }
}

/// 바텀시트의 결과. [reset] 이면 기본으로 되돌린다.
///
/// [credentialId] 는 스레드 시트에서 연결까지 골랐을 때만 — 그 연결을 먼저 쓴다.
typedef ModelSheetResult = ({ModelPick value, bool reset, String? credentialId});

Future<ModelSheetResult?> showAgentModelSheet(
  BuildContext context, {
  required String agentId,
  required String handle,
  ModelPick? current,
  bool forThread = false,
  bool clearsThread = false,
  ({String channelId, String rootId})? thread,
  ThreadAgentModel? row,
}) => showModalBottomSheet<ModelSheetResult>(
  context: context,
  useRootNavigator: true,
  isScrollControlled: true,
  showDragHandle: true,
  builder: (_) => _ModelSheet(
    agentId: agentId,
    handle: handle,
    current: current,
    forThread: forThread,
    clearsThread: clearsThread,
    thread: thread,
    row: row,
  ),
);

class _ModelSheet extends StatefulWidget {
  const _ModelSheet({
    required this.agentId,
    required this.handle,
    this.current,
    required this.forThread,
    required this.clearsThread,
    this.thread,
    this.row,
  });

  /// 스레드 자리 — 있으면 연결을 고르는 칸을 연다(연결마다 모델을 고르는 서버에서만 그려진다).
  final ({String channelId, String rootId})? thread;

  /// 이 스레드의 지금 지정. 무효(stale)면 연결 칸을 채우는 데 쓰지 않는다.
  final ThreadAgentModel? row;
  final String agentId;
  final String handle;
  final ModelPick? current;
  final bool forThread;
  final bool clearsThread;
  @override
  State<_ModelSheet> createState() => _ModelSheetState();
}

class _ModelSheetState extends State<_ModelSheet> {
  AgentModelOptions? _options;
  bool _asked = false;
  late final TextEditingController _model = TextEditingController(
    text: widget.current?.model ?? '',
  );
  late String _effort = widget.current?.effort ?? '';

  /// 직접 입력칸은 [직접 입력] 칩을 눌러야 펼친다 — 목록이 있을 때 늘 서 있으면 시트가 길어진다.
  late bool _custom = false;

  List<ThreadLineOption> _lines = const [];
  ThreadLineOption? _line;

  /// 이 스레드가 먼저 쓰는 연결. 모델을 되돌려도 이것은 남는다.
  String? _first;

  /// 사람이 이미 손댔다 — 연결을 늦게 읽어도 고른 값을 덮지 않는다.
  bool _touched = false;

  final _device = GlobalKey<ThreadDeviceSectionState>();
  bool _busy = false;

  /// 기기를 저장하지 못한 까닭.
  String? _deviceFailed;

  /// 기기만 바꿨다 — 모델·연결 지정은 건드리지 않는다.
  bool get _deviceOnly => !_touched && (_device.currentState?.changed ?? false);

  /// 바뀐 기기를 먼저 저장한다. 못 했으면 시트를 닫지 않고 까닭을 적는다.
  Future<void> _apply(ModelSheetResult picked) async {
    final result = _deviceOnly ? null : picked;
    final section = _device.currentState;
    if (section != null && section.changed) {
      setState(() {
        _busy = true;
        _deviceFailed = null;
      });
      final failed = await section.save();
      if (!mounted) return;
      setState(() {
        _busy = false;
        _deviceFailed = failed;
      });
      if (failed != null) return;
    }
    Navigator.of(context).pop(result);
  }

  void _edit(VoidCallback change) => setState(() {
    _touched = true;
    change();
  });

  ThreadAgentModel? get _row => widget.row?.stale == true ? null : widget.row;

  /// 지금 연결 — 먼저 쓰는 연결, 없으면 기본 연결. 다른 AI 도구로 정한 스레드에서는 기본 연결을 지금 연결로 보지 않는다.
  ThreadLineOption? get _now {
    final h = _row?.harness ?? '';
    for (final l in _lines) {
      if (_first != null ? l.id == _first : l.isDefault && (h.isEmpty || l.harness == h)) return l;
    }
    return null;
  }

  /// 칸을 서버가 턴에 쓰는 차례로 채운다: 이 연결용으로 고른 것 → 연결의 것 → 연결을 모르는 스레드 지정.
  void _fill(ThreadLineOption? next) {
    final row = _row;
    final here = next != null && row?.credentialId == next.id ? row : null;
    final loose = row?.credentialId == null &&
            (next == null || next.harness.isEmpty || (row?.harness ?? '').isEmpty || next.harness == row?.harness)
        ? row
        : null;
    _line = next;
    _custom = false;
    _model.text = here?.model ?? next?.model ?? loose?.model ?? '';
    _effort = here?.effort ?? next?.effort ?? loose?.effort ?? '';
  }

  void _pickLine(ThreadLineOption? next) {
    if (next?.id != _line?.id) _edit(() => _fill(next));
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_asked) return;
    _asked = true;
    final at = widget.thread;
    if (at != null) {
      (
        context.app.threadLineOptions(at.channelId, at.rootId, widget.agentId),
        context.app.threadFirstLine(at.channelId, at.rootId, widget.agentId, fallback: widget.row?.credentialId),
      ).wait.then((got) {
        final (lines, first) = got;
        if (!mounted || lines.isEmpty) return;
        setState(() {
          _lines = lines;
          _first = first;
          final now = _now;
          if (!_touched && now != null && now.pickable) _fill(now);
        });
      });
    }
    context.app
        .agentModelOptions(widget.agentId)
        .then(
          (o) {
            if (mounted) setState(() => _options = o);
          },
          onError: (Object _) {
            if (mounted) setState(() => _options = const AgentModelOptions());
          },
        );
  }

  @override
  void dispose() {
    _model.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final line = _line;
    final models = line == null || (!line.custom && line.harness == _options?.harness)
        ? _options?.models
        : line.custom
        ? null
        : _options?.others[line.harness];
    // 고른 연결에는 모델이 있어야 한다(서버도 같은 것을 거절한다).
    final blocked = line != null && _model.text.trim().isEmpty;
    final now = _now;
    final choices = [..._lines.where((l) => l.pickable)]
      ..sort((a, b) => a.id == now?.id ? -1 : b.id == now?.id ? 1 : a.tier - b.tier);
    String nameOf(ThreadLineOption l) => l.kind == 'local' ? t.modelLineLocal : l.name;
    ThreadLineOption? kept;
    for (final l in _lines) {
      if (l.id == _first) kept = l;
    }
    final anyNote = [t.modelLineAnyNote, if (kept != null) t.modelLineKeeps.replaceAll('{name}', nameOf(kept))].join(' ');
    final small = Theme.of(context).textTheme.bodySmall;
    final target = _model.text.isNotEmpty ? _model.text : _options?.model;
    List<String>? efforts;
    for (final m in models ?? const <HarnessModelOption>[]) {
      if (m.id == target) efforts = m.efforts;
    }
    final agentDefault =
        formatModelPick(_options?.model, _options?.effort) ??
        t.modelHarnessDefault;
    return Padding(
      padding: EdgeInsets.fromLTRB(
        16,
        0,
        16,
        16 + MediaQuery.of(context).viewInsets.bottom,
      ),
      child: Column(
        key: const Key('model-sheet'),
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            widget.forThread
                ? t.modelSheetTitleThread.replaceAll(
                    '{handle}',
                    '@${widget.handle}',
                  )
                : t.modelSheetTitleComposer.replaceAll(
                    '{handle}',
                    '@${widget.handle}',
                  ),
            key: const Key('model-sheet-title'),
            style: Theme.of(context).textTheme.titleMedium,
          ),
          const SizedBox(height: 8),
          // 연결이 많아 길어지면 가운데만 밀린다 — 단추는 늘 보인다.
          Flexible(child: SingleChildScrollView(child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
          if (choices.isNotEmpty) ...[
            Text(t.modelLineLabel, style: Theme.of(context).textTheme.labelMedium),
            Wrap(
              key: const Key('model-lines'),
              spacing: 6,
              runSpacing: 6,
              children: [
                ChoiceChip(
                  key: const Key('model-line-any'),
                  label: Text(t.modelLineAny),
                  selected: line == null,
                  onSelected: (_) => _pickLine(null),
                ),
                for (final l in choices)
                  ChoiceChip(
                    key: Key('model-line-${l.id}'),
                    label: Text(
                      '${nameOf(l)}${l.id == now?.id ? ' · ${t.modelLineNow}' : ''} · ${t.modelLineTier.replaceAll('{n}', '${l.tier}')}'
                      '${l.needsModel ? ' · ! ${t.modelLinePick}' : ''}',
                    ),
                    selected: line?.id == l.id,
                    onSelected: (_) => _pickLine(l),
                  ),
              ],
            ),
            line != null
                ? Text(t.modelLineFirst, key: const Key('model-line-first'), style: small)
                : Text(anyNote, key: const Key('model-line-any-note'), style: small),
            if (_lines.any((l) => !l.pickable)) Text(t.modelLineOwnerOnly, key: const Key('model-line-owner-only'), style: small),
            const SizedBox(height: 8),
          ],
          // [적용]이 잠긴 까닭 — 이 연결에는 모델을 골라야 저장된다.
          if (blocked)
            Text('! ${t.modelLinePick}', key: const Key('model-line-needs'), style: small?.copyWith(color: warningColor(context))),
          if (models != null)
            Wrap(
              spacing: 6,
              runSpacing: 6,
              children: [
                // 맨 앞은 기본(설정 모델) — 없으면 지정이 없을 때 아무것도 선택되지 않은 채로 열린다.
                if (line == null) ChoiceChip(
                  key: const Key('model-option-default'),
                  label: Text(
                    '${t.modelDefault}${_options?.model != null ? ' (${_options!.model})' : ''}',
                  ),
                  selected: _model.text.isEmpty,
                  onSelected: (_) => _edit(() => _model.text = ''),
                ),
                for (final m in models)
                  ChoiceChip(
                    key: Key('model-option-${m.id}'),
                    label: Text(m.label ?? m.id),
                    selected: _model.text == m.id,
                    onSelected: (_) => _edit(() => _model.text = m.id),
                  ),
                ActionChip(
                  key: const Key('model-option-custom'),
                  label: Text(t.modelCustom),
                  onPressed: () => setState(() => _custom = true),
                ),
              ],
            ),
          // 목록 밖 이름(또는 목록을 모를 때)을 위한 직접 입력.
          if (models == null ||
              _custom ||
              (_model.text.isNotEmpty &&
                  !models.any((m) => m.id == _model.text)))
            TextField(
              key: const Key('model-custom'),
              controller: _model,
              decoration: InputDecoration(
                labelText: t.modelCustom,
                isDense: true,
              ),
              onChanged: (_) => _edit(() {}),
            ),
          const SizedBox(height: 8),
          Text(t.modelEffort, style: Theme.of(context).textTheme.labelMedium),
          Wrap(
            spacing: 6,
            children: [
              ChoiceChip(
                label: Text(t.modelEffortDefault),
                selected: _effort.isEmpty,
                onSelected: (_) => _edit(() => _effort = ''),
              ),
              for (final e in efforts ?? const <String>[])
                ChoiceChip(
                  key: Key('effort-option-$e'),
                  label: Text(e),
                  selected: _effort == e,
                  onSelected: (_) => _edit(() => _effort = e),
                ),
            ],
          ),
          const SizedBox(height: 8),
          if (line == null) Text(
            '${t.modelAgentDefault} $agentDefault',
            key: const Key('model-agent-default'),
          ),
          const SizedBox(height: 4),
          if (line?.kind == 'key') Text(t.modelLineCost, key: const Key('model-line-cost'), style: small),
          Text(t.modelCostNote, style: Theme.of(context).textTheme.bodySmall),
          if (widget.forThread)
            Text(t.modelNextTurn, style: Theme.of(context).textTheme.bodySmall),
          if (widget.thread case final at?)
            Padding(
              padding: const EdgeInsets.only(top: 12),
              child: ThreadDeviceSection(
                key: _device,
                agentId: widget.agentId,
                rootId: at.rootId,
                onChanged: () => setState(() => _deviceFailed = null),
              ),
            ),
            ],
          ))),
          const SizedBox(height: 12),
          if (kept != null)
            Text(t.modelLineResetKeeps.replaceAll('{name}', nameOf(kept)), key: const Key('model-reset-keeps'), style: small),
          if (_deviceFailed case final why?)
            Semantics(
              liveRegion: true,
              child: Text('⚠ $why', key: const Key('thread-device-note'), style: small?.copyWith(color: warningColor(context))),
            ),
          Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: [
              TextButton(
                key: const Key('model-reset'),
                onPressed: _busy ? null : () =>
                    Navigator.of(context)
                        .pop((value: (model: null, effort: null), reset: true, credentialId: null)),
                child: Text(
                  widget.clearsThread ? t.modelClearThread : kept != null || (_device.currentState?.shown ?? false) ? t.modelLineResetOnly : t.modelReset,
                ),
              ),
              const SizedBox(width: 8),
              FilledButton(
                key: const Key('model-apply'),
                onPressed: _busy || (blocked && !_deviceOnly) ? null : () => _apply((
                  value: (
                    model: _model.text.trim().isEmpty
                        ? null
                        : _model.text.trim(),
                    effort: _effort.isEmpty ? null : _effort,
                  ),
                  reset: false,
                  credentialId: line?.id,
                )),
                child: Text(t.modelApply),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// 스레드 머리의 모델 줄(결정 1·A·9·10). 지정이 없으면 `모델 · 모두 기본` 칩 하나로 접힌다.
///
/// 에이전트가 [threadModelSummaryMin] 명 이상이면 에이전트마다 칩을 세우지 않고 **요약 한 줄**
/// (`모델 opus·high 2 · 기본 36 ▾`)로 접는다 — 38명이면 지정된 칩을 찾으려 끝까지 밀어야 했다.
/// 누르면 바텀시트에서 지정된 것부터 보고 바꾼다(디자인 B).
class ThreadModelBar extends StatefulWidget {
  const ThreadModelBar({
    super.key,
    required this.channelId,
    required this.rootId,
    required this.agentIds,
  });
  final String channelId;
  final String rootId;
  final List<String> agentIds;
  @override
  State<ThreadModelBar> createState() => _ThreadModelBarState();
}

/// 이 수 이상이면 모델 줄이 요약 한 줄로 접힌다. 그 밑은 예전처럼 에이전트마다 칩이다.
const int threadModelSummaryMin = 4;

ThreadAgentModel? _rowFor(List<ThreadAgentModel> rows, String id) {
  ThreadAgentModel? row;
  for (final r in rows) {
    if (r.agentId == id) row = r;
  }
  return row;
}

/// 행이 스레드 지정을 갖는가 — 두 축이 다 비면 기본이다.
bool _hasPick(ThreadAgentModel? r) => formatModelPick(r?.model, r?.effort) != null;

/// 요약 칩 글자. 값은 `model·effort` 로 묶어 세고 많은 것부터, 셋보다 많으면 `지정 N종` 으로 접는다.
String threadModelSummaryLabel(
  Strings t,
  List<String> ids,
  List<ThreadAgentModel> rows,
) {
  final counts = <String, int>{};
  var set = 0;
  for (final id in ids) {
    final r = _rowFor(rows, id);
    if (!_hasPick(r)) continue;
    set++;
    final key = [r!.model, r.effort]
        .whereType<String>()
        .where((s) => s.isNotEmpty)
        .join('·');
    counts[key] = (counts[key] ?? 0) + 1;
  }
  if (set == 0) return t.modelSummaryAllDefault;
  final groups = counts.entries.toList()
    ..sort((a, b) => b.value.compareTo(a.value));
  final parts = <String>[
    if (groups.length > 3)
      '${t.modelSummaryKinds.replaceAll('{n}', '${groups.length}')} $set'
    else
      for (final g in groups) '${g.key} ${g.value}',
    if (ids.length - set > 0)
      t.modelSummaryDefaultCount.replaceAll('{n}', '${ids.length - set}'),
  ];
  return '${t.modelSummaryHead} ${parts.join(' · ')}';
}

/// 스레드 칩 하나를 눌렀을 때 — 바텀시트로 고르고 스레드 지정을 바꾼다. 줄과 요약 시트가 같이 쓴다.
Future<void> _pickThreadModel(
  BuildContext context, {
  required String channelId,
  required String rootId,
  required String agentId,
  required String handle,
  ThreadAgentModel? row,
}) async {
  final result = await showAgentModelSheet(
    context,
    agentId: agentId,
    handle: handle,
    current: row == null ? null : (model: row.model, effort: row.effort),
    forThread: true,
    thread: (channelId: channelId, rootId: rootId),
    row: row,
  );
  if (result == null || !context.mounted) return;
  final line = result.reset ? null : result.credentialId;
  final set = context.app.setThreadAgentModel(
    channelId,
    rootId,
    agentId,
    result.reset ? null : result.value.model,
    result.reset ? null : result.value.effort,
    credentialId: line,
  );
  if (line == null) return set;
  // 연결까지 고른 저장은 서버가 거절할 수 있다(권한·옛 서버) — 저장된 것처럼 보이지 않게 알린다.
  final messenger = ScaffoldMessenger.maybeOf(context);
  final failed = context.t.modelLineFailed;
  try {
    await set;
  } on Object {
    messenger?.showSnackBar(SnackBar(content: Text(failed)));
  }
}

class _ThreadModelBarState extends State<ThreadModelBar> {
  bool _open = false;

  @override
  Widget build(BuildContext context) {
    final app = context.app;
    final rows = app.threadAgentModels[widget.rootId];
    if (rows == null) return const SizedBox.shrink();
    final ids = {...widget.agentIds, ...rows.map((r) => r.agentId)}.toList();
    if (ids.isEmpty) return const SizedBox.shrink();
    if (ids.length >= threadModelSummaryMin) return _summary(context, ids, rows);
    return _perAgent(context, ids, rows);
  }

  Widget _summary(
    BuildContext context,
    List<String> ids,
    List<ThreadAgentModel> rows,
  ) {
    final t = context.t;
    final scheme = Theme.of(context).colorScheme;
    return GlassStrip(child: Column(
      key: const Key('thread-models'),
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(12, 6, 12, 6),
          child: Material(
            type: MaterialType.transparency,
            child: InkWell(
              key: const Key('thread-models-summary'),
              borderRadius: BorderRadius.circular(8),
              onTap: () => showModalBottomSheet<void>(
                context: context,
                useRootNavigator: true,
                isScrollControlled: true,
                showDragHandle: true,
                builder: (_) => _ThreadModelsSheet(
                  channelId: widget.channelId,
                  rootId: widget.rootId,
                  agentIds: ids,
                ),
              ),
              child: Container(
                padding: const EdgeInsets.fromLTRB(12, 6, 4, 6),
                decoration: BoxDecoration(
                  border: Border.all(color: scheme.outline),
                  borderRadius: BorderRadius.circular(8),
                ),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Flexible(
                      child: Text(
                        threadModelSummaryLabel(t, ids, rows),
                        key: const Key('thread-models-summary-label'),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        softWrap: false,
                      ),
                    ),
                    Icon(
                      Icons.arrow_drop_down,
                      size: 20,
                      color: scheme.onSurfaceVariant,
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
        _staleWarnings(context, rows),
      ],
    ));
  }

  Widget _perAgent(
    BuildContext context,
    List<String> ids,
    List<ThreadAgentModel> rows,
  ) {
    final t = context.t;
    final app = context.app;
    if (rows.isEmpty && !_open) {
      return GlassStrip(child: Align(
        alignment: Alignment.centerLeft,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(12, 4, 12, 4),
          child: ActionChip(
            key: const Key('thread-models-collapsed'),
            label: Text(t.modelAllDefault),
            onPressed: () => setState(() => _open = true),
          ),
        ),
      ));
    }
    return GlassStrip(child: Column(
      key: const Key('thread-models'),
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        SizedBox(
          height: 48,
          child: ListView(
            scrollDirection: Axis.horizontal,
            padding: const EdgeInsets.symmetric(horizontal: 8),
            children: [
              for (final id in ids)
                Builder(
                  builder: (context) {
                    final row = _rowFor(rows, id);
                    final handle = app.accounts[id]?.handle ?? '';
                    final value = formatModelPick(row?.model, row?.effort);
                    return Padding(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 4,
                        vertical: 6,
                      ),
                      child: _ModelChip(
                        key: Key('thread-model-chip-$handle'),
                        handle: handle,
                        value: value,
                        stale: row?.stale ?? false,
                        threadTail: true,
                        setByAgent: setByAgentHandle(row, app.accounts),
                        onPressed: () => _pickThreadModel(
                          context,
                          channelId: widget.channelId,
                          rootId: widget.rootId,
                          agentId: id,
                          handle: handle,
                          row: row,
                        ),
                      ),
                    );
                  },
                ),
            ],
          ),
        ),
        _staleWarnings(context, rows),
      ],
    ));
  }

  Widget _staleWarnings(BuildContext context, List<ThreadAgentModel> rows) {
    final t = context.t;
    final app = context.app;
    if (!rows.any((r) => r.stale)) return const SizedBox.shrink();
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12),
      child: Wrap(
        key: const Key('thread-models-stale'),
        crossAxisAlignment: WrapCrossAlignment.center,
        spacing: 8,
        children: [
          for (final r in rows.where((r) => r.stale)) ...[
            Text(
              '@${app.accounts[r.agentId]?.handle ?? ''} — ${t.modelStaleDetail.replaceAll('{harness}', r.currentHarness)}',
              style: TextStyle(color: warningColor(context)),
            ),
            TextButton(
              key: Key(
                'thread-model-repick-${app.accounts[r.agentId]?.handle ?? ''}',
              ),
              onPressed: () => _pickThreadModel(
                context,
                channelId: widget.channelId,
                rootId: widget.rootId,
                agentId: r.agentId,
                handle: app.accounts[r.agentId]?.handle ?? '',
              ),
              child: Text(t.modelRepick),
            ),
          ],
        ],
      ),
    );
  }
}

/// 요약 칩을 누르면 열리는 시트 — 머리(`에이전트 38 · 지정 14`), 거르개([지정만 N] / [전체 N]), 줄.
/// 지정된 줄이 먼저, 나머지는 원래 순서다. 줄의 칩은 줄의 것과 같아 여기서도 바꾼다.
class _ThreadModelsSheet extends StatefulWidget {
  const _ThreadModelsSheet({
    required this.channelId,
    required this.rootId,
    required this.agentIds,
  });
  final String channelId;
  final String rootId;
  final List<String> agentIds;
  @override
  State<_ThreadModelsSheet> createState() => _ThreadModelsSheetState();
}

class _ThreadModelsSheetState extends State<_ThreadModelsSheet> {
  bool? _setOnly;

  /// [지정만]에서 기본으로 되돌린 줄은 시트를 닫을 때까지 남긴다 — 고른 줄이 눈앞에서
  /// 사라지면 놀란다(designer 검토 F 작은 것 2, 데스크톱과 같다). 시트가 닫히면 State 와 함께 사라진다.
  final Set<String> _seen = {};

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final rows = app.threadAgentModels[widget.rootId] ?? const <ThreadAgentModel>[];
    final ids = {...widget.agentIds, ...rows.map((r) => r.agentId)}.toList();
    final setIds = [for (final id in ids) if (_hasPick(_rowFor(rows, id))) id];
    _seen.addAll(setIds);
    final listed = [for (final id in ids) if (_seen.contains(id)) id];
    final setOnly = (_setOnly ?? listed.isNotEmpty) && listed.isNotEmpty;
    final shown = setOnly
        ? listed
        : [...listed, ...ids.where((id) => !_seen.contains(id))];
    return ConstrainedBox(
      constraints: BoxConstraints(
        maxHeight: MediaQuery.of(context).size.height * 0.75,
      ),
      child: Column(
        key: const Key('thread-models-sheet'),
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
            child: Text(
              t.modelSummarySheetHeader
                  .replaceAll('{total}', '${ids.length}')
                  .replaceAll('{set}', '${setIds.length}'),
              key: const Key('thread-models-sheet-header'),
              style: Theme.of(context).textTheme.titleMedium,
            ),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
            child: SegmentedButton<bool>(
              key: const Key('thread-models-filter'),
              showSelectedIcon: false,
              segments: [
                ButtonSegment(
                  value: true,
                  label: Text(
                    t.modelFilterSetOnly.replaceAll('{n}', '${setIds.length}'),
                    key: const Key('thread-models-filter-set'),
                  ),
                ),
                ButtonSegment(
                  value: false,
                  label: Text(
                    t.modelFilterAll.replaceAll('{n}', '${ids.length}'),
                    key: const Key('thread-models-filter-all'),
                  ),
                ),
              ],
              selected: {setOnly},
              onSelectionChanged: (s) => setState(() => _setOnly = s.first),
            ),
          ),
          Flexible(
            child: ListView(
              shrinkWrap: true,
              padding: const EdgeInsets.fromLTRB(12, 0, 12, 16),
              children: [
                for (final id in shown)
                  Builder(builder: (context) {
                    final row = _rowFor(rows, id);
                    final handle = app.accounts[id]?.handle ?? '';
                    return Padding(
                      key: Key('thread-models-row-$handle'),
                      padding: const EdgeInsets.symmetric(vertical: 2),
                      child: Row(
                        children: [
                          HarkroomAvatar(id: id, name: handle),
                          const SizedBox(width: 8),
                          Flexible(
                            child: _ModelChip(
                              key: Key('thread-models-sheet-chip-$handle'),
                              handle: handle,
                              value: formatModelPick(row?.model, row?.effort),
                              stale: row?.stale ?? false,
                              threadTail: true,
                              setByAgent: setByAgentHandle(row, app.accounts),
                              onPressed: () => _pickThreadModel(
                                context,
                                channelId: widget.channelId,
                                rootId: widget.rootId,
                                agentId: id,
                                handle: handle,
                                row: row,
                              ),
                            ),
                          ),
                        ],
                      ),
                    );
                  }),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// 칩 꼬리에 적을 "정한 에이전트"(087, 결정 7). 사람이 정했거나 행이 없으면 null(`스레드 지정`).
/// 정한 계정을 모르면 빈 문자열(`에이전트 지정`) — 사람 지정으로 떨어뜨리면 에이전트가 올린 값을 사람이
/// 정한 것으로 읽는다. 데스크톱 `lib/threadModels.ts::setByAgentHandle` 과 같은 규칙이다.
String? setByAgentHandle(
  ThreadAgentModel? row,
  Map<String, AccountView> accounts,
) {
  if (row == null || row.setByKind != 'agent') return null;
  final by = row.setBy;
  return by == null ? '' : (accounts[by]?.handle ?? '');
}

/// 모델 칩 하나 — **세 모양**(designer 검토 6): 지정(강조 면) / 기본(테두리만) / 이어받음(옅은 강조 +
/// `스레드` 꼬리). 무효(stale)는 경고 색 취소선이다. 같은 모양이면 사람은 "이 글이 바꾼다" 와
/// "스레드가 이미 그렇다" 를 구별하지 못한다.
class _ModelChip extends StatelessWidget {
  const _ModelChip({
    super.key,
    required this.handle,
    required this.value,
    required this.onPressed,
    this.inherited = false,
    this.stale = false,
    this.threadTail = false,
    this.setByAgent,
    this.pinned = false,
    this.auto = false,
    this.person = false,
    this.onDeleted,
    this.deleteTooltip,
  });

  /// 고정 멘션 칩이다 — 앞에 📌 를 세운다(× 는 [onDeleted]).
  final bool pinned;

  /// 채널 자동 멘션 칩이다 — 앞에 ⚡ 를 세운다. 고정(📌)과 모양을 가르는 이유: 사람이 부른 것과 채널이
  /// 부르는 것이 같아 보이면 × 가 무엇을 하는지(고정 풀기 / 이번만 빼기) 알 수 없다.
  final bool auto;

  /// 사람이다 — 모델이 없으므로 `@handle` 만 쓴다.
  final bool person;
  final VoidCallback? onDeleted;
  final String? deleteTooltip;

  final String handle;

  /// 이 지정을 **에이전트가** 정했으면 그 handle(087, 결정 7) — 꼬리가 `@lead 지정` 이 된다. 모르면
  /// 빈 문자열(`에이전트 지정`). 사람 지정이면 null(`스레드 지정`).
  final String? setByAgent;
  final String? value;
  final VoidCallback? onPressed;
  final bool inherited;
  final bool stale;
  final bool threadTail;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final scheme = Theme.of(context).colorScheme;
    final set = !person && value != null;
    final tail = set && !stale && (inherited || threadTail)
        ? ' · ${setByAgent == null
              ? t.modelThreadSet
              : setByAgent!.isEmpty
              ? t.modelAgentSetUnknown
              : t.modelAgentSet.replaceAll('{handle}', '@$setByAgent')}'
        : '';
    final Color? bg = stale
        ? null
        : !set
        ? Colors.transparent
        : inherited
        ? scheme.primaryContainer.withValues(alpha: 0.45)
        : scheme.primaryContainer;
    return InputChip(
      backgroundColor: bg,
      side: BorderSide(
        color: stale
            ? warningColor(context)
            : (set ? Colors.transparent : scheme.outline),
      ),
      // 📌 는 줄의 Semantics 이름(`stickyMentionsLabel`)이 이미 말한다 — 아이콘은 읽지 않는다.
      avatar: pinned || auto
          ? ExcludeSemantics(
              child: Icon(
                auto ? Icons.bolt : Icons.push_pin_outlined,
                size: 16,
                color: auto ? scheme.primary : scheme.onSurfaceVariant,
              ),
            )
          : null,
      onDeleted: onDeleted,
      deleteButtonTooltipMessage: deleteTooltip,
      label: Text(
        person ? '@$handle' : '@$handle · ${value ?? t.modelDefault}$tail',
        style: TextStyle(
          decoration: stale ? TextDecoration.lineThrough : null,
          color: stale
              ? warningColor(context)
              : (inherited ? scheme.onSurfaceVariant : null),
          fontWeight: set && !inherited && !stale ? FontWeight.w600 : null,
        ),
      ),
      onPressed: onPressed,
    );
  }
}
