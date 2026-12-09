import 'package:flutter/material.dart';

import '../api/api_client.dart';
import '../api/models.dart';
import '../api/thread_results.dart';
import '../i18n/i18n.dart';
import '../mention/render.dart';
import '../state/app_scope.dart';
import '../ui/states.dart';
import '../ui/tokens.dart';
import 'agent_exchange.dart';

/// s132 E — 스레드 「결과물」 화면. 시안(미리보기)·보고·PR(머지 줄)·카드(물음)만 모아 보인다.
/// 같은 미리보기의 버전들은 한 항목으로 묶고 「v3 · 버전 3개」 표지를 단다(s127 ④와 같은 말).
/// 「자리로」를 누르면 이 화면을 닫으며 그 글을 돌려준다 — 스레드 화면이 그 줄로 굴려 강조한다.

/// 결과물 화면의 갈래 칩.
enum ResultFilter { all, artifact, report, pr, card }

/// 화면에 서는 한 항목. [message] 는 그 항목의 대표 글(미리보기면 가장 높은 버전).
class ResultEntry {
  const ResultEntry({required this.message, required this.kind, this.versions});

  final MessageRow message;
  final ThreadResultKind kind;

  /// 같은 미리보기의 버전이 둘 이상이면 표지.
  final VersionTag? versions;
}

/// 모든 페이지를 받는다 — `hasMore` 가 거짓이 될 때까지 `nextBefore` 로 앞 페이지를 잇는다(천장 없음).
/// 받은 행은 오름차순으로 돌려준다.
Future<List<ThreadResultRow>> fetchAllThreadResults(ApiClient api, String channelId, String rootId, {int limit = 100}) async {
  final pages = <List<ThreadResultRow>>[];
  int? before;
  final seen = <int>{};
  while (true) {
    final page = await api.threadResults(channelId, rootId, before: before, limit: limit);
    pages.add(page.rows);
    final next = page.nextBefore;
    // 커서가 없거나 제자리면 멈춘다(무한 루프 막이).
    if (!page.hasMore || next == null || !seen.add(next)) break;
    before = next;
  }
  return [for (final p in pages.reversed) ...p];
}

/// 미리보기 버전을 artifactId 로 묶는다. 다른 갈래는 한 줄 한 항목. 결과는 오름차순(묶인 항목은 최신 버전 자리).
List<ResultEntry> groupThreadResults(List<ThreadResultRow> rows) {
  final byArtifact = <String, List<ThreadResultRow>>{};
  for (final r in rows) {
    if (r.kind == ThreadResultKind.artifact && r.artifacts.isNotEmpty) {
      byArtifact.putIfAbsent(r.artifacts.first.artifactId, () => []).add(r);
    }
  }
  final out = <ResultEntry>[];
  for (final r in rows) {
    if (r.kind == ThreadResultKind.artifact && r.artifacts.isNotEmpty) {
      final group = byArtifact[r.artifacts.first.artifactId]!;
      var best = group.first;
      for (final g in group) {
        if (g.artifacts.first.version >= best.artifacts.first.version) best = g;
      }
      if (!identical(best, r)) continue;
      out.add(ResultEntry(
        message: r.message,
        kind: r.kind,
        versions: group.length > 1 ? (version: best.artifacts.first.version, count: group.length) : null,
      ));
    } else {
      out.add(ResultEntry(message: r.message, kind: r.kind));
    }
  }
  return out;
}

final _linkRe = RegExp(r'(?:https?|harkroom)://\S+');
final _markRe = RegExp(r'\*\*|`');
final _leadMentionRe = RegExp(r'^(?:(?:<@[^>\s]+>|@[^\s,:]+)[\s,:]*)+');
final _spaceRe = RegExp(r'[ \t]+');

/// 사람에게 보일 한 줄로 다듬는다(designer s132 E 1) — 링크는 「↗」 하나로, 마크다운 `**`·백틱은 뗀다.
/// [dropLeadMention] 이면 줄 맨 앞의 멘션도 뗀다(제목용). 찾기는 원문으로 하므로 여기서만 다듬는다.
String cleanResultText(String text, {bool dropLeadMention = false}) {
  var s = text.replaceAll(_linkRe, '↗').replaceAll(_markRe, '');
  if (dropLeadMention) s = s.replaceFirst(_leadMentionRe, '');
  return s.split('\n').map((l) => l.replaceAll(_spaceRe, ' ').trim()).where((l) => l.isNotEmpty).join('\n');
}

/// 항목의 이름 — 미리보기 제목, 없으면 첨부 이름, 없으면 본문 첫 줄.
/// [shown] 은 `displayBody` 를 거친 본문(`<@id>` → `@handle`)이다 — 주면 그것으로 제목을 만든다.
String resultEntryName(ResultEntry e, {String? shown}) {
  final a = artifactOf(e.message);
  if (a != null) {
    final title = a.latestTitle ?? a.title;
    if (title.isNotEmpty) return title;
  }
  for (final att in e.message.attachments) {
    if (att.filename.isNotEmpty) return att.filename;
  }
  final raw = (shown ?? e.message.body).trim();
  final nl = raw.indexOf('\n');
  final first = nl < 0 ? raw : raw.substring(0, nl);
  final clean = cleanResultText(first, dropLeadMention: true);
  return clean.isNotEmpty ? clean : first;
}

bool _kindMatches(ResultFilter f, ThreadResultKind k) => switch (f) {
      ResultFilter.all => true,
      ResultFilter.artifact => k == ThreadResultKind.artifact,
      ResultFilter.report => k == ThreadResultKind.report,
      ResultFilter.pr => k == ThreadResultKind.merge,
      ResultFilter.card => k == ThreadResultKind.ask,
    };

/// 갈래 칩과 글 찾기(이름·본문, 대소문자 무시)로 거른다.
List<ResultEntry> filterThreadResults(List<ResultEntry> entries, String query, ResultFilter filter) {
  final q = query.trim().toLowerCase();
  return entries
      .where((e) =>
          _kindMatches(filter, e.kind) &&
          (q.isEmpty || resultEntryName(e).toLowerCase().contains(q) || e.message.body.toLowerCase().contains(q)))
      .toList(growable: false);
}

String _filterLabel(Strings t, ResultFilter f) => switch (f) {
      ResultFilter.all => t.resultsFilterAll,
      ResultFilter.artifact => t.resultsFilterArtifact,
      ResultFilter.report => t.resultsFilterReport,
      ResultFilter.pr => t.resultsFilterPr,
      ResultFilter.card => t.resultsFilterCard,
    };

/// 줄 앞 표지 — 칩(복수형)과 따로 단수 낱말을 쓴다(designer s132 E 3).
String _kindLabel(Strings t, ThreadResultKind k) => switch (k) {
      ThreadResultKind.artifact => t.resultsLabelArtifact,
      ThreadResultKind.report => t.resultsLabelReport,
      ThreadResultKind.merge => t.resultsLabelPr,
      ThreadResultKind.ask => t.resultsLabelCard,
    };

/// 결과물 화면. 「자리로」는 `Navigator.pop(context, message)` 로 그 글을 돌려준다.
class ThreadResultsScreen extends StatefulWidget {
  const ThreadResultsScreen({super.key, required this.channelId, required this.rootId});

  final String channelId;
  final String rootId;

  @override
  State<ThreadResultsScreen> createState() => _ThreadResultsScreenState();
}

class _ThreadResultsScreenState extends State<ThreadResultsScreen> {
  Future<List<ThreadResultRow>>? _load;
  final _query = TextEditingController();
  ResultFilter _filter = ResultFilter.all;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _load ??= _fetch();
  }

  Future<List<ThreadResultRow>> _fetch() {
    final api = AppScope.read(context).api;
    if (api == null) return Future.error(StateError('no session'));
    return fetchAllThreadResults(api, widget.channelId, widget.rootId);
  }

  @override
  void dispose() {
    _query.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    return Scaffold(
      appBar: AppBar(title: Text(t.resultsTitle)),
      body: FutureBuilder<List<ThreadResultRow>>(
        future: _load,
        builder: (context, snap) {
          if (snap.connectionState != ConnectionState.done) return const LoadingSkeleton(rows: 4);
          if (snap.hasError) {
            return FailedState(title: t.resultsLoadFailed, onRetry: () => setState(() => _load = _fetch()));
          }
          final rows = snap.data ?? const <ThreadResultRow>[];
          if (rows.isEmpty) return EmptyState(title: t.resultsEmpty);
          final app = context.app;
          final answered = answeredResults([...?app.threads[widget.rootId], ...rows.map((r) => r.message)], (id) {
            final a = app.accounts[id];
            return a != null && !a.isAgent;
          });
          final entries = filterThreadResults(groupThreadResults(rows), _query.text, _filter).reversed.toList();
          return Column(
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 8, HarkroomSize.gutter, 4),
                child: TextField(
                  key: const Key('results-search'),
                  controller: _query,
                  onChanged: (_) => setState(() {}),
                  decoration: InputDecoration(
                    isDense: true,
                    prefixIcon: const Icon(Icons.search, size: 18),
                    hintText: t.resultsSearchHint,
                  ),
                ),
              ),
              SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter),
                child: Row(
                  children: [
                    for (final f in ResultFilter.values)
                      Padding(
                        padding: const EdgeInsets.only(right: 6),
                        child: ChoiceChip(
                          key: Key('results-filter-${f.name}'),
                          label: Text(_filterLabel(t, f)),
                          selected: _filter == f,
                          onSelected: (_) => setState(() => _filter = f),
                        ),
                      ),
                  ],
                ),
              ),
              Expanded(
                child: entries.isEmpty
                    ? EmptyState(title: t.resultsNoMatch)
                    : ListView.separated(
                        itemCount: entries.length,
                        separatorBuilder: (_, _) => Divider(height: 1, color: k.border),
                        itemBuilder: (context, i) => _ResultTile(
                    entry: entries[i],
                    shown: displayBody(entries[i].message, app.accounts,
                        unknownMention: t.mentionUnknown, unknownAccount: t.systemAccountUnknown, t: t),
                    answer: answered[entries[i].message.id],
                  ),
                      ),
              ),
            ],
          );
        },
      ),
    );
  }
}

class _ResultTile extends StatelessWidget {
  const _ResultTile({required this.entry, required this.shown, this.answer});

  final ResultEntry entry;
  /// `displayBody` 를 거친 본문 — 제목·미리보기가 이것을 다듬어 쓴다.
  final String shown;
  final ({String? label})? answer;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final m = entry.message;
    final tag = entry.versions;
    final name = resultEntryName(entry, shown: shown);
    final body = cleanResultText(shown);
    return Padding(
      key: Key('result-entry-${m.id}'),
      padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 8, 8, 8),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  '${_kindLabel(t, entry.kind)} · $name',
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600, color: k.fg),
                ),
                if (body.isNotEmpty && body != name)
                  Text(body, maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 13, color: k.fgMuted)),
                if (tag != null || answer != null)
                  ResultFooterText(key: Key('result-tail-${m.id}'), tag: tag, answer: answer),
              ],
            ),
          ),
          TextButton(
            key: Key('result-jump-${m.id}'),
            onPressed: () => Navigator.of(context).pop(m),
            child: Text(t.resultsJump),
          ),
        ],
      ),
    );
  }
}

/// 결과 아래 작은 한 줄 — 「v3 · 버전 3개」(흐린 색) · 「✓답함 · 라벨」(강조색). 길면 한 줄에서 말줄임(n4).
/// 버전 표지는 강조색을 받지 않는다 — 답한 부분만(n5, 데스크톱과 같다).
class ResultFooterText extends StatelessWidget {
  const ResultFooterText({super.key, this.tag, this.answer});

  final VersionTag? tag;
  final ({String? label})? answer;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final a = answer;
    return Text.rich(
      TextSpan(children: [
        if (tag != null) TextSpan(text: t.resultVersions(tag!.version, tag!.count)),
        if (tag != null && a != null) const TextSpan(text: ' · '),
        if (a != null)
          TextSpan(
            text: a.label == null ? t.resultAnswered : t.resultAnsweredWith(a.label!),
            style: TextStyle(color: k.accentText),
          ),
      ]),
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: TextStyle(fontSize: 11, color: k.fgSubtle),
    );
  }
}
