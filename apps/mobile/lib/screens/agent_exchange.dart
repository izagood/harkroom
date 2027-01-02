import 'dart:math';

import '../api/ask.dart' show askTextOptionId;
import '../api/models.dart';
import '../mention/mention.dart';

/// 에이전트끼리 주고받은 글을 접는 **판정** — 데스크톱 `packages/desktop/src/lib/agentExchange.ts`
/// (`groupAgentExchanges`·`addressesHuman`·`firstLine` …)와 진행 묶음 `progressGroup.ts` 의 포팅이다.
///
/// **무엇이 접히는지는 데스크톱과 1:1 이어야 한다** — 같은 스레드가 두 화면에서 다르게 접히면
/// 한쪽에서 본 「내 차례」가 다른 쪽에서 사라진다. 그래서 판정을 새로 짜지 않고 그대로 옮기고,
/// 데스크톱이 뽑은 표(`packages/desktop/test/fixtures/exchangeFoldCases.json`)를 양쪽 시험이
/// 같이 읽는다(`test/agent_exchange_contract_test.dart`). 멘션 계약(`mentionCases.json`)과 같은 판례다.
///
/// 판정의 **이유**는 원본 주석에 있다 — 여기에 다시 적지 않는다(두 벌이 되면 한쪽이 낡는다).
/// 데스크톱 판정을 고치면 표를 다시 뽑고 이 파일을 함께 고친다.
///
/// 원본과 일부러 다르게 읽는 것은 없다. 특히 ask·실패·위임 meta 는 모바일 카드용 관대한 판독기
/// (`AskMeta.read` 등)를 쓰지 **않는다** — 그것들은 모르는 모양을 「사람 아무나」로 떨어뜨리는데,
/// 원본(`readAskMeta`)은 그때 선택이 아닌 것으로 친다. 판독이 다르면 접히는 글이 갈라진다.
sealed class FoldSlot {
  const FoldSlot();
}

/// 메시지 하나.
class FoldMessage extends FoldSlot {
  const FoldMessage(this.message);
  final MessageRow message;
}

/// 같은 저자의 이어진 진행 묶음. [endedAt] 은 같은 저자의 다음 비진행 말이 온 시각 — 아직 돌면 `null`.
class FoldProgress extends FoldSlot {
  FoldProgress(this.messages);
  final List<MessageRow> messages;
  DateTime? endedAt;
}

/// 접힌 주고받기. [items] 는 말과 진행 묶음이 원래 순서로, [messages] 는 그중 말(예약 줄 포함)만.
class FoldExchange extends FoldSlot {
  const FoldExchange({required this.messages, required this.items, this.lane = false});
  final List<MessageRow> messages;
  final List<FoldSlot> items;

  /// 서버 칸 표지(`lane == 'work'`)로 접은 작업 로그 구간인가(CL-6, 원본 `lane`). 참이면 접힌 줄이
  /// 「작업 로그 N줄」 띠로 서고, 참여자는 [laneParticipants] 순서다.
  final bool lane;

  /// 구간이 담은 행 전부(진행 포함) — 원본 `exchangeRows`.
  List<MessageRow> get rows => [
        for (final it in items)
          ...switch (it) {
            FoldMessage(:final message) => [message],
            FoldProgress(:final messages) => messages,
            FoldExchange() => const <MessageRow>[],
          },
      ];
}

/// 원본 `groupProgress` — 연속된 진행을 저자별로 묶고, 같은 저자의 다음 비진행 말로 닫는다.
List<FoldSlot> groupProgress(List<MessageRow> messages) {
  final slots = <FoldSlot>[];
  final open = <String, FoldProgress>{};
  for (final m in messages) {
    // 서버가 세운 알림 줄은 글쓴이의 말도 진행도 아니다 — 묶음에 넣지 않고, 열린 묶음을 끝내지도 않는다.
    if (m.isServerLine) {
      slots.add(FoldMessage(m));
      continue;
    }
    if (m.kind != MessageKind.progress) {
      final prev = open.remove(m.authorId);
      if (prev != null) prev.endedAt = m.createdAt;
      slots.add(FoldMessage(m));
      continue;
    }
    final last = slots.isEmpty ? null : slots.last;
    if (last is FoldProgress && last.messages.first.authorId == m.authorId) {
      last.messages.add(m);
    } else {
      final prev = open[m.authorId];
      if (prev != null) prev.endedAt = m.createdAt;
      final slot = FoldProgress([m]);
      open[m.authorId] = slot;
      slots.add(slot);
    }
  }
  return slots;
}

/// 원본 `isSpeech` — 진행과 예약 줄은 세는 말이 아니다.
bool isExchangeSpeech(MessageRow m) => m.kind != MessageKind.progress && m.kind != MessageKind.wake;

/// 원본 `groupAgentExchanges`. [rootId] 는 스레드의 루트 id — 루트는 접지 않는다.
List<FoldSlot> groupAgentExchanges(
  List<FoldSlot> slots,
  bool Function(String accountId) isAgent, {
  String? rootId,
}) {
  final out = <FoldSlot>[];
  var run = <FoldSlot>[];
  var turnOpen = false;
  final answered = <String>{};
  // 지금 모으는 구간에 서버가 작업 로그 칸(`work`)으로 찍은 글이 있는가.
  var laneRun = false;

  void flush({bool atEnd = false}) {
    if (run.isEmpty) {
      laneRun = false;
      return;
    }
    final tail = <FoldSlot>[];
    if (atEnd) {
      while (run.isNotEmpty) {
        final last = run.last;
        if (last is! FoldProgress || last.endedAt != null) break;
        tail.insert(0, run.removeLast());
      }
    }
    final messages = [for (final it in run) if (it is FoldMessage) it.message];
    final speech = messages.where(isExchangeSpeech).toList();
    final authors = {for (final m in speech) m.authorId};
    if (laneRun && messages.any((m) => m.lane == 'work')) {
      // 칸 표지로 접는 구간 — 말 한 줄·혼잣말도 접는다(서버 판정이라 문턱이 없다).
      out.add(FoldExchange(messages: messages, items: run, lane: true));
    } else if (authors.length >= 2 && speech.length >= 2) {
      out.add(FoldExchange(messages: messages, items: run));
    } else {
      out.addAll(run);
    }
    out.addAll(tail);
    run = <FoldSlot>[];
    laneRun = false;
  }

  for (final slot in slots) {
    if (slot is! FoldMessage) {
      run.add(slot);
      continue;
    }
    final m = slot.message;

    if (m.id == rootId) {
      flush();
      // 사람이 쓴 루트는 사람의 발화다 — 기준선을 연다(원본 주석, 2026-10-13).
      if (!isAgent(m.authorId)) {
        turnOpen = true;
        answered.clear();
      }
      out.add(slot);
      continue;
    }
    // 서버가 세운 알림 줄은 사람이 읽을 소식이다 — 접지 않고, 누구의 답으로도 세지 않는다.
    if (m.isServerLine) {
      flush();
      out.add(slot);
      continue;
    }
    // s127 — 결과는 언제나 채팅 칸에 선다(원본 `isResult` 분기). 띠가 그 자리에서 둘로 갈라진다.
    // 칸 표지가 없는 옛 글은 예전 규칙 04 로 둔다 — 공유 계약 표(표지 없는 글뿐)의 「답한·닫힌 선택도 접힌다」를 지킨다.
    if (m.lane != null && isAgent(m.authorId) && isBandResult(m)) {
      flush();
      answered.add(m.authorId);
      out.add(slot);
      continue;
    }
    // 서버 칸 표지가 있으면 그것을 따른다(CL-5·CL-6). 표지 없는 옛 글만 아래 규칙 04 로 간다.
    if (m.lane == 'work' && isAgent(m.authorId)) {
      // 표지 없는 옛 run 은 첫 표지 글에서 끊는다(원본 ⑥ nit n1).
      if (!laneRun && run.any((it) => it is FoldMessage && it.message.lane == null)) flush();
      if (_isDelegation(m.meta)) {
        turnOpen = false;
        answered.clear();
      }
      laneRun = true;
      run.add(slot);
      continue;
    }
    if (m.lane == 'human' && isAgent(m.authorId)) {
      flush();
      answered.add(m.authorId);
      out.add(slot);
      continue;
    }
    if (!isAgent(m.authorId)) {
      flush();
      turnOpen = true;
      answered.clear();
      out.add(slot);
      continue;
    }
    if (m.kind == MessageKind.wake) {
      run.add(slot);
      continue;
    }
    if (_isDelegation(m.meta)) {
      flush();
      turnOpen = false;
      answered.clear();
      out.add(slot);
      continue;
    }
    final firstAnswer = turnOpen && !answered.contains(m.authorId);
    if (_addressesHuman(m, isAgent) || firstAnswer) {
      flush();
      answered.add(m.authorId);
      out.add(slot);
      continue;
    }
    run.add(slot);
  }
  flush(atEnd: true);
  return out;
}

/// 원본 `addressesHuman` — 실패, 사람에게 온 미답 선택, 사람 계정을 멘션한 말(코드·인용 밖).
bool _addressesHuman(MessageRow m, bool Function(String) isAgent) {
  final meta = m.meta;
  // readFailureMeta: retryable 이 boolean 이어야 실패로 읽는다.
  if (meta['kind'] == 'failure' && meta['failure'] is Map && (meta['failure']! as Map)['retryable'] is bool) {
    return true;
  }
  final ask = _readAsk(meta);
  if (ask != null && ask['answeredWith'] == null && ask['closedAt'] == null && _askToPerson(meta, ask)) {
    return true;
  }
  return _mentionedIds(mentionScanText(m.body)).any((id) => id != m.authorId && !isAgent(id));
}

/// 원본 `askToPerson` — 사람 아무나 앞 카드이거나, 요청한 사람 앞 막힘 카드(`stuckCard`)다.
bool _askToPerson(Map<String, Object?> meta, Map<Object?, Object?> ask) =>
    (ask['to']! as Map)['kind'] == 'human' || meta['stuckCard'] is Map;

/// 원본 `readAskMeta` 의 판정 — 선택지 2~5개, 각 id·label 이 문자열, 수신자 human/account.
Map<Object?, Object?>? _readAsk(Map<String, Object?> meta) {
  if (meta['kind'] != 'ask') return null;
  final ask = meta['ask'];
  if (ask is! Map) return null;
  final options = ask['options'];
  if (options is! List) return null;
  if (options.length < 2 || options.length > 5) return null;
  if (!options.every((o) => o is Map && o['id'] is String && o['label'] is String)) return null;
  final to = ask['to'];
  if (to is! Map || (to['kind'] != 'human' && to['kind'] != 'account')) return null;
  if (to['kind'] == 'account' && to['accountId'] is! String) return null;
  return ask;
}

/// 원본 `readDelegationMeta` 가 null 이 아닌가 — `to` 가 배열이어야 위임이다.
bool _isDelegation(Map<String, Object?> meta) {
  if (meta['kind'] != 'delegation') return false;
  final d = meta['delegation'];
  return d is Map && d['to'] is List;
}

/// 원본 `MENTION_TOKEN_PATTERN` — 정규화된 본문의 `<@uuid>` 토큰.
final RegExp _mentionToken = RegExp(r'<@([0-9a-f-]{36})>');

List<String> _mentionedIds(String body) =>
    {for (final m in _mentionToken.allMatches(body)) if (m[1] != null) m[1]!}.toList(growable: false);

/// 원본 `laneParticipants` — 작업 로그 띠의 참여자. 말한 줄이 많은 순(같으면 처음 나온 순).
List<String> laneParticipants(List<MessageRow> messages) {
  final count = <String, int>{};
  for (final m in messages) {
    if (isExchangeSpeech(m)) count[m.authorId] = (count[m.authorId] ?? 0) + 1;
  }
  final first = exchangeParticipants(messages);
  return [...first]..sort((a, b) {
      final d = count[b]! - count[a]!;
      return d != 0 ? d : first.indexOf(a) - first.indexOf(b);
    });
}

/// 원본 `exchangeParticipants` — 말한 쪽만, 등장 순서대로.
List<String> exchangeParticipants(List<MessageRow> messages) {
  final seen = <String>[];
  for (final m in messages) {
    if (isExchangeSpeech(m) && !seen.contains(m.authorId)) seen.add(m.authorId);
  }
  return seen;
}

/// 원본 `EXCHANGE_CONCLUSION_MAX`.
const int exchangeConclusionMax = 40;

enum ExchangeConclusionSource { ask, report }

class ExchangeConclusion {
  const ExchangeConclusion(this.source, this.text);
  final ExchangeConclusionSource source;
  final String text;
}

/// 원본 `exchangeConclusion` — 뒤에서부터, 답한 선택의 label 또는 보고의 첫 확인.
ExchangeConclusion? exchangeConclusion(List<MessageRow> messages) {
  for (var i = messages.length - 1; i >= 0; i -= 1) {
    final meta = messages[i].meta;
    final ask = _readAsk(meta);
    final answeredWith = ask?['answeredWith'];
    if (ask != null && answeredWith != null) {
      // 직접 쓴 답은 그 글이 결론이다.
      final written = ask['answeredText'];
      if (answeredWith == '__text__' && written is String) {
        return ExchangeConclusion(ExchangeConclusionSource.ask, _clamp(written));
      }
      for (final o in ask['options']! as List) {
        if ((o as Map)['id'] == answeredWith) {
          return ExchangeConclusion(ExchangeConclusionSource.ask, _clamp(o['label']! as String));
        }
      }
    }
    // readReportMeta: checks 가 비지 않은 문자열 배열일 때만.
    final checks = _reportChecks(meta);
    if (checks != null) return ExchangeConclusion(ExchangeConclusionSource.report, _clamp(checks.first));
  }
  return null;
}

List<String>? _reportChecks(Map<String, Object?> meta) {
  if (meta['kind'] != 'report') return null;
  final report = meta['report'];
  if (report is! Map) return null;
  final checks = report['checks'];
  if (checks is! List || checks.isEmpty || !checks.every((c) => c is String && c.isNotEmpty)) return null;
  return checks.cast<String>();
}

String _clamp(String text) {
  final flat = text.replaceAll(RegExp(r'\s+'), ' ').trim();
  return flat.length > exchangeConclusionMax ? '${flat.substring(0, exchangeConclusionMax)}…' : flat;
}

/// 원본 `ExchangeLastLine` — 결론이 없는 구간의 마지막 말 한 줄. [text] 와 [attachments] 중 하나만 있다.
class ExchangeLastLine {
  const ExchangeLastLine(this.authorId, {this.text, this.attachments});
  final String authorId;
  final String? text;
  final int? attachments;
}

/// 원본 `exchangeLastLine`. [display] 는 토큰을 `@handle` 로 바꾼 본문을 준다.
ExchangeLastLine? exchangeLastLine(List<MessageRow> messages, String Function(MessageRow) display) {
  for (var i = messages.length - 1; i >= 0; i -= 1) {
    final m = messages[i];
    if (!isExchangeSpeech(m)) continue;
    final text = firstLine(display(m));
    if (text.isNotEmpty) return ExchangeLastLine(m.authorId, text: _clamp(text));
    final n = m.attachments.length;
    return n > 0 ? ExchangeLastLine(m.authorId, attachments: n) : null;
  }
  return null;
}

const int _firstLineScanMax = 500;
final RegExp _fence = RegExp(r'^\s*(```|~~~)');
final RegExp _quote = RegExp(r'^\s*>');
final RegExp _rule = RegExp(r'^\s*([-*_])(?:\s*\1){2,}\s*$');
final RegExp _headMentions = RegExp(r'^\s*(?:@[^\s@,]+[\s,]*)+');
final RegExp _spaces = RegExp(r'\s+');

/// 원본 `firstLine` — 머리 멘션·코드·인용·가로줄·표 구분 행을 건너뛴 읽을 첫 줄.
String firstLine(String body) {
  var inFence = false;
  var head = true;
  for (final whole in body.split('\n')) {
    final raw = whole.length > _firstLineScanMax ? whole.substring(0, _firstLineScanMax) : whole;
    if (_fence.hasMatch(raw)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    if (_quote.hasMatch(raw)) continue;
    if (_rule.hasMatch(raw)) continue;
    if (_isTableRule(raw)) continue;
    final rest = head ? raw.replaceFirst(_headMentions, '') : raw;
    final line = _stripMarkdown(_tableCells(rest)).replaceAll(_spaces, ' ').trim();
    if (line.isNotEmpty) return line;
    if (rest.trim().isNotEmpty) head = false;
  }
  return '';
}

bool _isTableRule(String line) =>
    line.contains('|') && line.contains('-') && line.replaceAll(RegExp(r'[\s|:-]'), '').isEmpty;

String _tableCells(String line) {
  if (!line.trimLeft().startsWith('|')) return line;
  return line.split('|').map((c) => c.trim()).where((c) => c.isNotEmpty).join(' · ');
}

String _stripMarkdown(String line) => line
    .replaceAllMapped(RegExp(r'!?\[([^\]]*)\]\([^)]*\)'), (m) => m[1]!)
    .replaceFirst(RegExp(r'^\s{0,3}#{1,6}\s+'), '')
    .replaceFirst(RegExp(r'^\s*(?:[-*+]|\d+[.)])\s+'), '')
    .replaceFirst(RegExp(r'^\s*\|'), '')
    .replaceAll(RegExp(r'(\*\*|__|~~|`)'), '')
    .replaceAllMapped(RegExp(r'(^|\s)[*_](\S)'), (m) => '${m[1]}${m[2]}')
    .replaceAllMapped(RegExp(r'(\S)[*_](?=\s|$)'), (m) => m[1]!);

/// 원본 `laneBoundaryId`(lib/laneBoundary.ts) — 스레드의 **옛/새 경계 줄**이 설 자리: 표지 없는 옛 글 뒤에 오는
/// 첫 칸 표지(`lane`) 글의 id. 옛 글만 있거나 처음부터 표지가 붙은 스레드는 `null` 이다.
String? laneBoundaryId(Iterable<MessageRow> thread) {
  var sawOld = false;
  for (final m in thread) {
    if (m.lane == null) {
      sawOld = true;
      continue;
    }
    return sawOld ? m.id : null;
  }
  return null;
}

/// 작업 로그 한 줄의 종류 — 원본 `laneRowKind`(components/LaneLogList.tsx).
enum LaneRowKind { delegation, report, progress, wake, merge, system, post }

LaneRowKind laneRowKind(MessageRow m) {
  if (m.kind == MessageKind.progress) return LaneRowKind.progress;
  if (m.kind == MessageKind.wake) return LaneRowKind.wake;
  if (m.kind == MessageKind.system) {
    // 머지 결과 줄은 서버가 `meta.i18n` 키(`system.merge.merged*`)를 싣는다 — 본문 글자로 짐작하지 않는다.
    final tag = m.meta['i18n'];
    final key = tag is Map ? tag['key'] : null;
    return key is String && key.startsWith('system.merge.merged') ? LaneRowKind.merge : LaneRowKind.system;
  }
  if (_isDelegation(m.meta)) return LaneRowKind.delegation;
  if (_reportChecks(m.meta) != null) return LaneRowKind.report;
  return LaneRowKind.post;
}

/// 위임 글의 받는 쪽(원본 `readDelegationMeta(m.meta)?.to`) — 문자열만 남긴다.
List<String> laneDelegationTo(MessageRow m) {
  if (!_isDelegation(m.meta)) return const [];
  final to = (m.meta['delegation']! as Map)['to']! as List;
  return [for (final x in to) if (x is String) x];
}

/// 이 줄 수 이상인 구간은 띠에 기간·종류 수를 싣고, 펼치면 **1시간 묶음**으로 한 번 더 접는다(원본 `LANE_HOUR_GROUP_MIN`).
const int laneHourGroupMin = 50;

/// 한 시간 묶음이 이보다 길면 앞 [laneHourPage] 줄만 그리고 「N줄 더」를 둔다.
const int laneHourPageMin = 40;
const int laneHourPage = 20;

/// 띠·묶음 머리에 세는 종류 — 사람이 신경 쓸 것만(진행·예약은 뺀다).
const List<LaneRowKind> laneCountedKinds = [LaneRowKind.delegation, LaneRowKind.report, LaneRowKind.merge];

/// 종류별 수(0인 종류는 뺀다) — 원본 `laneKindCounts`.
List<(LaneRowKind, int)> laneKindCounts(Iterable<MessageRow> rows) {
  final n = <LaneRowKind, int>{};
  for (final m in rows) {
    final k = laneRowKind(m);
    n[k] = (n[k] ?? 0) + 1;
  }
  return [for (final k in laneCountedKinds) if ((n[k] ?? 0) > 0) (k, n[k]!)];
}

/// s127 — 머지 결과 줄인가(원본 `isMergeLine`) — `meta.merge` 또는 `system.merge.merged*` 키.
bool isMergeLine(MessageRow m) => m.meta['merge'] != null || laneRowKind(m) == LaneRowKind.merge;

/// 미리보기(아티팩트) 첨부의 버전 표지(원본 `artifactOf`) — 없으면 `null`.
ArtifactRef? artifactOf(MessageRow m) {
  for (final a in m.attachments) {
    if (a.artifact != null) return a.artifact;
  }
  return null;
}

bool _isFailure(Map<String, Object?> meta) =>
    meta['kind'] == 'failure' && meta['failure'] is Map && (meta['failure']! as Map)['retryable'] is bool;

/// s127 — **결과**인가(원본 `isResult`): 미리보기 카드, 사람에게 온 선택 카드, 머지 줄, 실패. 띠에 접히지 않는다.
bool isBandResult(MessageRow m) {
  if (artifactOf(m) != null) return true;
  if (_isFailure(m.meta)) return true;
  if (isMergeLine(m)) return true;
  final ask = _readAsk(m.meta);
  return ask != null && _askToPerson(m.meta, ask);
}

/// 접힌 띠의 칩 — 띠 안에 든 미리보기·머지·카드 수(원본 `bandChips`).
typedef BandChips = ({int previews, int merges, int cards});

BandChips bandChips(Iterable<MessageRow> rows) {
  var previews = 0, merges = 0, cards = 0;
  for (final m in rows) {
    if (artifactOf(m) != null) {
      previews += 1;
    } else if (isMergeLine(m)) {
      merges += 1;
    } else if (_readAsk(m.meta) != null) {
      cards += 1;
    }
  }
  return (previews: previews, merges: merges, cards: cards);
}

/// 같은 미리보기의 최신 카드에 붙는 표지 — 「v3 · 버전 3개」.
typedef VersionTag = ({int version, int count});

/// s127 ④ — 원본 `collapseArtifactVersions`. 같은 `artifactId` 의 옛 버전 카드는 띠로 옮기고(바로 앞 띠가
/// 있으면 합친다), 최신 카드에 버전 표지를 단다. 버전은 그 카드 자체의 것(designer A n1), 개수는 이 스레드에 받은 것만.
({List<FoldSlot> slots, Map<String, VersionTag> tags}) collapseArtifactVersions(List<FoldSlot> slots) {
  final lastOf = <String, String>{};
  final count = <String, int>{};
  for (final s in slots) {
    if (s is! FoldMessage) continue;
    final a = artifactOf(s.message);
    if (a == null) continue;
    lastOf[a.artifactId] = s.message.id;
    count[a.artifactId] = (count[a.artifactId] ?? 0) + 1;
  }
  final tags = <String, VersionTag>{};
  final out = <FoldSlot>[];
  void pushBand(FoldExchange band) {
    final prev = out.isEmpty ? null : out.last;
    if (prev is FoldExchange && prev.lane) {
      out[out.length - 1] = FoldExchange(
        messages: [...prev.messages, ...band.messages],
        items: [...prev.items, ...band.items],
        lane: true,
      );
    } else {
      out.add(band);
    }
  }

  for (final s in slots) {
    if (s is FoldMessage) {
      final a = artifactOf(s.message);
      if (a != null && (count[a.artifactId] ?? 0) > 1) {
        if (lastOf[a.artifactId] == s.message.id) {
          tags[s.message.id] = (version: a.version, count: count[a.artifactId]!);
          out.add(s);
        } else {
          pushBand(FoldExchange(messages: [s.message], items: [s], lane: true));
        }
        continue;
      }
    }
    if (s is FoldExchange && s.lane) {
      pushBand(s);
      continue;
    }
    out.add(s);
  }
  return (slots: out, tags: tags);
}

final RegExp _messageLink = RegExp(r'harkroom://message/([0-9A-Za-z_-]+)');

/// s127 ⑤ — 원본 `answeredResults`: 사람이 답한 선택 카드의 물음(본문·`prompt`)이 `harkroom://message/<id>` 로
/// 가리킨 **미리보기 글**과 고른 선택지 라벨(글로 답했으면 `null`).
///
/// 답의 뜻은 판정하지 않는다(security #3021 막음 1) — 「거절」·글 답도 있으니 「승인됨」이 아니라 고른 라벨을 그대로
/// 보인다. 답한 이(`answeredBy`)가 사람일 때만, 가리킨 글이 미리보기일 때만 붙는다(designer 1 — 「근거:」 링크로
/// 가리킨 보고·판정 글에는 붙지 않는다). 같은 글을 여러 카드가 가리키면 나중 카드의 답이 선다.
Map<String, ({String? label})> answeredResults(Iterable<MessageRow> rows, bool Function(String accountId) isHuman) {
  final list = rows.toList();
  final byId = {for (final r in list) r.id: r};
  final out = <String, ({String? label})>{};
  for (final m in list) {
    final ask = _readAsk(m.meta);
    if (ask == null) continue;
    final chose = ask['answeredWith'];
    final by = ask['answeredBy'];
    if (chose is! String || by is! String || !isHuman(by)) continue;
    String? label;
    if (chose != askTextOptionId) {
      // 모양이 어긋난 카드(선택지가 목록이 아니거나 라벨이 글이 아님)는 강제 형변환으로 죽지 않고 건너뛴다.
      final options = ask['options'];
      if (options is List) {
        for (final o in options) {
          if (o is Map && o['id'] == chose && o['label'] is String) label = o['label'] as String;
        }
      }
    }
    final prompt = ask['prompt'];
    for (final text in [m.body, if (prompt is String) prompt]) {
      for (final hit in _messageLink.allMatches(text)) {
        final target = byId[hit[1]!];
        if (target != null && artifactOf(target) != null) out[target.id] = (label: label);
      }
    }
  }
  return out;
}

/// 펼친 띠가 이보다 길면 앞뒤 3줄만 보이고 가운데를 「N줄 더」로 접는다(원본 `BAND_LONG_MIN`).
const int bandLongMin = 21;
const int _bandEdge = 3;

/// 원본 `bandWindow` — 긴 띠에서 보일 `[start, end)` 구간들. 강조 대상이 있으면 그 앞뒤 3줄을 함께.
List<(int, int)> bandWindow(int length, int? highlightIndex) {
  if (length < bandLongMin) return [(0, length)];
  final ranges = <(int, int)>[(0, _bandEdge), (length - _bandEdge, length)];
  if (highlightIndex != null && highlightIndex >= 0) {
    ranges.add((max(0, highlightIndex - _bandEdge), min(length, highlightIndex + _bandEdge + 1)));
  }
  ranges.sort((a, b) => a.$1 - b.$1);
  final merged = <(int, int)>[];
  for (final r in ranges) {
    if (merged.isNotEmpty && r.$1 <= merged.last.$2) {
      merged[merged.length - 1] = (merged.last.$1, max(merged.last.$2, r.$2));
    } else {
      merged.add(r);
    }
  }
  return merged;
}
